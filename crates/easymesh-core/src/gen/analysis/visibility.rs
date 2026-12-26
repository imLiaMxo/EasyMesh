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

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use glam::{vec3, Vec3};
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};

use super::Tick;
use crate::bsp::{Bsp, ClusterSet, Pvs};
use crate::collision::brush::{Brush, BrushSide};
use crate::collision::{TraceFilter, World, CONTENTS_MONSTER, CONTENTS_MOVEABLE, CONTENTS_SOLID};
use crate::gen::{GenError, GenOptions, GENERATION_STEP_SIZE};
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

/// How many areas are worked on before their results are put away.
const BATCH: usize = 64;
/// How often the calling thread reports while it waits for a batch.
const REPORT_INTERVAL: Duration = Duration::from_millis(100);

/// Fills in `visible` and `inherit_visibility_from` of every area.
pub(super) fn compute_visibility(
    mesh: &mut NavMesh,
    world: &World,
    bsp: &Bsp,
    opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    let scene = Scene::new(mesh, world, bsp.pvs(), opts);
    let anchors_of = neighbours(&mesh.areas);
    let mut compute = |pool: Option<&ThreadPool>| scene.lists(&anchors_of, pool, &mut *tick);
    // These threads have ended when the call returns.
    let on_pool = ThreadPoolBuilder::new()
        .num_threads(opts.threads)
        .build_scoped(|thread| thread.run(), |pool| compute(Some(pool)));
    let lists = match on_pool {
        Ok(lists) => lists?,
        // The system has no threads to give.
        Err(_) => compute(None)?,
    };

    let ids: Vec<u32> = mesh.areas.iter().map(|area| area.id).collect();
    for (area, list) in mesh.areas.iter_mut().zip(lists) {
        area.inherit_visibility_from = list.anchor.map_or(0, |anchor| ids[anchor]);
        area.visible = list.entries;
        for (seen, _) in &mut area.visible {
            *seen = ids[*seen as usize];
        }
    }
    tick(ids.len())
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

/// Buckets of areas by position. The order within a cell is that of the mesh, as
/// when the engine has loaded it from a file.
struct Grid {
    min: [f32; 2],
    size: [usize; 2],
    /// Row by row.
    cells: Vec<Vec<u32>>,
    /// The first cell that each area is in.
    first: Vec<[usize; 2]>,
}

impl Grid {
    const CELL_SIZE: f32 = 300.0;

    fn new(floors: &[Floor]) -> Grid {
        let min = floors
            .iter()
            .fold(Vec3::INFINITY, |min, floor| min.min(floor.nw));
        let max = floors
            .iter()
            .fold(Vec3::NEG_INFINITY, |max, floor| max.max(floor.se));
        let limit = crate::gen::MAX_COORD;
        let min = [min.x, min.y].map(|v| v.clamp(-limit, limit));
        let max = [max.x, max.y].map(|v| v.clamp(-limit, limit));
        let size = [0, 1].map(|i| ((max[i] - min[i]) / Self::CELL_SIZE) as usize + 1);
        let mut grid = Grid {
            min,
            size,
            cells: vec![Vec::new(); size[0] * size[1]],
            first: Vec::with_capacity(floors.len()),
        };
        for (i, floor) in floors.iter().enumerate() {
            let (first, last) = (grid.cell_at(floor.nw), grid.cell_at(floor.se));
            for row in first[1]..=last[1] {
                for column in first[0]..=last[0] {
                    grid.cells[column + row * size[0]].push(i as u32);
                }
            }
            grid.first.push(first);
        }
        grid
    }

    /// The column and row of the cell at `pos`, or of the nearest one.
    fn cell_at(&self, pos: Vec3) -> [usize; 2] {
        // The conversion turns negative numbers and NaN into 0.
        let index = |v: f32, i: usize| {
            (((v - self.min[i]) / Self::CELL_SIZE) as usize).min(self.size[i] - 1)
        };
        [index(pos.x, 0), index(pos.y, 1)]
    }

    /// The areas in the cells up to `reach` around `pos`, each once, in the order
    /// the engine comes across them.
    fn around(&self, pos: Vec3, reach: f32) -> impl Iterator<Item = u32> + '_ {
        let origin = self.cell_at(pos);
        let shift = (reach / Self::CELL_SIZE).ceil() as usize;
        let start = origin.map(|at| at.saturating_sub(shift));
        let end = [0, 1].map(|i| (origin[i] + shift).min(self.size[i] - 1));
        let cells = (start[0]..=end[0]).flat_map(move |x| (start[1]..=end[1]).map(move |y| [x, y]));
        cells.flat_map(move |[x, y]| {
            let cell = self.cells[x + y * self.size[0]].iter().copied();
            // An area in several cells counts where it is met first.
            cell.filter(move |&area| {
                let first = self.first[area as usize];
                [first[0].max(start[0]), first[1].max(start[1])] == [x, y]
            })
        })
    }
}

