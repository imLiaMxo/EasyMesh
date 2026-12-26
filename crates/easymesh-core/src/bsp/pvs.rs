//! What a map's compiler worked out about which parts of the map can see each
//! other: the potentially visible set.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use glam::Vec3;

use super::geometry::{Leaf, LeafTree};
use super::lumps::*;
use super::{BspError, BspPlane};
use crate::bytes::u32_at;

const LUMP_VISIBILITY: usize = 4;
/// Of the visibility lump: the SDK's limit with headroom.
const MAX_VISIBILITY_SIZE: usize = 0x100_0000 * HEADROOM;

/// How far around an eye its cluster is looked for. The SDK says of the engine's
/// call that every origin has such a margin.
const EYE_MARGIN: f32 = 8.0;

const BAD_VISIBILITY: BspError = BspError::BadIndex {
    lump: LUMP_VISIBILITY,
};

/// The most steps down the map's tree that are taken to find the clusters of all
/// areas together. On a real map a point takes some tens of steps, and the
/// largest there can be has a few million points. A damaged tree can take
/// everything through all of it, which would never end.
const MAX_STEPS: usize = 1 << 30;
/// The most clusters that are noted for all areas together. Tens of thousands of
/// areas with hundreds each fit. It keeps the notes below 64 MiB.
const MAX_NOTED: usize = 1 << 25;
/// How many steps are taken between questions whether to go on.
const STEPS_PER_CHECK: usize = 4096;
/// How much of a row can be read in about the time of a step down the tree.
const ROW_BYTES_PER_STEP: usize = 32;

/// What use the map's own data about what can be seen from where was. Without it
/// visibility takes longer and may list more areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisData {
    Used,
    /// The map was compiled without any.
    Missing,
    /// All of it or some of it makes no sense, and was left out of account.
    Damaged,
    /// Damage makes looking things up in it take too long, so it was not used.
    TooCostly,
}

impl VisData {
    /// What to tell the user if the data was of no use, without a full stop.
    pub fn problem(self) -> Option<&'static str> {
        (self != VisData::Used).then_some(
            "the map has no usable visibility data, so visibility took longer and may list \
             more areas",
        )
    }
}

/// The visibility lump as it is in the file. Only analysis needs it, so it is not
/// even decompressed until then.
#[derive(Debug, Clone)]
pub(super) struct StoredRows(
    /// `None` if it is too large to be real.
    Option<Arc<[u8]>>,
);

impl StoredRows {
    pub fn read(lumps: &Lumps) -> StoredRows {
        let stored = lumps.raw(LUMP_VISIBILITY);
        StoredRows((stored.len() <= MAX_VISIBILITY_SIZE).then(|| stored.into()))
    }
}

/// Which clusters each cluster may see.
#[derive(Debug, Default)]
struct ClusterRows<'a> {
    /// Where in `data` each cluster's row starts. Empty if there is no data, so
    /// that every cluster may see every other.
    offsets: Vec<u32>,
    /// The visibility lump. Its rows have a bit for each cluster, and runs of
    /// zero bytes are stored as their length.
    data: Cow<'a, [u8]>,
}

/// A map's leaves, the cluster each is in, and what each cluster may see.
#[derive(Debug)]
pub(crate) struct Pvs<'a> {
    tree: &'a LeafTree,
    planes: &'a [BspPlane],
    /// At least 1.
    cluster_count: usize,
    rows: ClusterRows<'a>,
    /// There is data, and some of it could not be used so far.
    is_damaged: AtomicBool,
}

/// Some of a map's clusters. The default is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ClusterSet(Vec<u8>);

impl ClusterSet {
    fn insert(&mut self, cluster: u16) {
        self.0[usize::from(cluster / 8)] |= 1 << (cluster % 8);
    }

    pub fn contains(&self, cluster: u16) -> bool {
        let byte = self.0.get(usize::from(cluster / 8));
        byte.is_some_and(|byte| byte & (1 << (cluster % 8)) != 0)
    }

