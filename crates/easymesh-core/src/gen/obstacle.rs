//! Puts areas on top of fences, railings and low walls, so that there is a way
//! over them.

use glam::{vec3, Vec3};

use super::area::{Area, AreaStore};
use super::build::{next, nodes_between};
use super::node::{NodeId, NodeStore};
use super::options::GenOptions;
use super::sample::moved;
use super::{Stopped, GENERATION_STEP_SIZE};
use crate::collision::World;
use crate::nav::{Dir, NavAttr};

/// Areas on top of obstacles are at least this wide.
const MIN_WIDTH: f32 = 10.0;

/// Moves areas with an obstacle inside them on top of it, and adds areas on top
/// of obstacles between two others. Does nothing if `opts.fence_tops` is off.
///
/// Every area on top of an obstacle is compared to all others in the end. `stop`
/// is asked before each whether to give up, which leaves the overlaps.
pub fn handle_obstacle_top_areas(
    nodes: &NodeStore,
    areas: &mut AreaStore,
    _world: &World,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), Stopped> {
    if !opts.fence_tops {
        return Ok(());
    }
    raise_obstructed_areas(nodes, areas, opts);
    create_obstacle_top_areas(nodes, areas, opts);
    remove_overlapping_obstacle_tops(areas, opts, stop)
}

/// Something that is in the way through a whole area.
struct Obstacle {
    /// The direction it is in the way of.
    dir: Dir,
    /// The heights of its top along the left and the right edge, looking in
    /// that direction.
    tops: [f32; 2],
    /// The distance to it from the edge behind.
    start: f32,
}

/// Raises areas of one cell that have an obstacle through them on top of it.
/// Next to stairs they are removed instead.
///
/// Larger areas never have an obstacle inside them.
fn raise_obstructed_areas(nodes: &NodeStore, areas: &mut AreaStore, opts: &GenOptions) {
    let mut unwanted = Vec::new();
    for id in areas.ids() {
        let area = areas.get(id);
        if area.size_x() != GENERATION_STEP_SIZE || area.size_y() != GENERATION_STEP_SIZE {
            continue;
        }
        let Some(obstacle) = highest_obstacle(nodes, areas, opts, area) else {
            continue;
        };
        let by_stairs = Dir::ALL
            .iter()
            .any(|&dir| leads_to_stairs(areas, area, dir));
        if by_stairs {
            unwanted.push(id);
        } else {
            raise(areas, id, &obstacle);
        }
    }
    for id in unwanted {
        areas.remove(id);
    }
}

fn leads_to_stairs(areas: &AreaStore, area: &Area, dir: Dir) -> bool {
    area.connect[dir as usize]
        .iter()
        .any(|&other| areas.get(other).attributes.contains(NavAttr::STAIRS))
}

/// The highest obstacle that is in the way along both edges of the area, or
/// along one if the area leads to stairs in that direction.
fn highest_obstacle(
    nodes: &NodeStore,
    areas: &AreaStore,
    opts: &GenOptions,
    area: &Area,
) -> Option<Obstacle> {
    let mut highest = None;
    let mut highest_top = f32::MIN;
    for dir in Dir::ALL {
        let side = dir as usize;
        let mut tops = [f32::MIN; 2];
        let mut start = GENERATION_STEP_SIZE;
        let mut edges = 0;
        // The corners behind, on the left and on the right.
        for (top, corner) in tops.iter_mut().zip([(side + 3) % 4, (side + 2) % 4]) {
            let Some(node) = area.corner_nodes[corner].map(|id| nodes.get(id)) else {
                continue;
            };
            let height = node.obstacle_height[side];
            if height > opts.hull.step_height {
                edges += 1;
                *top = node.pos.z + height;
                start = start.min(node.obstacle_start[side]);
            }
        }
        let needed = if leads_to_stairs(areas, area, dir) {
            1
        } else {
            2
        };
        let top = tops[0].max(tops[1]);
        if edges >= needed && top > highest_top {
            highest_top = top;
            highest = Some(Obstacle { dir, tops, start });
        }
    }
    highest
}

/// Puts an area on top of the obstacle and makes it narrow. It only stays
/// linked to what is in front of and behind the obstacle.
///
/// Two mistakes of the engine are kept. It takes the distance to the near side
/// of the obstacle for that to the far side too, so the area is always as
/// narrow as possible and begins `MIN_WIDTH` / 2 before the obstacle. And an
/// area with an obstacle to the east is moved to the western edge of its cell.
fn raise(areas: &mut AreaStore, id: u32, obstacle: &Obstacle) {
    let area = areas.get(id);
    let [mut west, mut north, mut east, mut south] = [area.nw.x, area.nw.y, area.se.x, area.se.y];
    let [mut west_z, mut east_z] = obstacle.tops;
    let (start, end) = widened(obstacle.start, obstacle.start, GENERATION_STEP_SIZE);
    match obstacle.dir {
        Dir::North => {
            north = south - end;
            south -= start;
        }
        Dir::South => {
            south = north + end;
            north += start;
            std::mem::swap(&mut west_z, &mut east_z);
        }
        Dir::East | Dir::West => {
            if obstacle.dir == Dir::East {
                east = west + end;
            }
            west = east - end;
            east -= start;
            std::mem::swap(&mut west_z, &mut east_z);
        }
    }
    areas.reshape(
        id,
        vec3(west, north, west_z),
        vec3(east, north, east_z),
        vec3(east, south, east_z),
        vec3(west, south, west_z),
    );

    // So that nobody walks along the top.
    for side in [obstacle.dir.left(), obstacle.dir.right()] {
        while let Some(&beside) = areas.get(id).connect[side as usize].first() {
            areas.disconnect(id, beside);
            areas.disconnect(beside, id);
        }
    }
    let area = areas.get_mut(id);
    area.attributes |= NavAttr::NO_MERGE | NavAttr::OBSTACLE_TOP;
    area.attributes -= NavAttr::JUMP;
    // The corners are somewhere else now.
    area.corner_nodes = [None; 4];
}

