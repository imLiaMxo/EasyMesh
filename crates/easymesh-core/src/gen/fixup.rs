//! Last corrections to the areas and the links between them.

use glam::Vec3;

use super::area::{Area, AreaStore, CORNERS};
use super::build::nodes_between;
use super::connect::corners_on;
use super::node::{Node, NodeStore};
use super::options::GenOptions;
use super::sample::{check_cliff, moved, trace_adjacent_node};
use super::GENERATION_STEP_SIZE;
use crate::collision::World;
use crate::nav::{Dir, NavAttr};

/// Joins areas that only touch at a corner, and removes links that lead over
/// the side of stairs or past an area in between.
pub fn fix_up_generated_areas(
    nodes: &NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
) {
    fix_corner_on_corner_areas(areas, world, opts);
    remove_links_over_stair_sides(nodes, areas, opts);
    remove_shortcuts(areas);
}

/// Adds small areas beside corners where two areas touch but nothing leads from
/// one to the other, so that it is possible to go around the corner.
fn fix_corner_on_corner_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions) {
    let mut ids = areas.ids();
    let mut index = 0;
    while let Some(&id) = ids.get(index) {
        index += 1;
        for corner in 0..CORNERS.len() {
            // The sides that meet at the corner.
            let (right, left) = (Dir::ALL[corner], Dir::ALL[corner].left());
            let has_links = |side: Dir| {
                let (area, side) = (areas.get(id), side as usize);
                !area.connect[side].is_empty() || !area.incoming[side].is_empty()
            };
            if has_links(left) || has_links(right) {
                continue;
            }
            // Beside the corner, along a side of the other area and one of this.
            for (along_other, along_this) in [(left, left.left()), (right, right.right())] {
                let new = add_corner_area(areas, world, opts, id, corner, along_other, along_this);
                // New areas are looked at too.
                ids.extend(new);
            }
        }
    }
}

/// Adds an area half a step wide beside a corner of `id`, if another area
/// touches that corner with its opposite one and there is room to walk.
fn add_corner_area(
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
    id: u32,
    corner: usize,
    along_other: Dir,
    along_this: Dir,
) -> Option<u32> {
    const SIZE: f32 = GENERATION_STEP_SIZE * 0.5;
    /// How far below a place an area is looked for.
    const BENEATH: f32 = 120.0;

    let walk = |from: Vec3, to: Vec3| {
        let (walkable, floor) = trace_adjacent_node(world, opts, from, to, opts.hull.step_height);
        walkable.then_some(floor.endpos)
    };
    let shared = areas.get(id).corner(CORNERS[corner]);
    let on_other = moved(shared, along_other, SIZE);
    let other = areas.area_at(on_other, BENEATH)?;
    walk(shared, on_other)?;
    if shared != areas.get(other).corner(CORNERS[(corner + 2) % 4]) {
        return None;
    }

    let on_this = moved(shared, along_this, SIZE);
    let far = moved(on_other, along_this, SIZE);
    walk(on_other, far)?;
    let far_ground = walk(on_this, far)?;
    if areas.area_at(far, BENEATH).is_some() {
        return None;
    }

    let [nw, ne, se, sw] = by_compass([far_ground, on_other, shared, on_this]);
    let new = areas.create(nw, ne, se, sw);
    areas.get_mut(new).attributes = areas.get(id).attributes;
    areas.connect(id, new, along_other);
    areas.connect(new, id, along_other.opposite());
    areas.connect(other, new, along_this);
    areas.connect(new, other, along_this.opposite());
    Some(new)
}

/// Puts the corners of a rectangle in order, clockwise from the north-west.
fn by_compass(corners: [Vec3; 4]) -> [Vec3; 4] {
    let furthest = |east: f32, south: f32| {
        corners.into_iter().fold(corners[0], |best, pos| {
            let is_further = (pos.x - best.x) * east >= 0.0 && (pos.y - best.y) * south >= 0.0;
            if is_further {
                pos
            } else {
                best
            }
        })
    };
    [
        furthest(-1.0, -1.0),
        furthest(1.0, -1.0),
        furthest(1.0, 1.0),
        furthest(-1.0, 1.0),
    ]
}

