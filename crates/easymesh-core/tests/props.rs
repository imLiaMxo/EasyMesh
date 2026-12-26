//! Props in the collision world and in the meshes that are made of it.

mod common;

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::collision::{
    Trace, TraceFilter, MASK_NPCSOLID_BRUSHONLY, WALK_THRU_EVERYTHING, WALK_THRU_PROP_DOORS,
};
use easymesh_core::content::{ContentError, ContentPath, DirSource, Source};
use easymesh_core::props::{write_mdl, write_phy, ConvexPiece, PropError};
use easymesh_core::testmaps::fnv1a;
use easymesh_core::{
    generate, map_search_path, write_nav, Bsp, Cancelled, GenOptions, GenOutput, LoadControl,
    LoadReport, LoadStep, ModelOutcome, ModelResult, NavArea, NoControl, PropKind, SearchPath,
    SkipReason, SolidOptions, World,
};
use glam::{vec3, Vec3};

const PILLAR: &str = "models/props/pillar.mdl";
const WALK: TraceFilter = TraceFilter::WalkThru(WALK_THRU_EVERYTHING);
const CHECKSUM: i32 = 77;

/// The two files of a model that collides as `pieces` and has a hull box from
/// -4 to 4 along X, -40 to 40 along Y and 0 to 64 along Z.
fn model(map: MapBuilder, path: &str, pieces: Vec<ConvexPiece>) -> MapBuilder {
    let mdl = write_mdl(vec3(-4., -40., 0.), vec3(4., 40., 64.), CHECKSUM);
    let phy = path.replace(".mdl", ".phy");
    map.packed_file(path, &mdl)
        .packed_file(&phy, &write_phy(CHECKSUM, &[pieces]))
}

/// 64 wide, 64 deep and 128 high.
fn pillar() -> Vec<ConvexPiece> {
    vec![box_piece(vec3(-32., -32., 0.), vec3(32., 32., 128.))]
}

/// `flat_room` with the model of the pillar packed into it.
fn pillar_room() -> MapBuilder {
    model(flat_room(), PILLAR, pillar())
}

fn parse(map: MapBuilder) -> Bsp {
    Bsp::parse(&map.build()).unwrap()
}

/// Loads a map with the files packed into it, then `rest`.
fn load_with(bsp: &Bsp, rest: &SearchPath, options: &SolidOptions) -> (World, LoadReport) {
    let (content, warning) = map_search_path(bsp, rest);
    assert_eq!(warning, None);
    World::from_bsp_with_content(bsp, &content, options)
}

fn load(map: MapBuilder) -> (World, LoadReport) {
    load_with(
        &parse(map),
        &SearchPath::default(),
        &SolidOptions::default(),
    )
}

/// Like `load`, with fixed entity props and doors, which are off by default.
fn load_dynamic(map: MapBuilder) -> (World, LoadReport) {
    let options = SolidOptions {
        dynamic_props: true,
        ..SolidOptions::default()
    };
    load_with(&parse(map), &SearchPath::default(), &options)
}

/// A thin box moved along X, 10 above the floor.
fn cross(world: &World, y: f32, filter: TraceFilter) -> Trace {
    let (mins, maxs) = (vec3(-1., -1., 0.), vec3(1., 1., 10.));
    let (start, end) = (vec3(-190., y, 10.), vec3(190., y, 10.));
    world.trace_hull(start, end, mins, maxs, MASK_NPCSOLID_BRUSHONLY, filter)
}

/// Where that box is stopped at `y`, if anything stops it: the x of the surface.
fn wall_at(world: &World, y: f32) -> Option<f32> {
    let t = cross(world, y, TraceFilter::None);
    (t.fraction < 1.0).then_some(t.endpos.x + 1.0 + 0.03125)
}

#[track_caller]
fn assert_wall(world: &World, y: f32, x: f32) {
    let found = wall_at(world, y).expect("something is there");
    assert!((found - x).abs() < 0.01, "at {found}, not {x}");
}

fn counts(report: &LoadReport) -> (usize, usize, usize) {
    (
        report.static_props,
        report.dynamic_props,
        report.loose_props,
    )
}

fn loaded(pieces: usize, boxed: usize) -> ModelResult {
    ModelResult::Loaded {
        pieces,
        boxed,
        damaged: false,
        bounding_box: false,
    }
}

fn outcome(
    model: &str,
    kind: PropKind,
    placements: usize,
    result: ModelResult,
    source: Option<&str>,
) -> ModelOutcome {
    ModelOutcome {
        model: model.to_owned(),
        kind,
        placements,
        result,
        source: source.map(str::to_owned),
    }
}

fn prop_entity<'a>(class: &'a str, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut pairs = vec![("classname", class), ("model", PILLAR)];
    pairs.extend(extra);
    pairs
}

