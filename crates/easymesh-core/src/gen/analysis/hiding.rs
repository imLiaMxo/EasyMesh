//! Where to hide, and where to snipe from.

use glam::{vec3, Vec3};

use super::parallel::{with_workers, Stop};
use super::query::Shapes;
use super::Tick;
use crate::collision::{
    TraceFilter, World, CONTENTS_MOVEABLE, CONTENTS_PLAYERCLIP, CONTENTS_SOLID,
    MASK_NPCSOLID_BRUSHONLY,
};
use crate::gen::{Area, GenError, GenOptions, GENERATION_STEP_SIZE};
use crate::nav::{Corner, Dir, HidingSpot, NavArea, NavAttr, NavMesh};

/// Flags of a hiding spot.
pub(super) const IN_COVER: u8 = 0x01;
const GOOD_SNIPER_SPOT: u8 = HidingSpot::GOOD_SNIPER_SPOT;
const IDEAL_SNIPER_SPOT: u8 = HidingSpot::IDEAL_SNIPER_SPOT;
const EXPOSED: u8 = 0x08;

/// How many areas are searched for hiding spots between reports.
const AREAS_PER_REPORT: usize = 64;

/// The corners in the order of their numbers, by which spots are ordered.
const CORNERS: [Corner; 4] = [
    Corner::NorthWest,
    Corner::NorthEast,
    Corner::SouthEast,
    Corner::SouthWest,
];

/// Which way cover is looked for: all around, in steps of an eighth of pi. These
/// are the cosine and sine of the angles that the engine's `float` counter goes
/// through, rounded to `f32`. They are written out because every platform has its
/// own idea of the last digit.
#[allow(clippy::approx_constant)] // Not what the constant is rounded to.
const AROUND: [(f32, f32); 16] = [
    (1.0, 0.0),
    (0.923_879_5, 0.382_683_46),
    (0.707_106_77, 0.707_106_77),
    (0.382_683_43, 0.923_879_5),
    (-4.371_139e-8, 1.0),
    (-0.382_683_52, 0.923_879_5),
    (-0.707_106_77, 0.707_106_77),
    (-0.923_879_5, 0.382_683_5),
    (-1.0, 1.509_958e-7),
    (-0.923_879_6, -0.382_683_22),
    (-0.707_107, -0.707_106_6),
    (-0.382_683_58, -0.923_879_5),
    (1.192_488_1e-8, -1.0),
    (0.382_683_6, -0.923_879_44),
    (0.707_107, -0.707_106_53),
    (0.923_879_74, -0.382_682_98),
];

/// Fills in `hiding_spots` of every area.
///
/// The engine numbers the spots from 0. Here they start at 1, since a mesh file
/// uses 0 for a spot that is missing. An area has four corners and so never more
/// than four spots, well within what the file can hold.
pub(super) fn compute_hiding_spots(
    mesh: &mut NavMesh,
    world: &World,
    opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    let shapes = Shapes::new(mesh);
    let mut next_id = 1;
    for i in 0..mesh.areas.len() {
        if i % AREAS_PER_REPORT == 0 {
            tick(i)?;
        }
        let mut spots: Vec<HidingSpot> = Vec::new();
        for corner in walled_corners(mesh, &shapes, i) {
            let pos = place_in_corner(&shapes.areas[i], corner);
            let is_taken = |spot: &HidingSpot| (spot.pos - pos).length_squared() < 30.0 * 30.0;
            if spots.iter().any(is_taken) {
                continue;
            }
            let flags = if is_in_cover(world, pos, opts) {
                IN_COVER
            } else {
                EXPOSED
            };
            spots.push(HidingSpot {
                id: next_id,
                pos,
                flags,
            });
            next_id += 1;
        }
        mesh.areas[i].hiding_spots = spots;
    }
    tick(mesh.areas.len())
}