/// Removes links from the sides of stairs to where something higher than a step
/// is in the way. The upper and lower ends of stairs keep theirs, and so do the
/// areas that lead to the stairs.
fn remove_links_over_stair_sides(nodes: &NodeStore, areas: &mut AreaStore, opts: &GenOptions) {
    for id in areas.ids() {
        let area = areas.get(id);
        if !area.attributes.contains(NavAttr::STAIRS) || !area.has_nodes() {
            continue;
        }
        for dir in Dir::ALL {
            let area = areas.get(id);
            let [first, second] = corners_on(dir).map(|corner| area.corner(corner).z);
            if (first - second).abs() < opts.hull.step_height {
                continue;
            }
            let mut obstructed = area.connect[dir as usize].clone();
            obstructed.retain(|&other| is_side_obstructed(nodes, areas, opts, id, other, dir));
            for other in obstructed {
                areas.disconnect(id, other);
            }
        }
    }
}

/// Whether the ground around the nodes where two areas meet is more than a step
/// above that of the first one. `other` is on the `dir` side of `id`.
fn is_side_obstructed(
    nodes: &NodeStore,
    areas: &AreaStore,
    opts: &GenOptions,
    id: u32,
    other: u32,
    dir: Dir,
) -> bool {
    let (center, _) = areas.compute_portal(id, other, dir);
    let across = areas.closest_point_on(other, center);
    let near = closest_node_on_side(nodes, areas.get(id), center, dir);
    let far = closest_node_on_side(nodes, areas.get(other), across, dir.opposite());
    let (Some(near), Some(far)) = (near, far) else {
        return false;
    };
    let step = opts.hull.step_height;
    let above = |node: &Node, side: Dir| {
        corners_on(side).map(|corner| node.ground_height_above[corner as usize])
    };
    let limit = near.pos.z + step;
    above(near, dir).iter().any(|&height| height > step)
        || above(far, dir.opposite())
            .iter()
            .any(|&height| far.pos.z + height > limit)
}

fn closest_node_on_side<'a>(
    nodes: &'a NodeStore,
    area: &Area,
    pos: Vec3,
    side: Dir,
) -> Option<&'a Node> {
    let [first, last] = corners_on(side).map(|corner| area.corner_nodes[corner as usize]);
    let along = match side {
        Dir::North | Dir::South => Dir::East,
        Dir::East | Dir::West => Dir::South,
    };
    let mut closest = None;
    let mut closest_sq = f32::MAX;
    for id in nodes_between(nodes, first, last, along) {
        let node = nodes.get(id);
        let distance_sq = pos.distance_squared(node.pos);
        if distance_sq < closest_sq {
            closest_sq = distance_sq;
            closest = Some(node);
        }
    }
    closest
}

/// Removes links that lead past an area, where the same two are also linked
/// through that area in the same direction.
fn remove_shortcuts(areas: &mut AreaStore) {
    for id in areas.ids() {
        let area = areas.get(id);
        let mut shortcuts = Vec::new();
        for (side, linked) in area.connect.iter().enumerate() {
            for &between in linked {
                let beyond = &areas.get(between).connect[side];
                shortcuts.extend(beyond.iter().filter(|far| linked.contains(far)));
            }
        }
        // An area that is in there twice may be linked on two sides. The second
        // time then removes a link that the first one left.
        for far in shortcuts {
            areas.disconnect(id, far);
        }
    }
}

