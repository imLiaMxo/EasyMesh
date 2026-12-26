//! Hiding spots, sniper spots and encounters of whole maps.

mod common;

use std::time::{Duration, Instant};

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::collision::{CONTENTS_LADDER, CONTENTS_SOLID};
use easymesh_core::{
    generate, read_nav, write_nav, AnalysisOptions, Bsp, GenControl, GenError, GenOptions,
    GenOutput, NavArea, NoControl, Phase, Progress, SolidOptions, World,
};
use glam::vec3;

/// Flags of a hiding spot.
const IN_COVER: u8 = 1;
const GOOD_SNIPER_SPOT: u8 = 2;
const IDEAL_SNIPER_SPOT: u8 = 4;
const EXPOSED: u8 = 8;

fn run(
    map: &[u8],
    analysis: AnalysisOptions,
    threads: usize,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    let bsp = Bsp::parse(map).unwrap();
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    let opts = GenOptions {
        analysis,
        threads,
        ..GenOptions::default()
    };
    generate(&bsp, &world, &opts, ctl)
}

fn analyze(map: MapBuilder, analysis: AnalysisOptions) -> GenOutput {
    run(&map.build(), analysis, 0, &mut NoControl).unwrap()
}

/// Hiding and sniper spots.
fn spots() -> AnalysisOptions {
    AnalysisOptions {
        hiding_spots: true,
        sniper_spots: true,
        ..AnalysisOptions::default()
    }
}

fn nav_bytes(out: &GenOutput) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_nav(&out.mesh, &mut bytes).unwrap();
    bytes
}

/// Id, x, y and flags of every hiding spot, in the order of the areas.
fn found(out: &GenOutput) -> Vec<(u32, f32, f32, u8)> {
    let spots = out.mesh.areas.iter().flat_map(|area| &area.hiding_spots);
    spots.map(|s| (s.id, s.pos.x, s.pos.y, s.flags)).collect()
}

/// A walled floor, 400 wide, from x = 0 to `end`, below a ledge at z = 128 that
/// is over x from -200 to 0.
fn ledge(end: f32) -> MapBuilder {
    let block = |map: MapBuilder, west: f32, north: f32, east: f32, south: f32, z: [f32; 2]| {
        map.solid_box(vec3(west, north, z[0]), vec3(east, south, z[1]))
    };
    let (out, walls) = (end + 16.0, [0.0, 512.0]);
    let map = block(MapBuilder::new(), -216.0, -216.0, out, 216.0, [-16.0, 0.0]);
    let map = block(map, -216.0, -216.0, -200.0, 216.0, walls);
    let map = block(map, end, -216.0, out, 216.0, walls);
    let map = block(map, -200.0, -216.0, end, -200.0, walls);
    let map = block(map, -200.0, 200.0, end, 216.0, walls);
    let map = block(map, -200.0, -200.0, 0.0, 200.0, [0.0, 128.0]);
    map.entity(&[("classname", "info_player_start"), ("origin", "-100 0 129")])
}

#[test]
fn a_pillar_in_a_room_adds_no_corners() {
    let pillar = flat_room().solid_box(vec3(-32.0, -32.0, 0.0), vec3(32.0, 32.0, 256.0));
    let out = analyze(pillar, spots());
    // The samples of the room end at 175. The pillar leaves four areas around it:
    // one along the west wall, one along the east wall, and one north and one
    // south of the pillar between them. The sides of the first two that face the
    // pillar have ways through at both ends, and the other two are open to the
    // west and east. That leaves the corners of the room, 12.5 in, and an area's
    // corners go NW, NE, SE, SW.
    //
    // Each is 37.5 from two walls. Lines of 100 meet a wall if they are within
    // 67.5 degrees of its direction (100 * cos 67.5 = 38.3): 7 of the 16 for each
    // wall, 3 of which are the same, so 11, and 8 are enough for cover. The room
    // is too small for snipers.
    let expected = [
        (1, -162.5, -162.5, IN_COVER),
        (2, -162.5, 162.5, IN_COVER),
        (3, 162.5, -162.5, IN_COVER),
        (4, 162.5, 162.5, IN_COVER),
    ];
    assert_eq!(out.mesh.areas.len(), 4);
    assert_eq!(found(&out), expected);
    assert_eq!(out.stats.hiding_spots, 4);
}