    /// Ascending.
    fn list(&self) -> Vec<u16> {
        let bytes = (0_u16..).step_by(8).zip(&self.0).filter(|(_, &b)| b != 0);
        let mut clusters: Vec<u16> = bytes
            .flat_map(|(first, _)| (first..=first + 7).filter(|&c| self.contains(c)))
            .collect();
        clusters.shrink_to_fit();
        clusters
    }
}

/// Where an area is, in clusters. Both lists are ascending.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    /// Those that its box touches.
    pub touched: Vec<u16>,
    /// Those that its eyes look out from.
    pub eyes_in: Vec<u16>,
}

/// How much the search for the places of all areas may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlaceLimits {
    pub steps: usize,
    pub noted: usize,
}

impl PlaceLimits {
    pub const ALL: PlaceLimits = PlaceLimits {
        steps: MAX_STEPS,
        noted: MAX_NOTED,
    };
}

/// What the search for the places of all areas has taken so far, on any thread.
/// Once it is over the limit it stays there, and whether it gets there does not
/// depend on the order of the areas.
#[derive(Debug)]
pub(crate) struct Costs {
    limits: PlaceLimits,
    steps: AtomicUsize,
    noted: AtomicUsize,
}

impl Costs {
    pub fn new(limits: PlaceLimits) -> Costs {
        Costs {
            limits,
            steps: AtomicUsize::new(0),
            noted: AtomicUsize::new(0),
        }
    }

    pub fn are_over(&self) -> bool {
        self.steps.load(Ordering::Relaxed) > self.limits.steps
            || self.noted.load(Ordering::Relaxed) > self.limits.noted
    }
}

/// Counts the steps of one search.
struct Steps<'a> {
    costs: &'a Costs,
    stop: &'a mut dyn FnMut() -> bool,
    uncounted: usize,
}

impl Steps<'_> {
    /// Whether another step may be taken.
    fn take(&mut self) -> bool {
        self.uncounted += 1;
        self.uncounted < STEPS_PER_CHECK || self.may_go_on()
    }

    fn may_go_on(&mut self) -> bool {
        let steps = std::mem::take(&mut self.uncounted);
        self.costs.steps.fetch_add(steps, Ordering::Relaxed);
        !self.costs.are_over() && !(self.stop)()
    }
}

impl<'a> ClusterRows<'a> {
    /// Reads where the rows of `cluster_count` clusters are.
    fn read(stored: &'a [u8], cluster_count: usize) -> Result<ClusterRows<'a>, BspError> {
        let data = unpack(stored, LUMP_VISIBILITY, MAX_VISIBILITY_SIZE)?;
        if data.is_empty() {
            return Ok(ClusterRows::default());
        }
        // The number of clusters, then two offsets for each: what it may see, and
        // what it may hear.
        let count = u32_at(&data, 0).ok_or(BAD_VISIBILITY)? as usize;
        if count < cluster_count {
            return Err(BAD_VISIBILITY);
        }
        let offsets = (0..cluster_count).map(|cluster| u32_at(&data, 4 + cluster * 8));
        let offsets = offsets.collect::<Option<_>>().ok_or(BAD_VISIBILITY)?;
        Ok(ClusterRows { offsets, data })
    }

    /// Adds what `cluster` may see to `seen`. `None` if there is no usable
    /// answer.
    fn add_row(&self, cluster: u16, seen: &mut ClusterSet) -> Option<()> {
        let start = *self.offsets.get(usize::from(cluster))? as usize;
        let mut stored = self.data.get(start..)?.iter();
        let mut at = 0;
        while at < seen.0.len() {
            match *stored.next()? {
                0 => match *stored.next()? {
                    0 => return None,
                    zeros => at += usize::from(zeros),
                },
                bits => {
                    seen.0[at] |= bits;
                    at += 1;
                }
            }
        }
        Some(())
    }
}

impl<'a> Pvs<'a> {
    /// Damage to `stored` is no reason to refuse the map: anything may then see
    /// anything.
    pub(super) fn new(tree: &'a LeafTree, planes: &'a [BspPlane], stored: &'a StoredRows) -> Self {
        let highest = tree.leaves().iter().filter_map(|leaf| leaf.cluster).max();
        let cluster_count = usize::from(highest.unwrap_or(0)) + 1;
        let rows = match &stored.0 {
            Some(stored) => ClusterRows::read(stored, cluster_count),
            None => Err(BAD_VISIBILITY),
        };
        Pvs {
            tree,
            planes,
            cluster_count,
            is_damaged: AtomicBool::new(rows.is_err()),
            rows: rows.unwrap_or_default(),
        }
    }

