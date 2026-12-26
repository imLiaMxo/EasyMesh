//! Which areas can be seen from which.
//!
//! The engine goes through the areas in order. For each it tries every area in
//! range that it has not been paired with yet, both ways, and adds the result to
//! the lists of both. Then most lists are replaced by how they differ from the
//! list of a neighbour.
//!
//! Here the pairs are worked out on several threads. What a pair gives depends
//! on nothing but the pair, and the results are put together in the engine's
//! order, so the number of threads does not show.

use std::cell::Cell;
use std::collections::HashMap;

use glam::{vec3, Vec3};

use super::grid::Grid;
use super::parallel::{with_workers, Stop, Workers};
use super::row::{Entry, Row};
use super::Tick;
use crate::bsp::{Bsp, ClusterSet, Costs, Place, PlaceLimits, Pvs, VisData};
use crate::collision::brush::{Brush, BrushSide};
use crate::collision::{TraceFilter, World, CONTENTS_MONSTER, CONTENTS_MOVEABLE, CONTENTS_SOLID};
use crate::gen::{GenError, GenOptions, GENERATION_STEP_SIZE, MAX_VISIBILITY_MB};
use crate::nav::{Dir, NavArea, NavMesh};

/// Set in the flags of an area if some of it can be seen.
const POTENTIALLY: u8 = 0x1;
/// Set if all of it can be seen. Can be there without `POTENTIALLY`: that is what
/// the engine writes if one look at the whole area was enough.
const COMPLETELY: u8 = 0x2;

const CONTENTS_BLOCKLOS: u32 = 0x40;
/// What stops a look. Windows and grates do not. The engine's mask also has a bit
/// that makes it see through invisible surfaces of `CONTENTS_OPAQUE`, but those
/// contents are not in the mask, so it changes nothing.
const MASK_VISION: u32 = CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_BLOCKLOS | CONTENTS_MONSTER;

/// Directions whose dot product is at least this count as the same one.
const SAME_DIRECTION: f32 = 0.98;
/// Areas closer than this are looked at from every sample, even in the same
/// direction.
const NEAR: f32 = 1000.0;

/// The longest list of differences that replaces a whole list.
const MAX_DIFFERENCES: usize = 64;

/// The most bytes that the lists of all areas may take, and also the flags that
/// they are made from. In the file a list takes about two thirds of that. The size
/// grows with the square of the number of areas that see each other, so without a
/// limit a large open map would use up all memory. Meshes that anyone plays on
/// stay far below.
const MAX_LIST_BYTES: usize = 1_000_000 * MAX_VISIBILITY_MB;

/// How many areas get a neighbour picked between two reports.
const AREAS_PER_REPORT: usize = 64;

/// How far the work may go. Tests use other limits.
struct Limits {
    places: PlaceLimits,
    list_bytes: usize,
}

const LIMITS: Limits = Limits {
    places: PlaceLimits::ALL,
    list_bytes: MAX_LIST_BYTES,
};

/// Fills in `visible` and `inherit_visibility_from` of every area. Tells what use
/// the map's own visibility data was.
pub(super) fn compute_visibility(
    mesh: &mut NavMesh,
    world: &World,
    bsp: &Bsp,
    opts: &GenOptions,
    tick: Tick,
) -> Result<VisData, GenError> {
    compute_within(&LIMITS, mesh, world, bsp, opts, tick)
}

fn compute_within(
    limits: &Limits,
    mesh: &mut NavMesh,
    world: &World,
    bsp: &Bsp,
    opts: &GenOptions,
    tick: Tick,
) -> Result<VisData, GenError> {
    tick(0)?;
    let pvs = bsp.pvs();
    let neighbours = neighbours(&mesh.areas);
    let (lists, vis_data) = with_workers(opts.threads, |workers| {
        let scene = Scene::new(mesh, world, &pvs, opts, limits, &workers, &mut *tick)?;
        let lists = scene.lists(&neighbours, &workers, &mut *tick)?;
        Ok::<_, GenError>((lists, scene.vis_data()))
    })?;

    let ids: Vec<u32> = mesh.areas.iter().map(|area| area.id).collect();
    for (area, list) in mesh.areas.iter_mut().zip(lists) {
        area.inherit_visibility_from = list.anchor.map_or(0, |anchor| ids[anchor]);
        area.visible = list.entries;
        for (seen, _) in &mut area.visible {
            *seen = ids[*seen as usize];
        }
    }
    tick(ids.len())?;
    Ok(vis_data)
}

/// Where in the mesh the areas are that each area leads to, in the order they
/// are listed.
fn neighbours(areas: &[NavArea]) -> Vec<Vec<usize>> {
    let positions = areas.iter().enumerate().map(|(i, area)| (area.id, i));
    let positions: HashMap<u32, usize> = positions.collect();
    let links = |area: &NavArea| {
        let ids = Dir::ALL.iter().flat_map(|&d| &area.connections[d as usize]);
        ids.filter_map(|id| positions.get(id).copied()).collect()
    };
    areas.iter().map(links).collect()
}

/// The shape of an area, and the places at eye height that looks go to.
struct Floor {
    nw: Vec3,
    se: Vec3,
    ne_z: f32,
    sw_z: f32,
    center: Vec3,
    /// Clockwise from the north-west.
    corners: [Vec3; 4],
}

impl Floor {
    fn new(area: &NavArea) -> Floor {
        let (nw, se) = (area.nw, area.se);
        Floor {
            nw,
            se,
            ne_z: area.ne_z,
            sw_z: area.sw_z,
            center: (nw + se) / 2.0,
            corners: [
                nw,
                vec3(se.x, nw.y, area.ne_z),
                se,
                vec3(nw.x, se.y, area.sw_z),
            ],
        }
    }

    /// The height at (x, y), or at the nearest edge if that is outside.
    fn get_z(&self, x: f32, y: f32) -> f32 {
        let (width, length) = (self.se.x - self.nw.x, self.se.y - self.nw.y);
        if !(width > 0.0 && length > 0.0) {
            return self.ne_z;
        }
        // Multiplying by the inverse rounds as the engine does.
        let u = ((x - self.nw.x) * (1.0 / width)).clamp(0.0, 1.0);
        let v = ((y - self.nw.y) * (1.0 / length)).clamp(0.0, 1.0);
        let north = self.nw.z + u * (self.ne_z - self.nw.z);
        let south = self.sw_z + u * (self.se.z - self.sw_z);
        north + v * (south - north)
    }

    /// The box around the area, raised by `eye`.
    fn bounds(&self, eye: Vec3) -> (Vec3, Vec3) {
        let around =
            |pick: fn(Vec3, Vec3) -> Vec3| self.corners.into_iter().fold(self.center, pick) + eye;
        (around(Vec3::min), around(Vec3::max))
    }
}

