//! Reshapes merged areas: cuts those below an overhang and those that are long
//! and thin, marks stairs, and replaces jump areas by links.

use glam::{vec3, Vec3};

use super::area::{Area, AreaStore};
use super::node::{snap_to_grid, NodeStore};
use super::options::GenOptions;
use super::{Stopped, GENERATION_STEP_SIZE};
use crate::collision::{Trace, TraceFilter, World, MASK_NPCSOLID};
use crate::nav::{Corner, Dir, NavAttr};

/// Cuts areas where another one that they are linked to hangs over them, so
/// that no two linked areas are above one another.
///
/// Everything is looked at again after each cut, as it may take more than one.
///
/// `stop` is asked before each time whether to give up, which leaves the rest
/// uncut.
pub fn split_areas_under_overhangs(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), Stopped> {
    loop {
        if stop() {
            return Err(Stopped);
        }
        if !split_first_overhang(nodes, areas, world, opts) {
            return Ok(());
        }
    }
}

/// Whether there was one to cut.
fn split_first_overhang(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
) -> bool {
    for id in areas.ids() {
        for dir in Dir::ALL {
            let mut index = 0;
            while let Some(&other) = areas.get(id).connect[dir as usize].get(index) {
                if split_overhang(nodes, areas, world, opts, id, other, dir) {
                    return true;
                }
                // If the link was removed without a cut, this passes over the
                // one that has taken its place. The engine does the same.
                index += 1;
            }
        }
    }
    false
}

/// Cuts the lower of two areas at the edge of the upper one, if they overlap.
/// `other` is on the `dir` side of `id`.
///
/// `false` if nothing was cut. The links between the two are gone even then, if
/// it was tried.
fn split_overhang(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
    id: u32,
    other: u32,
    dir: Dir,
) -> bool {
    /// Less than this in the shadow of the upper area is not worth a cut. It is
    /// 0.3 steps; working that out in `f32` would give a little more.
    const MIN_SHADOW: f32 = 7.5;

    if !areas.get(id).overlaps_xy(areas.get(other)) {
        return false;
    }
    let (low, high) = areas.get(id).z_range();
    let (other_low, other_high) = areas.get(other).z_range();
    let room = opts.hull.crouch_height;
    if low <= other_high + room && other_low <= high + room {
        return false;
    }
    // `down` leads from the upper to the lower one.
    let (above, below, down) = if other_low < low {
        (id, other, dir)
    } else {
        (other, id, dir.opposite())
    };

    let (upper, lower) = (areas.get(above), areas.get(below));
    let cut_along_x = matches!(down, Dir::North | Dir::South);
    let [upper_start, upper_end, lower_start, lower_end] = if cut_along_x {
        [upper.nw.y, upper.se.y, lower.nw.y, lower.se.y]
    } else {
        [upper.nw.x, upper.se.x, lower.nw.x, lower.se.x]
    };
    let (mut edge, shadow) = if upper_end < lower_end {
        (upper_end, upper_end - lower_start)
    } else {
        (upper_start, lower_end - upper_start)
    };
    let toward_start = matches!(down, Dir::North | Dir::West);
    if shadow < GENERATION_STEP_SIZE {
        if shadow < MIN_SHADOW || lower_end - lower_start <= GENERATION_STEP_SIZE * 2.0 {
            return false;
        }
        // Not a strip thinner than a step, so cut further out.
        let missing = GENERATION_STEP_SIZE - shadow;
        edge += if toward_start { -missing } else { missing };
    }

    // So that the halves do not inherit them.
    if areas.is_connected(below, above, Some(down.opposite())) {
        areas.disconnect(below, above);
    }
    let leads_down = areas.is_connected(above, below, Some(down));
    if leads_down {
        areas.disconnect(above, below);
    }
    let Some((first, second)) = areas.split(below, cut_along_x, edge, nodes, world, opts) else {
        return false;
    };
    // There is no new link from below to above. The engine tries to add it, but
    // to the area that the cut has just deleted, so no area ever gets it.
    if leads_down {
        areas.connect(above, if toward_start { first } else { second }, down);
    }
    true
}

/// Cuts areas that are more than three times as long as wide into pieces that
/// are not.
pub fn square_up_areas(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
) {
    let mut ids = areas.ids();
    let mut index = 0;
    while let Some(&id) = ids.get(index) {
        index += 1;
        let area = areas.get(id);
        let cut_along_x = area.size_x() <= area.size_y();
        let first_new = areas.next_id();
        if area.has_nodes() && halve(nodes, areas, world, opts, id, cut_along_x) {
            // The engine takes the area out of its list, so the next one moves
            // to its place and is passed over. The new areas are at the end.
            index += 1;
            ids.extend(areas.ids_from(first_new));
        }
    }
}

/// Cuts an area in half, and the halves too, until they are roughly square.
/// `false` if it is already, or too small.
fn halve(
    nodes: &mut NodeStore,
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
    id: u32,
    cut_along_x: bool,
) -> bool {
    const TOO_CLOSE: f32 = 0.1;

    let area = areas.get(id);
    if is_roughly_square(area) {
        return false;
    }
    let (start, end) = if cut_along_x {
        (area.nw.y, area.se.y)
    } else {
        (area.nw.x, area.se.x)
    };
    let edge = snap_to_grid((end - start) / 2.0 + start);
    if (edge - start).abs() < TOO_CLOSE || (edge - end).abs() < TOO_CLOSE {
        return false;
    }
    let Some((first, second)) = areas.split(id, cut_along_x, edge, nodes, world, opts) else {
        return false;
    };
    halve(nodes, areas, world, opts, first, cut_along_x);
    halve(nodes, areas, world, opts, second, cut_along_x);
    true
}

fn is_roughly_square(area: &Area) -> bool {
    const MAX_ASPECT: f32 = 3.01;
    let aspect = area.size_x() / area.size_y();
    (1.0 / MAX_ASPECT..=MAX_ASPECT).contains(&aspect)
}

/// Marks the areas that are over stairs, and takes the mark from all others.
///
/// As in the engine, stairs lose all their other flags.
pub fn mark_stair_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions) {
    for id in areas.ids() {
        let is_stairs = is_over_stairs(areas.get(id), world, opts);
        let attributes = &mut areas.get_mut(id).attributes;
        if is_stairs {
            *attributes = NavAttr::STAIRS;
        } else {
            *attributes -= NavAttr::STAIRS;
        }
    }
}