/// Moves the ends of an obstacle apart if it is narrower than `MIN_WIDTH`,
/// keeping them between 0 and `limit`.
fn widened(start: f32, end: f32, limit: f32) -> (f32, f32) {
    let width = end - start;
    if width >= MIN_WIDTH {
        return (start, end);
    }
    let start = (start - (MIN_WIDTH - width) / 2.0).max(0.0);
    let end = start + MIN_WIDTH;
    let excess = (end - limit).max(0.0);
    (start - excess, end - excess)
}

/// Adds an area on top of each obstacle that is between two linked areas, and
/// makes the way lead over it.
///
/// As in the engine, this ends at the first area, oldest first, that is on top
/// of an obstacle or a jump area. The areas after it are not looked at.
fn create_obstacle_top_areas(nodes: &NodeStore, areas: &mut AreaStore, opts: &GenOptions) {
    let skipped = NavAttr::JUMP | NavAttr::OBSTACLE_TOP;
    // The new ones are all on top of obstacles, so there is no need to go on to
    // those.
    for id in areas.ids() {
        if areas.get(id).attributes.intersects(skipped) {
            return;
        }
        for dir in Dir::ALL {
            // A new area goes to the end of the links while the one it takes the
            // place of is removed. The link that moves up into its place is
            // passed over, as in the engine.
            for index in 0..areas.get(id).connect[dir as usize].len() {
                let Some(&other) = areas.get(id).connect[dir as usize].get(index) else {
                    break;
                };
                if areas.get(other).attributes.intersects(skipped) {
                    continue;
                }
                let found = obstacle_between(nodes, areas, opts, id, other, dir, false)
                    .or_else(|| obstacle_between(nodes, areas, opts, id, other, dir, true));
                if let Some(corners) = found {
                    add_obstacle_top(areas, id, other, dir, corners);
                }
            }
        }
    }
}

/// The corners, clockwise from the north-west, of an area on top of what is
/// between two areas. `to` is on the `dir` side of `from`. There has to be an
/// obstacle in the way at every node along the side they share.
///
/// Either that obstacle is between one row of nodes and the next, or, if
/// `is_peak`, it is where the row in between is higher than both areas.
fn obstacle_between(
    nodes: &NodeStore,
    areas: &AreaStore,
    opts: &GenOptions,
    from: u32,
    to: u32,
    dir: Dir,
    is_peak: bool,
) -> Option<[Vec3; 4]> {
    let (center, half_length) = areas.compute_portal(from, to, dir);
    if half_length <= 0.0 {
        return None;
    }

    let side = dir as usize;
    let corners = areas.get(from).corner_nodes;
    // From left to right.
    let (first, last) = (corners[side], corners[(side + 1) % 4]);
    let (mut lowest, mut highest) = (f32::MAX, 0.0_f32);
    let (mut start, mut end) = (GENERATION_STEP_SIZE, 0.0_f32);
    // The ground and the height of the obstacle above it, at both ends.
    let (mut left, mut right) = ((0.0, 0.0), (0.0, 0.0));
    for id in nodes_between(nodes, first, last, dir.right()) {
        let node = nodes.get(id);
        let distance_sq = (node.pos - center).truncate().length_squared();
        if distance_sq >= (half_length + 1.0) * (half_length + 1.0) {
            continue;
        }
        let mut height = node.obstacle_height[side];
        let mut extent = (node.obstacle_start[side], node.obstacle_end[side]);
        if is_peak {
            let rise = rise_to_peak(nodes, areas, opts, id, to, dir);
            height = rise.unwrap_or(0.0);
            if rise.is_some() {
                let half_width = MIN_WIDTH / 2.0;
                extent = (
                    GENERATION_STEP_SIZE - half_width,
                    GENERATION_STEP_SIZE + half_width,
                );
            }
        }
        lowest = lowest.min(height);
        highest = highest.max(height);
        start = start.min(extent.0);
        end = end.max(extent.1);
        if left.1 == 0.0 {
            left = (node.pos.z, height);
        }
        right = (node.pos.z, height);
    }

    let min_height = opts.hull.step_height;
    if highest <= min_height || lowest <= min_height {
        return None;
    }
    // It is highest somewhere in the middle, so go by that.
    if highest > left.1 && highest > right.1 {
        left.1 = highest;
        right.1 = highest;
    }
    if matches!(dir, Dir::South | Dir::West) {
        std::mem::swap(&mut left, &mut right);
    }
    let limit = GENERATION_STEP_SIZE * if is_peak { 2.0 } else { 1.0 };
    let (start, end) = widened(start, end, limit);
    let half_width = (end - start) / 2.0;
    let center = moved(center, dir, start + half_width);
    let (half_x, half_y) = match dir {
        Dir::North | Dir::South => (half_length, half_width),
        Dir::East | Dir::West => (half_width, half_length),
    };
    // To the east and west the ends are in the north and south, but the engine
    // uses their heights for the west and east edge there too.
    let (west_z, east_z) = (left.0 + left.1, right.0 + right.1);
    Some([
        vec3(center.x - half_x, center.y - half_y, west_z),
        vec3(center.x + half_x, center.y - half_y, east_z),
        vec3(center.x + half_x, center.y + half_y, east_z),
        vec3(center.x - half_x, center.y + half_y, west_z),
    ])
}