#[test]
fn a_static_prop_blocks_a_trace_where_its_collision_is() {
    let map = pillar_room().static_prop(PILLAR, vec3(50., 50., 0.), Vec3::ZERO, 6);
    let (world, report) = load(map);
    assert_wall(&world, 50., 18.);
    assert_wall(&world, 20., 18.);
    assert_eq!(wall_at(&world, 10.), None);
    assert_eq!(wall_at(&world, 90.), None);
    let expected = LoadReport {
        static_props: 1,
        models: vec![outcome(
            PILLAR,
            PropKind::Static,
            1,
            loaded(1, 0),
            Some("map"),
        )],
        ..LoadReport::default()
    };
    assert_eq!(report, expected);
}

#[test]
fn every_prop_is_listed_by_model_kind_and_result() {
    let mut open = box_piece(Vec3::splat(-8.), Vec3::splat(8.));
    open.triangles.truncate(10);
    let flat = ConvexPiece {
        points: vec![Vec3::ZERO; 4],
        triangles: vec![[0, 1, 2]],
    };
    let map = model(flat_room(), PILLAR, pillar());
    let map = model(map, "models/a.mdl", vec![open, pillar()[0].clone(), flat]);
    let map = map
        .static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 2)
        .static_prop(PILLAR, vec3(f32::NAN, 0., 0.), Vec3::ZERO, 6)
        .static_prop("models/a.mdl", Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop("models/gone.mdl", Vec3::ZERO, Vec3::ZERO, 6)
        .entity(&prop_entity("prop_dynamic", &[("solid", "6")]))
        .entity(&prop_entity("prop_physics", &[]));
    let options = SolidOptions {
        dynamic_props: true,
        loose_props: true,
        ..SolidOptions::default()
    };
    let (_, report) = load_with(&parse(map), &SearchPath::default(), &options);
    let bbox = ModelResult::Loaded {
        pieces: 1,
        boxed: 0,
        damaged: false,
        bounding_box: true,
    };
    let damaged = ModelResult::Loaded {
        pieces: 2,
        boxed: 1,
        damaged: true,
        bounding_box: false,
    };
    let gone = ModelResult::Skipped(SkipReason::ModelNotFound);
    let bad = ModelResult::Skipped(SkipReason::BadPlacement);
    let map = Some("map");
    assert_eq!(
        report.models,
        [
            outcome("models/a.mdl", PropKind::Static, 1, damaged, map),
            outcome("models/gone.mdl", PropKind::Static, 1, gone, None),
            outcome(PILLAR, PropKind::Static, 2, loaded(1, 0), map),
            outcome(PILLAR, PropKind::Static, 1, bbox, map),
            outcome(PILLAR, PropKind::Static, 1, bad, map),
            outcome(PILLAR, PropKind::Dynamic, 1, loaded(1, 0), map),
            outcome(PILLAR, PropKind::Loose, 1, loaded(1, 0), map),
        ]
    );
}

#[test]
fn a_rotated_prop_blocks_where_its_rotated_shape_is() {
    // A wall along X, turned to run along Y, then halfway.
    let wall = vec![box_piece(vec3(-60., -4., 0.), vec3(60., 4., 64.))];
    for (yaw, x, free) in [(90., -4., 66.), (45., -4. * 2f32.sqrt() - 1., 60.)] {
        let map = model(flat_room(), PILLAR, wall.clone());
        let (world, _) = load(map.static_prop(PILLAR, Vec3::ZERO, vec3(0., yaw, 0.), 6));
        let found = wall_at(&world, 0.).unwrap();
        // The box touches the slanted wall with a corner, a unit further on.
        assert!((found - x).abs() < 0.1, "{yaw}: {found}");
        assert!(wall_at(&world, 40.).is_some());
        assert_eq!(wall_at(&world, free), None);
    }
}

#[test]
fn without_content_or_with_static_props_off_nothing_blocks() {
    let map = || pillar_room().static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6);
    let bsp = parse(map());
    assert_eq!(
        wall_at(&World::from_bsp(&bsp, &SolidOptions::default()), 0.),
        None
    );
    let options = SolidOptions {
        static_props: false,
        ..SolidOptions::default()
    };
    let (world, report) = load_with(&bsp, &SearchPath::default(), &options);
    assert_eq!(wall_at(&world, 0.), None);
    assert_eq!(report, LoadReport::default());
    assert_wall(&load(map()).0, 0., -32.);
}

#[test]
fn a_bounding_box_prop_uses_the_model_hull_and_is_not_turned() {
    let at = |yaw| {
        let map = pillar_room().static_prop(PILLAR, Vec3::ZERO, vec3(0., yaw, 0.), 2);
        load(map).0
    };
    for yaw in [0., 45., 90.] {
        assert_wall(&at(yaw), 30., -4.);
    }
}