/// Follows the ground near each edge and through the middle, both ways.
fn is_over_stairs(area: &Area, world: &World, opts: &GenOptions) -> bool {
    /// How far the lines stay inside the area.
    const INSET: f32 = 5.0;
    /// How alike the slopes at opposite corners have to be.
    const MIN_ALIKE: f32 = 0.95;

    if area.size_x() <= GENERATION_STEP_SIZE && area.size_y() <= GENERATION_STEP_SIZE {
        return false;
    }
    if area.normal(false).dot(area.normal(true)) < MIN_ALIKE {
        return false;
    }

    let [nw, ne, se, sw] = [
        Corner::NorthWest,
        Corner::NorthEast,
        Corner::SouthEast,
        Corner::SouthWest,
    ]
    .map(|corner| area.corner(corner));
    let inward = |x: f32, y: f32| vec3(x * INSET, y * INSET, 0.0);
    let lines = [
        (nw + inward(1., 1.), ne + inward(-1., 1.)),
        (sw + inward(1., -1.), se + inward(-1., -1.)),
        (nw + inward(1., 1.), sw + inward(1., -1.)),
        (ne + inward(-1., 1.), se + inward(-1., -1.)),
        (
            (nw + ne) / 2.0 + inward(0., 1.),
            (sw + se) / 2.0 + inward(0., -1.),
        ),
        (
            (ne + se) / 2.0 + inward(-1., 0.),
            (nw + sw) / 2.0 + inward(1., 0.),
        ),
    ];
    let mut has_steps = false;
    for (start, end) in lines {
        match find_steps(world, opts, start, end) {
            Some(found) => has_steps |= found,
            None => return false,
        }
    }
    has_steps
}

/// Whether there are steps along a line. `None` if it cannot be on stairs, as
/// the ground is sloped, is a displacement, or changes height too much at once.
fn find_steps(world: &World, opts: &GenOptions, start: Vec3, end: Vec3) -> Option<bool> {
    const INCREMENT: f32 = 5.0;
    const MIN_NORMAL_Z: f32 = 0.97;
    /// Half the size of the box along the line.
    const REACH: f32 = 8.0;
    /// How far above and below the line ground is looked for: the height of a
    /// crouching player in Half-Life 2, which GMod's players share. It is not
    /// the crouch height that generation uses elsewhere.
    const DUCK_HEIGHT: f32 = 36.0;

    let step_height = opts.hull.step_height;
    if (start.z - end.z).abs() <= step_height {
        return Some(false);
    }
    // What a walkable slope can rise by between two points is not a step.
    let min_step = rise_of_slope(INCREMENT, opts.slope_limit);
    let half_width = INCREMENT / 2.0;
    let (half_x, half_y) = if (start.x - end.x).abs() > (start.y - end.y).abs() {
        (REACH, half_width)
    } else {
        (half_width, REACH)
    };
    let offset = vec3(0.0, 0.0, DUCK_HEIGHT);
    let ground_at = |pos: Vec3| -> Option<Trace> {
        let mins = vec3(-half_x, -half_y, 0.0);
        let maxs = vec3(half_x, half_y, 1.0);
        let filter = TraceFilter::None;
        let down = world.trace_hull(
            pos + offset,
            pos - offset,
            mins,
            maxs,
            MASK_NPCSOLID,
            filter,
        );
        (!down.start_solid && !down.on_displacement).then_some(down)
    };

    let mut found = false;
    let mut previous = ground_at(start)?.endpos.z;
    let increment = INCREMENT / start.truncate().distance(end.truncate());
    let mut t = 0.0;
    while t <= 1.0 {
        let ground = ground_at(start + t * (end - start))?;
        let height = ground.endpos.z;
        let off_start = t == 0.0 && (height - start.z).abs() > step_height;
        let off_end = t == 1.0 && (height - end.z).abs() > step_height;
        let change = (height - previous).abs();
        if off_start || off_end || ground.normal.z < MIN_NORMAL_Z || change > step_height {
            return None;
        }
        found |= change >= min_step;
        previous = height;
        t += increment;
    }
    Some(found)
}

/// How far the ground of a slope rises over `run`. `normal_z` is the upward part
/// of its normal.
///
/// This is `run * tan(acos(normal_z))`, but `acos` and `tan` can differ between
/// platforms. These operations are rounded exactly on all of them.
fn rise_of_slope(run: f32, normal_z: f32) -> f32 {
    let z = f64::from(normal_z);
    (f64::from(run) * (1.0 - z * z).sqrt() / z) as f32
}

/// Links the areas on opposite sides of each jump area, and then removes the
/// jump areas.
///
/// `opts.jump_connections` turns off the first and `opts.fixup_jump_areas` the
/// second. In the engine, a function that adds links around an area belongs to
/// this step as well, but it is only used when adding to a mesh.
pub fn stitch_and_remove_jump_areas(areas: &mut AreaStore, _world: &World, opts: &GenOptions) {
    let mut jumps = areas.ids();
    jumps.retain(|&id| is_jump(areas.get(id)));
    if opts.jump_connections {
        for &jump in &jumps {
            link_across(areas, opts, jump);
        }
    }
    if opts.fixup_jump_areas {
        for jump in jumps {
            areas.remove(jump);
        }
    }
}

fn is_jump(area: &Area) -> bool {
    area.attributes.contains(NavAttr::JUMP)
}

/// Links areas that lead into a jump area to those on its opposite side that it
/// leads to. Two jump areas in a row are not bridged.
///
/// If a jump area leads into this one, the engine goes on to what leads into
/// that. It only accepts areas that lead into this one themselves, though, and
/// those are looked at anyway.
fn link_across(areas: &mut AreaStore, opts: &GenOptions, jump: u32) {
    for side in Dir::ALL {
        let ahead = side.opposite();
        let area = areas.get(jump);
        let near = area.incoming[side as usize]
            .iter()
            .chain(&area.connect[side as usize]);
        let sources: Vec<u32> = near
            .copied()
            .filter(|&id| !is_jump(areas.get(id)) && areas.is_connected(id, jump, Some(ahead)))
            .collect();
        let mut targets = area.connect[ahead as usize].clone();
        targets.retain(|&id| !is_jump(areas.get(id)));
        for &source in &sources {
            for &target in &targets {
                if can_bridge(areas, opts, source, target, ahead) {
                    areas.connect(source, target, ahead);
                }
            }
        }
    }
}