    /// Whether there is data and all that was asked of it so far made sense.
    pub fn state(&self) -> VisData {
        if self.is_damaged.load(Ordering::Relaxed) {
            VisData::Damaged
        } else if self.rows.offsets.is_empty() {
            VisData::Missing
        } else {
            VisData::Used
        }
    }

    /// Where the area is whose box is `mins..maxs` and that is looked out from at
    /// `eyes`. `None` if `stop`, which is asked now and then, says so. What comes
    /// out means nothing if `costs` are over the limit by then.
    pub fn place_of(
        &self,
        (mins, maxs): (Vec3, Vec3),
        eyes: impl Iterator<Item = Vec3>,
        costs: &Costs,
        stop: &mut dyn FnMut() -> bool,
    ) -> Option<Place> {
        let mut steps = Steps {
            costs,
            stop,
            uncounted: 0,
        };
        let place = self.search(mins, maxs, eyes, &mut steps);
        let place = place.filter(|_| steps.may_go_on());
        match place {
            Some(place) => Some(place),
            None if costs.are_over() => Some(Place::default()),
            None => None,
        }
    }

    /// `None` if there are no more `steps` to take.
    fn search(
        &self,
        mins: Vec3,
        maxs: Vec3,
        eyes: impl Iterator<Item = Vec3>,
        steps: &mut Steps,
    ) -> Option<Place> {
        let (mut touched, mut eyes_in) = (self.no_clusters(), self.no_clusters());
        let row_size = touched.0.len();
        let sides_of_box = |plane: &BspPlane| {
            let is_negative = plane.normal.cmplt(Vec3::ZERO);
            let highest = Vec3::select(is_negative, mins, maxs).dot(plane.normal);
            let lowest = Vec3::select(is_negative, maxs, mins).dot(plane.normal);
            // Both if the plane makes no sense.
            let is_odd = (highest - plane.dist).is_nan();
            [
                is_odd || highest >= plane.dist,
                is_odd || lowest < plane.dist,
            ]
        };
        self.visit_clusters(steps, sides_of_box, &mut touched)?;
        for eye in eyes {
            let sides = |plane: &BspPlane| {
                let above = eye.dot(plane.normal) - plane.dist;
                let is_odd = above.is_nan();
                [
                    is_odd || above >= -EYE_MARGIN,
                    is_odd || above <= EYE_MARGIN,
                ]
            };
            self.visit_clusters(steps, sides, &mut eyes_in)?;
        }
        let place = Place {
            touched: touched.list(),
            eyes_in: eyes_in.list(),
        };
        // The rows of these will be read.
        steps.uncounted += place.eyes_in.len() * row_size.div_ceil(ROW_BYTES_PER_STEP);
        let noted = place.touched.len() + place.eyes_in.len();
        steps.costs.noted.fetch_add(noted, Ordering::Relaxed);
        Some(place)
    }

    /// An empty set with room for all clusters.
    fn no_clusters(&self) -> ClusterSet {
        ClusterSet(vec![0; self.cluster_count.div_ceil(8)])
    }

    fn visit_clusters(
        &self,
        steps: &mut Steps,
        sides: impl Fn(&BspPlane) -> [bool; 2],
        found: &mut ClusterSet,
    ) -> Option<()> {
        let reach = |leaf: &Leaf| {
            if let Some(cluster) = leaf.cluster {
                found.insert(cluster);
            }
        };
        let is_done = self.tree.visit(self.planes, || steps.take(), sides, reach);
        is_done.then_some(())
    }

