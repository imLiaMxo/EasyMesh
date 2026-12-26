//! Which areas see each other in whole maps, through the public API.

mod common;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::{
    generate, write_nav, AnalysisOptions, Bsp, GenControl, GenError, GenOptions, GenOutput,
    NavMesh, NoControl, Phase, Progress, SolidOptions, VisData, World,
};
use glam::vec3;

/// Of dm_lockdown with visibility as the only analysis. See
/// `output_matches_the_pinned_digests` in `generate.rs` for when it may change.
const LOCKDOWN_DIGEST: u64 = 0xcfdb_c182_a9ed_5c85;

fn with_visibility() -> GenOptions {
    GenOptions {
        analysis: AnalysisOptions {
            visibility: true,
            ..AnalysisOptions::default()
        },
        ..GenOptions::default()
    }
}

fn gen_bytes(
    bytes: &[u8],
    opts: &GenOptions,
    ctl: &mut dyn GenControl,
) -> Result<GenOutput, GenError> {
    let bsp = Bsp::parse(bytes).expect("the map parses");
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    generate(&bsp, &world, opts, ctl)
}

fn gen(map: MapBuilder, opts: &GenOptions) -> NavMesh {
    gen_bytes(&map.build(), opts, &mut NoControl).unwrap().mesh
}

fn nav_bytes(mesh: &NavMesh) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_nav(mesh, &mut bytes).unwrap();
    bytes
}

/// A floor from -`half` to `half` with a spawn at its middle.
fn open_floor(half: f32) -> MapBuilder {
    MapBuilder::new()
        .solid_box(vec3(-half, -half, -16.0), vec3(half, half, 0.0))
        .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")])
}

/// `count` by `count` rooms, 400 from wall to wall, with a door in the middle of
/// each side. A map can number the planes of up to 36 by 36.
fn rooms(count: i32) -> MapBuilder {
    let half = count as f32 * 200.0;
    let mut map = MapBuilder::new()
        .solid_box(vec3(-half, -half, -16.0), vec3(half, half, 0.0))
        .entity(&[
            ("classname", "info_player_start"),
            ("origin", "-100 -100 1"),
        ]);
    for line in 0..=count {
        let at = line as f32 * 400.0 - half;
        for room in 0..count {
            let from = room as f32 * 400.0 - half;
            for (start, end) in [(0.0, 150.0), (250.0, 400.0)] {
                let (start, end) = (from + start, from + end);
                map = map
                    .solid_box(vec3(at - 8.0, start, 0.0), vec3(at + 8.0, end, 192.0))
                    .solid_box(vec3(start, at - 8.0, 0.0), vec3(end, at + 8.0, 192.0));
            }
        }
    }
    map
}

/// What each area sees, by id, with what it inherits worked in.
fn expanded(mesh: &NavMesh) -> BTreeMap<u32, BTreeMap<u32, u8>> {
    let find = |id: u32| mesh.areas.iter().find(|a| a.id == id);
    let expand = |area: &easymesh_core::NavArea| {
        let source = find(area.inherit_visibility_from);
        // Whoever is inherited from has a complete list.
        assert!(source.is_none_or(|s| s.inherit_visibility_from == 0));
        let mut seen: BTreeMap<u32, u8> = BTreeMap::new();
        seen.extend(source.iter().flat_map(|s| s.visible.iter().copied()));
        seen.extend(area.visible.iter().copied());
        seen.retain(|_, flags| *flags != 0);
        (area.id, seen)
    };
    mesh.areas.iter().map(expand).collect()
}

