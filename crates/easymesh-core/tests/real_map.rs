//! A map of Valve's own, where the built maps cannot stand in for one. The
//! tests pass without doing anything if the map has not been fetched.

use easymesh_core::testmaps::{fnv1a, real_map};
use easymesh_core::{
    generate, map_search_path, write_nav, Bsp, GenOptions, GenOutput, LoadReport, NoControl,
    SearchPath, SkipReason, SolidOptions, World,
};

/// Of the file written with the default options, so of the mesh alone. See
/// `output_matches_the_pinned_digests` in `generate.rs` for when it may change.
const LOCKDOWN_DIGEST: u64 = 0xa5a2_4a51_f486_a219;

/// Of the file written with `GenOptions::gmod()`, as the app and the command-line
/// tool do unless told otherwise.
const LOCKDOWN_GMOD_DIGEST: u64 = 0x23b6_f669_01cf_20b1;

fn generate_map(bytes: &[u8], opts: &GenOptions) -> GenOutput {
    let bsp = Bsp::parse(bytes).unwrap();
    assert_eq!(bsp.version, 19);
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    generate(&bsp, &world, opts, &mut NoControl).unwrap()
}

#[test]
fn lockdown_parses_and_generates() {
    let Some(bytes) = real_map() else { return };
    let out = generate_map(&bytes, &GenOptions::default());
    let stats = &out.stats;
    assert_eq!(
        (stats.areas, stats.connections, stats.nodes),
        (379, 1334, 10281)
    );
    let mut nav = Vec::new();
    write_nav(&out.mesh, &mut nav).unwrap();
    let found = fnv1a(&nav);
    assert_eq!(
        found, LOCKDOWN_DIGEST,
        "default output for dm_lockdown changed: {found:#018x}"
    );
}

#[test]
fn lockdown_as_gmod_does_it() {
    let Some(bytes) = real_map() else { return };
    let out = generate_map(&bytes, &GenOptions::gmod());
    let (mesh, stats) = (&out.mesh, &out.stats);
    assert!(mesh.analyzed);
    assert_eq!(
        (stats.areas, stats.connections, stats.nodes),
        (379, 1334, 10281)
    );
    assert_eq!(stats.hiding_spots, 215);
    let visible: usize = mesh.areas.iter().map(|a| a.visible.len()).sum();
    let sources = mesh.areas.iter().map(|a| a.inherit_visibility_from);
    let inheriting = sources.filter(|&from| from != 0).count();
    assert_eq!((visible, inheriting), (12972, 233));
    for area in &mesh.areas {
        assert_eq!(area.earliest_occupy, [0.0; 2]);
        // GMod leaves these out.
        assert!(area.encounters.is_empty());
        // In cover or exposed, and nothing about snipers.
        assert!(area
            .hiding_spots
            .iter()
            .all(|s| s.flags == 1 || s.flags == 8));
    }
    let mut nav = Vec::new();
    write_nav(mesh, &mut nav).unwrap();
    let found = fnv1a(&nav);
    assert_eq!(
        found, LOCKDOWN_GMOD_DIGEST,
        "gmod() output for dm_lockdown changed: {found:#018x}"
    );
}

#[test]
fn lockdown_with_ladders_finds_twelve() {
    let Some(bytes) = real_map() else { return };
    let ladders = GenOptions {
        ladders: true,
        ..GenOptions::default()
    };
    let out = generate_map(&bytes, &ladders);
    assert_eq!((out.stats.ladders, out.stats.areas), (12, 380));
}

/// The map comes with materials only: its models are in the game's archives.
#[test]
fn lockdown_reports_every_prop_as_missing_without_game_content() {
    let Some(bytes) = real_map() else { return };
    let bsp = Bsp::parse(&bytes).unwrap();
    let (content, warning) = map_search_path(&bsp, &SearchPath::default());
    assert_eq!(warning, None);
    let placements = |report: &LoadReport| -> usize {
        let skipped: usize = report.skipped.iter().map(|(.., n)| n).sum();
        skipped + report.static_props + report.dynamic_props + report.loose_props
    };
    // The static props that are solid.
    let (_, report) = World::from_bsp_with_content(&bsp, &content, &SolidOptions::default());
    assert_eq!(placements(&report), 229);

    let options = SolidOptions {
        dynamic_props: true,
        loose_props: true,
        ..SolidOptions::default()
    };
    let (world, report) = World::from_bsp_with_content(&bsp, &content, &options);
    assert_eq!(
        (
            report.static_props,
            report.dynamic_props,
            report.loose_props
        ),
        (0, 0, 0)
    );
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let missing = |r: &SkipReason| *r == SkipReason::ModelNotFound;
    assert!(report.skipped.iter().all(|(_, reason, _)| missing(reason)));
    // 229 static props, 4 solid prop_dynamic, 100 prop_physics and 80
    // prop_physics_respawnable.
    assert_eq!(placements(&report), 229 + 4 + 100 + 80);

    let out = generate(&bsp, &world, &GenOptions::default(), &mut NoControl).unwrap();
    let mut nav = Vec::new();
    write_nav(&out.mesh, &mut nav).unwrap();
    assert_eq!(fnv1a(&nav), LOCKDOWN_DIGEST);
}
