//! Finds ladders and connects them to the areas at their ends.
//!
//! How a ladder is made from its extent and how it is connected follow the
//! engine. Which things in a map are ladders is EasyMesh's own rule, as the
//! engine's generator looks for none outside Left 4 Dead.

use glam::{vec3, Vec3};

use super::connect::find_first_area_in_direction;
use super::sample::moved;
use super::{AreaStore, GenOptions, GENERATION_STEP_SIZE};
use crate::bsp::Entity;
use crate::collision::{Trace, TraceFilter, World, CONTENTS_LADDER, MASK_NPCSOLID_BRUSHONLY};
use crate::nav::{Dir, NavLadder};

/// The engine's maps end this far from the origin, along each axis.
const MAX_COORD: f32 = 16384.0;

/// The width of a ladder that has only two end points: that of a player.
const USEABLE_LADDER_WIDTH: f32 = 32.0;

/// The ladders of a map, not connected to anything yet; none unless
/// `opts.ladders` is set. `entities` are those that `world` was made from.
///
/// These are EasyMesh's rules for what is a ladder, in the order of the ids,
/// which start at 1:
///
/// 1. Each world brush with `CONTENTS_LADDER`. Brushes that touch are not
///    joined.
/// 2. Each `func_simpleladder`, by the box around its brushes. This is what
///    Left 4 Dead does. There are none if `world` has no brush entities.
/// 3. Each `func_useableladder`, from its `point0` to its `point1`. It is 32
///    wide and faces away from the wall beside it.
///
/// Anything outside the space a map can have is left out.
pub fn build_ladders(world: &World, entities: &[Entity], opts: &GenOptions) -> Vec<NavLadder> {
    if !opts.ladders {
        return Vec::new();
    }
    let of_class = |class: &'static str| {
        let all = entities.iter().enumerate();
        all.filter(move |(_, entity)| entity.classname().eq_ignore_ascii_case(class))
    };

    let brushes = world
        .brushes_with_contents(CONTENTS_LADDER)
        .map(|brush| (brush.mins, brush.maxs));
    let simple = of_class("func_simpleladder").filter_map(|(i, _)| world.entity_bounds(i));
    let from_boxes = brushes
        .chain(simple)
        .filter(|&(mins, maxs)| is_in_map(mins) && is_in_map(maxs))
        .map(|(mins, maxs)| ladder_in_box(world, mins, maxs));

    let useable = of_class("func_useableladder").filter_map(|(_, entity)| {
        let (a, b) = (entity.vec3("point0")?, entity.vec3("point1")?);
        if !is_in_map(a) || !is_in_map(b) {
            return None;
        }
        // The game too takes them either way round.
        let (top, bottom) = if a.z < b.z { (b, a) } else { (a, b) };
        let facing = open_side(world, top, bottom);
        Some(ladder_between(
            world,
            top,
            bottom,
            USEABLE_LADDER_WIDTH,
            facing,
        ))
    });

    let mut ladders: Vec<_> = from_boxes.chain(useable).collect();
    for (ladder, id) in ladders.iter_mut().zip(1..) {
        ladder.id = id;
    }
    ladders
}

fn is_in_map(pos: Vec3) -> bool {
    pos.abs().cmple(Vec3::splat(MAX_COORD)).all()
}

/// The bottom and then the top of each ladder, with the way it faces, as
/// [`Sampler::new`](super::Sampler::new) takes them.
pub fn ladder_ends(ladders: &[NavLadder]) -> Vec<(Vec3, Dir)> {
    let ends = |ladder: &NavLadder| [(ladder.bottom, ladder.dir), (ladder.top, ladder.dir)];
    ladders.iter().flat_map(ends).collect()
}