    /// The clusters that may be seen from at least one of `eyes_in`, which are
    /// those of a place. An eye in a wall is in none and sees nothing. `None` if
    /// `stop` says so.
    pub fn seen_from(&self, eyes_in: &[u16], stop: &mut dyn FnMut() -> bool) -> Option<ClusterSet> {
        let mut seen = self.no_clusters();
        for &cluster in eyes_in {
            if stop() {
                return None;
            }
            if self.rows.add_row(cluster, &mut seen).is_none() {
                seen.0.fill(0xff);
                if !self.rows.offsets.is_empty() {
                    self.is_damaged.store(true, Ordering::Relaxed);
                }
            }
        }
        Some(seen)
    }
}

#[cfg(test)]
mod tests {
    use glam::vec3;

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};

    /// The parts of a map file that matter here.
    #[derive(Clone)]
    struct Lumped {
        /// Along x. The number of each is that of its node.
        planes: Vec<f32>,
        nodes: Vec<[i32; 2]>,
        clusters: Vec<i16>,
        visibility: Vec<u8>,
    }

    impl Lumped {
        fn read(&self) -> Bsp {
            let mut planes = Vec::new();
            let mut nodes = Vec::new();
            for (i, (dist, children)) in self.planes.iter().zip(&self.nodes).enumerate() {
                for value in [1.0, 0.0, 0.0, *dist, 0.0] {
                    planes.extend(value.to_le_bytes());
                }
                nodes.extend((i as u32).to_le_bytes());
                nodes.extend(children.iter().flat_map(|c| c.to_le_bytes()));
                nodes.resize((i + 1) * NODE_SIZE, 0);
            }
            let mut leaves = vec![0; self.clusters.len() * LEAF_SIZE];
            for (leaf, cluster) in leaves.chunks_exact_mut(LEAF_SIZE).zip(&self.clusters) {
                leaf[4..6].copy_from_slice(&cluster.to_le_bytes());
            }
            // The empty map has no brushes, so nothing refers to what this
            // replaces. Its one model starts at node 0 now.
            let mut file = MapBuilder::new().build();
            for (lump, data) in [
                (LUMP_PLANES, planes),
                (LUMP_NODES, nodes),
                (LUMP_LEAFS, leaves),
                (LUMP_MODELS, vec![0; MODEL_SIZE]),
                (LUMP_VISIBILITY, self.visibility.clone()),
            ] {
                let entry = 8 + lump * 16;
                let (start, length) = (file.len() as u32, data.len() as u32);
                file[entry..entry + 4].copy_from_slice(&start.to_le_bytes());
                file[entry + 4..entry + 8].copy_from_slice(&length.to_le_bytes());
                file.extend(data);
            }
            Bsp::parse(&file).unwrap()
        }
    }

    /// The visibility lump with these rows.
    fn visibility(rows: &[&[u8]]) -> Vec<u8> {
        let mut lump = (rows.len() as u32).to_le_bytes().to_vec();
        let mut start = 4 + rows.len() * 8;
        for row in rows {
            // What may be seen, and what may be heard.
            lump.extend((start as u32).to_le_bytes().repeat(2));
            start += row.len();
        }
        lump.extend(rows.concat());
        lump
    }

    /// A map split at x = 0, then in front of that at x = 100, into clusters 2, 1
    /// and 0 from the back to the front. A wall is behind x = -100.
    fn sample(rows: &[&[u8]]) -> Lumped {
        Lumped {
            planes: vec![0.0, 100.0, -100.0],
            nodes: vec![[1, 2], [!0, !1], [!2, !3]],
            clusters: vec![0, 1, 2, -1],
            visibility: match rows {
                [] => Vec::new(),
                rows => visibility(rows),
            },
        }
    }

    fn at(x: f32) -> Vec3 {
        vec3(x, 0.0, 0.0)
    }

    /// Where a box between two positions is, looked out from at `eyes`.
    fn place(pvs: &Pvs, ends: (f32, f32), eyes: &[f32]) -> Place {
        let bounds = (at(ends.0) - Vec3::Y, at(ends.1) + Vec3::Y);
        let eyes = eyes.iter().map(|&x| at(x));
        let costs = Costs::new(PlaceLimits::ALL);
        let place = pvs.place_of(bounds, eyes, &costs, &mut || false);
        assert!(!costs.are_over());
        place.unwrap()
    }