/// The corners of an area with nowhere to walk on to on both sides.
fn walled_corners(mesh: &NavMesh, shapes: &Shapes, index: usize) -> Vec<Corner> {
    /// How much of a side next to a corner has to be closed.
    const CORNER_SIZE: f32 = 20.0;

    let area = &mesh.areas[index];
    if area
        .attributes
        .intersects(NavAttr::JUMP | NavAttr::DONT_HIDE)
    {
        return Vec::new();
    }
    let mut closed_sides = [0; 4];
    for dir in Dir::ALL {
        let is_way_through = |to: &usize| {
            let to: &NavArea = &mesh.areas[*to];
            // A one-way link is a drop, which may well be cover.
            let leads_back =
                to.id == area.id || to.connections[dir.opposite() as usize].contains(&area.id);
            leads_back && !to.attributes.contains(NavAttr::JUMP)
        };
        let is_horizontal = matches!(dir, Dir::North | Dir::South);
        let along = |v: Vec3| if is_horizontal { v.x } else { v.y };
        // From the first to the last way through. Without any, both corners are
        // closed.
        let (mut low, mut high) = (999_999.9_f32, -999_999.9_f32);
        for to in shapes.neighbours(area, dir).filter(is_way_through) {
            low = low.min(along(mesh.areas[to].nw));
            high = high.max(along(mesh.areas[to].se));
        }
        let (first, last) = match dir {
            Dir::North => (Corner::NorthWest, Corner::NorthEast),
            Dir::East => (Corner::NorthEast, Corner::SouthEast),
            Dir::South => (Corner::SouthWest, Corner::SouthEast),
            Dir::West => (Corner::NorthWest, Corner::SouthWest),
        };
        closed_sides[first as usize] += u8::from(low - along(area.nw) >= CORNER_SIZE);
        closed_sides[last as usize] += u8::from(along(area.se) - high >= CORNER_SIZE);
    }
    let is_closed = |corner: &Corner| closed_sides[*corner as usize] == 2;
    CORNERS.into_iter().filter(is_closed).collect()
}

/// A place a little in from a corner, at the height of the corner itself. In an
/// area too narrow for that it is halfway across.
fn place_in_corner(area: &Area, corner: Corner) -> Vec3 {
    const INSET: f32 = 12.5;

    let (to_x, to_y) = match corner {
        Corner::NorthWest => (1.0, 1.0),
        Corner::NorthEast => (-1.0, 1.0),
        Corner::SouthEast => (-1.0, -1.0),
        Corner::SouthWest => (1.0, -1.0),
    };
    let corner = area.corner(corner);
    let (half_x, half_y) = (area.size_x() * 0.5, area.size_y() * 0.5);
    let insets = [
        (INSET, INSET),
        (INSET, half_y),
        (half_x, INSET),
        (half_x, half_y),
        (1.0, 1.0),
    ];
    let places = insets.map(|(x, y)| corner + vec3(x * to_x, y * to_y, 0.0));
    let on_area = places.into_iter().find(|p| area.contains_xy(p.x, p.y));
    on_area.unwrap_or(corner)
}

/// Whether there is something low overhead, or something near on at least half
/// of all sides.
fn is_in_cover(world: &World, spot: Vec3, opts: &GenOptions) -> bool {
    const RANGE: f32 = 100.0;

    let half_height = opts.hull.half_height;
    let from = spot + Vec3::Z * half_height;
    let is_blocked = |offset: Vec3| {
        let mask = MASK_NPCSOLID_BRUSHONLY;
        world.line_hits(from, from + offset, mask, TraceFilter::None)
    };
    if is_blocked(Vec3::Z * 20.0) {
        return true;
    }
    let sides = AROUND.map(|(x, y)| vec3(RANGE * x, RANGE * y, half_height));
    let blocked = sides.into_iter().filter(|&side| is_blocked(side));
    blocked.count() >= AROUND.len() / 2
}

