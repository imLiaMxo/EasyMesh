# EasyMesh Core (Mesh Only) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust library and command-line tool that read a Source `.bsp` and write a GMod-loadable `.nav` containing the walkable mesh (areas, connections, ladders, area flags), following the method of Valve's `nav_generate`.

**Architecture:** One library crate (`easymesh-core`) with four layers that depend only downward: `bsp` (parse the map) → `collision` (box sweeps against brushes and displacements) → `gen` (sample, build areas) → `nav` (data model and file format). A thin `easymesh-cli` crate drives it. No GUI, no game-content lookup, no props, no analysis: those are later plans.

**Tech Stack:** Rust 1.97 (2021 edition), `glam` (f32 `Vec3`), `thiserror`, `lzma-rs`, `bitflags`; `clap` and `anyhow` in the CLI only.

**Spec:** `docs/superpowers/specs/2026-12-25-easymesh-design.md` (this plan is step 1 of its "Order of work").

## Global Constraints

- All geometry math is `f32`, as in the engine, so rounding matches.
- The reference is Valve's Source SDK 2013: `nav_generate.cpp`, `nav_node.cpp`, `nav_area.cpp`, `nav_mesh.cpp`, `nav_ladder.cpp`, `nav_file.cpp`, `nav.h` under `.reference/sdk/src/game/server/`, and `.reference/sdk/src/public/bspfile.h`. Task 1 fetches it. **Where a test expectation in this plan contradicts the reference's logic, the reference wins:** fix the test and say why in the commit message.
- Port behaviour, never text. No SDK code, comments or files are copied into the repo. `.reference/` is git-ignored.
- An untouched run copies GMod's behaviour. Constants with game-specific variants use the non-Counter-Strike values: jump-crouch height 64, death drop 400, climb-up height 200.
- Sampling visits ground in the reference's exact order (depth-first, directions N, E, S, W, new nodes prepended to the node list). Output must be byte-identical across runs and machines. No `HashMap` iteration order may reach the output.
- Nav file: magic `0xFEEDFACE`, version `16`, sub-version `0`, little-endian.
- Library code never panics on bad input: every parse path returns an error.
- Commit to `main` as `Liam Maundrill <liammaundrill2015@gmail.com>`. No co-author lines, no AI attribution, no session links. Push after each task: `git push origin main`.
- Licence: MIT, `Copyright (c) 2026 Liam Maundrill`.

## Review Focus

1. **Corrupt or truncated BSP** (lump offset or length past end of file, lump length not a multiple of the record size): `Bsp::parse` returns `BspError`, no panic. Test in Task 3.
2. **LZMA-compressed lumps** (TF2-style repacked maps): parsed transparently. Test in Task 3.
3. **Entity lump oddities** (non-UTF-8 bytes, missing trailing NUL, braces inside quoted values, duplicate keys): parsed without panic, last duplicate wins for `get`. Test in Task 3.
4. **Spawn point in solid or over the void**: `generate` returns `GenError::NoSeed`, it does not hang or produce an empty file. Test in Task 15.
5. **Dangling IDs after merges and splits** (a connection or ladder naming an area that no longer exists crashes GMod on load): `NavMesh::validate` rejects it and `generate` runs it before returning. Test in Tasks 2 and 15.

---

## File Structure

```
Cargo.toml                         workspace: crates/*
LICENSE  README.md  .gitignore
scripts/fetch-reference.sh         sparse-clone the SDK into .reference/sdk
crates/easymesh-core/
  Cargo.toml                       feature "test-support" exposes MapBuilder
  src/lib.rs                       pub mod bsp, collision, gen, nav
  src/nav/mod.rs                   NavMesh, NavArea, NavLadder, Dir, Corner, NavAttr, validate
  src/nav/file.rs                  write_nav, read_nav
  src/bsp/mod.rs                   Bsp, BspError, Bsp::parse
  src/bsp/lumps.rs                 header, lump directory, LZMA, raw record readers
  src/bsp/entities.rs              Entity, parse_entities
  src/bsp/geometry.rs              brushes, models (tree walk), displacements
  src/bsp/builder.rs               MapBuilder (cfg(any(test, feature = "test-support")))
  src/collision/mod.rs             World, Trace, masks, TraceFilter, trace_hull/trace_line
  src/collision/brush.rs           Brush, sweep box vs brush
  src/collision/disp.rs            DispMesh, sweep box vs triangles
  src/collision/index.rs           static BVH over brushes and displacement triangles
  src/collision/entities.rs        which brush entities are solid / walk-through
  src/gen/mod.rs                   generate, GenControl, GenError, GenOutput, Stats
  src/gen/options.rs               GenOptions, HullOptions
  src/gen/node.rs                  NodeStore
  src/gen/seed.rs                  find_seeds
  src/gen/sample.rs                Sampler
  src/gen/area.rs                  AreaStore: in-progress areas, grid, geometry ops
  src/gen/build.rs                 areas from nodes
  src/gen/connect.rs               connect, mark jump/clip, merge
  src/gen/refine.rs                split under overhangs, square up, stairs, jump stitching
  src/gen/obstacle.rs              obstacle tops, fix-up, cliffs
  src/gen/ladder.rs                build and connect ladders
  tests/common/mod.rs              shared test maps (flat_room, steps, ramp, ...)
  tests/generate.rs                end-to-end tests
crates/easymesh-cli/
  Cargo.toml
  src/main.rs                      `generate` and `info` subcommands
```

Coordinate conventions used everywhere: `Dir::North` is −Y, `East` +X, `South` +Y, `West` −X. `Corner` order is NW, NE, SE, SW.

---

### Task 1: Workspace, licence, reference

**Files:**
- Create: `Cargo.toml`, `LICENSE`, `README.md`, `.gitignore`, `scripts/fetch-reference.sh`, `crates/easymesh-core/Cargo.toml`, `crates/easymesh-core/src/lib.rs`, `crates/easymesh-cli/Cargo.toml`, `crates/easymesh-cli/src/main.rs`

**Interfaces:**
- Produces: a workspace where `cargo test --workspace` runs; `.reference/sdk` on disk for every later task.

- [ ] **Step 1:** Write `scripts/fetch-reference.sh`: `git clone --depth 1 --filter=blob:none --sparse https://github.com/ValveSoftware/source-sdk-2013.git .reference/sdk`, then `git sparse-checkout set --no-cone '/src/game/server/nav*' '/src/public/bspfile.h' '/src/public/gamebspfile.h' '/src/public/bspflags.h' '/src/public/phyfile.h'`. Skip if `.reference/sdk` exists.
- [ ] **Step 2:** `.gitignore`: `/target`, `/.reference`, `node_modules`, `dist`. `LICENSE`: MIT text with the copyright line above. `README.md`: one paragraph on what EasyMesh is, how to run the CLI, and that the method follows Valve's published nav generator with no SDK code included.
- [ ] **Step 3:** Workspace `Cargo.toml` (`resolver = "2"`, `[workspace.package] edition = "2021", license = "MIT", version = "0.1.0"`). `easymesh-core` depends on `glam = "0.29"`, `thiserror = "2"`, `lzma-rs = "0.3"`, `bitflags = "2"`, with `[features] test-support = []`. `easymesh-cli` depends on `easymesh-core`, `clap = { version = "4", features = ["derive"] }`, `anyhow = "1"`; its `main` prints the version for now.
- [ ] **Step 4:** Run `scripts/fetch-reference.sh && cargo test --workspace`. Expected: reference present, build succeeds, 0 tests.
- [ ] **Step 5:** Commit: `git add -A && git commit -m "Set up workspace, licence and reference script"`; verify `git status` shows `.reference/` untracked-and-ignored.

---

### Task 2: Nav data model and file format

**Files:**
- Create: `crates/easymesh-core/src/nav/mod.rs`, `crates/easymesh-core/src/nav/file.rs`
- Modify: `crates/easymesh-core/src/lib.rs`

**Interfaces:**
- Produces:

```rust
pub const NAV_MAGIC: u32 = 0xFEED_FACE;
pub const NAV_VERSION: u32 = 16;
pub const NAV_SUBVERSION: u32 = 0;

#[repr(u8)] pub enum Dir { North = 0, East = 1, South = 2, West = 3 }      // + Dir::ALL, opposite(), left(), right()
#[repr(u8)] pub enum Corner { NorthWest = 0, NorthEast = 1, SouthEast = 2, SouthWest = 3 }
bitflags! { pub struct NavAttr: u32 {
    const CROUCH = 0x1; const JUMP = 0x2; const PRECISE = 0x4; const NO_JUMP = 0x8;
    const STOP = 0x10; const RUN = 0x20; const WALK = 0x40; const AVOID = 0x80;
    const TRANSIENT = 0x100; const DONT_HIDE = 0x200; const STAND = 0x400; const NO_HOSTAGES = 0x800;
    const STAIRS = 0x1000; const NO_MERGE = 0x2000; const OBSTACLE_TOP = 0x4000; const CLIFF = 0x8000;
} }

pub struct HidingSpot { pub id: u32, pub pos: Vec3, pub flags: u8 }
pub struct SpotOrder { pub spot_id: u32, pub t: u8 }
pub struct SpotEncounter { pub from_area: u32, pub from_dir: u8, pub to_area: u32, pub to_dir: u8, pub spots: Vec<SpotOrder> }

pub struct NavArea {
    pub id: u32, pub attributes: NavAttr,
    pub nw: Vec3, pub se: Vec3, pub ne_z: f32, pub sw_z: f32,
    pub connections: [Vec<u32>; 4],                 // indexed by Dir
    pub hiding_spots: Vec<HidingSpot>, pub encounters: Vec<SpotEncounter>,
    pub place: u16,                                 // 0 = unnamed
    pub ladders_up: Vec<u32>, pub ladders_down: Vec<u32>,
    pub earliest_occupy: [f32; 2], pub light: [f32; 4],
    pub visible: Vec<(u32, u8)>, pub inherit_visibility_from: u32,
}
impl NavArea { pub fn new(id: u32, nw: Vec3, se: Vec3, ne_z: f32, sw_z: f32) -> Self }   // occupy [120.0; 2], light [1.0; 4], rest empty

pub struct NavLadder {
    pub id: u32, pub width: f32, pub top: Vec3, pub bottom: Vec3, pub length: f32, pub dir: Dir,
    pub top_forward: u32, pub top_left: u32, pub top_right: u32, pub top_behind: u32, pub bottom_area: u32,   // 0 = none
}
pub struct NavMesh { pub bsp_size: u32, pub analyzed: bool, pub places: Vec<String>, pub areas: Vec<NavArea>, pub ladders: Vec<NavLadder> }

impl NavMesh { pub fn validate(&self) -> Result<(), NavError> }
pub fn write_nav(mesh: &NavMesh, out: &mut impl std::io::Write) -> std::io::Result<()>;
pub fn read_nav(bytes: &[u8]) -> Result<NavMesh, NavError>;
pub enum NavError { BadMagic, UnsupportedVersion(u32), Truncated, DuplicateAreaId(u32), DanglingArea { from: u32, to: u32 }, DanglingLadder { area: u32, ladder: u32 }, ZeroId }
```