/// The engine does not turn the bounding box of an entity.
#[test]
fn a_bounding_box_entity_is_not_turned() {
    let pairs = prop_entity("prop_dynamic", &[("solid", "2"), ("angles", "0 90 0")]);
    let (world, report) = load_dynamic(pillar_room().entity(&pairs));
    assert_wall(&world, 30., -4.);
    assert_eq!(counts(&report), (0, 1, 0));
}

#[test]
fn a_bounding_box_needs_no_collision_file() {
    let mdl = write_mdl(vec3(-4., -4., 0.), vec3(4., 4., 64.), 1);
    let flat = write_mdl(Vec3::ZERO, Vec3::ZERO, 1);
    let map = flat_room()
        .packed_file("models/a.mdl", &mdl)
        .packed_file("models/flat.mdl", &flat)
        .static_prop("models/a.mdl", Vec3::ZERO, Vec3::ZERO, 2)
        .static_prop("models/flat.mdl", Vec3::ZERO, Vec3::ZERO, 2);
    let (world, report) = load(map);
    assert_wall(&world, 0., -4.);
    let flat = ("models/flat.mdl".to_owned(), SkipReason::NoUsablePieces, 1);
    assert_eq!(report.skipped, [flat]);
}

#[test]
fn a_non_solid_static_prop_is_ignored() {
    let map = pillar_room()
        .static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 0)
        .static_prop("models/missing.mdl", Vec3::ZERO, Vec3::ZERO, 0);
    let (world, report) = load(map);
    assert_eq!(wall_at(&world, 0.), None);
    assert_eq!(report, LoadReport::default());
}

#[test]
fn a_missing_model_is_reported_once_with_its_count() {
    let missing = "models/missing.mdl";
    let map = pillar_room()
        .static_prop(missing, Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop(missing, vec3(9., 0., 0.), Vec3::ZERO, 2)
        // The same file, spelled differently.
        .entity(&[
            ("classname", "prop_physics"),
            ("spawnflags", "8"),
            ("model", "Models\\Missing.mdl"),
        ])
        .static_prop("../secret.mdl", Vec3::ZERO, Vec3::ZERO, 6)
        .entity(&[("classname", "prop_dynamic"), ("solid", "6")]);
    let (_, report) = load_dynamic(map);
    let skipped = |name: &str, count| (name.to_owned(), SkipReason::ModelNotFound, count);
    assert_eq!(
        report.skipped,
        [
            skipped("(no model given)", 1),
            skipped("../secret.mdl", 1),
            skipped(missing, 3)
        ]
    );
    assert_eq!(counts(&report), (1, 0, 0));
}

#[test]
fn models_that_cannot_be_used_are_reported_and_others_still_load() {
    let mdl = write_mdl(Vec3::ZERO, Vec3::ONE, CHECKSUM);
    let mut map = pillar_room()
        .packed_file("models/no_phy.mdl", &mdl)
        .packed_file("models/bad_phy.mdl", &mdl)
        .packed_file("models/bad_phy.phy", b"nonsense")
        .packed_file("models/bad_mdl.mdl", b"IDSTnonsense")
        .packed_file("models/other.mdl", &mdl)
        .packed_file("models/other.phy", &write_phy(CHECKSUM + 1, &[pillar()]))
        .packed_file("models/empty.mdl", &mdl)
        .packed_file(
            "models/empty.phy",
            &write_phy(CHECKSUM, &[vec![], pillar()]),
        );
    let names = ["other", "no_phy", "empty", "bad_phy", "bad_mdl"];
    for name in names {
        let path = format!("models/{name}.mdl");
        map = map.static_prop(&path, Vec3::ZERO, Vec3::ZERO, 6);
        map = map.static_prop(&path, Vec3::ONE, Vec3::ZERO, 6);
    }
    let (world, report) = load(map.static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6));
    assert_wall(&world, 0., -32.);
    assert_eq!(counts(&report), (1, 0, 0));
    let unreadable = SkipReason::ModelUnreadable(PropError::UnsupportedModelVersion(
        i32::from_le_bytes(*b"nons"),
    ));
    let skipped = |name: &str, reason| (format!("models/{name}.mdl"), reason, 2);
    assert_eq!(
        report.skipped,
        [
            skipped("bad_mdl", unreadable),
            skipped(
                "bad_phy",
                SkipReason::CollisionUnreadable(PropError::Truncated)
            ),
            skipped("empty", SkipReason::NoUsablePieces),
            skipped("no_phy", SkipReason::CollisionNotFound),
            skipped("other", SkipReason::ChecksumMismatch),
        ]
    );
    assert_eq!(
        report.skipped[2].1.to_string(),
        "no usable collision pieces"
    );
}