#[test]
fn open_floor_has_spots_only_at_its_far_corners() {
    let floor = vec3(1900.0, 1900.0, 0.0);
    let map = MapBuilder::new()
        .solid_box(-floor - vec3(0.0, 0.0, 16.0), floor)
        .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
    let out = analyze(map, spots());
    // The edge of the floor is as good as a wall to the corner rule, but there
    // is nothing to stop the lines that look for cover. All of the floor is in
    // view, up to 5300 away.
    let spots = found(&out);
    assert_eq!(spots.len(), 4);
    let edge = out.mesh.areas.iter().map(|a| a.se.x).fold(0.0, f32::max);
    for (_, x, y, flags) in spots {
        assert_eq!((x.abs(), y.abs()), (edge - 12.5, edge - 12.5));
        assert_eq!(flags, EXPOSED | IDEAL_SNIPER_SPOT);
    }
    // Areas with a neighbour on every side have none.
    let is_inner = |a: &&NavArea| a.connections.iter().all(|c| !c.is_empty());
    let inner: Vec<_> = out.mesh.areas.iter().filter(is_inner).collect();
    assert!(!inner.is_empty());
    assert!(inner.iter().all(|area| area.hiding_spots.is_empty()));
}

#[test]
fn snipers_on_a_ledge() {
    // The floor's last samples are at x = 950 and the ledge's first at -175, so
    // the spots are at x = -162.5 and 937.5, with cover as in any corner.
    //
    // From the ledge at y = -162.5: the points of the floor that are at least
    // 1000 away and further than all before are at x = 837.5 to 937.5 in the
    // first row, and then the last point of every row up to y = 162.5: 100 by
    // 325, which is less than 200 by 200, and at most 1155 away. From
    // the floor, rows on the ledge begin with their farthest point, so what is
    // in view has no width.
    let good = IN_COVER | GOOD_SNIPER_SPOT;
    let short = analyze(ledge(975.0), spots());
    let mut at: Vec<_> = found(&short);
    at.sort_by(|a, b| (a.1, a.2).partial_cmp(&(b.1, b.2)).unwrap());
    let at: Vec<_> = at
        .into_iter()
        .map(|(_, x, y, flags)| (x, y, flags))
        .collect();
    let expected = [
        (-162.5, -162.5, good),
        (-162.5, 162.5, good),
        (937.5, -162.5, good),
        (937.5, 162.5, good),
    ];
    assert_eq!(at, expected);

    // More than 1500 from end to end.
    let long = found(&analyze(ledge(2200.0), spots()));
    assert_eq!(long.len(), 4);
    let ideal = IN_COVER | IDEAL_SNIPER_SPOT;
    assert!(long.iter().all(|&(.., flags)| flags == ideal), "{long:?}");

    // Only if asked for.
    let hiding = AnalysisOptions {
        sniper_spots: false,
        ..spots()
    };
    let plain = found(&analyze(ledge(2200.0), hiding));
    assert!(plain.iter().all(|&(.., flags)| flags == IN_COVER));
}

/// Two walls that the generator walks through cut off each corner of an open
/// floor. The engine does not test see-through ones when it looks for what a
/// sniper could shoot, whose mask has no windows in it.
#[test]
fn snipers_see_past_brush_entities_that_are_see_through() {
    let run = |render_mode: &str| {
        let floor = vec3(1900.0, 1900.0, 0.0);
        let map = MapBuilder::new()
            .solid_box(-floor - vec3(0.0, 0.0, 16.0), floor)
            .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
        let brush = [("classname", "func_brush"), ("rendermode", render_mode)];
        let corners = [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)];
        let map = corners.into_iter().fold(map, |map, (x, y)| {
            let wall = |from: (f32, f32), to: (f32, f32)| {
                let (a, b) = (
                    vec3(from.0 * x, from.1 * y, 0.0),
                    vec3(to.0 * x, to.1 * y, 100.0),
                );
                (a.min(b), a.max(b), CONTENTS_SOLID)
            };
            let walls = [
                wall((1700.0, 1700.0), (1708.0, 1900.0)),
                wall((1700.0, 1700.0), (1900.0, 1708.0)),
            ];
            map.brush_entity(&brush, &walls)
        });
        analyze(map, spots())
    };
    let flags = |out: &GenOutput| -> Vec<u8> { found(out).iter().map(|s| s.3).collect() };
    let (solid, see_through) = (run("0"), run("10"));
    assert_eq!(flags(&solid), [EXPOSED; 4]);
    assert_eq!(flags(&see_through), [EXPOSED | IDEAL_SNIPER_SPOT; 4]);
    // The engine keeps a byte of the number.
    assert_eq!(flags(&run("256")), [EXPOSED; 4]);
}