/// The points that an area is looked out from: one for each sampling step, at eye
/// height. An area narrower than a step has none.
struct Samples<'a> {
    floor: &'a Floor,
    eye: Vec3,
    /// How many there are along each axis.
    size: [u32; 2],
    /// The middle of the area at eye height, which is not one of them.
    center: Vec3,
    /// Samples in this direction from the middle are not looked from, as they are
    /// taken to see the same.
    skipped: Option<Vec3>,
}

/// Which sample, along each axis.
type SampleAt = [u32; 2];

impl<'a> Samples<'a> {
    /// The samples of `from` for looks at `to`.
    fn new(from: &'a Floor, to: &Floor, eye: Vec3) -> Samples<'a> {
        let distance = (to.center - from.center).length_squared();
        let along = || normalize(from.center - to.center);
        Samples {
            skipped: (distance > NEAR * NEAR).then(along),
            ..Samples::anywhere(from, eye)
        }
    }

    /// The samples of `floor`, whatever they look at.
    fn anywhere(floor: &'a Floor, eye: Vec3) -> Samples<'a> {
        const MARGIN: f32 = GENERATION_STEP_SIZE / 2.0;
        // As the engine counts, up to and including half a step before the end.
        let count = |size: f32| {
            let steps = (0_u32..).map(|i| MARGIN + i as f32 * GENERATION_STEP_SIZE);
            steps.take_while(|&at| at <= size - MARGIN).count() as u32
        };
        let size = floor.se - floor.nw;
        Samples {
            floor,
            eye,
            size: [count(size.x), count(size.y)],
            center: floor.center + eye,
            skipped: None,
        }
    }

    fn at(&self, [column, row]: SampleAt) -> Vec3 {
        let step = |i: u32| (i as f32 + 0.5) * GENERATION_STEP_SIZE;
        let x = self.floor.nw.x + step(column);
        let y = self.floor.nw.y + step(row);
        vec3(x, y, self.floor.get_z(x, y) + self.eye.z)
    }

    /// Whether the sample is looked from.
    fn counts(&self, at: SampleAt) -> bool {
        let direction = || normalize(self.at(at) - self.center);
        self.skipped
            .is_none_or(|skipped| direction().dot(skipped) < SAME_DIRECTION)
    }

    fn all(&self) -> Part {
        Part {
            first: [0, 0],
            size: self.size,
        }
    }
}

/// A rectangle of samples.
#[derive(Clone, Copy)]
struct Part {
    first: SampleAt,
    size: [u32; 2],
}

impl Part {
    fn is_empty(self) -> bool {
        self.size.contains(&0)
    }

    /// Row by row.
    fn each(self) -> impl Iterator<Item = SampleAt> {
        let [x, y] = self.first;
        let [width, height] = self.size;
        (y..y + height).flat_map(move |y| (x..x + width).map(move |x| [x, y]))
    }

    /// Must not be empty, and nor must it be for `middle`.
    fn corners(self) -> [SampleAt; 4] {
        let [x, y] = self.first;
        let (east, south) = (x + self.size[0].max(1) - 1, y + self.size[1].max(1) - 1);
        [[x, y], [east, y], [east, south], [x, south]]
    }

    fn middle(self) -> SampleAt {
        [0, 1].map(|axis| self.first[axis] + self.size[axis] / 2)
    }

    /// Both halves of the longer side. `None` if there are four samples or fewer.
    fn halves(self) -> Option<[Part; 2]> {
        if self.size[0] * self.size[1] <= 4 {
            return None;
        }
        let axis = usize::from(self.size[1] > self.size[0]);
        let mut halves = [self; 2];
        halves[0].size[axis] /= 2;
        halves[1].size[axis] -= halves[0].size[axis];
        halves[1].first[axis] += halves[0].size[axis];
        Some(halves)
    }
}

/// How far a line has to get into a brush for `hides` to count on it. This is far
/// more than rounding can amount to.
const DEPTH: f32 = 0.125;

/// Whether `brush` is in the way of every line to `target` from between `eyes`.
/// If it is not sure, it says no.
///
/// Seen from `target`, all that is behind a convex shape is convex itself. So if
/// the outermost eyes are behind the brush, all of those between them are. None
/// may be in the brush, as a line that leaves what it starts in is not stopped by
/// it. That is certain if one side of the brush has all of them in front of it.
fn hides(brush: &Brush, eyes: &[Vec3; 4], target: Vec3) -> bool {
    let above = |side: &BrushSide, point: Vec3| point.dot(side.normal) - side.dist;
    let is_outside = |side: &BrushSide| eyes.iter().all(|&eye| above(side, eye) > DEPTH);
    let is_crossed = |&eye: &Vec3| {
        let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
        for side in &brush.sides {
            let (from, to) = (above(side, eye) + DEPTH, above(side, target) + DEPTH);
            if from > 0.0 {
                if to > 0.0 {
                    return false;
                }
                enter = enter.max(from / (from - to));
            } else if to > 0.0 {
                leave = leave.min(from / (from - to));
            }
        }
        enter <= leave
    };
    brush.sides.iter().any(is_outside) && eyes.iter().all(is_crossed)
}

/// What is stored with an area.
#[derive(Debug, PartialEq)]
struct List {
    /// The area whose list `entries` changes. `None` if they are complete.
    anchor: Option<usize>,
    entries: Vec<Entry>,
}

/// Two areas that see each other.
struct Pair {
    /// Comes after the area this belongs to, or is that area.
    other: u32,
    /// The flags of `other` in the list of the area this belongs to.
    other_flags: u8,
    /// The flags of the area this belongs to in the list of `other`.
    own_flags: u8,
}

/// What the map's own data says about what can be seen from an area.
enum InView {
    Everything,
    Clusters(ClusterSet),
}

struct Scene<'a> {
    world: &'a World,
    pvs: &'a Pvs<'a>,
    floors: Vec<Floor>,
    grid: Grid,
    /// Where each area is in the map, at eye height. `None` if it would have taken
    /// too long to find that out.
    places: Option<Vec<Place>>,
    /// From the ground up to the eyes.
    eye: Vec3,
    max_distance: f32,
    max_list_bytes: usize,
}

impl<'a> Scene<'a> {
    fn new(
        mesh: &NavMesh,
        world: &'a World,
        pvs: &'a Pvs<'a>,
        opts: &GenOptions,
        limits: &Limits,
        workers: &Workers,
        tick: Tick,
    ) -> Result<Scene<'a>, GenError> {
        let floors: Vec<Floor> = mesh.areas.iter().map(Floor::new).collect();
        let boxes: Vec<_> = floors.iter().map(|floor| (floor.nw, floor.se)).collect();
        let eye = vec3(0.0, 0.0, 0.75 * opts.hull.height);
        let costs = Costs::new(limits.places);
        let place_of = |i: usize, stop: Stop| {
            let samples = Samples::anywhere(&floors[i], eye);
            let eyes = samples.all().each().map(|at| samples.at(at));
            pvs.place_of(floors[i].bounds(eye), eyes, &costs, stop)
        };
        // None of the areas is done after this.
        let places = workers.map(floors.len(), &mut |_| tick(0), &place_of)?;
        Ok(Scene {
            world,
            pvs,
            grid: Grid::new(&boxes),
            places: (!costs.are_over()).then_some(places),
            floors,
            eye,
            max_distance: opts.max_view_distance,
            max_list_bytes: limits.list_bytes,
        })
    }

