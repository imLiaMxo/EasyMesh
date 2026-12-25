//! Covers the sampled nodes with rectangular areas, largest first.

use glam::{vec3, Vec3};

use super::area::AreaStore;
use super::node::{Node, NodeId, NodeStore};
use super::options::GenOptions;
use super::{Stopped, GENERATION_STEP_SIZE};
use crate::collision::{TraceFilter, World, MASK_NPCSOLID_BRUSHONLY, WALK_THRU_EVERYTHING};
use crate::nav::{Corner, Dir, NavAttr};

/// Makes areas out of the nodes, and the grid to look them up with.
///
/// Every size is tried at every node, newest node first, before the next
/// smaller size. Sizes start at the largest square and get narrower and shorter
/// in turn, so areas are square or one cell longer, north to south, than wide.
///
/// Whatever keeps an area of some size out keeps every larger one out too. So
/// one look at a node finds the largest size that fits there, and the sizes
/// above that are skipped.
///
/// `stop` is asked now and then whether to give up, which leaves the areas
/// unfinished.
pub fn build_areas(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), Stopped> {
    const NODES_PER_POLL: usize = 4096;

    // No area at a node can be larger than this. It is what the last look at
    // the node found, and covering more nodes only makes it less.
    let max_size = up_to_height(opts.area_max_size);
    let mut largest = vec![max_size; nodes.len()];
    let mut has_room = vec![None; nodes.len()];
    let mut uncovered = nodes.len();
    for size in (1..=max_size).rev() {
        if uncovered == 0 {
            break;
        }
        for (i, node) in nodes.iter_newest_first().enumerate() {
            if i % NODES_PER_POLL == 0 && stop() {
                return Err(Stopped);
            }
            let largest = &mut largest[node.0 as usize];
            if *largest < size {
                continue;
            }
            *largest = largest_fit(nodes, opts, node, size);
            if *largest == size {
                *largest = crouch_room_limit(nodes, world, opts, node, size, &mut has_room);
            }
            if *largest == size {
                let (width, height) = cells(size);
                uncovered -= build_area(nodes, areas, opts, node, width, height);
            }
        }
    }
    areas.rebuild_grid();
    Ok(())
}

/// The width and height of a size, in cells. Sizes are numbered from 1 in the
/// order 1x1, 1x2, 2x2, 2x3, 3x3 and so on, so each contains all before it.
fn cells(size: i32) -> (i32, i32) {
    ((size + 1) / 2, size / 2 + 1)
}

/// The largest size that is at most `width` wide. Below 1 if there is none.
fn up_to_width(width: i32) -> i32 {
    2 * width
}

/// The largest size that is at most `height` high. Below 1 if there is none.
fn up_to_height(height: i32) -> i32 {
    2 * height - 1
}

/// The node that a link in this direction leads to.
pub(super) fn next(nodes: &NodeStore, node: NodeId, dir: Dir) -> Option<NodeId> {
    nodes.get(node).to[dir as usize]
}

pub(super) fn is_linked_both_ways(nodes: &NodeStore, node: NodeId, dir: Dir) -> bool {
    next(nodes, node, dir).is_some_and(|to| next(nodes, to, dir.opposite()) == Some(node))
}

/// The nodes from `first` to `last`, both included, or as far as the links go.
pub(super) fn nodes_between(
    nodes: &NodeStore,
    first: Option<NodeId>,
    last: Option<NodeId>,
    along: Dir,
) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(first, move |&node| {
        if Some(node) == last {
            None
        } else {
            next(nodes, node, along)
        }
    })
}

/// Whether the node is the north-west corner of four that are all linked to
/// their neighbours both ways.
fn is_closed_cell(nodes: &NodeStore, node: NodeId) -> bool {
    let (Some(east), Some(south)) = (next(nodes, node, Dir::East), next(nodes, node, Dir::South))
    else {
        return false;
    };
    is_linked_both_ways(nodes, node, Dir::East)
        && is_linked_both_ways(nodes, node, Dir::South)
        && is_linked_both_ways(nodes, east, Dir::South)
        && is_linked_both_ways(nodes, south, Dir::East)
        && next(nodes, east, Dir::South) == next(nodes, south, Dir::East)
}