/// The ladder that fills a box, as in the engine. It spans the longer side of
/// the box, and faces north or west if there is something on the other side of
/// it, else south or east.
fn ladder_in_box(world: &World, mins: Vec3, maxs: Vec3) -> NavLadder {
    let middle = (mins + maxs) / 2.0;
    let top = vec3(middle.x, middle.y, maxs.z);
    let bottom = vec3(middle.x, middle.y, mins.z);
    let size = maxs - mins;
    let (width, positive) = if size.x > size.y {
        (size.x, Dir::South)
    } else {
        (size.y, Dir::East)
    };
    let facing = if is_blocked_beside(world, top, bottom, positive) {
        positive.opposite()
    } else {
        positive
    };
    ladder_between(world, top, bottom, width, facing)
}

/// Whether anything is one step to the `side` of a ladder. The ends are left
/// out, as there may be a floor or ceiling.
fn is_blocked_beside(world: &World, top: Vec3, bottom: Vec3, side: Dir) -> bool {
    let inward = vec3(0.0, 0.0, GENERATION_STEP_SIZE / 2.0);
    let from = moved(bottom + inward, side, GENERATION_STEP_SIZE);
    let to = moved(top - inward, side, GENERATION_STEP_SIZE);
    !is_clear(&line(world, from, to))
}

/// EasyMesh's rule for the way a ladder without a surface faces: away from the
/// side that is blocked, if the opposite one is open. East and west are tried
/// first, then south and north. If that settles nothing, it is east, or west
/// if the east is blocked, as for a box as long as it is wide.
fn open_side(world: &World, top: Vec3, bottom: Vec3) -> Dir {
    let blocked = |side| is_blocked_beside(world, top, bottom, side);
    for side in [Dir::East, Dir::South] {
        match (blocked(side), blocked(side.opposite())) {
            (true, false) => return side.opposite(),
            (false, true) => return side,
            _ => {}
        }
    }
    if blocked(Dir::East) {
        Dir::West
    } else {
        Dir::East
    }
}

/// The ladder between two points, as in the engine: each end moves inward to
/// the first place with room in front of it, if there is one. The id is 0.
fn ladder_between(world: &World, top: Vec3, bottom: Vec3, width: f32, facing: Dir) -> NavLadder {
    const CLEARANCE: f32 = 32.0;
    const STEP: f32 = 10.0;

    let outward = surface_normal(world, top, bottom, facing) * CLEARANCE;
    let length = (top - bottom).length();
    let along = (top - bottom).normalize_or_zero();
    let first_reachable = |end: Vec3, inward: Vec3| {
        (0..)
            .map(|step| step as f32 * STEP)
            .take_while(|&distance| distance <= length)
            .map(|distance| end + distance * inward)
            .find(|&on| is_clear(&line(world, on, on + outward)))
            .unwrap_or(end)
    };
    let (bottom, top) = (first_reachable(bottom, along), first_reachable(top, -along));
    NavLadder {
        id: 0,
        width,
        top,
        bottom,
        length: (top - bottom).length(),
        dir: facing,
        top_forward: 0,
        top_left: 0,
        top_right: 0,
        top_behind: 0,
        bottom_area: 0,
    }
}

/// The normal of the climbable surface behind the middle of a ladder, or
/// `facing` if there is none.
///
/// In the engine a material can make a surface climbable too, but materials
/// are not in the map file.
fn surface_normal(world: &World, top: Vec3, bottom: Vec3, facing: Dir) -> Vec3 {
    let normal = moved(Vec3::ZERO, facing, 1.0);
    let from = (top + bottom) * 0.5 + normal * 5.0;
    let hit = line(world, from, from - normal * 32.0);
    if hit.fraction != 1.0 && hit.contents & CONTENTS_LADDER != 0 {
        hit.normal
    } else {
        normal
    }
}

fn line(world: &World, from: Vec3, to: Vec3) -> Trace {
    world.trace_line(from, to, MASK_NPCSOLID_BRUSHONLY, TraceFilter::None)
}

fn is_clear(trace: &Trace) -> bool {
    trace.fraction == 1.0 && !trace.start_solid
}