/// How far up it is from a node to the next one toward `dir`, if that is more
/// than a step, not in `to` yet, and the one after it is in `to`, at about the
/// height of the first.
fn rise_to_peak(
    nodes: &NodeStore,
    areas: &AreaStore,
    opts: &GenOptions,
    node: NodeId,
    to: u32,
    dir: Dir,
) -> Option<f32> {
    /// How close to an area a node has to be to be on it.
    const ON_AREA: f32 = 2.0;

    let max_step = opts.hull.step_height;
    let contains = |pos: Vec3| areas.is_first_below(to, pos, max_step);
    let pos = nodes.get(node).pos;
    if contains(pos) {
        return None;
    }
    let peak = next(nodes, node, dir)?;
    let peak_pos = nodes.get(peak).pos;
    let rise = peak_pos.z - pos.z;
    if rise <= max_step {
        return None;
    }
    let area_z = areas.get(to).get_z(peak_pos.x, peak_pos.y);
    if contains(peak_pos) && (peak_pos.z - area_z).abs() < ON_AREA {
        return None;
    }
    let beyond = nodes.get(next(nodes, peak, dir)?).pos;
    (contains(beyond) && (pos.z - beyond.z).abs() <= max_step).then_some(rise)
}

/// Adds an area between two others, in place of the links between them.
fn add_obstacle_top(areas: &mut AreaStore, from: u32, to: u32, dir: Dir, corners: [Vec3; 4]) {
    let [nw, ne, se, sw] = corners;
    let top = areas.create(nw, ne, se, sw);
    areas.get_mut(top).attributes =
        areas.get(from).attributes | NavAttr::NO_MERGE | NavAttr::OBSTACLE_TOP;

    let back = dir.opposite();
    areas.disconnect(from, to);
    areas.connect(from, top, dir);
    areas.connect(top, from, back);
    areas.connect(top, to, dir);
    if areas.is_connected(to, from, Some(back)) {
        areas.disconnect(to, from);
        areas.connect(to, top, back);
    }
}

/// Removes areas on top of obstacles that are too steep, and of each two that
/// overlap the smaller one.
fn remove_overlapping_obstacle_tops(
    areas: &mut AreaStore,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), Stopped> {
    let mut tops = areas.ids();
    tops.retain(|&id| areas.get(id).attributes.contains(NavAttr::OBSTACLE_TOP));

    let mut unwanted = Vec::new();
    for (index, &id) in tops.iter().enumerate() {
        if stop() {
            return Err(Stopped);
        }
        let area = areas.get(id);
        if area.normal(false).z.min(area.normal(true).z) < opts.slope_limit {
            unwanted.push(id);
        }
        for &other in &tops[index + 1..] {
            let other = areas.get(other);
            if area.overlaps_xy(other) {
                unwanted.push(less_useful(area, other).id);
            }
        }
    }
    // An area can be in there more than once.
    unwanted.sort_unstable();
    unwanted.dedup();
    for id in unwanted {
        areas.remove(id);
    }
    Ok(())
}