#[cfg(test)]
thread_local! {
    /// How many rectangles were tested, and how many nodes that took.
    static RECTANGLE_TESTS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
fn count_test(rectangles: usize, nodes: usize) {
    let (all_rectangles, all_nodes) = RECTANGLE_TESTS.get();
    RECTANGLE_TESTS.set((all_rectangles + rectangles, all_nodes + nodes));
}

/// The largest size, up to `at_most`, of an area that can be made with `nw` as
/// its north-west corner, or 0. Room to crouch is not checked.
///
/// The engine also has a check here for cells with one corner far above or
/// below the others, but it is switched off. Another, for areas that exist
/// already, is only for adding to a mesh.
fn largest_fit(nodes: &NodeStore, opts: &GenOptions, nw: NodeId, at_most: i32) -> i32 {
    #[cfg(test)]
    count_test(1, 0);
    let first = nodes.get(nw);
    let mut size = at_most;
    let (mut width, mut height) = cells(size);
    let (mut row, mut y) = (nw, 0);
    // What has been passed already is no obstacle to a smaller size either, so
    // there is no need to start over when the size goes down.
    loop {
        let (mut id, mut x) = (row, 0);
        loop {
            #[cfg(test)]
            count_test(0, 1);
            let limit = size_limit(nodes, opts, first, id, x, y);
            if limit < size {
                if limit < 1 {
                    return 0;
                }
                size = limit;
                (width, height) = cells(size);
            }
            if x >= width || y > height {
                break;
            }
            let Some(east) = next(nodes, id, Dir::East) else {
                debug_assert!(false, "{id:?} is on the edge of a closed cell");
                return 0;
            };
            (id, x) = (east, x + 1);
        }
        if y >= height {
            return size;
        }
        let Some(south) = next(nodes, row, Dir::South) else {
            debug_assert!(false, "{row:?} is on the edge of a closed cell");
            return 0;
        };
        (row, y) = (south, y + 1);
    }
}

/// The largest size of an area from `first` that its node `id`, at (x, y),
/// allows. That is `i32::MAX` if nothing is wrong with the node, and never less
/// than a size that the node would not be part of.
fn size_limit(
    nodes: &NodeStore,
    opts: &GenOptions,
    first: &Node,
    id: NodeId,
    x: i32,
    y: i32,
) -> i32 {
    /// How far nodes may be off the plane through the first one. The engine
    /// does not use its slope tolerance setting here.
    const PLANE_TOLERANCE: f32 = 5.0;
    /// A single cell may be at any angle and have obstacles, which are dealt
    /// with later.
    const SINGLE: i32 = 1;

    let node = nodes.get(id);
    let mut limit = i32::MAX;

    // The cell to the south-east.
    let same_kind = is_crouch_inside(node, x, y) == first.crouch[Corner::SouthEast as usize]
        && node.attributes - NavAttr::CROUCH == first.attributes - NavAttr::CROUCH;
    let free = !node.covered && !is_blocked_inside(node, x, y);
    if !same_kind || !free || !is_closed_cell(nodes, id) {
        limit = without_cell(x, y);
    }

    let without_node = up_to_width(x - 1).max(up_to_height(y - 1)).max(SINGLE);
    let off_plane = (node.pos.dot(first.normal) - first.normal.dot(first.pos)).abs();
    if off_plane > PLANE_TOLERANCE
        || (x > 0 && is_obstructed(node, opts, Dir::West))
        || (y > 0 && is_obstructed(node, opts, Dir::North))
    {
        limit = limit.min(without_node);
    }
    // As in the engine, the ways onto the east and south edges are left to the
    // nodes there.
    if is_obstructed(node, opts, Dir::East) {
        limit = limit.min(without_node.max(up_to_width(x + 1)));
    }
    if is_obstructed(node, opts, Dir::South) {
        limit = limit.min(without_node.max(up_to_height(y + 1)));
    }
    limit
}

/// The largest size of an area that the cell at (x, y) of it is not part of.
fn without_cell(x: i32, y: i32) -> i32 {
    up_to_width(x).max(up_to_height(y))
}

/// The corners of a node that face into the area it is at (x, y) of. This is
/// not meant for nodes on its east and south edges, which are not part of it.
fn corners_inside(x: i32, y: i32) -> impl Iterator<Item = Corner> {
    [
        (Corner::SouthEast, true),
        (Corner::SouthWest, x > 0),
        (Corner::NorthEast, y > 0),
        (Corner::NorthWest, x > 0 && y > 0),
    ]
    .into_iter()
    .filter_map(|(corner, inside)| inside.then_some(corner))
}

fn is_crouch_inside(node: &Node, x: i32, y: i32) -> bool {
    corners_inside(x, y).any(|corner| node.crouch[corner as usize])
}

fn is_blocked_inside(node: &Node, x: i32, y: i32) -> bool {
    corners_inside(x, y).any(|corner| node.blocked[corner as usize])
}

fn is_obstructed(node: &Node, opts: &GenOptions, dir: Dir) -> bool {
    node.obstacle_height[dir as usize] > opts.hull.step_height
}

/// Which size to go down to if a crouch area of this size lacks room, or else
/// the size itself. Areas for standing are not checked for that.
///
/// `has_room` keeps what is known about each cell, by its north-west node.
fn crouch_room_limit(
    nodes: &NodeStore,
    world: &World,
    opts: &GenOptions,
    nw: NodeId,
    size: i32,
    has_room: &mut [Option<bool>],
) -> i32 {
    if !nodes.get(nw).crouch[Corner::SouthEast as usize] {
        return size;
    }
    let (width, height) = cells(size);
    let cramped = interior(nodes, nw, width, height)
        .into_iter()
        .position(|id| {
            !*has_room[id.0 as usize].get_or_insert_with(|| has_crouch_room(nodes, world, opts, id))
        });
    cramped.map_or(size, |i| without_cell(i as i32 % width, i as i32 / width))
}

/// Whether a crouching player's height is free over the cell south-east of a
/// node, at most a crouching jump above the node. This finds what stands
/// between the nodes.
fn has_crouch_room(nodes: &NodeStore, world: &World, opts: &GenOptions, nw: NodeId) -> bool {
    let up = vec3(0.0, 0.0, opts.hull.jump_crouch_height);
    let cell = vec3(
        GENERATION_STEP_SIZE,
        GENERATION_STEP_SIZE,
        opts.hull.crouch_height,
    );
    let start = nodes.get(nw).pos;
    let mask = MASK_NPCSOLID_BRUSHONLY;
    let filter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);
    !world
        .trace_hull(start, start + up, Vec3::ZERO, cell, mask, filter)
        .all_solid
}

/// Goes `steps` links in one direction. `largest_fit` has made sure that they
/// are there.
fn walk(nodes: &NodeStore, from: NodeId, dir: Dir, steps: i32) -> NodeId {
    (0..steps).fold(from, |id, _| {
        let to = next(nodes, id, dir);
        debug_assert!(to.is_some(), "no link {dir:?} from {id:?}");
        to.unwrap_or(id)
    })
}

/// The nodes that belong to an area: all but those on its east and south
/// edges.
fn interior(nodes: &NodeStore, nw: NodeId, width: i32, height: i32) -> Vec<NodeId> {
    let along = |from, dir, count: i32| {
        std::iter::successors(Some(from), move |&id| next(nodes, id, dir)).take(count as usize)
    };
    along(nw, Dir::South, height)
        .flat_map(|row| along(row, Dir::East, width))
        .collect()
}

