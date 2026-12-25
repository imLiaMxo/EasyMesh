//! Areas while they are being built: their shape, their links, and the edits
//! that merging, splitting and refining are made of.

use glam::{vec3, Vec3};

use super::node::{NodeId, NodeStore};
use super::options::GenOptions;
use super::sample::get_ground_height;
use super::GENERATION_STEP_SIZE;
use crate::collision::World;
use crate::nav::{Corner, Dir, NavArea, NavAttr};

/// In index order.
pub(super) const CORNERS: [Corner; 4] = [
    Corner::NorthWest,
    Corner::NorthEast,
    Corner::SouthEast,
    Corner::SouthWest,
];

/// A rectangle, seen from above, whose corners each have their own height.
///
/// Arrays of links are indexed by [`Dir`]. `AreaStore` keeps them in step with
/// those of other areas, so change them only through it.
#[derive(Clone, Debug)]
pub struct Area {
    pub id: u32,
    pub attributes: NavAttr,
    pub nw: Vec3,
    pub se: Vec3,
    pub ne_z: f32,
    pub sw_z: f32,
    /// The areas each side leads to, in the order they were connected.
    pub connect: [Vec<u32>; 4],
    /// The areas that lead to each side of this one without a link back.
    pub incoming: [Vec<u32>; 4],
    pub ladders_up: Vec<u32>,
    pub ladders_down: Vec<u32>,
    /// The sampled nodes at the corners, indexed by [`Corner`]. Either all are
    /// set or none, except while a merge is being prepared.
    pub corner_nodes: [Option<NodeId>; 4],
}

impl Area {
    pub fn corner(&self, c: Corner) -> Vec3 {
        match c {
            Corner::NorthWest => self.nw,
            Corner::NorthEast => vec3(self.se.x, self.nw.y, self.ne_z),
            Corner::SouthEast => self.se,
            Corner::SouthWest => vec3(self.nw.x, self.se.y, self.sw_z),
        }
    }

    /// Halfway between the north-west and south-east corners.
    pub fn center(&self) -> Vec3 {
        (self.nw + self.se) / 2.0
    }

    pub fn size_x(&self) -> f32 {
        self.se.x - self.nw.x
    }

    pub fn size_y(&self) -> f32 {
        self.se.y - self.nw.y
    }

    /// Whether the area was built from nodes and still matches them.
    pub fn has_nodes(&self) -> bool {
        self.corner_nodes.iter().any(Option::is_some)
    }

    /// The height at (x, y), or at the nearest edge if that is outside.
    pub fn get_z(&self, x: f32, y: f32) -> f32 {
        let (width, length) = (self.size_x(), self.size_y());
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

    /// The heights of the lowest and the highest corner.
    pub fn z_range(&self) -> (f32, f32) {
        let heights = [self.nw.z, self.ne_z, self.se.z, self.sw_z];
        let low = heights.into_iter().fold(f32::INFINITY, f32::min);
        let high = heights.into_iter().fold(f32::NEG_INFINITY, f32::max);
        (low, high)
    }

    /// Whether (x, y) is inside or on the edge.
    pub fn contains_xy(&self, x: f32, y: f32) -> bool {
        self.contains_xy_within(x, y, 0.0)
    }

    fn contains_xy_within(&self, x: f32, y: f32, tolerance: f32) -> bool {
        x + tolerance >= self.nw.x
            && x - tolerance <= self.se.x
            && y + tolerance >= self.nw.y
            && y - tolerance <= self.se.y
    }

    /// Whether the areas share more than an edge, seen from above.
    pub fn overlaps_xy(&self, other: &Area) -> bool {
        self.overlaps_in_x(other) && self.overlaps_in_y(other)
    }

    fn overlaps_in_x(&self, other: &Area) -> bool {
        other.nw.x < self.se.x && other.se.x > self.nw.x
    }

    fn overlaps_in_y(&self, other: &Area) -> bool {
        other.nw.y < self.se.y && other.se.y > self.nw.y
    }

    /// The surface normal at the north-west corner, or at the south-east one.
    pub fn normal(&self, at_south_east: bool) -> Vec3 {
        let (corner, x_side, y_side) = if at_south_east {
            (self.se, self.sw_z, self.ne_z)
        } else {
            (self.nw, self.ne_z, self.sw_z)
        };
        let sign = if at_south_east { -1.0 } else { 1.0 };
        let along_x = vec3(sign * self.size_x(), 0.0, x_side - corner.z);
        let along_y = vec3(0.0, sign * self.size_y(), y_side - corner.z);
        let normal = along_x.cross(along_y);
        // The engine normalizes this way; an area without a surface gets zero.
        normal * (1.0 / (normal.length() + f32::EPSILON))
    }

    fn on_displacement(&self, nodes: &NodeStore) -> bool {
        let mut corners = self.corner_nodes.iter().flatten();
        corners.any(|&node| nodes.get(node).on_displacement)
    }

    /// How alike two normals have to be to count as the same slope.
    fn slope_limit(&self, nodes: &NodeStore, opts: &GenOptions) -> f32 {
        if self.on_displacement(nodes) {
            opts.coplanar_slope_limit_displacement
        } else {
            opts.coplanar_slope_limit
        }
    }

    /// Whether opposite corners slope nearly the same way.
    pub fn is_flat(&self, nodes: &NodeStore, opts: &GenOptions) -> bool {
        self.normal(false).dot(self.normal(true)) > self.slope_limit(nodes, opts)
    }

    /// Whether the areas slope nearly the same way. The heights are not
    /// compared. The limit depends on this area only, so swapping the two can
    /// change the answer.
    pub fn is_coplanar(&self, other: &Area, nodes: &NodeStore, opts: &GenOptions) -> bool {
        let acceptable = |area: &Area| area.on_displacement(nodes) || area.is_flat(nodes, opts);
        acceptable(self)
            && acceptable(other)
            && self.normal(false).dot(other.normal(false)) > self.slope_limit(nodes, opts)
    }

    fn closest_point(&self, pos: Vec3) -> Vec3 {
        // Not `clamp`, which panics on an area that is inside out.
        let x = pos.x.max(self.nw.x).min(self.se.x);
        let y = pos.y.max(self.nw.y).min(self.se.y);
        vec3(x, y, self.get_z(x, y))
    }
}

/// Buckets of areas by position, to find them quickly.
///
/// The order within a cell is the order the areas were added in, which decides
/// between areas that are equally good answers.
#[derive(Clone, Debug, Default)]
struct Grid {
    min_x: f32,
    min_y: f32,
    size_x: usize,
    size_y: usize,
    /// Row by row. Empty until the grid is first built.
    cells: Vec<Vec<u32>>,
}

impl Grid {
    const CELL_SIZE: f32 = 300.0;
    /// The furthest a map can reach from the origin.
    const MAX_COORD: f32 = 16384.0;

    fn new(min_x: f32, max_x: f32, min_y: f32, max_y: f32) -> Grid {
        let finite = [min_x, max_x, min_y, max_y].iter().all(|v| v.is_finite());
        let extent = |min: f32, max: f32| {
            if !finite {
                return (0.0, 1);
            }
            let min = min.clamp(-Self::MAX_COORD, Self::MAX_COORD);
            let max = max.clamp(min, Self::MAX_COORD);
            (min, ((max - min) / Self::CELL_SIZE) as usize + 1)
        };
        let (min_x, size_x) = extent(min_x, max_x);
        let (min_y, size_y) = extent(min_y, max_y);
        Grid {
            min_x,
            min_y,
            size_x,
            size_y,
            cells: vec![Vec::new(); size_x * size_y],
        }
    }

    /// The column and row of the cell at (x, y), or of the nearest one.
    fn cell_at(&self, x: f32, y: f32) -> (usize, usize) {
        // The conversion turns negative numbers and NaN into 0.
        let index = |v: f32, min: f32, size: usize| {
            (((v - min) / Self::CELL_SIZE) as usize).min(size.saturating_sub(1))
        };
        (
            index(x, self.min_x, self.size_x),
            index(y, self.min_y, self.size_y),
        )
    }

    fn cell(&self, column: usize, row: usize) -> &[u32] {
        &self.cells[column + row * self.size_x]
    }

    fn for_each_cell_under(&mut self, area: &Area, mut edit: impl FnMut(&mut Vec<u32>)) {
        if self.cells.is_empty() {
            return;
        }
        let (first_column, first_row) = self.cell_at(area.nw.x, area.nw.y);
        let (last_column, last_row) = self.cell_at(area.se.x, area.se.y);
        for row in first_row..=last_row {
            for column in first_column..=last_column {
                edit(&mut self.cells[column + row * self.size_x]);
            }
        }
    }

    fn add(&mut self, area: &Area) {
        self.for_each_cell_under(area, |cell| cell.push(area.id));
    }

    fn remove(&mut self, area: &Area) {
        self.for_each_cell_under(area, |cell| remove_from(cell, area.id));
    }
}

/// Every area, oldest first.
///
/// New areas always go at the end and get the next id, so the order is that of
/// the ids. Ids start at 1 and are not used again.
///
/// Methods that take an id panic if there is no such area.
#[derive(Clone, Debug, Default)]
pub struct AreaStore {
    /// The area with id `n` is at `n - 1`; removed ones leave a gap.
    slots: Vec<Option<Area>>,
    grid: Grid,
}

impl AreaStore {
    /// Adds an area. It can be looked up by position at once if the grid has
    /// been built, else after `rebuild_grid`.
    pub fn create(&mut self, nw: Vec3, ne: Vec3, se: Vec3, sw: Vec3) -> u32 {
        let id = self.push(nw, se, ne.z, sw.z);
        self.add_to_grid(id);
        id
    }

    fn push(&mut self, nw: Vec3, se: Vec3, ne_z: f32, sw_z: f32) -> u32 {
        let id = self.next_id();
        self.slots.push(Some(Area {
            id,
            attributes: NavAttr::empty(),
            nw,
            se,
            ne_z,
            sw_z,
            connect: Default::default(),
            incoming: Default::default(),
            ladders_up: Vec::new(),
            ladders_down: Vec::new(),
            corner_nodes: [None; 4],
        }));
        id
    }