#[test]
fn lists_are_symmetric_and_have_the_area_itself() {
    let mesh = gen(rooms(3), &with_visibility());
    assert_eq!(mesh.validate(), Ok(()));
    let all = expanded(&mesh);
    let (mut inheriting, mut hidden) = (0, 0);
    for area in &mesh.areas {
        let seen = &all[&area.id];
        assert_eq!(seen[&area.id], 2);
        assert!(seen.keys().all(|other| all[other].contains_key(&area.id)));
        hidden += mesh.areas.len() - seen.len();
        if area.inherit_visibility_from != 0 {
            assert!(area.visible.len() <= 64);
            inheriting += 1;
        } else {
            assert!(area
                .visible
                .iter()
                .all(|&(_, flags)| (1..=3).contains(&flags)));
        }
    }
    assert!(inheriting > 0 && hidden > 0, "{inheriting} {hidden}");
}

/// Nothing is in the way on an open floor, so the first look, which takes the
/// whole area along, is enough every time: every area sees every other with 2.
/// All lists hold the same, so those of the areas that inherit are empty.
#[test]
fn an_open_floor_is_all_visible() {
    let opts = GenOptions {
        area_max_size: 4,
        ..with_visibility()
    };
    let mesh = gen(open_floor(400.0), &opts);
    let everything: BTreeMap<u32, u8> = mesh.areas.iter().map(|a| (a.id, 2)).collect();
    assert!(everything.len() > 40);
    assert!(expanded(&mesh).values().all(|seen| *seen == everything));
    for area in &mesh.areas {
        let is_empty = area.visible.is_empty();
        assert_eq!(is_empty, area.inherit_visibility_from != 0);
    }
}

#[test]
fn distance_limits_what_is_listed() {
    let opts = GenOptions {
        area_max_size: 4,
        max_view_distance: 300.0,
        ..with_visibility()
    };
    let mesh = gen(open_floor(400.0), &opts);
    let all = expanded(&mesh);
    let center = |id: u32| {
        let area = mesh.areas.iter().find(|a| a.id == id).unwrap();
        (area.nw + area.se) / 2.0
    };
    for (&id, seen) in &all {
        for &other in all.keys() {
            let is_near = center(id).distance(center(other)) <= 300.0;
            assert_eq!(seen.contains_key(&other), is_near, "{id} {other}");
        }
    }
}