/// A source with a pillar for every model. It fails for names with `broken`.
struct Everything(Arc<AtomicUsize>);

impl Source for Everything {
    fn name(&self) -> &str {
        "test"
    }

    fn contains(&self, _: &ContentPath) -> bool {
        true
    }

    fn read_limited(&self, path: &ContentPath, _: u64) -> Result<Option<Vec<u8>>, ContentError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        if path.as_str().contains("broken") {
            return Err(ContentError::Corrupt {
                source_name: "test".to_owned(),
                what: "bad entry",
            });
        }
        Ok(Some(if path.as_str().ends_with(".phy") {
            write_phy(CHECKSUM, &[pillar()])
        } else {
            write_mdl(Vec3::ZERO, Vec3::ONE, CHECKSUM)
        }))
    }

    fn list(&self, _: &str, _: &str) -> Result<Vec<ContentPath>, ContentError> {
        Ok(Vec::new())
    }
}

#[test]
fn files_are_read_once_and_a_failing_source_is_reported() {
    let mut map = flat_room();
    for i in 0..10 {
        for name in ["models/a.mdl", "models/broken.mdl"] {
            map = map.static_prop(name, vec3(i as f32, 0., 0.), Vec3::ZERO, 6);
        }
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let mut content = SearchPath::default();
    content.push(Arc::new(Everything(reads.clone())) as Arc<dyn Source>);
    let (_, report) = load_with(&parse(map), &content, &SolidOptions::default());
    assert_eq!(reads.load(Ordering::Relaxed), 3);
    assert_eq!(counts(&report), (10, 0, 0));
    let why = "models/broken.mdl: test is corrupt: bad entry".to_owned();
    let broken = "models/broken.mdl".to_owned();
    assert_eq!(
        report.skipped,
        [(broken, SkipReason::ContentUnreadable(why), 10)]
    );
}

#[test]
fn placements_that_are_not_numbers_are_reported() {
    let mut map = pillar_room()
        .static_prop(PILLAR, vec3(f32::NAN, 0., 0.), Vec3::ZERO, 6)
        .static_prop(PILLAR, vec3(0., f32::INFINITY, 0.), Vec3::ZERO, 2)
        .static_prop(PILLAR, Vec3::ZERO, vec3(0., f32::NAN, 0.), 6);
    for (key, value) in [
        ("origin", "0 nan 0"),
        ("angles", "north"),
        ("modelscale", "0"),
        ("modelscale", "-1"),
        ("modelscale", "inf"),
    ] {
        map = map.entity(&prop_entity(
            "prop_dynamic",
            &[("solid", "6"), (key, value)],
        ));
    }
    let (world, report) = load_dynamic(map);
    assert_eq!(wall_at(&world, 0.), None);
    assert_eq!(counts(&report), (0, 0, 0));
    let expected = (PILLAR.to_owned(), SkipReason::BadPlacement, 8);
    assert_eq!(report.skipped, [expected]);
}

#[test]
fn prop_dynamic_respects_its_keys() {
    let with = |extra: &[(&'static str, &'static str)]| {
        load_dynamic(pillar_room().entity(&prop_entity("prop_dynamic", extra)))
    };
    let (world, report) = with(&[("solid", "6"), ("origin", "10 0 0")]);
    // It is no door and cannot be broken, so nothing walks through it.
    for filter in [TraceFilter::None, WALK, TraceFilter::Ground] {
        assert!(cross(&world, 0., filter).fraction < 1.0, "{filter:?}");
    }
    assert_wall(&world, 0., -22.);
    assert_eq!(counts(&report), (0, 1, 0));

    let (world, _) = with(&[("solid", "6"), ("modelscale", "0.5")]);
    assert_wall(&world, 0., -16.);
    assert_eq!(wall_at(&world, 20.), None);

    // Hidden, but still there.
    let (world, _) = with(&[("solid", "6"), ("StartDisabled", "1")]);
    assert_wall(&world, 0., -32.);

    for extra in [
        &[("solid", "0")][..],
        &[],
        &[("solid", "6"), ("spawnflags", "256")],
    ] {
        let (world, report) = with(extra);
        assert_eq!(wall_at(&world, 0.), None, "{extra:?}");
        assert_eq!(report, LoadReport::default(), "{extra:?}");
    }
}

/// Valve's generator ignores them too. Nothing is wrong with them, so they are
/// not reported, not even if their model is missing.
#[test]
fn entity_props_are_left_out_by_default() {
    let missing = [
        ("classname", "prop_dynamic"),
        ("solid", "6"),
        ("model", "models/missing.mdl"),
    ];
    let map = || {
        pillar_room()
            .entity(&prop_entity(
                "prop_dynamic",
                &[("solid", "6"), ("origin", "0 -100 0")],
            ))
            .entity(&prop_entity("prop_door_rotating", &[]))
            .entity(&prop_entity(
                "prop_physics",
                &[("spawnflags", "8"), ("origin", "0 100 0")],
            ))
            .entity(&missing)
    };
    let (world, report) = load(map());
    for y in [-100., 0., 100.] {
        for filter in [TraceFilter::None, WALK, TraceFilter::Ground] {
            let t = cross(&world, y, filter);
            assert_eq!((t.fraction, t.start_solid), (1.0, false), "{y} {filter:?}");
        }
    }
    assert_eq!(report, LoadReport::default());

    // They are there if asked for.
    let (world, report) = load_dynamic(map());
    for y in [-100., 0., 100.] {
        assert!(cross(&world, y, TraceFilter::None).fraction < 1.0);
    }
    assert_eq!((counts(&report), report.skipped.len()), ((0, 3, 0), 1));
}

#[test]
fn prop_physics_is_ignored_unless_loose_props_is_on_or_it_is_frozen() {
    let found = |flags, dynamic_props, loose_props| {
        let pairs = prop_entity("prop_physics", &[("spawnflags", flags)]);
        let options = SolidOptions {
            dynamic_props,
            loose_props,
            ..SolidOptions::default()
        };
        let bsp = parse(pillar_room().entity(&pairs));
        let (world, report) = load_with(&bsp, &SearchPath::default(), &options);
        let blocks = wall_at(&world, 0.).is_some();
        assert_eq!(blocks, counts(&report) != (0, 0, 0));
        counts(&report)
    };
    assert_eq!(found("0", true, false), (0, 0, 0));
    assert_eq!(found("0", true, true), (0, 0, 1));
    assert_eq!(found("0", false, true), (0, 0, 1));
    assert_eq!(found("8", true, false), (0, 1, 0));
    assert_eq!(found("8", false, true), (0, 0, 0));
}

#[test]
fn a_prop_door_blocks_unfiltered_and_passes_walk_thru() {
    let (world, report) =
        load_dynamic(pillar_room().entity(&prop_entity("prop_door_rotating", &[])));
    assert_eq!(counts(&report), (0, 1, 0));
    let doors = TraceFilter::WalkThru(WALK_THRU_PROP_DOORS);
    let others = TraceFilter::WalkThru(WALK_THRU_EVERYTHING & !WALK_THRU_PROP_DOORS);
    for (filter, blocks) in [
        (TraceFilter::None, true),
        (others, true),
        (doors, false),
        (WALK, false),
    ] {
        let t = cross(&world, 0., filter);
        assert_eq!(t.fraction < 1.0, blocks, "{filter:?}");
        assert_eq!(t.entity, blocks.then_some(2), "{filter:?}");
    }
}

#[test]
fn entity_props_report_their_entity_and_static_props_do_not() {
    // Entity 0 is worldspawn and 1 the spawn.
    let map = pillar_room()
        .entity(&prop_entity(
            "prop_dynamic",
            &[("solid", "6"), ("origin", "0 -100 0")],
        ))
        .brush_entity(
            &[("classname", "func_wall")],
            &[(vec3(0., -20., 0.), vec3(9., 20., 64.), 1)],
        )
        .entity(&prop_entity(
            "prop_dynamic",
            &[("solid", "6"), ("origin", "9 0 0")],
        ))
        .static_prop(PILLAR, vec3(0., 100., 0.), Vec3::ZERO, 6);
    let (world, report) = load_dynamic(map);
    assert_eq!(counts(&report), (1, 2, 0));
    let entity = |y| {
        let t = cross(&world, y, TraceFilter::None);
        assert!(t.fraction < 1.0);
        t.entity
    };
    assert_eq!(entity(-100.), Some(2));
    assert_eq!(entity(0.), Some(4));
    assert_eq!(entity(100.), None);
    let bounds = (vec3(-32., -132., 0.), vec3(32., -68., 128.));
    assert_eq!(world.entity_bounds(2), Some(bounds));
    assert_eq!(world.entity_bounds(3).unwrap().1, vec3(9., 20., 64.));
}

/// The static prop and both entities have a face in the same place.
#[test]
fn ties_go_to_static_props_then_to_entities_in_order() {
    let face = (vec3(-32., -32., 0.), vec3(0., 32., 128.), 1);
    let door = || prop_entity("prop_dynamic", &[("solid", "6")]);
    let wall = [("classname", "func_wall")];
    let hit = |map: MapBuilder| cross(&load_dynamic(map).0, 0., TraceFilter::None).entity;
    assert_eq!(
        hit(pillar_room().entity(&door()).brush_entity(&wall, &[face])),
        Some(2)
    );
    assert_eq!(
        hit(pillar_room().brush_entity(&wall, &[face]).entity(&door())),
        Some(2)
    );
    let all = pillar_room().brush_entity(&wall, &[face]).entity(&door());
    assert_eq!(
        hit(all.static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)),
        None
    );
}