    fn find(&self, id: u32) -> Option<&Area> {
        self.slots.get((id as usize).checked_sub(1)?)?.as_ref()
    }

    pub fn get(&self, id: u32) -> &Area {
        self.find(id).expect("the area exists")
    }

    pub fn get_mut(&mut self, id: u32) -> &mut Area {
        (id as usize)
            .checked_sub(1)
            .and_then(|slot| self.slots.get_mut(slot)?.as_mut())
            .expect("the area exists")
    }

    /// Gives an area other corners. Its links, flags and nodes stay.
    ///
    /// As in the engine, it becomes the last in every grid cell it is in, even
    /// in those it was in before, so an equally good area is now found first.
    pub fn reshape(&mut self, id: u32, nw: Vec3, ne: Vec3, se: Vec3, sw: Vec3) {
        let mut area = self.get(id).clone();
        self.grid.remove(&area);
        area.nw = nw;
        area.se = se;
        area.ne_z = ne.z;
        area.sw_z = sw.z;
        self.grid.add(&area);
        *self.get_mut(id) = area;
    }

    /// Removes an area and every link to it.
    pub fn remove(&mut self, id: u32) {
        for other in self.linked(id) {
            let other = self.get_mut(other);
            for list in other.connect.iter_mut().chain(&mut other.incoming) {
                remove_from(list, id);
            }
        }
        if let Some(area) = self.slots[id as usize - 1].take() {
            self.grid.remove(&area);
        }
    }

    /// The ids of all areas, oldest first.
    pub fn ids(&self) -> Vec<u32> {
        self.areas().map(|area| area.id).collect()
    }

    /// The id that the next area will get.
    pub(super) fn next_id(&self) -> u32 {
        self.slots.len() as u32 + 1
    }

    /// The ids of the areas from this one on, oldest first. Unlike `ids`, this
    /// does not go through the older ones.
    pub(super) fn ids_from(&self, first: u32) -> impl Iterator<Item = u32> + '_ {
        let newer = self.slots.get(first as usize - 1..);
        newer.into_iter().flatten().flatten().map(|area| area.id)
    }

    fn areas(&self) -> impl Iterator<Item = &Area> {
        self.slots.iter().flatten()
    }

    /// The areas with a link to or from this one, oldest first.
    pub(super) fn linked(&self, id: u32) -> Vec<u32> {
        let area = self.get(id);
        let lists = area.connect.iter().chain(&area.incoming);
        let mut linked: Vec<u32> = lists.flatten().copied().collect();
        linked.sort_unstable();
        linked.dedup();
        linked
    }

    /// Makes the `dir` side of `from` lead to `to`. Does nothing if it already
    /// does, or if they are the same area.
    pub fn connect(&mut self, from: u32, to: u32, dir: Dir) {
        if from == to {
            return;
        }
        let (out, back) = (dir as usize, dir.opposite() as usize);
        let source = self.get_mut(from);
        if source.connect[out].contains(&to) {
            return;
        }
        source.connect[out].push(to);
        remove_from(&mut source.incoming[out], to);
        if !self.get(to).connect[back].contains(&from) {
            self.add_incoming(to, from, dir.opposite());
        }
    }

    /// Notes that `source` leads to the `side` of `id` but not back.
    fn add_incoming(&mut self, id: u32, source: u32, side: Dir) {
        let list = &mut self.get_mut(id).incoming[side as usize];
        if !list.contains(&source) {
            list.push(source);
        }
    }

    /// Removes the links from `from` to `to`, leaving those the other way.
    ///
    /// As in the engine, this stops at the first side, from the north round,
    /// whose link was not returned. Two areas are rarely linked on more than
    /// one side.
    pub fn disconnect(&mut self, from: u32, to: u32) {
        for dir in Dir::ALL {
            let links = &mut self.get_mut(from).connect[dir as usize];
            if !links.contains(&to) {
                continue;
            }
            remove_from(links, to);
            if self.is_connected(to, from, Some(dir.opposite())) {
                self.add_incoming(from, to, dir);
            } else {
                let incoming = &mut self.get_mut(to).incoming[dir.opposite() as usize];
                remove_from(incoming, from);
                return;
            }
        }
    }

    /// Whether `from` leads to `to` in this direction, or in any. An area is
    /// always connected to itself. Ladders are not considered.
    pub fn is_connected(&self, from: u32, to: u32, dir: Option<Dir>) -> bool {
        let connect = &self.get(from).connect;
        from == to
            || match dir {
                Some(dir) => connect[dir as usize].contains(&to),
                None => connect.iter().any(|list| list.contains(&to)),
            }
    }

    /// Fits the grid to the areas there are now.
    pub fn rebuild_grid(&mut self) {
        let limits = [f32::INFINITY, f32::NEG_INFINITY];
        let ([mut min_x, mut max_x], [mut min_y, mut max_y]) = (limits, limits);
        for area in self.areas() {
            min_x = min_x.min(area.nw.x);
            max_x = max_x.max(area.se.x);
            min_y = min_y.min(area.nw.y);
            max_y = max_y.max(area.se.y);
        }
        self.grid = Grid::new(min_x, max_x, min_y, max_y);
        for area in self.slots.iter().flatten() {
            self.grid.add(area);
        }
    }

    fn add_to_grid(&mut self, id: u32) {
        let area = self.slots[id as usize - 1].as_ref();
        self.grid.add(area.expect("the area exists"));
    }

    fn areas_in_cell(&self, column: usize, row: usize) -> impl Iterator<Item = &Area> {
        let ids = self.grid.cell(column, row).iter();
        ids.filter_map(|&id| self.find(id))
    }

    /// The highest area at or below `pos`, but no more than `beneath_limit`
    /// below. One up to 5 above still counts.
    ///
    /// Merged areas can be missed: see [`AreaStore::merge`].
    pub fn area_at(&self, pos: Vec3, beneath_limit: f32) -> Option<u32> {
        const MAX_ABOVE: f32 = 5.0;

        if self.grid.cells.is_empty() {
            return None;
        }
        let (column, row) = self.grid.cell_at(pos.x, pos.y);
        let mut best = None;
        let mut best_z = -99_999_999.9_f32;
        for area in self.areas_in_cell(column, row) {
            if !area.contains_xy(pos.x, pos.y) {
                continue;
            }
            let z = area.get_z(pos.x, pos.y);
            let in_reach = z <= pos.z + MAX_ABOVE && z >= pos.z - beneath_limit;
            if in_reach && z > best_z {
                best = Some(area.id);
                best_z = z;
            }
        }
        best
    }

    /// Whether `pos` is on or above this area with no other in between. It may
    /// also be up to `step_height` below the area.
    ///
    /// Only areas whose heights overlap those of this one, corner to corner, can
    /// be in between. A floor well above it does not count.
    pub fn is_first_below(&self, id: u32, pos: Vec3, step_height: f32) -> bool {
        let area = self.get(id);
        let z = area.get_z(pos.x, pos.y);
        if !area.contains_xy(pos.x, pos.y) || z - step_height > pos.z {
            return false;
        }
        if self.grid.cells.is_empty() {
            return true;
        }
        let high = area.z_range().1;
        let is_between = |other: &Area| {
            let other_low = other.z_range().0;
            let other_z = other.get_z(pos.x, pos.y);
            other.id != id
                && high >= other_low
                && other.contains_xy(pos.x, pos.y)
                && other_z <= pos.z
                && other_z > z
        };
        let (first_column, first_row) = self.grid.cell_at(area.nw.x, area.nw.y);
        let (last_column, last_row) = self.grid.cell_at(area.se.x, area.se.y);
        !(first_column..=last_column).any(|column| {
            (first_row..=last_row).any(|row| self.areas_in_cell(column, row).any(is_between))
        })
    }

    /// The area with the point closest to `pos`, less than `max_dist` away.
    /// `None` if there is no ground at `pos`.
    ///
    /// Height counts like any other distance, so this can be on another floor.
    /// The grid is searched in rings, going one past the first that has an
    /// area. Merged areas can be missed: see [`AreaStore::merge`].
    pub fn nearest_area(
        &self,
        world: &World,
        pos: Vec3,
        max_dist: f32,
        opts: &GenOptions,
    ) -> Option<u32> {
        if self.grid.cells.is_empty() {
            return None;
        }
        get_ground_height(world, opts, pos)?;

        let (origin_x, origin_y) = self.grid.cell_at(pos.x, pos.y);
        let (size_x, size_y) = (self.grid.size_x, self.grid.size_y);
        // Rings beyond the whole grid are empty.
        let mut last_ring = ((max_dist / Grid::CELL_SIZE).ceil() as usize).min(size_x.max(size_y));
        let mut nearest = None;
        let mut nearest_sq = max_dist * max_dist;
        let mut ring = 0;
        while ring <= last_ring {
            for x in origin_x.saturating_sub(ring)..=(origin_x + ring).min(size_x - 1) {
                for y in origin_y.saturating_sub(ring)..=(origin_y + ring).min(size_y - 1) {
                    if x.abs_diff(origin_x) < ring && y.abs_diff(origin_y) < ring {
                        continue;
                    }
                    for area in self.areas_in_cell(x, y) {
                        let distance_sq = (area.closest_point(pos) - pos).length_squared();
                        if distance_sq < nearest_sq {
                            nearest_sq = distance_sq;
                            nearest = Some(area.id);
                            last_ring = ring + 1;
                        }
                    }
                }
            }
            ring += 1;
        }
        nearest
    }

