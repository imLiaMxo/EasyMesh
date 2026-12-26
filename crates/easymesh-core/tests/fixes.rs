//! EasyMesh's own opt-in fixes, on whole maps through the public API.

mod common;

use std::cell::Cell;
use std::time::Instant;

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::collision::{CONTENTS_LADDER, CONTENTS_SOLID, SURF_SKY};
use easymesh_core::{
    generate, write_nav, Bsp, GenControl, GenError, GenOptions, GenOutput, NavArea, NoControl,
    Progress, SolidOptions, World,
};
use glam::vec3;

fn gen(map: MapBuilder, opts: &GenOptions) -> Result<GenOutput, GenError> {
    let bsp = Bsp::parse(&map.build()).expect("built map parses");
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    generate(&bsp, &world, opts, &mut NoControl)
}

fn seed_all() -> GenOptions {
    GenOptions {
        seed_all_walkable: true,
        ..GenOptions::default()
    }
}

fn clean() -> GenOptions {
    GenOptions {
        clean_tiny_areas: true,
        ..GenOptions::default()
    }
}

fn nav_bytes(out: &GenOutput) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_nav(&out.mesh, &mut bytes).unwrap();
    bytes
}

/// Whether an area that is level at `z` covers the position.
fn covers(out: &GenOutput, x: f32, y: f32, z: f32) -> bool {
    let is_there = |a: &NavArea| {
        let heights = [a.nw.z, a.ne_z, a.se.z, a.sw_z];
        (a.nw.x..=a.se.x).contains(&x)
            && (a.nw.y..=a.se.y).contains(&y)
            && heights.iter().all(|h| (h - z).abs() < 0.5)
    };
    out.mesh.areas.iter().any(is_there)
}

/// `map` with a wall over 8 units on each side of x = 0, higher than can be
/// climbed.
fn split(map: MapBuilder) -> MapBuilder {
    map.solid_box(vec3(-8.0, -200.0, 0.0), vec3(8.0, 200.0, 256.0))
}

/// `flat_room` with a square post, 250 high, that nothing leads up to.
fn room_with_post(side: f32) -> MapBuilder {
    let (mins, maxs) = (vec3(40.0, 40.0, 0.0), vec3(40.0 + side, 40.0 + side, 250.0));
    flat_room().solid_box(mins, maxs)
}

#[test]
fn both_sides_of_a_wall_are_covered_only_if_all_ground_is_seeded() {
    let out = gen(split(flat_room()), &GenOptions::default()).unwrap();
    assert!(covers(&out, -100.0, 50.0, 0.0) && !covers(&out, 100.0, 50.0, 0.0));
    let out = gen(split(flat_room()), &seed_all()).unwrap();
    assert!(covers(&out, -100.0, 50.0, 0.0) && covers(&out, 100.0, 50.0, 0.0));
    assert_eq!(out.stats.seed_class, "info_player_start");
}

#[test]
fn a_roof_that_nothing_leads_to_is_covered() {
    let map = || room_with_post(120.0);
    let out = gen(map(), &GenOptions::default()).unwrap();
    assert!(!covers(&out, 100.0, 100.0, 250.0));
    let out = gen(map(), &seed_all()).unwrap();
    assert!(covers(&out, 100.0, 100.0, 250.0));
}

#[test]
fn seeding_all_ground_needs_no_spawn() {
    let result = gen(empty_room(), &GenOptions::default());
    assert!(matches!(result, Err(GenError::NoSpawn)));
    let out = gen(split(empty_room()), &seed_all()).unwrap();
    assert!(covers(&out, -100.0, 50.0, 0.0) && covers(&out, 100.0, 50.0, 0.0));
    assert_eq!(out.stats.seed_class, "");

    // The spawn is over the void.
    let lost = || {
        let origin = ("origin", "5000 5000 0");
        empty_room().entity(&[("classname", "info_player_start"), origin])
    };
    let result = gen(lost(), &GenOptions::default());
    assert!(matches!(result, Err(GenError::SpawnWithoutGround { .. })));
    let out = gen(lost(), &seed_all()).unwrap();
    assert!(covers(&out, 100.0, 50.0, 0.0));
}

#[test]
fn seeding_all_ground_gives_the_same_file_every_time() {
    let map = || split(room_with_post(120.0));
    let first = nav_bytes(&gen(map(), &seed_all()).unwrap());
    for _ in 0..3 {
        assert!(nav_bytes(&gen(map(), &seed_all()).unwrap()) == first);
    }
}

#[test]
fn sky_is_not_walked_on() {
    let (mins, maxs) = (vec3(-216.0, -216.0, 300.0), vec3(216.0, 216.0, 316.0));
    let roofed = |flags| flat_room().box_with(mins, maxs, CONTENTS_SOLID, flags);
    assert!(covers(
        &gen(roofed(0), &seed_all()).unwrap(),
        0.0,
        0.0,
        316.0
    ));
    let out = gen(roofed(SURF_SKY), &seed_all()).unwrap();
    assert!(!covers(&out, 0.0, 0.0, 316.0) && covers(&out, 0.0, 0.0, 0.0));
}

/// Both halves of the room are covered, but not the roof over them.
#[test]
fn the_outside_of_a_sealed_map_is_not_walked_on() {
    let (mins, maxs) = (vec3(-216.0, -216.0, 256.0), vec3(216.0, 216.0, 272.0));
    let map = split(flat_room())
        .solid_box(mins, maxs)
        .sealed(vec3(-200.0, -200.0, 0.0), vec3(200.0, 200.0, 256.0));
    let out = gen(map, &seed_all()).unwrap();
    assert!(covers(&out, -100.0, 50.0, 0.0) && covers(&out, 100.0, 50.0, 0.0));
    assert!(!covers(&out, 100.0, 50.0, 272.0));
}