Field order on disk follows `CNavMesh::Save`, `PlaceDirectory::Save`, `CNavArea::Save`, `HidingSpot::Save` and `CNavLadder::Save` in the reference. "Has unnamed areas" is written as `1` when any area has `place == 0`.

- [ ] **Step 1: Write the failing tests** in `nav/file.rs`:

```rust
#[test] fn empty_mesh_bytes_are_exact() {
    let mesh = NavMesh { bsp_size: 0x1234, analyzed: false, places: vec![], areas: vec![], ladders: vec![] };
    let mut out = Vec::new(); write_nav(&mesh, &mut out).unwrap();
    assert_eq!(out, [0xCE,0xFA,0xED,0xFE, 16,0,0,0, 0,0,0,0, 0x34,0x12,0,0, 0, 0,0, 0, 0,0,0,0, 0,0,0,0]);
}
#[test] fn one_bare_area_is_103_bytes() {
    let mut mesh = empty(); mesh.areas.push(NavArea::new(1, vec3(0.,0.,0.), vec3(50.,50.,0.), 0., 0.));
    let mut out = Vec::new(); write_nav(&mesh, &mut out).unwrap();
    assert_eq!(out.len(), 27 + 103);
    assert_eq!(out[19], 1);                                   // has unnamed areas
    assert_eq!(&out[20..24], &1u32.to_le_bytes());            // area count
    assert_eq!(&out[24..28], &1u32.to_le_bytes());            // area id
}
#[test] fn round_trip_preserves_everything() { /* two connected areas, one ladder, one hiding spot, one place name; read_nav(write_nav(m)) == m */ }
#[test] fn read_rejects_bad_magic_and_truncation() { /* BadMagic; Truncated for every prefix length of a valid file */ }
#[test] fn validate_rejects_dangling_connection() {
    let mut a = NavArea::new(1, Vec3::ZERO, vec3(25.,25.,0.), 0., 0.); a.connections[Dir::East as usize].push(99);
    let mesh = NavMesh { areas: vec![a], ..empty() };
    assert!(matches!(mesh.validate(), Err(NavError::DanglingArea { from: 1, to: 99 })));
}
#[test] fn validate_rejects_duplicate_and_zero_ids() { /* DuplicateAreaId(1); ZeroId */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core nav::` and confirm the tests fail to compile.
- [ ] **Step 3:** Implement the types, `write_nav`, `read_nav` and `validate`. Check the per-ladder layout against `CNavLadder::Save` (expected 60 bytes) and the hiding-spot layout against `HidingSpot::Save`.
- [ ] **Step 4:** Run `cargo test -p easymesh-core nav::`. Expected: all pass.
- [ ] **Step 5:** Commit: `Add nav mesh model and version 16 file format`.

---

### Task 3: BSP container, entities and the test map builder

**Files:**
- Create: `crates/easymesh-core/src/bsp/mod.rs`, `bsp/lumps.rs`, `bsp/entities.rs`, `bsp/builder.rs`

**Interfaces:**
- Produces:

```rust
pub enum BspError { NotBsp, UnsupportedVersion(u32), Truncated { lump: usize }, BadLumpSize { lump: usize }, Lzma { lump: usize }, BadIndex { lump: usize } }
pub struct Entity { /* ordered key/value pairs */ }
impl Entity {
    pub fn get(&self, key: &str) -> Option<&str>;          // case-insensitive key, last duplicate wins
    pub fn classname(&self) -> &str;                       // "" if absent
    pub fn vec3(&self, key: &str) -> Option<Vec3>;         // "x y z"
    pub fn brush_model(&self) -> Option<usize>;            // "model" "*3" -> Some(3)
}
pub fn parse_entities(lump: &[u8]) -> Vec<Entity>;
pub(crate) struct Lumps<'a>;                               // lump(i) -> Result<Cow<'a, [u8]>, BspError>, decompressing LZMA
pub struct Bsp { pub version: u32, pub file_size: u32, pub entities: Vec<Entity>, /* geometry added in Task 4 */ }
impl Bsp { pub fn parse(bytes: &[u8]) -> Result<Bsp, BspError> }

// builder.rs, cfg(any(test, feature = "test-support"))
pub struct MapBuilder;
impl MapBuilder {
    pub fn new() -> Self;
    pub fn solid_box(self, mins: Vec3, maxs: Vec3) -> Self;                                   // CONTENTS_SOLID
    pub fn box_with(self, mins: Vec3, maxs: Vec3, contents: u32, surface_flags: u32) -> Self;
    pub fn brush(self, planes: &[(Vec3, f32)], contents: u32) -> Self;                        // outward normal, dist
    pub fn entity(self, pairs: &[(&str, &str)]) -> Self;
    pub fn brush_entity(self, pairs: &[(&str, &str)], boxes: &[(Vec3, Vec3, u32)]) -> Self;   // assigns "model" "*N"
    pub fn displacement(self, corners: [Vec3; 4], power: u32, heights: &[f32]) -> Self;       // Task 4 fills in
    pub fn compress_lumps(self, yes: bool) -> Self;
    pub fn build(self) -> Vec<u8>;                                                            // BSP version 20
}
```