    /// What is seen from `eyes`, and what that says about the data.
    fn seen_with_state(bsp: &Bsp, eyes: &[f32]) -> (Vec<u16>, VisData) {
        let pvs = bsp.pvs();
        let eyes_in = place(&pvs, (0.0, 0.0), eyes).eyes_in;
        let set = pvs.seen_from(&eyes_in, &mut || false).unwrap();
        let seen = (0..40).filter(|&cluster| set.contains(cluster));
        // The bits that pad the last byte are no clusters.
        let seen = seen.filter(|&cluster| usize::from(cluster) < pvs.cluster_count);
        (seen.collect(), pvs.state())
    }

    fn seen(map: &Lumped, eyes: &[f32]) -> Vec<u16> {
        seen_with_state(&map.read(), eyes).0
    }

    #[test]
    fn an_eye_sees_the_row_of_its_cluster() {
        let map = sample(&[&[0b001], &[0b110], &[0b111]]);
        assert_eq!(seen(&map, &[150.0]), [0]);
        assert_eq!(seen(&map, &[50.0]), [1, 2]);
        assert_eq!(seen(&map, &[150.0, 50.0]), [0, 1, 2]);
        // Up to 8 away counts.
        assert_eq!(seen(&map, &[108.0]), [0, 1, 2]);
        assert_eq!(seen(&map, &[108.5]), [0]);
        // In the wall, and from nowhere.
        assert_eq!(seen(&map, &[-150.0]), [0; 0]);
        assert_eq!(seen(&map, &[]), [0; 0]);
    }

    #[test]
    fn a_map_without_data_hides_nothing_but_walls() {
        let map = sample(&[]).read();
        assert_eq!(
            seen_with_state(&map, &[50.0]),
            (vec![0, 1, 2], VisData::Missing)
        );
        assert_eq!(seen_with_state(&map, &[-150.0]), (vec![], VisData::Missing));
    }

    #[test]
    fn rows_that_are_cut_short_hide_nothing() {
        for damaged in [&[][..], &[0], &[0, 0]] {
            let map = sample(&[&[0b001], &[0b010], damaged]).read();
            let everything = (vec![0, 1, 2], VisData::Damaged);
            assert_eq!(seen_with_state(&map, &[-50.0]), everything);
            // Not if nothing needs them.
            assert_eq!(seen_with_state(&map, &[150.0]), (vec![0], VisData::Used));
        }
    }

    #[test]
    fn zero_bytes_are_stored_as_a_run() {
        let mut map = sample(&[]);
        map.clusters[2] = 23;
        let mut rows = vec![&[0, 3][..]; 24];
        rows[0] = &[0, 2, 0b1];
        map.visibility = visibility(&rows);
        assert_eq!(seen(&map, &[150.0]), [16]);
    }

    #[test]
    fn a_box_is_in_every_cluster_it_touches() {
        let bsp = sample(&[]).read();
        let touched = |from, to| place(&bsp.pvs(), (from, to), &[]).touched;
        assert_eq!(touched(10.0, 20.0), [1]);
        assert_eq!(touched(10.0, 100.0), [0, 1]);
        assert_eq!(touched(-150.0, 150.0), [0, 1, 2]);
        assert_eq!(touched(-150.0, -110.0), [0; 0]);
    }

    /// Too few clusters, and an offset past the end.
    #[test]
    fn unusable_data_hides_nothing() {
        for (at, value) in [(0, 1), (4, 200)] {
            let mut map = sample(&[&[0b001], &[0b010], &[0b100]]);
            map.visibility[at] = value;
            let everything = (vec![0, 1, 2], VisData::Damaged);
            assert_eq!(seen_with_state(&map.read(), &[150.0]), everything);
        }
    }

    /// Both sides of such a plane count, whether for eyes or for boxes.
    #[test]
    fn unusable_planes_hide_nothing() {
        let good = sample(&[&[0b001], &[0b010], &[0b100]]);
        let mut odd = good.clone();
        odd.planes[1] = f32::NAN;
        let mut missing = good.read();
        missing.planes.truncate(1);
        for bsp in [odd.read(), missing] {
            assert_eq!(seen_with_state(&bsp, &[50.0]).0, [0, 1]);
            assert_eq!(place(&bsp.pvs(), (50.0, 50.0), &[]).touched, [0, 1]);
        }
    }