    fn vis_data(&self) -> VisData {
        match self.places {
            Some(_) => self.pvs.state(),
            None => VisData::TooCostly,
        }
    }

    /// `None` if it was stopped.
    fn in_view_of(&self, area: usize, stop: Stop) -> Option<InView> {
        let Some(places) = &self.places else {
            // Nothing is looked for from a place that has no eyes.
            let has_eyes = !Samples::anywhere(&self.floors[area], self.eye)
                .all()
                .is_empty();
            return Some(match has_eyes {
                true => InView::Everything,
                false => InView::Clusters(ClusterSet::default()),
            });
        };
        let seen = self.pvs.seen_from(&places[area].eyes_in, stop)?;
        Some(InView::Clusters(seen))
    }

    fn is_in(&self, view: &InView, area: usize) -> bool {
        match (view, &self.places) {
            (InView::Clusters(seen), Some(places)) => {
                let mut touched = places[area].touched.iter();
                touched.any(|&cluster| seen.contains(cluster))
            }
            (InView::Clusters(_), None) => false,
            (InView::Everything, _) => true,
        }
    }

    /// What to store with each area. `neighbours` are the areas that each area
    /// leads to.
    fn lists(
        &self,
        neighbours: &[Vec<usize>],
        workers: &Workers,
        tick: Tick,
    ) -> Result<Vec<List>, GenError> {
        let count = self.floors.len();
        let mut rows = vec![Row::default(); count];
        let row_bytes = Cell::new(0);
        // An area gets those before it first, in order, and then itself and those
        // after it.
        let add = |i: usize, pairs: Vec<Pair>| {
            let mut push = |to: usize, area: u32, flags: u8| {
                let before = rows[to].size();
                rows[to].push(area, flags);
                row_bytes.set(row_bytes.get() + rows[to].size() - before);
            };
            for pair in pairs {
                push(i, pair.other, pair.other_flags);
                if pair.other as usize != i {
                    push(pair.other as usize, i as u32, pair.own_flags);
                }
            }
        };
        let mut report = |done| {
            self.check_size(row_bytes.get())?;
            tick(done)
        };
        workers.for_each(count, &mut report, &|i, stop| self.pairs_of(i, stop), add)?;

        // All areas count as done from here on.
        let (anchors, entries) = choose_anchors(&rows, neighbours, &mut || tick(count))?;
        self.check_size(entries * size_of::<Entry>())?;
        workers.map(count, &mut |_| tick(count), &|i, stop| {
            (!stop()).then(|| self.list_of(i, &rows, anchors[i]))
        })
    }

    /// Fails if this is more memory than visibility may take.
    fn check_size(&self, bytes: usize) -> Result<(), GenError> {
        if bytes > self.max_list_bytes {
            return Err(GenError::TooMuchVisibility);
        }
        Ok(())
    }

    /// The areas in range of `area` that come after it, and `area` itself, in the
    /// order in which the engine tries them.
    fn unpaired(&self, area: usize) -> Vec<u32> {
        let center = self.floors[area].center;
        let limit = self.max_distance * self.max_distance;
        let in_range =
            |&other: &u32| (self.floors[other as usize].center - center).length_squared() <= limit;
        let around = self.grid.around(center, self.max_distance);
        let mut found: Vec<u32> = around.filter(in_range).collect();
        // Those before it have been paired with it already. The engine takes each
        // out by putting the last one in its place.
        for i in (0..found.len()).rev() {
            if (found[i] as usize) < area {
                found.swap_remove(i);
            }
        }
        found
    }

    /// The pairs that the engine works out when it is the turn of `area`, by
    /// position. `None` if it was stopped.
    fn pairs_of(&self, area: usize, stop: Stop) -> Option<Vec<Pair>> {
        let view = self.in_view_of(area, stop)?;
        let mut pairs = Vec::new();
        for other in self.unpaired(area) {
            if stop() {
                return None;
            }
            let (other_flags, own_flags) = if other as usize == area {
                (COMPLETELY, 0)
            } else {
                self.flags_of(area, other as usize, &view)
            };
            if other_flags != 0 {
                pairs.push(Pair {
                    other,
                    other_flags,
                    own_flags,
                });
            }
        }
        pairs.sort_unstable_by_key(|pair| pair.other);
        pairs.shrink_to_fit();
        Some(pairs)
    }

    /// The flags of `other` in the list of `area`, and the other way round.
    /// Either both are 0 or neither is. `view` is what may be seen from `area`.
    fn flags_of(&self, area: usize, other: usize, view: &InView) -> (u8, u8) {
        if !self.is_in(view, other) {
            return (0, 0);
        }
        let (from, to) = (&self.floors[area], &self.floors[other]);
        // It says how the area that looks is seen, not the one it looks at.
        let own = self.look(from, to);
        let distance = (from.center - to.center).length_squared();
        // At the very limit, the engine only looks back if it saw something.
        let is_near = distance < self.max_distance * self.max_distance;
        let others = if own != 0 || is_near {
            self.look(to, from)
        } else {
            0
        };
        match (others, own) {
            (0, 0) => (0, 0),
            (others, own) => (others.max(POTENTIALLY), own.max(POTENTIALLY)),
        }
    }

    /// Looks at `to` from all over `from`. `COMPLETELY` in the result means that
    /// something of `to` can be seen from everywhere.
    ///
    /// The engine goes through the samples in order. What comes out does not
    /// depend on that: next to the look from the middle it only matters whether
    /// there is a sample that differs from it.
    fn look(&self, from: &Floor, to: &Floor) -> u8 {
        if self.sweep_reaches(from, to) {
            return COMPLETELY;
        }
        let samples = Samples::new(from, to, self.eye);
        let whole = samples.all();
        // All samples are between the corners, and so is the middle.
        let corners = from.corners.map(|corner| corner + self.eye);
        let targets = self.open_targets(&corners, samples.center, &self.targets(to));
        if targets.is_empty() {
            return 0;
        }
        // Also catches areas without samples.
        if self.sees_part_of(samples.center, to) {
            // Those furthest out are the likeliest to miss it.
            let mut eyes = whole.corners().into_iter().chain(whole.each());
            let misses = |at| samples.counts(at) && !self.sees_part_of(samples.at(at), to);
            if !whole.is_empty() && eyes.any(misses) {
                POTENTIALLY
            } else {
                POTENTIALLY | COMPLETELY
            }
        } else if self.any_sees(&samples, whole, to, &targets) {
            POTENTIALLY
        } else {
            0
        }
    }

