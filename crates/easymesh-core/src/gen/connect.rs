//! Links areas to their neighbours, marks those that take a jump, and merges
//! what can be one area.

use std::collections::BTreeSet;

use glam::{vec3, Vec3};

use super::area::{Area, AreaStore};
use super::build::{is_linked_both_ways, next};
use super::node::{NodeId, NodeStore};
use super::options::GenOptions;
use super::sample::{moved, trace};
use super::{Stopped, GENERATION_STEP_SIZE};
use crate::collision::{TraceFilter, World, MASK_NPCSOLID_BRUSHONLY};
use crate::nav::{Corner, Dir, NavAttr};

/// Links every area to those that can be reached from its sides, by walking or
/// by jumping down.
///
/// Each area only gets its own links. Where it is possible to go both ways, the
/// neighbour adds the other one when its turn comes.
pub fn connect_generated_areas(
    nodes: &NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
) {
    for id in areas.ids() {
        let [Some(nw), Some(ne), Some(se), Some(sw)] = areas.get(id).corner_nodes else {
            continue;
        };
        for (side, first, last) in [
            (Dir::North, nw, ne),
            (Dir::West, nw, sw),
            (Dir::South, sw, se),
            (Dir::East, ne, se),
        ] {
            let along = match side {
                Dir::North | Dir::South => Dir::East,
                Dir::East | Dir::West => Dir::South,
            };
            let out = |node| way_out(nodes, areas, world, opts, node, side);
            let down = |node| way_down(nodes, areas, world, opts, node, side);
            let edge = row(nodes, Some(first), Some(last), along);
            let targets: Vec<u32> = match side {
                Dir::North | Dir::West => edge.filter_map(out).collect(),
                // The nodes on these edges belong to the areas beyond, so the
                // last row inside is asked. Those on the edge are only looked
                // at in case they have no area, as at a ledge.
                Dir::South | Dir::East => {
                    let inside = |corner| next(nodes, corner, side.opposite());
                    let last_row = row(nodes, inside(first), inside(last), along);
                    let walked = last_row.filter_map(out);
                    walked.chain(edge.filter_map(down)).collect()
                }
            };
            for target in targets {
                areas.connect(id, target, side);
            }
        }
    }
}

/// The nodes from `first` up to but without `end`, or as far as the links go.
fn row(
    nodes: &NodeStore,
    first: Option<NodeId>,
    end: Option<NodeId>,
    along: Dir,
) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(first, move |&node| next(nodes, node, along))
        .take_while(move |&node| Some(node) != end)
}

/// The area that a node in the outermost row of another one leads to.
fn way_out(
    nodes: &NodeStore,
    areas: &AreaStore,
    world: &World,
    opts: &GenOptions,
    node: NodeId,
    side: Dir,
) -> Option<u32> {
    let walked_to = next(nodes, node, side)
        .filter(|_| is_linked_both_ways(nodes, node, side))
        .and_then(|beyond| nodes.get(beyond).area);
    walked_to.or_else(|| find_jump_down_area(areas, world, opts, nodes.get(node).pos, side))
}

/// The area below a node on the south or east edge of another one. `None` if
/// there is an area around the node or right behind it, or if it is cramped.
fn way_down(
    nodes: &NodeStore,
    areas: &AreaStore,
    world: &World,
    opts: &GenOptions,
    node: NodeId,
    side: Dir,
) -> Option<u32> {
    let is_free = |id: NodeId| {
        let node = nodes.get(id);
        node.area.is_none() && !node.blocked.contains(&true)
    };
    let free = is_free(node) && next(nodes, node, side).is_none_or(is_free);
    free.then(|| find_jump_down_area(areas, world, opts, nodes.get(node).pos, side))?
}

/// The area that jumping down from `from` toward `dir` leads to.
///
/// The search begins half a player above `from`. Going down as far as a fall
/// may be from there, it finds nothing more than 364.5 below `from`.
pub(crate) fn find_jump_down_area(
    areas: &AreaStore,
    world: &World,
    opts: &GenOptions,
    from: Vec3,
    dir: Dir,
) -> Option<u32> {
    const RANGE: f32 = 4.0 * GENERATION_STEP_SIZE;

    if !opts.jump_connections {
        return None;
    }
    let raised = from + vec3(0.0, 0.0, opts.hull.half_height);
    let start = moved(raised, dir, GENERATION_STEP_SIZE / 2.0);
    let limit = opts.hull.death_drop;
    let (area, landing) =
        find_first_area_in_direction(areas, world, opts, start, dir, RANGE, limit)?;
    is_jump_down(world, opts, from, landing).then_some(area)
}

/// The first area below the line from `start` toward `dir`, no more than
/// `beneath_limit` down, and the place on it that was found. The line is
/// followed in whole steps, until something is in the way.
pub(crate) fn find_first_area_in_direction(
    areas: &AreaStore,
    world: &World,
    opts: &GenOptions,
    start: Vec3,
    dir: Dir,
    range: f32,
    beneath_limit: f32,
) -> Option<(u32, Vec3)> {
    let steps = (range / GENERATION_STEP_SIZE + 0.5) as i32;
    let mut pos = start;
    for _ in 0..steps {
        pos = moved(pos, dir, GENERATION_STEP_SIZE);
        if trace(world, opts, start, pos, TraceFilter::None).fraction < 1.0 {
            return None;
        }
        if let Some(id) = areas.area_at(pos, beneath_limit) {
            return Some((id, vec3(pos.x, pos.y, areas.get(id).get_z(pos.x, pos.y))));
        }
    }
    None
}

/// Whether `to` is too far below `from` to climb back but not too far to fall,
/// with a way up, across and down.
fn is_jump_down(world: &World, opts: &GenOptions, from: Vec3, to: Vec3) -> bool {
    /// How far above `to` the way down has to lead at least, before the height
    /// of a step is allowed.
    const ABOVE_GROUND: f32 = 2.0;

    let hull = &opts.hull;
    let drop = from.z - to.z;
    if drop <= hull.jump_crouch_height || drop >= hull.death_drop {
        return false;
    }
    let sweep = |start, end| trace(world, opts, start, end, TraceFilter::None);

    let mut up = 1.0;
    let over = loop {
        if up > hull.climb_up_height {
            return false;
        }
        let rise = sweep(from, vec3(from.x, from.y, from.z + up));
        up += 1.0;
        if rise.fraction <= 0.0 || rise.start_solid {
            continue;
        }
        let start = vec3(from.x, from.y, rise.endpos.z - 0.5);
        let end = vec3(to.x, to.y, start.z);
        let across = sweep(start, end);
        if across.fraction == 1.0 && !across.start_solid {
            break end;
        }
    };

    let goal = vec3(over.x, over.y, to.z + ABOVE_GROUND);
    let down = sweep(over, goal);
    down.fraction > 0.0 && !down.start_solid && down.endpos.z <= goal.z + hull.step_height
}

/// Does nothing. The engine marks areas inside player clips only in Left 4
/// Dead, the one game with a flag for them.
pub fn mark_player_clip_areas(_areas: &mut AreaStore, _world: &World, _opts: &GenOptions) {}

/// Marks the areas that are too steep to walk, or that are fairly steep while
/// the ground is not. These are where the ground changes height at once. They
/// are kept out of merging.
pub fn mark_jump_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions) {
    for id in areas.ids() {
        let area = areas.get(id);
        if area.has_nodes() && is_jump_area(area, world, opts) {
            areas.get_mut(id).attributes |= NavAttr::JUMP | NavAttr::NO_MERGE;
        }
    }
}