/// Sets the sniper flags of the hiding spots that are there already.
///
/// The engine only does this if `nav_quicksave` is off.
pub(super) fn compute_sniper_spots(
    mesh: &mut NavMesh,
    world: &World,
    opts: &GenOptions,
    tick: Tick,
) -> Result<(), GenError> {
    let shapes = Shapes::new(mesh);
    let spots: Vec<(usize, Vec3)> = (0..)
        .zip(&mesh.areas)
        .flat_map(|(i, area)| area.hiding_spots.iter().map(move |spot| (i, spot.pos)))
        .collect();
    let areas = mesh.areas.len();
    tick(0)?;
    // Areas before that of the next spot are done.
    let mut report = |done: usize| tick(spots.get(done).map_or(areas, |&(area, _)| area));
    let flags = with_workers(opts.threads, |workers| {
        workers.map(spots.len(), &mut report, &|i, stop| {
            sniper_flag(world, &shapes.areas, spots[i].1, opts, stop)
        })
    })?;
    let spots = mesh.areas.iter_mut().flat_map(|a| &mut a.hiding_spots);
    for (spot, flag) in spots.zip(flags) {
        spot.flags |= flag;
    }
    tick(areas)
}

/// How well a spot suits a sniper: by how far one can see from it, and how large
/// the part of the map is that comes into view beyond the shortest range. 0 if
/// everything in view is nearer than that.
///
/// Like in the engine, that part is the box around those points that were
/// further away than every point before them. So the order of the areas matters.
///
/// This can look at every point of the mesh, so it can be stopped. Then it gives
/// `None`.
fn sniper_flag(
    world: &World,
    areas: &[Area],
    spot: Vec3,
    opts: &GenOptions,
    stop: Stop,
) -> Option<u8> {
    /// Of a crouching sniper. The engine has them stand in areas that are marked
    /// for it, but that is only ever done by hand.
    const EYE_HEIGHT: f32 = 37.0;
    const MIN_RANGE_SQ: f32 = 1000.0 * 1000.0;
    const LONG_RANGE_SQ: f32 = 1500.0 * 1500.0;
    const LARGE_AREA: f32 = 200.0 * 200.0;
    const HALF_STEP: f32 = GENERATION_STEP_SIZE / 2.0;

    let eye = spot + Vec3::Z * EYE_HEIGHT;
    let half_height = opts.hull.half_height;
    let mut farthest_sq = 0.0;
    // The box, from above, once there is anything in it.
    let mut in_view: Option<(Vec3, Vec3)> = None;
    for area in areas {
        // Only a point further away than those before can change anything. The
        // slack makes up for rounding.
        let reach_sq = farthest_corner_sq(area, half_height, eye) * 1.001 + 1.0;
        if reach_sq < MIN_RANGE_SQ || reach_sq <= farthest_sq {
            continue;
        }
        if stop() {
            return None;
        }
        let mut y = area.nw.y + HALF_STEP;
        while y < area.se.y {
            let mut x = area.nw.x + HALF_STEP;
            while x < area.se.x {
                let target = vec3(x, y, area.get_z(x, y) + half_height);
                x += GENERATION_STEP_SIZE;
                let range_sq = (eye - target).length_squared();
                let is_farthest = range_sq >= MIN_RANGE_SQ && range_sq > farthest_sq;
                if !(is_farthest && can_be_shot(world, eye, target)) {
                    continue;
                }
                farthest_sq = range_sq;
                let (low, high) = in_view.unwrap_or((target, target));
                let (low, high) = (low.min(target), high.max(target));
                in_view = Some((low, high));
                // Neither can shrink again, so this is settled.
                let size = high - low;
                if farthest_sq >= LONG_RANGE_SQ || size.x * size.y >= LARGE_AREA {
                    return Some(IDEAL_SNIPER_SPOT);
                }
            }
            y += GENERATION_STEP_SIZE;
        }
    }
    Some(match in_view {
        Some(_) => GOOD_SNIPER_SPOT,
        None => 0,
    })
}

/// At least the squared distance from `eye` to any point `height` above the area.
fn farthest_corner_sq(area: &Area, height: f32, eye: Vec3) -> f32 {
    let (low, high) = area.z_range();
    let to_low = area.nw.with_z(low + height) - eye;
    let to_high = area.se.with_z(high + height) - eye;
    to_low.abs().max(to_high.abs()).length_squared()
}