Accepted: ident `VBSP`, versions 19, 20, 21. `file_size` is `bytes.len()`. A lump is LZMA-compressed when it starts with `LZMA` followed by `u32 actual_size`, `u32 lzma_size`, 5 property bytes. `MapBuilder` writes each model as one leaf holding all of its brushes with `headnode = -(leaf + 1)`, which is the smallest tree Task 4's walk can read.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn rejects_non_bsp() { assert!(matches!(Bsp::parse(b"not a map"), Err(BspError::NotBsp))); }
#[test] fn rejects_unknown_version() { let mut b = MapBuilder::new().build(); b[4] = 42; assert!(matches!(Bsp::parse(&b), Err(BspError::UnsupportedVersion(42)))); }
#[test] fn every_truncation_is_an_error_not_a_panic() {
    let b = MapBuilder::new().solid_box(vec3(-64.,-64.,-16.), vec3(64.,64.,0.)).entity(&[("classname","info_player_start"),("origin","0 0 1")]).build();
    for n in 0..b.len() { let _ = Bsp::parse(&b[..n]); }           // must not panic
    assert!(Bsp::parse(&b[..b.len() / 2]).is_err());
}
#[test] fn lump_offset_past_end_is_truncated() { /* patch lump 0 offset to 0x7fff_ffff -> Err(Truncated { lump: 0 }) */ }
#[test] fn reads_entities() {
    let b = MapBuilder::new().entity(&[("classname","info_player_start"),("origin","8 -16 1")]).build();
    let bsp = Bsp::parse(&b).unwrap();
    let e = bsp.entities.iter().find(|e| e.classname() == "info_player_start").unwrap();
    assert_eq!(e.vec3("origin"), Some(vec3(8., -16., 1.)));
    assert_eq!(bsp.file_size as usize, b.len());
}
#[test] fn compressed_lumps_parse_the_same() { /* same map with compress_lumps(true): entities equal */ }
#[test] fn entity_lump_oddities() {
    let ents = parse_entities(b"{\n\"classname\" \"a{b}\"\n\"k\" \"1\"\n\"K\" \"2\"\n}\n{\n\"classname\" \"\xff\xfe\"\n}");   // no trailing NUL
    assert_eq!(ents.len(), 2);
    assert_eq!(ents[0].classname(), "a{b}");
    assert_eq!(ents[0].get("k"), Some("2"));
}
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core bsp::`; confirm failure.
- [ ] **Step 3:** Implement `lumps.rs` (header, 64 lump entries, bounds-checked slices, LZMA via `lzma_rs::lzma_decompress` with a rebuilt 13-byte header), `entities.rs` (lossy UTF-8, quoted tokens, brace tracking only outside quotes) and the parts of `MapBuilder` these tests use. Record sizes and lump numbers come from `bspfile.h`.
- [ ] **Step 4:** Run `cargo test -p easymesh-core bsp::`. Expected: all pass.
- [ ] **Step 5:** Commit: `Read BSP containers and entities, add test map builder`.

---

### Task 4: BSP geometry

**Files:**
- Create: `crates/easymesh-core/src/bsp/geometry.rs`
- Modify: `bsp/mod.rs`, `bsp/builder.rs`

**Interfaces:**
- Consumes: `Lumps`, `MapBuilder` from Task 3.
- Produces, as new `Bsp` fields:

```rust
pub struct BspPlane { pub normal: Vec3, pub dist: f32 }
pub struct BspBrushSide { pub plane: u32, pub surface_flags: u32, pub bevel: bool }
pub struct BspBrush { pub sides: std::ops::Range<usize>, pub contents: u32 }
pub struct BspModel { pub mins: Vec3, pub maxs: Vec3, pub origin: Vec3, pub brushes: Vec<u32> }   // brushes found by walking the model's node tree, sorted, deduplicated
pub struct BspDisplacement { pub power: u32, pub contents: u32, pub surface_flags: u32, pub no_hull_collision: bool, pub verts: Vec<Vec3> }   // (2^power + 1)^2 world positions, row-major from the start corner
pub planes: Vec<BspPlane>, pub brush_sides: Vec<BspBrushSide>, pub brushes: Vec<BspBrush>, pub models: Vec<BspModel>, pub displacements: Vec<BspDisplacement>
```

`surface_flags` comes from the side's texinfo. Displacement vertices are built the way the engine does: the base face's four corners ordered so the first is nearest `startPosition`, bilinear interpolation across the face, plus `vec * dist` from the disp-vert lump. `no_hull_collision` is read from the displacement flags as `bspfile.h` documents them. Every index read from the file is bounds-checked (`BspError::BadIndex`).

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn box_becomes_six_sided_brush_in_model_zero() {
    let bsp = Bsp::parse(&MapBuilder::new().solid_box(vec3(-64.,-64.,-16.), vec3(64.,64.,0.)).build()).unwrap();
    assert_eq!(bsp.brushes.len(), 1);
    assert_eq!(bsp.brushes[0].sides.len(), 6);
    assert_eq!(bsp.brushes[0].contents, CONTENTS_SOLID);
    assert_eq!(bsp.models[0].brushes, vec![0]);
    let top = bsp.brush_sides[bsp.brushes[0].sides.clone()].iter().map(|s| &bsp.planes[s.plane as usize]).find(|p| p.normal.z > 0.9).unwrap();
    assert_eq!(top.dist, 0.0);
}
#[test] fn brush_entity_gets_its_own_model() { /* brush_entity func_door with one box: models.len() == 2, models[1].brushes == [1], entity.brush_model() == Some(1) */ }
#[test] fn surface_flags_reach_the_sides() { /* box_with(.., CONTENTS_SOLID, SURF_SKY): every side has SURF_SKY */ }
#[test] fn flat_displacement_has_expected_grid() {
    let b = MapBuilder::new().displacement([vec3(0.,0.,0.), vec3(0.,128.,0.), vec3(128.,128.,0.), vec3(128.,0.,0.)], 2, &[0.0; 25]).build();
    let d = &Bsp::parse(&b).unwrap().displacements[0];
    assert_eq!(d.verts.len(), 25);
    assert!(d.verts.iter().all(|v| v.z == 0.0 && (v.x / 32.0).fract() == 0.0 && (v.y / 32.0).fract() == 0.0));
}
#[test] fn raised_displacement_vertex() { /* heights[12] = 40.0 -> the centre vertex (64,64) has z == 40.0 */ }
#[test] fn out_of_range_plane_index_is_bad_index() { /* patch a brushside plane number to 0xffff -> Err(BadIndex { .. }) */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core bsp::geometry`; confirm failure.
- [ ] **Step 3:** Implement the readers and extend `MapBuilder` (planes, texinfo, brushes, brush sides, nodes, leafs, leaf brushes, models, faces, edges, surfedges, vertexes, dispinfo, dispverts). Add the content and surface flag constants used here to `collision/mod.rs` now (see Task 5's list) so both layers share them.
- [ ] **Step 4:** Run `cargo test -p easymesh-core bsp::`. Expected: all pass.
- [ ] **Step 5:** Commit: `Read brushes, models and displacements from BSP`.

---

### Task 5: Box sweeps against brushes

**Files:**
- Create: `crates/easymesh-core/src/collision/brush.rs`
- Modify: `crates/easymesh-core/src/collision/mod.rs` (Task 4 created it with the constants)

**Interfaces:**
- Produces:

```rust
pub const CONTENTS_SOLID: u32 = 0x1; pub const CONTENTS_WINDOW: u32 = 0x2; pub const CONTENTS_GRATE: u32 = 0x8;
pub const CONTENTS_MOVEABLE: u32 = 0x4000; pub const CONTENTS_PLAYERCLIP: u32 = 0x1_0000; pub const CONTENTS_MONSTERCLIP: u32 = 0x2_0000;
pub const CONTENTS_MONSTER: u32 = 0x200_0000; pub const CONTENTS_LADDER: u32 = 0x2000_0000;
// masks as defined in the reference's bspflags.h
pub const MASK_NPCSOLID_BRUSHONLY: u32 = CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_WINDOW | CONTENTS_MONSTERCLIP | CONTENTS_GRATE;
pub const MASK_NPCSOLID: u32 = MASK_NPCSOLID_BRUSHONLY | CONTENTS_MONSTER;
pub const MASK_PLAYERSOLID_BRUSHONLY: u32 = CONTENTS_SOLID | CONTENTS_MOVEABLE | CONTENTS_WINDOW | CONTENTS_PLAYERCLIP | CONTENTS_GRATE;
pub const MASK_PLAYERSOLID: u32 = MASK_PLAYERSOLID_BRUSHONLY | CONTENTS_MONSTER;
pub const SURF_SKY2D: u32 = 0x2; pub const SURF_SKY: u32 = 0x4;
pub const DIST_EPSILON: f32 = 0.03125;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace { pub fraction: f32, pub endpos: Vec3, pub normal: Vec3, pub start_solid: bool, pub all_solid: bool,
                   pub contents: u32, pub surface_flags: u32, pub on_displacement: bool, pub entity: Option<u32> }
impl Trace { pub fn miss(end: Vec3) -> Trace }                 // fraction 1.0, endpos = end

pub struct BrushSide { pub normal: Vec3, pub dist: f32, pub surface_flags: u32, pub bevel: bool }
pub struct Brush { pub sides: Vec<BrushSide>, pub contents: u32, pub mins: Vec3, pub maxs: Vec3 }
impl Brush {
    pub fn from_box(mins: Vec3, maxs: Vec3, contents: u32) -> Brush;
    pub fn from_planes(planes: &[(Vec3, f32)], contents: u32) -> Brush;      // computes bounds, adds axial bevels if missing
    pub(crate) fn sweep(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, trace: &mut Trace);   // keeps the earlier hit
}
```

The sweep is the standard box-versus-convex-brush clip: for each side, push the plane out by the box's support extent, track latest entry and earliest exit, back the entry off by `DIST_EPSILON`, and set `start_solid` / `all_solid` when the start (and end) lie inside every plane. `endpos = start + (end - start) * fraction`. A zero-length sweep is a position test.

- [ ] **Step 1: Write the failing tests** (thin hull `mins = (-0.45,-0.45,0)`, `maxs = (0.45,0.45,55)`):

```rust
fn floor() -> Brush { Brush::from_box(vec3(-64.,-64.,-16.), vec3(64.,64.,0.), CONTENTS_SOLID) }
#[test] fn drop_onto_floor_stops_just_above_it() {
    let mut t = Trace::miss(vec3(0.,0.,-100.)); floor().sweep(vec3(0.,0.,50.), vec3(0.,0.,-100.), MINS, MAXS, &mut t);
    assert!(!t.start_solid); assert_eq!(t.normal, Vec3::Z);
    assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3, "{}", t.endpos.z);
}
#[test] fn sweep_that_misses_is_untouched() { /* start (200,0,50) straight down: fraction == 1.0 */ }
#[test] fn start_inside_is_start_solid_and_all_solid() { /* (0,0,-8) -> (0,0,-9): start_solid && all_solid, fraction == 0.0 */ }
#[test] fn start_inside_ending_outside_is_start_solid_only() { /* (0,0,-8) -> (0,0,200): start_solid && !all_solid */ }
#[test] fn box_half_width_counts() {
    // wall face at x = 100; a 32-wide box must stop with its centre near 84
    let wall = Brush::from_box(vec3(100.,-64.,0.), vec3(116.,64.,128.), CONTENTS_SOLID);
    let mut t = Trace::miss(vec3(200.,0.,1.)); wall.sweep(vec3(0.,0.,1.), vec3(200.,0.,1.), vec3(-16.,-16.,0.), vec3(16.,16.,72.), &mut t);
    assert!((t.endpos.x - (84.0 - DIST_EPSILON)).abs() < 1e-2); assert_eq!(t.normal, -Vec3::X);
}
#[test] fn ramp_reports_its_slope() {
    let n = vec3(0., -0.5, 0.866_025_4);                                 // 30 degrees
    let ramp = Brush::from_planes(&[(n, 0.0), (-Vec3::Z, 64.0), (Vec3::X, 64.0), (-Vec3::X, 64.0), (Vec3::Y, 128.0), (-Vec3::Y, 0.0)], CONTENTS_SOLID);
    let mut t = Trace::miss(vec3(0.,64.,-64.)); ramp.sweep(vec3(0.,64.,200.), vec3(0.,64.,-64.), MINS, MAXS, &mut t);
    assert!((t.normal.z - 0.866_025_4).abs() < 1e-4);
}
#[test] fn bevels_stop_a_box_snagging_on_a_diagonal_corner() { /* 45-degree prism without axial sides in the input: a box sliding past its corner one unit clear is not hit */ }
#[test] fn zero_length_sweep_is_a_position_test() { /* inside: start_solid; one unit above the floor: fraction == 1.0 */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core collision::brush`; confirm failure.
- [ ] **Step 3:** Implement `Trace`, the constants, `Brush` and `sweep`.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Add box sweeps against brushes`.

---

### Task 6: Displacement collision

**Files:**
- Create: `crates/easymesh-core/src/collision/disp.rs`

**Interfaces:**
- Consumes: `BspDisplacement` (Task 4), `Trace`, `DIST_EPSILON` (Task 5).
- Produces:

```rust
pub struct DispMesh { pub contents: u32, pub surface_flags: u32, pub mins: Vec3, pub maxs: Vec3, /* triangles */ }
impl DispMesh {
    pub fn from_bsp(d: &BspDisplacement) -> Option<DispMesh>;      // None when no_hull_collision
    pub(crate) fn triangles(&self) -> &[[Vec3; 3]];
}
pub(crate) fn sweep_box_triangle(tri: &[Vec3; 3], start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, trace: &mut Trace) -> bool;   // true if it became the nearest hit
```

Triangles are two per grid cell with the diagonal alternating by cell parity as the engine does, wound so normals face the displacement's up side. The sweep is a separating-axis swept test (triangle normal, three box axes, nine edge cross products), backed off by `DIST_EPSILON`; a hit sets `on_displacement = true` and `normal` to the separating axis of first contact. Displacements are one-sided for start-solid purposes: a box that starts below the surface is not `start_solid`.

- [ ] **Step 1: Write the failing tests:**

```rust
fn flat() -> DispMesh { /* 128x128 at z = 0, power 2, via MapBuilder + Bsp::parse */ }
#[test] fn mesh_has_two_triangles_per_cell() { assert_eq!(flat().triangles().len(), 32); }
#[test] fn drop_onto_flat_displacement() {
    let m = flat(); let mut t = Trace::miss(vec3(40.,40.,-50.));
    for tri in m.triangles() { sweep_box_triangle(tri, vec3(40.,40.,50.), vec3(40.,40.,-50.), MINS, MAXS, &mut t); }
    assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3); assert!(t.normal.z > 0.999); assert!(t.on_displacement);
}
#[test] fn hill_slope_is_reported() { /* centre vertex raised 32 over 32 units: landing on a flank gives normal.z within 1e-3 of 0.7071 */ }
#[test] fn sideways_sweep_hits_a_hill() { /* horizontal sweep at z = 10 into a 40-high hill stops before the centre, normal.z > 0 */ }
#[test] fn sweep_past_the_edge_misses() { /* (200,200) straight down: fraction == 1.0 */ }
#[test] fn no_hull_collision_displacement_is_skipped() { /* from_bsp returns None */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core collision::disp`; confirm failure.
- [ ] **Step 3:** Implement `DispMesh` and `sweep_box_triangle`.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Add displacement collision`.

---

### Task 7: The collision world

**Files:**
- Create: `crates/easymesh-core/src/collision/index.rs`, `collision/entities.rs`
- Modify: `collision/mod.rs`

**Interfaces:**
- Consumes: `Bsp` (Tasks 3, 4), `Brush` (5), `DispMesh` (6).
- Produces:

```rust
#[derive(Clone, Copy, PartialEq, Eq)] pub enum WalkClass { PropDoor, FuncDoor, Breakable, ToggleBrush }
pub const WALK_THRU_PROP_DOORS: u8 = 0x01; pub const WALK_THRU_FUNC_DOORS: u8 = 0x02;
pub const WALK_THRU_BREAKABLES: u8 = 0x04; pub const WALK_THRU_TOGGLE_BRUSHES: u8 = 0x08; pub const WALK_THRU_EVERYTHING: u8 = 0x0f;
#[derive(Clone, Copy)] pub enum TraceFilter { None, WalkThru(u8) }            // WalkThru(flags) skips entities whose WalkClass is in flags