/// Makes the area that `largest_fit` found room for. Gives the number of nodes
/// that belong to it.
fn build_area(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    opts: &GenOptions,
    nw: NodeId,
    width: i32,
    height: i32,
) -> usize {
    let ne = walk(nodes, nw, Dir::East, width);
    let sw = walk(nodes, nw, Dir::South, height);
    let se = walk(nodes, sw, Dir::East, width);
    let corners = [nw, ne, se, sw];

    let first = nodes.get(nw);
    let mut attributes = first.attributes;
    if !first.crouch[Corner::SouthEast as usize] {
        attributes -= NavAttr::CROUCH;
    }
    // Something is in the way inside the area, which has to stay as it is
    // until that is dealt with.
    let obstructed = corners.iter().zip([
        [Dir::South, Dir::East],
        [Dir::West, Dir::South],
        [Dir::North, Dir::West],
        [Dir::East, Dir::North],
    ]);
    if obstructed
        .flat_map(|(&corner, dirs)| dirs.map(|dir| (corner, dir)))
        .any(|(corner, dir)| is_obstructed(nodes.get(corner), opts, dir))
    {
        attributes |= NavAttr::NO_MERGE;
    }

    let [nw_pos, ne_pos, se_pos, sw_pos] = corners.map(|id| nodes.get(id).pos);
    let id = areas.create(nw_pos, ne_pos, se_pos, sw_pos);
    let area = areas.get_mut(id);
    area.attributes = attributes;
    area.corner_nodes = corners.map(Some);

    let covered = interior(nodes, nw, width, height);
    for &node in &covered {
        let node = nodes.get_mut(node);
        node.covered = true;
        node.area = Some(id);
    }
    covered.len()
}

#[cfg(test)]
mod tests {
    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::CONTENTS_SOLID;
    use crate::gen::test_support::{
        assert_same_mesh, load, max_area_size, random_map, shared_maps, spoil_some_nodes, Random,
        Tiles,
    };
    use crate::gen::{find_seeds, Area, Sampler};
    use crate::testmaps::{flat_room, low_ceiling, two_levels};

    /// A map's nodes before any area is made.
    fn sampled(map: MapBuilder) -> (NodeStore, World) {
        let (bsp, world) = load(map);
        let opts = GenOptions::default();
        let seeds = find_seeds(&world, &bsp.entities, &opts).seeds;
        let mut sampler = Sampler::new(&world, &opts, seeds, Vec::new());
        while sampler.step() {}
        (sampler.into_nodes(), world)
    }

    /// Samples the map from its spawn and builds areas from the nodes.
    fn built(map: MapBuilder) -> (NodeStore, AreaStore) {
        let (mut nodes, world) = sampled(map);
        let mut areas = AreaStore::default();
        let opts = GenOptions::default();
        build_areas(&mut nodes, &mut areas, &world, &opts, &mut || false).unwrap();
        (nodes, areas)
    }

    fn all(areas: &AreaStore) -> Vec<&Area> {
        areas.ids().into_iter().map(|id| areas.get(id)).collect()
    }

    /// West, north, east and south edge of each area, oldest first.
    fn extents(areas: &AreaStore) -> Vec<[f32; 4]> {
        let extent = |a: &&Area| [a.nw.x, a.nw.y, a.se.x, a.se.y];
        all(areas).iter().map(extent).collect()
    }

    fn surface(areas: &AreaStore) -> f32 {
        all(areas).iter().map(|a| a.size_x() * a.size_y()).sum()
    }

    /// `flat_room` without its north-east quarter.
    fn l_shaped_room() -> MapBuilder {
        flat_room().solid_box(vec3(0., -200., 0.), vec3(200., 0., 256.))
    }

    /// `flat_room` with a pillar where the node at the origin would be. It is
    /// thin enough to leave standing room at the nodes around it.
    fn pillar_room() -> MapBuilder {
        flat_room().solid_box(vec3(-4., -4., 0.), vec3(4., 4., 256.))
    }

    /// Nodes made by hand for `width` by `height` cells, linked both ways. They
    /// are added row by row from the north-west.
    struct Cells {
        nodes: NodeStore,
        width: usize,
        height: usize,
    }

    impl Cells {
        fn new(width: usize, height: usize) -> Cells {
            let mut nodes = NodeStore::default();
            for y in 0..=height {
                for x in 0..=width {
                    let pos = vec3(25.0 * x as f32, 25.0 * y as f32, 0.0);
                    nodes.add(pos, Vec3::Z, None, false);
                }
            }
            let mut cells = Cells {
                nodes,
                width,
                height,
            };
            for y in 0..=height {
                for x in 0..=width {
                    if x < width {
                        cells.link((x, y), Dir::East, (x + 1, y));
                    }
                    if y < height {
                        cells.link((x, y), Dir::South, (x, y + 1));
                    }
                }
            }
            cells
        }

        fn id(&self, (x, y): (usize, usize)) -> NodeId {
            NodeId((x + y * (self.width + 1)) as u32)
        }

        fn at(&mut self, x: usize, y: usize) -> &mut Node {
            let id = self.id((x, y));
            self.nodes.get_mut(id)
        }

        fn link(&mut self, from: (usize, usize), dir: Dir, to: (usize, usize)) {
            let (a, b) = (self.id(from), self.id(to));
            self.nodes.get_mut(a).to[dir as usize] = Some(b);
            self.nodes.get_mut(b).to[dir.opposite() as usize] = Some(a);
        }

        fn crouch(&mut self, x: usize, y: usize, corner: Corner) {
            let node = self.at(x, y);
            node.attributes = NavAttr::CROUCH;
            node.crouch[corner as usize] = true;
        }

        fn positions(&self) -> Vec<(usize, usize)> {
            let row = |y| (0..=self.width).map(move |x| (x, y));
            (0..=self.height).flat_map(row).collect()
        }

        fn build_in(&mut self, map: MapBuilder, opts: &GenOptions) -> AreaStore {
            let mut areas = AreaStore::default();
            build_areas(&mut self.nodes, &mut areas, &load(map).1, opts, &mut || {
                false
            })
            .unwrap();
            areas
        }