/// Connects each ladder to the area at its bottom and those around its top,
/// once the areas are finished. Follows the engine, including that:
///
/// - The area behind a ladder can be climbed down from, but the ladder forgets
///   it. If the same area is also ahead, left or right, the first of those is
///   forgotten instead.
/// - The top moves to the highest connected area; `length` stays as it was.
/// - If the bottom is out of a player's reach, the area there does not list the
///   ladder, though the ladder still names the area.
pub fn connect_ladders(
    ladders: &mut [NavLadder],
    areas: &mut AreaStore,
    world: &World,
    opts: &GenOptions,
) {
    for ladder in ladders {
        connect_ladder(ladder, areas, world, opts);
    }
}

fn connect_ladder(ladder: &mut NavLadder, areas: &mut AreaStore, world: &World, opts: &GenOptions) {
    const MAX_DISTANCE: f32 = 10000.0;
    const TOP_RANGE: f32 = 75.0;
    const MAX_BENEATH: f32 = 120.0;
    /// The top has to end up this far above the bottom.
    const MIN_RISE: f32 = 5.0;

    let half_width = opts.hull.half_width;
    // Where someone on the ladder is.
    let climber_at = |end: Vec3| {
        let raised = end + vec3(0.0, 0.0, GENERATION_STEP_SIZE);
        moved(raised, ladder.dir, half_width)
    };

    let bottom_area = areas.nearest_area(world, climber_at(ladder.bottom), MAX_DISTANCE, opts);
    if let Some(area) = bottom_area {
        forget_ladder(areas, area, ladder.id);
        areas.get_mut(area).ladders_up.push(ladder.id);
    }

    let start = climber_at(ladder.top);
    let beneath = MAX_BENEATH.min(ladder.top.z - ladder.bottom.z + half_width);
    let find = |dir, range| {
        find_first_area_in_direction(areas, world, opts, start, dir, range, beneath)
            .map(|(area, _)| area)
            .filter(|&area| Some(area) != bottom_area)
    };
    // It has the wall ahead and its back to open space, so it looks further there.
    let mut around = [
        find(ladder.dir.opposite(), TOP_RANGE),
        find(ladder.dir.left(), TOP_RANGE),
        find(ladder.dir.right(), TOP_RANGE),
        find(ladder.dir, 2.0 * TOP_RANGE),
    ];
    for area in around.into_iter().flatten() {
        forget_ladder(areas, area, ladder.id);
        areas.get_mut(area).ladders_down.push(ladder.id);
    }
    if around[3].is_some() {
        let first = around.iter().position(|&area| area == around[3]);
        around[first.unwrap_or(3)] = None;
    }

    let highest = around
        .into_iter()
        .flatten()
        .map(|area| areas.closest_point_on(area, ladder.top).z)
        .fold(ladder.bottom.z + MIN_RISE, f32::max);
    if highest > ladder.bottom.z + MIN_RISE {
        ladder.top.z = highest;
    }

    if let Some(area) = bottom_area {
        let ground = areas.closest_point_on(area, ladder.bottom);
        if ladder.bottom.z - ground.z > opts.hull.height {
            forget_ladder(areas, area, ladder.id);
        }
    }

    ladder.bottom_area = bottom_area.unwrap_or(0);
    [
        ladder.top_forward,
        ladder.top_left,
        ladder.top_right,
        ladder.top_behind,
    ] = around.map(|area| area.unwrap_or(0));
}