/// Whether two areas face each other closely enough to be linked. How far one
/// is above the other only matters if the way begins on stairs.
fn can_bridge(areas: &AreaStore, opts: &GenOptions, source: u32, target: u32, dir: Dir) -> bool {
    const MAX_DISTANCE: f32 = GENERATION_STEP_SIZE * 3.0;

    let (center, half_width) = areas.compute_portal(source, target, dir);
    if half_width <= 0.0 {
        return false;
    }
    let from = areas.closest_point_on(source, center);
    let to = areas.closest_point_on(target, center);
    let on_stairs = areas.get(source).attributes.contains(NavAttr::STAIRS);
    let goes_up_from_stairs = on_stairs && from.z + opts.hull.step_height < to.z;
    let distance_sq = (from - to).truncate().length_squared();
    !goes_up_from_stairs && distance_sq < MAX_DISTANCE * MAX_DISTANCE
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::{CONTENTS_MONSTERCLIP, CONTENTS_PLAYERCLIP, CONTENTS_SOLID};
    use crate::gen::test_support::{
        all, assert_links_consistent, assert_same_mesh, extent, links, load, max_area_size,
        random_map, reaches, refined, refined_with, shared_maps, Generated, Random, Tiles, NONE,
    };
    use crate::gen::HullOptions;
    use crate::testmaps::{flat_room, low_ceiling, ramp_room, staircase, two_levels};

    const JUMP: NavAttr = NavAttr::JUMP.union(NavAttr::NO_MERGE);

    fn extents(areas: &AreaStore) -> Vec<(u32, [f32; 4])> {
        all(areas).iter().map(|a| (a.id, extent(a))).collect()
    }

    fn level(s: &mut AreaStore, [x0, y0, x1, y1]: [f32; 4], z: f32) -> u32 {
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        let [nw, ne, se, sw] = corners.map(|(x, y)| vec3(x, y, z));
        s.create(nw, ne, se, sw)
    }

    // Whole maps.

    #[test]
    fn flat_room_is_unchanged_by_refinement() {
        let areas = refined(flat_room());
        assert_eq!(extents(&areas), [(1, [-175., -175., 175., 175.])]);
        let room = areas.get(1);
        assert_eq!(room.attributes, NavAttr::empty());
        assert_eq!((&room.connect, &room.incoming), (&NONE, &NONE));
    }

    /// The jump areas between the levels are replaced by links both ways,
    /// however high the ledge: going up is not checked against how high anyone
    /// can jump.
    #[test]
    fn levels_joined_by_jump_areas_end_up_linked_both_ways() {
        for step in [40.0, 100.0] {
            let areas = refined(two_levels(step));
            let expected = [
                (1, [0., -175., 175., 175.]),
                (2, [-175., -175., -25., 175.]),
            ];
            assert_eq!(extents(&areas), expected, "{step}");
            let (upper, lower) = (areas.get(1), areas.get(2));
            assert_eq!((upper.nw.z.round(), lower.nw.z.round()), (step, 0.));
            assert_eq!(upper.connect, links([(Dir::West, &[2])]));
            assert_eq!(lower.connect, links([(Dir::East, &[1])]));
            for area in [upper, lower] {
                assert_eq!((area.attributes, &area.incoming), (NavAttr::empty(), &NONE));
            }
        }
    }

    /// The jump areas are still used to link the levels, but as there is also
    /// the way through them, the last step takes the direct links away again.
    #[test]
    fn jump_areas_stay_when_fixup_is_off() {
        let opts = GenOptions {
            fixup_jump_areas: false,
            ..GenOptions::default()
        };
        let describe = |areas: &AreaStore| {
            let jumps = all(areas).into_iter().filter(|a| a.attributes == JUMP);
            jumps
                .map(|a| (a.id, extent(a), a.attributes, a.connect.clone()))
                .collect::<Vec<_>>()
        };
        let mut made = Generated::merged(two_levels(40.0), &[], &opts);
        let before = describe(&made.areas);
        assert_eq!(before.len(), 14);
        stitch_and_remove_jump_areas(&mut made.areas, &made.world, &opts);
        assert!(made.areas.is_connected(1, 2, Some(Dir::West)));
        let after = refined_with(two_levels(40.0), &[], &opts);
        assert_eq!(describe(&after), before);
        assert!(!after.is_connected(1, 2, None) && !after.is_connected(2, 1, None));
    }

    #[test]
    fn without_jump_connections_the_levels_are_separate() {
        let opts = GenOptions {
            jump_connections: false,
            ..GenOptions::default()
        };
        let areas = refined_with(two_levels(40.0), &[], &opts);
        assert_eq!(areas.ids(), [1, 2]);
        assert!(all(&areas).iter().all(|a| a.connect == NONE));
    }

    /// The samples are at heights 0, 8, 24, 40, 56 and 64 from y = 0 to 125.
    /// Merging leaves, oldest first, the floor, the landing, the last rise, the
    /// first rise and the steep part. Cutting up the landing makes the last rise
    /// be skipped, and cutting up the first rise the steep part.
    #[test]
    fn staircase_is_cut_up_and_marked() {
        let areas = refined(staircase(8, 8.0, 12.0));
        let found: Vec<_> = all(&areas)
            .iter()
            .map(|a| {
                let heights = [a.nw.z.round(), a.se.z.round()];
                (extent(a), heights, a.attributes)
            })
            .collect();
        let row = |[north, south]: [f32; 2], heights, cuts: &[f32], attributes| {
            cuts.windows(2)
                .map(|x| ([x[0], north, x[1], south], heights, attributes))
                .collect::<Vec<_>>()
        };
        let none = NavAttr::empty();
        let whole = [-175., 175.];
        let mut expected = [
            row([-175., 0.], [0., 0.], &whole, none),
            row([100., 125.], [56., 64.], &whole, none),
            row([25., 100.], [8., 56.], &whole, NavAttr::STAIRS),
            row(
                [125., 175.],
                [64., 64.],
                &[-175., -100., 0., 100., 175.],
                none,
            ),
            row(
                [0., 25.],
                [0., 8.],
                &[-175., -100., -50., 0., 50., 100., 175.],
                none,
            ),
        ]
        .concat();
        // The order of the pieces of a cut area is that of `square_up_areas`.
        let key = |a: &([f32; 4], [f32; 2], NavAttr)| (a.0[1] as i32, a.0[0] as i32);
        assert_eq!(found[..3], expected[..3]);
        let mut found = found;
        found.sort_by_key(key);
        expected.sort_by_key(key);
        assert_eq!(found, expected);
    }

    #[test]
    fn staircase_connects_bottom_to_top_both_ways() {
        let areas = refined(staircase(8, 8.0, 12.0));
        let at = |x: f32, y: f32| {
            let found = all(&areas).into_iter().find(|a| a.contains_xy(x, y));
            found.expect("an area").id
        };
        let (floor, landing) = (at(-100., -100.), at(-150., 150.));
        assert!(reaches(&areas, floor, landing) && reaches(&areas, landing, floor));
        for area in all(&areas) {
            assert_eq!(area.incoming, NONE);
        }
    }

    // Overhangs.

    /// The floor under the slab is the same area as the rest, and nothing leads
    /// onto the slab, so there is no overhang to speak of.
    #[test]
    fn a_ceiling_does_not_split_the_floor() {
        let areas = refined(low_ceiling(100.0));
        assert_eq!(extents(&areas), [(1, [-175., -175., 175., 175.])]);
    }

    /// With the spawn on top of the slab. From there it is possible to jump
    /// down to the west.
    #[test]
    fn area_under_an_overhang_is_split_at_its_edge() {
        let areas = refined_with(
            low_ceiling(100.0),
            &[vec3(100., 0., 117.)],
            &GenOptions::default(),
        );
        let [slab, open, under] = all(&areas)[..] else {
            panic!("three areas, not {:?}", extents(&areas));
        };
        assert_eq!(slab.nw.z.round(), 116.0);
        assert_eq!(extent(slab), [0., -175., 175., 175.]);
        assert_eq!(extent(open), [-175., -175., 0., 175.]);
        assert_eq!(extent(under), [0., -175., 175., 175.]);
        assert_eq!(slab.connect, links([(Dir::West, &[open.id])]));
        assert_eq!(open.connect, links([(Dir::East, &[under.id])]));
        assert_eq!(open.incoming, links([(Dir::East, &[slab.id])]));
        assert_eq!(under.connect, links([(Dir::West, &[open.id])]));
        assert_eq!(under.incoming, NONE);
    }

    const BELOW: [f32; 4] = [0., 0., 200., 200.];

    /// Area 1 at z = 0, and area 2 at `z` which is linked to it. `down` is the
    /// side of 2 that leads to 1.
    fn overhang(below: [f32; 4], above: [f32; 4], z: f32, down: Dir) -> AreaStore {
        let mut s = AreaStore::default();
        level(&mut s, below, 0.);
        level(&mut s, above, z);
        s.connect(2, 1, down);
        s.connect(1, 2, down.opposite());
        s
    }

    fn split_overhangs(s: &mut AreaStore) {
        let world = load(flat_room()).1;
        let opts = GenOptions::default();
        split_areas_under_overhangs(&mut NodeStore::default(), s, &world, &opts, &mut || false)
            .unwrap();
        assert_links_consistent(s);
    }

    /// The upper area is linked to the part that it is not over. The way from
    /// that part back up is lost, as the engine gives it to the area it has
    /// just deleted.
    #[test]
    fn the_lower_area_is_split_at_the_edge_of_the_upper_one() {
        for (down, above, cut, open) in [
            (Dir::West, [120., 0., 300., 200.], [120., 200.], 3),
            (Dir::East, [-100., 0., 80., 200.], [80., 200.], 4),
            (Dir::North, [0., 120., 200., 300.], [200., 120.], 3),
            (Dir::South, [0., -100., 200., 80.], [200., 80.], 4),
        ] {
            let mut s = overhang(BELOW, above, 100., down);
            split_overhangs(&mut s);
            assert_eq!(s.ids(), [2, 3, 4], "{down:?}");
            assert_eq!(extent(s.get(3)), [0., 0., cut[0], cut[1]], "{down:?}");
            assert_eq!(s.get(2).connect, links([(down, &[open])]), "{down:?}");
            assert_eq!(s.get(2).incoming, NONE, "{down:?}");
            let mut incoming = NONE;
            incoming[down.opposite() as usize].push(2);
            assert_eq!(s.get(open).incoming, incoming, "{down:?}");
            assert_eq!(s.get(7 - open).incoming, NONE, "{down:?}");
        }
    }

    /// It does not matter which of the two is older.
    #[test]
    fn the_upper_area_may_come_first() {
        let mut s = AreaStore::default();
        level(&mut s, [120., 0., 300., 200.], 100.);
        level(&mut s, BELOW, 0.);
        s.connect(1, 2, Dir::West);
        split_overhangs(&mut s);
        assert_eq!(s.ids(), [1, 3, 4]);
        assert_eq!(s.get(1).connect, links([(Dir::West, &[3])]));
    }

    /// A link that only leads up is lost.
    #[test]
    fn a_link_that_only_leads_up_is_lost() {
        let mut s = overhang(BELOW, [120., 0., 300., 200.], 100., Dir::West);
        s.disconnect(2, 1);
        split_overhangs(&mut s);
        assert_eq!(s.ids(), [2, 3, 4]);
        assert_eq!((&s.get(2).connect, &s.get(2).incoming), (&NONE, &NONE));
        assert_eq!(s.get(3).connect, links([(Dir::East, &[4])]));
    }

    #[test]
    fn small_overlaps_are_widened_or_left_alone() {
        // How wide the part in the shadow is, how wide the lower area is, and
        // where it is split, from the far side.
        for (shadow, width, cut) in [
            (30.0, 200.0, Some(30.0)),
            (25.0, 50.0, Some(25.0)),
            (24.0, 200.0, Some(25.0)),
            (7.5, 200.0, Some(25.0)),
            (7.4, 200.0, None),
            (24.0, 51.0, Some(25.0)),
            (24.0, 50.0, None),
        ] {
            let what = format!("{shadow} of {width}");
            let across = |low: f32, high: f32| [low, 0., high, 200.];
            let down_the = |low: f32, high: f32| [0., low, 200., high];
            let (high, low) = (width - shadow, shadow);
            for (down, below, above, edge) in [
                (Dir::West, across(0., width), across(high, 400.), 2),
                (Dir::East, across(0., width), across(-100., low), 2),
                (Dir::North, down_the(0., width), down_the(high, 400.), 3),
                (Dir::South, down_the(0., width), down_the(-100., low), 3),
            ] {
                let mut s = overhang(below, above, 100., down);
                split_overhangs(&mut s);
                let Some(cut) = cut else {
                    assert_eq!(s.ids(), [1, 2], "{what} {down:?}");
                    assert_eq!(s.get(2).connect, links([(down, &[1])]));
                    assert_eq!(s.get(1).connect, links([(down.opposite(), &[2])]));
                    continue;
                };
                assert_eq!(s.ids(), [2, 3, 4], "{what} {down:?}");
                let expected = if matches!(down, Dir::West | Dir::North) {
                    width - cut
                } else {
                    cut
                };
                assert_eq!(extent(s.get(3))[edge], expected, "{what} {down:?}");
            }
        }
    }

    #[test]
    fn overlaps_without_room_to_crouch_are_left_alone() {
        for (z, split) in [(55.0, false), (55.5, true)] {
            let mut s = overhang(BELOW, [120., 0., 300., 200.], z, Dir::West);
            split_overhangs(&mut s);
            assert_eq!(s.ids().len(), if split { 3 } else { 2 }, "{z}");
        }
        // The highest corner of the lower one counts.
        for (z, split) in [(90.0, false), (96.0, true)] {
            let mut s = overhang(BELOW, [120., 0., 300., 200.], z, Dir::West);
            s.get_mut(1).sw_z = 40.0;
            split_overhangs(&mut s);
            assert_eq!(s.ids().len(), if split { 3 } else { 2 }, "{z}");
        }
        // Side by side, at any height.
        let mut s = overhang(BELOW, [200., 0., 300., 200.], 100., Dir::West);
        split_overhangs(&mut s);
        assert_eq!(s.ids(), [1, 2]);
    }

    /// If the whole lower area is covered there is nowhere to cut it, but the
    /// links are removed already. Going on, the engine misses the link that has
    /// moved up in the list.
    #[test]
    fn an_area_that_is_covered_loses_the_link() {
        let mut s = overhang(BELOW, [-50., 0., 250., 200.], 100., Dir::West);
        level(&mut s, [120., 0., 300., 200.], 200.);
        s.connect(1, 3, Dir::East);
        assert_eq!(s.get(1).connect, links([(Dir::East, &[2, 3])]));
        split_overhangs(&mut s);
        assert_eq!(s.ids(), [1, 2, 3]);
        assert_eq!(s.get(1).connect, links([(Dir::East, &[3])]));
        assert_eq!((&s.get(2).connect, &s.get(2).incoming), (&NONE, &NONE));
        // Another run finds it.
        split_overhangs(&mut s);
        assert_eq!(s.ids(), [2, 3, 4, 5]);
    }

    /// Everything is looked at again after a split.
    #[test]
    fn an_area_can_be_split_more_than_once() {
        let mut s = overhang(BELOW, [120., 0., 300., 200.], 100., Dir::West);
        level(&mut s, [0., -100., 200., 80.], 100.);
        s.connect(3, 1, Dir::South);
        s.connect(1, 3, Dir::North);
        split_overhangs(&mut s);
        assert!(all(&s).iter().all(|a| {
            let linked = a.connect.iter().flatten();
            linked.copied().all(|b| !a.overlaps_xy(s.get(b)))
        }));
        // Cut at y = 80, then both halves at x = 120.
        assert_eq!(s.ids(), [2, 3, 6, 7, 8, 9]);
    }

    // Squaring.

    fn squared(mut tiles: Tiles) -> Vec<(u32, [usize; 4])> {
        let world = load(flat_room()).1;
        let opts = GenOptions::default();
        square_up_areas(&mut tiles.nodes, &mut tiles.areas, &world, &opts);
        assert_links_consistent(&tiles.areas);
        all(&tiles.areas)
            .iter()
            .map(|a| (a.id, extent(a).map(|v| (v / 25.0) as usize)))
            .collect()
    }

    /// The same, taking the list from the store again after every cut. It defines
    /// the result that `square_up_areas` has to give.
    fn square_up_areas_reference(
        nodes: &mut NodeStore,
        areas: &mut AreaStore,
        world: &World,
        opts: &GenOptions,
    ) {
        let mut ids = areas.ids();
        let mut index = 0;
        while let Some(&id) = ids.get(index) {
            index += 1;
            let area = areas.get(id);
            let cut_along_x = area.size_x() <= area.size_y();
            if area.has_nodes() && halve(nodes, areas, world, opts, id, cut_along_x) {
                ids = areas.ids();
            }
        }
    }

    /// Squares up with both, and returns the number of cuts.
    fn assert_same_squares(made: &Generated, opts: &GenOptions, what: &str) -> usize {
        let run = |square: fn(&mut NodeStore, &mut AreaStore, &World, &GenOptions)| {
            let (mut nodes, mut areas) = (made.nodes.clone(), made.areas.clone());
            square(&mut nodes, &mut areas, &made.world, opts);
            (nodes, areas)
        };
        let (nodes, areas) = run(square_up_areas);
        let (ref_nodes, ref_areas) = run(square_up_areas_reference);
        assert_same_mesh((&nodes, &areas), (&ref_nodes, &ref_areas), what);
        (areas.next_id() - made.areas.next_id()) as usize / 2
    }

    /// The areas of a map as they are before squaring.
    fn unsquared(map: MapBuilder, opts: &GenOptions) -> Generated {
        let mut made = Generated::merged(map, &[], opts);
        split_areas_under_overhangs(
            &mut made.nodes,
            &mut made.areas,
            &made.world,
            opts,
            &mut || false,
        )
        .unwrap();
        made
    }

    #[test]
    fn squaring_matches_the_reference_on_the_shared_maps() {
        for size in [50, 7] {
            let opts = max_area_size(size);
            for (name, map) in shared_maps() {
                assert_same_squares(&unsquared(map, &opts), &opts, name);
            }
        }
    }

    #[test]
    fn squaring_matches_the_reference_on_random_meshes() {
        let mut random = Random(3);
        let (mut cuts, mut many) = (0, 0);
        for number in 0..200 {
            let map = random_map(&mut random);
            let opts = max_area_size(random.between(4, 50) as i32);
            let made = unsquared(map, &opts);
            let made_cuts = assert_same_squares(&made, &opts, &format!("map {number}"));
            cuts += made_cuts;
            many += usize::from(made_cuts >= 5);
        }
        // So that this does not quietly become a test of nothing.
        assert!(cuts > 300 && many > 20, "{cuts} cuts, {many} with many");
    }

    /// Halves are rounded up to whole cells, and the first is finished before
    /// the second is begun.
    #[test]
    fn long_areas_are_halved_until_they_are_roughly_square() {
        let cuts = [
            (5, 4, 7),
            (6, 0, 2),
            (7, 2, 4),
            (9, 11, 14),
            (10, 7, 9),
            (11, 9, 11),
        ];
        for is_wide in [true, false] {
            let piece = |low: usize, high: usize| {
                if is_wide {
                    [low, 0, high, 1]
                } else {
                    [0, low, 1, high]
                }
            };
            let [_, _, columns, rows] = piece(0, 14);
            let mut tiles = Tiles::sized(columns, rows, |_, _| 0.0);
            tiles.add(piece(0, 14));
            let expected = cuts.map(|(id, low, high)| (id, piece(low, high)));
            assert_eq!(squared(tiles), expected);
        }
    }

    #[test]
    fn areas_up_to_three_times_as_long_stay_whole() {
        for (size, pieces) in [
            ([0, 0, 3, 1], 1),
            ([0, 0, 1, 3], 1),
            ([0, 0, 4, 1], 2),
            ([0, 0, 1, 4], 2),
        ] {
            let mut tiles = Tiles::sized(4, 4, |_, _| 0.0);
            tiles.add(size);
            assert_eq!(squared(tiles).len(), pieces, "{size:?}");
        }
    }

    #[test]
    fn areas_without_nodes_are_not_squared() {
        let mut tiles = Tiles::sized(14, 1, |_, _| 0.0);
        tiles.add([0, 0, 14, 1]);
        tiles.areas.get_mut(1).corner_nodes = [None; 4];
        assert_eq!(squared(tiles), [(1, [0, 0, 14, 1])]);
    }

    /// As in the engine, an area that is cut up leaves the list, so the one
    /// after it is passed over.
    #[test]
    fn the_area_after_one_that_was_cut_is_skipped() {
        let mut tiles = Tiles::sized(4, 4, |_, _| 0.0);
        for row in 0..4 {
            tiles.add([0, row, 4, row + 1]);
        }
        let expected = [
            (2, [0, 1, 4, 2]),
            (4, [0, 3, 4, 4]),
            (5, [0, 0, 2, 1]),
            (6, [2, 0, 4, 1]),
            (7, [0, 2, 2, 3]),
            (8, [2, 2, 4, 3]),
        ];
        assert_eq!(squared(tiles), expected);
    }

    // Stairs.

    /// Marks one area over the map and gives its flags. `z` is the height of
    /// its north and south edges.
    fn mark_over(map: MapBuilder, [x0, y0, x1, y1]: [f32; 4], z: [f32; 2]) -> NavAttr {
        let mut s = AreaStore::default();
        let id = s.create(
            vec3(x0, y0, z[0]),
            vec3(x1, y0, z[0]),
            vec3(x1, y1, z[1]),
            vec3(x0, y1, z[1]),
        );
        s.get_mut(id).attributes = NavAttr::CROUCH | NavAttr::STAIRS;
        mark_stair_areas(&mut s, &load(map).1, &GenOptions::default());
        s.get(id).attributes
    }

    /// The part of `staircase(8, 8, 12)` between two rows of samples.
    const FLIGHT: [f32; 4] = [-50., 25., 50., 100.];

    /// Other flags do not survive the marking, but do survive a failed test.
    #[test]
    fn areas_over_steps_are_stairs_and_nothing_else() {
        let stairs = || staircase(8, 8.0, 12.0);
        assert_eq!(mark_over(stairs(), FLIGHT, [8., 56.]), NavAttr::STAIRS);
        assert_eq!(mark_over(flat_room(), FLIGHT, [0., 0.]), NavAttr::CROUCH);
        // Steep enough, but only one cell.
        let cell = [0., 25., 25., 50.];
        assert_eq!(mark_over(stairs(), cell, [8., 40.]), NavAttr::CROUCH);
        let strip = [0., 25., 26., 50.];
        assert_eq!(mark_over(stairs(), strip, [8., 40.]), NavAttr::STAIRS);
    }

    #[test]
    fn slopes_are_not_stairs() {
        let rise = |normal_z: f32| (1.0 - normal_z * normal_z).sqrt() / normal_z;
        let area = [-50., 25., 50., 175.];
        for normal_z in [0.8, 0.96, 0.98] {
            let z = [0., 150.0 * rise(normal_z)];
            let marked = mark_over(ramp_room(normal_z), area, z);
            assert_eq!(marked, NavAttr::CROUCH, "{normal_z}");
        }
    }

    /// 5.1010203, the same on every platform.
    #[test]
    fn the_rise_of_the_default_slope_limit_is_exact() {
        let rise = rise_of_slope(5.0, GenOptions::default().slope_limit);
        assert_eq!(rise.to_bits(), 0x40a3_3b8f);
        assert_eq!(rise_of_slope(5.0, 1.0), 0.0);
    }

    /// A step has to be higher than the ground of the steepest slope rises over
    /// 5 units, which is 5.101, and no higher than 18.
    #[test]
    fn steps_have_to_be_of_the_right_height() {
        for (rise, expected) in [
            (5.0, NavAttr::CROUCH),
            (5.2, NavAttr::STAIRS),
            (17.0, NavAttr::STAIRS),
            (19.0, NavAttr::CROUCH),
        ] {
            let map = staircase(6, rise, 25.0);
            // From the first step to the landing.
            let marked = mark_over(map, [-50., 37., 50., 163.], [rise, 6. * rise]);
            assert_eq!(marked, expected, "{rise}");
        }
    }

    #[test]
    fn a_single_step_is_not_stairs() {
        // Two steps, 18 and 20 in total, over the same ground.
        for (rise, expected) in [(9.0, NavAttr::CROUCH), (10.0, NavAttr::STAIRS)] {
            let marked = mark_over(
                staircase(2, rise, 25.0),
                [-50., 0., 50., 100.],
                [0., 2. * rise],
            );
            assert_eq!(marked, expected, "{rise}");
        }
    }

    /// The box around the first point reaches the second step, at 16, and the one
    /// around the last point the seventh, at 56. The last point is only compared
    /// if the steps along the line add up to exactly 1, as the 13 here do.
    #[test]
    fn the_line_has_to_begin_and_end_near_the_ground() {
        for (z, expected) in [
            ([33.0, 56.0], NavAttr::STAIRS),
            ([35.0, 56.0], NavAttr::CROUCH),
            ([8.0, 73.0], NavAttr::STAIRS),
            ([8.0, 75.0], NavAttr::CROUCH),
        ] {
            let marked = mark_over(staircase(8, 8.0, 12.0), FLIGHT, z);
            assert_eq!(marked, expected, "{z:?}");
        }
    }

    /// Raising the south-west corner turns the slope there. The ground is still
    /// close enough to it.
    #[test]
    fn twisted_areas_are_not_stairs() {
        for (raised, expected) in [(8.0, NavAttr::STAIRS), (17.0, NavAttr::empty())] {
            let mut s = AreaStore::default();
            let id = s.create(
                vec3(-15., 25., 8.),
                vec3(15., 25., 8.),
                vec3(15., 100., 56.),
                vec3(-15., 100., 56. + raised),
            );
            let map = staircase(8, 8.0, 12.0);
            mark_stair_areas(&mut s, &load(map).1, &GenOptions::default());
            assert_eq!(s.get(id).attributes, expected, "{raised}");
        }
    }

    /// Something flat on the steps from y = 60 to 61. The ground before it is at
    /// 24, and at 40 after it.
    fn flight_with(top: f32, add: impl Fn(MapBuilder, Vec3, Vec3) -> MapBuilder) -> NavAttr {
        let (low, high) = (vec3(-200., 60., 0.), vec3(200., 61., top));
        mark_over(add(staircase(8, 8.0, 12.0), low, high), FLIGHT, [8., 56.])
    }

    #[test]
    fn one_step_that_is_too_high_is_enough() {
        let solid = |map: MapBuilder, low, high| map.solid_box(low, high);
        assert_eq!(flight_with(41.0, solid), NavAttr::STAIRS);
        assert_eq!(flight_with(43.0, solid), NavAttr::CROUCH);
    }

    #[test]
    fn doors_and_monster_clips_count_as_ground_but_player_clips_do_not() {
        let door = |map: MapBuilder, low, high| {
            let brush = (low, high, CONTENTS_SOLID);
            map.brush_entity(&[("classname", "func_door")], &[brush])
        };
        assert_eq!(flight_with(43.0, door), NavAttr::CROUCH);
        for (contents, expected) in [
            (CONTENTS_MONSTERCLIP, NavAttr::CROUCH),
            (CONTENTS_PLAYERCLIP, NavAttr::STAIRS),
        ] {
            let clip = |map: MapBuilder, low, high| map.box_with(low, high, contents, 0);
            assert_eq!(flight_with(43.0, clip), expected);
        }
    }

    /// Level and no obstacle, half a unit above the first two steps.
    #[test]
    fn a_displacement_is_not_stairs() {
        let corners = [(-200., 20.), (-200., 48.), (200., 48.), (200., 20.)];
        let corners = corners.map(|(x, y)| vec3(x, y, 16.5));
        let map = staircase(8, 8.0, 12.0).displacement(corners, 2, &[0.0; 25]);
        assert_eq!(mark_over(map, FLIGHT, [8., 56.]), NavAttr::CROUCH);
    }

    /// Steps on a slope do not make up for the slope.
    #[test]
    fn a_step_on_a_ramp_is_not_stairs() {
        let block = |map: MapBuilder| map.solid_box(vec3(-200., 60., 0.), vec3(200., 70., 30.));
        let z = [0., 150.0 * 0.484];
        let marked = mark_over(block(ramp_room(0.9)), [-50., 25., 50., 175.], z);
        assert_eq!(marked, NavAttr::CROUCH);
    }

    /// Nothing is looked at more than 37 above the line.
    #[test]
    fn a_ceiling_over_stairs_does_not_matter() {
        let slab = |z: f32| {
            let map = staircase(8, 8.0, 12.0);
            map.solid_box(vec3(-200., 20., z), vec3(200., 31., z + 5.0))
        };
        assert_eq!(mark_over(slab(55.0), FLIGHT, [8., 56.]), NavAttr::STAIRS);
        assert_eq!(mark_over(slab(44.0), FLIGHT, [8., 56.]), NavAttr::CROUCH);
    }

    /// Flights toward +X and +Y with a post at one place. The lines along the
    /// flight are looked at near both sides and in the middle.
    #[test]
    fn a_post_on_any_of_the_lines_means_no_stairs() {
        // `across` is X for a flight toward +Y.
        let flight = |toward_x: bool, post: Option<f32>| {
            let turned = |along: f32, across: f32, z: f32| {
                if toward_x {
                    vec3(along, across, z)
                } else {
                    vec3(across, along, z)
                }
            };
            let mut map = flat_room();
            for step in 0..8 {
                let start = 12.0 * step as f32;
                let (low, high) = (
                    turned(start, -60., 0.),
                    turned(200., 60., 8. * step as f32 + 8.),
                );
                map = map.solid_box(low, high);
            }
            if let Some(across) = post {
                let (low, high) = (turned(40., across - 1., 0.), turned(42., across + 1., 90.));
                map = map.solid_box(low, high);
            }
            let mut s = AreaStore::default();
            let at = |along: f32, across: f32| turned(along, across, 8. + along * 0.64);
            let (nw, se) = (at(0., -50.), at(75., 50.));
            let (first, second) = (at(75., -50.), at(0., 50.));
            let (ne, sw) = if toward_x {
                (first, second)
            } else {
                (second, first)
            };
            let id = s.create(nw, ne, se, sw);
            mark_stair_areas(&mut s, &load(map).1, &GenOptions::default());
            s.get(id).attributes == NavAttr::STAIRS
        };
        for toward_x in [false, true] {
            assert!(flight(toward_x, None));
            for (post, clear) in [(-45., false), (0., false), (45., false), (-20., true)] {
                assert_eq!(flight(toward_x, Some(post)), clear, "{toward_x} {post}");
            }
        }
    }

    // Jump areas.

    /// Links the areas next to jump areas and removes those.
    fn stitch(tiles: &mut Tiles, opts: &GenOptions) {
        stitch_and_remove_jump_areas(&mut tiles.areas, &load(flat_room()).1, opts);
        assert_links_consistent(&tiles.areas);
    }

    /// A row of tiles, west to east, with a jump area at each of `jumps`.
    fn row_with_jumps(widths: &[usize], jumps: &[u32]) -> Tiles {
        let mut tiles = Tiles::sized(widths.iter().sum(), 1, |_, _| 0.0);
        let mut west = 0;
        for width in widths {
            tiles.add([west, 0, west + width, 1]);
            west += width;
        }
        for &id in jumps {
            tiles.areas.get_mut(id).attributes = JUMP;
        }
        tiles
    }

    #[test]
    fn areas_on_both_sides_of_a_jump_are_linked() {
        let mut tiles = row_with_jumps(&[1, 1, 1], &[2]);
        stitch(&mut tiles, &GenOptions::default());
        assert_eq!(tiles.areas.ids(), [1, 3]);
        assert_eq!(tiles.areas.get(1).connect, links([(Dir::East, &[3])]));
        assert_eq!(tiles.areas.get(3).connect, links([(Dir::West, &[1])]));

        let mut column = Tiles::with(&[[0, 0, 1, 1], [0, 1, 1, 2], [0, 2, 1, 3]]);
        column.areas.get_mut(2).attributes = JUMP;
        stitch(&mut column, &GenOptions::default());
        assert_eq!(column.areas.get(1).connect, links([(Dir::South, &[3])]));
        assert_eq!(column.areas.get(3).connect, links([(Dir::North, &[1])]));
    }

    /// A way that is only open in one direction stays that way. The jump area
    /// then only knows it as an incoming link.
    #[test]
    fn a_one_way_jump_becomes_a_one_way_link() {
        let mut tiles = row_with_jumps(&[1, 1, 1], &[2]);
        tiles.areas.disconnect(2, 1);
        tiles.areas.disconnect(3, 2);
        stitch(&mut tiles, &GenOptions::default());
        assert_eq!(tiles.areas.get(1).connect, links([(Dir::East, &[3])]));
        assert_eq!(tiles.areas.get(3).connect, NONE);
        assert_eq!(tiles.areas.get(3).incoming, links([(Dir::West, &[1])]));

        // The jump area leads both ways, but nothing leads into it.
        let mut tiles = row_with_jumps(&[1, 1, 1], &[2]);
        tiles.areas.disconnect(1, 2);
        tiles.areas.disconnect(3, 2);
        stitch(&mut tiles, &GenOptions::default());
        assert!(all(&tiles.areas).iter().all(|a| a.connect == NONE));
    }

    #[test]
    fn two_jumps_in_a_row_are_not_bridged() {
        let mut tiles = row_with_jumps(&[1, 1, 1, 1], &[2, 3]);
        stitch(&mut tiles, &GenOptions::default());
        assert_eq!(tiles.areas.ids(), [1, 4]);
        assert!(all(&tiles.areas).iter().all(|a| a.connect == NONE));
    }

    #[test]
    fn only_areas_less_than_75_apart_are_linked() {
        for (width, linked) in [(2, true), (3, false)] {
            let mut tiles = row_with_jumps(&[1, width, 1], &[2]);
            stitch(&mut tiles, &GenOptions::default());
            assert_eq!(tiles.areas.is_connected(1, 3, None), linked, "{width}");
        }
    }

    #[test]
    fn areas_that_only_meet_at_a_corner_are_not_linked() {
        let mut tiles = Tiles::with(&[[0, 0, 1, 1], [1, 0, 2, 2], [2, 1, 3, 2], [2, 0, 3, 1]]);
        tiles.areas.get_mut(2).attributes = JUMP;
        stitch(&mut tiles, &GenOptions::default());
        assert!(!tiles.areas.is_connected(1, 3, None));
        assert!(tiles.areas.is_connected(1, 4, Some(Dir::East)));
    }

    #[test]
    fn stairs_do_not_lead_up_a_jump() {
        for (rise, linked) in [(18.0, true), (19.0, false)] {
            let mut tiles = Tiles::sized(3, 1, |x, _| if x >= 2 { rise } else { 0.0 });
            for x in 0..3 {
                tiles.add([x, 0, x + 1, 1]);
            }
            tiles.areas.get_mut(1).attributes = NavAttr::STAIRS;
            tiles.areas.get_mut(2).attributes = JUMP;
            tiles.areas.get_mut(3).attributes = NavAttr::STAIRS;
            stitch(&mut tiles, &GenOptions::default());
            assert_eq!(tiles.areas.is_connected(1, 3, None), linked, "{rise}");
            assert!(tiles.areas.is_connected(3, 1, None));
        }
        let mut opts = GenOptions::default();
        opts.hull = HullOptions {
            step_height: 10.0,
            ..opts.hull
        };
        let mut tiles = Tiles::sized(3, 1, |x, _| if x >= 2 { 12.0 } else { 0.0 });
        for x in 0..3 {
            tiles.add([x, 0, x + 1, 1]);
        }
        tiles.areas.get_mut(1).attributes = NavAttr::STAIRS;
        tiles.areas.get_mut(2).attributes = JUMP;
        stitch(&mut tiles, &opts);
        assert!(!tiles.areas.is_connected(1, 3, None));
    }

    #[test]
    fn the_options_turn_off_linking_and_removing() {
        let run = |fixup_jump_areas, jump_connections| {
            let opts = GenOptions {
                fixup_jump_areas,
                jump_connections,
                ..GenOptions::default()
            };
            let mut tiles = row_with_jumps(&[1, 1, 1], &[2]);
            stitch(&mut tiles, &opts);
            (
                tiles.areas.ids().len(),
                tiles.areas.is_connected(1, 3, None),
            )
        };
        assert_eq!(run(true, true), (2, true));
        assert_eq!(run(true, false), (2, false));
        assert_eq!(run(false, true), (3, true));
        assert_eq!(run(false, false), (3, false));
    }

    #[test]
    fn other_areas_are_not_bridged_or_removed() {
        let mut tiles = row_with_jumps(&[1, 1, 1], &[]);
        tiles.areas.get_mut(2).attributes = NavAttr::NO_MERGE;
        stitch(&mut tiles, &GenOptions::default());
        assert_eq!(tiles.areas.ids(), [1, 2, 3]);
        assert!(!tiles.areas.is_connected(1, 3, None));
    }
}