        fn build(&mut self) -> AreaStore {
            self.build_in(MapBuilder::new(), &GenOptions::default())
        }

        /// Whether one area covers everything.
        fn builds_whole(&mut self) -> bool {
            let whole = [
                0.0,
                0.0,
                25.0 * self.width as f32,
                25.0 * self.height as f32,
            ];
            extents(&self.build()) == [whole]
        }
    }

    const CORNERS: [Corner; 4] = [
        Corner::NorthWest,
        Corner::NorthEast,
        Corner::SouthEast,
        Corner::SouthWest,
    ];

    // Nodes stand at -175 to 175, which is 14 cells each way. The first size
    // tried that is not too large is 14 by 14, and only one node has room.
    #[test]
    fn flat_room_is_covered_exactly() {
        let (nodes, a) = built(flat_room());
        assert_eq!(extents(&a), [[-175., -175., 175., 175.]]);
        assert_eq!(surface(&a), 350.0 * 350.0);
        let room = a.get(1);
        assert!(room.attributes.is_empty());
        for (corner, x, y) in [
            (Corner::NorthWest, -175., -175.),
            (Corner::NorthEast, 175., -175.),
            (Corner::SouthEast, 175., 175.),
            (Corner::SouthWest, -175., 175.),
        ] {
            let node = room.corner_nodes[corner as usize].expect("built from nodes");
            let pos = nodes.get(node).pos;
            assert_eq!((pos.x, pos.y), (x, y));
            assert_eq!(room.corner(corner), pos);
            assert!(pos.z.abs() < 0.1);
        }
    }

    // The nodes on the east and south edges belong to whatever comes next.
    #[test]
    fn nodes_on_the_far_edges_are_not_covered() {
        let (nodes, _) = built(flat_room());
        for id in nodes.iter_newest_first() {
            let node = nodes.get(id);
            let inside = node.pos.x < 175.0 && node.pos.y < 175.0;
            assert_eq!((node.covered, node.area), (inside, inside.then_some(1)));
        }
    }

    #[test]
    fn areas_can_be_looked_up_afterwards() {
        let (_, a) = built(l_shaped_room());
        assert_eq!(a.area_at(vec3(-100., -100., 1.), 50.), Some(1));
        assert_eq!(a.area_at(vec3(100., 100., 1.), 50.), Some(3));
        assert_eq!(a.area_at(vec3(100., -100., 1.), 50.), None);
    }

    // What is left is 6 cells wide in the west and 6 long in the south. Sizes
    // go 7x7, 6x7, 6x6, so 6x7 is the first that fits, and only in the west.
    // The nodes at x = -175 were made from y = 75 up to -175 and only then from
    // 100 to 175, so of those with room -175 is the newest and 0 comes later.
    // In the south, 6x6 fits at x = -25, 0 and 25, made in that order. The
    // 2x6 left over takes 2x3 pieces; at x = -25, y = 25 is the oldest node.
    #[test]
    fn l_shaped_room_is_covered_newest_node_first() {
        let (_, a) = built(l_shaped_room());
        assert_eq!(
            extents(&a),
            [
                [-175., -175., -25., 0.],
                [-175., 0., -25., 175.],
                [25., 25., 175., 175.],
                [-25., 100., 25., 175.],
                [-25., 25., 25., 100.],
            ]
        );
        assert_eq!(surface(&a), 132.0 * 625.0);
    }

    // The 2x2 cells around the pillar are not closed. Again 6x7 is the first
    // size with room: at x = -175 the nodes were made northward, at x = 25
    // southward. The 2x6 strips north and south of the pillar are next. In the
    // north, y = -150 is newest and leaves 2x2 below and a row of 1 above.
    #[test]
    fn pillar_room_is_covered_around_the_pillar() {
        let (_, a) = built(pillar_room());
        assert_eq!(
            extents(&a),
            [
                [-175., -175., -25., 0.],
                [-175., 0., -25., 175.],
                [25., 0., 175., 175.],
                [25., -175., 175., 0.],
                [-25., 100., 25., 175.],
                [-25., -150., 25., -75.],
                [-25., 25., 25., 100.],
                [-25., -75., 25., -25.],
                [0., -175., 25., -150.],
                [-25., -175., 0., -150.],
            ]
        );
        assert_eq!(surface(&a), (14.0 * 14.0 - 4.0) * 625.0);
    }

    fn assorted() -> Vec<(NodeStore, AreaStore)> {
        let maps = [
            flat_room(),
            l_shaped_room(),
            pillar_room(),
            two_levels(18.0),
            low_ceiling(60.0),
        ];
        maps.into_iter().map(built).collect()
    }

    #[test]
    fn areas_do_not_overlap() {
        for (_, a) in assorted() {
            let areas = all(&a);
            assert!(!areas.is_empty());
            for (i, one) in areas.iter().enumerate() {
                assert!(areas[i + 1..].iter().all(|other| !one.overlaps_xy(other)));
            }
        }
    }

    #[test]
    fn every_closed_cell_is_covered_once() {
        for (nodes, a) in assorted() {
            let mut closed = 0;
            for id in nodes.iter_newest_first() {
                let node = nodes.get(id);
                assert_eq!(node.covered, is_closed_cell(&nodes, id));
                assert_eq!(node.area.is_some(), node.covered);
                if let Some(area) = node.area {
                    closed += 1;
                    assert!(a.get(area).contains_xy(node.pos.x + 1.0, node.pos.y + 1.0));
                }
            }
            assert_eq!(surface(&a), closed as f32 * 625.0);
        }
    }

    #[test]
    fn area_edges_are_on_the_grid() {
        for (_, a) in assorted() {
            assert!(extents(&a).iter().flatten().all(|v| v % 25.0 == 0.0));
        }
    }