    /// Cuts an area in two: at y = `edge` into a north and a south half if
    /// `split_along_x`, else at x = `edge` into a west and an east half.
    /// `None` if that is within 1 of an outer edge.
    ///
    /// The halves are both new areas, returned in that order, and the original
    /// is gone. Each keeps the links to areas it still borders on. As in the
    /// engine, one-way links into a side that leads nowhere itself are lost.
    ///
    /// If the area has nodes, so do the halves, and their corners get the
    /// heights of those nodes.
    pub fn split(
        &mut self,
        id: u32,
        split_along_x: bool,
        edge: f32,
        nodes: &mut NodeStore,
        world: &World,
        opts: &GenOptions,
    ) -> Option<(u32, u32)> {
        /// Neither half may be thinner than this.
        const MIN_SIZE: f32 = 1.0;

        let original = self.get(id).clone();
        let (nw, se) = (original.nw, original.se);
        let (low, high) = if split_along_x {
            (nw.y, se.y)
        } else {
            (nw.x, se.x)
        };
        let fits = edge > low + MIN_SIZE && edge < high - MIN_SIZE;
        if !fits {
            return None;
        }

        let on_surface = |x: f32, y: f32| vec3(x, y, original.get_z(x, y));
        let (alpha_se, beta_nw, dir) = if split_along_x {
            (on_surface(se.x, edge), on_surface(nw.x, edge), Dir::South)
        } else {
            (on_surface(edge, se.y), on_surface(edge, nw.y), Dir::East)
        };
        let mut half = |nw: Vec3, se: Vec3| {
            let (ne_z, sw_z) = (original.get_z(se.x, nw.y), original.get_z(nw.x, se.y));
            self.push(nw, se, ne_z, sw_z)
        };
        let alpha = half(nw, alpha_se);
        let beta = half(beta_nw, se);
        self.connect(alpha, beta, dir);
        self.connect(beta, alpha, dir.opposite());
        self.finish_half(&original, alpha, dir, nodes);
        self.finish_half(&original, beta, dir.opposite(), nodes);

        // The engine only does this when an area is split by hand, never while
        // generating. Here it is an option.
        if opts.split_place_on_ground {
            self.place_on_ground(alpha, world, opts);
            self.place_on_ground(beta, world, opts);
        }

        // Generation connects ladders after the last split, so there are none
        // yet. The engine would give each to the nearer half.
        let first = self.get_mut(alpha);
        first.ladders_up = original.ladders_up;
        first.ladders_down = original.ladders_down;

        self.remove(id);
        Some((alpha, beta))
    }

    /// Gives `half` what it inherits from the area it was cut from. `inner` is
    /// the side it was cut on.
    fn finish_half(&mut self, original: &Area, half: u32, inner: Dir, nodes: &mut NodeStore) {
        self.get_mut(half).attributes = original.attributes;

        for dir in Dir::ALL {
            let linked = &original.connect[dir as usize];
            if dir == inner || linked.is_empty() {
                continue;
            }
            for &other in linked {
                if self.borders(half, other, dir) {
                    self.connect(half, other, dir);
                    if self.is_connected(other, original.id, Some(dir.opposite())) {
                        self.connect(other, half, dir.opposite());
                    }
                }
            }
            for &other in &original.incoming[dir as usize] {
                if self.borders(half, other, dir) {
                    self.connect(other, half, dir.opposite());
                }
            }
        }

        self.add_to_grid(half);

        if let Some(corners) = nodes_of_half(original, self.get(half), inner, nodes) {
            assign_nodes(corners, half, nodes);
            let [nw_z, ne_z, se_z, sw_z] = corners.map(|node| nodes.get(node).pos.z);
            let half = self.get_mut(half);
            half.corner_nodes = corners.map(Some);
            half.nw.z = nw_z;
            half.ne_z = ne_z;
            half.se.z = se_z;
            half.sw_z = sw_z;
        }
    }

    /// Whether `other`, on the `dir` side, is next to some of `id`.
    fn borders(&self, id: u32, other: u32, dir: Dir) -> bool {
        let (area, other) = (self.get(id), self.get(other));
        match dir {
            Dir::North | Dir::South => area.overlaps_in_x(other),
            Dir::East | Dir::West => area.overlaps_in_y(other),
        }
    }

    /// Makes one area of two that line up. `keep` grows, gets the links, flags
    /// and ladders of `absorb`, and `absorb` is gone. Returns `false`, having
    /// changed nothing, if they do not line up.
    ///
    /// This is the engine's merge for editing. It leaves `corner_nodes` as they
    /// were; [`AreaStore::finish_merge`] is the one generation uses.
    ///
    /// With either, the grid goes on listing `keep` only in the cells it was in
    /// before, so looking in one that only `absorb` was in does not find it.
    /// That is how the engine behaves, and it can show in the finished mesh.
    pub fn merge(&mut self, keep: u32, absorb: u32) -> bool {
        const TOLERANCE: f32 = 1.0;

        if keep == absorb {
            return false;
        }
        let (kept, absorbed) = (self.get(keep), self.get(absorb));
        let close = |a: f32, b: f32| (a - b).abs() < TOLERANCE;
        let line_up_in_x = close(kept.nw.x, absorbed.nw.x) && close(kept.se.x, absorbed.se.x);
        let line_up_in_y = close(kept.nw.y, absorbed.nw.y) && close(kept.se.y, absorbed.se.y);
        if !line_up_in_x && !line_up_in_y {
            return false;
        }

        let mut merged = kept.clone();
        if kept.nw.x > absorbed.nw.x || kept.nw.y > absorbed.nw.y {
            merged.nw = absorbed.nw;
        }
        if kept.se.x < absorbed.se.x || kept.se.y < absorbed.se.y {
            merged.se = absorbed.se;
        }
        // The other corners get the height of whichever area they were in. For
        // the kept one that is worked out on its new extent.
        let (nw, se) = (merged.nw, merged.se);
        merged.ne_z = if se.x > kept.se.x || nw.y < kept.nw.y {
            absorbed.get_z(se.x, nw.y)
        } else {
            merged.get_z(se.x, nw.y)
        };
        merged.sw_z = if nw.x < kept.nw.x || se.y > kept.se.y {
            absorbed.get_z(nw.x, se.y)
        } else {
            merged.get_z(nw.x, se.y)
        };
        merged.attributes |= absorbed.attributes;
        *self.get_mut(keep) = merged;

        self.take_over_links(keep, absorb);
        self.remove(absorb);
        true
    }

    /// Completes a merge during generation: `keep` gets the extent of its
    /// corner nodes, and the nodes and links of `absorb`, which is gone.
    ///
    /// Before this, the corner nodes on the far side of `absorb` have to be
    /// copied to `keep`. The flags of `keep` stay as they are, as only areas
    /// with the same flags are merged. For the grid, see [`AreaStore::merge`].
    ///
    /// # Panics
    ///
    /// If either area lacks a corner node, or both are the same area.
    pub fn finish_merge(&mut self, keep: u32, absorb: u32, nodes: &mut NodeStore) {
        assert_ne!(keep, absorb, "an area cannot absorb itself");
        let corners_of = |area: &Area| {
            area.corner_nodes
                .map(|node| node.expect("merged areas have nodes"))
        };
        let [nw, ne, se, sw] = corners_of(self.get(keep)).map(|node| nodes.get(node).pos);
        let absorbed_corners = corners_of(self.get(absorb));

        let kept = self.get_mut(keep);
        kept.nw = nw;
        kept.se = se;
        kept.ne_z = ne.z;
        kept.sw_z = sw.z;

        assign_nodes(absorbed_corners, keep, nodes);
        self.take_over_links(keep, absorb);
        self.remove(absorb);
    }

    /// Makes every link to or from `absorb` one to or from `keep`.
    fn take_over_links(&mut self, keep: u32, absorb: u32) {
        let absorbed = self.get(absorb).clone();
        for dir in Dir::ALL {
            for &to in &absorbed.connect[dir as usize] {
                self.connect(keep, to, dir);
            }
        }

        for other in self.linked(absorb) {
            if other == keep {
                continue;
            }
            for dir in Dir::ALL {
                if self.get(other).connect[dir as usize].contains(&absorb) {
                    self.disconnect(other, absorb);
                    // So that the one link to `keep` that is left is the last.
                    self.disconnect(other, keep);
                    self.connect(other, keep, dir);
                }
            }
        }

        let kept = self.get_mut(keep);
        for (list, taken) in [
            (&mut kept.ladders_up, absorbed.ladders_up),
            (&mut kept.ladders_down, absorbed.ladders_down),
        ] {
            for ladder in taken {
                remove_from(list, ladder);
                list.push(ladder);
            }
        }
    }

    /// The opening from one area to the next, which lies on the `dir` side of
    /// `from`: its center, on the surface of `from`, and half its width.
    pub fn compute_portal(&self, from: u32, to: u32, dir: Dir) -> (Vec3, f32) {
        let (from, to) = (self.get(from), self.get(to));
        // Kept within `from`, in case the areas do not border on each other.
        let shared = |low: f32, high: f32, other_low: f32, other_high: f32| {
            let start = low.max(other_low).min(high);
            let end = high.min(other_high).max(low);
            ((start + end) / 2.0, (end - start) / 2.0)
        };
        let shared_x = || shared(from.nw.x, from.se.x, to.nw.x, to.se.x);
        let shared_y = || shared(from.nw.y, from.se.y, to.nw.y, to.se.y);
        let ((x, half_width), y) = match dir {
            Dir::North => (shared_x(), from.nw.y),
            Dir::South => (shared_x(), from.se.y),
            Dir::East | Dir::West => {
                let (y, half_width) = shared_y();
                let x = if dir == Dir::East {
                    from.se.x
                } else {
                    from.nw.x
                };
                ((x, half_width), y)
            }
        };
        (vec3(x, y, from.get_z(x, y)), half_width)
    }

    /// The point on the surface of an area that is closest to `pos`, seen from
    /// above.
    pub fn closest_point_on(&self, id: u32, pos: Vec3) -> Vec3 {
        self.get(id).closest_point(pos)
    }

    /// Moves all four corners to the ground.
    fn place_on_ground(&mut self, id: u32, world: &World, opts: &GenOptions) {
        let [nw, ne, se, sw] = CORNERS.map(|corner| self.get(id).corner(corner));
        for (corner, pos, beside) in [
            (Corner::NorthWest, nw, [ne, sw]),
            (Corner::NorthEast, ne, [nw, se]),
            (Corner::SouthWest, sw, [nw, se]),
            (Corner::SouthEast, se, [ne, sw]),
        ] {
            let ground = ground_z(world, opts, pos, beside);
            // The engine drops the fraction.
            self.raise_corner(id, corner, (ground - pos.z) as i32 as f32);
        }
    }