/// The flags of every area that one area has in its list, two bits each. Only
/// blocks of 32 areas with flags in them are kept, so this takes little memory
/// whether an area sees a few others or all of them.
#[derive(Clone, Default)]
struct Row {
    /// Ascending.
    blocks: Vec<u32>,
    bits: Vec<u64>,
}

const AREAS_PER_BLOCK: u32 = 32;
/// The lower bit of each pair.
const LOW_BITS: u64 = 0x5555_5555_5555_5555;

impl Row {
    /// Areas have to be added in ascending order.
    fn push(&mut self, area: u32, flags: u8) {
        let block = area / AREAS_PER_BLOCK;
        if self.blocks.last() != Some(&block) {
            self.blocks.push(block);
            self.bits.push(0);
        }
        if let Some(bits) = self.bits.last_mut() {
            *bits |= u64::from(flags) << (area % AREAS_PER_BLOCK * 2);
        }
    }

    /// The blocks that this or `other` has: the number of each, and the bits in
    /// both.
    fn zip<'a>(&'a self, other: &'a Row) -> impl Iterator<Item = (u32, u64, u64)> + 'a {
        let (mut mine, mut theirs) = (0, 0);
        std::iter::from_fn(move || {
            let heads = (self.blocks.get(mine), other.blocks.get(theirs));
            let block = match heads {
                (Some(&a), Some(&b)) => a.min(b),
                (Some(&only), None) | (None, Some(&only)) => only,
                (None, None) => return None,
            };
            let take = |row: &Row, at: &mut usize| {
                if row.blocks.get(*at) != Some(&block) {
                    return 0;
                }
                *at += 1;
                row.bits[*at - 1]
            };
            let a = take(self, &mut mine);
            Some((block, a, take(other, &mut theirs)))
        })
    }

    /// How many areas have other flags in `other`, or `None` if that is not below
    /// `limit`.
    fn count_differences(&self, other: &Row, limit: usize) -> Option<usize> {
        let mut count = 0;
        for (_, a, b) in self.zip(other) {
            count += marks(a ^ b).count_ones() as usize;
            if count >= limit {
                return None;
            }
        }
        (count < limit).then_some(count)
    }

    /// The areas with flags, ascending.
    fn entries(&self) -> Vec<Entry> {
        let blocks = self.blocks.iter().zip(&self.bits);
        blocks
            .flat_map(|(&block, &bits)| entries_in(block, bits, marks(bits)))
            .collect()
    }

    /// The areas whose flags are not those in `other`, ascending: those with
    /// flags here, then those with flags only in `other`.
    fn differences(&self, other: &Row) -> (Vec<Entry>, Vec<Entry>) {
        let (mut changed, mut gone) = (Vec::new(), Vec::new());
        for (block, a, b) in self.zip(other) {
            let differs = marks(a ^ b);
            changed.extend(entries_in(block, a, differs & marks(a)));
            gone.extend(entries_in(block, a, differs & !marks(a)));
        }
        (changed, gone)
    }
}