#[test]
fn spot_ids_count_from_one_and_survive_the_file() {
    let out = analyze(ledge(2200.0), spots());
    let ids: Vec<u32> = found(&out).into_iter().map(|(id, ..)| id).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert_eq!(read_nav(&nav_bytes(&out)).unwrap(), out.mesh);
}

/// Hiding spots and visibility are what the engine finds even in its quickest
/// analysis.
#[test]
fn a_mesh_is_analyzed_if_no_essential_step_is_missing() {
    for bits in 1..16 {
        let on = |bit: u32| bits & (1 << bit) != 0;
        let analysis = AnalysisOptions {
            hiding_spots: on(0),
            visibility: on(1),
            sniper_spots: on(2),
            encounter_spots: on(3),
        };
        if analysis.hiding_spots || !(analysis.sniper_spots || analysis.encounter_spots) {
            let out = analyze(flat_room(), analysis.clone());
            assert_eq!(out.mesh.analyzed, on(0) && on(1), "{analysis:?}");
        }
    }
}

#[test]
fn threads_and_repeats_change_nothing() {
    let map = ledge(2200.0).build();
    let bytes = |threads| nav_bytes(&run(&map, all_steps(), threads, &mut NoControl).unwrap());
    let first = bytes(1);
    assert!(first == bytes(1), "differs between runs");
    assert!(first == bytes(3), "differs with threads");
}

/// Stops once this many areas have been analyzed.
struct StopAt {
    current: u64,
    seen: u64,
}

impl GenControl for StopAt {
    fn progress(&mut self, p: Progress) {
        if p.phase == Phase::Analyzing {
            assert!(self.seen <= p.current, "went back");
            self.seen = p.current;
        }
    }

    fn cancelled(&self) -> bool {
        self.seen >= self.current
    }
}

#[test]
fn analysis_can_be_cancelled_in_every_step() {
    let map = ledge(2200.0).build();
    let plain = run(&map, AnalysisOptions::default(), 0, &mut NoControl).unwrap();
    let areas = plain.stats.areas as u64;
    let steps = 3;
    for current in 1..=steps * areas {
        let mut ctl = StopAt { current, seen: 0 };
        let result = run(&map, all_steps(), 0, &mut ctl);
        assert!(matches!(result, Err(GenError::Cancelled)), "{current}");
    }
}

/// How many hiding spots have each value of `flags`, by value.
fn flag_counts(out: &GenOutput) -> Vec<(u8, usize)> {
    let mut counts = std::collections::BTreeMap::new();
    for (.., flags) in found(out) {
        *counts.entry(flags).or_default() += 1;
    }
    counts.into_iter().collect()
}

/// Every step that is about spots.
fn all_steps() -> AnalysisOptions {
    AnalysisOptions {
        encounter_spots: true,
        ..spots()
    }
}

/// The spots on the way through the area at (x, y) from one neighbour to another,
/// which are given by what they contain too.
fn met(out: &GenOutput, at: (f32, f32), from: (f32, f32), to: (f32, f32)) -> Vec<(u32, u8)> {
    let area = |(x, y): (f32, f32)| {
        let mut areas = out.mesh.areas.iter();
        let found = areas.find(|a| a.nw.x < x && x < a.se.x && a.nw.y < y && y < a.se.y);
        found.expect("there is an area")
    };
    let (from, to) = (area(from).id, area(to).id);
    let mut ways = area(at).encounters.iter();
    let way = ways.find(|e| (e.from_area, e.to_area) == (from, to));
    let spots = way.expect("there is such a way").spots.iter();
    spots.map(|order| (order.spot_id, order.t)).collect()
}