    /// Whether something of `to` is seen from any sample in `part` that counts.
    /// `targets` are the places in `to` that may be in sight.
    ///
    /// Trying them one by one would do, but most areas are out of sight of each
    /// other, and to find that out that way takes hundreds of traces. So this first
    /// tries to show that a target is hidden from all of the samples at once.
    fn any_sees(&self, samples: &Samples, part: Part, to: &Floor, targets: &[Vec3]) -> bool {
        if part.is_empty() {
            return false;
        }
        let eyes = part.corners().map(|at| samples.at(at));
        let targets = self.open_targets(&eyes, samples.at(part.middle()), targets);
        if targets.is_empty() {
            return false;
        }
        match part.halves() {
            Some(halves) => halves
                .into_iter()
                .any(|half| self.any_sees(samples, half, to, &targets)),
            None => part
                .each()
                .any(|at| samples.counts(at) && self.sees_part_of(samples.at(at), to)),
        }
    }

    /// Those of `targets` for which no brush was found that hides them from
    /// everywhere between `eyes`. `middle` is about in the middle of them.
    fn open_targets(&self, eyes: &[Vec3; 4], middle: Vec3, targets: &[Vec3]) -> Vec<Vec3> {
        // Often the same brush hides several targets.
        let mut last: Option<&Brush> = None;
        let mut is_open = |&target: &Vec3| {
            let hides = |brush: &Brush| hides(brush, eyes, target);
            if last.is_some_and(hides) {
                return false;
            }
            let (mask, filter) = (MASK_VISION, TraceFilter::None);
            let found = self
                .world
                .find_brush_along(middle, target, mask, filter, hides);
            last = found.or(last);
            found.is_none()
        };
        targets.iter().copied().filter(|t| is_open(t)).collect()
    }

    /// The places that `sees_part_of` looks at.
    fn targets(&self, floor: &Floor) -> [Vec3; 5] {
        let [a, b, c, d] = floor.corners.map(|corner| corner + self.eye + self.eye);
        [floor.center + self.eye, a, b, c, d]
    }

    /// Whether all of `from`, moved at eye height towards the nearest point of
    /// `to`, gets over `to`.
    fn sweep_reaches(&self, from: &Floor, to: &Floor) -> bool {
        let start = from.center + self.eye;
        let (x, y) = (
            start.x.max(to.nw.x).min(to.se.x),
            start.y.max(to.nw.y).min(to.se.y),
        );
        let end = vec3(x, y, to.get_z(x, y) + self.eye.z);
        let heights = from.corners.map(|corner| corner.z + self.eye.z);
        let lowest = heights.into_iter().fold(f32::INFINITY, f32::min);
        let highest = heights.into_iter().fold(f32::NEG_INFINITY, f32::max);
        // The engine adds this in double precision.
        let highest = (f64::from(highest) + 0.1) as f32;
        let mins = vec3(from.nw.x, from.nw.y, lowest) - start;
        let maxs = vec3(from.se.x, from.se.y, highest) - start;
        let (mask, filter) = (MASK_VISION, TraceFilter::None);
        let is_over = |at: Vec3| {
            let is_inside = at.cmpgt(to.nw) & at.cmplt(to.se);
            is_inside.test(0) && is_inside.test(1)
        };
        if is_over(start) {
            let trace = self.world.trace_hull(start, end, mins, maxs, mask, filter);
            return trace.fraction == 1.0 || is_over(trace.endpos);
        }
        // It moves to the edge of `to`, so it has to go all the way.
        !self.world.hull_hits(start, end, mins, maxs, mask, filter)
    }

    /// Whether the middle or a corner of `to` can be seen from `eye`.
    fn sees_part_of(&self, eye: Vec3, to: &Floor) -> bool {
        let is_clear = |end: Vec3| {
            !self
                .world
                .line_hits(eye, end, MASK_VISION, TraceFilter::None)
        };
        let center = to.center + self.eye;
        if is_clear(center) {
            return true;
        }
        let along = normalize(center - eye);
        to.corners.iter().any(|&corner| {
            let corner = corner + self.eye;
            // One in the same direction is taken to be hidden too. The engine adds
            // the height of the eyes to the others once more, so it looks well
            // above them.
            normalize(corner - eye).dot(along) < SAME_DIRECTION && is_clear(corner + self.eye)
        })
    }

    /// The list that the engine stores with `area`, in its order.
    fn list_of(&self, area: usize, rows: &[Row], anchor: Option<usize>) -> List {
        let entries = match anchor {
            None => self.in_order(area, rows[area].entries()),
            Some(anchor) => {
                let (changed, gone) = rows[area].differences(&rows[anchor]);
                let mut entries = self.in_order(area, changed);
                entries.extend(self.in_order(anchor, gone));
                entries
            }
        };
        List { anchor, entries }
    }

    /// Puts `entries`, which are ascending, in the order that they have in the
    /// list of `area`. Those before it added themselves on their turn. On its own
    /// turn the engine stacked the rest up and took them from the top.
    fn in_order(&self, area: usize, entries: Vec<Entry>) -> Vec<Entry> {
        let mut entries = entries;
        let before = entries.partition_point(|&(other, _)| (other as usize) < area);
        if entries.len() - before > 1 {
            const ABSENT: u8 = u8::MAX;
            let mut flags_of = vec![ABSENT; self.floors.len() - area];
            for (other, flags) in entries.drain(before..) {
                flags_of[other as usize - area] = flags;
            }
            let stacked = self.unpaired(area).into_iter().rev();
            entries.extend(
                stacked
                    .map(|other| (other, flags_of[other as usize - area]))
                    .filter(|&(_, flags)| flags != ABSENT),
            );
        }
        entries.shrink_to_fit();
        entries
    }
}