fn is_jump_area(area: &Area, world: &World, opts: &GenOptions) -> bool {
    let normal_z = area.normal(false).z.min(area.normal(true).z);
    if normal_z < opts.slope_limit {
        return true;
    }
    if normal_z >= opts.slope_limit + opts.slope_tolerance {
        return false;
    }
    let above = area.center() + vec3(0.0, 0.0, opts.hull.half_height);
    let below = vec3(above.x, above.y, above.z - 9999.9);
    let ground = world.trace_line(above, below, MASK_NPCSOLID_BRUSHONLY, TraceFilter::None);
    !ground.start_solid && (ground.normal.z - normal_z).abs() > opts.slope_tolerance
}

/// Merges areas that form a rectangle, have the same flags and slope alike,
/// until there are none left.
///
/// The result depends on the order, which is the engine's: the oldest area that
/// can take in a neighbour does so, and then the search starts over.
///
/// Looking at every area again after each merge would take most of the time on
/// large maps, so this skips those that a merge makes no difference to. Whether
/// an area can take in a neighbour depends only on itself, the areas it leads
/// to, and the order it lists them in. A merge changes that only for the area
/// that grew and for those that now lead to it, so all others that were found
/// unable to merge still are.
///
/// `stop` is asked before every merge whether to give up, which leaves the rest
/// unmerged.
pub fn merge_generated_areas(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), Stopped> {
    // The areas that may be able to take in a neighbour, oldest first.
    let mut unchecked: BTreeSet<u32> = areas.ids().into_iter().collect();
    while let Some(keep) = unchecked.pop_first() {
        let Some((absorb, side)) = find_mergeable(keep, nodes, areas, opts) else {
            continue;
        };
        if stop() {
            return Err(Stopped);
        }
        let far = areas.get(absorb).corner_nodes;
        let kept = areas.get_mut(keep);
        for corner in corners_on(side) {
            kept.corner_nodes[corner as usize] = far[corner as usize];
        }
        areas.finish_merge(keep, absorb, nodes);

        unchecked.remove(&absorb);
        unchecked.insert(keep);
        // Those that led to `absorb` now lead to `keep`, so they are here too.
        unchecked.extend(areas.linked(keep));
    }
    Ok(())
}