/// `map` cut at x = 0 into two clusters that cannot see each other, according to
/// the lumps that are added.
fn split_in_clusters(map: MapBuilder) -> Vec<u8> {
    const PLANES: usize = 1;
    const VISIBILITY: usize = 4;
    const NODES: usize = 5;
    const LEAVES: usize = 10;
    const MODELS: usize = 14;
    let mut file = map.build();
    let int = |file: &[u8], at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    let lump = |file: &[u8], lump: usize| {
        let (start, length) = (int(file, 8 + lump * 16), int(file, 12 + lump * 16));
        file[start as usize..][..length as usize].to_vec()
    };
    let mut planes = lump(&file, PLANES);
    let plane = planes.len() as u32 / 20;
    for value in [1.0_f32, 0.0, 0.0, 0.0] {
        planes.extend(value.to_le_bytes());
    }
    planes.extend([0; 4]);
    // The leaf that has all of the world's brushes, and a copy of it.
    let mut leaves = lump(&file, LEAVES);
    let copy = leaves.len() as i32 / 32;
    leaves.extend_from_within(..32);
    leaves[copy as usize * 32 + 4] = 1;
    let mut node = plane.to_le_bytes().to_vec();
    node.extend((-1_i32).to_le_bytes());
    node.extend((-copy - 1).to_le_bytes());
    node.resize(32, 0);
    let mut models = lump(&file, MODELS);
    models[36..40].fill(0);
    let mut visibility = Vec::new();
    for value in [2_u32, 20, 20, 21, 21] {
        visibility.extend(value.to_le_bytes());
    }
    visibility.extend([0b01, 0b10]);

    for (lump, data) in [
        (PLANES, planes),
        (VISIBILITY, visibility),
        (NODES, node),
        (LEAVES, leaves),
        (MODELS, models),
    ] {
        let start = file.len() as u32;
        file[8 + lump * 16..][..4].copy_from_slice(&start.to_le_bytes());
        file[12 + lump * 16..][..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend(data);
    }
    file
}

/// Nothing solid is between the halves, so only the map's own visibility keeps
/// them apart. An area of which any part is in the other half, or whose outermost
/// samples are within 8 of it, still sees that half.
#[test]
fn the_maps_visibility_data_is_respected() {
    let opts = GenOptions {
        area_max_size: 4,
        ..with_visibility()
    };
    let bytes = split_in_clusters(open_floor(400.0));
    let out = gen_bytes(&bytes, &opts, &mut NoControl).unwrap();
    assert_eq!(out.stats.vis_data, Some(VisData::Used));
    let mesh = out.mesh;
    let all = expanded(&mesh);
    let side =
        |area: &easymesh_core::NavArea| i32::from(area.nw.x > 0.0) - i32::from(area.se.x < 0.0);
    let mut apart = 0;
    for a in &mesh.areas {
        for b in &mesh.areas {
            if side(a) * side(b) == -1 {
                assert!(!all[&a.id].contains_key(&b.id));
                apart += 1;
            } else if side(a) * side(b) == 1 {
                assert!(all[&a.id].contains_key(&b.id));
            }
        }
    }
    assert!(apart > 100, "{apart}");
}

#[test]
fn it_is_known_what_use_the_maps_visibility_data_was() {
    let vis_data = |bytes: &[u8], opts: &GenOptions| {
        let out = gen_bytes(bytes, opts, &mut NoControl).unwrap();
        out.stats.vis_data
    };
    let mut bytes = split_in_clusters(open_floor(100.0));
    assert_eq!(vis_data(&bytes, &with_visibility()), Some(VisData::Used));
    assert_eq!(vis_data(&bytes, &GenOptions::default()), None);
    // The visibility lump now has fewer clusters than the map.
    let entry = 8 + 4 * 16;
    let start = u32::from_le_bytes(bytes[entry..entry + 4].try_into().unwrap());
    bytes[start as usize] = 1;
    assert_eq!(vis_data(&bytes, &with_visibility()), Some(VisData::Damaged));
    let plain = open_floor(100.0).build();
    assert_eq!(vis_data(&plain, &with_visibility()), Some(VisData::Missing));
}

#[test]
fn the_number_of_threads_does_not_show() {
    let with_threads = |threads| GenOptions {
        threads,
        area_max_size: 6,
        ..with_visibility()
    };
    let bytes = |threads| nav_bytes(&gen(rooms(3), &with_threads(threads)));
    let one = bytes(1);
    for threads in [2, 8, 0] {
        assert!(bytes(threads) == one, "{threads} threads");
    }
}

#[test]
fn only_visibility_changes() {
    let plain = gen(rooms(2), &GenOptions::default());
    let mut mesh = gen(rooms(2), &with_visibility());
    assert_ne!(mesh, plain);
    for area in &mut mesh.areas {
        area.visible.clear();
        area.inherit_visibility_from = 0;
    }
    // Whether the mesh counts as analyzed is not up to this step.
    mesh.analyzed = plain.analyzed;
    assert_eq!(mesh, plain);
}

#[test]
fn a_single_area_sees_itself() {
    let mesh = gen(open_floor(100.0), &with_visibility());
    assert_eq!(mesh.areas.len(), 1);
    assert_eq!(mesh.areas[0].visible, [(mesh.areas[0].id, 2)]);
}

/// Cancels at the fifth report of analysis.
#[derive(Default)]
struct StopLater {
    reports: u32,
    cancelled: Cell<Option<Instant>>,
}

impl GenControl for StopLater {
    fn progress(&mut self, p: Progress) {
        assert_eq!(self.cancelled.get(), None, "went on after cancelling");
        self.reports += u32::from(p.phase == Phase::Analyzing);
    }

    fn cancelled(&self) -> bool {
        let is_due = self.reports >= 5;
        if is_due {
            self.cancelled.set(Some(Instant::now()));
        }
        is_due
    }
}

/// 2,304 areas, so there are at least 36 reports.
#[test]
fn cancelling_a_large_mesh_is_prompt() {
    let opts = GenOptions {
        area_max_size: 1,
        ..with_visibility()
    };
    let mut ctl = StopLater::default();
    let result = gen_bytes(&open_floor(600.0).build(), &opts, &mut ctl);
    assert!(matches!(result, Err(GenError::Cancelled)));
    // Room for a slow, busy machine.
    let late = ctl.cancelled.get().unwrap().elapsed();
    assert!(late < Duration::from_secs(2), "{late:?}");
}

/// How many areas inherit, how many entries are stored, and how many there are
/// with those that are inherited.
fn counts(mesh: &NavMesh) -> (usize, usize, usize) {
    (
        mesh.areas
            .iter()
            .filter(|a| a.inherit_visibility_from != 0)
            .count(),
        mesh.areas.iter().map(|a| a.visible.len()).sum(),
        expanded(mesh).values().map(BTreeMap::len).sum(),
    )
}

#[test]
fn lockdown_with_visibility() {
    let Some(bytes) = real_map() else { return };
    let out = gen_bytes(&bytes, &with_visibility(), &mut NoControl).unwrap();
    assert_eq!(out.stats.vis_data, Some(VisData::Used));
    let mesh = out.mesh;
    assert_eq!(
        (mesh.areas.len(), counts(&mesh)),
        (379, (233, 12972, 20273))
    );
    let found = fnv1a(&nav_bytes(&mesh));
    assert_eq!(found, LOCKDOWN_DIGEST, "{found:#018x}");
}

/// Prints how long visibility takes. Run it on its own, in release mode:
/// `cargo test --release --test visibility -- --ignored --nocapture`
#[test]
#[ignore = "only measures time"]
fn timings() {
    let mut maps = vec![
        ("small floor", open_floor(565.0).build(), 1),
        ("20 by 20 rooms", rooms(20).build(), 50),
        ("36 by 36 rooms", rooms(36).build(), 50),
        ("floor", open_floor(1400.0).build(), 1),
        ("wide floor", open_floor(14000.0).build(), 8),
    ];
    if let Some(bytes) = real_map() {
        maps.insert(0, ("dm_lockdown", bytes, 50));
    }
    for (name, bytes, area_max_size) in maps {
        for threads in [1, 0] {
            let opts = GenOptions {
                threads,
                area_max_size,
                ..with_visibility()
            };
            let mut ctl = Timer::default();
            let mesh = gen_bytes(&bytes, &opts, &mut ctl).unwrap().mesh;
            let took = ctl.ended.unwrap() - ctl.began.unwrap();
            let stored: usize = mesh.areas.iter().map(|a| a.visible.len()).sum();
            println!(
                "{name}: {} areas, {threads} threads, {took:.2?}, longest gap {:.0?}, {stored} \
                 entries, {} bytes",
                mesh.areas.len(),
                ctl.gap,
                nav_bytes(&mesh).len(),
            );
        }
    }
}

#[derive(Default)]
struct Timer {
    began: Option<Instant>,
    ended: Option<Instant>,
    /// The longest time between two reports of analysis.
    gap: Duration,
    last: Option<Instant>,
}

impl GenControl for Timer {
    fn progress(&mut self, p: Progress) {
        let now = Instant::now();
        if let (Phase::Analyzing | Phase::Finishing, Some(_)) = (p.phase, self.began) {
            let last = self.last.unwrap_or(now);
            self.gap = self.gap.max(now - last);
            self.last = Some(now);
        }
        match p.phase {
            Phase::Analyzing => self.began = self.began.or(Some(Instant::now())),
            Phase::Finishing => self.ended = Some(Instant::now()),
            _ => {}
        }
    }

    fn cancelled(&self) -> bool {
        false
    }
}