pub struct SolidOptions { pub brush_entities: bool }                          // default true
pub struct World { /* brushes, displacement meshes, entity table, index */ }
impl World {
    pub fn from_bsp(bsp: &Bsp, opts: &SolidOptions) -> World;
    pub fn trace_hull(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32, filter: TraceFilter) -> Trace;
    pub fn trace_line(&self, start: Vec3, end: Vec3, mask: u32, filter: TraceFilter) -> Trace;
    pub fn brushes_with_contents(&self, contents: u32) -> impl Iterator<Item = &Brush>;        // world model only; used for ladders
    pub fn bounds(&self) -> (Vec3, Vec3);
}
pub(crate) fn classify(entity: &Entity) -> EntitySolidity;                    // enum { NotSolid, Solid, WalkThru(WalkClass) }
```

A brush or mesh is tested only when `contents & mask != 0`. `Trace.entity` is `Some(index into bsp.entities)` for a brush-entity hit. Brush-entity brushes are translated by the entity's `origin`; rotation (`angles`) is ignored and such entities are treated at their compiled position.

`classify` rules, first match wins:
- no brush model → `NotSolid`
- class starts with `trigger_`, or is one of `func_illusionary`, `func_areaportal`, `func_areaportalwindow`, `func_occluder`, `func_clip_vphysics`, `func_precipitation`, `func_dustmotes`, `func_dustcloud`, `func_smokevolume`, `func_viscluster`, `func_buyzone`, `func_bomb_target`, `func_hostage_rescue`, `func_nav_blocker`, `func_nav_avoid`, `func_nav_prefer`, `func_nav_prerequisite`, `func_water_analog`, `func_ladder`, `env_embers`, `func_fish_pool`, `func_proprespawnzone`, `func_regenerate`, `func_nobuild`, `func_respawnroom`, `func_respawnroomvisualizer` → `NotSolid`
- `func_door`, `func_door_rotating`, `func_movelinear`, `func_tracktrain`, `func_tanktrain`, `func_rotating`, `func_platrot`, `func_plat`, `func_train`, `momentary_door` → `WalkThru(FuncDoor)`
- `prop_door_rotating` → `WalkThru(PropDoor)`
- `func_breakable`, `func_breakable_surf`, `func_physbox`, `func_physbox_multiplayer`, `func_pushable` → `WalkThru(Breakable)`
- `func_brush` with `Solidity` = `1` → `NotSolid`; with `Solidity` = `0` (toggle) → `WalkThru(ToggleBrush)`; otherwise `Solid`
- anything else → `Solid`

Compare the door, breakable and toggle rules against `IsEntityWalkable` in `nav.h` and follow it where it is stricter.

The index is a static BVH built once (median split on the longest axis, leaves of up to 8 primitives, primitives stored in input order so traversal results are deterministic). A sweep queries with the box swept from start to end, expanded by `DIST_EPSILON`. When two hits have equal fraction the lower primitive index wins.

- [ ] **Step 1: Write the failing tests:**

```rust
fn room() -> World { /* floor box, four walls with inner faces at +-200, 256 high, via MapBuilder + Bsp::parse + World::from_bsp */ }
#[test] fn hull_drop_lands_on_floor() { let t = room().trace_hull(vec3(0.,0.,50.), vec3(0.,0.,-350.), MINS, MAXS, MASK_NPCSOLID_BRUSHONLY, TraceFilter::WalkThru(WALK_THRU_EVERYTHING)); assert!((t.endpos.z - DIST_EPSILON).abs() < 1e-3); }
#[test] fn nearest_of_several_hits_wins() { /* two boxes in line: the sweep stops at the first */ }
#[test] fn line_trace_hits_wall() { let t = room().trace_line(vec3(0.,0.,10.), vec3(400.,0.,10.), MASK_NPCSOLID_BRUSHONLY, TraceFilter::None); assert!((t.endpos.x - 200.0).abs() < 0.1); }
#[test] fn playerclip_is_ignored_by_npc_mask_and_monsterclip_blocks() { /* box_with(.., CONTENTS_PLAYERCLIP, 0): fraction == 1.0; CONTENTS_MONSTERCLIP: fraction < 1.0 */ }
#[test] fn door_blocks_unfiltered_and_passes_walk_thru() {
    /* brush_entity func_door across the room */
    assert!(w.trace_hull(a, b, MINS, MAXS, MASK_NPCSOLID_BRUSHONLY, TraceFilter::None).fraction < 1.0);
    assert_eq!(w.trace_hull(a, b, MINS, MAXS, MASK_NPCSOLID_BRUSHONLY, TraceFilter::WalkThru(WALK_THRU_EVERYTHING)).fraction, 1.0);
}
#[test] fn func_wall_always_blocks_and_reports_its_entity() { /* fraction < 1.0 with WalkThru(EVERYTHING); t.entity == Some(index) */ }
#[test] fn trigger_never_blocks() { /* trigger_multiple: fraction == 1.0 with TraceFilter::None */ }
#[test] fn brush_entity_origin_moves_it() { /* func_wall with "origin" "0 0 100": a sweep at z = 10 passes, at z = 110 hits */ }
#[test] fn brush_entities_off_ignores_them() { /* SolidOptions { brush_entities: false }: func_wall does not block */ }
#[test] fn bvh_agrees_with_brute_force() { /* 200 pseudo-random boxes (fixed-seed LCG), 500 random sweeps: World result == linear scan result, exactly */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core collision::`; confirm the new tests fail.
- [ ] **Step 3:** Implement `classify`, the BVH, `World::from_bsp`, `trace_hull`, `trace_line` (a hull trace with zero extents), `brushes_with_contents`, `bounds`.
- [ ] **Step 4:** Run `cargo test -p easymesh-core collision::`. Expected: all pass.
- [ ] **Step 5:** Commit: `Add collision world with spatial index and entity rules`.

---

### Task 8: Options, nodes and seeds

**Files:**
- Create: `crates/easymesh-core/src/gen/mod.rs`, `gen/options.rs`, `gen/node.rs`, `gen/seed.rs`

**Interfaces:**
- Consumes: `World`, `Entity`, `Dir`, `Corner`, `NavAttr`.
- Produces:

```rust
pub const GENERATION_STEP_SIZE: f32 = 25.0;
pub struct HullOptions { pub half_width: f32 /*16*/, pub height: f32 /*71*/, pub half_height: f32 /*35.5*/, pub crouch_height: f32 /*55*/,
                         pub step_height: f32 /*18*/, pub jump_height: f32 /*41.8*/, pub jump_crouch_height: f32 /*64*/,
                         pub death_drop: f32 /*400*/, pub climb_up_height: f32 /*200*/, pub cliff_height: f32 /*300*/ }
pub struct GenOptions { pub hull: HullOptions, pub slope_limit: f32 /*0.7*/, pub slope_tolerance: f32 /*0.1*/, pub area_max_size: i32 /*50*/,
                        pub fence_tops: bool /*true*/, pub fixup_jump_areas: bool /*true*/, pub jump_connections: bool /*true*/,
                        pub coplanar_slope_limit: f32 /*0.99*/, pub coplanar_slope_limit_displacement: f32 /*0.7*/,
                        pub displacement_test: i32 /*10000*/, pub split_place_on_ground: bool /*false*/,
                        pub spawn_fallback: bool /*true*/ }
impl Default for GenOptions

pub struct NodeId(pub u32);                                   // index into NodeStore, creation order
pub struct Node { pub pos: Vec3, pub normal: Vec3, pub to: [Option<NodeId>; 4], pub obstacle_height: [f32; 4], pub obstacle_start: [f32; 4], pub obstacle_end: [f32; 4],
                  pub visited: u8, pub parent: Option<NodeId>, pub covered: bool, pub area: Option<u32>, pub attributes: NavAttr,
                  pub crouch: [bool; 4], pub blocked: [bool; 4], pub ground_height_above: [f32; 4], pub on_displacement: bool }
pub struct NodeStore;
impl NodeStore {
    pub fn add(&mut self, pos: Vec3, normal: Vec3, parent: Option<NodeId>, on_displacement: bool) -> NodeId;
    pub fn find(&self, pos: Vec3) -> Option<NodeId>;          // same snapped XY cell, |dz| < 0.45 * 25, newest first
    pub fn get(&self, id: NodeId) -> &Node;  pub fn get_mut(&mut self, id: NodeId) -> &mut Node;
    pub fn len(&self) -> usize;
    pub fn iter_newest_first(&self) -> impl Iterator<Item = NodeId>;      // the reference's list order
}
pub fn snap_to_grid(v: f32) -> f32;                           // as CNavMesh::SnapToGrid with the default grid
pub struct Seed { pub pos: Vec3, pub normal: Vec3 }
pub struct SeedChoice { pub seeds: Vec<Seed>, pub class: String, pub fallback: bool }
pub fn find_seeds(world: &World, entities: &[Entity], opts: &GenOptions) -> SeedChoice;
pub(crate) fn find_ground_for_node(world: &World, opts: &GenOptions, pos: Vec3) -> Option<(Vec3, Vec3)>;   // CNavMesh::FindGroundForNode
```

`find_seeds` uses the first `info_player_start` only (as `AddWalkableSeeds`). If the map has none and `spawn_fallback` is true, it takes the first entity of the first class present in this order: `info_player_deathmatch`, `info_player_terrorist`, `info_player_counterterrorist`, `info_player_combine`, `info_player_rebel`, `gmod_player_start`, `info_player_teamspawn`, `info_player_allies`, `info_player_axis`, `info_player_human`, `info_player_zombie`, `info_player_undead`, `info_survivor_position`, `info_player_coop`, and sets `fallback = true`. A seed whose ground search fails is dropped, so `seeds` may be empty.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn defaults_are_gmods() { let o = GenOptions::default(); assert_eq!((o.slope_limit, o.area_max_size, o.hull.death_drop, o.hull.jump_crouch_height, o.hull.climb_up_height), (0.7, 50, 400.0, 64.0, 200.0)); }
#[test] fn find_matches_within_z_tolerance_only() {
    let mut s = NodeStore::default(); let a = s.add(vec3(25.,50.,0.), Vec3::Z, None, false);
    assert_eq!(s.find(vec3(25.,50.,11.0)), Some(a)); assert_eq!(s.find(vec3(25.,50.,11.3)), None); assert_eq!(s.find(vec3(50.,50.,0.)), None);
}
#[test] fn stacked_nodes_at_one_xy_are_both_found() { /* z = 0 and z = 128 */ }
#[test] fn iteration_is_newest_first() { /* add a, b, c -> [c, b, a] */ }
#[test] fn seed_is_first_player_start_snapped_and_grounded() {
    /* room(); info_player_start at "30 -40 1" then another at "100 100 1" */
    assert_eq!(c.seeds.len(), 1); assert_eq!((c.seeds[0].pos.x, c.seeds[0].pos.y), (25.0, -50.0)); assert!(c.seeds[0].pos.z.abs() < 0.1); assert!(!c.fallback);
}
#[test] fn falls_back_to_other_spawn_classes() { /* only info_player_terrorist: class == "info_player_terrorist", fallback == true */ }
#[test] fn fallback_can_be_turned_off() { /* spawn_fallback false: seeds.is_empty() */ }
#[test] fn seed_over_the_void_is_dropped() { /* info_player_start at "5000 5000 0": seeds.is_empty() */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::`; confirm failure.
- [ ] **Step 3:** Implement. Check `snap_to_grid`'s rounding against `CNavMesh::SnapToGrid` and the seed rounding against `AddWalkableSeed`; fix the snapped-position assertion if the reference rounds differently.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Add generator options, node store and seed selection`.

---

### Task 9: Sampling walkable space

**Files:**
- Create: `crates/easymesh-core/src/gen/sample.rs`, `crates/easymesh-core/tests/common/mod.rs`

**Interfaces:**
- Consumes: Task 8, `World::trace_hull`.
- Produces:

```rust
pub struct Sampler<'a>;
impl<'a> Sampler<'a> {
    pub fn new(world: &'a World, opts: &'a GenOptions, seeds: Vec<Seed>, ladder_ends: Vec<(Vec3, Dir)>) -> Self;
    pub fn step(&mut self) -> bool;                        // CNavMesh::SampleStep; false when sampling is finished
    pub fn nodes(&self) -> &NodeStore;
    pub fn into_nodes(self) -> NodeStore;
}
// tests/common/mod.rs: each returns MapBuilder so tests can add to it
pub fn flat_room() -> MapBuilder;      // floor top at z = 0, wall inner faces at x, y = +-200, walls 256 high, info_player_start at "0 0 1"
pub fn two_levels(step: f32) -> MapBuilder;   // flat_room plus a platform for x >= 0 whose top is at z = step
pub fn ramp_room(normal_z: f32) -> MapBuilder; // flat_room plus a ramp rising toward +Y with that surface normal z
pub fn low_ceiling(height: f32) -> MapBuilder; // flat_room plus a ceiling slab over x >= 0 with its underside at z = height
```

Port `SampleStep`, `AddNode`, `TraceAdjacentNode`, `StayOnFloor`, `IsNodeOverlapped` (the trace part; there are no pre-existing areas), `CheckCliff`, `CNavNode::CheckCrouch` and `TestForCrouchArea`, and the seed and ladder-end queue (`GetNextWalkableSeedNode`, `LadderEndSearch`). The trace hull is the reference's thin one: mins `(-0.45, -0.45, 0)`, maxs `(0.45, 0.45, crouch_height)`. All traces use `MASK_NPCSOLID_BRUSHONLY` and `TraceFilter::WalkThru(WALK_THRU_EVERYTHING)` except where the reference passes no filter. Skip the incremental and simplify branches.

- [ ] **Step 1: Write the failing tests** in `gen/sample.rs` (helper `sample(map: MapBuilder) -> NodeStore` runs `step` to completion):

```rust
#[test] fn flat_room_fills_the_grid_short_of_the_walls() {
    let n = sample(flat_room());
    assert_eq!(n.len(), 225);                                           // x, y in -175..=175 step 25
    assert!(n.iter_newest_first().all(|i| { let p = n.get(i).pos; p.x.abs() <= 175.0 && p.y.abs() <= 175.0 && p.x % 25.0 == 0.0 && p.y % 25.0 == 0.0 && p.z.abs() < 0.1 }));
}
#[test] fn interior_nodes_are_linked_both_ways() { /* node at (0,0): all four `to` are Some and each neighbour links back */ }
#[test] fn first_node_is_the_seed_and_order_is_depth_first_north() { /* creation order: (0,0), (0,-25), (0,-50), ... */ }
#[test] fn step_of_18_is_walked_up() { let n = sample(two_levels(18.0)); assert!(n.iter_newest_first().any(|i| (n.get(i).pos.z - 18.0).abs() < 0.1)); }
#[test] fn ledge_of_100_is_reached_by_climbing() { /* two_levels(100.0): nodes exist near z = 100 (climb-up height is 200) */ }
#[test] fn ledge_of_250_is_not_reached() { /* two_levels(250.0): no node above z = 1 */ }
#[test] fn gentle_ramp_is_sampled_and_steep_ramp_is_not() { /* ramp_room(0.866): some node has z > 20; ramp_room(0.6): none does */ }
#[test] fn ceiling_at_60_marks_crouch_nodes() { /* low_ceiling(60.0): nodes with x >= 25 have NavAttr::CROUCH, nodes with x <= -25 do not */ }
#[test] fn ceiling_at_40_blocks_sampling() { /* low_ceiling(40.0): no node with x >= 25 */ }
#[test] fn sky_surface_is_not_walked() { /* floor extension for x > 200 through a wall gap, textured SURF_SKY: no node with x > 200 */ }
#[test] fn door_is_walked_through_and_func_wall_is_not() { /* a func_door plugging the only gap: nodes beyond it; same with func_wall: none */ }
#[test] fn sampling_a_displacement_marks_nodes() { /* flat displacement beside the floor: nodes on it have on_displacement */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::sample`; confirm failure.
- [ ] **Step 3:** Implement `Sampler` and the four shared maps.
- [ ] **Step 4:** Run the tests. Expected: all pass. For any count that differs, trace the case through the reference by hand before changing either side.
- [ ] **Step 5:** Commit: `Sample walkable space in the reference's order`.

---

### Task 10: In-progress areas and their geometry

**Files:**
- Create: `crates/easymesh-core/src/gen/area.rs`

**Interfaces:**
- Consumes: `NavAttr`, `Dir`, `Corner`, `NodeId`, `World`.
- Produces:

```rust
pub struct Area { pub id: u32, pub attributes: NavAttr, pub nw: Vec3, pub se: Vec3, pub ne_z: f32, pub sw_z: f32,
                  pub connect: [Vec<u32>; 4], pub incoming: [Vec<u32>; 4], pub ladders_up: Vec<u32>, pub ladders_down: Vec<u32>,
                  pub corner_nodes: [Option<NodeId>; 4] }
impl Area {
    pub fn corner(&self, c: Corner) -> Vec3;  pub fn center(&self) -> Vec3;
    pub fn size_x(&self) -> f32;  pub fn size_y(&self) -> f32;
    pub fn get_z(&self, x: f32, y: f32) -> f32;                       // CNavArea::GetZ
    pub fn contains_xy(&self, x: f32, y: f32) -> bool;                // IsOverlapping(pos, 0)
    pub fn overlaps_xy(&self, other: &Area) -> bool;                  // IsOverlapping(area)
    pub fn is_coplanar(&self, other: &Area, opts: &GenOptions) -> bool;
    pub fn is_flat(&self, opts: &GenOptions) -> bool;
}
pub struct AreaStore;                                                 // areas in creation order (the reference's TheNavAreas), next id starts at 1
impl AreaStore {
    pub fn create(&mut self, nw: Vec3, ne: Vec3, se: Vec3, sw: Vec3) -> u32;
    pub fn get(&self, id: u32) -> &Area;  pub fn get_mut(&mut self, id: u32) -> &mut Area;
    pub fn remove(&mut self, id: u32);                                // also drops every connection to and from it
    pub fn ids(&self) -> Vec<u32>;                                    // current order
    pub fn connect(&mut self, from: u32, to: u32, dir: Dir);          // CNavArea::ConnectTo, no duplicates, keeps `incoming` in step
    pub fn disconnect(&mut self, from: u32, to: u32);
    pub fn is_connected(&self, from: u32, to: u32, dir: Option<Dir>) -> bool;
    pub fn rebuild_grid(&mut self);                                   // CNavMesh::AllocateGrid + AddNavArea, 300-unit cells
    pub fn area_at(&self, pos: Vec3, beneath_limit: f32) -> Option<u32>;                     // CNavMesh::GetNavArea
    pub fn nearest_area(&self, world: &World, pos: Vec3, max_dist: f32) -> Option<u32>;      // CNavMesh::GetNearestNavArea, no LOS options
    pub fn split(&mut self, id: u32, split_along_x: bool, edge: f32, world: &World, opts: &GenOptions) -> Option<(u32, u32)>;   // CNavArea::SplitEdit
    pub fn merge(&mut self, keep: u32, absorb: u32) -> bool;          // CNavArea::MergeEdit
    pub fn compute_portal(&self, from: u32, to: u32, dir: Dir) -> (Vec3, f32);               // CNavArea::ComputePortal
    pub fn closest_point_on(&self, id: u32, pos: Vec3) -> Vec3;       // GetClosestPointOnArea
    pub fn into_nav_areas(self) -> Vec<NavArea>;
}
```

Removal keeps the relative order of the remaining areas. `split` gives the first half the original ID's position in the order and appends the second, as the reference does; check `SplitEdit` for which half keeps the ID.

- [ ] **Step 1: Write the failing tests:**

```rust
fn sq(s: &mut AreaStore, x0: f32, y0: f32, x1: f32, y1: f32, z: f32) -> u32 { s.create(vec3(x0,y0,z), vec3(x1,y0,z), vec3(x1,y1,z), vec3(x0,y1,z)) }
#[test] fn ids_start_at_one_and_count_up() { /* 1, 2, 3 */ }
#[test] fn get_z_interpolates_a_sloped_area() { /* nw z 0, ne z 0, se z 50, sw z 50 over 100x100: get_z(50., 25.) == 12.5 */ }
#[test] fn connect_is_one_way_and_idempotent() { /* connect(a,b,East) twice: one entry; !is_connected(b,a,None); b.incoming[East] == [a] */ }
#[test] fn remove_drops_connections_both_ways() { /* a<->b, remove b: a.connect all empty, ids == [a] */ }
#[test] fn area_at_picks_the_area_under_the_point() { /* stacked areas at z 0 and z 128: area_at((10,10,140), 120.) is the upper, area_at((10,10,20), 120.) the lower */ }
#[test] fn split_then_merge_restores_the_extent() {
    /* 100x100 area split along x at 50 -> two 50x100 areas connected both ways; merge -> one area with the original corners */
}
#[test] fn split_reassigns_neighbour_connections() { /* a neighbour east of the full edge ends up connected to both halves when split along the other axis, to one half otherwise */ }
#[test] fn portal_between_offset_neighbours() { /* a = (0,0)-(100,100), b = (100,50)-(200,150): portal centre (100, 75), half width 25 */ }
#[test] fn coplanar_needs_matching_slope() { /* two flat areas: true; flat next to a 45-degree one: false */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::area`; confirm failure.
- [ ] **Step 3:** Implement, porting each method named in the comments.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Add in-progress area store with split, merge and lookups`.

---

### Task 11: Areas from nodes

**Files:**
- Create: `crates/easymesh-core/src/gen/build.rs`

**Interfaces:**
- Consumes: `NodeStore` (8, 9), `AreaStore` (10), `World`, `GenOptions`.
- Produces:

```rust
pub fn build_areas(nodes: &mut NodeStore, areas: &mut AreaStore, world: &World, opts: &GenOptions);
```

Port the loop at the top of `CreateNavAreasFromNodes` (shrinking try-size from `area_max_size`, nodes visited newest first), `TestArea`, `CheckObstacles`, `BuildArea`, `TestForValidCrouchArea`, `TestForValidJumpArea`, `IsHeightDifferenceValid`, `CNavNode::IsClosedCell`. Ends with `areas.rebuild_grid()`.

- [ ] **Step 1: Write the failing tests** (helper `built(map) -> (NodeStore, AreaStore)`):

```rust
#[test] fn flat_room_is_covered_exactly() {
    let (_, a) = built(flat_room());
    let total: f32 = a.ids().iter().map(|&i| a.get(i).size_x() * a.get(i).size_y()).sum();
    assert_eq!(total, 350.0 * 350.0);
    for &i in &a.ids() { let r = a.get(i); assert!(r.nw.x >= -175.0 && r.se.x <= 175.0 && r.nw.y >= -175.0 && r.se.y <= 175.0 && r.nw.z.abs() < 0.1); }
}
#[test] fn areas_do_not_overlap() { /* no pair overlaps by more than an edge */ }
#[test] fn every_closed_cell_is_covered_once() { /* every node with a closed cell has `covered`, and its `area` exists */ }
#[test] fn area_edges_are_on_the_grid() { /* all corner x, y are multiples of 25 */ }
#[test] fn crouch_nodes_make_crouch_areas() { /* low_ceiling(60.0): areas with nw.x >= 0 have CROUCH, areas with se.x <= 0 do not; no area straddles */ }
#[test] fn levels_18_apart_are_separate_areas_or_one_slope_free_pair() { /* two_levels(18.0): no single area has corners at both z = 0 and z = 18 */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::build`; confirm failure.
- [ ] **Step 3:** Implement `build_areas`.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Build rectangular areas from sampled nodes`.

---

### Task 12: Connect, mark and merge

**Files:**
- Create: `crates/easymesh-core/src/gen/connect.rs`

**Interfaces:**
- Consumes: Tasks 9 to 11.
- Produces:

```rust
pub fn connect_generated_areas(nodes: &NodeStore, areas: &mut AreaStore, world: &World, opts: &GenOptions);   // ConnectGeneratedAreas, with testJumpDown and CheckCliff
pub fn mark_player_clip_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);                        // MarkPlayerClipAreas
pub fn mark_jump_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);                               // MarkJumpAreas
pub fn merge_generated_areas(nodes: &mut NodeStore, areas: &mut AreaStore, opts: &GenOptions);                 // MergeGeneratedAreas, IsAbleToMergeWith
```

- [ ] **Step 1: Write the failing tests** (helper runs Tasks 9 and 11 then these four in the reference's order):

```rust
#[test] fn flat_room_merges_to_one_area() { let a = run(flat_room()); assert_eq!(a.ids().len(), 1); let r = a.get(a.ids()[0]); assert_eq!((r.nw.x, r.nw.y, r.se.x, r.se.y), (-175., -175., 175., 175.)); }
#[test] fn step_of_18_connects_both_ways() { /* two_levels(18.0): some lower area and some upper area are connected in both directions */ }
#[test] fn ledge_of_100_connects_down_only() { /* two_levels(100.0): upper -> lower connected, lower -> upper not (100 > jump-crouch height 64) */ }
#[test] fn ledge_of_500_does_not_connect() { /* a sealed upper level reachable only by its own seed is out of scope; assert no lower area connects to anything above z = 1 */ }
#[test] fn connections_point_the_right_way() { /* for every connection a -> b in dir East: b.nw.x >= a.se.x - 0.1, and likewise for the other three */ }
#[test] fn incoming_lists_mirror_outgoing() { /* b in a.connect[d]  <=>  a in b.incoming[opposite(d)] */ }
#[test] fn merged_areas_respect_max_size() { /* a 2600x2600 flat room: no area is wider or longer than 50 * 25 */ }
#[test] fn crouch_and_standing_areas_do_not_merge() { /* low_ceiling(60.0): at least one CROUCH and one non-CROUCH area remain */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::connect`; confirm failure.
- [ ] **Step 3:** Implement the four functions.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Connect, mark and merge generated areas`.

---

### Task 13: Refine: overhangs, squaring, stairs, jump areas, obstacle tops, fix-up

**Files:**
- Create: `crates/easymesh-core/src/gen/refine.rs`, `crates/easymesh-core/src/gen/obstacle.rs`
- Modify: `tests/common/mod.rs`

**Interfaces:**
- Consumes: Tasks 9 to 12.
- Produces:

```rust
// refine.rs
pub fn split_areas_under_overhangs(areas: &mut AreaStore, world: &World, opts: &GenOptions);   // SplitAreasUnderOverhangs
pub fn square_up_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);               // SquareUpAreas, splitX, splitY
pub fn mark_stair_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);              // MarkStairAreas, CNavArea::TestStairs
pub fn stitch_and_remove_jump_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);  // StichAndRemoveJumpAreas, StitchAreaIntoMesh, RemoveJumpAreas, JumpConnector
// obstacle.rs
pub fn handle_obstacle_top_areas(nodes: &NodeStore, areas: &mut AreaStore, world: &World, opts: &GenOptions);   // HandleObstacleTopAreas and what it calls
pub fn fix_up_generated_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);                         // FixUpGeneratedAreas: FixConnections, FixCornerOnCornerAreas
pub fn post_process_cliff_areas(areas: &mut AreaStore, world: &World, opts: &GenOptions);                       // PostProcessCliffAreas
// tests/common/mod.rs
pub fn staircase(steps: u32, rise: f32, run: f32) -> MapBuilder;       // flat_room with a brush staircase rising toward +Y
pub fn fence(height: f32, thickness: f32) -> MapBuilder;               // flat_room with a wall along x = 0 of that height, spanning the room
```

`fence_tops`, `fixup_jump_areas` and `jump_connections` in `GenOptions` gate the same steps the matching convars gate in the reference.

- [ ] **Step 1: Write the failing tests** (helper `refined(map)` runs everything through this task in the order `CreateNavAreasFromNodes` uses):

```rust
#[test] fn flat_room_is_unchanged_by_refinement() { /* still exactly one area (-175,-175)-(175,175), no flags */ }
#[test] fn no_jump_areas_survive_by_default() { /* two_levels(40.0): no area has NavAttr::JUMP */ }
#[test] fn jump_areas_stay_when_fixup_is_off() { /* two_levels(40.0) with fixup_jump_areas = false: ids and flags equal the pre-refine state for JUMP areas */ }
#[test] fn staircase_areas_are_marked_stairs() { let a = refined(staircase(8, 8.0, 12.0)); assert!(a.ids().iter().any(|&i| a.get(i).attributes.contains(NavAttr::STAIRS))); }
#[test] fn staircase_connects_bottom_to_top_both_ways() { /* a path of connections exists floor -> landing and landing -> floor */ }
#[test] fn low_fence_gets_an_obstacle_top_and_links_both_sides() { /* fence(40.0, 8.0): some area has OBSTACLE_TOP; the two sides are mutually reachable */ }
#[test] fn fence_tops_off_leaves_no_obstacle_top() { /* fence_tops = false: none has OBSTACLE_TOP */ }
#[test] fn tall_fence_separates_the_sides() { /* fence(220.0, 8.0): no area with se.x <= 0 reaches one with nw.x >= 0 */ }
#[test] fn area_under_an_overhang_is_split_at_its_edge() { /* low_ceiling(100.0): no area spans x = 0 by more than 25 */ }
#[test] fn all_connections_are_still_mirrored() { /* the Task 12 incoming/outgoing invariant */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::refine gen::obstacle`; confirm failure.
- [ ] **Step 3:** Implement `refine.rs`.
- [ ] **Step 4:** Implement `obstacle.rs`.
- [ ] **Step 5:** Run the tests. Expected: all pass.
- [ ] **Step 6:** Commit: `Refine areas: overhangs, squaring, stairs, jump stitching, obstacle tops`.

