//! Whole maps through the public API, from `.bsp` bytes to a mesh.

mod common;

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::collision::{CONTENTS_LADDER, CONTENTS_SOLID};
use easymesh_core::testmaps::fnv1a;
use easymesh_core::{
    generate, read_nav, write_nav, AnalysisOptions, Bsp, GenControl, GenError, GenOptions,
    GenOutput, NavArea, NavAttr, NoControl, Phase, Progress, SolidOptions, World,
};
use glam::vec3;

fn load(bytes: &[u8]) -> (Bsp, World) {
    let bsp = Bsp::parse(bytes).expect("built map parses");
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    (bsp, world)
}

fn gen_with(
    map: MapBuilder,
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    let (bsp, world) = load(&map.build());
    generate(&bsp, &world, opts, ctl)
}

fn gen(map: MapBuilder) -> Result<GenOutput, GenError> {
    gen_with(map, &GenOptions::default(), &mut NoControl)
}

fn with_ladders() -> GenOptions {
    GenOptions {
        ladders: true,
        ..GenOptions::default()
    }
}

fn nav_bytes(out: &GenOutput) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_nav(&out.mesh, &mut bytes).unwrap();
    bytes
}

fn player_start(map: MapBuilder, origin: &str) -> MapBuilder {
    map.entity(&[("classname", "info_player_start"), ("origin", origin)])
}

/// The heights of the corners, lowest and highest.
fn z_range(area: &NavArea) -> (f32, f32) {
    let heights = [area.nw.z, area.ne_z, area.se.z, area.sw_z];
    let low = heights.into_iter().fold(f32::INFINITY, f32::min);
    (low, heights.into_iter().fold(f32::NEG_INFINITY, f32::max))
}

/// A floor from -`half` to `half` along X and Y, with the shared spawn.
fn open_floor(half: f32) -> MapBuilder {
    let map = MapBuilder::new().solid_box(vec3(-half, -half, -16.0), vec3(half, half, 0.0));
    player_start(map, "-100 0 1")
}

/// A displacement over the square from -`half` to `half`.
fn hill(map: MapBuilder, half: f32, height: impl Fn(usize, usize) -> f32) -> MapBuilder {
    let corners = [(-half, -half), (-half, half), (half, half), (half, -half)];
    let heights: Vec<f32> = (0..81).map(|i| height(i / 9, i % 9)).collect();
    map.displacement(corners.map(|(x, y)| vec3(x, y, 0.0)), 3, &heights)
}

/// Two levels, a staircase, a fence between two sample positions, and a tower
/// that only a ladder leads to.
fn everything() -> MapBuilder {
    let mut map = two_levels(18.0)
        .solid_box(vec3(-64.0, -200.0, 0.0), vec3(-61.0, -50.0, 40.0))
        .solid_box(vec3(100.0, -200.0, 18.0), vec3(200.0, -100.0, 260.0));
    for step in 0..4 {
        let south = 25.0 + 32.0 * step as f32;
        let top = 16.0 * (step + 1) as f32;
        map = map.solid_box(vec3(-200.0, south, 0.0), vec3(-50.0, 200.0, top));
    }
    let ladder = (vec3(96.0, -166.0, 18.0), vec3(100.0, -134.0, 260.0));
    map.box_with(ladder.0, ladder.1, CONTENTS_LADDER, 0)
}