    // At x = 0 the box of a standing player touches the slab on both sides.
    #[test]
    fn crouch_nodes_make_crouch_areas() {
        let (_, a) = built(low_ceiling(60.0));
        for area in all(&a) {
            assert!(area.nw.x >= 0.0 || area.se.x <= 0.0, "{area:?} straddles");
            assert_eq!(area.attributes.contains(NavAttr::CROUCH), area.nw.x >= 0.0);
        }
        assert_eq!(surface(&a), 350.0 * 350.0);
    }

    // A single cell may be at any angle, so those between the levels, from
    // x = -25 to 0, join the two. Nothing larger does.
    #[test]
    fn levels_18_apart_are_joined_by_single_cells_only() {
        let (_, a) = built(two_levels(18.0));
        let heights = |a: &Area| CORNERS.map(|c| a.corner(c).z.round());
        let (joining, level): (Vec<_>, Vec<_>) = all(&a)
            .into_iter()
            .partition(|a| heights(a) == [0., 18., 18., 0.]);
        assert_eq!(joining.len(), 14);
        for area in joining {
            assert_eq!((area.nw.x, area.se.x, area.size_y()), (-25., 0., 25.));
        }
        for area in level {
            let expected = if area.nw.x < 0.0 { 0.0 } else { 18.0 };
            assert_eq!(heights(area), [expected; 4]);
        }
    }

    // 2x2 comes first and has room at two places; then 1x2 at the west edge.
    // The newest node with room for 2x2 is the last one added.
    #[test]
    fn areas_get_narrower_before_they_get_shorter() {
        assert_eq!(extents(&Cells::new(2, 3).build()), [[0., 0., 50., 75.]]);
        assert_eq!(
            extents(&Cells::new(3, 2).build()),
            [[25., 0., 75., 50.], [0., 0., 25., 50.]]
        );
    }

    #[test]
    fn no_area_is_larger_than_the_limit() {
        let build = |area_max_size| {
            let opts = GenOptions {
                area_max_size,
                ..GenOptions::default()
            };
            extents(&Cells::new(2, 2).build_in(MapBuilder::new(), &opts))
        };
        assert_eq!(build(2), [[0., 0., 50., 50.]]);
        assert_eq!(
            build(1),
            [
                [25., 25., 50., 50.],
                [0., 25., 25., 50.],
                [25., 0., 50., 25.],
                [0., 0., 25., 25.],
            ]
        );
        assert!(build(0).is_empty() && build(-1).is_empty());
    }

    #[test]
    fn no_nodes_make_no_areas() {
        let mut nodes = NodeStore::default();
        let mut areas = AreaStore::default();
        let world = load(MapBuilder::new()).1;
        build_areas(
            &mut nodes,
            &mut areas,
            &world,
            &GenOptions::default(),
            &mut || false,
        )
        .unwrap();
        assert!(areas.ids().is_empty());
        assert_eq!(areas.area_at(Vec3::ZERO, 50.0), None);
    }

    #[test]
    fn a_cell_needs_all_its_links_both_ways() {
        assert!(Cells::new(1, 1).builds_whole());
        for (x, y, dir) in [
            (0, 0, Dir::East),
            (0, 0, Dir::South),
            (1, 0, Dir::West),
            (1, 0, Dir::South),
            (0, 1, Dir::North),
            (0, 1, Dir::East),
            (1, 1, Dir::North),
            (1, 1, Dir::West),
        ] {
            let mut cells = Cells::new(1, 1);
            cells.at(x, y).to[dir as usize] = None;
            assert!(cells.build().ids().is_empty(), "({x}, {y}) {dir:?}");
        }
    }

    // Two floors can be reached from the north-west, one by each way round.
    #[test]
    fn a_cell_needs_both_ways_round_to_meet() {
        let mut cells = Cells::new(1, 1);
        let below = cells.nodes.add(vec3(25., 25., -40.), Vec3::Z, None, false);
        let east = cells.id((1, 0));
        cells.at(1, 0).to[Dir::South as usize] = Some(below);
        cells.nodes.get_mut(below).to[Dir::North as usize] = Some(east);
        assert!(cells.build().ids().is_empty());
    }

    // Each node of a 2x2 area is tried 5 and then a little more off the plane.
    #[test]
    fn nodes_of_larger_areas_are_within_5_of_the_plane() {
        for (x, y) in Cells::new(2, 2).positions() {
            for (z, fits) in [(5.0, true), (-5.0, true), (5.1, false), (-5.1, false)] {
                let mut cells = Cells::new(2, 2);
                cells.at(x, y).pos.z = z;
                assert_eq!(cells.builds_whole(), fits, "({x}, {y}) at {z}");
            }
        }
    }

    // All corners have to be flush with the slope of the first node.
    #[test]
    fn the_plane_follows_the_normal_of_the_north_west_node() {
        let slope = |normal| {
            let mut cells = Cells::new(4, 4);
            for (x, y) in cells.positions() {
                cells.at(x, y).pos.z = 12.5 * x as f32;
            }
            cells.at(0, 0).normal = normal;
            cells
        };
        assert!(slope(vec3(-0.5, 0., 1.).normalize()).builds_whole());
        assert!(!slope(Vec3::Z).builds_whole());
    }

    #[test]
    fn a_single_cell_may_have_any_shape() {
        let mut cells = Cells::new(1, 1);
        cells.at(1, 0).pos.z = 40.0;
        cells.at(0, 1).pos.z = -30.0;
        let areas = cells.build();
        assert_eq!(
            CORNERS.map(|c| areas.get(1).corner(c).z),
            [0., 40., 0., -30.]
        );
    }

    /// Whether a corner of the node at (x, y) is inside the 3x3 area at (0, 0).
    fn faces_inside(x: usize, y: usize, corner: Corner) -> bool {
        match (x, y) {
            (3, _) | (_, 3) => false,
            (0, 0) => corner == Corner::SouthEast,
            (0, _) => matches!(corner, Corner::NorthEast | Corner::SouthEast),
            (_, 0) => matches!(corner, Corner::SouthEast | Corner::SouthWest),
            _ => true,
        }
    }