#[test]
fn a_corridor_past_a_side_room() {
    // A corridor along y = 0, 140 wide, from x = -600 to 600. A doorway from
    // x = -35 to 35, through a wall from y = 70 to 90, leads to a room from
    // x = -200 to 200 that ends at y = 320.
    let walls = [
        [-700.0, -100.0, 700.0, -70.0],
        [-700.0, -70.0, -600.0, 70.0],
        [600.0, -70.0, 700.0, 70.0],
        [-700.0, 70.0, -35.0, 90.0],
        [35.0, 70.0, 700.0, 90.0],
        [-220.0, 90.0, -200.0, 320.0],
        [200.0, 90.0, 220.0, 320.0],
        [-220.0, 320.0, 220.0, 340.0],
    ];
    let floor = MapBuilder::new().solid_box(vec3(-700.0, -100.0, -16.0), vec3(700.0, 340.0, 0.0));
    let map = walls
        .into_iter()
        .fold(floor, |map, [west, north, east, south]| {
            map.solid_box(vec3(west, north, 0.0), vec3(east, south, 256.0))
        });
    let start = [("classname", "info_player_start"), ("origin", "-400 0 1")];
    let out = analyze(map.entity(&start), all_steps());

    // The room comes first, so its corners have the first ids.
    let corners: Vec<_> = found(&out)[..4].iter().map(|s| (s.0, s.1, s.2)).collect();
    let expected = [
        (1, -162.5, 112.5),
        (2, 162.5, 112.5),
        (3, 162.5, 287.5),
        (4, -162.5, 287.5),
    ];
    assert_eq!(corners, expected);

    // The corridor's areas end at x = -300, 0 and 300. Those next to the middle
    // are crossed from end to end in stops of 25, along y = 0.
    //
    // From (x, 0), the line to spot 3 passes the wall at x + (162.5 - x) * 70 /
    // 287.5 and x + (162.5 - x) * 90 / 287.5. At x = -100 that is -36.1 and -17.8,
    // so the wall is in the way, and at x = -75 it is -17.2 and -0.7. That is 225
    // of 300, and 255 * 0.75 = 191.25. The spot is then 237.5 ahead and 287.5 to
    // the side, which is more than 45 degrees off. The other spots cannot be seen
    // from there.
    let [west, east] = [(-150.0, 0.0), (150.0, 0.0)];
    let [far_west, far_east] = [(-400.0, 0.0), (400.0, 0.0)];
    assert_eq!(met(&out, west, far_west, east), [(3, 191)]);
    // The other way, spot 3 is out of sight from x = 0 (39.6 and 50.9) but not
    // from x = -25 (20.7 and 33.7): 25 of 300, or 21.25.
    assert_eq!(met(&out, west, east, far_west), [(3, 21)]);
    // The other half is a mirror image.
    assert_eq!(met(&out, east, far_east, west), [(4, 191)]);
    assert_eq!(met(&out, east, west, far_east), [(4, 21)]);

    // Every pair of links in both directions, and so none for a single link.
    for area in &out.mesh.areas {
        let links: usize = area.connections.iter().map(Vec::len).sum();
        assert_eq!(area.encounters.len(), links * links.saturating_sub(1));
        // Only Counter-Strike has any.
        assert_eq!(area.earliest_occupy, [0.0; 2]);
    }
}

/// The top of a tower that nothing but a ladder leads to, and further up than a
/// fall is survived. A ladder is no link, so no step gets from one to the other.
#[test]
fn a_mesh_joined_by_a_ladder_only_can_be_analyzed() {
    let (mins, maxs) = (vec3(96.0, -16.0, 0.0), vec3(100.0, 16.0, 450.0));
    let map = flat_room()
        .solid_box(vec3(100.0, -40.0, 0.0), vec3(180.0, 40.0, 450.0))
        .box_with(mins, maxs, CONTENTS_LADDER, 0);
    let bsp = Bsp::parse(&map.build()).unwrap();
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    let opts = GenOptions {
        ladders: true,
        analysis: AnalysisOptions {
            visibility: true,
            ..all_steps()
        },
        ..GenOptions::default()
    };
    let out = generate(&bsp, &world, &opts, &mut NoControl).unwrap();
    let mesh = &out.mesh;
    assert_eq!(mesh.validate(), Ok(()));
    assert_eq!((mesh.ladders.len(), mesh.analyzed), (1, true));

    let (tower, room): (Vec<_>, Vec<_>) = mesh.areas.iter().partition(|a| a.nw.z > 400.0);
    for (these, others) in [(&tower, &room), (&room, &tower)] {
        assert!(!these.is_empty());
        let links = these.iter().flat_map(|a| a.connections.iter().flatten());
        assert!(links.clone().all(|id| others.iter().all(|a| a.id != *id)));
        assert!(these.iter().any(|a| !a.hiding_spots.is_empty()));
        // Every area says what it sees, even if it has no links.
        let sees = |a: &NavArea| !a.visible.is_empty() || a.inherit_visibility_from != 0;
        assert!(these.iter().all(|a| sees(a)));
    }
    assert_eq!(read_nav(&nav_bytes(&out)).unwrap(), out.mesh);
}