/// The first neighbour that this area can take in, and the side it is on.
fn find_mergeable(
    id: u32,
    nodes: &NodeStore,
    areas: &AreaStore,
    opts: &GenOptions,
) -> Option<(u32, Dir)> {
    let area = areas.get(id);
    for side in [Dir::North, Dir::South, Dir::West, Dir::East] {
        for &other in &area.connect[side as usize] {
            if can_merge(area, areas.get(other), side, nodes, opts) {
                return Some((other, side));
            }
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    /// How often `can_merge` was asked.
    static MERGE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `area` can take in `other`, which is on this side of it.
fn can_merge(area: &Area, other: &Area, side: Dir, nodes: &NodeStore, opts: &GenOptions) -> bool {
    #[cfg(test)]
    MERGE_CHECKS.set(MERGE_CHECKS.get() + 1);
    let mergeable = |a: &Area| a.has_nodes() && !a.attributes.contains(NavAttr::NO_MERGE);
    let size = match side {
        Dir::North | Dir::South => area.size_y() + other.size_y(),
        Dir::East | Dir::West => area.size_x() + other.size_x(),
    };
    let share_side = || {
        let theirs = corners_on(side.opposite());
        corners_on(side)
            .into_iter()
            .zip(theirs)
            .all(|(a, b)| area.corner_nodes[a as usize] == other.corner_nodes[b as usize])
    };
    mergeable(area)
        && mergeable(other)
        && size <= GENERATION_STEP_SIZE * opts.area_max_size as f32
        && share_side()
        && area.attributes == other.attributes
        && area.is_coplanar(other, nodes, opts)
}

/// The corners at the ends of a side, west before east and north before south.
pub(super) fn corners_on(side: Dir) -> [Corner; 2] {
    match side {
        Dir::North => [Corner::NorthWest, Corner::NorthEast],
        Dir::East => [Corner::NorthEast, Corner::SouthEast],
        Dir::South => [Corner::SouthWest, Corner::SouthEast],
        Dir::West => [Corner::NorthWest, Corner::SouthWest],
    }
}

#[cfg(test)]
mod tests {
    use glam::{vec3, Vec3};

    use super::*;
    use crate::bsp::{Bsp, MapBuilder};
    use crate::collision::{CONTENTS_PLAYERCLIP, CONTENTS_SOLID};
    use crate::gen::seed::find_ground_for_node;
    use crate::gen::test_support::{
        all, assert_links_consistent, extent, links, load, touches, Tiles, NONE,
    };
    use crate::gen::{build_areas, find_seeds, Area, Sampler, Seed};
    use crate::testmaps::{
        empty_room, fence, flat_room, ladder_room, low_ceiling, platform_room, ramp_room,
        staircase, two_levels,
    };

    fn sample(world: &World, seeds: Vec<Seed>, opts: &GenOptions) -> (NodeStore, AreaStore) {
        let mut sampler = Sampler::new(world, opts, seeds, Vec::new());
        while sampler.step() {}
        let mut nodes = sampler.into_nodes();
        let mut areas = AreaStore::default();
        build_areas(&mut nodes, &mut areas, world, opts, &mut || false).unwrap();
        (nodes, areas)
    }

    /// Unconnected areas, from the map's own spawn.
    fn built(map: MapBuilder, opts: &GenOptions) -> (World, NodeStore, AreaStore) {
        let (bsp, world) = load(map);
        let seeds = find_seeds(&world, &bsp.entities, opts).seeds;
        let (nodes, areas) = sample(&world, seeds, opts);
        (world, nodes, areas)
    }

    /// The steps of this file, in the engine's order.
    fn finish(world: &World, nodes: &mut NodeStore, areas: &mut AreaStore, opts: &GenOptions) {
        connect_generated_areas(nodes, areas, world, opts);
        assert_links_consistent(areas);
        mark_player_clip_areas(areas, world, opts);
        mark_jump_areas(areas, world, opts);
        merge_generated_areas(nodes, areas, opts, &mut || false).unwrap();
        assert_links_consistent(areas);
    }

    fn run_with(map: MapBuilder, opts: &GenOptions) -> (NodeStore, AreaStore) {
        let (world, mut nodes, mut areas) = built(map, opts);
        finish(&world, &mut nodes, &mut areas, opts);
        (nodes, areas)
    }

    fn run(map: MapBuilder) -> (NodeStore, AreaStore) {
        run_with(map, &GenOptions::default())
    }

    fn sorted(links: &[Vec<u32>; 4]) -> [Vec<u32>; 4] {
        let mut links = links.clone();
        links.iter_mut().for_each(|side| side.sort_unstable());
        links
    }

    // Level ground.

    /// The room is one area already, so there is nothing to connect or merge.
    #[test]
    fn flat_room_stays_one_area() {
        let (_, areas) = run(flat_room());
        assert_eq!(areas.ids(), [1]);
        let room = areas.get(1);
        assert_eq!(extent(room), [-175., -175., 175., 175.]);
        assert_eq!(room.attributes, NavAttr::empty());
        assert_eq!((&room.connect, &room.incoming), (&NONE, &NONE));
    }

    /// `flat_room` without its north-east quarter.
    fn l_shaped_room() -> MapBuilder {
        flat_room().solid_box(vec3(0., -200., 0.), vec3(200., 0., 256.))
    }

    fn pillar_room() -> MapBuilder {
        flat_room().solid_box(vec3(-4., -4., 0.), vec3(4., 4., 256.))
    }

    #[test]
    fn on_level_ground_areas_are_linked_exactly_where_they_touch() {
        for map in [l_shaped_room(), pillar_room()] {
            let opts = GenOptions::default();
            let (world, nodes, mut areas) = built(map, &opts);
            assert!(areas.ids().len() >= 5);
            connect_generated_areas(&nodes, &mut areas, &world, &opts);
            for a in all(&areas) {
                let expected = Dir::ALL.map(|dir| {
                    let near = all(&areas).into_iter().filter(|b| touches(a, b, dir));
                    near.map(|b| b.id).collect::<Vec<_>>()
                });
                assert_eq!(sorted(&a.connect), expected, "area {}", a.id);
                assert_eq!(a.incoming, NONE);
            }
        }
    }

    /// The five areas are 1 above 2 in the west, 3 in the south-east corner,
    /// and 4 below 5 between them. 1 takes in 2, and 3 cannot take in 4 before
    /// that has taken in 5.
    #[test]
    fn l_shaped_room_merges_to_two_areas() {
        let (_, areas) = run(l_shaped_room());
        assert_eq!(areas.ids(), [1, 3]);
        let (west, east) = (areas.get(1), areas.get(3));
        assert_eq!(extent(west), [-175., -175., -25., 175.]);
        assert_eq!(extent(east), [-25., 25., 175., 175.]);
        assert_eq!(west.connect, links([(Dir::East, &[3])]));
        assert_eq!(east.connect, links([(Dir::West, &[1])]));
    }

    #[test]
    fn links_point_the_right_way() {
        let maps = [
            l_shaped_room(),
            pillar_room(),
            two_levels(18.0),
            two_levels(100.0),
            ledge(Dir::North, 250.0, 0.0),
            ledge(Dir::East, 250.0, 0.0),
        ];
        for map in maps {
            let (_, areas) = run(map);
            for a in all(&areas) {
                for dir in Dir::ALL {
                    for &b in &a.connect[dir as usize] {
                        let b = areas.get(b);
                        let beyond = match dir {
                            Dir::North => a.nw.y - b.se.y,
                            Dir::East => b.nw.x - a.se.x,
                            Dir::South => b.nw.y - a.se.y,
                            Dir::West => a.nw.x - b.se.x,
                        };
                        assert!(beyond >= -0.1, "{} -> {} {dir:?}", a.id, b.id);
                    }
                }
            }
        }
    }

    /// The way between the two is only known in one direction, and is no jump.
    #[test]
    fn a_way_that_is_not_returned_is_not_a_link() {
        let world = load(flat_room()).1;
        let opts = GenOptions::default();
        for (dir, beyond) in [
            (Dir::North, NORTH),
            (Dir::East, EAST),
            (Dir::South, SOUTH),
            (Dir::West, WEST),
        ] {
            for returned in [true, false] {
                let mut tiles = Tiles::with(&[MIDDLE, beyond]);
                tiles.areas.disconnect(1, 2);
                tiles.areas.disconnect(2, 1);
                // Each area owns its north-west node only.
                let (middle, beyond) = (tiles.node(1, 1), tiles.node(beyond[0], beyond[1]));
                tiles.nodes.get_mut(middle).area = Some(1);
                tiles.nodes.get_mut(beyond).area = Some(2);
                if !returned {
                    tiles.nodes.get_mut(beyond).to[dir.opposite() as usize] = None;
                }
                connect_generated_areas(&tiles.nodes, &mut tiles.areas, &world, &opts);
                let (there, back) = if returned {
                    (links([(dir, &[2])]), links([(dir.opposite(), &[1])]))
                } else {
                    (NONE, NONE)
                };
                assert_eq!(tiles.areas.get(1).connect, there, "{dir:?} {returned}");
                assert_eq!(tiles.areas.get(2).connect, back, "{dir:?} {returned}");
            }
        }
    }

    // Two levels, with the spawn on the lower one.

    /// The step is walked up and down, so its cells link both ways. They are
    /// not steep enough to be jumps, and merge into a strip of their own.
    ///
    /// The areas before are 1 and 4 to 6, and seven cells along the north wall,
    /// 20 to 26, on the platform, 2 and 3 on the floor, and the strip's cells
    /// from 7 in the south to 19, and then 27. 2 takes in 3; 5 takes in 6, 4
    /// takes in 5, and 1 takes in 4; 7 takes in the rest of the strip; 20 those
    /// to the west of it, and then 1 takes in 20.
    #[test]
    fn step_of_18_connects_both_ways() {
        let (_, areas) = run(two_levels(18.0));
        assert_eq!(areas.ids(), [1, 2, 7]);
        for (id, edges, heights, connect) in [
            (
                1,
                [0., -175., 175., 175.],
                [18., 18.],
                links([(Dir::West, &[7])]),
            ),
            (
                2,
                [-175., -175., -25., 175.],
                [0., 0.],
                links([(Dir::East, &[7])]),
            ),
            (
                7,
                [-25., -175., 0., 175.],
                [0., 18.],
                links([(Dir::East, &[1]), (Dir::West, &[2])]),
            ),
        ] {
            let area = areas.get(id);
            assert_eq!(extent(area), edges);
            assert_eq!([area.nw.z.round(), area.se.z.round()], heights);
            assert_eq!(area.attributes, NavAttr::empty());
            assert_eq!((&area.connect, &area.incoming), (&connect, &NONE));
        }
    }

    /// The sampler climbs up to 200, so the cells at the edge join both levels
    /// here as well. They are too steep to walk: that makes them jump areas,
    /// which are linked both ways and never merge. No link leads straight from
    /// one level to the other.
    ///
    /// The areas are those of `step_of_18_connects_both_ways`. The platform
    /// gets 27 last, from the cells along the north wall.
    #[test]
    fn ledge_of_100_is_joined_by_jump_areas() {
        let (_, areas) = run(two_levels(100.0));
        // From south to north.
        let jumps: Vec<u32> = (7..=19).chain([27]).collect();
        assert_eq!(areas.ids(), [&[1, 2], &jumps[..]].concat());

        let (platform, floor) = (areas.get(1), areas.get(2));
        assert_eq!(extent(platform), [0., -175., 175., 175.]);
        assert_eq!(extent(floor), [-175., -175., -25., 175.]);
        assert_eq!((platform.nw.z.round(), floor.nw.z.round()), (100., 0.));
        for area in [platform, floor] {
            assert_eq!((area.attributes, &area.incoming), (NavAttr::empty(), &NONE));
        }
        let to_jumps: Vec<u32> = (7..=19).rev().chain([27]).collect();
        assert_eq!(platform.connect, links([(Dir::West, &to_jumps)]));
        assert_eq!(sorted(&floor.connect), links([(Dir::East, &jumps)]));

        for (row, &id) in jumps.iter().enumerate() {
            let jump = areas.get(id);
            let north = 150. - 25. * row as f32;
            assert_eq!(extent(jump), [-25., north, 0., north + 25.]);
            assert_eq!((jump.nw.z.round(), jump.se.z.round()), (0., 100.));
            assert_eq!(jump.attributes, JUMP);
            let connect = links([
                (Dir::North, jumps.get(row + 1..row + 2).unwrap_or(&[])),
                (Dir::East, &[1]),
                (Dir::South, if row > 0 { &jumps[row - 1..row] } else { &[] }),
                (Dir::West, &[2]),
            ]);
            assert_eq!((&jump.connect, &jump.incoming), (&connect, &NONE));
        }
    }

    /// More than the sampler climbs, so the upper level is not even known.
    #[test]
    fn ledge_of_250_is_not_climbed() {
        let (_, areas) = run(two_levels(250.0));
        let [floor] = all(&areas)[..] else {
            panic!("one area");
        };
        assert_eq!(extent(floor), [-175., -175., -25., 175.]);
        assert_eq!(floor.nw.z.round(), 0.0);
        assert_eq!((&floor.connect, &floor.incoming), (&NONE, &NONE));
    }

    #[test]
    fn crouch_and_standing_areas_do_not_merge() {
        let (_, areas) = run(low_ceiling(60.0));
        let found: Vec<_> = all(&areas)
            .iter()
            .map(|a| (a.id, extent(a), a.attributes))
            .collect();
        let expected = [
            (1, [-175., -175., 0., 175.], NavAttr::empty()),
            (2, [0., -175., 175., 175.], NavAttr::CROUCH),
        ];
        assert_eq!(found, expected);
        assert_eq!(areas.get(1).connect, links([(Dir::East, &[2])]));
        assert_eq!(areas.get(2).connect, links([(Dir::West, &[1])]));
    }

    // Jumping down.

    /// `a` along `dir` and `b` across it.
    fn turned(dir: Dir, a: f32, b: f32, z: f32) -> Vec3 {
        match dir {
            Dir::North => vec3(b, -a, z),
            Dir::East => vec3(a, b, z),
            Dir::South => vec3(b, a, z),
            Dir::West => vec3(-a, b, z),
        }
    }

    fn turned_box(map: MapBuilder, dir: Dir, near: [f32; 3], far: [f32; 3]) -> MapBuilder {
        let [near, far] = [near, far].map(|[a, b, z]| turned(dir, a, b, z));
        map.solid_box(near.min(far), near.max(far))
    }

    /// A floor 200 square that ends in a drop toward `dir`, and another at z = 0
    /// that begins `gap` further on. There is nothing around or between them.
    /// The spawn is on the upper one.
    fn ledge(dir: Dir, drop: f32, gap: f32) -> MapBuilder {
        let map = turned_box(
            MapBuilder::new(),
            dir,
            [-200., -100., -16.],
            [0., 100., drop],
        );
        let map = turned_box(map, dir, [gap, -100., -16.], [gap + 200., 100., 0.]);
        let spawn = turned(dir, -100., 0., drop + 1.);
        let origin = format!("{} {} {}", spawn.x, spawn.y, spawn.z);
        map.entity(&[("classname", "info_player_start"), ("origin", &origin)])
    }

    /// `ledge` with nodes on both floors, even where no way leads down.
    fn built_ledge(dir: Dir, gap: f32) -> (World, NodeStore, AreaStore) {
        let opts = GenOptions::default();
        let world = load(ledge(dir, 250.0, gap)).1;
        let spots = [
            turned(dir, -100., 0., 251.),
            turned(dir, gap + 100., 0., 1.),
        ];
        let seeds = spots.map(|spot| {
            let (pos, normal) = find_ground_for_node(&world, &opts, spot).expect("ground");
            Seed { pos, normal }
        });
        let (nodes, areas) = sample(&world, seeds.to_vec(), &opts);
        (world, nodes, areas)
    }

    fn upper_and_lower(areas: &AreaStore) -> (&Area, &Area) {
        let [first, second] = all(areas)[..] else {
            panic!("two areas, not {:?}", areas.ids());
        };
        if first.nw.z > second.nw.z {
            (first, second)
        } else {
            (second, first)
        }
    }

    /// Checks that the upper floor leads to the lower one toward `dir`, or not
    /// at all, and that nothing leads up.
    fn assert_leads_down(areas: &AreaStore, dir: Dir, expected: bool, what: &str) {
        let (upper, lower) = upper_and_lower(areas);
        let (mut out, mut incoming) = (NONE, NONE);
        if expected {
            out[dir as usize].push(lower.id);
            incoming[dir.opposite() as usize].push(upper.id);
        }
        assert_eq!(upper.connect, out, "{what} {dir:?}");
        assert_eq!(lower.incoming, incoming, "{what} {dir:?}");
        assert_eq!((&upper.incoming, &lower.connect), (&NONE, &NONE), "{what}");
    }

    #[test]
    fn ledge_of_250_connects_down_only() {
        for dir in Dir::ALL {
            let (_, areas) = run(ledge(dir, 250.0, 0.0));
            assert_leads_down(&areas, dir, true, "ledge");
        }
    }

    /// The search begins half a player above the ledge and looks 400 down from
    /// there, so it finds nothing more than 364.5 below, although a drop of up
    /// to 400 would do. The sampler goes down the whole 400.
    #[test]
    fn a_ledge_is_jumped_down_from_up_to_364() {
        for dir in Dir::ALL {
            for (drop, expected) in [(364.0, true), (365.0, false), (399.0, false)] {
                let (_, areas) = run(ledge(dir, drop, 0.0));
                assert_leads_down(&areas, dir, expected, &format!("drop of {drop}"));
            }
        }
    }

    #[test]
    fn the_death_drop_option_limits_the_search() {
        let mut opts = GenOptions::default();
        opts.hull.death_drop = 300.0;
        for (drop, expected) in [(264.0, true), (265.0, false)] {
            let (_, areas) = run_with(ledge(Dir::East, drop, 0.0), &opts);
            assert_leads_down(&areas, Dir::East, expected, &format!("drop of {drop}"));
        }
    }

    #[test]
    fn without_jump_connections_ledges_are_not_linked() {
        let opts = GenOptions {
            jump_connections: false,
            ..GenOptions::default()
        };
        let (_, areas) = run_with(ledge(Dir::East, 250.0, 0.0), &opts);
        assert_leads_down(&areas, Dir::East, false, "off");
        // This does not affect what is walked.
        assert_eq!(
            all(&run_with(two_levels(18.0), &opts).1)
                .iter()
                .map(|a| a.connect.clone())
                .collect::<Vec<_>>(),
            all(&run(two_levels(18.0)).1)
                .iter()
                .map(|a| a.connect.clone())
                .collect::<Vec<_>>()
        );
    }

    /// The search ends 112.5 from the last node. To the south and east that
    /// node is not the area's own, and is looked at separately.
    #[test]
    fn a_gap_of_up_to_100_is_jumped() {
        for dir in Dir::ALL {
            for (gap, expected) in [(50.0, true), (100.0, true), (125.0, false)] {
                let (world, nodes, mut areas) = built_ledge(dir, gap);
                connect_generated_areas(&nodes, &mut areas, &world, &GenOptions::default());
                assert_leads_down(&areas, dir, expected, &format!("gap of {gap}"));
            }
        }
    }

    /// Changes the nodes on the edge of the upper floor before connecting.
    fn connect_edited(dir: Dir, gap: f32, edit: impl Fn(&mut NodeStore, NodeId, u32)) -> AreaStore {
        let (world, mut nodes, mut areas) = built_ledge(dir, gap);
        let upper = upper_and_lower(&areas).0.id;
        let on_edge = |id: &NodeId| {
            let pos = nodes.get(*id).pos;
            let along = turned(dir, 1., 0., 0.).dot(pos);
            pos.z > 200.0 && along == 0.0
        };
        let edge: Vec<NodeId> = nodes.iter_newest_first().filter(on_edge).collect();
        assert_eq!(edge.len(), 9);
        for id in edge {
            edit(&mut nodes, id, upper);
        }
        connect_generated_areas(&nodes, &mut areas, &world, &GenOptions::default());
        areas
    }

    fn block(nodes: &mut NodeStore, id: NodeId) {
        nodes.get_mut(id).blocked[Corner::NorthEast as usize] = true;
    }

    /// Puts a node past `id`, as if there were a way there.
    fn extend(nodes: &mut NodeStore, id: NodeId, dir: Dir) -> NodeId {
        let pos = moved(nodes.get(id).pos, dir, 25.0);
        let beyond = nodes.add(pos, Vec3::Z, None, false);
        nodes.get_mut(id).to[dir as usize] = Some(beyond);
        beyond
    }

    #[test]
    fn blocked_edge_nodes_stop_jumps_to_the_south_and_east_only() {
        for dir in Dir::ALL {
            let owned = matches!(dir, Dir::North | Dir::West);
            let areas = connect_edited(dir, 100.0, |nodes, id, _| block(nodes, id));
            assert_leads_down(&areas, dir, owned, "blocked");
            // Within reach of the row before the edge, which is not affected.
            let areas = connect_edited(dir, 50.0, |nodes, id, _| block(nodes, id));
            assert_leads_down(&areas, dir, true, "blocked and close");
        }
    }

    #[test]
    fn what_lies_past_the_south_and_east_edge_nodes_decides() {
        for dir in [Dir::South, Dir::East] {
            let connect =
                |edit: &dyn Fn(&mut NodeStore, NodeId, u32)| connect_edited(dir, 100.0, edit);
            let areas = connect(&|nodes, id, _| {
                extend(nodes, id, dir);
            });
            assert_leads_down(&areas, dir, true, "no area beyond");
            let areas = connect(&|nodes, id, _| {
                let beyond = extend(nodes, id, dir);
                block(nodes, beyond);
            });
            assert_leads_down(&areas, dir, false, "blocked beyond");
            let areas = connect(&|nodes, id, upper| {
                let beyond = extend(nodes, id, dir);
                nodes.get_mut(beyond).area = Some(upper);
            });
            assert_leads_down(&areas, dir, false, "area beyond");
            let areas = connect(&|nodes, id, upper| nodes.get_mut(id).area = Some(upper));
            assert_leads_down(&areas, dir, false, "area on the edge");
        }
    }

    /// A railing 40 high stops the search, which looks across from 35.5 up. To
    /// the west and north it begins past the railing, and finds the way over.
    #[test]
    fn a_railing_hides_the_drop_to_the_east() {
        let railing = |dir, height: f32| {
            let map = ledge(dir, 250.0, 0.0);
            let far = [10., 100., 250. + height];
            let (_, areas) = run(turned_box(map, dir, [5., -100., 0.], far));
            areas
        };
        assert_leads_down(&railing(Dir::East, 30.0), Dir::East, true, "low");
        assert_leads_down(&railing(Dir::East, 40.0), Dir::East, false, "high");
        assert_leads_down(&railing(Dir::West, 40.0), Dir::West, true, "high");
    }

    fn can_jump_down(map: MapBuilder, from: Vec3, to: Vec3) -> bool {
        is_jump_down(&load(map).1, &GenOptions::default(), from, to)
    }

    #[test]
    fn a_jump_down_is_more_than_64_and_less_than_400() {
        for (drop, expected) in [
            (-100.0, false),
            (0.0, false),
            (64.0, false),
            (64.5, true),
            (399.5, true),
            (400.0, false),
        ] {
            let (from, to) = (vec3(-100., 0., 1. + drop), vec3(-50., 0., 1.));
            assert_eq!(can_jump_down(flat_room(), from, to), expected, "{drop}");
        }
    }

    const FROM: Vec3 = vec3(-100., 0., 101.);
    const TO: Vec3 = vec3(-50., 0., 1.);

    /// `flat_room` with a wall between `FROM` and `TO`.
    fn wall_between(top: f32) -> MapBuilder {
        flat_room().solid_box(vec3(-80., -200., 0.), vec3(-70., 200., top))
    }

    /// It crosses half a unit below the highest point, which is 301 here.
    #[test]
    fn a_jump_down_can_first_go_up_200() {
        assert!(can_jump_down(wall_between(300.4), FROM, TO));
        assert!(!can_jump_down(wall_between(300.7), FROM, TO));
    }

    /// The box is 55 high, so it can rise by 10 here.
    #[test]
    fn a_ceiling_limits_how_far_a_jump_goes_up() {
        let map = |top| wall_between(top).solid_box(vec3(-120., -20., 166.), vec3(-81., 20., 170.));
        assert!(can_jump_down(map(110.0), FROM, TO));
        assert!(!can_jump_down(map(111.5), FROM, TO));
    }

    #[test]
    fn a_jump_may_land_up_to_20_above_its_goal() {
        let map = |top| flat_room().solid_box(vec3(-60., -20., 0.), vec3(-40., 20., top));
        assert!(can_jump_down(map(20.0), FROM, TO));
        assert!(!can_jump_down(map(22.0), FROM, TO));
    }

    #[test]
    fn doors_stop_a_jump_down() {
        let door = (
            vec3(-80., -200., 0.),
            vec3(-70., 200., 400.),
            CONTENTS_SOLID,
        );
        let map = flat_room().brush_entity(&[("classname", "func_door")], &[door]);
        assert!(!can_jump_down(map, FROM, TO));
    }

    // Marking.

    /// One area over the middle of `ramp_room(ground)`, or flat floor if that is
    /// 1, itself with this upward part of its normal.
    fn mark_over(ground: f32, normal_z: f32, opts: &GenOptions) -> NavAttr {
        let map = if ground < 1.0 {
            ramp_room(ground)
        } else {
            flat_room()
        };
        let ground_z = if ground < 1.0 {
            87.5 * (1.0 - ground * ground).sqrt() / ground
        } else {
            0.0
        };
        let rise = 25.0 * (1.0 - normal_z * normal_z).sqrt() / normal_z;
        let mut nodes = NodeStore::default();
        let corners = [(0., 0.), (25., 0.), (25., 1.), (0., 1.)].map(|(x, south)| {
            let z = ground_z + rise * (south - 0.5);
            let pos = vec3(x, 100. + 25. * south, z);
            nodes.add(pos, Vec3::Z, None, false)
        });
        let mut areas = AreaStore::default();
        let [nw, ne, se, sw] = corners.map(|node| nodes.get(node).pos);
        let id = areas.create(nw, ne, se, sw);
        areas.get_mut(id).corner_nodes = corners.map(Some);
        areas.get_mut(id).attributes = NavAttr::CROUCH;
        mark_jump_areas(&mut areas, &load(map).1, opts);
        let marked = areas.get(id).attributes;
        assert!(marked.contains(NavAttr::CROUCH));
        marked - NavAttr::CROUCH
    }

    const JUMP: NavAttr = NavAttr::JUMP.union(NavAttr::NO_MERGE);

    #[test]
    fn areas_steeper_than_the_slope_limit_are_jumps() {
        let opts = GenOptions::default();
        // Even if the ground is just as steep.
        assert_eq!(mark_over(0.69, 0.69, &opts), JUMP);
        assert_eq!(mark_over(0.71, 0.71, &opts), NavAttr::empty());
        let opts = GenOptions {
            slope_limit: 0.5,
            ..opts
        };
        assert_eq!(mark_over(0.69, 0.69, &opts), NavAttr::empty());
        assert_eq!(mark_over(0.49, 0.49, &opts), JUMP);
    }

    #[test]
    fn steep_areas_unlike_the_ground_are_jumps() {
        let opts = GenOptions::default();
        assert_eq!(mark_over(1.0, 0.79, &opts), JUMP);
        assert_eq!(mark_over(1.0, 0.81, &opts), NavAttr::empty());
        assert_eq!(mark_over(0.88, 0.77, &opts), JUMP);
        assert_eq!(mark_over(0.86, 0.77, &opts), NavAttr::empty());
        let opts = GenOptions {
            slope_tolerance: 0.2,
            ..opts
        };
        assert_eq!(mark_over(1.0, 0.85, &opts), NavAttr::empty());
        assert_eq!(mark_over(1.0, 0.79, &opts), JUMP);
        assert_eq!(mark_over(0.96, 0.77, &opts), NavAttr::empty());
        // The tolerance also decides which areas are compared.
        let opts = GenOptions {
            slope_tolerance: 0.15,
            ..opts
        };
        assert_eq!(mark_over(1.0, 0.82, &opts), JUMP);
    }

    /// Only one of the two halves of this area is steep.
    #[test]
    fn the_steeper_corner_counts() {
        let world = load(flat_room()).1;
        for raised in [Corner::NorthWest, Corner::SouthEast] {
            let mut areas = AreaStore::default();
            let mut nodes = NodeStore::default();
            let z = |corner| if corner == raised { 60.0 } else { 0.0 };
            let id = areas.create(
                vec3(0., 0., z(Corner::NorthWest)),
                vec3(25., 0., 0.),
                vec3(25., 25., z(Corner::SouthEast)),
                vec3(0., 25., 0.),
            );
            mark_jump_areas(&mut areas, &world, &GenOptions::default());
            assert_eq!(areas.get(id).attributes, NavAttr::empty(), "no nodes");
            let node = nodes.add(Vec3::ZERO, Vec3::Z, None, false);
            areas.get_mut(id).corner_nodes = [Some(node); 4];
            mark_jump_areas(&mut areas, &world, &GenOptions::default());
            assert_eq!(areas.get(id).attributes, JUMP);
        }
    }

    /// If the ground cannot be looked up from inside something solid, an area
    /// that is only fairly steep is left alone.
    #[test]
    fn unknown_ground_does_not_make_a_jump() {
        let step = |map: MapBuilder| {
            let mut areas = AreaStore::default();
            let id = areas.create(
                vec3(0., 0., 0.),
                vec3(25., 0., 20.),
                vec3(25., 25., 20.),
                vec3(0., 25., 0.),
            );
            let node = NodeStore::default().add(Vec3::ZERO, Vec3::Z, None, false);
            areas.get_mut(id).corner_nodes = [Some(node); 4];
            mark_jump_areas(&mut areas, &load(map).1, &GenOptions::default());
            areas.get(id).attributes
        };
        assert_eq!(step(flat_room()), JUMP);
        // Around the point 35.5 above the center, at z = 45.5.
        let map = flat_room().solid_box(vec3(0., 0., 40.), vec3(25., 25., 50.));
        assert_eq!(step(map), NavAttr::empty());
    }

    /// Only Left 4 Dead has a flag for these.
    #[test]
    fn player_clips_leave_no_mark() {
        let (low, high) = (vec3(-200., -200., 8.), vec3(200., 200., 64.));
        let map = flat_room().box_with(low, high, CONTENTS_PLAYERCLIP, 0);
        let (_, areas) = run(map);
        assert_eq!(areas.ids(), [1]);
        assert_eq!(areas.get(1).attributes, NavAttr::empty());
    }

    // Merging.

    impl Tiles {
        /// Merges, and gives the id and extent of what is left.
        fn merged(&mut self, area_max_size: i32) -> Vec<(u32, [usize; 4])> {
            let opts = GenOptions {
                area_max_size,
                ..GenOptions::default()
            };
            merge_generated_areas(&mut self.nodes, &mut self.areas, &opts, &mut || false).unwrap();
            assert_links_consistent(&self.areas);
            all(&self.areas)
                .into_iter()
                .map(|a| (a.id, extent(a).map(|v| (v / 25.0) as usize)))
                .collect()
        }
    }

    const MIDDLE: [usize; 4] = [1, 1, 2, 2];
    const NORTH: [usize; 4] = [1, 0, 2, 1];
    const EAST: [usize; 4] = [2, 1, 3, 2];
    const SOUTH: [usize; 4] = [1, 2, 2, 3];
    const WEST: [usize; 4] = [0, 1, 1, 2];

    #[test]
    fn an_area_grows_toward_each_side() {
        for (neighbour, grown) in [
            (NORTH, [1, 0, 2, 2]),
            (EAST, [1, 1, 3, 2]),
            (SOUTH, [1, 1, 2, 3]),
            (WEST, [0, 1, 2, 2]),
        ] {
            let mut tiles = Tiles::with(&[MIDDLE, neighbour]);
            assert_eq!(tiles.merged(50), [(1, grown)]);
            let merged = tiles.areas.get(1);
            assert_eq!((&merged.connect, &merged.incoming), (&NONE, &NONE));
            let [w, n, e, s] = grown;
            let corners = [(w, n), (e, n), (e, s), (w, s)].map(|(x, y)| Some(tiles.node(x, y)));
            assert_eq!(merged.corner_nodes, corners);
            let taken = tiles.node(neighbour[0], neighbour[1]);
            assert_eq!(tiles.nodes.get(taken).area, Some(1));
        }
    }

    /// With room for one more cell, the first side to be tried wins.
    #[test]
    fn sides_are_tried_north_south_west_east() {
        for (neighbours, winner) in [
            (vec![EAST, WEST, SOUTH, NORTH], [1, 0, 2, 2]),
            (vec![EAST, WEST, SOUTH], [1, 1, 2, 3]),
            (vec![EAST, WEST], [0, 1, 2, 2]),
        ] {
            let mut tiles = Tiles::new();
            tiles.add(MIDDLE);
            for &neighbour in &neighbours {
                tiles.add(neighbour);
            }
            let merged = tiles.merged(2);
            assert_eq!(merged[0], (1, winner));
            assert_eq!(merged.len(), neighbours.len());
        }
    }

    /// After every merge the scan starts again from the oldest area. Area 2
    /// takes in 3; then 1 fits on top of that. Had the scan gone on instead, or
    /// tried 2 again, 4 or 2 would have been next.
    #[test]
    fn the_scan_starts_over_after_a_merge() {
        let rows = [[0, 0, 2, 1], [0, 1, 1, 2], [1, 1, 2, 2], [0, 2, 2, 3]];
        let mut tiles = Tiles::with(&rows);
        assert_eq!(tiles.merged(2), [(1, [0, 0, 2, 2]), (4, [0, 2, 2, 3])]);
        // The upper part leads down to the last row, and back.
        let connect = |id| &tiles.areas.get(id).connect;
        assert_eq!(connect(1), &links([(Dir::South, &[4])]));
        assert_eq!(connect(4), &links([(Dir::North, &[1])]));
        // With more room it goes on until nothing is left to merge.
        assert_eq!(Tiles::with(&rows).merged(3), [(1, [0, 0, 2, 3])]);
    }

    #[test]
    fn older_areas_take_in_newer_ones() {
        let row = [[1, 0, 2, 1], [2, 0, 3, 1], [0, 0, 1, 1]];
        // Area 1 is in the middle and tries west before east.
        assert_eq!(
            Tiles::with(&row).merged(2),
            [(1, [0, 0, 2, 1]), (2, [2, 0, 3, 1])]
        );
        assert_eq!(Tiles::with(&row).merged(3), [(1, [0, 0, 3, 1])]);
    }

    #[test]
    fn merging_stops_at_the_maximum_size() {
        for (column, row) in [(NORTH, WEST), (SOUTH, EAST)] {
            for neighbour in [column, row] {
                let mut tiles = Tiles::with(&[MIDDLE, neighbour]);
                assert_eq!(tiles.merged(1), [(1, MIDDLE), (2, neighbour)]);
                assert_eq!(tiles.merged(2).len(), 1);
            }
        }
    }

    #[test]
    fn only_areas_with_a_whole_side_in_common_merge() {
        let mut tiles = Tiles::with(&[[0, 0, 2, 1], [0, 1, 1, 2], [2, 0, 3, 2]]);
        assert_eq!(tiles.merged(50).len(), 3);
        // Side by side, but not linked.
        let mut tiles = Tiles::with(&[MIDDLE, EAST]);
        tiles.areas.disconnect(1, 2);
        tiles.areas.disconnect(2, 1);
        assert_eq!(tiles.merged(50).len(), 2);
        // One link is enough. The area that has it takes in the other.
        tiles.areas.connect(2, 1, Dir::West);
        assert_eq!(tiles.merged(50), [(2, [1, 1, 3, 2])]);
    }

    #[test]
    fn only_areas_with_the_same_flags_merge() {
        let merge = |first: NavAttr, second: NavAttr| {
            let mut tiles = Tiles::with(&[MIDDLE, SOUTH]);
            tiles.areas.get_mut(1).attributes = first;
            tiles.areas.get_mut(2).attributes = second;
            let count = tiles.merged(50).len();
            assert_eq!(tiles.areas.get(1).attributes, first);
            count
        };
        let (none, crouch) = (NavAttr::empty(), NavAttr::CROUCH);
        assert_eq!(merge(crouch, crouch), 1);
        assert_eq!(merge(crouch, none), 2);
        assert_eq!(merge(none, crouch), 2);
        assert_eq!(merge(NavAttr::NO_MERGE, NavAttr::NO_MERGE), 2);
        assert_eq!(merge(none, JUMP), 2);
        assert_eq!(merge(JUMP, JUMP), 2);
    }

    #[test]
    fn areas_without_nodes_do_not_merge() {
        for without in [&[1][..], &[2], &[1, 2]] {
            let mut tiles = Tiles::with(&[MIDDLE, EAST]);
            for &id in without {
                tiles.areas.get_mut(id).corner_nodes = [None; 4];
            }
            assert_eq!(tiles.merged(50).len(), 2);
        }
    }

    /// Two cells in a row, the second rising by `rise` over its length.
    fn bent(west_first: bool, rise: f32) -> Tiles {
        let mut tiles = Tiles::new();
        for y in 1..=2 {
            let node = tiles.node(3, y);
            tiles.nodes.get_mut(node).pos.z = rise;
        }
        for tile in if west_first {
            [MIDDLE, EAST]
        } else {
            [EAST, MIDDLE]
        } {
            tiles.add(tile);
        }
        tiles
    }

    /// The normals of the two differ by 25 / sqrt(625 + rise * rise), which
    /// has to be over 0.99.
    #[test]
    fn only_areas_that_slope_alike_merge() {
        for west_first in [true, false] {
            assert_eq!(bent(west_first, 3.5).merged(50).len(), 1);
            assert_eq!(bent(west_first, 3.6).merged(50).len(), 2);
        }
        let mut tiles = bent(true, 3.5);
        tiles.merged(50);
        let merged = tiles.areas.get(1);
        assert_eq!((merged.nw.z, merged.sw_z), (0., 0.));
        assert_eq!((merged.ne_z, merged.se.z), (3.5, 3.5));
    }

    /// Displacements are allowed more, but only the area that does the taking
    /// is asked. The flat one is older and may not, so the other does.
    #[test]
    fn the_area_that_takes_in_the_other_decides_how_alike() {
        let mut tiles = bent(true, 10.0);
        let node = tiles.node(3, 1);
        tiles.nodes.get_mut(node).on_displacement = true;
        assert_eq!(tiles.merged(50), [(2, [1, 1, 3, 2])]);
    }

    #[test]
    fn merged_areas_respect_the_maximum_size() {
        let (low, high) = (vec3(-1300., -1300., -16.), vec3(1300., 1300., 0.));
        let map = MapBuilder::new()
            .solid_box(low, high)
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
        let (_, areas) = run(map);
        let sizes = |size: fn(&Area) -> f32| all(&areas).into_iter().map(size);
        assert_eq!(sizes(Area::size_x).fold(0.0, f32::max), 1250.0);
        assert_eq!(sizes(Area::size_y).fold(0.0, f32::max), 1250.0);
        let surface: f32 = all(&areas).iter().map(|a| a.size_x() * a.size_y()).sum();
        assert_eq!(surface, 2600.0 * 2600.0);
    }

    // The search for merges.

    /// The search as the engine does it, from the first area again after every
    /// merge. It defines the result that `merge_generated_areas` has to give.
    fn merge_generated_areas_reference(
        nodes: &mut NodeStore,
        areas: &mut AreaStore,
        opts: &GenOptions,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), Stopped> {
        while let Some((keep, absorb, side)) = find_merge(nodes, areas, opts) {
            if stop() {
                return Err(Stopped);
            }
            let far = areas.get(absorb).corner_nodes;
            let kept = areas.get_mut(keep);
            for corner in corners_on(side) {
                kept.corner_nodes[corner as usize] = far[corner as usize];
            }
            areas.finish_merge(keep, absorb, nodes);
        }
        Ok(())
    }

    /// The next area that can take in a neighbour, that neighbour, and the side it
    /// is on.
    fn find_merge(
        nodes: &NodeStore,
        areas: &AreaStore,
        opts: &GenOptions,
    ) -> Option<(u32, u32, Dir)> {
        for id in areas.ids() {
            let area = areas.get(id);
            for side in [Dir::North, Dir::South, Dir::West, Dir::East] {
                for &other in &area.connect[side as usize] {
                    if can_merge(area, areas.get(other), side, nodes, opts) {
                        return Some((id, other, side));
                    }
                }
            }
        }
        None
    }

    type Merge = fn(
        &mut NodeStore,
        &mut AreaStore,
        &GenOptions,
        &mut dyn FnMut() -> bool,
    ) -> Result<(), Stopped>;

    /// A map's areas as they are before merging.
    fn unmerged(bsp: &Bsp, world: &World, opts: &GenOptions) -> (NodeStore, AreaStore) {
        let seeds = find_seeds(world, &bsp.entities, opts).seeds;
        let (nodes, mut areas) = sample(world, seeds, opts);
        connect_generated_areas(&nodes, &mut areas, world, opts);
        mark_player_clip_areas(&mut areas, world, opts);
        mark_jump_areas(&mut areas, world, opts);
        (nodes, areas)
    }

    fn max_area_size(area_max_size: i32) -> GenOptions {
        GenOptions {
            area_max_size,
            ..GenOptions::default()
        }
    }

    /// Merges with both searches, up to `limit` times, and compares all there
    /// is to know about the areas and nodes. Returns the number of merges.
    fn assert_same_merges(
        (nodes, areas): &(NodeStore, AreaStore),
        opts: &GenOptions,
        limit: usize,
        what: &str,
    ) -> usize {
        let run = |merge: Merge| {
            let (mut nodes, mut areas) = (nodes.clone(), areas.clone());
            let mut asked = 0;
            let result = merge(&mut nodes, &mut areas, opts, &mut || {
                asked += 1;
                asked > limit
            });
            (nodes, areas, asked, result)
        };
        let (nodes, areas, asked, result) = run(merge_generated_areas);
        let (ref_nodes, ref_areas, ref_asked, ref_result) = run(merge_generated_areas_reference);

        assert_eq!(areas.ids(), ref_areas.ids(), "{what}");
        // Unlike ==, the debug output tells -0 from 0.
        for id in areas.ids() {
            let (area, ref_area) = (areas.get(id), ref_areas.get(id));
            assert_eq!(format!("{area:?}"), format!("{ref_area:?}"), "{what}");
        }
        // This has the grid too.
        assert!(format!("{areas:?}") == format!("{ref_areas:?}"), "{what}");
        for id in nodes.iter_newest_first() {
            let (node, ref_node) = (nodes.get(id), ref_nodes.get(id));
            let state = (node.area, node.covered);
            assert_eq!(state, (ref_node.area, ref_node.covered), "{what}: {id:?}");
        }
        assert_eq!((asked, result), (ref_asked, ref_result), "{what}");
        asked.min(limit)
    }

    /// Numbers that look random but are the same every time.
    struct Random(u64);

    impl Random {
        /// A number from 0 up to but not including `end`.
        fn below(&mut self, end: u32) -> u32 {
            let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = next.wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) % u64::from(end)) as u32
        }

        fn between(&mut self, low: i32, high: i32) -> f32 {
            (low + self.below((high - low + 1) as u32) as i32) as f32
        }

        fn pick(&mut self, choices: &[f32]) -> f32 {
            choices[self.below(choices.len() as u32) as usize]
        }
    }

    /// A floor with some of: bumps, pillars, platforms, low ceilings and
    /// corridors. Half of the maps are bumpy, which gives many small areas that
    /// are not quite coplanar.
    fn random_map(random: &mut Random) -> MapBuilder {
        const TOP: f32 = 200.0;

        let (width, length) = (random.between(150, 350), random.between(150, 350));
        let start = vec3(width / 2.0, length / 2.0, 80.0);
        let origin = format!("{} {} {}", start.x, start.y, start.z);
        let mut map = MapBuilder::new()
            .solid_box(vec3(0.0, 0.0, -16.0), vec3(width, length, 0.0))
            .entity(&[("classname", "info_player_start"), ("origin", &origin)]);

        if random.below(2) == 0 {
            let bump = random.pick(&[4.0, 8.0, 16.0, 25.0, 40.0, 60.0]);
            let heights: Vec<f32> = (0..9 * 9)
                .map(|_| 1.0 + bump * random.below(1000) as f32 / 1000.0)
                .collect();
            let corners = [(0.0, 0.0), (0.0, length), (width, length), (width, 0.0)];
            map = map.displacement(corners.map(|(x, y)| vec3(x, y, 0.0)), 3, &heights);
        }

        let mut boxes = Vec::new();
        let mut add = |random: &mut Random, sizes: [i32; 2], bottom: f32, top: f32| {
            let x = random.between(0, width as i32);
            let y = random.between(0, length as i32);
            let [size_x, size_y] = [(); 2].map(|()| random.between(sizes[0], sizes[1]));
            boxes.push((vec3(x, y, bottom), vec3(x + size_x, y + size_y, top)));
        };
        if random.below(2) == 0 {
            for _ in 0..=random.below(6) {
                add(random, [8, 50], 0.0, TOP);
            }
        }
        if random.below(2) == 0 {
            for _ in 0..=random.below(4) {
                let any = random.between(1, 120);
                let top = random.pick(&[18.0, 40.0, 100.0, any]);
                add(random, [40, 150], 0.0, top);
            }
        }
        if random.below(2) == 0 {
            for _ in 0..=random.below(3) {
                let bottom = random.between(50, 90);
                add(random, [40, 150], bottom, TOP);
            }
        }
        if random.below(3) == 0 {
            let spacing = random.between(50, 90);
            let (from, to) = (random.between(0, 50), length - random.between(0, 50));
            let mut x = random.between(20, 60);
            while x < width {
                boxes.push((vec3(x, from, 0.0), vec3(x + 8.0, to, TOP)));
                x += spacing;
            }
        }

        // Nothing may stand where the player starts.
        let room = vec3(20.0, 20.0, TOP);
        for (mins, maxs) in boxes {
            let clear = mins.cmpge(start + room).any() || maxs.cmple(start - room).any();
            if clear {
                map = map.solid_box(mins, maxs);
            }
        }
        map
    }

    /// Makes some links one-way, which they rarely are between areas that fit.
    fn remove_some_links(areas: &mut AreaStore, random: &mut Random) {
        for id in areas.ids() {
            let linked: Vec<u32> = areas.get(id).connect.iter().flatten().copied().collect();
            for other in linked {
                if random.below(10) == 0 {
                    areas.disconnect(id, other);
                }
            }
        }
    }

    #[test]
    fn fast_merge_matches_the_reference_on_random_meshes() {
        let mut random = Random(17);
        let (mut merges, mut large) = (0, 0);
        for number in 0..300 {
            let (bsp, world) = load(random_map(&mut random));
            let max_size = random.between(1, 50) as i32;
            // Starting from single cells leaves more to merge.
            let built_size = if random.below(2) == 0 { 1 } else { max_size };
            let mut start = unmerged(&bsp, &world, &max_area_size(built_size));
            if random.below(2) == 0 {
                remove_some_links(&mut start.1, &mut random);
            }
            let opts = max_area_size(max_size);
            let what = format!("map {number}");
            let all = assert_same_merges(&start, &opts, usize::MAX, &what);
            // The mesh has to be the same on the way there as well.
            let some = random.below(all as u32 + 1) as usize;
            let what = format!("map {number} after {some} of {all}");
            assert_same_merges(&start, &opts, some, &what);
            merges += all;
            large += usize::from(all >= 50);
        }
        // So that this does not quietly become a test of nothing.
        assert!(
            merges > 10_000 && large > 100,
            "{merges} merges, {large} large"
        );
    }

    /// Area 1 fits on 2 once that has taken in 3, but 2 does not lead back to 1.
    #[test]
    fn an_area_with_a_one_way_link_to_a_merged_one_is_checked_again() {
        let mut tiles = Tiles::with(&[[0, 0, 2, 1], [0, 1, 1, 2], [1, 1, 2, 2]]);
        tiles.areas.disconnect(2, 1);
        tiles.areas.disconnect(3, 1);
        assert_eq!(tiles.merged(50), [(1, [0, 0, 2, 2])]);
    }

    #[test]
    fn fast_merge_matches_the_reference_on_the_shared_maps() {
        let start = [("classname", "info_player_start"), ("origin", "0 0 1")];
        for (name, map) in [
            ("empty_room", empty_room().entity(&start)),
            ("flat_room", flat_room()),
            ("two_levels 18", two_levels(18.0)),
            ("two_levels 40", two_levels(40.0)),
            ("two_levels 100", two_levels(100.0)),
            ("ramp_room 0.9", ramp_room(0.9)),
            ("ramp_room 0.72", ramp_room(0.72)),
            ("low_ceiling 60", low_ceiling(60.0)),
            ("staircase", staircase(8, 8.0, 20.0)),
            ("fence 40", fence(40.0, 8.0)),
            ("fence 128", fence(128.0, 30.0)),
            ("platform_room", platform_room(100.0)),
            ("ladder_room", ladder_room(128.0)),
        ] {
            let (bsp, world) = load(map);
            for (built_with, merged_with) in [(50, 50), (1, 50), (1, 7), (3, 4)] {
                let start = unmerged(&bsp, &world, &max_area_size(built_with));
                let what = format!("{name}, {built_with} then {merged_with}");
                assert_same_merges(&start, &max_area_size(merged_with), usize::MAX, &what);
            }
        }
    }

    /// What is checked again after a merge is along the edge of the area that
    /// grew. So the checks per area can go up with the size that areas may have,
    /// but not with the number of areas. Starting over takes about 220 and 90
    /// per area here, and more in a larger room.
    #[test]
    fn merge_does_not_rescan_from_the_start() {
        let room = MapBuilder::new()
            .solid_box(vec3(-1000.0, -1000.0, -16.0), vec3(1000.0, 1000.0, 0.0))
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
        let (bsp, world) = load(room);
        let start = unmerged(&bsp, &world, &max_area_size(1));
        let count = start.1.ids().len();
        assert!(count > 6000, "{count} areas");
        for (max_size, checks_per_area) in [(10, 30), (50, 70)] {
            let (mut nodes, mut areas) = start.clone();
            let opts = max_area_size(max_size);
            MERGE_CHECKS.set(0);
            merge_generated_areas(&mut nodes, &mut areas, &opts, &mut || false).unwrap();
            let checks = MERGE_CHECKS.get();
            assert!(
                checks < checks_per_area * count,
                "{checks} checks for {count} areas of up to {max_size}"
            );
        }
    }
}