    // On the east and south edges nothing is looked at, not even the corners
    // that do face the area.
    #[test]
    fn blocked_and_crouch_corners_matter_if_they_face_inside() {
        for (x, y) in Cells::new(3, 3).positions() {
            for corner in CORNERS {
                let inside = faces_inside(x, y, corner);
                let mut cells = Cells::new(3, 3);
                cells.at(x, y).blocked[corner as usize] = true;
                assert_eq!(cells.builds_whole(), !inside, "({x}, {y}) {corner:?}");

                let mut cells = Cells::new(3, 3);
                cells.crouch(x, y, corner);
                assert_eq!(cells.builds_whole(), !inside, "({x}, {y}) {corner:?}");
            }
        }
    }

    #[test]
    fn an_area_is_crouch_only_if_its_first_cell_is() {
        for (corner, expected) in [
            (Corner::SouthEast, NavAttr::CROUCH),
            (Corner::NorthWest, NavAttr::empty()),
        ] {
            let mut cells = Cells::new(1, 1);
            cells.crouch(0, 0, corner);
            assert_eq!(cells.build().get(1).attributes, expected);
        }
        let mut cells = Cells::new(2, 2);
        for (x, y) in cells.positions() {
            cells.crouch(x, y, Corner::SouthEast);
        }
        let areas = cells.build();
        assert_eq!(extents(&areas), [[0., 0., 50., 50.]]);
        assert_eq!(areas.get(1).attributes, NavAttr::CROUCH);
    }

    #[test]
    fn nodes_with_other_attributes_are_kept_apart() {
        let mut cells = Cells::new(2, 2);
        cells.at(1, 0).attributes = NavAttr::CLIFF;
        let areas = cells.build();
        assert_eq!(
            extents(&areas),
            [
                [0., 0., 25., 50.],
                [25., 25., 50., 50.],
                [25., 0., 50., 25.]
            ]
        );
        let attributes: Vec<_> = all(&areas).iter().map(|a| a.attributes).collect();
        assert_eq!(
            attributes,
            [NavAttr::empty(), NavAttr::empty(), NavAttr::CLIFF]
        );
        // Those of the nodes at the far edges are not looked at.
        let mut cells = Cells::new(2, 2);
        cells.at(2, 1).attributes = NavAttr::CLIFF;
        cells.at(1, 2).attributes = NavAttr::CLIFF;
        assert!(cells.builds_whole());
    }

    // Links onto the far edges are looked at from the far side only. A real
    // obstacle is mostly known to both sides.
    #[test]
    fn obstacles_keep_larger_areas_out() {
        for (x, y) in Cells::new(2, 2).positions() {
            for dir in Dir::ALL {
                let ignored = match dir {
                    Dir::North => y == 0,
                    Dir::West => x == 0,
                    Dir::East => x >= 1,
                    Dir::South => y >= 1,
                };
                for (height, fits) in [(18.0, true), (18.5, ignored)] {
                    let mut cells = Cells::new(2, 2);
                    cells.at(x, y).obstacle_height[dir as usize] = height;
                    let whole = cells.builds_whole();
                    assert_eq!(whole, fits, "({x}, {y}) {dir:?} {height}");
                }
            }
        }
    }

    #[test]
    fn a_cell_with_an_obstacle_on_its_edge_is_not_to_be_merged() {
        for (x, y) in Cells::new(1, 1).positions() {
            for dir in Dir::ALL {
                let along_edge = match dir {
                    Dir::North => y == 1,
                    Dir::East => x == 0,
                    Dir::South => y == 0,
                    Dir::West => x == 1,
                };
                for (height, no_merge) in [(18.0, false), (18.5, along_edge)] {
                    let mut cells = Cells::new(1, 1);
                    cells.at(x, y).obstacle_height[dir as usize] = height;
                    let expected = if no_merge {
                        NavAttr::NO_MERGE
                    } else {
                        NavAttr::empty()
                    };
                    let areas = cells.build();
                    let place = format!("({x}, {y}) {dir:?} {height}");
                    assert_eq!(areas.get(1).attributes, expected, "{place}");
                }
            }
        }
    }

    // An obstacle across a 1x2 area that only the west side knows of slips
    // through the size check, but still marks the area.
    #[test]
    fn a_one_sided_obstacle_marks_a_longer_area() {
        let mut cells = Cells::new(1, 2);
        cells.at(0, 0).obstacle_height[Dir::East as usize] = 30.0;
        let areas = cells.build();
        assert_eq!(extents(&areas), [[0., 0., 25., 50.]]);
        assert_eq!(areas.get(1).attributes, NavAttr::NO_MERGE);
    }

    /// A pillar inside the north-west cell, touching none of the nodes.
    fn pillar_in_cell(top: f32) -> MapBuilder {
        MapBuilder::new().solid_box(vec3(10., 10., -10.), vec3(15., 15., top))
    }

    // The box is 55 high and starts on the ground, which is inside the pillar.
    // It may rise by 64 to get out.
    #[test]
    fn crouch_cells_need_room_within_a_crouching_jump() {
        let build = |top: f32, crouch: bool| {
            let mut cells = Cells::new(1, 1);
            if crouch {
                cells.crouch(0, 0, Corner::SouthEast);
            }
            let areas = cells.build_in(pillar_in_cell(top), &GenOptions::default());
            areas.ids().len()
        };
        assert_eq!((build(60.0, true), build(70.0, true)), (1, 0));
        assert_eq!(build(70.0, false), 1);
    }

    #[test]
    fn a_door_leaves_room_in_a_crouch_cell() {
        let door = (vec3(10., 10., -10.), vec3(15., 15., 200.), CONTENTS_SOLID);
        let mut cells = Cells::new(1, 1);
        cells.crouch(0, 0, Corner::SouthEast);
        let map = MapBuilder::new().brush_entity(&[("classname", "func_door")], &[door]);
        let areas = cells.build_in(map, &GenOptions::default());
        assert_eq!(areas.ids().len(), 1);
    }