/// Which of two overlapping areas to remove: the smaller one. If they are the
/// same size that is the first, unless they are the same altogether.
fn less_useful<'a>(area: &'a Area, other: &'a Area) -> &'a Area {
    // This includes the heights of these two corners.
    let contains_other = area.nw.cmple(other.nw).all() && area.se.cmpge(other.se).all();
    let size = |area: &Area| area.size_x() * area.size_y();
    if contains_other || size(area) > size(other) {
        other
    } else {
        area
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::test_support::{
        all, assert_links_consistent, extent, links, load, reaches, refined, refined_with, Tiles,
        NONE,
    };
    use crate::testmaps::{fence, flat_room, two_levels};

    const TOP: NavAttr = NavAttr::NO_MERGE.union(NavAttr::OBSTACLE_TOP);

    fn tops(areas: &AreaStore) -> Vec<&Area> {
        let mut tops = all(areas);
        tops.retain(|a| a.attributes.contains(NavAttr::OBSTACLE_TOP));
        tops
    }

    fn rounded(values: [f32; 4]) -> [f32; 4] {
        values.map(|v| (v * 10.0).round() / 10.0)
    }

    /// The heights of the corners, clockwise from the north-west.
    fn heights(a: &Area) -> [f32; 4] {
        [a.nw.z, a.ne_z, a.se.z, a.sw_z]
    }

    // Whole maps.

    /// `flat_room` with a wall from x = 8 to 16, between the samples at 0 and
    /// 25.
    fn wall_between_samples(top: f32) -> MapBuilder {
        flat_room().solid_box(vec3(8., -200., 0.), vec3(16., 200., top))
    }

    /// The 14 cells with the wall in them are raised. As the wall is to the east
    /// of their western corners, they end up at the western edge of the cell and
    /// not on the wall.
    #[test]
    fn low_fence_gets_an_obstacle_top_and_links_both_sides() {
        let areas = refined(wall_between_samples(40.0));
        let mut found = tops(&areas);
        found.sort_by(|a, b| a.nw.y.total_cmp(&b.nw.y));
        assert_eq!(found.len(), 14);
        for (row, top) in found.iter().enumerate() {
            let north = -175. + 25. * row as f32;
            assert_eq!(rounded(extent(top)), [0., north, 10., north + 25.]);
            assert_eq!(rounded(heights(top)), [40.; 4]);
            assert_eq!((top.attributes, &top.incoming), (TOP, &NONE));
            assert_eq!(top.corner_nodes, [None; 4]);
            let (mut west, mut east) = (Vec::new(), Vec::new());
            for a in all(&areas) {
                if a.contains_xy(-1., north + 12.5) {
                    west.push(a.id);
                } else if a.contains_xy(26., north + 12.5) {
                    east.push(a.id);
                }
            }
            let expected = links([(Dir::East, &east), (Dir::West, &west)]);
            assert_eq!((west.len(), east.len()), (1, 1));
            assert_eq!(top.connect, expected);
        }
        assert_sides_reach_each_other(&areas, true);
    }

    /// Whether the ground in the far west and in the far east lead to one
    /// another.
    fn assert_sides_reach_each_other(areas: &AreaStore, expected: bool) {
        let at = |x: f32| all(areas).into_iter().find(|a| a.contains_xy(x, 0.));
        let [west, east] = [-170., 170.].map(|x| at(x).expect("both sides have areas").id);
        assert_eq!(reaches(areas, west, east), expected);
        assert_eq!(reaches(areas, east, west), expected);
    }

    #[test]
    fn fence_tops_off_leaves_no_obstacle_top() {
        let opts = GenOptions {
            fence_tops: false,
            ..GenOptions::default()
        };
        let areas = refined_with(wall_between_samples(40.0), &[], &opts);
        assert!(tops(&areas).is_empty());
        let mut cells = all(&areas);
        cells.retain(|a| a.attributes == NavAttr::NO_MERGE);
        assert_eq!(cells.len(), 14);
        assert!(cells.iter().all(|a| (a.nw.x, a.se.x) == (0., 25.)));
        assert!(cells.iter().all(|a| rounded(heights(a)) == [0.; 4]));
    }

    /// One that is no higher than a step is walked over.
    #[test]
    fn a_step_high_fence_is_no_obstacle() {
        for (top, expected) in [(17.0, 0), (19.0, 14)] {
            let areas = refined(wall_between_samples(top));
            assert_eq!(tops(&areas).len(), expected, "{top}");
        }
    }

    /// A fence at x = 0 is not between two samples, but at one. Up to about 36
    /// that is on top of the fence. The areas on both slopes are jump areas,
    /// and two of those in a row are not bridged.
    #[test]
    fn a_low_fence_at_a_sample_separates_the_sides() {
        let areas = refined(fence(30.0, 8.0));
        let found: Vec<_> = all(&areas).into_iter().map(extent).collect();
        assert_eq!(found.len(), 2);
        assert!(found.contains(&[-175., -175., -25., 175.]));
        assert!(found.contains(&[25., -175., 175., 175.]));
        assert!(all(&areas).iter().all(|a| a.connect == NONE));
    }

    /// Any higher, and the check for floor around the sample misses the ground
    /// beside the fence. So the sampler does not get past it at all.
    #[test]
    fn a_higher_fence_at_a_sample_is_not_climbed() {
        for height in [40.0, 220.0] {
            let areas = refined(fence(height, 8.0));
            assert_eq!(areas.ids(), [1], "{height}");
            assert_eq!(extent(areas.get(1)), [-175., -175., -25., 175.]);
            assert_eq!(areas.get(1).attributes, NavAttr::empty());
            assert_eq!(areas.get(1).connect, NONE);
        }
    }

    #[test]
    fn tall_fence_separates_the_sides() {
        let spots = [vec3(-100., 0., 1.), vec3(100., 0., 1.)];
        for map in [fence(220.0, 8.0), wall_between_samples(220.0)] {
            let areas = refined_with(map, &spots, &GenOptions::default());
            assert!(tops(&areas).is_empty());
            assert_sides_reach_each_other(&areas, false);
        }
        // The sampler climbs up to 200, but cells are only made where a
        // crouching jump of 64 is enough.
        for (top, expected) in [(63.0, true), (66.0, false)] {
            let areas = refined(wall_between_samples(top));
            assert_sides_reach_each_other(&areas, expected);
        }
    }

    /// The upper level is 40 up, and the parapet at its edge 64. The jump areas
    /// between the levels are replaced by links, and those lead over a new area
    /// on top of the parapet. It is 8.97 wide, so it is widened to 10.
    #[test]
    fn a_parapet_gets_a_new_area_on_top() {
        let map = flat_room()
            .solid_box(vec3(8., -200., 0.), vec3(16., 200., 64.))
            .solid_box(vec3(16., -200., 0.), vec3(200., 200., 40.));
        let areas = refined(map);
        let [top] = tops(&areas)[..] else {
            panic!("one top");
        };
        assert_eq!(top.id, *areas.ids().last().expect("areas"));
        assert_eq!(rounded(extent(top)), [7., -175., 17., 175.]);
        assert_eq!(rounded(heights(top)), [64.; 4]);
        assert_eq!((top.attributes, &top.incoming), (TOP, &NONE));
        let at = |x: f32| {
            let found = all(&areas).into_iter().find(|a| a.contains_xy(x, 0.));
            found.expect("an area")
        };
        let (lower, upper) = (at(-100.), at(100.));
        assert_eq!(areas.ids().len(), 3);
        assert_eq!(extent(lower), [-175., -175., 0., 175.]);
        assert_eq!(extent(upper), [25., -175., 175., 175.]);
        assert_eq!(lower.connect, links([(Dir::East, &[top.id])]));
        assert_eq!(upper.connect, links([(Dir::West, &[top.id])]));
        let both = links([(Dir::East, &[upper.id]), (Dir::West, &[lower.id])]);
        assert_eq!(top.connect, both);
    }

    #[test]
    fn a_ledge_without_a_parapet_gets_nothing() {
        assert!(tops(&refined(two_levels(40.0))).is_empty());
    }

    // Raising.

    fn obstruct(tiles: &mut Tiles, at: (usize, usize), dir: Dir, height: f32, extent: [f32; 2]) {
        let id = tiles.node(at.0, at.1);
        let node = tiles.nodes.get_mut(id);
        node.obstacle_height[dir as usize] = height;
        node.obstacle_start[dir as usize] = extent[0];
        node.obstacle_end[dir as usize] = extent[1];
    }

    fn handle(tiles: &mut Tiles) {
        let world = load(flat_room()).1;
        let opts = GenOptions::default();
        handle_obstacle_top_areas(&tiles.nodes, &mut tiles.areas, &world, &opts, &mut || false)
            .unwrap();
        assert_links_consistent(&tiles.areas);
    }

    /// One cell in the middle of 3 by 3 nodes' cells, with what its corners on
    /// the side away from `dir` have in the way.
    fn cell_with(dir: Dir, [first, second]: [f32; 2], start: f32) -> Tiles {
        let mut tiles = Tiles::with(&[[1, 1, 2, 2]]);
        let corners = match dir {
            Dir::North => [(1, 2), (2, 2)],
            Dir::East => [(1, 1), (1, 2)],
            Dir::South => [(1, 1), (2, 1)],
            Dir::West => [(2, 1), (2, 2)],
        };
        // The far side is not looked at.
        obstruct(&mut tiles, corners[0], dir, first, [start + 2.0, 24.0]);
        obstruct(&mut tiles, corners[1], dir, second, [start, 20.0]);
        tiles
    }

    /// The obstacle begins 6 in, so the area goes from 1 to 11, except to the
    /// east where it goes from 0 to 10. There the heights at the north and the
    /// south end also go to the east and the west.
    #[test]
    fn an_obstructed_cell_is_raised_onto_the_obstacle() {
        // The first height is that of the western or northern corner.
        for (dir, edges, [west, east]) in [
            (Dir::North, [25., 39., 50., 49.], [40., 44.]),
            (Dir::East, [25., 25., 35., 50.], [44., 40.]),
            (Dir::South, [25., 26., 50., 36.], [40., 44.]),
            (Dir::West, [39., 25., 49., 50.], [40., 44.]),
        ] {
            let mut tiles = cell_with(dir, [40., 44.], 6.0);
            tiles.areas.get_mut(1).attributes = NavAttr::CROUCH | NavAttr::JUMP | NavAttr::NO_MERGE;
            tiles.areas.rebuild_grid();
            handle(&mut tiles);
            let area = tiles.areas.get(1);
            assert_eq!(extent(area), edges, "{dir:?}");
            assert_eq!(heights(area), [west, east, east, west], "{dir:?}");
            assert_eq!(area.attributes, NavAttr::CROUCH | TOP);
            assert_eq!(area.corner_nodes, [None; 4]);
            // It is found where it is now.
            let center = vec3((edges[0] + edges[2]) / 2., (edges[1] + edges[3]) / 2., 50.);
            assert_eq!(tiles.areas.area_at(center, 120.), Some(1));
        }
    }

    #[test]
    fn raised_areas_stay_within_their_cell() {
        for (start, north, south) in [
            (3., 40., 50.),
            (5., 40., 50.),
            (19., 26., 36.),
            (22., 25., 35.),
        ] {
            let mut tiles = cell_with(Dir::North, [40., 40.], start);
            handle(&mut tiles);
            let area = tiles.areas.get(1);
            assert_eq!((area.nw.y, area.se.y), (north, south), "{start}");
        }
    }

    #[test]
    fn obstacles_have_to_block_both_edges_and_be_higher_than_a_step() {
        for (heights, raised) in [
            ([40., 0.], false),
            ([0., 40.], false),
            ([40., 18.], false),
            ([18.5, 18.5], true),
        ] {
            let mut tiles = cell_with(Dir::North, heights, 6.0);
            handle(&mut tiles);
            assert_eq!(!tops(&tiles.areas).is_empty(), raised, "{heights:?}");
        }
    }

    #[test]
    fn the_highest_obstacle_decides_the_direction() {
        for (west_height, edges) in [
            // The first of two that are as high.
            (40., [25., 39., 50., 49.]),
            (41., [39., 25., 49., 50.]),
        ] {
            let mut tiles = cell_with(Dir::North, [40., 40.], 6.0);
            obstruct(&mut tiles, (2, 1), Dir::West, west_height, [6., 20.]);
            obstruct(&mut tiles, (2, 2), Dir::West, west_height, [6., 20.]);
            handle(&mut tiles);
            assert_eq!(extent(tiles.areas.get(1)), edges, "{west_height}");
        }
    }

    #[test]
    fn only_single_cells_are_raised() {
        for size in [[0, 0, 2, 1], [0, 0, 1, 2]] {
            let mut tiles = Tiles::with(&[size]);
            for (x, y) in [(0, size[3]), (size[2], size[3])] {
                obstruct(&mut tiles, (x, y), Dir::North, 40., [6., 20.]);
            }
            handle(&mut tiles);
            assert!(tops(&tiles.areas).is_empty(), "{size:?}");
        }
    }

    /// Links to the sides are removed both ways, those across stay.
    #[test]
    fn a_raised_area_is_not_linked_sideways() {
        let around = [[1, 0, 2, 1], [2, 1, 3, 2], [1, 2, 2, 3], [0, 1, 1, 2]];
        for (dir, kept) in [
            (Dir::North, [(Dir::North, 2), (Dir::South, 4)]),
            (Dir::East, [(Dir::East, 3), (Dir::West, 5)]),
        ] {
            let mut tiles = cell_with(dir, [40., 40.], 6.0);
            for tile in around {
                tiles.add(tile);
            }
            handle(&mut tiles);
            let [first, second] = kept;
            let expected = links([(first.0, &[first.1]), (second.0, &[second.1])]);
            assert_eq!(tiles.areas.get(1).connect, expected, "{dir:?}");
            for id in 2..=5 {
                let linked = kept.iter().any(|&(_, other)| other == id);
                assert_eq!(tiles.areas.is_connected(id, 1, None), linked, "{id}");
            }
        }
    }

    /// Beside stairs, areas with an obstacle are removed. Toward the stairs one
    /// blocked edge is enough.
    #[test]
    fn obstructed_cells_by_stairs_are_removed() {
        let by_stairs = |dir: Dir, heights: [f32; 2]| {
            let mut tiles = cell_with(dir, heights, 6.0);
            // To the north.
            let stairs = tiles.add([1, 0, 2, 1]);
            tiles.areas.get_mut(stairs).attributes = NavAttr::STAIRS;
            handle(&mut tiles);
            assert!(tops(&tiles.areas).is_empty());
            tiles.areas.ids()
        };
        assert_eq!(by_stairs(Dir::North, [40., 40.]), [2]);
        assert_eq!(by_stairs(Dir::North, [40., 0.]), [2]);
        assert_eq!(by_stairs(Dir::North, [0., 40.]), [2]);
        assert_eq!(by_stairs(Dir::East, [40., 40.]), [2]);
        assert_eq!(by_stairs(Dir::East, [40., 0.]), [1, 2]);
        assert_eq!(by_stairs(Dir::North, [0., 0.]), [1, 2]);
    }

    // New areas.

    /// Two areas 3 cells long with `gap` cells between them, linked both ways.
    /// Area 1 leads to area 2 toward `dir`. `z` gives the height by the steps
    /// taken toward `dir`.
    fn facing(dir: Dir, gap: usize, z: impl Fn(usize) -> f32) -> Tiles {
        let end = gap + 2;
        let steps = |x: usize, y: usize| match dir {
            Dir::North => end - y,
            Dir::East => x,
            Dir::South => y,
            Dir::West => end - x,
        };
        let across_x = matches!(dir, Dir::North | Dir::South);
        let mut tiles = if across_x {
            Tiles::sized(3, end, |x, y| z(steps(x, y)))
        } else {
            Tiles::sized(end, 3, |x, y| z(steps(x, y)))
        };
        let strip = |low: usize| {
            if across_x {
                [0, low, 3, low + 1]
            } else {
                [low, 0, low + 1, 3]
            }
        };
        let (near, far) = match dir {
            Dir::North | Dir::West => (gap + 1, 0),
            Dir::East | Dir::South => (0, gap + 1),
        };
        tiles.add(strip(near));
        tiles.add(strip(far));
        tiles.areas.connect(1, 2, dir);
        tiles.areas.connect(2, 1, dir.opposite());
        tiles
    }

    /// The node on the side of area 1 that faces area 2, from the north or west.
    fn on_edge(dir: Dir, gap: usize, index: usize) -> (usize, usize) {
        match dir {
            Dir::North => (index, gap + 1),
            Dir::East => (1, index),
            Dir::South => (index, 1),
            Dir::West => (gap + 1, index),
        }
    }

    /// The obstacle is 6 to 18 away and gets higher from one end to the other.
    /// To the east and west the engine makes the area slope the wrong way, along
    /// its short side.
    #[test]
    fn an_obstacle_between_areas_gets_an_area_on_top() {
        for (dir, edges, [west, east]) in [
            (Dir::North, [0., 32., 75., 44.], [30., 32.]),
            (Dir::East, [31., 0., 43., 75.], [30., 32.]),
            (Dir::South, [0., 31., 75., 43.], [30., 32.]),
            (Dir::West, [32., 0., 44., 75.], [30., 32.]),
        ] {
            let mut tiles = facing(dir, 1, |_| 0.0);
            for (index, height) in [30., 30.5, 31., 32.].into_iter().enumerate() {
                let at = on_edge(dir, 1, index);
                obstruct(
                    &mut tiles,
                    at,
                    dir,
                    height,
                    [6. + index as f32, 15. + index as f32],
                );
            }
            tiles.areas.get_mut(1).attributes = NavAttr::CROUCH;
            handle(&mut tiles);
            assert_eq!(tiles.areas.ids(), [1, 2, 3], "{dir:?}");
            let top = tiles.areas.get(3);
            assert_eq!(extent(top), edges, "{dir:?}");
            assert_eq!(heights(top), [west, east, east, west], "{dir:?}");
            assert_eq!(top.attributes, NavAttr::CROUCH | TOP);
            let back = dir.opposite();
            assert_eq!(top.connect, links([(dir, &[2]), (back, &[1])]));
            assert_eq!(tiles.areas.get(1).connect, links([(dir, &[3])]));
            assert_eq!(tiles.areas.get(2).connect, links([(back, &[3])]));
        }
    }

    /// Two areas with this in the way at the four nodes between them, and what
    /// is made of that.
    fn top_over(obstacles: [f32; 4]) -> Option<[f32; 4]> {
        let mut tiles = facing(Dir::East, 1, |_| 0.0);
        for (index, height) in obstacles.into_iter().enumerate() {
            obstruct(&mut tiles, (1, index), Dir::East, height, [6., 18.]);
        }
        handle(&mut tiles);
        let found = tops(&tiles.areas);
        assert!(found.len() <= 1);
        found.first().map(|top| heights(top))
    }

    #[test]
    fn every_node_has_to_be_obstructed_by_more_than_a_step() {
        assert_eq!(top_over([18.5; 4]), Some([18.5; 4]));
        assert_eq!(top_over([18.; 4]), None);
        for missing in 0..4 {
            let mut obstacles = [30.; 4];
            obstacles[missing] = 18.;
            assert_eq!(top_over(obstacles), None, "{missing}");
        }
    }

    #[test]
    fn an_obstacle_that_is_highest_in_the_middle_is_level() {
        assert_eq!(top_over([30., 40., 31., 32.]), Some([40.; 4]));
        // As high at one end.
        assert_eq!(top_over([30., 32., 31., 32.]), Some([30., 32., 32., 30.]));
    }

    /// Only the nodes along the part that both areas share are looked at.
    #[test]
    fn nodes_beside_the_way_do_not_matter() {
        for (row, expected) in [(0, true), (1, false), (2, false), (3, true)] {
            let mut tiles = Tiles::sized(3, 3, |_, _| 0.0);
            tiles.add([0, 0, 1, 3]);
            tiles.add([2, 1, 3, 2]);
            tiles.areas.connect(1, 2, Dir::East);
            for index in 0..4 {
                let height = if index == row { 0. } else { 30. };
                obstruct(&mut tiles, (1, index), Dir::East, height, [6., 18.]);
            }
            handle(&mut tiles);
            let found = tops(&tiles.areas);
            assert_eq!(found.len() == 1, expected, "{row}");
            if let Some(top) = found.first() {
                assert_eq!(extent(top), [31., 25., 43., 50.]);
                // The way back is not made up.
                assert_eq!(tiles.areas.get(2).connect, NONE);
                assert_eq!(tiles.areas.get(2).incoming, links([(Dir::West, &[3])]));
            }
        }
    }

    /// With two cells between the areas, the obstacle is where the nodes in the
    /// middle are higher.
    #[test]
    fn a_higher_row_of_nodes_gets_an_area_on_top() {
        for dir in Dir::ALL {
            let mut tiles = facing(dir, 2, |steps| if steps == 2 { 30.0 } else { 0.0 });
            handle(&mut tiles);
            let expected = if matches!(dir, Dir::North | Dir::South) {
                [0., 45., 75., 55.]
            } else {
                [45., 0., 55., 75.]
            };
            let [top] = tops(&tiles.areas)[..] else {
                panic!("one top toward {dir:?}");
            };
            assert_eq!(extent(top), expected, "{dir:?}");
            assert_eq!(heights(top), [30.; 4]);
        }
    }

    #[test]
    fn a_row_of_nodes_is_only_a_peak_between_level_areas() {
        let found = |z: [f32; 5]| {
            let mut tiles = facing(Dir::East, 2, |steps| z[steps]);
            handle(&mut tiles);
            !tops(&tiles.areas).is_empty()
        };
        assert!(found([0., 0., 18.5, 0., 0.]));
        assert!(!found([0., 0., 18., 0., 0.]));
        assert!(found([0., 0., 40., 18., 18.]));
        assert!(found([18., 18., 40., 0., 0.]));
        assert!(!found([0., 0., 40., 18.5, 18.5]));
        assert!(!found([18.5, 18.5, 40., 0., 0.]));
    }

    /// The way over the middle has to begin outside the other area and end on it.
    /// How near the middle is to the height of the other area only matters where
    /// that is.
    #[test]
    fn a_peak_is_between_the_areas() {
        let found = |z: [f32; 6], west: f32, west_z: f32| {
            let mut tiles = Tiles::sized(5, 3, |x, _| z[x]);
            tiles.add([0, 0, 1, 3]);
            tiles.add([3, 0, 5, 3]);
            tiles.areas.connect(1, 2, Dir::East);
            let area = tiles.areas.get_mut(2);
            (area.nw.x, area.nw.z, area.sw_z) = (west, west_z, west_z);
            handle(&mut tiles);
            !tops(&tiles.areas).is_empty()
        };
        let hill = [0., 0., 30., 0., 0., 0.];
        assert!(found(hill, 75., 0.));
        assert!(!found(hill, 25., 0.), "begins on the other area");
        assert!(!found(hill, 100., 0.), "ends before the other area");
        assert!(found([0., 0., 30., 12., 12., 12.], 75., 29.));
    }

    /// If the higher node is on the other area, that is just higher ground.
    #[test]
    fn higher_ground_is_not_a_peak() {
        for (z, expected) in [(30.0, false), (28.5, false), (27.5, true)] {
            let mut tiles = facing(Dir::East, 1, |steps| if steps >= 2 { 30.0 } else { 0.0 });
            // The second area now has nodes beyond, level with the first.
            for y in 0..4 {
                let node = tiles.node(3, y);
                tiles.nodes.get_mut(node).pos.z = 10.0;
            }
            let area = tiles.areas.get_mut(2);
            (area.nw.z, area.sw_z, area.ne_z, area.se.z) = (z, z, 10.0, 10.0);
            handle(&mut tiles);
            assert_eq!(!tops(&tiles.areas).is_empty(), expected, "{z}");
        }
    }

    /// Area 1 leads east to three others, each behind an obstacle. The link
    /// after one that is replaced moves up and is passed over.
    #[test]
    fn the_link_after_one_that_was_replaced_is_skipped() {
        let mut tiles = Tiles::sized(3, 3, |_, _| 0.0);
        tiles.add([0, 0, 1, 3]);
        for row in 0..3 {
            let other = tiles.add([2, row, 3, row + 1]);
            tiles.areas.connect(1, other, Dir::East);
        }
        for row in 0..4 {
            obstruct(&mut tiles, (1, row), Dir::East, 30., [6., 18.]);
        }
        handle(&mut tiles);
        let connect = &tiles.areas.get(1).connect;
        assert_eq!(connect, &links([(Dir::East, &[3, 5, 6])]));
        assert_eq!(extent(tiles.areas.get(5)), [31., 0., 43., 25.]);
        assert_eq!(extent(tiles.areas.get(6)), [31., 50., 43., 75.]);
    }

    /// The oldest area with one of these flags ends the search, even if there
    /// are more areas after it.
    #[test]
    fn the_search_ends_at_the_first_marked_area() {
        for marked in [NavAttr::OBSTACLE_TOP, NavAttr::JUMP, NavAttr::CROUCH] {
            for first in [true, false] {
                let mut tiles = Tiles::sized(3, 4, |_, _| 0.0);
                let marked_area = [0, 3, 2, 4];
                if first {
                    tiles.add(marked_area);
                }
                let from = tiles.add([0, 0, 1, 3]);
                let to = tiles.add([2, 0, 3, 3]);
                if !first {
                    tiles.add(marked_area);
                }
                tiles.areas.connect(from, to, Dir::East);
                tiles.areas.get_mut(if first { 1 } else { 3 }).attributes = marked;
                for row in 0..4 {
                    obstruct(&mut tiles, (1, row), Dir::East, 30., [6., 18.]);
                }
                handle(&mut tiles);
                let expected = !first || marked == NavAttr::CROUCH;
                let made = tiles.areas.ids().len() == 4;
                assert_eq!(made, expected, "{marked:?} {first}");
            }
        }
    }

    /// Where two areas only meet at a corner there is no side to put one on.
    #[test]
    fn areas_that_only_meet_at_a_corner_get_nothing() {
        let mut tiles = Tiles::with(&[[0, 0, 1, 1], [2, 1, 3, 2]]);
        tiles.areas.connect(1, 2, Dir::East);
        for row in 0..2 {
            obstruct(&mut tiles, (1, row), Dir::East, 30., [6., 18.]);
        }
        handle(&mut tiles);
        assert_eq!(tiles.areas.ids(), [1, 2]);
        assert!(tiles.areas.is_connected(1, 2, Some(Dir::East)));
    }

    #[test]
    fn links_to_marked_areas_are_left_alone() {
        for marked in [NavAttr::OBSTACLE_TOP, NavAttr::JUMP] {
            let mut tiles = facing(Dir::East, 1, |_| 0.0);
            for row in 0..4 {
                obstruct(&mut tiles, (1, row), Dir::East, 30., [6., 18.]);
            }
            tiles.areas.get_mut(2).attributes = marked;
            handle(&mut tiles);
            assert_eq!(tiles.areas.ids(), [1, 2]);
        }
    }

    // Overlaps.

    /// What is left of level areas on top of obstacles, given by their edges
    /// and height.
    fn left_of(areas: &[([f32; 4], f32)]) -> Vec<u32> {
        let mut tiles = Tiles::new();
        for &([x0, y0, x1, y1], z) in areas {
            let id = tiles.areas.create(
                vec3(x0, y0, z),
                vec3(x1, y0, z),
                vec3(x1, y1, z),
                vec3(x0, y1, z),
            );
            tiles.areas.get_mut(id).attributes = TOP;
        }
        handle(&mut tiles);
        tiles.areas.ids()
    }

    #[test]
    fn of_two_overlapping_tops_the_larger_is_kept() {
        let (large, small) = ([0., 0., 100., 10.], [90., 0., 100., 90.]);
        assert_eq!(left_of(&[(large, 0.), (small, 0.)]), [1]);
        assert_eq!(left_of(&[(small, 0.), (large, 0.)]), [2]);
        // Of two that are the same size, the newer one.
        assert_eq!(left_of(&[(large, 0.), ([0., 5., 100., 15.], 0.)]), [2]);
        // Touching is not overlapping, and heights do not matter.
        assert_eq!(left_of(&[(large, 0.), ([0., 10., 100., 20.], 0.)]), [1, 2]);
        assert_eq!(left_of(&[(large, 0.), (small, 500.)]), [1]);
    }

    /// Of two that are the same, the newer goes, unlike with two that are the
    /// same size.
    #[test]
    fn a_top_inside_another_is_removed() {
        let (outer, inner) = ([0., 0., 100., 10.], [20., 0., 30., 10.]);
        assert_eq!(left_of(&[(outer, 0.), (inner, 0.)]), [1]);
        assert_eq!(left_of(&[(inner, 0.), (outer, 0.)]), [2]);
        assert_eq!(left_of(&[(outer, 0.), (outer, 0.)]), [1]);
        assert_eq!(left_of(&[(outer, 0.), (outer, 1.)]), [2]);
    }

    /// The one in the middle overlaps both others and is in the list twice.
    #[test]
    fn a_top_that_overlaps_two_others_is_removed_once() {
        let row = [
            ([0., 0., 100., 10.], 0.),
            ([90., 0., 120., 10.], 0.),
            ([110., 0., 210., 10.], 0.),
        ];
        assert_eq!(left_of(&row), [1, 3]);
    }

    #[test]
    fn steep_tops_are_removed() {
        for (rise, flags, kept) in [
            (10.0, TOP, true),
            (10.5, TOP, false),
            (10.5, NavAttr::NO_MERGE, true),
        ] {
            // The normal is 0.7 upward at a rise of 10.2 over 10.
            for corners in [[rise, 0.0], [0.0, rise]] {
                let mut tiles = Tiles::new();
                let id = tiles.areas.create(
                    vec3(0., 0., corners[0]),
                    vec3(10., 0., 0.),
                    vec3(10., 100., corners[1]),
                    vec3(0., 100., 0.),
                );
                tiles.areas.get_mut(id).attributes = flags;
                handle(&mut tiles);
                assert_eq!(!tiles.areas.ids().is_empty(), kept, "{rise} {flags:?}");
            }
        }
    }

    #[test]
    fn obstacles_are_widened_to_10_within_the_limit() {
        assert_eq!(widened(4., 20., 25.), (4., 20.));
        assert_eq!(widened(4., 14., 25.), (4., 14.));
        assert_eq!(widened(10., 14., 25.), (7., 17.));
        assert_eq!(widened(1., 5., 25.), (0., 10.));
        assert_eq!(widened(20., 24., 25.), (15., 25.));
        assert_eq!(widened(20., 24., 50.), (17., 27.));
    }
}