/// Takes a ladder off both lists of an area.
fn forget_ladder(areas: &mut AreaStore, area: u32, ladder: u32) {
    let area = areas.get_mut(area);
    area.ladders_up.retain(|&id| id != ladder);
    area.ladders_down.retain(|&id| id != ladder);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bsp::MapBuilder;
    use crate::collision::CONTENTS_SOLID;
    use crate::gen::test_support::{all, extent, load, Generated};
    use crate::nav::NavMesh;
    use crate::testmaps::{empty_room, flat_room, ladder_room, platform_room};

    fn on() -> GenOptions {
        GenOptions {
            ladders: true,
            ..GenOptions::default()
        }
    }

    fn build(map: MapBuilder) -> Vec<NavLadder> {
        let (bsp, world) = load(map);
        build_ladders(&world, &bsp.entities, &on())
    }

    fn generate(map: MapBuilder, opts: &GenOptions) -> Generated {
        let mut made = Generated::merged(map, &[], opts);
        made.refine(opts);
        made
    }

    /// A ladder that is not connected.
    fn ladder(id: u32, bottom: Vec3, top: Vec3, dir: Dir) -> NavLadder {
        NavLadder {
            id,
            width: 32.0,
            top,
            bottom,
            length: top.distance(bottom),
            dir,
            top_forward: 0,
            top_left: 0,
            top_right: 0,
            top_behind: 0,
            bottom_area: 0,
        }
    }

    /// A place beside a ladder in the middle of the room that faces `dir`:
    /// `ahead` of someone climbing it, and `left` for someone with their back to
    /// it, which is how the engine names the sides.
    fn seen(dir: Dir, ahead: f32, left: f32, z: f32) -> Vec3 {
        moved(
            moved(vec3(0.0, 0.0, z), dir.opposite(), ahead),
            dir.left(),
            left,
        )
    }

    /// The corners of a box given as `[ahead, left, z]`.
    fn seen_box(dir: Dir, a: [f32; 3], b: [f32; 3]) -> (Vec3, Vec3) {
        let (a, b) = (seen(dir, a[0], a[1], a[2]), seen(dir, b[0], b[1], b[2]));
        (a.min(b), a.max(b))
    }

    /// `flat_room` with a ladder brush, 32 wide and 160 high, on a wall.
    fn on_wall(dir: Dir) -> MapBuilder {
        let rungs = seen_box(dir, [-2.0, -16.0, 0.0], [2.0, 16.0, 160.0]);
        let wall = seen_box(dir, [2.0, -100.0, 0.0], [100.0, 100.0, 160.0]);
        flat_room()
            .box_with(rungs.0, rungs.1, CONTENTS_LADDER, 0)
            .solid_box(wall.0, wall.1)
    }

    fn useable(map: MapBuilder, point0: &str, point1: &str) -> MapBuilder {
        map.entity(&[
            ("classname", "func_useableladder"),
            ("point0", point0),
            ("point1", point1),
        ])
    }

    #[test]
    fn brush_ladder_is_found() {
        // The end at z = 0 is in the floor, so the bottom is one step up.
        let expected = ladder(1, vec3(98., 0., 10.), vec3(98., 0., 160.), Dir::West);
        assert_eq!(build(ladder_room(160.0)), [expected]);
    }

    #[test]
    fn brush_ladders_face_away_from_the_wall() {
        for dir in Dir::ALL {
            let expected = ladder(1, vec3(0., 0., 10.), vec3(0., 0., 160.), dir);
            assert_eq!(build(on_wall(dir)), [expected]);
        }
    }

    #[test]
    fn a_ladder_in_the_open_faces_south_or_east() {
        let dir_and_width = |x: f32, y: f32| {
            let (mins, maxs) = (vec3(-x, -y, 0.0), vec3(x, y, 160.0));
            let found = build(flat_room().box_with(mins, maxs, CONTENTS_LADDER, 0));
            (found[0].dir, found[0].width)
        };
        assert_eq!(dir_and_width(20.0, 2.0), (Dir::South, 40.0));
        assert_eq!(dir_and_width(2.0, 20.0), (Dir::East, 40.0));
        assert_eq!(dir_and_width(8.0, 8.0), (Dir::East, 16.0));
    }

    #[test]
    fn ends_move_past_what_is_in_front_of_them() {
        for dir in Dir::ALL {
            // Beyond the line that finds the wall, but in the way of the ends.
            let with = |map: MapBuilder, low: f32, high: f32| {
                let (mins, maxs) = seen_box(dir, [-32.0, -8.0, low], [-27.0, 8.0, high]);
                map.solid_box(mins, maxs)
            };
            let extent = |map: MapBuilder| {
                let found = build(map).remove(0);
                assert_eq!(found.dir, dir);
                assert_eq!(found.length, found.top.z - found.bottom.z);
                (found.bottom.z, found.top.z)
            };
            let both = with(with(on_wall(dir), 0.0, 25.0), 145.0, 170.0);
            assert_eq!(extent(both), (30.0, 140.0));
            // With no room anywhere they stay.
            assert_eq!(extent(with(on_wall(dir), 0.0, 170.0)), (0.0, 160.0));
        }
    }

    #[test]
    fn useable_ladder_entity_is_found() {
        let expected = ladder(1, vec3(84., 0., 1.), vec3(84., 0., 161.), Dir::West);
        for (point0, point1) in [("84 0 161", "84 0 1"), ("84 0 1", "84 0 161")] {
            let map = useable(platform_room(160.0), point0, point1);
            assert_eq!(build(map), std::slice::from_ref(&expected));
        }
    }

    #[test]
    fn useable_ladders_face_their_open_side() {
        let dir_of = |walls: &[Dir]| {
            let map = walls.iter().fold(empty_room(), |map, dir| {
                let (mins, maxs) =
                    seen_box(dir.opposite(), [16.0, -30.0, 0.0], [32.0, 30.0, 180.0]);
                map.solid_box(mins, maxs)
            });
            build(useable(map, "0 0 161", "0 0 1"))[0].dir
        };
        for wall in Dir::ALL {
            assert_eq!(dir_of(&[wall]), wall.opposite());
        }
        use Dir::*;
        assert_eq!(dir_of(&[]), East);
        assert_eq!(dir_of(&[East, West]), West);
        assert_eq!(dir_of(&[East, West, North]), South);
        assert_eq!(dir_of(&[North, South]), East);
        assert_eq!(dir_of(&[North, East]), West);
        assert_eq!(dir_of(&Dir::ALL), West);
    }

    // The way out of a slanted face that can be climbed misses the crate that
    // is straight in front of it.
    #[test]
    fn ends_are_checked_along_the_normal_of_a_climbable_face() {
        let bottom_with = |contents: u32| {
            let out = vec3(-1.0, -1.0, 0.0).normalize();
            let sides = [
                (out, out.x * 15.0),
                (Vec3::X, 150.0),
                (Vec3::Y, 150.0),
                (Vec3::NEG_X, 150.0),
                (Vec3::NEG_Y, 150.0),
                (Vec3::Z, 200.0),
                (Vec3::NEG_Z, 0.0),
            ];
            let map = empty_room()
                .brush(&sides, contents)
                .solid_box(vec3(-32.0, -4.0, 0.0), vec3(-20.0, 4.0, 12.0));
            // The world has a ladder brush too, which gets the first id.
            let found = build(useable(map, "0 0 161", "0 0 1")).pop().unwrap();
            assert_eq!(found.dir, Dir::West);
            found.bottom.z
        };
        assert_eq!(bottom_with(CONTENTS_SOLID), 21.0);
        assert_eq!(bottom_with(CONTENTS_SOLID | CONTENTS_LADDER), 1.0);
    }

    #[test]
    fn simple_ladder_is_found_by_the_box_around_its_brushes() {
        let half = |y: f32| (vec3(96., y, 0.), vec3(100., y + 16., 160.), CONTENTS_LADDER);
        let map = platform_room(160.0).brush_entity(
            &[("classname", "Func_SimpleLadder"), ("origin", "0 50 0")],
            &[half(-16.0), half(0.0)],
        );
        let expected = ladder(1, vec3(98., 50., 10.), vec3(98., 50., 160.), Dir::West);
        assert_eq!(build(map), [expected]);
    }

    #[test]
    fn ids_go_by_kind_and_then_by_place_in_the_map() {
        let rungs = |y: f32| (vec3(96., y - 8., 0.), vec3(100., y + 8., 160.));
        let simple = |map: MapBuilder, y: f32| {
            let (mins, maxs) = rungs(y);
            let class = [("classname", "func_simpleladder")];
            map.brush_entity(&class, &[(mins, maxs, CONTENTS_LADDER)])
        };
        let mut map = useable(platform_room(160.0), "84 -100 161", "84 -100 1");
        map = useable(map, "84 100 161", "84 100 1");
        map = simple(simple(map, 50.0), -50.0);
        // These touch, but stay two.
        for y in [8.0, -8.0] {
            let (mins, maxs) = rungs(y);
            map = map.box_with(mins, maxs, CONTENTS_LADDER, 0);
        }
        let found = build(map);
        let ids: Vec<_> = found.iter().map(|l| (l.id, l.bottom.y)).collect();
        let expected = [
            (1, 8.),
            (2, -8.),
            (3, 50.),
            (4, -50.),
            (5, -100.),
            (6, 100.),
        ];
        assert_eq!(ids, expected);
        let ends = ladder_ends(&found);
        assert_eq!(ends.len(), 12);
        let first = [
            (vec3(98., 8., 10.), Dir::West),
            (vec3(98., 8., 160.), Dir::West),
        ];
        assert_eq!(ends[..2], first);
        assert_eq!(ends[10].0, vec3(84., 100., 1.));
    }

    #[test]
    fn broken_ladder_entities_are_left_out() {
        let mut map = flat_room();
        for point1 in ["", "0 0", "0 0 nan", "0 0 1e30", "0 0 -16385"] {
            map = useable(map, "0 0 100", point1);
        }
        let map = map.entity(&[("classname", "func_simpleladder")]);
        assert_eq!(build(map), []);
        // Two equal points are odd but harmless.
        let point = build(useable(flat_room(), "0 0 50", "0 0 50"));
        assert_eq!((point.len(), point[0].length), (1, 0.0));
    }

    #[test]
    fn map_without_ladders_has_none() {
        assert_eq!(build(flat_room()), []);
        let made = generate(flat_room(), &on());
        assert!(made.ladders.is_empty());
    }

    fn heights(made: &Generated) -> Vec<f32> {
        let nodes = made.nodes.iter_newest_first();
        nodes.map(|id| made.nodes.get(id).pos.z).collect()
    }

    fn is_all_on_the_floor(made: &Generated) -> bool {
        heights(made).iter().all(|&z| z < 1.0)
    }

    #[test]
    fn platform_is_sampled_only_because_of_the_ladder() {
        let with = heights(&generate(ladder_room(240.0), &on()));
        let on_platform = with.iter().filter(|&z| (z - 240.0).abs() < 0.1);
        // Samples from x = 100 to 175 and y = -175 to 175.
        assert_eq!(on_platform.count(), 4 * 15);
        assert!(is_all_on_the_floor(&generate(platform_room(240.0), &on())));
    }

    #[test]
    fn by_default_ladders_are_ignored() {
        let opts = GenOptions::default();
        for map in [
            ladder_room(240.0),
            useable(platform_room(240.0), "84 0 241", "84 0 1"),
        ] {
            let made = generate(map, &opts);
            assert!(made.ladders.is_empty() && ladder_ends(&made.ladders).is_empty());
            assert!(is_all_on_the_floor(&made));
            let areas = all(&made.areas);
            assert!(!areas.is_empty());
            for area in areas {
                assert!(area.ladders_up.is_empty() && area.ladders_down.is_empty());
            }
        }
    }

    #[test]
    fn ladder_connects_bottom_and_top_areas() {
        for height in [160.0, 240.0] {
            let made = generate(ladder_room(height), &on());
            let [ladder] = &made.ladders[..] else {
                panic!("one ladder")
            };
            let (top, bottom) = (ladder.top_forward, ladder.bottom_area);
            for area in all(&made.areas) {
                let up: &[u32] = if area.id == bottom { &[1] } else { &[] };
                let down: &[u32] = if area.id == top { &[1] } else { &[] };
                assert_eq!((&area.ladders_up[..], &area.ladders_down[..]), (up, down));
            }
            let [west, north, east, south] = extent(made.areas.get(top));
            assert!(west == 100.0 && east > 100.0 && north <= 0.0 && south >= 0.0);
            let z = made.areas.get(top).nw.z;
            assert!((z - height).abs() < 0.1);
            let [west, north, east, south] = extent(made.areas.get(bottom));
            assert!(west < 75.0 && east >= 75.0 && north <= 0.0 && south >= 0.0);
            assert!(made.areas.get(bottom).nw.z.abs() < 0.1);

            let expected = NavLadder {
                top_forward: top,
                bottom_area: bottom,
                length: height - 10.0,
                ..self::ladder(1, vec3(98., 0., 10.), vec3(98., 0., z), Dir::West)
            };
            assert_eq!(*ladder, expected);

            let mesh = NavMesh {
                bsp_size: 0,
                analyzed: false,
                places: Vec::new(),
                ladders: made.ladders,
                areas: made.areas.into_nav_areas(),
            };
            assert_eq!(mesh.validate(), Ok(()));
        }
    }

    /// Hand-made areas around a ladder in the middle of an empty room.
    struct Around {
        areas: AreaStore,
        ladder: NavLadder,
    }

    impl Around {
        fn new(dir: Dir, bottom: f32, top: f32) -> Around {
            Around {
                areas: AreaStore::default(),
                ladder: ladder(7, vec3(0., 0., bottom), vec3(0., 0., top), dir),
            }
        }

        /// Adds a level area, given as seen from the ladder.
        fn add(&mut self, ahead: [f32; 2], left: [f32; 2], z: f32) -> u32 {
            let dir = self.ladder.dir;
            let (nw, se) = seen_box(dir, [ahead[0], left[0], z], [ahead[1], left[1], z]);
            let (ne, sw) = (vec3(se.x, nw.y, z), vec3(nw.x, se.y, z));
            self.areas.create(nw, ne, se, sw)
        }

        fn connect(&mut self) {
            self.areas.rebuild_grid();
            let world = load(empty_room()).1;
            let ladder = std::slice::from_mut(&mut self.ladder);
            connect_ladders(ladder, &mut self.areas, &world, &GenOptions::default());
        }

        /// The areas ahead, left, right, behind and at the bottom.
        fn connected(&self) -> [u32; 5] {
            let l = &self.ladder;
            [
                l.top_forward,
                l.top_left,
                l.top_right,
                l.top_behind,
                l.bottom_area,
            ]
        }

        /// Whether an area lists the ladder as going up and as going down.
        fn listed(&self, area: u32) -> (bool, bool) {
            let area = self.areas.get(area);
            let listed = |ids: &[u32]| match ids {
                [] => false,
                [7] => true,
                other => panic!("lists {other:?}"),
            };
            (listed(&area.ladders_up), listed(&area.ladders_down))
        }
    }

    const NARROW: [f32; 2] = [-20.0, 20.0];

    #[test]
    fn each_side_of_the_top_gets_its_own_area() {
        for dir in Dir::ALL {
            let mut a = Around::new(dir, 1.0, 201.0);
            let beyond_wall = a.add([10., 60.], NARROW, 0.);
            let bottom = a.add([-60., -10.], NARROW, 0.);
            let ahead = a.add([5., 70.], NARROW, 200.);
            let left = a.add([-30., -10.], [45., 80.], 202.);
            let right = a.add([-30., -10.], [-80., -45.], 205.);
            // Further off than the others may be.
            let behind = a.add([-180., -135.], NARROW, 210.);
            a.connect();
            assert_eq!(a.connected(), [ahead, left, right, 0, bottom], "{dir:?}");
            assert_eq!(a.listed(bottom), (true, false));
            for top in [ahead, left, right, behind] {
                assert_eq!(a.listed(top), (false, true));
            }
            assert_eq!(a.listed(beyond_wall), (false, false));
            // To the highest that is still connected.
            assert_eq!(a.ladder.top, vec3(0., 0., 205.));
            assert_eq!((a.ladder.bottom.z, a.ladder.length), (1.0, 200.0));
        }
    }

    #[test]
    fn an_area_behind_that_is_also_elsewhere_frees_the_first_slot() {
        let mut a = Around::new(Dir::West, 1.0, 201.0);
        let bottom = a.add([-60., -10.], NARROW, 0.);
        let top = a.add([-100., 100.], NARROW, 200.);
        a.connect();
        assert_eq!(a.connected(), [0, 0, 0, top, bottom]);
        assert_eq!(a.listed(top), (false, true));
        assert_eq!(a.ladder.top.z, 200.0);

        let mut a = Around::new(Dir::West, 1.0, 201.0);
        let bottom = a.add([-60., -10.], NARROW, 0.);
        let top = a.add([-100., 100.], [-100., 100.], 200.);
        a.connect();
        assert_eq!(a.connected(), [0, top, top, top, bottom]);
        assert_eq!(a.listed(top), (false, true));
    }

    #[test]
    fn sides_other_than_behind_are_searched_for_75_units() {
        for (near, found) in [(70.0, true), (80.0, false)] {
            let mut a = Around::new(Dir::West, 1.0, 201.0);
            a.add([-60., -10.], NARROW, 0.);
            let left = a.add([-30., -10.], [near, 120.], 200.);
            a.connect();
            assert_eq!(a.connected()[1], if found { left } else { 0 });
        }
    }

    #[test]
    fn the_top_reaches_down_120_or_the_length_and_a_bit() {
        // The search begins 25 above the top.
        for (top, z, found) in [
            (201.0, 107.0, true),
            (201.0, 105.0, false),
            (61.0, 11.0, true),
            (61.0, 9.0, false),
        ] {
            let mut a = Around::new(Dir::West, 1.0, top);
            a.add([-60., -10.], NARROW, 1.);
            let ahead = a.add([5., 70.], NARROW, z);
            a.connect();
            assert_eq!(a.connected()[0], if found { ahead } else { 0 });
            assert_eq!(a.ladder.top.z, if found { z } else { top });
        }
    }

    #[test]
    fn the_bottom_area_is_not_a_top_area() {
        let mut a = Around::new(Dir::West, 1.0, 61.0);
        let floor = a.add([-190., 190.], [-190., 190.], 12.);
        a.connect();
        assert_eq!(a.connected(), [0, 0, 0, 0, floor]);
        assert_eq!(a.listed(floor), (true, false));
        assert_eq!(a.ladder.top.z, 61.0);
    }

    #[test]
    fn a_bottom_out_of_reach_cannot_be_climbed_from() {
        for (bottom, reachable) in [(71.0, true), (71.5, false)] {
            let mut a = Around::new(Dir::West, bottom, 240.0);
            let floor = a.add([-60., -10.], NARROW, 0.);
            a.connect();
            assert_eq!(a.connected(), [0, 0, 0, 0, floor]);
            assert_eq!(a.listed(floor), (reachable, false));
        }
    }

    // Only sloped areas are this low where they are closest to the ladder.
    #[test]
    fn a_top_barely_above_the_bottom_does_not_move() {
        for (z, top) in [(5.0, 61.0), (6.5, 6.5)] {
            let mut a = Around::new(Dir::West, 1.0, 61.0);
            let bottom = a.add([-60., -10.], NARROW, 0.);
            let far_z = z + 1.5 * 65.0;
            let ahead = a.areas.create(
                vec3(5., -20., z),
                vec3(70., -20., far_z),
                vec3(70., 20., far_z),
                vec3(5., 20., z),
            );
            a.connect();
            assert_eq!(a.connected(), [ahead, 0, 0, 0, bottom]);
            assert_eq!(a.ladder.top.z, top);
        }
    }

    #[test]
    fn without_areas_nothing_changes() {
        let mut a = Around::new(Dir::North, 1.0, 201.0);
        let before = a.ladder.clone();
        a.connect();
        assert_eq!(a.ladder, before);
    }
}