#[test]
fn the_map_s_own_packed_model_wins_over_game_content() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("models/props");
    fs::create_dir_all(&folder).unwrap();
    let wide = vec![box_piece(vec3(-90., -32., 0.), vec3(90., 32., 64.))];
    let mdl = write_mdl(Vec3::ZERO, Vec3::ONE, CHECKSUM);
    fs::write(folder.join("pillar.mdl"), mdl).unwrap();
    fs::write(folder.join("pillar.phy"), write_phy(CHECKSUM, &[wide])).unwrap();
    let game = || {
        let mut content = SearchPath::default();
        let source = DirSource::new(dir.path().to_owned(), "game".to_owned());
        content.push(Arc::new(source) as Arc<dyn Source>);
        content
    };
    for (map, x) in [(flat_room(), -90.), (pillar_room(), -32.)] {
        let bsp = parse(map.static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6));
        let (world, _) = load_with(&bsp, &game(), &SolidOptions::default());
        assert_wall(&world, 0., x);
    }
}

#[test]
fn props_that_could_not_be_read_are_a_warning() {
    let mut bsp = parse(flat_room());
    let reason = "static prop lump version 99 is not supported".to_owned();
    bsp.static_props.unsupported = Some(reason.clone());
    let options = SolidOptions::default();
    let (_, report) = load_with(&bsp, &SearchPath::default(), &options);
    assert_eq!(report.warnings, [reason]);
}