#[test]
fn flat_room_end_to_end() {
    let out = gen(flat_room()).unwrap();
    let stats = &out.stats;
    assert_eq!((stats.nodes, stats.areas, stats.ladders), (225, 1, 0));
    assert_eq!(stats.connections, 0);
    assert_eq!(stats.seed_class, "info_player_start");
    assert!(!stats.seed_fallback);
    assert!(!out.mesh.analyzed && out.mesh.places.is_empty());

    let bytes = nav_bytes(&out);
    assert_eq!(
        bytes[..12],
        [0xCE, 0xFA, 0xED, 0xFE, 16, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(read_nav(&bytes).unwrap(), out.mesh);
}

#[test]
fn header_carries_the_map_file_size() {
    let bytes = flat_room().build();
    let (bsp, world) = load(&bytes);
    let out = generate(&bsp, &world, &GenOptions::default(), &mut NoControl).unwrap();
    assert_eq!(out.mesh.bsp_size as usize, bytes.len());
}

#[test]
fn stats_describe_the_mesh() {
    let out = gen_with(everything(), &with_ladders(), &mut NoControl).unwrap();
    let links = |area: &NavArea| area.connections.iter().map(Vec::len).sum::<usize>();
    let connections: usize = out.mesh.areas.iter().map(links).sum();
    assert!(connections > 0);
    assert_eq!(out.stats.connections, connections);
    assert_eq!(out.stats.areas, out.mesh.areas.len());
    assert_eq!(out.stats.ladders, out.mesh.ladders.len());
}

#[test]
fn every_kind_of_ground_is_covered() {
    let out = gen_with(everything(), &with_ladders(), &mut NoControl).unwrap();
    let areas = &out.mesh.areas;
    let level_at = |z: f32| {
        areas.iter().any(|a| {
            let (low, high) = z_range(a);
            (low - z).abs() < 0.1 && (high - z).abs() < 0.1
        })
    };
    assert!(level_at(0.0) && level_at(18.0) && level_at(64.0) && level_at(260.0));
    assert!(areas.iter().any(|a| a.attributes.contains(NavAttr::STAIRS)));
    // The fence's top, although nothing was sampled on it.
    assert!(level_at(40.0));

    let [ladder] = &out.mesh.ladders[..] else {
        panic!("{:?}", out.mesh.ladders);
    };
    assert!(ladder.bottom_area != 0 && ladder.top_forward != 0);
    // Without ladders nothing leads up the tower.
    let without = gen(everything()).unwrap();
    assert_eq!(without.stats.ladders, 0);
    assert!(without.mesh.areas.iter().all(|a| z_range(a).1 < 100.0));
}

#[test]
fn output_is_deterministic() {
    let bytes = everything().build();
    let from_fresh_parse = || {
        let (bsp, world) = load(&bytes);
        nav_bytes(&generate(&bsp, &world, &with_ladders(), &mut NoControl).unwrap())
    };
    let first = from_fresh_parse();
    assert!(first == from_fresh_parse(), "differs between parses");

    let bsp = Bsp::parse(&bytes).unwrap();
    for _ in 0..2 {
        let world = World::from_bsp(&bsp, &SolidOptions::default());
        let out = generate(&bsp, &world, &with_ladders(), &mut NoControl).unwrap();
        assert!(first == nav_bytes(&out), "differs between worlds");
    }
}

/// The written files have to be the same on every machine and in every version.
/// If a digest is different, the output for the same map and options has changed.
/// That must be deliberate, and the commit that updates the digest has to say
/// why. (The size of the map file is in the output, so a change to `MapBuilder`
/// can show here too.)
#[test]
fn output_matches_the_pinned_digests() {
    let bumps = |a: usize, b: usize| ((a * 7 + b * 13) % 5) as f32 * 9.0;
    let terrain = hill(player_start(MapBuilder::new(), "0 0 200"), 300.0, bumps);
    let defaults = GenOptions::default();
    for (name, map, opts, pinned) in [
        (
            "everything, with ladders",
            everything(),
            with_ladders(),
            0x5e6c_dd8e_bc9e_44a4,
        ),
        (
            "everything",
            everything(),
            defaults.clone(),
            0x7bd7_5d54_5b50_7f45,
        ),
        (
            "displacement floor",
            terrain,
            defaults,
            0x5343_81a4_18fb_f19c,
        ),
    ] {
        let found = fnv1a(&nav_bytes(&gen_with(map, &opts, &mut NoControl).unwrap()));
        assert_eq!(found, pinned, "{name}: the digest is now {found:#018x}");
    }
}

#[test]
fn every_generated_mesh_validates() {
    for (name, map) in [
        ("flat_room", flat_room()),
        ("two_levels 18", two_levels(18.0)),
        ("two_levels 60", two_levels(60.0)),
        ("ramp_room", ramp_room(0.8)),
        ("low_ceiling", low_ceiling(60.0)),
        ("staircase", staircase(4, 16.0, 32.0)),
        ("fence", fence(40.0, 4.0)),
        ("platform_room", platform_room(128.0)),
        ("ladder_room", ladder_room(128.0)),
        ("everything", everything()),
    ] {
        let out = gen_with(map, &with_ladders(), &mut NoControl).unwrap();
        assert_eq!(out.mesh.validate(), Ok(()), "{name}");
        assert!(!out.mesh.areas.is_empty(), "{name}");
        for a in &out.mesh.areas {
            assert!(a.se.x > a.nw.x && a.se.y > a.nw.y, "{name}: {a:?}");
        }
    }
}

#[test]
fn no_spawn_is_an_error() {
    let result = gen(empty_room());
    assert!(matches!(result, Err(GenError::NoSpawn)), "{result:?}");

    let other = empty_room().entity(&[("classname", "info_player_terrorist"), ("origin", "0 0 1")]);
    let opts = GenOptions {
        spawn_fallback: false,
        ..GenOptions::default()
    };
    let result = gen_with(other, &opts, &mut NoControl);
    assert!(matches!(result, Err(GenError::NoSpawn)), "{result:?}");
}

fn assert_no_ground(result: Result<GenOutput, GenError>, expected: &str) {
    match result {
        Err(GenError::SpawnWithoutGround { class }) => assert_eq!(class, expected),
        other => panic!("{other:?}"),
    }
}

#[test]
fn spawn_in_solid_or_over_void_is_an_error() {
    let void = |class| empty_room().entity(&[("classname", class), ("origin", "5000 5000 0")]);
    let no_fallback = GenOptions {
        spawn_fallback: false,
        ..GenOptions::default()
    };
    let result = gen_with(void("info_player_start"), &no_fallback, &mut NoControl);
    assert_no_ground(result, "info_player_start");
    assert_no_ground(gen(void("info_player_coop")), "info_player_coop");

    let block = MapBuilder::new().solid_box(vec3(-100., -100., -1000.), vec3(100., 100., 100.));
    assert_no_ground(gen(player_start(block, "0 0 0")), "info_player_start");

    // The drop starts above a spawn, so one in a thin floor may still work.
    match gen(player_start(empty_room(), "0 0 -8")) {
        Ok(out) => assert!(out.mesh.validate().is_ok() && !out.mesh.areas.is_empty()),
        Err(error) => assert!(
            matches!(error, GenError::SpawnWithoutGround { .. }),
            "{error}"
        ),
    }
}

/// There is ground under the spawn, but only for a single sample.
#[test]
fn spawn_on_a_post_is_an_error() {
    let post = MapBuilder::new().solid_box(vec3(-20., -20., -16.), vec3(20., 20., 0.));
    let result = gen(player_start(post, "0 0 1"));
    assert!(matches!(result, Err(GenError::NoAreas)), "{result:?}");
}

/// Until there is something to add seeds with, the first error stands.
#[test]
fn seeding_everywhere_without_seeds_keeps_the_error() {
    let opts = GenOptions {
        seed_all_walkable: true,
        ..GenOptions::default()
    };
    let result = gen_with(MapBuilder::new(), &opts, &mut NoControl);
    assert!(matches!(result, Err(GenError::NoSpawn)), "{result:?}");
    let nothing = player_start(MapBuilder::new(), "0 0 0");
    let result = gen_with(nothing, &opts, &mut NoControl);
    assert_no_ground(result, "info_player_start");
}

#[test]
fn fallback_spawn_is_reported() {
    let class = "info_player_counterterrorist";
    let out = gen(empty_room().entity(&[("classname", class), ("origin", "0 0 1")])).unwrap();
    assert_eq!(out.stats.seed_class, class);
    assert!(out.stats.seed_fallback);
}

/// Cancels at the report with this number, counting from 1.
struct StopAfter {
    reports: usize,
    seen: Vec<Progress>,
}

impl StopAfter {
    fn new(reports: usize) -> StopAfter {
        let seen = Vec::new();
        StopAfter { reports, seen }
    }
}

impl GenControl for StopAfter {
    fn progress(&mut self, p: Progress) {
        self.seen.push(p);
    }

    fn cancelled(&self) -> bool {
        self.seen.len() >= self.reports
    }
}

#[test]
fn cancel_stops_promptly() {
    let mut ctl = StopAfter::new(2);
    let result = gen_with(open_floor(2000.0), &GenOptions::default(), &mut ctl);
    assert!(matches!(result, Err(GenError::Cancelled)));
    assert_eq!(ctl.seen.len(), 2);
    // One batch of steps, each of which adds one node at most.
    let last = ctl.seen[1];
    assert_eq!(last.phase, Phase::Sampling);
    assert!((1..=1025).contains(&last.current), "{last:?}");
}

#[test]
fn every_report_is_a_chance_to_cancel() {
    let mut all = StopAfter::new(usize::MAX);
    gen_with(everything(), &with_ladders(), &mut all).unwrap();
    for reports in 1..=all.seen.len() {
        let mut ctl = StopAfter::new(reports);
        let result = gen_with(everything(), &with_ladders(), &mut ctl);
        assert!(matches!(result, Err(GenError::Cancelled)), "{reports}");
        assert_eq!(ctl.seen.len(), reports);
    }
}

/// Wants to cancel at the `after`th question since area pass `pass` began.
struct StopInside {
    pass: u64,
    after: usize,
    started: bool,
    asked: Cell<usize>,
}

impl GenControl for StopInside {
    fn progress(&mut self, p: Progress) {
        assert!(!self.started, "went on to {p:?}");
        self.started = p.phase == Phase::CreatingAreas && p.current == self.pass;
    }

    fn cancelled(&self) -> bool {
        self.asked.set(self.asked.get() + usize::from(self.started));
        self.asked.get() >= self.after
    }
}

#[test]
fn slow_passes_can_be_cancelled_inside() {
    let with_pillars = |half: f32| pillars(open_floor(half), half, 200.0, 40.0);
    // The spawn is on the slab, so its area hangs over that of the floor.
    let slab = || {
        let map = empty_room().solid_box(vec3(0.0, -200.0, 100.0), vec3(200.0, 200.0, 116.0));
        player_start(map, "100 0 117")
    };
    // Between two rows of samples, so 14 areas get on top of it.
    let wall = || flat_room().solid_box(vec3(8.0, -200.0, 0.0), vec3(16.0, 200.0, 40.0));
    // The first question about each pass is asked before it begins, the others
    // inside it.
    for (name, pass, map, after) in [
        ("building areas", 0, with_pillars(1000.0), 2),
        ("building areas", 0, with_pillars(1000.0), 10),
        ("merging", 4, with_pillars(400.0), 2),
        ("merging", 4, with_pillars(400.0), 10),
        // Before anything is cut, and after the only cut.
        ("overhangs", 5, slab(), 2),
        ("overhangs", 5, slab(), 3),
        ("obstacle tops", 9, wall(), 2),
        ("obstacle tops", 9, wall(), 10),
    ] {
        let mut ctl = StopInside {
            pass,
            after,
            started: false,
            asked: Cell::new(0),
        };
        let result = gen_with(map, &GenOptions::default(), &mut ctl);
        assert!(matches!(result, Err(GenError::Cancelled)), "{name}");
        assert_eq!(ctl.asked.get(), after, "{name} asked again after stopping");
    }
}

#[test]
fn invalid_options_are_an_error() {
    let opts = GenOptions {
        area_max_size: 0,
        ..GenOptions::default()
    };
    // Checked before the map, which has no spawn.
    let result = gen_with(empty_room(), &opts, &mut NoControl);
    let Err(GenError::InvalidOptions(why)) = result else {
        panic!("{result:?}");
    };
    assert!(why.contains("area_max_size"), "{why}");
}

#[test]
fn progress_phases_arrive_in_order() {
    let mut ctl = StopAfter::new(usize::MAX);
    let out = gen_with(open_floor(400.0), &GenOptions::default(), &mut ctl).unwrap();
    let of_phase = |phase| -> Vec<Progress> {
        let all = ctl.seen.iter().copied();
        all.filter(|p| p.phase == phase).collect()
    };
    let sampling = of_phase(Phase::Sampling);
    let creating = of_phase(Phase::CreatingAreas);
    let finishing = of_phase(Phase::Finishing);
    let in_order = [&sampling[..], &creating, &finishing].concat();
    assert_eq!(ctl.seen, in_order);

    assert!(sampling.len() > 2);
    assert!(sampling.iter().all(|p| p.total.is_none()));
    assert!(sampling.windows(2).all(|p| p[0].current <= p[1].current));
    assert_eq!(sampling.last().unwrap().current, out.stats.nodes as u64);
    for (i, p) in creating.iter().enumerate() {
        assert_eq!(
            (p.current, p.total),
            (i as u64, Some(creating.len() as u64))
        );
    }
    assert!(!creating.is_empty());
    assert_eq!(finishing.len(), 1);
}

fn full_analysis() -> GenOptions {
    GenOptions {
        analysis: AnalysisOptions {
            hiding_spots: true,
            sniper_spots: true,
            encounter_spots: true,
            occupy_times: true,
            visibility: true,
        },
        ..GenOptions::default()
    }
}

#[test]
fn analysis_is_reported_only_when_asked_for() {
    let mut ctl = StopAfter::new(usize::MAX);
    gen_with(flat_room(), &GenOptions::default(), &mut ctl).unwrap();
    assert!(ctl.seen.iter().all(|p| p.phase != Phase::Analyzing));

    let mut ctl = StopAfter::new(usize::MAX);
    let out = gen_with(flat_room(), &full_analysis(), &mut ctl).unwrap();
    let first = ctl.seen.iter().position(|p| p.phase == Phase::Analyzing);
    let first = first.expect("analysis is reported");
    assert_eq!(ctl.seen[first - 1].phase, Phase::CreatingAreas);
    let (finishing, analyzing) = ctl.seen[first..].split_last().unwrap();
    assert_eq!(finishing.phase, Phase::Finishing);
    assert!(analyzing.iter().all(|p| p.phase == Phase::Analyzing));
    let total = 5 * out.stats.areas as u64;
    assert!(analyzing.iter().all(|p| p.total == Some(total)));
    assert!(analyzing.windows(2).all(|p| p[0].current <= p[1].current));
    assert_eq!(analyzing[0].current, 0);
    assert_eq!(analyzing.last().unwrap().current, total);
}

#[test]
fn every_report_of_analysis_is_a_chance_to_cancel() {
    let mut all = StopAfter::new(usize::MAX);
    gen_with(flat_room(), &full_analysis(), &mut all).unwrap();
    let mut tried = 0;
    for (i, p) in all.seen.iter().enumerate() {
        if p.phase == Phase::Analyzing {
            let mut ctl = StopAfter::new(i + 1);
            let result = gen_with(flat_room(), &full_analysis(), &mut ctl);
            assert!(matches!(result, Err(GenError::Cancelled)), "{i}");
            assert_eq!(ctl.seen.len(), i + 1);
            tried += 1;
        }
    }
    assert!(tried > 0);
}

#[test]
fn compressed_map_generates_the_same_mesh() {
    let plain = gen(flat_room()).unwrap();
    let mut compressed = gen(flat_room().compress_lumps(true)).unwrap();
    assert_ne!(compressed.mesh.bsp_size, plain.mesh.bsp_size);
    compressed.mesh.bsp_size = plain.mesh.bsp_size;
    assert_eq!(compressed.mesh, plain.mesh);
}

#[test]
fn displacement_ground_generates_areas() {
    let rise = |a: usize, b: usize| (a.min(8 - a) * b.min(8 - b)) as f32 * 6.0;
    let out = gen(hill(flat_room(), 150.0, rise)).unwrap();
    let steep = |a: &NavArea| z_range(a).1 - z_range(a).0 > 5.0;
    assert!(out.mesh.areas.iter().any(steep));
}

/// Square pillars, `width` wide and `spacing` apart, over -`half` to `half`,
/// away from the spawn.
fn pillars(mut map: MapBuilder, half: f32, spacing: f32, width: f32) -> MapBuilder {
    let count = (2.0 * half / spacing) as i32;
    for i in 0..count * count {
        let at = |i: i32| (i as f32 + 0.5) * spacing - half;
        let mins = vec3(at(i % count), at(i / count), 0.0);
        if (mins - vec3(-100.0, 0.0, 0.0)).length() > 40.0 {
            map = map.solid_box(mins, mins + vec3(width, width, 128.0));
        }
    }
    map
}

/// Brush entities of every kind that collision tells apart.
fn brush_entities() -> MapBuilder {
    let kinds: [&[(&str, &str)]; 16] = [
        &[("classname", "func_door")],
        &[("classname", "func_door_rotating")],
        &[("classname", "prop_door_rotating")],
        &[("classname", "func_breakable"), ("health", "50")],
        &[("classname", "func_breakable")],
        &[("classname", "func_breakable_surf"), ("health", "1")],
        &[("classname", "func_brush"), ("solidity", "0")],
        &[("classname", "func_brush"), ("solidity", "1")],
        &[("classname", "func_brush"), ("solidity", "2")],
        &[("classname", "func_wall")],
        &[("classname", "func_movelinear")],
        &[("classname", "func_illusionary")],
        &[("classname", "trigger_multiple")],
        &[("classname", "func_ladder")],
        &[("classname", "func_simpleladder")],
        &[("classname", "func_playerinfected_clip")],
    ];
    let place = |map: MapBuilder, (i, pairs): (usize, &&[(&str, &str)])| {
        let mins = vec3(
            -60.0 + (i % 4) as f32 * 65.0,
            -170.0 + (i / 4) as f32 * 90.0,
            0.0,
        );
        let maxs = mins + vec3(30.0, 12.0, 30.0 + 12.0 * i as f32);
        map.brush_entity(pairs, &[(mins, maxs, CONTENTS_SOLID)])
    };
    kinds.iter().enumerate().fold(flat_room(), place)
}

#[test]
fn odd_maps_do_not_panic() {
    let cell = MapBuilder::new().solid_box(vec3(-13., -13., -16.), vec3(38., 38., 0.));
    let buried = flat_room().solid_box(vec3(-150., -50., 0.), vec3(-50., 50., 200.));
    let bumps = |a: usize, b: usize| ((a * 7 + b * 13) % 5) as f32 * 9.0;
    let without_floor = player_start(MapBuilder::new(), "0 0 200");
    // Whether there has to be a mesh, or `None` where either will do.
    let maps = [
        (
            "no brushes",
            player_start(MapBuilder::new(), "0 0 0"),
            Some(false),
        ),
        ("spawn inside a brush", buried, None),
        ("one cell", player_start(cell, "0 0 1"), Some(true)),
        (
            "only a displacement",
            hill(without_floor, 300.0, bumps),
            Some(true),
        ),
        (
            "pillars",
            pillars(flat_room(), 200.0, 50.0, 10.0),
            Some(true),
        ),
        (
            "close pillars",
            pillars(flat_room(), 200.0, 40.0, 8.0),
            Some(true),
        ),
        ("brush entities", brush_entities(), Some(true)),
        (
            "spawn without a place",
            player_start(empty_room(), "nan inf x"),
            None,
        ),
    ];
    for (name, map, has_mesh) in maps {
        let (bsp, world) = load(&map.build());
        for opts in [GenOptions::default(), with_ladders()] {
            let run = || generate(&bsp, &world, &opts, &mut NoControl);
            let result = catch_unwind(AssertUnwindSafe(run))
                .unwrap_or_else(|_| panic!("generate panicked on: {name}"));
            assert!(!matches!(result, Err(GenError::Invalid(_))), "{name}");
            if let Some(expected) = has_mesh {
                assert_eq!(result.is_ok(), expected, "{name}");
            }
        }
    }
}

/// Positions out there are too coarse for the grid, and a floor could go on
/// without end, so exploring stays inside the space that a map can have.
#[test]
fn ground_outside_the_map_space_is_ignored() {
    let far = MapBuilder::new().solid_box(vec3(-1e10, -1e10, -16.), vec3(1e10, 1e10, 0.));
    let result = gen(player_start(far, "1e9 1e9 1"));
    assert!(matches!(result, Err(GenError::NoAreas)), "{result:?}");

    let strip = MapBuilder::new().solid_box(vec3(16000., -13., -16.), vec3(60000., 38., 0.));
    let out = gen(player_start(strip, "16100 0 1")).unwrap();
    let east = |a: &NavArea| a.se.x;
    let edge = out.mesh.areas.iter().map(east).fold(0.0, f32::max);
    assert_eq!(edge, 16375.0);
}

/// Not a benchmark, but shows if something got far slower. Run with
/// `cargo test --release --test generate -- --ignored --nocapture`.
fn print_timing(name: &str, map: MapBuilder) {
    let (bsp, world) = load(&map.build());
    let start = Instant::now();
    let out = generate(&bsp, &world, &GenOptions::default(), &mut NoControl).unwrap();
    let seconds = start.elapsed().as_secs_f32();
    let (nodes, areas) = (out.stats.nodes, out.stats.areas);
    println!("{name}: {nodes} nodes, {areas} areas, {seconds:.2} s");
}

#[test]
#[ignore = "slow; prints timings"]
fn large_room_with_pillars() {
    let map = pillars(open_floor(2000.0), 2000.0, 200.0, 40.0);
    print_timing("pillars", map);
}

/// Rough ground makes many small areas, which merging has to go through.
#[test]
#[ignore = "slow; prints timings"]
fn large_bumpy_terrain() {
    const HALF: f32 = 4000.0;
    const TILE: f32 = 1000.0;

    let mut map = player_start(MapBuilder::new(), "12 12 100");
    for tile in 0..64_usize {
        let west = (tile % 8) as f32 * TILE - HALF;
        let north = (tile / 8) as f32 * TILE - HALF;
        let corners = [(0.0, 0.0), (0.0, TILE), (TILE, TILE), (TILE, 0.0)];
        let corners = corners.map(|(x, y)| vec3(west + x, north + y, 0.0));
        let height = |vertex: usize| {
            let (row, column) = (vertex / 17, vertex % 17);
            let on_edge = row % 16 == 0 || column % 16 == 0;
            let noise = (tile * 289 + vertex) * 7919 % 1009;
            if on_edge {
                0.0
            } else {
                noise as f32 / 40.0
            }
        };
        let heights: Vec<f32> = (0..17 * 17).map(height).collect();
        map = map.displacement(corners, 4, &heights);
    }
    print_timing("bumpy terrain", map);
}