/// Marks the areas that have a corner by a cliff.
///
/// The engine only does this on command, not while generating, and its check for
/// cliffs is switched off, so for now nothing is ever marked.
pub fn post_process_cliff_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions) {
    for id in areas.ids() {
        let area = areas.get(id);
        let by_cliff = Dir::ALL.into_iter().any(|dir| {
            [dir as usize, (dir as usize + 1) % 4]
                .into_iter()
                .any(|corner| check_cliff(world, opts, area.corner(CORNERS[corner]), dir, true))
        });
        if by_cliff {
            areas.get_mut(id).attributes |= NavAttr::CLIFF;
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::vec3;

    use super::*;
    use crate::bsp::MapBuilder;
    use crate::gen::test_support::{
        all, assert_links_consistent, extent, links, load, Tiles, NONE,
    };
    use crate::nav::Corner;
    use crate::testmaps::{flat_room, two_levels};

    /// How high above the floor a node is.
    const GROUND: f32 = 0.03125;

    fn level(s: &mut AreaStore, [x0, y0, x1, y1]: [f32; 4], z: f32) -> u32 {
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        let [nw, ne, se, sw] = corners.map(|(x, y)| vec3(x, y, z));
        s.create(nw, ne, se, sw)
    }

    fn fix_corners(map: MapBuilder, areas: &mut AreaStore) {
        areas.rebuild_grid();
        fix_corner_on_corner_areas(areas, &load(map).1, &GenOptions::default());
        assert_links_consistent(areas);
    }

    /// Area 1 is south-east of (0, 0), and area 2 north-west of it.
    fn corner_to_corner(z: f32) -> AreaStore {
        let mut s = AreaStore::default();
        level(&mut s, [0., 0., 25., 25.], z);
        level(&mut s, [-25., -25., 0., 0.], z);
        s
    }

    #[test]
    fn areas_that_touch_at_a_corner_are_joined_around_it() {
        let mut s = corner_to_corner(GROUND);
        s.get_mut(1).attributes = NavAttr::CROUCH;
        fix_corners(flat_room(), &mut s);
        assert_eq!(s.ids(), [1, 2, 3, 4]);
        // First to the west of area 1, then to the north.
        assert_eq!(extent(s.get(3)), [-12.5, 0., 0., 12.5]);
        assert_eq!(extent(s.get(4)), [0., -12.5, 12.5, 0.]);
        for id in [3, 4] {
            let area = s.get(id);
            assert_eq!((area.attributes, &area.incoming), (NavAttr::CROUCH, &NONE));
            assert_eq!(area.z_range(), (GROUND, GROUND));
        }
        let (west, north) = ((Dir::West, &[3][..]), (Dir::North, &[4][..]));
        assert_eq!(s.get(1).connect, links([west, north]));
        assert_eq!(
            s.get(2).connect,
            links([(Dir::South, &[3]), (Dir::East, &[4])])
        );
        let connect = |id| &s.get(id).connect;
        assert_eq!(connect(3), &links([(Dir::East, &[1]), (Dir::North, &[2])]));
        assert_eq!(connect(4), &links([(Dir::South, &[1]), (Dir::West, &[2])]));
    }

    /// All four corners are looked at, starting from either area.
    #[test]
    fn every_corner_can_be_joined() {
        for (first, second) in [
            ([0., 0., 25., 25.], [-25., -25., 0., 0.]),
            ([-25., -25., 0., 0.], [0., 0., 25., 25.]),
            ([-25., 0., 0., 25.], [0., -25., 25., 0.]),
            ([0., -25., 25., 0.], [-25., 0., 0., 25.]),
        ] {
            let mut s = AreaStore::default();
            level(&mut s, first, GROUND);
            level(&mut s, second, GROUND);
            fix_corners(flat_room(), &mut s);
            assert_eq!(s.ids(), [1, 2, 3, 4], "{first:?}");
            let gap = |a: &Area| a.size_x() == 12.5 && a.size_y() == 12.5;
            for new in [3, 4].map(|id| s.get(id)) {
                assert!(gap(new));
                assert!([1, 2].iter().all(|&id| !new.overlaps_xy(s.get(id))));
                assert_eq!(new.connect.iter().flatten().count(), 2);
            }
        }
    }

    /// An area is not added if another one touches its free corner, so there is
    /// normally nothing to join it to. Here area 1 has grown since the grid was
    /// made, and is not known east of x = -20.
    #[test]
    fn new_areas_are_joined_too() {
        let mut s = AreaStore::default();
        level(&mut s, [-37.5, 12.5, -21., 37.5], GROUND);
        level(&mut s, [0., 0., 25., 5.], GROUND);
        level(&mut s, [-20., -25., 0., 0.], GROUND);
        // Puts the edge of a grid cell at -20.
        level(&mut s, [-320., -25., -300., 0.], GROUND);
        s.rebuild_grid();
        s.get_mut(1).se.x = -12.5;
        let world = load(flat_room()).1;
        fix_corner_on_corner_areas(&mut s, &world, &GenOptions::default());
        assert_links_consistent(&s);
        assert_eq!(s.ids(), [1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(extent(s.get(5)), [-12.5, 0., 0., 12.5]);
        assert_eq!(extent(s.get(6)), [0., -12.5, 12.5, 0.]);
        assert_eq!(extent(s.get(7)), [-25., 0., -12.5, 12.5]);
        let expected = links([(Dir::East, &[5]), (Dir::South, &[1])]);
        assert_eq!(s.get(7).connect, expected);
    }

    /// Any link on a side that meets at the corner, even one that only leads
    /// in, is enough to leave it alone.
    #[test]
    fn corners_with_links_beside_them_are_left_alone() {
        for (from, to, dir) in [
            (1, 3, Dir::West),
            (3, 1, Dir::East),
            (1, 3, Dir::North),
            (3, 1, Dir::South),
        ] {
            let mut s = corner_to_corner(GROUND);
            // Far away, so that its own corners are of no interest.
            level(&mut s, [100., 100., 125., 125.], GROUND);
            s.connect(from, to, dir);
            // The same for the other area.
            s.connect(2, 3, Dir::South);
            fix_corners(flat_room(), &mut s);
            assert_eq!(s.ids(), [1, 2, 3], "{from} {dir:?}");
        }
    }

    /// The way along the other area, then the two into the free corner.
    #[test]
    fn no_area_is_added_where_something_is_in_the_way() {
        let post = |x: f32, y: f32| {
            let (low, high) = (vec3(x - 1., y - 1., 0.), vec3(x + 1., y + 1., 90.));
            flat_room().solid_box(low, high)
        };
        for (x, y, left) in [
            // Beside area 1, west of it.
            (-6., 12.5, [0., -12.5, 12.5, 0.]),
            (-12.5, 6., [0., -12.5, 12.5, 0.]),
            // Beside area 2, east of it.
            (6., -12.5, [-12.5, 0., 0., 12.5]),
            (12.5, -6., [-12.5, 0., 0., 12.5]),
        ] {
            let mut s = corner_to_corner(GROUND);
            fix_corners(post(x, y), &mut s);
            assert_eq!(s.ids(), [1, 2, 3], "{x} {y}");
            assert_eq!(extent(s.get(3)), left, "{x} {y}");
        }
        // Along the shared line to the west or north; only one is affected.
        for (x, y) in [(-6., 0.), (0., -6.)] {
            let mut s = corner_to_corner(GROUND);
            fix_corners(post(x, y), &mut s);
            let new = s.ids().len() - 2;
            assert!(new < 2, "{x} {y}");
        }
    }

    /// The corners have to be the same, height included.
    #[test]
    fn corners_have_to_meet_exactly() {
        let mut s = AreaStore::default();
        level(&mut s, [0., 0., 25., 25.], GROUND);
        level(&mut s, [-25., -25., 0., 0.], 2.0);
        fix_corners(flat_room(), &mut s);
        assert_eq!(s.ids(), [1, 2]);
        let mut s = AreaStore::default();
        level(&mut s, [0., 0., 25., 25.], GROUND);
        level(&mut s, [-25., -25., 5., 0.], GROUND);
        fix_corners(flat_room(), &mut s);
        assert_eq!(s.ids(), [1, 2]);
    }

    /// Both areas are on blocks with nothing beside them. The far corner of a
    /// new area goes down to the ground.
    #[test]
    fn a_new_area_may_go_down_a_step() {
        for (top, added) in [(17.0, true), (19.0, false)] {
            let map = flat_room()
                .solid_box(vec3(0., 0., 0.), vec3(25., 25., top))
                .solid_box(vec3(-25., -25., 0.), vec3(0., 0., top));
            let mut s = corner_to_corner(top + GROUND);
            fix_corners(map, &mut s);
            assert_eq!(s.ids().len(), if added { 4 } else { 2 }, "{top}");
            if added {
                let new = s.get(3);
                assert_eq!(extent(new), [-12.5, 0., 0., 12.5]);
                let high = top + GROUND;
                assert_eq!([new.nw.z, new.ne_z, new.se.z], [high; 3]);
                assert!(new.sw_z < 0.1);
            }
        }
    }

    #[test]
    fn a_corner_that_is_taken_gets_no_new_area() {
        let mut s = corner_to_corner(GROUND);
        level(&mut s, [-14., 1., -1., 14.], GROUND);
        fix_corners(flat_room(), &mut s);
        assert_eq!(s.ids(), [1, 2, 3, 4]);
        assert_eq!(extent(s.get(4)), [0., -12.5, 12.5, 0.]);
    }

    // Stairs.

    /// Stairs that rise by `rise` from north to south, and an area to the east
    /// of them, 25 away.
    fn beside_stairs(rise: f32, east_z: f32) -> Tiles {
        let mut tiles = Tiles::sized(3, 1, |x, y| if x >= 2 { east_z } else { rise * y as f32 });
        tiles.add([0, 0, 1, 1]);
        tiles.add([2, 0, 3, 1]);
        tiles.areas.connect(1, 2, Dir::East);
        tiles.areas.connect(2, 1, Dir::West);
        tiles.areas.get_mut(1).attributes = NavAttr::STAIRS;
        tiles
    }

    fn raise_around(tiles: &mut Tiles, (x, y): (usize, usize), corner: Corner, height: f32) {
        let node = tiles.node(x, y);
        tiles.nodes.get_mut(node).ground_height_above[corner as usize] = height;
    }

    /// Whether the stairs still lead to the area beside them. That always leads
    /// to the stairs.
    fn leads_off_stairs(tiles: &mut Tiles) -> bool {
        remove_links_over_stair_sides(&tiles.nodes, &mut tiles.areas, &GenOptions::default());
        assert_links_consistent(&tiles.areas);
        assert!(tiles.areas.is_connected(2, 1, Some(Dir::West)));
        tiles.areas.is_connected(1, 2, Some(Dir::East))
    }

    /// The nodes closest to the middle of the side are the northern ones.
    #[test]
    fn stairs_do_not_lead_over_what_is_beside_them() {
        for (at, corner, height, east_z, kept) in [
            ((1, 0), Corner::NorthEast, 18.0, 0.0, true),
            ((1, 0), Corner::NorthEast, 18.5, 0.0, false),
            ((1, 0), Corner::SouthEast, 18.5, 0.0, false),
            // Behind the way.
            ((1, 0), Corner::NorthWest, 60.0, 0.0, true),
            ((1, 0), Corner::SouthWest, 60.0, 0.0, true),
            // The other area is looked at from the height of the stairs.
            ((2, 0), Corner::NorthWest, 8.0, 10.0, true),
            ((2, 0), Corner::NorthWest, 8.5, 10.0, false),
            ((2, 0), Corner::SouthWest, 8.5, 10.0, false),
            ((2, 0), Corner::NorthEast, 60.0, 10.0, true),
            // Another node.
            ((1, 1), Corner::NorthEast, 60.0, 0.0, true),
        ] {
            let mut tiles = beside_stairs(20.0, east_z);
            raise_around(&mut tiles, at, corner, height);
            let leads = leads_off_stairs(&mut tiles);
            assert_eq!(leads, kept, "{at:?} {corner:?} {height}");
        }
    }

    #[test]
    fn only_the_sides_of_stairs_with_nodes_are_looked_at() {
        let obstructed = |rise: f32| {
            let mut tiles = beside_stairs(rise, 0.0);
            raise_around(&mut tiles, (1, 0), Corner::NorthEast, 60.0);
            tiles
        };
        assert!(!leads_off_stairs(&mut obstructed(18.0)));
        assert!(leads_off_stairs(&mut obstructed(17.5)), "too level");
        let mut plain = obstructed(20.0);
        plain.areas.get_mut(1).attributes = NavAttr::empty();
        assert!(leads_off_stairs(&mut plain));
        for id in [1, 2] {
            let mut without = obstructed(20.0);
            without.areas.get_mut(id).corner_nodes = [None; 4];
            assert!(leads_off_stairs(&mut without), "no nodes in {id}");
        }
    }

    /// The other area is beside the last of three cells, and the nodes there
    /// are the ones that count. The northern of the two is a little closer in
    /// height to the point halfway.
    #[test]
    fn the_nodes_closest_to_the_way_across_count() {
        for (row, kept) in [(0, true), (1, true), (2, false), (3, true)] {
            let mut tiles = Tiles::sized(2, 3, |_, y| [0., 20., 40., 59.][y]);
            tiles.add([0, 0, 1, 3]);
            tiles.add([1, 2, 2, 3]);
            tiles.areas.get_mut(1).attributes = NavAttr::STAIRS;
            raise_around(&mut tiles, (1, row), Corner::NorthEast, 60.0);
            assert_eq!(leads_off_stairs(&mut tiles), kept, "{row}");
        }
    }

    // Shortcuts.

    /// Three tiles in a row toward `dir`, linked both ways.
    fn row(dir: Dir) -> Tiles {
        match dir {
            Dir::East | Dir::West => Tiles::with(&[[0, 0, 1, 1], [1, 0, 2, 1], [2, 0, 3, 1]]),
            Dir::North | Dir::South => Tiles::with(&[[0, 0, 1, 1], [0, 1, 1, 2], [0, 2, 1, 3]]),
        }
    }

    #[test]
    fn links_past_an_area_in_between_are_removed() {
        for dir in Dir::ALL {
            let mut tiles = row(dir);
            let before: Vec<_> = all(&tiles.areas).into_iter().cloned().collect();
            let (near, far) = match dir {
                Dir::East | Dir::South => (1, 3),
                Dir::North | Dir::West => (3, 1),
            };
            tiles.areas.connect(near, far, dir);
            // This one is not in the same direction, so it stays.
            tiles.areas.connect(far, near, dir.left());
            remove_shortcuts(&mut tiles.areas);
            assert_links_consistent(&tiles.areas);
            assert_eq!(
                tiles.areas.get(near).connect,
                before[near as usize - 1].connect
            );
            assert!(tiles.areas.is_connected(far, near, Some(dir.left())));
        }
    }

    #[test]
    fn a_shortcut_stays_if_the_long_way_does_not_lead_there() {
        let mut tiles = row(Dir::East);
        tiles.areas.connect(1, 3, Dir::East);
        tiles.areas.disconnect(2, 3);
        remove_shortcuts(&mut tiles.areas);
        assert!(tiles.areas.is_connected(1, 3, Some(Dir::East)));
        // Not even if it leads there in another direction.
        tiles.areas.connect(2, 3, Dir::South);
        remove_shortcuts(&mut tiles.areas);
        assert!(tiles.areas.is_connected(1, 3, Some(Dir::East)));
    }

    /// Two ways around lead to the same link twice, and the second removal takes
    /// away what the first left on another side.
    #[test]
    fn a_shortcut_that_is_found_twice_is_removed_twice() {
        let count = |ways: u32| {
            let mut s = AreaStore::default();
            for _ in 0..4 {
                level(&mut s, [0., 0., 25., 25.], 0.);
            }
            for between in 3..3 + ways {
                s.connect(1, between, Dir::East);
                s.connect(between, 2, Dir::East);
            }
            s.connect(1, 2, Dir::East);
            s.connect(1, 2, Dir::South);
            remove_shortcuts(&mut s);
            assert_links_consistent(&s);
            s.is_connected(1, 2, None)
        };
        assert!(count(1));
        assert!(!count(2));
    }

    #[test]
    fn all_corrections_are_made() {
        let mut tiles = beside_stairs(20.0, 0.0);
        raise_around(&mut tiles, (1, 0), Corner::NorthEast, 60.0);
        let far = tiles.areas.create(
            vec3(0., 100., 0.),
            vec3(25., 100., 0.),
            vec3(25., 125., 0.),
            vec3(0., 125., 0.),
        );
        // From the area beside the stairs, directly and over the stairs.
        tiles.areas.connect(2, far, Dir::West);
        tiles.areas.connect(1, far, Dir::West);
        let mut corners = corner_to_corner(GROUND);
        corners.rebuild_grid();
        let world = load(flat_room()).1;
        let opts = GenOptions::default();
        fix_up_generated_areas(&tiles.nodes, &mut tiles.areas, &world, &opts);
        assert!(!tiles.areas.is_connected(1, 2, None));
        assert!(!tiles.areas.is_connected(2, far, None));
        fix_up_generated_areas(&NodeStore::default(), &mut corners, &world, &opts);
        assert_eq!(corners.ids(), [1, 2, 3, 4]);
    }

    /// The engine's check for cliffs always answers no.
    #[test]
    fn no_area_is_marked_as_a_cliff() {
        let mut s = AreaStore::default();
        level(&mut s, [0., -175., 175., 175.], 350.);
        let world = load(two_levels(350.0)).1;
        post_process_cliff_areas(&mut s, &world, &GenOptions::default());
        assert_eq!(s.get(1).attributes, NavAttr::empty());
    }
}