#[test]
fn pieces_replaced_by_boxes_are_counted_for_every_prop() {
    // A box with an open side.
    let mut open = box_piece(Vec3::splat(-8.), Vec3::splat(8.));
    open.triangles.truncate(10);
    let pieces = vec![open, box_piece(Vec3::ZERO, Vec3::splat(16.))];
    let map = model(flat_room(), PILLAR, pieces)
        .static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 6);
    let (_, report) = load(map);
    assert_eq!((report.static_props, report.boxed_pieces), (3, 3));
}

#[test]
fn models_that_lost_part_of_their_shape_are_counted_once() {
    let flat = ConvexPiece {
        points: vec![Vec3::ZERO; 4],
        triangles: vec![[0, 1, 2]],
    };
    let damaged = [pillar(), vec![flat.clone()]].concat();
    let place = |map: MapBuilder, name| {
        map.static_prop(name, Vec3::ZERO, Vec3::ZERO, 6)
            .static_prop(name, Vec3::ONE, Vec3::ZERO, 6)
    };
    let mut map = model(flat_room(), PILLAR, pillar());
    map = place(map, PILLAR);
    // Nothing is left of this one, so it is skipped instead.
    map = place(model(map, "models/gone.mdl", vec![flat]), "models/gone.mdl");
    map = place(model(map, "models/a.mdl", damaged.clone()), "models/a.mdl");
    let single = model(flat_room(), "models/a.mdl", damaged.clone());
    let (_, report) = load(place(single, "models/a.mdl"));
    assert_eq!((report.static_props, report.damaged_models), (2, 1));
    assert_eq!(
        report.warnings,
        ["parts of the collision shape of 1 model are missing or damaged"]
    );

    let (_, report) = load(place(model(map, "models/b.mdl", damaged), "models/b.mdl"));
    assert_eq!((report.static_props, report.damaged_models), (6, 2));
    let gone = ("models/gone.mdl".to_owned(), SkipReason::NoUsablePieces, 2);
    assert_eq!(report.skipped, [gone]);
    assert_eq!(
        report.warnings,
        ["parts of the collision shapes of 2 models are missing or damaged"]
    );
}

