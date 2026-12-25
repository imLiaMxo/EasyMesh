//! A map of Valve's own, where the built maps cannot stand in for one. Both
//! tests pass without doing anything if the map has not been fetched.

use easymesh_core::testmaps::{fnv1a, real_map};
use easymesh_core::{
    generate, write_nav, Bsp, GenOptions, GenOutput, NoControl, SolidOptions, World,
};

/// Of the file written with the default options. See
/// `output_matches_the_pinned_digests` in `generate.rs` for when it may change.
const LOCKDOWN_DIGEST: u64 = 0x97cb_17e2_b2c5_3a99;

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
fn lockdown_with_ladders_finds_twelve() {
    let Some(bytes) = real_map() else { return };
    let ladders = GenOptions {
        ladders: true,
        ..GenOptions::default()
    };
    let out = generate_map(&bytes, &ladders);
    assert_eq!((out.stats.ladders, out.stats.areas), (12, 380));
}