/// Picks for each area the one that its list is stored as a change of, if any:
/// among the areas it leads to, or those that these are stored as a change of, the
/// one that takes the fewest entries.
///
/// Goes through the areas in order. One that has been picked keeps a complete
/// list, so there are no chains.
///
/// Also gives the number of entries that all lists come to.
fn choose_anchors(
    rows: &[Row],
    neighbours: &[Vec<usize>],
    report: &mut dyn FnMut() -> Result<(), GenError>,
) -> Result<(Vec<Option<usize>>, usize), GenError> {
    let mut anchors: Vec<Option<usize>> = vec![None; rows.len()];
    let mut is_picked = vec![false; rows.len()];
    let mut entries = 0;
    for (area, neighbours) in neighbours.iter().enumerate() {
        if area % AREAS_PER_REPORT == 0 {
            report()?;
        }
        if is_picked[area] {
            entries += rows[area].len();
            continue;
        }
        let mut best = None;
        // The first of several equally good ones stays.
        let mut limit = MAX_DIFFERENCES + 1;
        for &neighbour in neighbours {
            let candidate = anchors[neighbour].unwrap_or(neighbour);
            if candidate == area {
                continue;
            }
            if let Some(count) = rows[area].count_differences(&rows[candidate], limit) {
                best = Some(candidate);
                limit = count;
            }
        }
        match best {
            Some(anchor) => {
                anchors[area] = Some(anchor);
                is_picked[anchor] = true;
                entries += limit;
            }
            None => entries += rows[area].len(),
        }
    }
    Ok((anchors, entries))
}