    #[test]
    fn every_cell_of_a_crouch_area_needs_room() {
        let mut cells = Cells::new(2, 2);
        for (x, y) in cells.positions() {
            cells.crouch(x, y, Corner::SouthEast);
        }
        let last = MapBuilder::new().solid_box(vec3(35., 35., -10.), vec3(40., 40., 200.));
        let areas = cells.build_in(last, &GenOptions::default());
        assert_eq!(extents(&areas), [[0., 0., 25., 50.], [25., 0., 50., 25.]]);
    }

    // The search for places to put areas.

    /// The search as the engine does it: every size is tried afresh at every
    /// node. It defines the result that `build_areas` has to give.
    fn build_areas_reference(
        nodes: &mut NodeStore,
        areas: &mut AreaStore,
        world: &World,
        opts: &GenOptions,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Stopped> {
        const NODES_PER_POLL: usize = 4096;

        let (mut width, mut height) = (opts.area_max_size, opts.area_max_size);
        let mut uncovered = nodes.len();
        while uncovered > 0 && width > 0 && height > 0 {
            for (i, node) in nodes.iter_newest_first().enumerate() {
                if i % NODES_PER_POLL == 0 && stop() {
                    return Err(Stopped);
                }
                if fits(nodes, world, opts, node, width, height) {
                    uncovered -= build_area(nodes, areas, opts, node, width, height);
                }
            }
            if width >= height {
                width -= 1;
            } else {
                height -= 1;
            }
        }
        areas.rebuild_grid();
        Ok(())
    }

    /// Whether an area of `width` by `height` cells can be made with `nw` as its
    /// north-west corner.
    ///
    /// The engine also has a check here for cells with one corner far above or
    /// below the others, but it is switched off. Another, for areas that exist
    /// already, is only for adding to a mesh.
    fn fits(
        nodes: &NodeStore,
        world: &World,
        opts: &GenOptions,
        nw: NodeId,
        width: i32,
        height: i32,
    ) -> bool {
        /// How far nodes may be off the plane through the first one. The engine
        /// does not use its slope tolerance setting here.
        const PLANE_TOLERANCE: f32 = 5.0;

        count_test(1, 0);
        let first = nodes.get(nw);
        let plane_dist = first.normal.dot(first.pos);
        let crouch = first.crouch[Corner::SouthEast as usize];
        // A single cell may be at any angle and have obstacles, which are dealt
        // with later.
        let single = width == 1 && height == 1;

        let mut row = nw;
        for y in 0..=height {
            let mut id = row;
            for x in 0..=width {
                count_test(0, 1);
                let node = nodes.get(id);
                if x < width && y < height {
                    let same_kind = is_crouch_inside(node, x, y) == crouch
                        && node.attributes - NavAttr::CROUCH == first.attributes - NavAttr::CROUCH;
                    let free = !node.covered && !is_blocked_inside(node, x, y);
                    if !same_kind || !free || !is_closed_cell(nodes, id) {
                        return false;
                    }
                }
                if !single {
                    let off_plane = (node.pos.dot(first.normal) - plane_dist).abs();
                    if off_plane > PLANE_TOLERANCE || has_obstacle(node, opts, x, y, width, height)
                    {
                        return false;
                    }
                }
                if x < width {
                    let Some(east) = next(nodes, id, Dir::East) else {
                        return false;
                    };
                    id = east;
                }
            }
            if y < height {
                let Some(south) = next(nodes, row, Dir::South) else {
                    return false;
                };
                row = south;
            }
        }
        !crouch || has_crouch_room_reference(nodes, world, opts, nw, width, height)
    }

    /// Whether something too high to step over is on the way from the node at
    /// (x, y) of an area to its neighbours. As in the engine, the ways onto the
    /// east and south edges are left to the nodes there.
    fn has_obstacle(
        node: &Node,
        opts: &GenOptions,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> bool {
        (x > 0 && is_obstructed(node, opts, Dir::West))
            || (y > 0 && is_obstructed(node, opts, Dir::North))
            || (x < width - 1 && is_obstructed(node, opts, Dir::East))
            || (y < height - 1 && is_obstructed(node, opts, Dir::South))
    }

    /// Whether a crouching player's height is free over every whole cell, at most
    /// a crouching jump above its north-west node. This finds what stands between
    /// the nodes. Areas for standing are not checked for that.
    fn has_crouch_room_reference(
        nodes: &NodeStore,
        world: &World,
        opts: &GenOptions,
        nw: NodeId,
        width: i32,
        height: i32,
    ) -> bool {
        let up = vec3(0.0, 0.0, opts.hull.jump_crouch_height);
        let cell = vec3(
            GENERATION_STEP_SIZE,
            GENERATION_STEP_SIZE,
            opts.hull.crouch_height,
        );
        let filter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);
        interior(nodes, nw, width, height).into_iter().all(|id| {
            let start = nodes.get(id).pos;
            let mask = MASK_NPCSOLID_BRUSHONLY;
            !world
                .trace_hull(start, start + up, Vec3::ZERO, cell, mask, filter)
                .all_solid
        })
    }

    type Build = fn(
        &mut NodeStore,
        &mut AreaStore,
        &World,
        &GenOptions,
        &mut dyn FnMut() -> bool,
    ) -> Result<(), Stopped>;

    /// Builds with both searches and compares all there is to know about the
    /// areas and nodes, both at the end and when stopped at the `stop_at`th
    /// question. Returns the number of areas.
    fn assert_same_areas(
        nodes: &NodeStore,
        world: &World,
        opts: &GenOptions,
        stop_at: usize,
        what: &str,
    ) -> usize {
        let run = |build: Build, stop_at: usize| {
            let (mut nodes, mut areas) = (nodes.clone(), AreaStore::default());
            let mut asked = 0;
            let result = build(&mut nodes, &mut areas, world, opts, &mut || {
                asked += 1;
                asked >= stop_at
            });
            (nodes, areas, asked, result)
        };
        let compare = |stop_at: usize| {
            let (nodes, areas, asked, result) = run(build_areas, stop_at);
            let (ref_nodes, ref_areas, ref_asked, ref_result) = run(build_areas_reference, stop_at);
            assert_same_mesh((&nodes, &areas), (&ref_nodes, &ref_areas), what);
            assert_eq!((asked, result), (ref_asked, ref_result), "{what}");
            areas.ids().len()
        };
        compare(stop_at);
        compare(usize::MAX)
    }

    #[test]
    fn fast_build_matches_the_reference_on_random_maps() {
        let mut random = Random(23);
        let (mut areas, mut crouch, mut large) = (0, 0, 0);
        for number in 0..300 {
            let (mut nodes, world) = sampled(random_map(&mut random));
            let max_size = match random.below(3) {
                // A map has room for 14 cells at most, so this is often too large.
                0 => random.between(15, 50),
                _ => random.between(1, 14),
            };
            let spoiled = random.below(2) == 0;
            if spoiled {
                spoil_some_nodes(&mut nodes, &mut random);
            }
            let opts = max_area_size(max_size as i32);
            let stop_at = 1 + random.below(2 * max_size as u32) as usize;
            let what = format!("map {number}, size {max_size}, spoiled: {spoiled}");
            areas += assert_same_areas(&nodes, &world, &opts, stop_at, &what);
            let ids = nodes.iter_newest_first();
            crouch += ids
                .filter(|&id| nodes.get(id).crouch[Corner::SouthEast as usize])
                .count();
            large += usize::from(max_size >= 15.0);
        }
        // So that this does not quietly become a test of nothing.
        assert!(
            areas > 5000 && crouch > 2000 && large > 50,
            "{areas} areas, {crouch} crouch nodes, {large} large"
        );
    }

    /// The posts stand between the nodes, which know nothing of them.
    #[test]
    fn fast_build_matches_the_reference_where_crouch_cells_lack_room() {
        let mut random = Random(29);
        let mut kept_out = 0;
        for number in 0..60 {
            let mut cells = Cells::new(12, 12);
            for (x, y) in cells.positions() {
                if random.below(20) > 0 {
                    cells.crouch(x, y, Corner::SouthEast);
                }
            }
            let mut map = MapBuilder::new();
            for _ in 0..=random.below(8) {
                let [x, y] = [(); 2].map(|()| 25.0 * random.below(12) as f32 + 10.0);
                map = map.solid_box(vec3(x, y, -10.0), vec3(x + 5.0, y + 5.0, 200.0));
            }
            let world = load(map).1;
            let opts = max_area_size(random.between(1, 14) as i32);
            let stop_at = 1 + random.below(4) as usize;
            let what = format!("grid {number}, size {}", opts.area_max_size);
            assert_same_areas(&cells.nodes, &world, &opts, stop_at, &what);

            let mut areas = AreaStore::default();
            build_areas(&mut cells.nodes, &mut areas, &world, &opts, &mut || false).unwrap();
            let covered = cells.nodes.iter_newest_first();
            kept_out += 12 * 12 - covered.filter(|&id| cells.nodes.get(id).covered).count();
        }
        assert!(kept_out > 100, "{kept_out} cells lack room");
    }

    #[test]
    fn fast_build_matches_the_reference_on_the_shared_maps() {
        for (name, map) in shared_maps() {
            let (nodes, world) = sampled(map);
            for max_size in [1, 2, 3, 7, 13, 14, 50] {
                let what = format!("{name}, size {max_size}");
                assert_same_areas(&nodes, &world, &max_area_size(max_size), 2, &what);
            }
        }
    }

    /// Trying every size afresh tests about 40 rectangles per node here, most
    /// of which fail as they did at the size before.
    #[test]
    fn rectangles_are_not_tested_again_at_every_size() {
        let mut map = MapBuilder::new()
            .solid_box(vec3(-1000.0, -1000.0, -16.0), vec3(1000.0, 1000.0, 0.0))
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
        for i in 0..40 {
            // In rows of 8, apart from the spawn.
            let corner = vec3(250.0 * (i % 8) as f32, 400.0 * (i / 8) as f32, 0.0);
            let mins = corner + vec3(-900.0, -860.0, 0.0);
            map = map.solid_box(mins, mins + vec3(40.0, 40.0, 128.0));
        }
        let (nodes, world) = sampled(map);
        assert!(nodes.len() > 6000, "{} nodes", nodes.len());
        let count = |build: Build| {
            let (mut nodes, mut areas) = (nodes.clone(), AreaStore::default());
            RECTANGLE_TESTS.set((0, 0));
            // Between the pillars there is no room for more than 16.
            let opts = max_area_size(20);
            build(&mut nodes, &mut areas, &world, &opts, &mut || false).unwrap();
            RECTANGLE_TESTS.get()
        };
        let (tests, visits) = count(build_areas);
        let (ref_tests, ref_visits) = count(build_areas_reference);
        assert!(
            2 * tests <= ref_tests && 2 * visits <= ref_visits,
            "{tests} tests of {visits} nodes, reference {ref_tests} of {ref_visits}"
        );
    }

    #[test]
    fn nodes_between_includes_both_ends() {
        let tiles = Tiles::new();
        let ids = |to: Option<NodeId>| {
            let from = Some(tiles.node(0, 1));
            nodes_between(&tiles.nodes, from, to, Dir::East).collect::<Vec<_>>()
        };
        let row = [0, 1, 2, 3].map(|x| tiles.node(x, 1));
        assert_eq!(ids(Some(row[2])), row[..3]);
        assert_eq!(ids(Some(row[0])), row[..1]);
        // The end is somewhere else.
        assert_eq!(ids(Some(tiles.node(2, 2))), row);
        assert_eq!(
            nodes_between(&tiles.nodes, None, None, Dir::East).count(),
            0
        );
    }
}