    /// Moves a corner up, and brings those of other areas that were next to it
    /// to about the same height.
    fn raise_corner(&mut self, id: u32, corner: Corner, amount: f32) {
        const NEXT_TO: f32 = 18.0;

        let before = self.get(id).corner(corner);
        *corner_z(self.get_mut(id), corner) += amount;
        if self.grid.cells.is_empty() {
            return;
        }

        let (column, row) = self.grid.cell_at(before.x, before.y);
        let mut seen = vec![id];
        for x in column.saturating_sub(1)..=(column + 1).min(self.grid.size_x - 1) {
            for y in row.saturating_sub(1)..=(row + 1).min(self.grid.size_y - 1) {
                let here: Vec<u32> = self.areas_in_cell(x, y).map(|area| area.id).collect();
                for other in here {
                    if seen.contains(&other) {
                        continue;
                    }
                    seen.push(other);
                    for corner in CORNERS {
                        let pos = self.get(other).corner(corner);
                        if pos.distance(before) < NEXT_TO {
                            let difference = (before.z + amount - pos.z) as i32 as f32;
                            *corner_z(self.get_mut(other), corner) += difference;
                        }
                    }
                }
            }
        }
    }

    /// The finished areas, oldest first. Links that only come in are not
    /// listed: the file has none.
    pub fn into_nav_areas(self) -> Vec<NavArea> {
        let areas = self.slots.into_iter().flatten();
        areas
            .map(|area| NavArea {
                attributes: area.attributes,
                connections: area.connect,
                ladders_up: area.ladders_up,
                ladders_down: area.ladders_down,
                ..NavArea::new(area.id, area.nw, area.se, area.ne_z, area.sw_z)
            })
            .collect()
    }
}

/// Removes the first `id`, keeping the order of the rest.
fn remove_from(list: &mut Vec<u32>, id: u32) {
    if let Some(index) = list.iter().position(|&other| other == id) {
        list.remove(index);
    }
}

fn corner_z(area: &mut Area, corner: Corner) -> &mut f32 {
    match corner {
        Corner::NorthWest => &mut area.nw.z,
        Corner::NorthEast => &mut area.ne_z,
        Corner::SouthEast => &mut area.se.z,
        Corner::SouthWest => &mut area.sw_z,
    }
}

/// The corner nodes of `half`, which was cut from `original` on its `inner`
/// side. `None` if the original has no nodes, or they do not reach the cut.
fn nodes_of_half(
    original: &Area,
    half: &Area,
    inner: Dir,
    nodes: &NodeStore,
) -> Option<[NodeId; 4]> {
    let [nw, ne, se, sw] = original.corner_nodes;
    let mut corners = [nw?, ne?, se?, sw?];
    // Walk both corners on that side in from the original edge.
    let pulled_in = match inner {
        Dir::North => [Corner::NorthWest, Corner::NorthEast],
        Dir::East => [Corner::NorthEast, Corner::SouthEast],
        Dir::South => [Corner::SouthWest, Corner::SouthEast],
        Dir::West => [Corner::NorthWest, Corner::SouthWest],
    };
    loop {
        let pos = nodes.get(corners[pulled_in[0] as usize]).pos;
        if half.contains_xy_within(pos.x, pos.y, GENERATION_STEP_SIZE / 2.0) {
            return Some(corners);
        }
        for corner in pulled_in {
            let node = &mut corners[corner as usize];
            *node = nodes.get(*node).to[inner.opposite() as usize]?;
        }
    }
}

/// Makes the nodes between these corners belong to `area`, except those on the
/// east and south edges. Stops early if a link between them is missing.
fn assign_nodes(corners: [NodeId; 4], area: u32, nodes: &mut NodeStore) {
    let [nw, ne, _, sw] = corners;
    let step = |nodes: &NodeStore, node: NodeId, dir: Dir| nodes.get(node).to[dir as usize];
    let (mut row, mut row_end) = (nw, ne);
    while row != sw {
        let mut node = row;
        while node != row_end {
            nodes.get_mut(node).area = Some(area);
            let Some(next) = step(nodes, node, Dir::East) else {
                return;
            };
            node = next;
        }
        let below = |node| step(nodes, node, Dir::South);
        let (Some(next), Some(next_end)) = (below(row), below(row_end)) else {
            return;
        };
        (row, row_end) = (next, next_end);
    }
}

/// The height of the ground at a corner, reached from the two beside it. If
/// they lead to different floors, the one closest to `corner` is taken.
fn ground_z(world: &World, opts: &GenOptions, corner: Vec3, beside: [Vec3; 2]) -> f32 {
    let [first, second] = beside.map(|start| ground_z_from(world, opts, corner, start));
    let disagree = (first - second).abs() > opts.hull.step_height;
    if disagree && (corner.z - first).abs() > (corner.z - second).abs() {
        second
    } else {
        first
    }
}