/// As the engine does it, but for the last bits: those depend on the processor
/// there, which estimates the root.
fn normalize(v: Vec3) -> Vec3 {
    v * (1.0 / (v.length_squared() + 1.0e-10).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::{generate, NoControl};
    use crate::testmaps::flat_room;
    use crate::SolidOptions;

    fn load(map: MapBuilder) -> (Bsp, World) {
        let bsp = Bsp::parse(&map.build()).unwrap();
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        (bsp, world)
    }

    /// Flat areas at z = 0 from (x, y) to (x + 100, y + 100), with ids from 1.
    fn tiles(corners: &[(f32, f32)]) -> NavMesh {
        let area = |(i, &(x, y)): (usize, &(f32, f32))| {
            let (nw, se) = (vec3(x, y, 0.0), vec3(x + 100.0, y + 100.0, 0.0));
            NavArea::new(i as u32 + 1, nw, se, 0.0, 0.0)
        };
        NavMesh {
            bsp_size: 0,
            analyzed: false,
            places: Vec::new(),
            areas: corners.iter().enumerate().map(area).collect(),
            ladders: Vec::new(),
        }
    }

    fn scene<'a>(
        mesh: &NavMesh,
        world: &'a World,
        pvs: &'a Pvs<'a>,
        opts: &GenOptions,
    ) -> Scene<'a> {
        let go_on = &mut |_| Ok(());
        let scene = with_workers(1, |workers| {
            Scene::new(mesh, world, pvs, opts, &LIMITS, &workers, go_on)
        });
        scene.unwrap()
    }

    fn run(mesh: &mut NavMesh, map: MapBuilder, opts: &GenOptions) {
        let (bsp, world) = load(map);
        compute_visibility(mesh, &world, &bsp, opts, &mut |_| Ok(())).unwrap();
    }

    fn lists(mesh: &NavMesh) -> Vec<&[(u32, u8)]> {
        mesh.areas.iter().map(|a| &a.visible[..]).collect()
    }

    /// A wall 16 thick along x = 0, with a gap from y = -30 to 30.
    fn doorway() -> MapBuilder {
        MapBuilder::new()
            .solid_box(vec3(-500.0, -500.0, -16.0), vec3(500.0, 500.0, 0.0))
            .solid_box(vec3(-8.0, -500.0, 0.0), vec3(8.0, -30.0, 256.0))
            .solid_box(vec3(-8.0, 30.0, 0.0), vec3(8.0, 500.0, 256.0))
    }

    /// 1 and 3 face each other through the gap, 2 and 4 are beside it.
    ///
    /// Within a room an area slides over the other unhindered, which gives 2.
    /// Between 1 and 3 it is too wide for the gap, but every sample of one sees
    /// the middle of the other: the most slanted look, from (-62.5, 37.5) to
    /// (100, 0), is at y = 25 and 21 where the gap begins and ends. That gives 3.
    /// The look between 1 and 4 that comes closest to the gap is that from
    /// (137.5, 312.5) to the corner (-50, -50), which is at y = 62 when it gets
    /// to the wall. So 4 sees nothing of the other room, and by symmetry nor does
    /// 2.
    const ROOMS: [(f32, f32); 4] = [(-150., -50.), (-150., 300.), (50., -50.), (50., 300.)];

    /// The grid starts at (-150, -50), so its first cell has 1 and 3 and the one
    /// south of it 2 and 4. Areas are tried in the order 1, 3, 2, 4, less those
    /// before the area whose turn it is, and listed the other way round.
    /// Turn of 1: tries 1 3 2 4, lists 2 3 1. Turn of 2: tries 4 3 2, as 4 takes
    /// the place of 1; lists 2 after the 1 that is there. Turn of 3: 2 goes and 4
    /// takes its place, then 1 goes and 4 takes that; tries 4 3, lists 3 4 after 1.
    #[test]
    fn a_doorway_shows_only_what_is_in_line_with_it() {
        let mut mesh = tiles(&ROOMS);
        run(&mut mesh, doorway(), &GenOptions::default());
        assert_eq!(
            lists(&mesh),
            [
                &[(2, 2), (3, 3), (1, 2)][..],
                &[(1, 2), (2, 2)],
                &[(1, 3), (3, 2), (4, 2)],
                &[(3, 2), (4, 2)],
            ]
        );
        assert!(mesh.areas.iter().all(|a| a.inherit_visibility_from == 0));
    }

    /// As above, but 1 leads to 3 and 4 to 3. Area 1 is first and differs from 3 in
    /// all of 1, 2, 3 and 4, the last of which it does not see. 4 only lacks 1.
    #[test]
    fn a_list_like_that_of_a_neighbour_is_stored_as_the_difference() {
        let mut mesh = tiles(&ROOMS);
        mesh.areas[0].connections[Dir::East as usize] = vec![3];
        mesh.areas[2].connections[Dir::West as usize] = vec![1];
        mesh.areas[3].connections[Dir::North as usize] = vec![3];
        run(&mut mesh, doorway(), &GenOptions::default());
        assert_eq!(
            lists(&mesh),
            [
                &[(2, 2), (3, 3), (1, 2), (4, 0)][..],
                &[(1, 2), (2, 2)],
                &[(1, 3), (3, 2), (4, 2)],
                &[(1, 0)],
            ]
        );
        let sources = mesh.areas.iter().map(|a| a.inherit_visibility_from);
        assert_eq!(sources.collect::<Vec<_>>(), [3, 0, 0, 3]);
    }

    /// Middles 400 apart. At exactly the limit they still see each other.
    #[test]
    fn nothing_is_seen_beyond_the_limit() {
        for (max_view_distance, others) in [(399.0, 0), (400.0, 1), (401.0, 1)] {
            let opts = GenOptions {
                max_view_distance,
                ..GenOptions::default()
            };
            let mut mesh = tiles(&[(-300.0, 0.0), (100.0, 0.0)]);
            let floor = vec3(500.0, 500.0, 0.0);
            let map = MapBuilder::new().solid_box(-floor - Vec3::Z, floor);
            run(&mut mesh, map, &opts);
            assert!(mesh.areas.iter().all(|a| a.visible.len() == 1 + others));
        }
    }

    /// Glass, grates and clip brushes let looks through; a brush that is there to
    /// block them does not, nor does a closed door unless it is see-through.
    #[test]
    fn contents_decide_what_blocks_a_look() {
        use crate::collision::{CONTENTS_GRATE, CONTENTS_PLAYERCLIP, CONTENTS_WINDOW};
        let wall = (vec3(-8.0, -500.0, -100.0), vec3(8.0, 500.0, 500.0));
        let sees = |map: MapBuilder| {
            let mut mesh = tiles(&[(-300.0, 0.0), (100.0, 0.0)]);
            run(&mut mesh, map, &GenOptions::default());
            mesh.areas[0].visible.len() == 2
        };
        for (contents, is_open) in [
            (CONTENTS_SOLID, false),
            (CONTENTS_BLOCKLOS, false),
            (CONTENTS_WINDOW, true),
            (CONTENTS_GRATE, true),
            (CONTENTS_PLAYERCLIP, true),
        ] {
            let map = MapBuilder::new().box_with(wall.0, wall.1, contents, 0);
            assert_eq!(sees(map), is_open, "{contents:#x}");
        }
        let solid = [(wall.0, wall.1, CONTENTS_SOLID)];
        for (render_mode, is_open) in [("0", false), ("10", true)] {
            let door = [("classname", "func_door"), ("rendermode", render_mode)];
            let map = MapBuilder::new().brush_entity(&door, &solid);
            assert_eq!(sees(map), is_open, "{render_mode}");
        }
    }

    /// Area 1 is west of x = 0 and area 2 east of it, both `gap` away from it, with a
    /// wall between them from x = `west` to `east` that is `height` high. Gives the
    /// flags of 2 in the list of 1, and those of 1 in the list of 2.
    fn over_a_wall(gap: f32, [west, east]: [f32; 2], height: f32) -> Option<(u8, u8)> {
        let mut mesh = tiles(&[(-gap - 100.0, 0.0), (gap, 0.0)]);
        let map = MapBuilder::new()
            .solid_box(vec3(-1000.0, -1000.0, -16.0), vec3(1000.0, 1000.0, 0.0))
            .solid_box(vec3(west, -1000.0, 0.0), vec3(east, 1000.0, height));
        run(&mut mesh, map, &GenOptions::default());
        let lists = lists(&mesh);
        let flags = |list: usize, id| lists[list].iter().find(|e| e.0 == id).map(|e| e.1);
        let both = flags(0, 2).zip(flags(1, 1));
        assert_eq!(lists.concat().len(), if both.is_some() { 4 } else { 2 });
        both
    }

    /// Eyes are 53.25 up, but looks at corners go to twice that. In the middle
    /// between eyes from x = -137.5 to -62.5 and corners at x = 50 they are from
    /// 79 to 95 high.
    #[test]
    fn corners_are_looked_at_from_above_a_wall() {
        let between = |height| over_a_wall(50.0, [-8.0, 8.0], height);
        // Everything passes over it.
        assert_eq!(between(50.0), Some((2, 2)));
        // The middle is hidden, but there is a corner in sight from everywhere.
        assert_eq!(between(75.0), Some((3, 3)));
        assert_eq!(between(110.0), None);
    }

    /// From 800 away all corners are within 7 degrees of the middle, whose cosine
    /// is 0.99. So with the middle hidden they are not tried, although the looks at
    /// them would pass at about 80.
    #[test]
    fn corners_in_the_direction_of_the_middle_are_not_tried() {
        let between = |height| over_a_wall(400.0, [-8.0, 8.0], height);
        assert_eq!(between(50.0), Some((2, 2)));
        assert_eq!(between(60.0), None);
    }

    /// Right in front of area 2 the looks from area 1 are over 100 high, and those
    /// from area 2 at most 81.
    #[test]
    fn what_sees_only_one_way_is_visible_both_ways() {
        assert_eq!(over_a_wall(50.0, [40.0, 48.0], 95.0), Some((1, 3)));
        assert_eq!(over_a_wall(50.0, [-48.0, -40.0], 95.0), Some((3, 1)));
    }

    /// Of the 4 by 4 samples, two are straight behind the middle, seen from the
    /// other area. In front of it none are left out.
    #[test]
    fn samples_behind_the_middle_do_not_count_from_far_away() {
        let count = |x: f32, y: f32| {
            let mesh = tiles(&[(0.0, 0.0), (x, y)]);
            let [from, to] = [0, 1].map(|i| Floor::new(&mesh.areas[i]));
            let samples = Samples::new(&from, &to, vec3(0.0, 0.0, 53.25));
            let left_out = samples.all().each().filter(|&at| !samples.counts(at));
            let places: Vec<_> = left_out.map(|at| samples.at(at).truncate()).collect();
            places.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()
        };
        // 1000 away, and a little more.
        assert_eq!(count(600.0, 800.0), []);
        assert_eq!(count(601.0, 801.0), [(12.5, 12.5), (37.5, 37.5)]);
        assert_eq!(count(-601.0, -801.0), [(62.5, 62.5), (87.5, 87.5)]);
    }

    /// An area narrower than a sampling step has no place to look for clusters
    /// from, so on its own turn it finds no others. Without visibility data too.
    #[test]
    fn a_narrow_area_sees_only_those_before_it() {
        let mut mesh = tiles(&[(0.0, 0.0), (0.0, 0.0), (300.0, 0.0)]);
        mesh.areas[1].nw.x = 200.0;
        mesh.areas[1].se.x = 220.0;
        let floor = vec3(500.0, 500.0, 0.0);
        run(
            &mut mesh,
            MapBuilder::new().solid_box(-floor - Vec3::Z, floor),
            &GenOptions::default(),
        );
        let ids: Vec<Vec<u32>> = lists(&mesh)
            .iter()
            .map(|list| list.iter().map(|&(id, _)| id).collect())
            .collect();
        assert_eq!(ids, [&[3, 2, 1][..], &[1, 2], &[1, 3]]);
    }

    fn anchors(rows: &[Row], neighbours: &[Vec<usize>]) -> Vec<Option<usize>> {
        choose_anchors(rows, neighbours, &mut || Ok(())).unwrap().0
    }

    #[test]
    fn up_to_64_differences_are_worth_it() {
        for (extra, expected) in [(64, Some(1)), (65, None)] {
            let rows = [
                Row::from_flags(vec![1; 100]),
                Row::from_flags(vec![1; 100 + extra]),
            ];
            assert_eq!(anchors(&rows, &[vec![1], vec![]]), [expected, None]);
        }
    }

    #[test]
    fn anchors_never_form_chains() {
        let rows = vec![Row::from_flags([1]); 4];
        // 0 takes its first neighbour. 1 is taken, so it has to stay complete. 2
        // leads to 0 only, so it uses what 0 uses, and so does 3 through 2.
        let neighbours = [vec![1, 2], vec![0, 2], vec![0], vec![2]];
        let expected = [Some(1), None, Some(1), Some(1)];
        assert_eq!(anchors(&rows, &neighbours), expected);
    }

    /// A room with pillars in it, and its mesh of small areas.
    fn pillars() -> (Bsp, World, NavMesh, GenOptions) {
        let mut map = flat_room();
        for i in 0..16 {
            let at = vec3(
                (i % 4) as f32 * 90.0 - 150.0,
                (i / 4) as f32 * 95.0 - 160.0,
                0.0,
            );
            map = map.solid_box(at, at + vec3(20.0, 20.0, 128.0));
        }
        let (bsp, world) = load(map);
        let opts = GenOptions {
            area_max_size: 1,
            max_view_distance: 250.0,
            ..GenOptions::default()
        };
        let mesh = generate(&bsp, &world, &opts, &mut NoControl).unwrap().mesh;
        assert!(mesh.areas.len() > 80, "{}", mesh.areas.len());
        (bsp, world, mesh, opts)
    }

    /// What the engine does, one step after the other, with plain lists: those
    /// before the last step, and what is stored.
    fn step_by_step(scene: &Scene, neighbours: &[Vec<usize>]) -> (Vec<Vec<Entry>>, Vec<List>) {
        let count = scene.floors.len();
        let mut full: Vec<Vec<Entry>> = vec![Vec::new(); count];
        let mut paired = vec![vec![false; count]; count];
        for area in 0..count {
            let origin = scene
                .grid
                .cell_at(scene.floors[area].center)
                .map(|v| v as i32);
            let shift = (scene.max_distance / Grid::CELL_SIZE).ceil() as i32;
            let mut found: Vec<usize> = Vec::new();
            for x in origin[0] - shift..=origin[0] + shift {
                for y in origin[1] - shift..=origin[1] + shift {
                    let [width, height] = scene.grid.size.map(|v| v as i32);
                    if x < 0 || y < 0 || x >= width || y >= height {
                        continue;
                    }
                    for &other in &scene.grid.cells[(x + y * width) as usize] {
                        let other = other as usize;
                        let apart = scene.floors[other].center - scene.floors[area].center;
                        let in_range =
                            apart.length_squared() <= scene.max_distance * scene.max_distance;
                        if in_range && !found.contains(&other) {
                            found.push(other);
                        }
                    }
                }
            }
            for i in (0..found.len()).rev() {
                if paired[area][found[i]] {
                    found[i] = found[found.len() - 1];
                    found.pop();
                }
            }
            let view = scene.in_view_of(area, &mut || false).unwrap();
            let mut stack = Vec::new();
            for &other in &found {
                if other == area {
                    stack.push((other as u32, 2));
                } else {
                    let (others, own) = scene.flags_of(area, other, &view);
                    if others != 0 {
                        stack.push((other as u32, others));
                    }
                    if own != 0 {
                        full[other].push((area as u32, own));
                    }
                }
                paired[area][other] = true;
                paired[other][area] = true;
            }
            while let Some(entry) = stack.pop() {
                full[area].push(entry);
            }
        }

        let mut sources: Vec<Option<usize>> = vec![None; count];
        let mut is_source = vec![false; count];
        let mut stored = full.clone();
        for area in 0..count {
            if is_source[area] {
                continue;
            }
            let mut best: Option<(usize, Vec<Entry>)> = None;
            for &neighbour in &neighbours[area] {
                let source = sources[neighbour].unwrap_or(neighbour);
                if source == area {
                    continue;
                }
                let (mine, theirs) = (&full[area], &full[source]);
                let mut delta: Vec<Entry> = mine
                    .iter()
                    .filter(|entry| !theirs.contains(entry))
                    .copied()
                    .collect();
                for &(other, _) in theirs {
                    if !mine.iter().any(|&(o, _)| o == other) {
                        delta.push((other, 0));
                    }
                }
                if best.as_ref().is_none_or(|(_, b)| delta.len() < b.len()) {
                    best = Some((source, delta));
                }
            }
            if let Some((source, delta)) = best.filter(|(_, delta)| delta.len() <= 64) {
                sources[area] = Some(source);
                is_source[source] = true;
                stored[area] = delta;
            }
        }
        let list = |(anchor, entries)| List { anchor, entries };
        let stored = sources.into_iter().zip(stored).map(list).collect();
        (full, stored)
    }

    #[test]
    fn lists_are_those_of_the_plain_procedure() {
        let (bsp, world, mesh, opts) = pillars();
        let pvs = bsp.pvs();
        let scene = scene(&mesh, &world, &pvs, &opts);
        let neighbours = neighbours(&mesh.areas);
        let (full, expected) = step_by_step(&scene, &neighbours);
        assert!(expected.iter().any(|l| l.anchor.is_some()));
        assert!(expected.iter().any(|l| l.entries.iter().any(|e| e.1 == 0)));
        for threads in [1, 3] {
            let lists = with_workers(threads, |workers| {
                scene.lists(&neighbours, &workers, &mut |_| Ok(()))
            });
            assert_eq!(lists.unwrap(), expected);
        }

        // With what they inherit, all of them say what they did before.
        for (area, list) in expected.iter().enumerate() {
            let mut seen: HashMap<u32, u8> = HashMap::new();
            if let Some(anchor) = list.anchor {
                assert_eq!(expected[anchor].anchor, None);
                seen.extend(full[anchor].iter().copied());
            }
            seen.extend(list.entries.iter().copied());
            seen.retain(|_, flags| *flags != 0);
            assert_eq!(seen, full[area].iter().copied().collect());
        }
    }

    /// Putting the lists together starts when all areas have been counted. Once for
    /// every 64 areas that get a neighbour picked, for every 64 lists, and more if
    /// it takes long.
    #[test]
    fn putting_the_lists_together_can_be_cancelled_anywhere() {
        let (bsp, world, mesh, opts) = pillars();
        let pvs = bsp.pvs();
        let scene = scene(&mesh, &world, &pvs, &opts);
        let neighbours = neighbours(&mesh.areas);
        let count = mesh.areas.len();
        // Fails at this many reports that all areas are done.
        let run = |allowed: usize| {
            let mut complete = 0;
            let mut tick = |done| {
                complete += usize::from(done == count);
                match complete > allowed {
                    true => Err(GenError::Cancelled),
                    false => Ok(()),
                }
            };
            let result = with_workers(2, |workers| scene.lists(&neighbours, &workers, &mut tick));
            (result, complete)
        };
        let batches = count.div_ceil(64);
        for allowed in 0..=2 * batches {
            let (result, complete) = run(allowed);
            assert!(matches!(result, Err(GenError::Cancelled)), "{allowed}");
            assert_eq!(complete, allowed + 1);
        }
        assert!(run(usize::MAX).0.is_ok());
    }

    /// `Scene::look` as the engine does it, sample by sample.
    fn plain_look(scene: &Scene, from: &Floor, to: &Floor) -> u8 {
        if scene.sweep_reaches(from, to) {
            return 2;
        }
        let samples = Samples::new(from, to, scene.eye);
        let mut flags = if scene.sees_part_of(samples.center, to) {
            3
        } else {
            0
        };
        for at in samples.all().each().filter(|&at| samples.counts(at)) {
            if flags == 1 {
                break;
            }
            if scene.sees_part_of(samples.at(at), to) {
                flags |= 1;
            } else {
                flags &= !2;
            }
        }
        flags
    }

    /// Compares every `step`th pair, and returns how often each result came up.
    fn compare_looks(scene: &Scene, step: usize) -> [usize; 4] {
        let count = scene.floors.len();
        let mut results = [0; 4];
        for i in (0..count * count).step_by(step) {
            let (from, to) = (&scene.floors[i / count], &scene.floors[i % count]);
            let look = scene.look(from, to);
            assert_eq!(
                look,
                plain_look(scene, from, to),
                "{} {}",
                i / count,
                i % count
            );
            results[usize::from(look)] += 1;
        }
        results
    }

    #[test]
    fn shortcuts_do_not_change_what_is_seen() {
        let (bsp, world, mesh, mut opts) = pillars();
        let results = compare_looks(&scene(&mesh, &world, &bsp.pvs(), &opts), 7);
        assert!(results[0] > 100 && results[3] > 100, "{results:?}");
        // Larger areas, with many samples each.
        opts.area_max_size = 16;
        let mesh = generate(&bsp, &world, &opts, &mut NoControl).unwrap().mesh;
        let results = compare_looks(&scene(&mesh, &world, &bsp.pvs(), &opts), 1);
        assert!(results.iter().sum::<usize>() > 400, "{results:?}");

        // Slopes, displacements and long distances.
        let Some(bytes) = crate::testmaps::real_map() else {
            return;
        };
        let bsp = Bsp::parse(&bytes).unwrap();
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        let opts = GenOptions::default();
        let mesh = generate(&bsp, &world, &opts, &mut NoControl).unwrap().mesh;
        let step = if cfg!(debug_assertions) { 211 } else { 1 };
        let results = compare_looks(&scene(&mesh, &world, &bsp.pvs(), &opts), step);
        assert!(results.iter().all(|&n| n > 0), "{results:?}");
    }

    #[test]
    fn a_brush_hides_only_what_every_eye_has_it_in_front_of() {
        let brush = Brush::from_box(vec3(-8., -100., 0.), vec3(8., 100., 100.), 1);
        let eyes = |x: f32, y: f32| {
            [(0., 0.), (50., 0.), (50., 50.), (0., 50.)].map(|(dx, dy)| vec3(x + dx, y + dy, 50.0))
        };
        let target = vec3(100.0, 0.0, 50.0);
        assert!(hides(&brush, &eyes(-100., -25.), target));
        // Over the top, and round the side for one of them: from (-100, 210) the
        // line is at y = 113 and 97 where the brush begins and ends.
        assert!(!hides(&brush, &eyes(-100., -25.), vec3(100., 0., 200.)));
        assert!(!hides(&brush, &eyes(-100., 180.), target));
        // All of them behind it, but some inside; and on the same side.
        assert!(!hides(&brush, &eyes(-50., -25.), target));
        assert!(!hides(&brush, &eyes(20., -25.), target));
    }

    /// Without the map's data, everything may be in view but from an area without
    /// samples.
    #[test]
    fn a_map_that_takes_too_long_to_search_is_treated_as_open() {
        let (mins, maxs) = (vec3(-500.0, -500.0, 0.0), vec3(500.0, 500.0, 300.0));
        let (bsp, world) = load(doorway().sealed(mins, maxs));
        let narrow = |mesh: &mut NavMesh| mesh.areas[3].se.x = mesh.areas[3].nw.x + 20.0;
        let run_within = |steps| {
            let mut mesh = tiles(&ROOMS);
            narrow(&mut mesh);
            let places = PlaceLimits {
                steps,
                ..PlaceLimits::ALL
            };
            let limits = Limits { places, ..LIMITS };
            let opts = GenOptions::default();
            let tick = &mut |_| Ok(());
            let vis_data = compute_within(&limits, &mut mesh, &world, &bsp, &opts, tick);
            (mesh, vis_data.unwrap())
        };
        // The map has a tree, but no visibility data to go with it. Six planes lead
        // to a leaf, with a box and 16 samples to look up for each of three areas.
        let (expected, vis_data) = run_within(usize::MAX);
        assert_eq!(vis_data, VisData::Missing);
        let (found, vis_data) = run_within(3 * 17 * 7);
        assert_eq!(vis_data, VisData::TooCostly);
        assert_eq!(found, expected);
    }

    #[test]
    fn finding_the_places_of_areas_can_be_cancelled() {
        let (bsp, world, mut mesh, opts) = pillars();
        for allowed in 0..3 {
            let mut reports = 0;
            let mut tick = |done| {
                assert_eq!(done, 0);
                reports += 1;
                match reports > allowed {
                    true => Err(GenError::Cancelled),
                    false => Ok(()),
                }
            };
            let result = compute_visibility(&mut mesh, &world, &bsp, &opts, &mut tick);
            assert!(matches!(result, Err(GenError::Cancelled)));
            assert_eq!(reports, allowed + 1);
        }
    }

    #[test]
    fn lists_that_would_take_too_much_memory_are_not_made() {
        let (bsp, world, mesh, opts) = pillars();
        let run_within = |list_bytes| {
            let limits = Limits {
                list_bytes,
                ..LIMITS
            };
            let mut mesh = mesh.clone();
            let tick = &mut |_| Ok(());
            compute_within(&limits, &mut mesh, &world, &bsp, &opts, tick).map(|_| mesh)
        };
        let done = run_within(usize::MAX).unwrap();
        let entries: usize = done.areas.iter().map(|a| a.visible.len()).sum();
        let bytes = entries * 8;
        assert_eq!(run_within(bytes).unwrap(), done);
        for limit in [bytes - 1, 1000, 0] {
            let result = run_within(limit);
            assert!(matches!(result, Err(GenError::TooMuchVisibility)));
        }
        let error = GenError::TooMuchVisibility.to_string();
        assert!(error.contains("more than 512 MB"), "{error}");
    }
}