fn can_be_shot(world: &World, eye: Vec3, target: Vec3) -> bool {
    let mask = CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_PLAYERCLIP;
    !world.line_blocked(eye, target, mask, TraceFilter::None)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::query::test_support::{forest, grid, ground, link, link_one_way, mesh};
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::{CONTENTS_GRATE, CONTENTS_WINDOW};
    use crate::gen::test_support::load;

    type Step = fn(&mut NavMesh, &World, &GenOptions, Tick) -> Result<(), GenError>;

    fn run(step: Step, mesh: &mut NavMesh, map: MapBuilder) {
        let (_, world) = load(map);
        let opts = GenOptions::default();
        step(mesh, &world, &opts, &mut |_| Ok(())).unwrap();
    }

    /// The spots of an area, from above.
    fn places(mesh: &NavMesh, id: usize) -> Vec<(f32, f32)> {
        let spots = mesh.areas[id - 1].hiding_spots.iter();
        spots.map(|spot| (spot.pos.x, spot.pos.y)).collect()
    }

    fn hide(mut mesh: NavMesh) -> NavMesh {
        run(compute_hiding_spots, &mut mesh, ground());
        mesh
    }

    #[test]
    fn a_corner_needs_twenty_closed_units_on_both_sides() {
        // The neighbour to the north leaves `gap` of that side closed at its west
        // end and none at its east end. The other sides are all closed.
        let north_west = |gap| {
            let mut m = mesh(&[[0.0, 0.0, 100.0, 100.0], [gap, -100.0, 100.0, 0.0]]);
            link(&mut m, 1, Dir::North, 2);
            places(&hide(m), 1)
        };
        // 12.5 in from the corners, in the order NW, NE, SE, SW.
        let south = [(87.5, 87.5), (12.5, 87.5)];
        assert_eq!(north_west(20.0), [(12.5, 12.5), south[0], south[1]]);
        assert_eq!(north_west(19.0), south);
    }

    #[test]
    fn the_ways_through_are_taken_as_one_span() {
        // Two neighbours to the east with a gap of 40 between them. Only the
        // outer ends count, and those are open.
        let mut m = mesh(&[
            [0.0, 0.0, 100.0, 100.0],
            [100.0, 0.0, 200.0, 30.0],
            [100.0, 70.0, 200.0, 100.0],
        ]);
        link(&mut m, 1, Dir::East, 2);
        link(&mut m, 1, Dir::East, 3);
        assert_eq!(places(&hide(m), 1), [(12.5, 12.5), (12.5, 87.5)]);
    }

    #[test]
    fn drops_and_jump_areas_leave_a_side_closed() {
        let pair = || mesh(&[[0.0, 0.0, 100.0, 100.0], [100.0, 0.0, 200.0, 100.0]]);
        let count = |m| places(&hide(m), 1).len();
        let mut linked = pair();
        link(&mut linked, 1, Dir::East, 2);
        assert_eq!(count(linked.clone()), 2);

        let mut drop = pair();
        link_one_way(&mut drop, 1, Dir::East, 2);
        assert_eq!(count(drop), 4);

        linked.areas[1].attributes = NavAttr::JUMP;
        assert_eq!(count(linked), 4);
    }

    #[test]
    fn some_areas_are_not_for_hiding() {
        for attributes in [NavAttr::JUMP, NavAttr::DONT_HIDE] {
            let mut m = mesh(&[[0.0, 0.0, 100.0, 100.0]]);
            m.areas[0].attributes = attributes;
            assert_eq!(places(&hide(m), 1), []);
        }
    }

    #[test]
    fn spots_in_narrow_areas_are_halfway_across() {
        // 12.5 in is outside in both directions, so it is the middle, which is
        // the same place for all four corners.
        let tiny = hide(mesh(&[[0.0, 0.0, 10.0, 10.0]]));
        assert_eq!(places(&tiny, 1), [(5.0, 5.0)]);
        // Outside only in x. The corners across from each other share a place.
        let narrow = hide(mesh(&[[0.0, 0.0, 10.0, 100.0]]));
        assert_eq!(places(&narrow, 1), [(5.0, 12.5), (5.0, 87.5)]);
        // The two at each end would be 15 apart, which is less than 30.
        let close = hide(mesh(&[[0.0, 0.0, 40.0, 100.0]]));
        assert_eq!(places(&close, 1), [(12.5, 12.5), (27.5, 87.5)]);
        // 30 apart is far enough.
        let apart = hide(mesh(&[[0.0, 0.0, 55.0, 100.0]]));
        assert_eq!(places(&apart, 1).len(), 4);
    }

    #[test]
    fn a_spot_has_the_height_of_its_corner() {
        let mut m = mesh(&[[0.0, 0.0, 100.0, 100.0]]);
        m.areas[0].se.z = 50.0;
        m.areas[0].ne_z = 50.0;
        let heights = |m: NavMesh| -> Vec<f32> {
            let spots = m.areas[0].hiding_spots.iter();
            spots.map(|spot| spot.pos.z).collect()
        };
        assert_eq!(heights(hide(m)), [0.0, 50.0, 50.0, 0.0]);
    }

    #[test]
    fn cover_is_a_roof_or_walls_on_half_of_all_sides() {
        let flags = |map: MapBuilder| {
            let mut m = mesh(&[[0.0, 0.0, 100.0, 100.0]]);
            run(compute_hiding_spots, &mut m, map);
            m.areas[0].hiding_spots[0].flags
        };
        let west = (vec3(-16.0, -100.0, 0.0), vec3(0.0, 200.0, 200.0));
        let north = (vec3(-100.0, -16.0, 0.0), vec3(200.0, 0.0, 200.0));
        assert_eq!(flags(ground()), EXPOSED);
        // 12.5 away, a wall stops the 7 lines within 67.5 degrees of its
        // direction: the next ones run along it.
        assert_eq!(flags(ground().solid_box(west.0, west.1)), EXPOSED);
        // A post straight to the east stops one more, which makes half of them. The
        // lines next to that one pass it 15 to the side.
        let post = (vec3(50.0, 7.5, 0.0), vec3(55.0, 17.5, 200.0));
        let alone = ground().solid_box(post.0, post.1);
        assert_eq!(flags(alone), EXPOSED);
        let both = ground().solid_box(west.0, west.1).solid_box(post.0, post.1);
        assert_eq!(flags(both), IN_COVER);
        // Two walls stop 7 each, 3 of them the same.
        let corner = ground()
            .solid_box(west.0, west.1)
            .solid_box(north.0, north.1);
        assert_eq!(flags(corner), IN_COVER);
        // The lines start 35.5 up, go 20 up to look for a roof, and 35.5 up on
        // the way around, so they end at 71.
        let roof = |z| ground().solid_box(vec3(-200.0, -200.0, z), vec3(200.0, 200.0, z + 8.0));
        assert_eq!(flags(roof(72.0)), EXPOSED);
        assert_eq!(flags(roof(70.0)), IN_COVER);
        let hood = ground().solid_box(vec3(5.0, 5.0, 55.0), vec3(20.0, 20.0, 60.0));
        assert_eq!(flags(hood), IN_COVER);
        let high_hood = ground().solid_box(vec3(5.0, 5.0, 56.0), vec3(20.0, 20.0, 60.0));
        assert_eq!(flags(high_hood), EXPOSED);
    }

    /// The engine adds up the angle in single precision. Platforms may differ in the
    /// last digit of its cosine and sine.
    #[test]
    fn the_directions_are_an_eighth_of_pi_apart() {
        let mut angle = 0.0_f32;
        for (i, (x, y)) in AROUND.into_iter().enumerate() {
            let exact = f64::from(angle);
            for (found, exact) in [(x, exact.cos() as f32), (y, exact.sin() as f32)] {
                let is_close = found.to_bits().abs_diff(exact.to_bits()) <= 1;
                assert!(is_close, "{i}: {found:e} {exact:e}");
            }
            angle += std::f32::consts::FRAC_PI_8;
        }
        assert!(angle >= std::f32::consts::TAU, "{angle}");
    }

    /// The sniper flag of a spot at (12.5, 12.5), whose eye is 37 up. The other
    /// areas are looked at every 25, starting 12.5 in, and 35.5 up.
    fn sniper_flag_over(map: MapBuilder, others: &[[f32; 4]]) -> u8 {
        let mut m = mesh(&[&[[0.0, 0.0, 25.0, 25.0]], others].concat());
        m.areas[0].hiding_spots.push(HidingSpot {
            id: 1,
            pos: vec3(12.5, 12.5, 0.0),
            flags: EXPOSED,
        });
        run(compute_sniper_spots, &mut m, map);
        let flags = m.areas[0].hiding_spots[0].flags;
        assert_eq!(flags & EXPOSED, EXPOSED);
        flags & !EXPOSED
    }

    #[test]
    fn a_sniper_needs_range_and_likes_it_long_or_wide() {
        let flag = |others: &[[f32; 4]]| sniper_flag_over(ground(), others);
        assert_eq!(flag(&[]), 0);
        // One point, 975 and then 1000 away along x.
        assert_eq!(flag(&[[975.0, 0.0, 1000.0, 25.0]]), 0);
        assert_eq!(flag(&[[1000.0, 0.0, 1025.0, 25.0]]), GOOD_SNIPER_SPOT);
        // 1475 and 1500 away.
        assert_eq!(flag(&[[1475.0, 0.0, 1500.0, 25.0]]), GOOD_SNIPER_SPOT);
        assert_eq!(flag(&[[1500.0, 0.0, 1525.0, 25.0]]), IDEAL_SNIPER_SPOT);
        // Points from 1012.5 to 1187.5 and from 12.5 to 212.5: 175 by 200. One
        // more column makes it 200 by 200.
        let narrow = [1000.0, 0.0, 1200.0, 225.0];
        let wide = [1000.0, 0.0, 1225.0, 225.0];
        assert_eq!(flag(&[narrow]), GOOD_SNIPER_SPOT);
        assert_eq!(flag(&[wide]), IDEAL_SNIPER_SPOT);
        // After a point 1400 away, none of those is the farthest so far.
        let far = [1400.0, 0.0, 1425.0, 25.0];
        assert_eq!(flag(&[far, wide]), GOOD_SNIPER_SPOT);
        assert_eq!(flag(&[wide, far]), IDEAL_SNIPER_SPOT);
    }

    #[test]
    fn a_sniper_sees_past_glass_but_not_player_clips() {
        let far = [[1500.0, 0.0, 1525.0, 25.0]];
        for (contents, expected) in [
            (CONTENTS_SOLID, 0),
            (CONTENTS_PLAYERCLIP, 0),
            (CONTENTS_WINDOW, IDEAL_SNIPER_SPOT),
            (CONTENTS_GRATE, IDEAL_SNIPER_SPOT),
        ] {
            let wall = (vec3(500.0, -50.0, 0.0), vec3(510.0, 50.0, 100.0));
            let map = ground().box_with(wall.0, wall.1, contents, 0);
            assert_eq!(sniper_flag_over(map, &far), expected, "{contents:#x}");
        }
    }

    /// The engine's rule without any shortcut.
    fn plain_sniper_flag(world: &World, areas: &[Area], spot: Vec3) -> u8 {
        let eye = spot + vec3(0.0, 0.0, 37.0);
        let (mut farthest_sq, mut found) = (0.0, false);
        let (mut low, mut high) = (Vec3::ZERO, Vec3::ZERO);
        for area in areas {
            let steps = |from: f32, to: f32| {
                std::iter::successors(Some(from + 12.5), |v| Some(v + 25.0))
                    .take_while(move |v| *v < to)
            };
            for y in steps(area.nw.y, area.se.y) {
                for x in steps(area.nw.x, area.se.x) {
                    let target = vec3(x, y, area.get_z(x, y) + 35.5);
                    let range_sq = (eye - target).length_squared();
                    if !can_be_shot(world, eye, target) || range_sq <= farthest_sq {
                        continue;
                    }
                    farthest_sq = range_sq;
                    if range_sq >= 1000.0 * 1000.0 {
                        if !found {
                            (low, high, found) = (target, target, true);
                        }
                        (low, high) = (low.min(target), high.max(target));
                    }
                }
            }
        }
        let size = high - low;
        match found {
            false => 0,
            true if size.x * size.y >= 200.0 * 200.0 => IDEAL_SNIPER_SPOT,
            true if farthest_sq >= 1500.0 * 1500.0 => IDEAL_SNIPER_SPOT,
            true => GOOD_SNIPER_SPOT,
        }
    }

    #[test]
    fn shortcuts_do_not_change_sniper_flags() {
        let (_, world) = load(forest(20));
        let m = grid(18, 18, 100.0);
        let shapes = Shapes::new(&m);
        let mut seen = [0; 5];
        for i in (0..m.areas.len()).step_by(5) {
            let spot = m.areas[i].nw + vec3(45.0, 45.0, 0.0);
            let expected = plain_sniper_flag(&world, &shapes.areas, spot);
            let opts = GenOptions::default();
            let found = sniper_flag(&world, &shapes.areas, spot, &opts, &mut || false);
            assert_eq!(found, Some(expected), "{spot}");
            seen[expected as usize] += 1;
        }
        assert!(seen[0] > 0 && seen[2] > 0 && seen[4] > 0, "{seen:?}");
    }

    /// 64 spots in a box from which every point of the mesh is tried in vain: 2.6
    /// million traces for each, so it takes far longer than two reports.
    #[test]
    fn cancelling_does_not_wait_for_the_spots_under_way() {
        let mut m = mesh(&[[0.0, 0.0, 4000.0, 4000.0]; 100]);
        m.areas[0].hiding_spots = (1..=64)
            .map(|id| HidingSpot {
                id,
                pos: vec3(50.0, 50.0, 0.0),
                flags: EXPOSED,
            })
            .collect();
        let lid = ground().solid_box(vec3(0.0, 0.0, 40.0), vec3(100.0, 100.0, 50.0));
        let walls = [
            [30.0, 30.0, 40.0, 70.0],
            [60.0, 30.0, 70.0, 70.0],
            [30.0, 30.0, 70.0, 40.0],
            [30.0, 60.0, 70.0, 70.0],
        ];
        let map = walls
            .into_iter()
            .fold(lid, |map, [west, north, east, south]| {
                map.solid_box(vec3(west, north, 0.0), vec3(east, south, 45.0))
            });
        let (_, world) = load(map);
        for threads in [1, 0] {
            let opts = GenOptions {
                threads,
                ..GenOptions::default()
            };
            let (mut asked, mut cancelled) = (0, None);
            let mut tick = |done| {
                assert!(cancelled.is_none(), "went on after cancelling");
                assert_eq!(done, 0, "not within the first batch");
                asked += 1;
                if asked < 3 {
                    return Ok(());
                }
                cancelled = Some(Instant::now());
                Err(GenError::Cancelled)
            };
            let result = compute_sniper_spots(&mut m, &world, &opts, &mut tick);
            assert!(matches!(result, Err(GenError::Cancelled)));
            // Room for a slow, busy machine.
            let late = cancelled.unwrap().elapsed();
            assert!(late < Duration::from_secs(1), "{late:?}");
        }
    }

    #[test]
    fn thousands_of_tiny_areas_get_spots_in_order() {
        // In an area of 50 by 50 the spots of corners on the same side are 25
        // apart, so only every other corner can have one.
        let m = hide(grid(60, 50, 50.0));
        let spots: Vec<_> = m.areas.iter().map(|a| &a.hiding_spots).collect();
        assert!(spots.iter().all(|spots| spots.len() <= 2));
        let ids: Vec<u32> = spots.into_iter().flatten().map(|spot| spot.id).collect();
        assert!(ids.len() > 100, "{}", ids.len());
        assert_eq!(ids, (1..=ids.len() as u32).collect::<Vec<_>>());
        assert_eq!(m.validate(), Ok(()));
    }

    /// Run with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints how long analysis takes"]
    fn time_of_large_meshes() {
        for (columns, rows) in [(60, 50), (160, 125)] {
            let mut m = grid(columns, rows, 25.0);
            let (_, world) = load(forest(40));
            let opts = GenOptions::default();
            for (name, step) in [
                ("hiding", compute_hiding_spots as Step),
                ("sniper", compute_sniper_spots),
            ] {
                let start = Instant::now();
                step(&mut m, &world, &opts, &mut |_| Ok(())).unwrap();
                println!("{} areas, {name}: {:?}", m.areas.len(), start.elapsed());
            }
            let spots: usize = m.areas.iter().map(|a| a.hiding_spots.len()).sum();
            println!("{spots} spots");
        }
    }
}