---

### Task 14: Ladders

**Files:**
- Create: `crates/easymesh-core/src/gen/ladder.rs`
- Modify: `tests/common/mod.rs`

**Interfaces:**
- Consumes: `World::brushes_with_contents`, `Entity`, `AreaStore`, `NavLadder`.
- Produces:

```rust
pub fn build_ladders(world: &World, entities: &[Entity], opts: &GenOptions) -> Vec<NavLadder>;             // BuildLadders, both CreateLadder overloads; ids from 1
pub fn ladder_ends(ladders: &[NavLadder]) -> Vec<(Vec3, Dir)>;                                             // bottom then top of each, for Sampler::new
pub fn connect_ladders(ladders: &mut [NavLadder], areas: &mut AreaStore, world: &World, opts: &GenOptions); // CNavLadder::ConnectGeneratedLadder(0)
// tests/common/mod.rs
pub fn ladder_room() -> MapBuilder;   // flat_room, a platform for x >= 100 at z = 160, and a CONTENTS_LADDER brush 32 wide on the platform's west face from z = 0 to z = 160
```

Ladders come from world brushes with `CONTENTS_LADDER` and from `func_useableladder` entities (`point0`, `point1`), as in the reference.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn brush_ladder_is_found() {
    let l = build_ladders(&world(ladder_room()), &ents, &opts);
    assert_eq!(l.len(), 1); assert_eq!(l[0].id, 1);
    assert!((l[0].bottom.z - 0.0).abs() < 2.0 && (l[0].top.z - 160.0).abs() < 2.0 && (l[0].length - 160.0).abs() < 4.0);
    assert_eq!(l[0].dir, Dir::West);                         // the ladder's face normal points away from the platform
}
#[test] fn useable_ladder_entity_is_found() { /* func_useableladder with point0 / point1: one ladder of the same extent */ }
#[test] fn platform_is_sampled_only_because_of_the_ladder() { /* with the ladder: nodes near z = 160; without: none (160 is under climb-up height, so make the platform 240 high for this test) */ }
#[test] fn ladder_connects_bottom_and_top_areas() {
    /* full pipeline on ladder_room: ladder.bottom_area != 0; one of top_forward/top_left/top_right/top_behind != 0;
       the bottom area lists the ladder in ladders_up and the top area lists it in ladders_down */
}
#[test] fn map_without_ladders_has_none() { /* flat_room */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core gen::ladder`; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Build and connect ladders`.

---

### Task 15: The `generate` pipeline

**Files:**
- Modify: `crates/easymesh-core/src/gen/mod.rs`, `crates/easymesh-core/src/lib.rs`
- Create: `crates/easymesh-core/tests/generate.rs`

**Interfaces:**
- Consumes: everything above.
- Produces:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Phase { Sampling, CreatingAreas, Finishing }
pub struct Progress { pub phase: Phase, pub current: u64, pub total: Option<u64> }
pub trait GenControl { fn progress(&mut self, p: Progress) {}  fn cancelled(&self) -> bool { false } }
pub struct NoControl;  impl GenControl for NoControl {}
#[derive(Debug, thiserror::Error)] pub enum GenError { #[error("no usable spawn point")] NoSeed, #[error("cancelled")] Cancelled, #[error(transparent)] Invalid(#[from] NavError) }
pub struct Stats { pub nodes: usize, pub areas: usize, pub connections: usize, pub ladders: usize, pub seed_class: String, pub seed_fallback: bool }
pub struct GenOutput { pub mesh: NavMesh, pub stats: Stats }
pub fn generate(bsp: &Bsp, world: &World, opts: &GenOptions, ctl: &mut dyn GenControl) -> Result<GenOutput, GenError>;
```

Order: `build_ladders` → `find_seeds` (empty → `NoSeed`) → sample to completion → `build_areas` → `connect_generated_areas` → `mark_player_clip_areas` → `mark_jump_areas` → `merge_generated_areas` → `split_areas_under_overhangs` → `square_up_areas` → `mark_stair_areas` → `stitch_and_remove_jump_areas` → `handle_obstacle_top_areas` → `fix_up_generated_areas` → `connect_ladders` → `post_process_cliff_areas` (where the reference runs it) → `into_nav_areas` → `validate`. `mesh.bsp_size = bsp.file_size`, `mesh.analyzed = false`, `places` empty. `cancelled()` is polled every 1024 sampling steps and between phases; `progress` is reported at the same points with `current` = node count while sampling.

- [ ] **Step 1: Write the failing tests** in `tests/generate.rs` (helper `gen(map: MapBuilder) -> Result<GenOutput, GenError>`):

```rust
#[test] fn flat_room_end_to_end() {
    let out = gen(flat_room()).unwrap();
    assert_eq!((out.stats.nodes, out.stats.areas, out.stats.ladders), (225, 1, 0));
    assert_eq!(out.stats.seed_class, "info_player_start"); assert!(!out.stats.seed_fallback);
    let mut bytes = Vec::new(); write_nav(&out.mesh, &mut bytes).unwrap();
    assert_eq!(&bytes[..12], &[0xCE,0xFA,0xED,0xFE, 16,0,0,0, 0,0,0,0]);
    assert_eq!(read_nav(&bytes).unwrap(), out.mesh);
}
#[test] fn header_carries_the_map_file_size() { /* out.mesh.bsp_size == map bytes .len() */ }
#[test] fn output_is_deterministic() { /* generate two_levels(18.0) + staircase + fence twice from fresh parses: nav bytes identical */ }
#[test] fn every_generated_mesh_validates() { /* for each shared map: out.mesh.validate().is_ok(), no area has zero width or length */ }
#[test] fn no_spawn_is_an_error() { assert!(matches!(gen(MapBuilder::new().solid_box(vec3(-64.,-64.,-16.), vec3(64.,64.,0.))), Err(GenError::NoSeed))); }
#[test] fn spawn_in_solid_or_over_void_is_an_error() { /* info_player_start at "5000 5000 0" -> NoSeed; inside the floor brush -> NoSeed or a valid mesh, never a hang or panic */ }
#[test] fn fallback_spawn_is_reported() { /* only info_player_counterterrorist: Ok, seed_class == "info_player_counterterrorist", seed_fallback */ }
#[test] fn cancel_stops_promptly() {
    struct StopAfter(u32); impl GenControl for StopAfter { fn progress(&mut self, _: Progress) { self.0 = self.0.saturating_sub(1); } fn cancelled(&self) -> bool { self.0 == 0 } }
    /* a 4000x4000 flat room: Err(GenError::Cancelled) with StopAfter(2) */
}
#[test] fn progress_phases_arrive_in_order() { /* recorded phases are non-decreasing: Sampling.., CreatingAreas.., Finishing */ }
#[test] fn compressed_map_generates_the_same_mesh() { /* flat_room().compress_lumps(true): same areas; only bsp_size differs */ }
#[test] fn displacement_ground_generates_areas() { /* a displacement hill inside the room: at least one area whose corners differ in z by more than 5 */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core --test generate`; confirm failure.
- [ ] **Step 3:** Implement `generate` and re-export the public API from `lib.rs` (`Bsp`, `World`, `SolidOptions`, `GenOptions`, `generate`, `write_nav`, `read_nav`, the nav types).
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: all pass.
- [ ] **Step 5:** Commit: `Wire the generation pipeline`.

