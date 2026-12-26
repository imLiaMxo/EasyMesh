//! What a map's compiler worked out about which parts of the map can see each
//! other: the potentially visible set.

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

/// Which clusters each cluster may see.
#[derive(Debug, Clone)]
pub(super) struct ClusterRows {
    /// At least 1.
    cluster_count: usize,
    /// Where in `data` each cluster's row starts. Empty if the map was compiled
    /// without visibility, so that every cluster may see every other.
    offsets: Vec<u32>,
    /// The visibility lump. Its rows have a bit for each cluster, and runs of
    /// zero bytes are stored as their length.
    data: Vec<u8>,
}

/// A map's leaves, the cluster each is in, and what each cluster may see.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pvs<'a> {
    tree: &'a LeafTree,
    planes: &'a [BspPlane],
    rows: &'a ClusterRows,
}

/// Some of a map's clusters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClusterSet(Vec<u8>);

impl ClusterSet {
    fn insert(&mut self, cluster: u16) {
        self.0[usize::from(cluster / 8)] |= 1 << (cluster % 8);
    }

    pub fn contains(&self, cluster: u16) -> bool {
        let byte = self.0.get(usize::from(cluster / 8));
        byte.is_some_and(|byte| byte & (1 << (cluster % 8)) != 0)
    }
}

impl ClusterRows {
    /// Reads the rows of the clusters that `leaves` are in.
    ///
    /// Only analysis needs them, and it can do without, so damage here is no
    /// reason to refuse the map: anything may then see anything.
    pub fn read(lumps: &Lumps, leaves: &[Leaf]) -> ClusterRows {
        let highest = leaves.iter().filter_map(|leaf| leaf.cluster).max();
        let cluster_count = usize::from(highest.unwrap_or(0)) + 1;
        let (offsets, data) = read_rows(lumps, cluster_count).unwrap_or_default();
        ClusterRows {
            cluster_count,
            offsets,
            data,
        }
    }

    /// Adds what `cluster` may see to `seen`. `None` if the map has no usable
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
    /// `rows` must have been read for the leaves of `tree`.
    pub(super) fn new(tree: &'a LeafTree, planes: &'a [BspPlane], rows: &'a ClusterRows) -> Self {
        Pvs { tree, planes, rows }
    }

    /// The clusters that may be seen from at least one of `eyes`. An eye in a
    /// wall sees nothing.
    pub fn seen_from(&self, eyes: impl Iterator<Item = Vec3>) -> ClusterSet {
        let row_size = self.rows.cluster_count.div_ceil(8);
        let mut around = ClusterSet(vec![0; row_size]);
        for eye in eyes {
            self.visit_clusters(
                |plane| {
                    let above = eye.dot(plane.normal) - plane.dist;
                    // Both if the plane makes no sense.
                    let is_odd = above.is_nan();
                    [
                        is_odd || above >= -EYE_MARGIN,
                        is_odd || above <= EYE_MARGIN,
                    ]
                },
                |cluster| around.insert(cluster),
            );
        }
        let mut seen = ClusterSet(vec![0; row_size]);
        for cluster in (0..self.rows.cluster_count).map(|cluster| cluster as u16) {
            if around.contains(cluster) && self.rows.add_row(cluster, &mut seen).is_none() {
                seen.0.fill(0xff);
            }
        }
        seen
    }

    /// The clusters that the box `mins..maxs` touches, ascending.
    pub fn clusters_in(&self, mins: Vec3, maxs: Vec3) -> Vec<u16> {
        let mut found = Vec::new();
        self.visit_clusters(
            |plane| {
                let is_negative = plane.normal.cmplt(Vec3::ZERO);
                let highest = Vec3::select(is_negative, mins, maxs).dot(plane.normal);
                let lowest = Vec3::select(is_negative, maxs, mins).dot(plane.normal);
                let is_odd = (highest - plane.dist).is_nan();
                [
                    is_odd || highest >= plane.dist,
                    is_odd || lowest < plane.dist,
                ]
            },
            |cluster| found.push(cluster),
        );
        found.sort_unstable();
        found.dedup();
        found.shrink_to_fit();
        found
    }

    fn visit_clusters(&self, sides: impl Fn(&BspPlane) -> [bool; 2], mut reach: impl FnMut(u16)) {
        self.tree.visit(self.planes, sides, |leaf| {
            if let Some(cluster) = leaf.cluster {
                reach(cluster);
            }
        });
    }
}

/// Where the row of each cluster starts, and the lump they are in. Both are empty
/// if the map has none.
fn read_rows(lumps: &Lumps, cluster_count: usize) -> Result<(Vec<u32>, Vec<u8>), BspError> {
    let lump = lumps.lump(LUMP_VISIBILITY, MAX_VISIBILITY_SIZE)?;
    if lump.is_empty() {
        return Ok(Default::default());
    }
    // The number of clusters, then two offsets for each: what it may see, and
    // what it may hear.
    let count = u32_at(&lump, 0).ok_or(BAD_VISIBILITY)? as usize;
    if count < cluster_count {
        return Err(BAD_VISIBILITY);
    }
    let offsets = (0..cluster_count).map(|cluster| u32_at(&lump, 4 + cluster * 8));
    let offsets = offsets.collect::<Option<_>>().ok_or(BAD_VISIBILITY)?;
    Ok((offsets, lump.into_owned()))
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

    fn seen(map: &Lumped, xs: &[f32]) -> Vec<u16> {
        let eyes = xs.iter().map(|&x| vec3(x, 0.0, 0.0));
        let set = map.read().pvs().seen_from(eyes);
        (0..3).filter(|&cluster| set.contains(cluster)).collect()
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
        assert_eq!(seen(&sample(&[]), &[50.0]), [0, 1, 2]);
        assert_eq!(seen(&sample(&[]), &[-150.0]), [0; 0]);
    }

    #[test]
    fn rows_that_are_cut_short_hide_nothing() {
        for damaged in [&[][..], &[0], &[0, 0]] {
            let map = sample(&[&[0b001], &[0b010], damaged]);
            assert_eq!(seen(&map, &[-50.0]), [0, 1, 2]);
        }
    }

    #[test]
    fn zero_bytes_are_stored_as_a_run() {
        let mut map = sample(&[]);
        map.clusters[2] = 23;
        let mut rows = vec![&[0, 3][..]; 24];
        rows[0] = &[0, 2, 0b1];
        map.visibility = visibility(&rows);
        let set = map
            .read()
            .pvs()
            .seen_from([vec3(150.0, 0.0, 0.0)].into_iter());
        let seen: Vec<u16> = (0..40).filter(|&cluster| set.contains(cluster)).collect();
        assert_eq!(seen, [16]);
    }

    #[test]
    fn a_box_is_in_every_cluster_it_touches() {
        let bsp = sample(&[]).read();
        let touched = |from: f32, to: f32| {
            let (mins, maxs) = (vec3(from, -10.0, 0.0), vec3(to, 10.0, 0.0));
            bsp.pvs().clusters_in(mins, maxs)
        };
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
            assert_eq!(seen(&map, &[150.0]), [0, 1, 2]);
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
            let set = bsp.pvs().seen_from([vec3(50.0, 0.0, 0.0)].into_iter());
            assert!(set.contains(0) && set.contains(1));
            let at = vec3(50.0, 0.0, 0.0);
            assert_eq!(bsp.pvs().clusters_in(at, at), [0, 1]);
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
}