/// The lower bit of each pair that is not zero.
fn marks(bits: u64) -> u64 {
    (bits | bits >> 1) & LOW_BITS
}

/// The areas of a block that are in `marked`, with their flags in `bits`.
fn entries_in(block: u32, bits: u64, mut marked: u64) -> impl Iterator<Item = Entry> {
    std::iter::from_fn(move || {
        let at = (marked != 0).then(|| marked.trailing_zeros())?;
        marked &= marked - 1;
        let flags = (bits >> at) as u8 & (POTENTIALLY | COMPLETELY);
        Some((block * AREAS_PER_BLOCK + at / 2, flags))
    })
}

/// The position of an area in the mesh, and its flags.
type Entry = (u32, u8);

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

/// Asked now and then by whoever takes long: whether to stop.
type Stop<'a> = &'a mut dyn FnMut() -> bool;

struct Scene<'a> {
    world: &'a World,
    pvs: Pvs<'a>,
    floors: Vec<Floor>,
    grid: Grid,
    /// The clusters of the map that each area is in, at eye height.
    clusters: Vec<Vec<u16>>,
    /// From the ground up to the eyes.
    eye: Vec3,
    max_distance: f32,
}

impl<'a> Scene<'a> {
    fn new(mesh: &NavMesh, world: &'a World, pvs: Pvs<'a>, opts: &GenOptions) -> Scene<'a> {
        let floors: Vec<Floor> = mesh.areas.iter().map(Floor::new).collect();
        let eye = vec3(0.0, 0.0, 0.75 * opts.hull.height);
        let clusters_of = |floor: &Floor| {
            let (mins, maxs) = floor.bounds(eye);
            pvs.clusters_in(mins, maxs)
        };
        Scene {
            world,
            pvs,
            grid: Grid::new(&floors),
            clusters: floors.iter().map(clusters_of).collect(),
            floors,
            eye,
            max_distance: opts.max_view_distance,
        }
    }

    /// What to store with each area. `neighbours` are the areas that each area
    /// leads to.
    fn lists(
        &self,
        neighbours: &[Vec<usize>],
        pool: Option<&ThreadPool>,
        tick: Tick,
    ) -> Result<Vec<List>, GenError> {
        let count = self.floors.len();
        let batches = || (0..count).step_by(BATCH).map(|i| i..(i + BATCH).min(count));

        let mut rows = vec![Row::default(); count];
        for batch in batches() {
            let mut report = || tick(batch.start);
            let found = map(pool, batch.clone(), &mut report, &|i, stop| {
                self.pairs_of(i, stop)
            })?;
            // An area gets those before it first, in order, and then itself and
            // those after it.
            for (i, pairs) in batch.clone().zip(found) {
                for pair in pairs {
                    rows[i].push(pair.other, pair.other_flags);
                    if pair.other as usize != i {
                        rows[pair.other as usize].push(i as u32, pair.own_flags);
                    }
                }
            }
            tick(batch.end)?;
        }

        let anchors = choose_anchors(&rows, neighbours);
        let mut lists = Vec::with_capacity(count);
        for batch in batches() {
            let found = map(pool, batch, &mut || tick(count), &|i, _| {
                Some(self.list_of(i, &rows, anchors[i]))
            })?;
            lists.extend(found);
        }
        Ok(lists)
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
        let floor = &self.floors[area];
        let seen = {
            let samples = Samples::anywhere(floor, self.eye);
            let eyes = samples.all().each().map(|at| samples.at(at));
            self.pvs.seen_from(eyes)
        };
        let mut pairs = Vec::new();
        for other in self.unpaired(area) {
            if stop() {
                return None;
            }
            let (other_flags, own_flags) = if other as usize == area {
                (COMPLETELY, 0)
            } else {
                self.flags_of(area, other as usize, &seen)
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
    /// Either both are 0 or neither is. `seen` is what may be seen from `area`.
    fn flags_of(&self, area: usize, other: usize, seen: &ClusterSet) -> (u8, u8) {
        let mut clusters = self.clusters[other].iter();
        if !clusters.any(|&cluster| seen.contains(cluster)) {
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
fn choose_anchors(rows: &[Row], neighbours: &[Vec<usize>]) -> Vec<Option<usize>> {
    let mut anchors: Vec<Option<usize>> = vec![None; rows.len()];
    let mut is_picked = vec![false; rows.len()];
    for (area, neighbours) in neighbours.iter().enumerate() {
        if is_picked[area] {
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
        if let Some(anchor) = best {
            anchors[area] = Some(anchor);
            is_picked[anchor] = true;
        }
    }
    anchors
}

/// As the engine does it, but for the last bits: those depend on the processor
/// there, which estimates the root.
fn normalize(v: Vec3) -> Vec3 {
    v * (1.0 / (v.length_squared() + 1.0e-10).sqrt())
}

/// Runs `work` for every number in `range`, on the threads of `pool` or else on
/// this one, and gives the results in order. Meanwhile it calls `report` every
/// now and then. If that fails, `work` is told to stop and has to return `None`
/// soon, which it must not do otherwise.
fn map<T: Send>(
    pool: Option<&ThreadPool>,
    range: Range<usize>,
    report: &mut dyn FnMut() -> Result<(), GenError>,
    work: &(dyn Fn(usize, Stop) -> Option<T> + Sync),
) -> Result<Vec<T>, GenError> {
    let mut outcome = Ok(());
    let Some(pool) = pool else {
        let mut reported = Instant::now();
        let mut stop = || {
            if outcome.is_ok() && reported.elapsed() >= REPORT_INTERVAL {
                outcome = report();
                reported = Instant::now();
            }
            outcome.is_err()
        };
        let results = range.map(|i| work(i, &mut stop)).collect::<Option<_>>();
        return outcome.and(results.ok_or(GenError::Cancelled));
    };

    let is_stopped = AtomicBool::new(false);
    let mut results = None;
    pool.in_place_scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let is_stopped = &is_stopped;
        scope.spawn(move |_| {
            let one = |i| work(i, &mut || is_stopped.load(Ordering::Relaxed));
            let all: Option<Vec<T>> = range.into_par_iter().map(one).collect();
            // The receiver is there until this scope ends.
            let _ = sender.send(all);
        });
        loop {
            match receiver.recv_timeout(REPORT_INTERVAL) {
                Ok(all) => {
                    results = all;
                    break;
                }
                // A thread panicked, which the scope passes on.
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if outcome.is_ok() => {
                    outcome = report();
                    is_stopped.store(outcome.is_err(), Ordering::Relaxed);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    });
    outcome.and(results.ok_or(GenError::Cancelled))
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
    /// block them does not, nor does a closed door.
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
        let door = [("classname", "func_door")];
        let solid = [(wall.0, wall.1, CONTENTS_SOLID)];
        assert!(!sees(MapBuilder::new().brush_entity(&door, &solid)));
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

    /// The flags that `row` holds for the areas from 0 on.
    fn row(flags: impl IntoIterator<Item = u8>) -> Row {
        let mut row = Row::default();
        for (area, flags) in flags.into_iter().enumerate().filter(|(_, f)| *f != 0) {
            row.push(area as u32, flags);
        }
        row
    }

    #[test]
    fn rows_keep_and_compare_flags() {
        let a = row((0..200).map(|i| (i % 4) as u8));
        let b = row((0..150).map(|i| if i == 77 { 3 } else { (i % 4) as u8 }));
        assert_eq!(a.entries().len(), 150);
        assert_eq!(a.entries()[..4], [(1, 1), (2, 2), (3, 3), (5, 1)]);
        let (changed, gone) = b.differences(&a);
        assert_eq!(changed, [(77, 3)]);
        let expected = (150..200).filter(|i| i % 4 != 0).map(|i| (i, 0));
        assert_eq!(gone, expected.collect::<Vec<_>>());
        let count = 1 + gone.len();
        assert_eq!(a.count_differences(&b, count + 1), Some(count));
        assert_eq!(a.count_differences(&b, count), None);
    }

    #[test]
    fn up_to_64_differences_are_worth_it() {
        for (extra, expected) in [(64, Some(1)), (65, None)] {
            let rows = [row(vec![1; 100]), row(vec![1; 100 + extra])];
            assert_eq!(choose_anchors(&rows, &[vec![1], vec![]]), [expected, None]);
        }
    }

    #[test]
    fn anchors_never_form_chains() {
        let rows = vec![row([1]); 4];
        // 0 takes its first neighbour. 1 is taken, so it has to stay complete. 2
        // leads to 0 only, so it uses what 0 uses, and so does 3 through 2.
        let neighbours = [vec![1, 2], vec![0, 2], vec![0], vec![2]];
        let expected = [Some(1), None, Some(1), Some(1)];
        assert_eq!(choose_anchors(&rows, &neighbours), expected);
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
            let shift = (scene.max_distance / 300.0).ceil() as i32;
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
            let samples = Samples::anywhere(&scene.floors[area], scene.eye);
            let eyes = samples.all().each().map(|at| samples.at(at));
            let seen = scene.pvs.seen_from(eyes);
            let mut stack = Vec::new();
            for &other in &found {
                if other == area {
                    stack.push((other as u32, 2));
                } else {
                    let (others, own) = scene.flags_of(area, other, &seen);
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
        let scene = Scene::new(&mesh, &world, bsp.pvs(), &opts);
        let neighbours = neighbours(&mesh.areas);
        let (full, expected) = step_by_step(&scene, &neighbours);
        assert!(expected.iter().any(|l| l.anchor.is_some()));
        assert!(expected.iter().any(|l| l.entries.iter().any(|e| e.1 == 0)));
        // Without a pool too.
        let lists = scene.lists(&neighbours, None, &mut |_| Ok(())).unwrap();
        assert_eq!(lists, expected);
        let pool = ThreadPoolBuilder::new().num_threads(3).build().unwrap();
        let lists = scene.lists(&neighbours, Some(&pool), &mut |_| Ok(()));
        assert_eq!(lists.unwrap(), expected);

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
        let results = compare_looks(&Scene::new(&mesh, &world, bsp.pvs(), &opts), 7);
        assert!(results[0] > 100 && results[3] > 100, "{results:?}");
        // Larger areas, with many samples each.
        opts.area_max_size = 16;
        let mesh = generate(&bsp, &world, &opts, &mut NoControl).unwrap().mesh;
        let results = compare_looks(&Scene::new(&mesh, &world, bsp.pvs(), &opts), 1);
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
        let results = compare_looks(&Scene::new(&mesh, &world, bsp.pvs(), &opts), step);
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

    /// Work that would never end by itself.
    #[test]
    fn a_failed_report_stops_the_work_under_way() {
        let pool = ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        for pool in [None, Some(&pool)] {
            let start = Instant::now();
            let mut reports = 0;
            let mut report = || {
                reports += 1;
                match reports {
                    1 => Ok(()),
                    _ => Err(GenError::Cancelled),
                }
            };
            let work = |_: usize, stop: Stop| -> Option<()> {
                while !stop() {
                    std::thread::yield_now();
                }
                None
            };
            let result = map(pool, 0..8, &mut report, &work);
            assert!(matches!(result, Err(GenError::Cancelled)));
            assert_eq!(reports, 2);
            assert!(start.elapsed() < Duration::from_secs(5));
        }
    }
}