/// All its points are different, so this shows only when the brush is made.
#[test]
fn a_piece_that_is_no_solid_shape_makes_its_model_damaged() {
    let sheet = ConvexPiece {
        points: vec![
            Vec3::ZERO,
            vec3(8., 0., 0.),
            vec3(8., 8., 0.),
            vec3(0., 8., 0.),
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let place = |pieces| {
        let map = model(flat_room(), PILLAR, pieces);
        load(
            map.static_prop(PILLAR, Vec3::ZERO, Vec3::ZERO, 6)
                .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 6),
        )
        .1
    };
    let report = place([pillar(), vec![sheet.clone()]].concat());
    assert_eq!((report.static_props, report.damaged_models), (2, 1));
    let damaged = ModelResult::Loaded {
        pieces: 1,
        boxed: 0,
        damaged: true,
        bounding_box: false,
    };
    assert_eq!(report.models[0].result, damaged);
    assert_eq!(report.warnings.len(), 1);

    // Nothing is left of this one, so it is skipped instead.
    let report = place(vec![sheet]);
    assert_eq!((report.static_props, report.damaged_models), (0, 0));
    assert_eq!(report.skipped[0].1, SkipReason::NoUsablePieces);
}

/// They can be as long as the map likes.
#[test]
fn long_model_names_are_cut_short_in_the_report() {
    let name = format!("models/{}", "\u{e9}".repeat(400));
    let (_, report) = load_dynamic(flat_room().entity(&prop_entity_of(&name)));
    // The letters take two bytes each, so 512 bytes would end inside one.
    let cut = format!("models/{}", "\u{e9}".repeat(252));
    assert_eq!(report.models[0].model, cut);
    assert_eq!(report.skipped, [(cut, SkipReason::ModelNotFound, 1)]);
}

fn prop_entity_of(model: &str) -> [(&str, &str); 3] {
    [
        ("classname", "prop_dynamic"),
        ("solid", "6"),
        ("model", model),
    ]
}

fn gen(bsp: &Bsp, world: &World) -> GenOutput {
    generate(bsp, world, &GenOptions::default(), &mut NoControl).unwrap()
}

fn digest(out: &GenOutput) -> u64 {
    let mut bytes = Vec::new();
    write_nav(&out.mesh, &mut bytes).unwrap();
    fnv1a(&bytes)
}

/// Whether an area at the height of the floor is there.
fn is_floor_covered(out: &GenOutput, x: f32, y: f32) -> bool {
    let holds = |a: &NavArea| a.nw.x < x && x < a.se.x && a.nw.y < y && y < a.se.y;
    out.mesh.areas.iter().any(|a| a.nw.z < 1.0 && holds(a))
}

/// Of the mesh for the room with the pillar. See
/// `output_matches_the_pinned_digests` in `generate.rs` for when it may change.
const PILLAR_DIGEST: u64 = 0xabfd_29ae_543f_2a9d;

#[test]
fn generating_around_a_pillar_prop_leaves_a_hole_in_the_mesh() {
    let bsp = parse(pillar_room().static_prop(PILLAR, vec3(50., 50., 0.), Vec3::ZERO, 6));
    let options = SolidOptions::default();
    let plain = gen(&bsp, &World::from_bsp(&bsp, &options));
    assert_eq!(plain.stats.areas, 1);
    assert!(is_floor_covered(&plain, 50., 50.));

    let first = load_with(&bsp, &SearchPath::default(), &options);
    let out = gen(&bsp, &first.0);
    assert!(out.stats.areas > 1);
    assert!(!is_floor_covered(&out, 50., 50.));
    assert!(is_floor_covered(&out, -50., 50.) && is_floor_covered(&out, 150., 50.));
    // It is as if the pillar were made of a brush, which has an area on top too:
    // the generator climbs that high.
    let brush = flat_room().solid_box(vec3(18., 18., 0.), vec3(82., 82., 128.));
    let brush = parse(brush);
    let with_brush = gen(&brush, &World::from_bsp(&brush, &options));
    assert_eq!(out.mesh.areas, with_brush.mesh.areas);

    let found = digest(&out);
    assert_eq!(found, PILLAR_DIGEST, "the digest is now {found:#018x}");
}

#[test]
fn a_low_prop_can_be_stepped_onto() {
    let slab = vec![box_piece(vec3(-60., -60., 0.), vec3(60., 60., 16.))];
    let map = model(flat_room(), PILLAR, slab);
    let bsp = parse(map.static_prop(PILLAR, vec3(75., 75., 0.), Vec3::ZERO, 6));
    let (world, _) = load_with(&bsp, &SearchPath::default(), &SolidOptions::default());
    let out = gen(&bsp, &world);
    let on_top = |a: &&NavArea| a.nw.z > 15.0 && a.se.z > 15.0;
    let top = out.mesh.areas.iter().find(on_top).expect("an area on top");
    assert!(top.nw.x >= 15. && top.se.x <= 135. && top.nw.y >= 15. && top.se.y <= 135.);
    assert!(top.connections.iter().any(|c| !c.is_empty()));
}

/// Everything a map can have but props, with and without content.
#[test]
fn default_output_without_props_is_unchanged() {
    let map = two_levels(18.0)
        .brush_entity(
            &[("classname", "func_wall")],
            &[(vec3(50., 50., 18.), vec3(80., 80., 120.), 1)],
        )
        .displacement(
            [
                vec3(-180., 60., 0.),
                vec3(-180., 180., 0.),
                vec3(-60., 180., 0.),
                vec3(-60., 60., 0.),
            ],
            2,
            &[8.0; 25],
        );
    let bsp = parse(map);
    let options = SolidOptions::default();
    let plain = World::from_bsp(&bsp, &options);
    let content = SearchPath::default();
    let (world, report) = World::from_bsp_with_content(&bsp, &content, &options);
    assert_eq!(report, LoadReport::default());
    assert_eq!(world.bounds(), plain.bounds());
    assert_eq!(digest(&gen(&bsp, &world)), digest(&gen(&bsp, &plain)));
}

#[test]
fn loading_twice_gives_the_same_world_and_report() {
    let mut map = pillar_room();
    for i in 0..40 {
        let origin = vec3((i % 7) as f32 * 40. - 60., (i / 7) as f32 * 40. - 60., 0.);
        let name = format!("models/{}.mdl", i * 7919 % 13);
        map = map.static_prop(&name, origin, Vec3::ZERO, 6).static_prop(
            PILLAR,
            origin,
            vec3(0., i as f32 * 17., 0.),
            6,
        );
    }
    let bytes = map.build();
    let load = || {
        let bsp = Bsp::parse(&bytes).unwrap();
        let (world, report) = load_with(&bsp, &SearchPath::default(), &SolidOptions::default());
        (digest(&gen(&bsp, &world)), report)
    };
    let first = load();
    assert_eq!(first.1.skipped.len(), 13);
    assert!(first.1.skipped.is_sorted());
    assert_eq!(load(), first);
}

/// Notes the progress of the props, and cancels once `cancel_at` are done.
#[derive(Default)]
struct PropProgress {
    seen: Vec<(usize, usize)>,
    cancel_at: Option<usize>,
}

impl LoadControl for PropProgress {
    fn step(&mut self, step: LoadStep<'_>) {
        let LoadStep::LoadingProps { done, total } = step else {
            panic!("unexpected: {step:?}");
        };
        self.seen.push((done, total));
    }

    fn cancelled(&self) -> bool {
        let done = self.seen.last().map_or(0, |&(done, _)| done);
        self.cancel_at.is_some_and(|at| done >= at)
    }
}

#[test]
fn loading_props_reports_progress_and_can_be_cancelled() {
    let mut map = pillar_room();
    for i in 0..150 {
        let origin = vec3((i % 15) as f32 * 20. - 150., 0., 0.);
        // Every third prop is not solid, and so is not one of those to load.
        let solid = if i % 3 == 0 { 0 } else { 6 };
        map = map.static_prop(PILLAR, origin, Vec3::ZERO, solid);
    }
    for i in 0..60 {
        let class = ["prop_dynamic", "prop_physics"][i % 2];
        map = map.entity(&prop_entity(class, &[("solid", "6")]));
    }
    let bsp = parse(map);
    let (content, _) = map_search_path(&bsp, &SearchPath::default());
    let load = |options: &SolidOptions, cancel_at| {
        let mut control = PropProgress {
            seen: Vec::new(),
            cancel_at,
        };
        let result = World::from_bsp_with_content_ctl(&bsp, &content, options, &mut control);
        (result, control.seen)
    };

    let options = SolidOptions {
        dynamic_props: true,
        ..SolidOptions::default()
    };
    let (result, seen) = load(&options, None);
    let (world, report) = result.unwrap();
    assert_eq!(counts(&report), (100, 30, 0));
    let (plain, plain_report) = World::from_bsp_with_content(&bsp, &content, &options);
    assert_eq!(report, plain_report);
    assert_eq!(digest(&gen(&bsp, &world)), digest(&gen(&bsp, &plain)));

    assert_eq!(seen.first(), Some(&(0, 130)));
    assert_eq!(seen.last(), Some(&(130, 130)));
    assert!(seen.iter().all(|&(_, total)| total == 130));
    let gaps = seen.windows(2).map(|pair| pair[1].0 - pair[0].0);
    assert!(gaps.clone().all(|gap| (1..=64).contains(&gap)), "{seen:?}");

    for at in [0, 1, 70, 129, 130] {
        let (result, seen) = load(&options, Some(at));
        assert_eq!(result.err(), Some(Cancelled), "{at}");
        // It ended with the first report from there on.
        let late = seen.iter().filter(|&&(done, _)| done >= at).count();
        assert_eq!(late, 1, "{seen:?}");
    }

    // Without props there is nothing to report, but it can still be cancelled.
    let none = SolidOptions {
        static_props: false,
        ..SolidOptions::default()
    };
    assert_eq!(load(&none, None).1, []);
    assert_eq!(load(&none, Some(0)).0.err(), Some(Cancelled));
}