#[test]
fn seeding_can_be_cancelled() {
    #[derive(Default)]
    struct Cancelled {
        asked: Cell<u32>,
        reports: u32,
    }
    impl GenControl for Cancelled {
        fn progress(&mut self, _: Progress) {
            self.reports += 1;
        }

        fn cancelled(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            true
        }
    }
    let bsp = Bsp::parse(&flat_room().build()).unwrap();
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    // Seeding does not report, and exploring begins with a report.
    for (opts, reports) in [(seed_all(), 0), (GenOptions::default(), 1)] {
        let mut ctl = Cancelled::default();
        let result = generate(&bsp, &world, &opts, &mut ctl);
        assert!(matches!(result, Err(GenError::Cancelled)));
        assert_eq!((ctl.asked.get(), ctl.reports), (1, reports));
    }
}

/// The post's top is an island: it can be fallen off only by those who are on it,
/// but further than is survived.
#[test]
fn only_tiny_islands_are_cleaned_up() {
    let high = |side: f32| {
        let (mins, maxs) = (vec3(40.0, 40.0, 0.0), vec3(40.0 + side, 40.0 + side, 500.0));
        flat_room().solid_box(mins, maxs)
    };
    let both = GenOptions {
        clean_tiny_areas: true,
        ..seed_all()
    };
    for (side, is_tiny) in [(60.0, true), (150.0, false)] {
        let middle = 40.0 + side / 2.0;
        let dirty = gen(high(side), &seed_all()).unwrap();
        assert!(covers(&dirty, middle, middle, 500.0));
        assert_eq!(dirty.stats.removed_areas, 0);

        let cleaned = gen(high(side), &both).unwrap();
        cleaned.mesh.validate().unwrap();
        assert_eq!(covers(&cleaned, middle, middle, 500.0), !is_tiny);
        let removed = cleaned.stats.removed_areas;
        assert_eq!(removed > 0, is_tiny);
        assert_eq!(cleaned.stats.areas + removed, dirty.stats.areas);
        // What is left is as it was, ids and connections included.
        let is_left = |a: &&NavArea| cleaned.mesh.areas.iter().any(|b| b.id == a.id);
        let left: Vec<_> = dirty.mesh.areas.iter().filter(is_left).cloned().collect();
        assert_eq!(cleaned.mesh.areas, left);
    }
}

#[test]
fn a_ladder_keeps_a_tiny_place_in_the_mesh() {
    // A tower at the end of a ladder; its top is 8 cells at most.
    let map = || {
        let (mins, maxs) = (vec3(96.0, -16.0, 0.0), vec3(100.0, 16.0, 450.0));
        flat_room()
            .solid_box(vec3(100.0, -40.0, 0.0), vec3(180.0, 40.0, 450.0))
            .box_with(mins, maxs, CONTENTS_LADDER, 0)
    };
    let opts = GenOptions {
        ladders: true,
        ..clean()
    };
    let out = gen(map(), &opts).unwrap();
    assert!(covers(&out, 140.0, 0.0, 450.0));
    assert_eq!((out.stats.removed_areas, out.stats.ladders), (0, 1));
    // Nothing else joins it to the room.
    let (tower, room): (Vec<_>, Vec<_>) = out.mesh.areas.iter().partition(|a| a.nw.z > 400.0);
    let leads_to = |from: &[&NavArea], to: &[&NavArea]| {
        let mut links = from.iter().flat_map(|a| a.connections.iter().flatten());
        links.any(|id| to.iter().any(|a| a.id == *id))
    };
    assert!(!leads_to(&tower, &room) && !leads_to(&room, &tower));
}

#[test]
fn cleaning_up_a_joined_mesh_changes_nothing() {
    for map in [flat_room as fn() -> MapBuilder, || two_levels(18.0)] {
        let plain = gen(map(), &GenOptions::default()).unwrap();
        assert_eq!(gen(map(), &clean()).unwrap(), plain);
    }
}

/// Run with `cargo test --release --test fixes -- --ignored --nocapture`.
#[test]
#[ignore = "slow; prints what each option does to a real map"]
fn lockdown_with_each_fix() {
    let Some(bytes) = real_map() else { return };
    let bsp = Bsp::parse(&bytes).unwrap();
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    let run = |seed_all_walkable, clean_tiny_areas| {
        let opts = GenOptions {
            seed_all_walkable,
            clean_tiny_areas,
            ..GenOptions::default()
        };
        let start = Instant::now();
        let out = generate(&bsp, &world, &opts, &mut NoControl).unwrap();
        println!(
            "seed all {seed_all_walkable}, clean up {clean_tiny_areas}: {} nodes, {} areas, \
             {} removed, {:.2} s",
            out.stats.nodes,
            out.stats.areas,
            out.stats.removed_areas,
            start.elapsed().as_secs_f32()
        );
        out
    };
    let plain = run(false, false);
    // Everything there is reached from the spawn, so there are no islands.
    assert_eq!(run(false, true).mesh, plain.mesh);
    let seeded = run(true, false);
    assert!(seeded.stats.areas > plain.stats.areas);
    let both = run(true, true);
    assert!(both.stats.removed_areas > 0);
    assert_eq!(
        both.stats.areas + both.stats.removed_areas,
        seeded.stats.areas
    );
}