    #[test]
    fn a_visibility_lump_cut_anywhere_never_panics() {
        let whole = sample(&[&[0b001], &[0b010], &[0b100]]);
        for length in 0..whole.visibility.len() {
            let mut map = whole.clone();
            map.visibility.truncate(length);
            assert!(seen(&map, &[150.0]).contains(&0), "{length}");
        }
    }

    /// Every way down goes through all of these nodes.
    fn endless(nodes: i32) -> Bsp {
        let mut map = sample(&[]);
        map.planes = vec![f32::NAN; nodes as usize];
        map.nodes = (1..=nodes)
            .map(|next| [if next < nodes { next } else { !0 }, !1])
            .collect();
        map.read()
    }

    #[test]
    fn a_costly_search_is_given_up() {
        let bsp = endless(20_000);
        let pvs = bsp.pvs();
        let search = |limits, eyes| {
            let costs = Costs::new(limits);
            let eyes = (0..eyes).map(|_| Vec3::ZERO);
            let bounds = (Vec3::ZERO, Vec3::ZERO);
            let place = pvs.place_of(bounds, eyes, &costs, &mut || false);
            let steps = costs.steps.load(Ordering::Relaxed);
            (place.unwrap(), costs.are_over(), steps)
        };
        let everywhere = || Place {
            touched: vec![0, 1],
            eyes_in: vec![0, 1],
        };
        // Every node and every leaf for the box and each of three eyes, and two
        // short rows.
        let steps = 4 * 40_001 + 2;
        let limits = |steps, noted| PlaceLimits { steps, noted };
        assert_eq!(search(limits(steps, 4), 3), (everywhere(), false, steps));
        assert!(search(limits(steps, 3), 3).1);
        assert!(search(limits(steps - 1, 4), 3).1);
        // Long before the end.
        let (place, is_over, steps) = search(limits(100_000, 4), 1_000_000);
        assert_eq!((place, is_over), (Place::default(), true));
        assert!(steps <= 100_000 + STEPS_PER_CHECK);
    }

    #[test]
    fn a_search_can_be_stopped() {
        let bsp = endless(20_000);
        for allowed in [0, 1, 5] {
            let mut asked = 0;
            let mut stop = || {
                asked += 1;
                asked > allowed
            };
            let eyes = (0..1_000_000).map(|_| Vec3::ZERO);
            let bounds = (Vec3::ZERO, Vec3::ZERO);
            let costs = Costs::new(PlaceLimits::ALL);
            assert_eq!(bsp.pvs().place_of(bounds, eyes, &costs, &mut stop), None);
            assert_eq!(asked, allowed + 1);
            let steps = costs.steps.load(Ordering::Relaxed);
            assert_eq!(steps, asked * STEPS_PER_CHECK);
        }
        let seen = bsp.pvs().seen_from(&[0, 1], &mut || true);
        assert_eq!(seen, None);
    }

    #[test]
    fn the_data_stays_compressed_until_it_is_needed() {
        let mut map = sample(&[]);
        // Longer than its rows, so that there is something to gain.
        map.visibility = visibility(&[&[0b001], &[0b010], &[0b100]]);
        map.visibility.resize(100_000, 0);
        let plain = map.read();
        let mut packed = Vec::new();
        lzma_rs::lzma_compress(&mut &map.visibility[..], &mut packed).unwrap();
        let mut stored = b"LZMA".to_vec();
        stored.extend(100_000_u32.to_le_bytes());
        stored.extend((packed.len() as u32 - 13).to_le_bytes());
        stored.extend(&packed[..5]);
        stored.extend(&packed[13..]);
        map.visibility = stored.clone();
        let bsp = map.read();
        assert_eq!(bsp.stored_rows.0.as_deref(), Some(&stored[..]));
        for x in [150.0, 50.0, -50.0] {
            let seen = seen_with_state(&bsp, &[x]);
            assert_eq!(seen, seen_with_state(&plain, &[x]));
            assert_eq!((seen.0.len(), seen.1), (1, VisData::Used));
        }
    }
}