/// Follows the ground from `start` to `end`, a sampling step at a time, and
/// gives its height there.
fn ground_z_from(world: &World, opts: &GenOptions, end: Vec3, start: Vec3) -> f32 {
    let step_up = opts.hull.step_height;
    let way = end - start;
    let toward = |distance: f32| {
        if distance < 0.0 {
            -GENERATION_STEP_SIZE
        } else {
            GENERATION_STEP_SIZE
        }
    };
    let step = if way.x.abs() > way.y.abs() {
        vec3(toward(way.x), 0.0, step_up)
    } else {
        vec3(0.0, toward(way.y), step_up)
    };
    let settle = |raised: Vec3| match get_ground_height(world, opts, raised) {
        Some((z, _)) => z,
        None => raised.z - step_up,
    };

    let mut point = start;
    while point.truncate().distance(end.truncate()) > GENERATION_STEP_SIZE {
        point += step;
        point.z = settle(point);
    }
    settle(vec3(end.x, end.y, point.z + step_up))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::test_support::{assert_links_consistent, load};
    use crate::testmaps::flat_room;

    fn sq(s: &mut AreaStore, x0: f32, y0: f32, x1: f32, y1: f32, z: f32) -> u32 {
        s.create(
            vec3(x0, y0, z),
            vec3(x1, y0, z),
            vec3(x1, y1, z),
            vec3(x0, y1, z),
        )
    }

    fn link_both_ways(s: &mut AreaStore, a: u32, b: u32, dir: Dir) {
        s.connect(a, b, dir);
        s.connect(b, a, dir.opposite());
    }

    /// Splits an area that has no nodes, in a world that is not looked at.
    fn split(s: &mut AreaStore, id: u32, along_x: bool, edge: f32) -> Option<(u32, u32)> {
        let world = load(flat_room()).1;
        let nodes = &mut NodeStore::default();
        s.split(id, along_x, edge, nodes, &world, &GenOptions::default())
    }

    fn corners(a: &Area) -> [Vec3; 4] {
        CORNERS.map(|c| a.corner(c))
    }

    /// A sheet of nodes `columns` by `rows`, linked both ways, from (0, 0).
    struct Sheet {
        nodes: NodeStore,
        columns: usize,
    }

    impl Sheet {
        fn new(columns: usize, rows: usize, z: impl Fn(usize, usize) -> f32) -> Sheet {
            let mut nodes = NodeStore::default();
            for row in 0..rows {
                for column in 0..columns {
                    let pos = vec3(column as f32 * 25.0, row as f32 * 25.0, z(column, row));
                    let id = nodes.add(pos, Vec3::Z, None, false);
                    let mut link = |other: NodeId, dir: Dir| {
                        nodes.get_mut(id).to[dir as usize] = Some(other);
                        nodes.get_mut(other).to[dir.opposite() as usize] = Some(id);
                    };
                    if column > 0 {
                        link(NodeId(id.0 - 1), Dir::West);
                    }
                    if row > 0 {
                        link(NodeId(id.0 - columns as u32), Dir::North);
                    }
                }
            }
            Sheet { nodes, columns }
        }

        fn at(&self, column: usize, row: usize) -> NodeId {
            NodeId((row * self.columns + column) as u32)
        }

        fn owner(&self, column: usize, row: usize) -> Option<u32> {
            self.nodes.get(self.at(column, row)).area
        }

        /// An area whose corners are at these columns and rows.
        fn area(&mut self, s: &mut AreaStore, from: (usize, usize), to: (usize, usize)) -> u32 {
            let ids = [
                self.at(from.0, from.1),
                self.at(to.0, from.1),
                self.at(to.0, to.1),
                self.at(from.0, to.1),
            ];
            let [nw, ne, se, sw] = ids.map(|n| self.nodes.get(n).pos);
            let id = s.create(nw, ne, se, sw);
            s.get_mut(id).corner_nodes = ids.map(Some);
            assign_nodes(ids, id, &mut self.nodes);
            id
        }
    }

    #[test]
    fn ids_start_at_one_and_count_up() {
        let mut s = AreaStore::default();
        let made = [0.0, 100.0, 200.0].map(|x| sq(&mut s, x, 0., x + 100., 100., 0.));
        assert_eq!(made, [1, 2, 3]);
        assert_eq!(s.ids(), [1, 2, 3]);
        s.remove(3);
        assert_eq!(sq(&mut s, 0., 0., 10., 10., 0.), 4);
        assert_eq!(s.ids(), [1, 2, 4]);
    }

    #[test]
    fn newer_ids_are_those_that_are_left_from_one_on() {
        let mut s = AreaStore::default();
        assert_eq!(s.next_id(), 1);
        for x in [0.0, 100.0, 200.0, 300.0] {
            assert_eq!(s.next_id(), sq(&mut s, x, 0., x + 100., 100., 0.));
        }
        s.remove(3);
        let from = |first| s.ids_from(first).collect::<Vec<_>>();
        assert_eq!((from(1), from(2), from(3)), (s.ids(), vec![2, 4], vec![4]));
        assert_eq!(from(s.next_id()), []);
    }

    #[test]
    fn corners_center_and_size() {
        let mut s = AreaStore::default();
        let made = [
            vec3(0., 10., 1.),
            vec3(100., 10., 2.),
            vec3(100., 60., 5.),
            vec3(0., 60., 4.),
        ];
        let id = s.create(made[0], made[1], made[2], made[3]);
        let a = s.get(id);
        assert_eq!(corners(a), made);
        assert_eq!(a.center(), vec3(50., 35., 3.));
        assert_eq!((a.size_x(), a.size_y()), (100., 50.));
    }

    fn sloped(s: &mut AreaStore) -> u32 {
        s.create(
            vec3(0., 0., 0.),
            vec3(100., 0., 0.),
            vec3(100., 100., 50.),
            vec3(0., 100., 50.),
        )
    }

    #[test]
    fn get_z_interpolates_a_sloped_area() {
        let mut s = AreaStore::default();
        let id = sloped(&mut s);
        assert_eq!(s.get(id).get_z(50., 25.), 12.5);
        let twisted = s.create(
            Vec3::ZERO,
            vec3(100., 0., 40.),
            vec3(100., 100., 0.),
            Vec3::Y * 100.,
        );
        assert_eq!(s.get(twisted).get_z(50., 50.), 10.0);
        assert_eq!(s.get(twisted).get_z(75., 0.), 30.0);
    }

    #[test]
    fn get_z_outside_the_area_is_that_of_the_nearest_edge() {
        let mut s = AreaStore::default();
        let id = sloped(&mut s);
        let a = s.get(id);
        assert_eq!((a.get_z(50., -500.), a.get_z(50., 900.)), (0., 50.));
        assert_eq!((a.get_z(-70., 50.), a.get_z(170., 50.)), (25., 25.));
    }

    #[test]
    fn get_z_of_an_area_without_width_is_the_north_east_corner() {
        let mut s = AreaStore::default();
        let id = s.create(
            Vec3::ZERO,
            vec3(0., 0., 7.),
            vec3(0., 100., 9.),
            vec3(0., 100., 3.),
        );
        assert_eq!(s.get(id).get_z(0., 50.), 7.0);
    }

    #[test]
    fn a_point_on_the_edge_is_inside_but_touching_areas_do_not_overlap() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        let c = sq(&mut s, 99., 99., 200., 200., 500.);
        assert!(s.get(a).contains_xy(100., 100.) && s.get(a).contains_xy(0., 0.));
        assert!(!s.get(a).contains_xy(100.1, 50.) && !s.get(a).contains_xy(50., -0.1));
        assert!(!s.get(a).overlaps_xy(s.get(b)));
        assert!(s.get(a).overlaps_xy(s.get(c)) && s.get(c).overlaps_xy(s.get(a)));
    }

    #[test]
    fn connect_is_one_way_and_idempotent() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        s.connect(a, b, Dir::East);
        s.connect(a, b, Dir::East);
        assert_eq!(s.get(a).connect, [vec![], vec![b], vec![], vec![]]);
        assert!(s.is_connected(a, b, None) && s.is_connected(a, b, Some(Dir::East)));
        assert!(!s.is_connected(a, b, Some(Dir::West)) && !s.is_connected(b, a, None));
        // It comes in over b's west side.
        assert_eq!(s.get(b).incoming, [vec![], vec![], vec![], vec![a]]);
        assert_links_consistent(&s);
    }

    #[test]
    fn a_returned_connection_is_no_longer_incoming() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        link_both_ways(&mut s, a, b, Dir::East);
        assert!(s.get(a).incoming.iter().all(Vec::is_empty));
        assert!(s.get(b).incoming.iter().all(Vec::is_empty));
        s.disconnect(a, b);
        assert_eq!(s.get(a).incoming[Dir::East as usize], [b]);
        assert_links_consistent(&s);
        s.disconnect(b, a);
        assert!(s.get(a).incoming.iter().all(Vec::is_empty));
        assert_links_consistent(&s);
    }

    #[test]
    fn an_area_is_connected_to_itself_without_a_connection() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        s.connect(a, a, Dir::East);
        assert!(s.get(a).connect.iter().all(Vec::is_empty));
        assert!(s.is_connected(a, a, None) && s.is_connected(a, a, Some(Dir::North)));
    }

    #[test]
    fn connections_keep_the_order_they_were_made_in() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let [b, c, d, e] = [0., 25., 50., 75.].map(|y| sq(&mut s, 100., y, 200., y + 25., 0.));
        for to in [d, b, e, c] {
            s.connect(a, to, Dir::East);
        }
        assert_eq!(s.get(a).connect[Dir::East as usize], [d, b, e, c]);
        s.disconnect(a, b);
        assert_eq!(s.get(a).connect[Dir::East as usize], [d, e, c]);
        s.connect(a, b, Dir::East);
        s.remove(d);
        assert_eq!(s.get(a).connect[Dir::East as usize], [e, c, b]);
    }

    // The engine stops looking after the first side whose link was one-way.
    #[test]
    fn disconnect_stops_at_the_first_unreturned_link() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        s.connect(a, b, Dir::East);
        s.connect(a, b, Dir::South);
        s.disconnect(a, b);
        assert_eq!(s.get(a).connect, [vec![], vec![], vec![b], vec![]]);
        assert_links_consistent(&s);
        s.connect(a, b, Dir::North);
        s.connect(b, a, Dir::South);
        s.disconnect(a, b);
        assert!(s.get(a).connect.iter().all(Vec::is_empty));
        assert_links_consistent(&s);
    }

    #[test]
    fn remove_drops_connections_both_ways() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        let c = sq(&mut s, 200., 0., 300., 100., 0.);
        link_both_ways(&mut s, a, b, Dir::East);
        s.connect(b, c, Dir::East);
        s.connect(c, a, Dir::West);
        s.remove(b);
        assert!(s.get(a).connect.iter().all(Vec::is_empty));
        assert!(s.get(c).incoming.iter().all(Vec::is_empty));
        assert!(s.is_connected(c, a, Some(Dir::West)));
        assert_eq!(s.ids(), [a, c]);
        assert_links_consistent(&s);
    }

    #[test]
    fn area_at_picks_the_area_under_the_point() {
        let mut s = AreaStore::default();
        let low = sq(&mut s, 0., 0., 100., 100., 0.);
        let high = sq(&mut s, 0., 0., 100., 100., 128.);
        assert_eq!(s.area_at(vec3(10., 10., 20.), 120.), None, "no grid yet");
        s.rebuild_grid();
        assert_eq!(s.area_at(vec3(10., 10., 140.), 120.), Some(high));
        assert_eq!(s.area_at(vec3(10., 10., 20.), 120.), Some(low));
        // Up to 5 below the area still counts as on it.
        assert_eq!(s.area_at(vec3(10., 10., 123.), 200.), Some(high));
        assert_eq!(s.area_at(vec3(10., 10., 122.9), 200.), Some(low));
        assert_eq!(s.area_at(vec3(10., 10., 120.), 120.), Some(low));
        assert_eq!(s.area_at(vec3(10., 10., 120.1), 120.), None);
        assert_eq!(s.area_at(vec3(110., 10., 20.), 120.), None);
    }

    #[test]
    fn on_a_shared_edge_the_higher_then_the_older_area_wins() {
        let mut s = AreaStore::default();
        let east = sq(&mut s, 100., 0., 200., 100., 0.);
        let west = sq(&mut s, 0., 0., 100., 100., 0.);
        let south = sq(&mut s, 0., 100., 100., 200., 4.);
        s.rebuild_grid();
        assert_eq!(s.area_at(vec3(100., 50., 1.), 120.), Some(east));
        assert_eq!(s.area_at(vec3(99.9, 50., 1.), 120.), Some(west));
        assert_eq!(s.area_at(vec3(100., 100., 1.), 120.), Some(south));
        assert_eq!(s.area_at(vec3(100., 0., 1.), 120.), Some(east));
        assert_eq!(s.area_at(vec3(0., 0., 1.), 120.), Some(west));
        assert_eq!(s.area_at(vec3(0., 200., 5.), 120.), Some(south));
    }

    #[test]
    fn the_grid_covers_every_cell_an_area_touches() {
        let mut s = AreaStore::default();
        let big = sq(&mut s, -700., -400., 700., 900., 0.);
        s.rebuild_grid();
        for (x, y) in [
            (-700., -400.),
            (0., 0.),
            (699., 899.),
            (-650., 880.),
            (700., 900.),
        ] {
            assert_eq!(s.area_at(vec3(x, y, 1.), 120.), Some(big), "{x} {y}");
        }
        // Added later, past the edge of the grid.
        let outside = sq(&mut s, 2000., 0., 2100., 100., 0.);
        assert_eq!(s.area_at(vec3(2050., 50., 1.), 120.), Some(outside));
        s.remove(big);
        assert_eq!(s.area_at(vec3(0., 0., 1.), 120.), None);
    }

    #[test]
    fn an_empty_store_has_no_areas_to_find() {
        let (world, opts) = (load(flat_room()).1, GenOptions::default());
        let mut s = AreaStore::default();
        assert_eq!(s.nearest_area(&world, Vec3::Z, 1e4, &opts), None);
        s.rebuild_grid();
        assert_eq!(s.area_at(Vec3::Z, 120.), None);
        assert_eq!(s.nearest_area(&world, Vec3::Z, f32::MAX, &opts), None);
        assert!(s.ids().is_empty());
    }

    #[test]
    fn nearest_area_goes_by_distance_in_all_three_axes() {
        let (world, opts) = (load(flat_room()).1, GenOptions::default());
        let nearest = |same_floor_x: f32| {
            let mut s = AreaStore::default();
            let upstairs = sq(&mut s, -50., -50., 50., 50., 120.);
            let same_floor = sq(&mut s, same_floor_x, -50., 190., 50., 0.);
            s.rebuild_grid();
            let found = s.nearest_area(&world, vec3(0., 0., 0.), 1e4, &opts);
            (found == Some(same_floor), found == Some(upstairs))
        };
        assert_eq!(nearest(100.), (true, false));
        // Another floor wins if it is closer.
        assert_eq!(nearest(140.), (false, true));
    }

    #[test]
    fn nearest_area_looks_past_the_cell_it_first_finds_one_in() {
        let (world, opts) = (load(flat_room()).1, GenOptions::default());
        let mut s = AreaStore::default();
        let far = sq(&mut s, -190., 0., -180., 20., 0.);
        let near = sq(&mut s, 115., 0., 190., 20., 0.);
        s.rebuild_grid();
        // The cells meet at x = 110.
        assert_eq!(
            s.nearest_area(&world, vec3(105., 0., 0.), 1e4, &opts),
            Some(near)
        );
        assert_eq!(s.nearest_area(&world, vec3(105., 0., 0.), 10., &opts), None);
        assert_eq!(
            s.nearest_area(&world, vec3(105., 0., 0.), 10.1, &opts),
            Some(near)
        );
        assert_eq!(
            s.nearest_area(&world, vec3(-100., 0., 0.), 1e4, &opts),
            Some(far)
        );
    }

    #[test]
    fn nearest_area_needs_ground() {
        let solid = MapBuilder::new().solid_box(Vec3::splat(-1000.0), Vec3::splat(1000.0));
        let (world, opts) = (load(solid).1, GenOptions::default());
        let mut s = AreaStore::default();
        sq(&mut s, 0., 0., 100., 100., 0.);
        s.rebuild_grid();
        assert_eq!(s.nearest_area(&world, vec3(50., 50., 0.), 1e4, &opts), None);
    }

    #[test]
    fn split_then_merge_restores_the_extent() {
        let mut s = AreaStore::default();
        let id = sloped(&mut s);
        let before = corners(s.get(id));
        let other = sq(&mut s, 500., 0., 600., 100., 0.);
        s.rebuild_grid();
        let (a, b) = split(&mut s, id, true, 50.).unwrap();
        // Both halves are new, at the end.
        assert_eq!((a, b, s.ids()), (3, 4, vec![other, 3, 4]));
        let (alpha, beta) = (s.get(a), s.get(b));
        assert_eq!((alpha.size_x(), alpha.size_y()), (100., 50.));
        assert_eq!((alpha.nw, alpha.se), (before[0], vec3(100., 50., 25.)));
        assert_eq!((beta.nw, beta.se), (vec3(0., 50., 25.), before[2]));
        assert_eq!(
            (alpha.ne_z, alpha.sw_z, beta.ne_z, beta.sw_z),
            (0., 25., 25., 50.)
        );
        assert_eq!(alpha.connect, [vec![], vec![], vec![b], vec![]]);
        assert_eq!(beta.connect, [vec![a], vec![], vec![], vec![]]);
        assert_eq!(s.area_at(vec3(10., 10., 10.), 120.), Some(a));
        assert_eq!(s.area_at(vec3(10., 90., 50.), 120.), Some(b));

        assert!(s.merge(a, b));
        assert_eq!(s.ids(), [other, a]);
        assert_eq!(corners(s.get(a)), before);
        assert!(s.get(a).connect.iter().all(Vec::is_empty));
        assert_links_consistent(&s);
    }

    #[test]
    fn splitting_the_other_way_gives_a_west_and_an_east_half() {
        let mut s = AreaStore::default();
        let id = sq(&mut s, 0., 0., 100., 100., 0.);
        s.get_mut(id).attributes = NavAttr::CROUCH;
        s.get_mut(id).ladders_up = vec![7];
        let (a, b) = split(&mut s, id, false, 25.).unwrap();
        assert_eq!((s.get(a).nw.x, s.get(a).se.x), (0., 25.));
        assert_eq!((s.get(b).nw.x, s.get(b).se.x), (25., 100.));
        assert_eq!(s.get(a).connect[Dir::East as usize], [b]);
        assert_eq!(s.get(b).connect[Dir::West as usize], [a]);
        assert_eq!(s.get(a).attributes, NavAttr::CROUCH);
        assert_eq!(s.get(b).attributes, NavAttr::CROUCH);
        assert_eq!(
            (s.get(a).ladders_up.len(), s.get(b).ladders_up.len()),
            (1, 0)
        );
    }

    #[test]
    fn split_within_one_unit_of_the_edge_does_nothing() {
        let mut s = AreaStore::default();
        let id = sq(&mut s, 0., 0., 100., 100., 0.);
        for along_x in [true, false] {
            for edge in [-5., 1., 99., 150., f32::NAN] {
                assert_eq!(split(&mut s, id, along_x, edge), None);
            }
        }
        assert_eq!(s.ids(), [id]);
        assert!(split(&mut s, id, true, 1.5).is_some());
    }

    #[test]
    fn split_reassigns_neighbour_connections() {
        for along_x in [true, false] {
            let mut s = AreaStore::default();
            let id = sq(&mut s, 0., 0., 100., 100., 0.);
            let east = sq(&mut s, 100., 0., 200., 100., 0.);
            link_both_ways(&mut s, id, east, Dir::East);
            let (a, b) = split(&mut s, id, along_x, 50.).unwrap();
            assert_eq!(s.is_connected(a, east, Some(Dir::East)), along_x);
            assert!(s.is_connected(b, east, Some(Dir::East)));
            let back = if along_x { vec![a, b] } else { vec![b] };
            assert_eq!(s.get(east).connect[Dir::West as usize], back);
            assert_links_consistent(&s);
        }
    }

    // The engine only looks at one-way links on sides that also lead out.
    #[test]
    fn split_keeps_one_way_links_only_on_sides_that_lead_somewhere() {
        for leads_out in [false, true] {
            let mut s = AreaStore::default();
            let id = sq(&mut s, 0., 0., 100., 100., 0.);
            let one_way = sq(&mut s, 100., 0., 200., 100., 64.);
            let other = sq(&mut s, 100., 0., 200., 40., 0.);
            s.connect(one_way, id, Dir::West);
            if leads_out {
                s.connect(id, other, Dir::East);
            }
            let (a, b) = split(&mut s, id, true, 50.).unwrap();
            let kept = if leads_out { vec![a, b] } else { vec![] };
            assert_eq!(s.get(one_way).connect[Dir::West as usize], kept);
            // `other` touches the north half only.
            assert_eq!(s.is_connected(a, other, None), leads_out);
            assert!(!s.is_connected(b, other, None));
            assert_links_consistent(&s);
        }
    }

    #[test]
    fn split_takes_nodes_and_their_heights() {
        // A ridge along the third column.
        let mut sheet = Sheet::new(5, 3, |column, _| if column == 2 { 10. } else { 0. });
        let mut s = AreaStore::default();
        let id = sheet.area(&mut s, (0, 0), (4, 2));
        let (world, opts) = (load(flat_room()).1, GenOptions::default());
        let halves = s.split(id, false, 50., &mut sheet.nodes, &world, &opts);
        let (a, b) = halves.unwrap();
        let expected = [(0, 0), (2, 0), (2, 2), (0, 2)].map(|(x, y)| Some(sheet.at(x, y)));
        assert_eq!(s.get(a).corner_nodes, expected);
        let expected = [(2, 0), (4, 0), (4, 2), (2, 2)].map(|(x, y)| Some(sheet.at(x, y)));
        assert_eq!(s.get(b).corner_nodes, expected);
        assert_eq!(corners(s.get(a)).map(|c| c.z), [0., 10., 10., 0.]);
        assert_eq!(corners(s.get(b)).map(|c| c.z), [10., 0., 0., 10.]);
        // The east and south borders belong to nobody.
        let row = [0, 1, 2, 3, 4].map(|column| sheet.owner(column, 1));
        assert_eq!(row, [Some(a), Some(a), Some(b), Some(b), None]);
        assert_eq!(sheet.owner(0, 2), None);
    }

    #[test]
    fn split_along_x_takes_nodes_too() {
        let mut sheet = Sheet::new(3, 5, |_, row| if row == 3 { 8. } else { 0. });
        let mut s = AreaStore::default();
        let id = sheet.area(&mut s, (0, 0), (2, 4));
        let (world, opts) = (load(flat_room()).1, GenOptions::default());
        let halves = s.split(id, true, 75., &mut sheet.nodes, &world, &opts);
        let (a, b) = halves.unwrap();
        assert_eq!(corners(s.get(a)).map(|c| c.z), [0., 0., 8., 8.]);
        assert_eq!(corners(s.get(b)).map(|c| c.z), [8., 8., 0., 0.]);
        let column = [0, 1, 2, 3, 4].map(|row| sheet.owner(1, row));
        assert_eq!(column, [Some(a), Some(a), Some(a), Some(b), None]);
    }

    #[test]
    fn merge_needs_a_shared_side_of_equal_length() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 100., 0., 200., 98., 0.);
        assert!(!s.merge(a, b) && !s.merge(a, a));
        assert_eq!((s.ids(), s.get(a).se.x), (vec![a, b], 100.));
    }

    #[test]
    fn merge_works_from_either_side_and_joins_flags_and_ladders() {
        for keep_east in [false, true] {
            let mut s = AreaStore::default();
            let west = s.create(
                Vec3::ZERO,
                vec3(100., 0., 3.),
                vec3(100., 100., 4.),
                vec3(0., 100., 1.),
            );
            let east = s.create(
                vec3(100., 0., 3.),
                vec3(200., 0., 6.),
                vec3(200., 100., 8.),
                vec3(100., 100., 4.),
            );
            s.get_mut(west).attributes = NavAttr::CROUCH;
            s.get_mut(east).attributes = NavAttr::JUMP;
            s.get_mut(west).ladders_up = vec![1, 2];
            s.get_mut(east).ladders_up = vec![2, 3];
            let (keep, absorb) = if keep_east {
                (east, west)
            } else {
                (west, east)
            };
            assert!(s.merge(keep, absorb));
            let merged = s.get(keep);
            assert_eq!((merged.nw, merged.se), (Vec3::ZERO, vec3(200., 100., 8.)));
            assert_eq!((merged.ne_z, merged.sw_z), (6., 1.));
            assert_eq!(merged.attributes, NavAttr::CROUCH | NavAttr::JUMP);
            let ladders = if keep_east { [3, 1, 2] } else { [1, 2, 3] };
            assert_eq!(merged.ladders_up, ladders);
            assert_eq!(s.ids(), [keep]);
        }
    }

    #[test]
    fn merge_takes_over_connections() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let north = sq(&mut s, 0., -100., 200., 0., 0.);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        let east = sq(&mut s, 200., 0., 300., 100., 0.);
        let one_way = sq(&mut s, 100., 100., 200., 200., 64.);
        link_both_ways(&mut s, a, b, Dir::East);
        link_both_ways(&mut s, a, north, Dir::North);
        link_both_ways(&mut s, b, north, Dir::North);
        link_both_ways(&mut s, b, east, Dir::East);
        s.connect(one_way, b, Dir::North);
        assert!(s.merge(a, b));
        assert_eq!(s.ids(), [a, north, east, one_way]);
        assert_eq!(s.get(a).connect, [vec![north], vec![east], vec![], vec![]]);
        assert_eq!(s.get(a).incoming[Dir::South as usize], [one_way]);
        assert_eq!(s.get(north).connect[Dir::South as usize], [a]);
        assert_eq!(s.get(east).connect[Dir::West as usize], [a]);
        assert_links_consistent(&s);
    }

    #[test]
    fn merge_puts_the_joined_link_of_a_neighbour_last() {
        let mut s = AreaStore::default();
        let [a, b, c] = [0., 100., 200.].map(|x| sq(&mut s, x, 0., x + 100., 100., 0.));
        let north = sq(&mut s, 0., -100., 300., 0., 0.);
        for south in [a, b, c] {
            s.connect(north, south, Dir::South);
        }
        assert!(s.merge(a, b));
        assert_eq!(s.get(north).connect[Dir::South as usize], [c, a]);
        assert_links_consistent(&s);
    }

    #[test]
    fn a_split_between_nodes_takes_the_nearest() {
        for (edge, column) in [(60., 2), (70., 3)] {
            let mut sheet = Sheet::new(6, 2, |_, _| 0.);
            let mut s = AreaStore::default();
            let id = sheet.area(&mut s, (0, 0), (5, 1));
            let (world, opts) = (load(flat_room()).1, GenOptions::default());
            let halves = s.split(id, false, edge, &mut sheet.nodes, &world, &opts);
            let (a, b) = halves.unwrap();
            let node = Some(sheet.at(column, 0));
            assert_eq!(s.get(a).corner_nodes[Corner::NorthEast as usize], node);
            assert_eq!(s.get(b).corner_nodes[Corner::NorthWest as usize], node);
            assert_eq!((s.get(a).se.x, s.get(b).nw.x), (edge, edge));
        }
    }

    #[test]
    fn raising_a_corner_brings_close_ones_along_even_from_the_next_cell() {
        let mut s = AreaStore::default();
        let close = sq(&mut s, 0., 0., 299., 299., 0.);
        let just_close = sq(&mut s, 0., 0., 299., 299., 17.);
        let apart = sq(&mut s, 0., 0., 299., 299., 18.);
        let id = sq(&mut s, 300., 300., 400., 400., 0.);
        s.rebuild_grid();
        s.raise_corner(id, Corner::NorthWest, 5.);
        assert_eq!(corners(s.get(id)).map(|c| c.z), [5., 0., 0., 0.]);
        assert_eq!(corners(s.get(close)).map(|c| c.z), [0., 0., 5., 0.]);
        assert_eq!(corners(s.get(just_close)).map(|c| c.z), [17., 17., 5., 17.]);
        assert_eq!(corners(s.get(apart)).map(|c| c.z), [18.; 4]);
    }

    #[test]
    fn a_corner_goes_to_the_closest_floor_if_its_sides_disagree() {
        // Without ground, each side is followed at its own height.
        let solid = MapBuilder::new().solid_box(Vec3::splat(-1000.0), Vec3::splat(1000.0));
        let (world, opts) = (load(solid).1, GenOptions::default());
        let ground = |z: f32, second: f32| {
            let beside = [vec3(100., 0., 0.), vec3(0., 100., second)];
            ground_z(&world, &opts, vec3(0., 0., z), beside)
        };
        assert_eq!((ground(1., 30.), ground(29., 30.)), (0., 30.));
        // Within a step's height they agree, and the first is taken.
        assert_eq!(ground(17., 18.), 0.);
    }

    #[test]
    fn links_stay_consistent_through_a_series_of_edits() {
        let mut s = AreaStore::default();
        let id = |x: usize, y: usize| (y * 4 + x + 1) as u32;
        for y in [0., 100., 200., 300.] {
            for x in [0., 100., 200., 300.] {
                sq(&mut s, x, y, x + 100., y + 100., 0.);
            }
        }
        for y in 0..4 {
            for x in 0..3 {
                s.connect(id(x, y), id(x + 1, y), Dir::East);
                s.connect(id(y, x), id(y, x + 1), Dir::South);
                if (x + y) % 3 != 0 {
                    s.connect(id(x + 1, y), id(x, y), Dir::West);
                    s.connect(id(y, x + 1), id(y, x), Dir::North);
                }
            }
        }
        s.rebuild_grid();
        assert_links_consistent(&s);
        s.disconnect(id(1, 1), id(2, 1));
        assert_links_consistent(&s);
        let (a, b) = split(&mut s, id(1, 1), true, 150.).unwrap();
        assert_links_consistent(&s);
        let (_, d) = split(&mut s, id(1, 2), false, 150.).unwrap();
        assert_links_consistent(&s);
        s.remove(id(0, 1));
        assert_links_consistent(&s);
        assert!(s.merge(b, a));
        assert_links_consistent(&s);
        assert!(s.merge(id(2, 2), id(3, 2)));
        assert_links_consistent(&s);
        s.remove(d);
        assert_links_consistent(&s);
        assert!(s.ids().is_sorted());
    }

    #[test]
    fn finish_merge_rebuilds_the_area_from_its_nodes() {
        let mut sheet = Sheet::new(5, 3, |column, _| column as f32);
        let mut s = AreaStore::default();
        let west = sheet.area(&mut s, (0, 0), (2, 2));
        let east = sheet.area(&mut s, (2, 0), (4, 2));
        let beyond = sq(&mut s, 100., 0., 200., 50., 0.);
        link_both_ways(&mut s, west, east, Dir::East);
        link_both_ways(&mut s, east, beyond, Dir::East);
        s.get_mut(east).attributes = NavAttr::CROUCH;
        // What the caller does first.
        for corner in [Corner::NorthEast, Corner::SouthEast] {
            let node = s.get(east).corner_nodes[corner as usize];
            s.get_mut(west).corner_nodes[corner as usize] = node;
        }
        s.finish_merge(west, east, &mut sheet.nodes);
        assert_eq!(s.ids(), [west, beyond]);
        let merged = s.get(west);
        assert_eq!((merged.nw, merged.se), (Vec3::ZERO, vec3(100., 50., 4.)));
        assert_eq!((merged.ne_z, merged.sw_z), (4., 0.));
        assert_eq!(merged.connect, [vec![], vec![beyond], vec![], vec![]]);
        // Flags are not joined: the caller only merges equal ones.
        assert!(merged.attributes.is_empty());
        let row = [0, 1, 2, 3, 4].map(|column| sheet.owner(column, 1));
        assert_eq!(row, [Some(west), Some(west), Some(west), Some(west), None]);
        assert_links_consistent(&s);
    }

    #[test]
    fn a_merged_area_is_not_found_where_only_the_absorbed_one_was() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 200., 100., 0.);
        let b = sq(&mut s, 200., 0., 650., 100., 0.);
        s.rebuild_grid();
        assert_eq!(s.area_at(vec3(400., 10., 1.), 120.), Some(b));
        assert!(s.merge(a, b));
        assert!(s.get(a).contains_xy(400., 10.));
        assert_eq!(s.area_at(vec3(250., 10., 1.), 120.), Some(a));
        assert_eq!(s.area_at(vec3(400., 10., 1.), 120.), None);
        // Its halves are listed everywhere again.
        let (_, east) = split(&mut s, a, false, 100.).unwrap();
        assert_eq!(s.area_at(vec3(400., 10., 1.), 120.), Some(east));
    }

    #[test]
    fn a_node_merged_area_is_not_added_to_new_cells_either() {
        let mut sheet = Sheet::new(27, 2, |_, _| 0.);
        let mut s = AreaStore::default();
        let west = sheet.area(&mut s, (0, 0), (8, 1));
        let east = sheet.area(&mut s, (8, 0), (26, 1));
        s.rebuild_grid();
        for corner in [Corner::NorthEast, Corner::SouthEast] {
            let node = s.get(east).corner_nodes[corner as usize];
            s.get_mut(west).corner_nodes[corner as usize] = node;
        }
        s.finish_merge(west, east, &mut sheet.nodes);
        assert_eq!(s.area_at(vec3(250., 10., 1.), 120.), Some(west));
        assert_eq!(s.area_at(vec3(400., 10., 1.), 120.), None);
    }

    #[test]
    fn portal_between_offset_neighbours() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 3.);
        let b = sq(&mut s, 100., 50., 200., 150., 0.);
        let c = sq(&mut s, 25., 100., 75., 200., 0.);
        let apart = sq(&mut s, 100., 300., 200., 400., 0.);
        assert_eq!(
            s.compute_portal(a, b, Dir::East),
            (vec3(100., 75., 3.), 25.)
        );
        assert_eq!(
            s.compute_portal(b, a, Dir::West),
            (vec3(100., 75., 0.), 25.)
        );
        assert_eq!(
            s.compute_portal(a, c, Dir::South),
            (vec3(50., 100., 3.), 25.)
        );
        assert_eq!(
            s.compute_portal(c, a, Dir::North),
            (vec3(50., 100., 0.), 25.)
        );
        assert_eq!(
            s.compute_portal(a, apart, Dir::East),
            (vec3(100., 100., 3.), 0.)
        );
        assert_eq!(
            s.compute_portal(apart, a, Dir::West),
            (vec3(100., 300., 0.), 0.)
        );
    }

    #[test]
    fn closest_point_is_on_the_surface() {
        let mut s = AreaStore::default();
        let id = sloped(&mut s);
        assert_eq!(
            s.closest_point_on(id, vec3(40., 50., 900.)),
            vec3(40., 50., 25.)
        );
        assert_eq!(
            s.closest_point_on(id, vec3(-40., 150., 0.)),
            vec3(0., 100., 50.)
        );
        assert_eq!(
            s.closest_point_on(id, vec3(140., -50., 0.)),
            vec3(100., 0., 0.)
        );
    }

    /// An area 100 by 100 that rises by `rise` toward the south.
    fn rising(s: &mut AreaStore, rise: f32) -> u32 {
        s.create(
            Vec3::ZERO,
            vec3(100., 0., 0.),
            vec3(100., 100., rise),
            vec3(0., 100., rise),
        )
    }

    #[test]
    fn coplanar_needs_matching_slope() {
        let (nodes, opts) = (NodeStore::default(), GenOptions::default());
        let mut s = AreaStore::default();
        let flat = sq(&mut s, 0., 0., 100., 100., 0.);
        let also_flat = sq(&mut s, 100., 0., 200., 100., 40.);
        let steep = rising(&mut s, 100.);
        let coplanar = |a, b| s.get(a).is_coplanar(s.get(b), &nodes, &opts);
        assert!(coplanar(flat, also_flat));
        assert!(!coplanar(flat, steep) && !coplanar(steep, flat));
        assert!(coplanar(steep, steep));
        assert!(s.get(steep).is_flat(&nodes, &opts));
    }

    #[test]
    fn a_twisted_area_is_neither_flat_nor_coplanar() {
        let (nodes, opts) = (NodeStore::default(), GenOptions::default());
        let mut s = AreaStore::default();
        let twisted = s.create(
            Vec3::ZERO,
            vec3(100., 0., 0.),
            vec3(100., 100., 60.),
            Vec3::Y * 100.,
        );
        let flat = sq(&mut s, 0., 0., 100., 100., 0.);
        let (twisted, flat) = (s.get(twisted), s.get(flat));
        assert_eq!(twisted.normal(false), Vec3::Z);
        assert!(twisted.normal(true).z < 0.8);
        assert!(!twisted.is_flat(&nodes, &opts));
        assert!(!twisted.is_coplanar(flat, &nodes, &opts));
        assert!(!flat.is_coplanar(twisted, &nodes, &opts));
    }

    #[test]
    fn displacements_are_allowed_more_difference_in_slope() {
        let opts = GenOptions::default();
        let mut nodes = NodeStore::default();
        let ground = nodes.add(Vec3::ZERO, Vec3::Z, None, true);
        let mut s = AreaStore::default();
        // The normals are 22 degrees apart: a dot product of 0.93.
        let flat = sq(&mut s, 0., 0., 100., 100., 0.);
        let tilted = rising(&mut s, 40.);
        s.get_mut(flat).corner_nodes[2] = Some(ground);
        let (flat, tilted) = (s.get(flat), s.get(tilted));
        assert!(flat.is_coplanar(tilted, &nodes, &opts));
        // The tolerance is that of the area that asks.
        assert!(!tilted.is_coplanar(flat, &nodes, &opts));
    }

    #[test]
    fn a_displacement_area_need_not_be_flat() {
        let opts = GenOptions::default();
        let mut nodes = NodeStore::default();
        let ground = nodes.add(Vec3::ZERO, Vec3::Z, None, true);
        let mut s = AreaStore::default();
        let twisted = s.create(
            Vec3::ZERO,
            vec3(100., 0., 0.),
            vec3(100., 100., 200.),
            Vec3::Y * 100.,
        );
        let flat = sq(&mut s, 0., 0., 100., 100., 0.);
        s.get_mut(twisted).corner_nodes[0] = Some(ground);
        assert!(!s.get(twisted).is_flat(&nodes, &opts));
        assert!(s.get(twisted).is_coplanar(s.get(flat), &nodes, &opts));
        assert!(s.get(flat).is_coplanar(s.get(twisted), &nodes, &opts));
    }

    #[test]
    fn split_can_put_the_halves_on_the_ground() {
        let world = load(flat_room()).1;
        for place in [false, true] {
            let opts = GenOptions {
                split_place_on_ground: place,
                ..GenOptions::default()
            };
            let mut s = AreaStore::default();
            let id = sq(&mut s, -150., -100., -50., 100., 10.);
            let east = sq(&mut s, -50., -100., 50., 100., 10.);
            s.rebuild_grid();
            let nodes = &mut NodeStore::default();
            let (a, b) = s.split(id, true, 0., nodes, &world, &opts).unwrap();
            // Corners move by whole units, so stop short of the floor.
            let z = if place { 1. } else { 10. };
            assert_eq!(corners(s.get(a)).map(|c| c.z), [z; 4]);
            assert_eq!(corners(s.get(b)).map(|c| c.z), [z; 4]);
            // Corners that were together stay together.
            assert_eq!(corners(s.get(east)).map(|c| c.z), [z, 10., 10., z]);
        }
    }

    #[test]
    fn ground_is_followed_over_a_step() {
        let world = load(crate::testmaps::two_levels(16.0)).1;
        let opts = GenOptions::default();
        let z = ground_z_from(&world, &opts, vec3(-100., 0., 0.), vec3(100., 0., 0.));
        assert!(z.abs() < 0.1, "{z}");
        let z = ground_z_from(&world, &opts, vec3(100., 0., 16.), vec3(-100., 0., 0.));
        assert!((z - 16.0).abs() < 0.1, "{z}");
    }

    #[test]
    fn conversion_keeps_order_and_outgoing_links() {
        let mut s = AreaStore::default();
        let gone = sq(&mut s, 0., 0., 10., 10., 0.);
        let a = sloped(&mut s);
        let b = sq(&mut s, 100., 0., 200., 100., 0.);
        s.remove(gone);
        s.connect(a, b, Dir::East);
        s.get_mut(a).attributes = NavAttr::CROUCH;
        s.get_mut(a).ladders_up = vec![1];
        s.get_mut(a).ladders_down = vec![2];
        let areas = s.into_nav_areas();
        let mut expected = NavArea::new(a, Vec3::ZERO, vec3(100., 100., 50.), 0., 50.);
        expected.attributes = NavAttr::CROUCH;
        expected.connections[Dir::East as usize] = vec![b];
        expected.ladders_up = vec![1];
        expected.ladders_down = vec![2];
        let plain = NavArea::new(b, vec3(100., 0., 0.), vec3(200., 100., 0.), 0., 0.);
        assert_eq!(areas, [expected, plain]);
    }

    /// A reshaped area goes to the end of the cells it is in, so of two that are
    /// equally good the other one is found from then on. `get_mut` does not do
    /// that.
    #[test]
    fn a_reshaped_area_is_found_where_it_is_now_and_after_others() {
        let mut s = AreaStore::default();
        let a = sq(&mut s, 0., 0., 100., 100., 0.);
        let b = sq(&mut s, 0., 0., 100., 100., 0.);
        sq(&mut s, 900., 0., 1000., 100., 0.);
        s.rebuild_grid();
        assert_eq!(s.area_at(vec3(50., 50., 1.), 120.), Some(a));

        let corners = |x: f32| {
            [
                vec3(x, 0., 1.),
                vec3(x + 100., 0., 2.),
                vec3(x + 100., 100., 4.),
                vec3(x, 100., 3.),
            ]
        };
        let reshape = |s: &mut AreaStore, id, [nw, ne, se, sw]: [Vec3; 4]| {
            s.reshape(id, nw, ne, se, sw);
        };
        s.connect(a, b, Dir::East);
        s.get_mut(a).attributes = NavAttr::CROUCH;
        reshape(&mut s, a, corners(600.));
        assert_eq!(CORNERS.map(|c| s.get(a).corner(c)), corners(600.));
        assert_eq!(s.get(a).attributes, NavAttr::CROUCH);
        assert!(s.is_connected(a, b, Some(Dir::East)));
        assert_eq!(s.area_at(vec3(50., 50., 1.), 120.), Some(b));
        assert_eq!(s.area_at(vec3(650., 50., 9.), 120.), Some(a));

        // Back on top of the other, at the same height.
        let back = [(0., 0.), (100., 0.), (100., 100.), (0., 100.)].map(|(x, y)| vec3(x, y, 0.));
        reshape(&mut s, a, back);
        assert_eq!(s.area_at(vec3(50., 50., 1.), 120.), Some(b));
        assert_eq!(s.area_at(vec3(650., 50., 9.), 120.), None);
        assert_eq!(s.ids(), [1, 2, 3]);
    }

    #[test]
    fn the_first_area_below_has_none_in_between() {
        let mut s = AreaStore::default();
        // Rises from 0 in the north to 50 in the south.
        let slope = sloped(&mut s);
        s.rebuild_grid();
        let below = |s: &AreaStore, z: f32| s.is_first_below(slope, vec3(50., 50., z), 18.0);
        assert!(below(&s, 25.) && below(&s, 900.));
        // Up to a step into the ground.
        assert!(below(&s, 7.) && !below(&s, 6.9));
        assert!(!s.is_first_below(slope, vec3(50., 100.1, 60.), 18.0));

        let above = sq(&mut s, 0., 0., 60., 60., 40.);
        assert!(below(&s, 39.), "not over it yet");
        assert!(!below(&s, 40.));
        assert!(s.is_first_below(slope, vec3(70., 50., 40.), 18.0));
        assert!(s.is_first_below(above, vec3(50., 50., 40.), 18.0));
        // Out of the range of heights of the slope.
        s.get_mut(above).nw.z = 50.5;
        s.get_mut(above).se.z = 50.5;
        s.get_mut(above).ne_z = 50.5;
        s.get_mut(above).sw_z = 50.5;
        assert!(below(&s, 60.));
    }

    #[test]
    fn z_range_covers_all_corners() {
        for lowest in 0..4 {
            let mut z = [5.0; 4];
            z[lowest] = 1.0;
            z[(lowest + 1) % 4] = 9.0;
            let mut s = AreaStore::default();
            let id = s.create(
                vec3(0., 0., z[0]),
                vec3(1., 0., z[1]),
                vec3(1., 1., z[2]),
                vec3(0., 1., z[3]),
            );
            assert_eq!(s.get(id).z_range(), (1.0, 9.0));
        }
    }
}