#[test]
fn lockdown_has_the_pinned_spots_and_encounters() {
    let Some(map) = real_map() else { return };
    let mut out = run(&map, all_steps(), 0, &mut NoControl).unwrap();
    assert_eq!(out.stats.hiding_spots, 215);
    let expected = [
        (IN_COVER, 55),
        (IN_COVER | GOOD_SNIPER_SPOT, 42),
        (IN_COVER | IDEAL_SNIPER_SPOT, 52),
        (EXPOSED, 25),
        (EXPOSED | GOOD_SNIPER_SPOT, 25),
        (EXPOSED | IDEAL_SNIPER_SPOT, 16),
    ];
    assert_eq!(flag_counts(&out), expected);
    let encounters = out.mesh.areas.iter().flat_map(|area| &area.encounters);
    let met: usize = encounters.clone().map(|e| e.spots.len()).sum();
    assert_eq!((encounters.count(), met), (4660, 8040));
    let digest = fnv1a(&nav_bytes(&out));
    assert_eq!(
        digest, 0xfc82_734e_9072_152b,
        "the digest is now {digest:#018x}"
    );

    // Encounters change nothing else, so without them this is what a run with only
    // hiding and sniper spots gives.
    for area in &mut out.mesh.areas {
        area.encounters.clear();
    }
    let digest = fnv1a(&nav_bytes(&out));
    let pinned = 0xcad9_71db_4fea_6ffe;
    assert_eq!(digest, pinned, "without them it is now {digest:#018x}");
}

/// Prints how long analysis of a large city takes, and the longest it goes without
/// a report. Run it on its own, in release mode:
/// `cargo test --release --test analysis_spots -- --ignored --nocapture`
#[test]
#[ignore = "only measures time"]
fn time_of_a_city() {
    #[derive(Default)]
    struct Gaps {
        began: Option<Instant>,
        last: Option<Instant>,
        longest: Duration,
    }
    impl GenControl for Gaps {
        fn progress(&mut self, p: Progress) {
            if !matches!(p.phase, Phase::Analyzing | Phase::Finishing) {
                return;
            }
            let now = Instant::now();
            self.began.get_or_insert(now);
            self.longest = self.longest.max(now - self.last.unwrap_or(now));
            self.last = Some(now);
        }
    }

    // 16,000 wide, with a building in the middle of each block of 400, and a wall
    // at its side to hide behind.
    let floor = vec3(8000.0, 8000.0, 0.0);
    let mut map = MapBuilder::new()
        .solid_box(-floor - vec3(0.0, 0.0, 16.0), floor)
        .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
    for i in 0..1600 {
        let block = vec3((i % 40) as f32, (i / 40) as f32, 0.0) * 400.0 - floor;
        let (mins, maxs) = (vec3(100.0, 100.0, 0.0), vec3(300.0, 300.0, 600.0));
        let (low, high) = (vec3(300.0, 180.0, 0.0), vec3(360.0, 200.0, 120.0));
        map = map
            .solid_box(block + mins, block + maxs)
            .solid_box(block + low, block + high);
    }
    let map = map.build();
    let all = AnalysisOptions {
        visibility: true,
        ..all_steps()
    };
    for threads in [1, 0] {
        let mut gaps = Gaps::default();
        let out = run(&map, all.clone(), threads, &mut gaps).unwrap();
        println!(
            "{} areas, {} hiding spots, {threads} threads: {:.2?}, longest gap {:.0?}",
            out.stats.areas,
            out.stats.hiding_spots,
            gaps.last.unwrap() - gaps.began.unwrap(),
            gaps.longest,
        );
    }
}