---

### Task 16: Command-line tool

**Files:**
- Modify: `crates/easymesh-cli/src/main.rs`, `crates/easymesh-cli/Cargo.toml`, `README.md`
- Create: `crates/easymesh-cli/tests/cli.rs`

**Interfaces:**
- Consumes: the public API from Task 15; `easymesh-core` with `features = ["test-support"]` as a dev-dependency.
- Produces:

```
easymesh-cli generate <MAP.bsp> [-o <OUT.nav>] [--no-brush-entities] [--no-spawn-fallback] [--slope-limit <F>] [--max-area-size <N>] [--no-fence-tops]
easymesh-cli info <FILE.nav>
```

`generate` defaults the output to the map's path with a `.nav` extension. An existing output file is first renamed to `<name>.nav.<YYYY-MM-DD_HHMM>.bak` (local time; if that name is taken, append `-2`, `-3`, ...). The nav is written to `<name>.nav.tmp` and renamed into place. It prints phase progress to stderr and one summary line to stdout: `<areas> areas, <connections> connections, <ladders> ladders, <nodes> nodes in <seconds>s -> <path>`, plus `started from <class> (no info_player_start)` when the fallback was used. `info` prints version, sub-version, BSP size, analysed flag, area, connection and ladder counts, and the bounding box. Errors print one line to stderr and exit with status 1.

- [ ] **Step 1: Write the failing tests** (run the built binary via `env!("CARGO_BIN_EXE_easymesh-cli")` in a temp dir):

```rust
#[test] fn generate_writes_a_nav_next_to_the_map() { /* room.bsp -> room.nav exists, starts with CE FA ED FE; stdout matches r"^1 areas, 0 connections, 0 ladders, 225 nodes in " ; exit 0 */ }
#[test] fn existing_nav_is_backed_up_not_overwritten() { /* pre-write room.nav = b"old"; after: exactly one room.nav.*.bak containing b"old"; run again: two .bak files */ }
#[test] fn no_tmp_file_is_left_behind() { /* no *.tmp in the dir after success or after a failed run */ }
#[test] fn failure_leaves_the_existing_nav_alone() { /* map with no spawn: exit 1, stderr contains "no usable spawn point", room.nav still b"old", no .bak created */ }
#[test] fn info_reports_counts() { /* stdout contains "version 16", "areas 1", "ladders 0" */ }
#[test] fn not_a_bsp_is_a_clean_error() { /* a text file: exit 1, one-line stderr, no panic text */ }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-cli`; confirm failure.
- [ ] **Step 3:** Implement the two subcommands. Timestamps: add `time = { version = "0.3", features = ["local-offset", "formatting"] }`, falling back to UTC if the local offset is unavailable.
- [ ] **Step 4:** Run `cargo test --workspace` and `cargo clippy --workspace -- -D warnings`. Expected: all pass, no warnings.
- [ ] **Step 5:** Update `README.md` with the two commands. Commit: `Add command-line generate and info`.

---

### Task 17: Faster merge search with identical results

Added during execution. Timing in Task 15 showed `merge_generated_areas` taking 85.7 s of about 97 s on a bumpy displacement map with 103,000 nodes, because, like the engine, it restarts its scan from the first area after every merge. The design's goal is "noticeably faster than in-game generation", so the search is replaced by an equivalent one.

**Files:**
- Modify: `crates/easymesh-core/src/gen/connect.rs`
- Test: `crates/easymesh-core/src/gen/connect.rs` (unit), `crates/easymesh-core/tests/generate.rs`

**Interfaces:**
- Consumes: `AreaStore`, `NodeStore`, `finish_merge`, the existing `merge_generated_areas` and its helper that finds the next pair.
- Produces: `merge_generated_areas` with an unchanged signature and unchanged results: the same merges in the same order, so ids, extents, attributes, connection order and the written `.nav` bytes are identical to the scan-restart version on every map.

**Equivalence argument the implementation must hold to.** The restart version always performs the first candidate in the order (area in list order, side N, S, W, E, link in list order). Whether an area has a candidate depends only on that area and the areas it links to. So after a merge, only the kept area and the areas linked to or from the kept and absorbed areas can have changed status; every other area before the scan position is still known to have none. The fast version keeps the scan position plus an ordered set of "must re-check" areas and always examines the lowest-ordered area among those and the position. List order is ascending id and merging creates no areas.

- [ ] **Step 1:** Keep the current scan-restart implementation as `merge_generated_areas_reference`, compiled only under `#[cfg(test)]`, unchanged.
- [ ] **Step 2: Write the failing tests:**

```rust
#[test] fn fast_merge_matches_the_reference_on_random_meshes() {
    // 300 pseudo-random maps from a fixed-seed generator: rooms with random pillars, platforms of random
    // heights (including 18, 40, 100), low ceilings and displacement bumps. For each: run the pipeline up to
    // the merge twice from the same state, once with each implementation, and assert the two AreaStores are
    // equal in ids(), every area's corners, attributes, connect and incoming lists, and corner_nodes, and
    // that every node's `area` is equal.
}
#[test] fn fast_merge_matches_the_reference_on_the_shared_maps() { /* every map in testmaps, same comparison */ }
#[test] fn merge_does_not_rescan_from_the_start() {
    // count calls to the "can these merge" check on a 2,000 x 2,000 flat room split into 1x1 areas by
    // area_max_size = 1 before merging with area_max_size = 50: the fast version makes fewer than
    // 20 x (number of areas) checks; assert that bound.
}
```

- [ ] **Step 3:** Run `cargo test -p easymesh-core gen::connect`; the new tests fail (the first two trivially pass only once the fast version exists; write the third so it fails against the current implementation).
- [ ] **Step 4:** Implement the fast search inside `merge_generated_areas`, keeping the `stop` poll and its interval.
- [ ] **Step 5:** Run `cargo test --workspace`. Expected: all pass. Then re-run the ignored timing test and the bumpy-terrain case from Task 15 in release mode and record before/after merge times and total times; confirm the `.nav` bytes for those maps are unchanged from before this task.
- [ ] **Step 6:** Commit: `Speed up area merging without changing its result`.

---

## Known gaps at the end of this plan (covered by later plans)

- No prop collision and no game-content lookup: maps with props generate, but the mesh runs through the props.
- `analyzed` is written as 0 and there are no hiding spots, so GMod prints its "needs nav_analyze" console note on load. The mesh itself is usable.
- No "seed all walkable ground", no window, no Windows build.

## Carried forward from execution and review

Found while building and reviewing this plan; none blocks using the core, each belongs to the plan named.

**Done since the review**
- Total displacement grid vertices are capped at 4,194,304 and node visits across models at nodes plus models; the crafted files from the review are now refused in milliseconds.
- `save.rs` and the README say what the fallback path can leave behind.
- GitHub builds and tests every push on Windows and attaches `easymesh-cli.exe`; the whole suite, including the pinned output digests, passes there.

**First tasks of the next plan (map content and props)**
- Speed up `build_areas` with identical results (about 11 s at 103,000 nodes on flat maps; needs its own design and a differential test, as the merge speed-up had).
- Budget the total leaf-brush entries read across all models (4,096 models sharing large leaves still take a few seconds to parse); reuse the 1,048,576 model-brush budget.
- The save fallback is taken whenever the old file cannot be hard-linked, not only on filesystems without hard links; word the docs that way.

**Map content and props (step 2)**
- Entity rules: movers that are non-solid by spawnflag, `func_vehicleclip`, `func_brush` StartDisabled, `func_simpleladder` solidity (keep its bounds if it becomes non-solid), index order on exact ties (world, displacements, then entities).
- Report brushes dropped by the shared-side budget; take index boxes from axial bevels so feather-edged ramps are never missed.
- Left 4 Dead 2 format maps should fail with "unsupported game format".

**The app (step 3)**
- `NoSeed` covers three different cases; give each its own message. Consider trying later spawns in fallback mode.
- Cap `climb_up_height` in the interface; hide or explain hull numbers that generation does not read (`jump_height`, `cliff_height`); derive `half_height` from `height`.
- Limit `area_max_size` in the interface to the library's 1 to 200.

**Windows build (step 4)**
- Run the save path on Windows: rename over a read-only or open `.nav`, hard links on NTFS and the fallback on exFAT, a directory at the temporary name.
- Path quirks in the overwrite check (trailing dot or space); a test that the backup stamp uses local time.
- The pinned output digests in `tests/generate.rs` will show whether Windows produces identical bytes.

**Analysis (step 6)**
- Place names over 255 bytes; encounter and spot validation; hiding spots silently cut at 255 can leave encounter spot ids dangling.

**Needs one nav generated in GMod on the same map**
- Whether GMod's `nav_generate` creates ladders (the published SDK does not outside Left 4 Dead).
- Stair test arithmetic (`abs` on floats) and the 36-unit duck height.
- Displacement edge cases: a box starting behind a sloped triangle; edge-axis orientation on nearly flat triangles.
- Jump-crouch height 64, death drop 400, climb-up height 200.

**Test gaps worth closing when the code is next touched**
- Non-default hull values through area building; exact-18 stair step; fix-up pass order; `rise.start_solid`; ladder search-behind limit; CLI flag wiring for `--no-brush-entities`, `--no-fence-tops`, `--slope-limit`.
