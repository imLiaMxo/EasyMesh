# EasyMesh Game Content and Props Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** EasyMesh finds the Garry's Mod install, reads game content from loose files, the map's own packed files, VPK archives and workshop addons, and collides with static and dynamic props when generating, so the mesh no longer runs through props.

**Architecture:** A new `content` layer in `easymesh-core` gives one read-by-path interface over several sources stacked in a search path. A `props` layer turns a map's prop placements plus model files found through that interface into convex collision brushes, which the existing collision world indexes beside map brushes. Steam and GMod detection builds the search path. The generator is untouched except for two carried-over speed and safety tasks.

**Tech Stack:** Rust 1.97, existing crates (`glam`, `thiserror`, `lzma-rs`, `bitflags`); `winreg` on Windows only, for the Steam path. No zip or VPK crates: the readers are small and written here.

**Spec:** `docs/superpowers/specs/2026-12-25-easymesh-design.md` (this plan is step 2 of its "Order of work", plus the follow-ups listed at the end of `docs/superpowers/plans/2026-12-25-easymesh-core-mesh.md`).

## Global Constraints

- Everything in the core plan's Global Constraints still binds: f32 geometry, the reference is the authority, port behaviour never text, no SDK files in the repo, library code never panics or allocates without bound on bad input, commits on `main` as `Liam Maundrill <liammaundrill2015@gmail.com>` with no AI attribution, the controller pushes after review.
- **Default output for a map with no props and no game folder must not change.** The pinned digests in `crates/easymesh-core/tests/generate.rs` must pass unchanged after every task. Tasks that change generation for other maps say so and pin new digests.
- Every reader of untrusted files (zip, VPK, GMA, MDL, PHY, VDF, static prop lump) bounds-checks every offset and count, caps what it allocates, and returns an error; every cap is `limit * HEADROOM` or a named constant with its reason.
- Paths inside content sources are compared case-insensitively with `/` separators (`models/props_c17/oildrum001.mdl`). No path from a file is ever used to touch the real filesystem outside a source's root.
- Formats not defined in the fetched SDK (VPK directory, GMA, the collision data inside `.phy`) are implemented from their publicly documented layouts given in this plan, and are marked in code as unverified against real files until the owner has run the `props` diagnostic on a real install.
- Solids defaults from the design: static props on, fixed dynamic props off, loose physics props off (Valve's generator collides with static props only; the two entity-prop switches are opt-in improvements).
- A model that cannot be found or read never stops generation: the prop is skipped and reported.
- The real map `dm_lockdown.bsp` from Valve's SDK repository is fetched into the git-ignored `.reference/` by the script and used by tests that skip, with a printed note, when it is absent. It is never committed.

## Review Focus

1. **Archive entries that lie about their size or offset** (zip, VPK, GMA): an entry pointing outside its file, or claiming gigabytes, is an error for that entry, not a panic or a huge allocation. Tests in Tasks 5, 6, 7.
2. **Path tricks inside archives** (`..\..\x`, absolute paths, mixed case, backslashes): normalised or rejected; never escape a root. Test in Task 4.
3. **A prop whose model is missing, truncated or of an unknown version**: skipped and listed in the load report with the reason; generation completes. Tests in Tasks 10, 12.
4. **Degenerate collision data** (a convex piece with fewer than four points, coplanar points, NaN coordinates, thousands of pieces): rejected piece by piece without poisoning the world or the index. Tests in Tasks 10, 11.
5. **No Steam, no GMod, or a moved library** (registry key absent, `libraryfolders.vdf` missing or malformed, the app manifest pointing at a folder that is gone): detection returns "not found" with what was tried; generation still works without a game folder. Test in Task 8.

---

## File Structure

```
scripts/fetch-reference.sh                 also fetches game/mod_hl2mp/maps/dm_lockdown.bsp into .reference/maps/
crates/easymesh-core/src/
  content/mod.rs        ContentPath, Source trait, SearchPath, ContentError
  content/dir.rs        loose folder source
  content/zip.rs        the map's packed files (BSP lump 40)
  content/vpk.rs        VPK version 1 and 2
  content/gma.rs        workshop addon archives
  content/kv.rs         minimal KeyValues text reader (for .vdf, .acf, gameinfo-style files)
  steam.rs              Steam libraries, GMod install, other Source games, search path assembly
  props/mod.rs          PropPlacement, PropShape, LoadReport, resolve
  props/lump.rs         static prop game lump
  props/mdl.rs          model header
  props/phy.rs          collision pieces from .phy
  props/hull.rs         convex piece -> Brush with complete bevels, transforms
  bsp/geometry.rs       (modify) leaf-brush budget
  collision/mod.rs      (modify) props in the world, index order, SolidOptions
  collision/entities.rs (modify) entity rule refinements
  gen/build.rs          (modify) faster build_areas, identical results
crates/easymesh-cli/src/main.rs            --game, prop flags, summary lines, `props` subcommand
.github/workflows/build.yml                fetch the reference map before testing
```

---

### Task 1: Parsing budget, wording, and a real-map test

**Files:**
- Modify: `crates/easymesh-core/src/bsp/geometry.rs`, `crates/easymesh-core/src/save.rs`, `README.md`, `scripts/fetch-reference.sh`, `.github/workflows/build.yml`
- Modify: `crates/easymesh-core/src/testmaps.rs`
- Create: `crates/easymesh-core/tests/real_map.rs`

**Interfaces:**
- Produces: `.reference/maps/dm_lockdown.bsp` on disk after the script runs; `easymesh_core::testmaps::real_map() -> Option<Vec<u8>>` (test-support only; reads the file relative to the workspace root, and returns `None` after printing `skipped: run scripts/fetch-reference.sh` when it is absent), usable from unit tests and integration tests alike.

- [ ] **Step 1: Write the failing tests.** In `bsp/geometry.rs`: 4,096 models sharing two leaves of 65,535 leaf-brush entries each are refused with `BspError::TooMany` for the model lump (pass the budget as a parameter to the inner function, as the displacement cap does; production passes `MAX_MODEL_BRUSHES` = 1,048,576). In `tests/real_map.rs`:

```rust
#[test] fn lockdown_parses_and_generates() {
    let Some(bytes) = real_map() else { return };
    let bsp = Bsp::parse(&bytes).unwrap();
    assert_eq!(bsp.version, 19);
    let world = World::from_bsp(&bsp, &SolidOptions::default());
    let out = generate(&bsp, &world, &GenOptions::default(), &mut NoControl).unwrap();
    assert_eq!((out.stats.areas, out.stats.connections, out.stats.nodes), (379, 1334, 10281));
    let mut nav = Vec::new(); write_nav(&out.mesh, &mut nav).unwrap();
    assert_eq!(fnv1a(&nav), LOCKDOWN_DIGEST, "default output for dm_lockdown changed: {:#018x}", fnv1a(&nav));
}
#[test] fn lockdown_with_ladders_finds_twelve() { /* GenOptions { ladders: true, .. }: stats.ladders == 12, stats.areas == 380 */ }
```

`LOCKDOWN_DIGEST` is computed once from the current code and pinned.

- [ ] **Step 2:** Run the tests; the budget test fails, the real-map tests skip until the script has run.
- [ ] **Step 3:** Budget total leaf-brush entries read across all model walks (subtract before copying). Extend `scripts/fetch-reference.sh` to write the map with `git -C .reference/sdk show HEAD:game/mod_hl2mp/maps/dm_lockdown.bsp > .reference/maps/dm_lockdown.bsp` (skip if present). Add a workflow step before the tests that runs the script with `shell: bash`. Reword `save.rs` and the README: the fallback is taken whenever the old file cannot be hard-linked, as on FAT and exFAT.
- [ ] **Step 4:** Run `scripts/fetch-reference.sh && cargo test --workspace`. Expected: all pass, real-map tests run.
- [ ] **Step 5:** Commit: `Budget leaf brushes and test against a real map`.

---

### Task 2: Faster `build_areas` with identical results

**Files:**
- Modify: `crates/easymesh-core/src/gen/build.rs`, `crates/easymesh-core/src/gen/test_support.rs`

**Interfaces:**
- Consumes: `build_areas(nodes, areas, world, opts, stop)` and its helpers `fits` / `build_area`.
- Produces: the same function, same signature, same areas in the same order with the same ids, attributes, corner nodes and node coverage.

`build_areas` tries, for every try-size from `area_max_size` down and every uncovered node, whether a rectangle of that size fits, and takes about 11 s at 103,000 nodes on flat maps. Most of that is repeated rejection: a rectangle that failed at one size is re-examined from scratch at the next.

The approach is left to the implementer under one rule: **identical results, shown by a differential test.** Ideas that preserve order by construction: remember per node the largest width and height that passed the cheap structural checks (closed cells, links, coverage) so smaller try-sizes start from known bounds; skip nodes whose row or column run of closed cells is shorter than the try-size; precompute per-node "can be an interior node" flags that do not depend on the try-size. The review of the core found that two naive prunes (closed-cell run bounds, plain and memoised) kept output identical but did not help, because rejections come from the plane and obstacle checks deep inside each rectangle; measure before choosing.

- [ ] **Step 1:** Keep the current implementation as `build_areas_reference` under `#[cfg(test)]`, unchanged.
- [ ] **Step 2: Write the failing tests:** `fast_build_matches_the_reference_on_random_maps` (reuse the fixed-seed map generator in `gen/test_support.rs`; compare complete node and area state as the merge differential test does; include `area_max_size` from 1 to 50) and `fast_build_matches_the_reference_on_the_shared_maps`; plus a work-count test: instrument the number of rectangle tests under `#[cfg(test)]` and assert, on a 2,000 x 2,000 flat room with 40 pillars, that the fast version performs at most half the reference's count.
- [ ] **Step 3:** Run them; the work-count test fails.
- [ ] **Step 4:** Implement. Keep the `stop` poll at the same or a finer interval.
- [ ] **Step 5:** Run `cargo test --workspace` (pinned digests and the real-map digest unchanged). In release mode time the 103,000-node flat pillar room and the bumpy terrain map before and after, and record the table in the report.
- [ ] **Step 6:** Commit: `Speed up area building without changing its result`.

If no approach reaches a 2x reduction with identical results, stop and report the measurements instead of committing a risky change.

---

### Task 3: Entity rule refinements

**Files:**
- Modify: `crates/easymesh-core/src/collision/entities.rs`, `crates/easymesh-core/src/collision/mod.rs`, `crates/easymesh-core/src/bsp/mod.rs`

**Interfaces:**
- Produces: `classify` with the rules below; `World` index order world brushes, displacement triangles, then entity brushes; `BspError::UnsupportedFormat(&'static str)`.

Rules to add (first match wins, before the existing fallthrough to `Solid`):
- `func_rotating` with spawnflag 64 ("not solid"), `func_tracktrain` and `func_tanktrain` with spawnflag 8 ("passable"), `func_movelinear` with spawnflag 8 ("not solid") → `NotSolid`.
- `func_vehicleclip` → `NotSolid` (it stops vehicles only).
- `func_brush` with `StartDisabled` = `1` → `NotSolid` for `TraceFilter::WalkThru` traces and for unfiltered traces alike (a disabled brush is not in the world when the map starts).
- `func_simpleladder` stays in the world's entity table so `entity_bounds` keeps working, but never blocks a trace (give it its own solidity value rather than `NotSolid`).

Spawnflag values are from the public entity definitions (FGD); mark them in a comment as to be confirmed against the owner's install.

A BSP of version 21 whose lump directory entries are in the Left 4 Dead 2 order (detectable: the `version` and `offset` fields of the first entries are implausible when read in the standard order, and plausible in the other) returns `BspError::UnsupportedFormat("Left 4 Dead 2 map format")`.

- [ ] **Step 1: Write the failing tests:** one per rule (blocked without the flag, passes with it); `a_disabled_func_brush_never_blocks`; `a_simple_ladder_keeps_its_bounds_and_blocks_nothing`; `equal_fraction_between_displacement_and_entity_goes_to_the_displacement`; `l4d2_directory_order_is_reported_as_unsupported` (MapBuilder output with the lump entries rewritten in that order).
- [ ] **Step 2:** Run; confirm they fail.
- [ ] **Step 3:** Implement. Changing the index order must not change the pinned digests or the real-map digest; if it does, report which map and why before going on.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: all pass.
- [ ] **Step 5:** Commit: `Refine entity rules and index order`.

---

### Task 4: Content paths, sources and the search path

**Files:**
- Create: `crates/easymesh-core/src/content/mod.rs`, `content/dir.rs`
- Modify: `crates/easymesh-core/src/lib.rs`

**Interfaces:**
- Produces:

```rust
pub struct ContentPath(String);                              // lower-case, '/' separators, no leading '/', no '.' or '..' parts
impl ContentPath { pub fn new(raw: &str) -> Option<ContentPath>; pub fn as_str(&self) -> &str; pub fn with_extension(&self, ext: &str) -> ContentPath; }
#[derive(Debug, thiserror::Error)] pub enum ContentError { Io(#[from] std::io::Error), Corrupt { source_name: String, what: &'static str }, TooLarge { source_name: String, path: String } }
pub const MAX_CONTENT_FILE: u64 = 256 * 1024 * 1024;
pub trait Source: Send + Sync {
    fn name(&self) -> &str;                                   // for reports: "garrysmod_dir.vpk", "addon 123456.gma", "map"
    fn contains(&self, path: &ContentPath) -> bool;
    fn read(&self, path: &ContentPath) -> Result<Option<Vec<u8>>, ContentError>;   // Ok(None) = not here
    fn list(&self, prefix: &str, extension: &str) -> Vec<ContentPath>;             // e.g. ("maps/", "bsp"), sorted
}
pub struct DirSource;      impl DirSource { pub fn new(root: PathBuf, name: String) -> DirSource }
#[derive(Default)] pub struct SearchPath;
impl SearchPath {
    pub fn push(&mut self, source: Box<dyn Source>);          // earlier sources win
    pub fn read(&self, path: &ContentPath) -> Result<Option<(Vec<u8>, &str)>, ContentError>;   // bytes and the source's name
    pub fn find(&self, path: &ContentPath) -> Option<&str>;
    pub fn sources(&self) -> impl Iterator<Item = &dyn Source>;
}
```

`ContentPath::new` converts `\` to `/`, lower-cases, strips leading separators and returns `None` for empty paths, drive letters, NUL bytes and any `.` or `..` component. `DirSource` resolves a path by walking the real directory tree case-insensitively one component at a time (so it works on case-sensitive filesystems), never follows a symlink out of its root, and refuses files larger than `MAX_CONTENT_FILE`. A source that returns an error for a path does not stop the search path: the error is returned only if no later source has the file (keep the first error).

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn paths_are_normalised() { assert_eq!(ContentPath::new("Models\\Props\\Barrel.MDL").unwrap().as_str(), "models/props/barrel.mdl"); }
#[test] fn path_tricks_are_refused() { for bad in ["", "..", "a/../b", "/../x", "c:/x", "a/./b", "a\0b", "..\\..\\x"] { assert!(ContentPath::new(bad).is_none(), "{bad}"); } }
#[test] fn dir_source_reads_ignoring_case() { /* temp dir with Models/Props/Barrel.mdl: read("models/props/barrel.mdl") returns its bytes */ }
#[test] fn dir_source_misses_cleanly() { /* Ok(None) for an absent file and for a directory at that path */ }
#[test] fn dir_source_lists_by_prefix_and_extension() { /* maps/a.bsp, maps/b.BSP, maps/c.nav, maps/sub/d.bsp -> ["maps/a.bsp", "maps/b.bsp"] */ }
#[cfg(unix)] #[test] fn dir_source_does_not_follow_a_symlink_out_of_its_root() { /* Ok(None) */ }
#[test] fn earlier_sources_win() { /* two DirSources with the same file: bytes and name of the first */ }
#[test] fn a_broken_source_does_not_hide_a_later_good_one() { /* a test Source that errors, then a DirSource that has the file: Ok(Some) */ }
#[test] fn search_path_is_send_and_sync() { fn check<T: Send + Sync>() {} check::<SearchPath>(); }
```

- [ ] **Step 2:** Run `cargo test -p easymesh-core content::`; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Add content paths, sources and the search path`.

---

### Task 5: The map's packed files

**Files:**
- Create: `crates/easymesh-core/src/content/zip.rs`
- Modify: `crates/easymesh-core/src/bsp/mod.rs`, `bsp/builder.rs`

**Interfaces:**
- Consumes: `Source`, `ContentPath`; the BSP lump reader.
- Produces: `pub struct ZipSource; impl ZipSource { pub fn new(bytes: Vec<u8>, name: String) -> Result<ZipSource, ContentError> }` implementing `Source`; `Bsp::pakfile: Vec<u8>` (raw bytes of lump 40, empty if absent); `MapBuilder::packed_file(self, path: &str, bytes: &[u8]) -> Self`.

Layouts are in `.reference/sdk/src/public/zip_uncompressed.h` (end-of-central-directory record, central directory file header, local file header). Read the central directory from the end record; entries are stored (method 0) or LZMA (method 14, with the SDK's small header before the stream; see `zip_utils.cpp` for how the engine reads it). Any other method makes that entry unreadable (`Corrupt`), not the archive. Caps: at most 65,535 entries; an entry's uncompressed size at most `MAX_CONTENT_FILE`; every offset and length checked against the archive.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn stored_entry_reads_back() { /* MapBuilder.packed_file("materials/x.vmt", b"hello") -> Bsp::parse -> ZipSource::new(bsp.pakfile) -> read == b"hello" */ }
#[test] fn lzma_entry_reads_back() { /* hand-built archive with one method-14 entry */ }
#[test] fn names_are_matched_ignoring_case_and_slashes() { /* entry "Models\\A.MDL" found as "models/a.mdl" */ }
#[test] fn empty_or_missing_pakfile_is_an_empty_source() { /* new(vec![]) is Ok; contains() false */ }
#[test] fn entry_pointing_outside_the_archive_is_corrupt_not_a_panic() { /* patch local header offset to 0x7fffffff: read -> Err(Corrupt); other entries still read */ }
#[test] fn entry_claiming_a_huge_size_is_refused() { /* uncompressed size 0xffffffff: Err(TooLarge), no allocation of that size */ }
#[test] fn every_truncation_of_an_archive_is_handled() { /* for n in 0..len: ZipSource::new(bytes[..n]) and reads never panic */ }
#[test] fn unknown_compression_method_only_breaks_that_entry() {}
#[test] fn lockdown_pakfile_lists_and_reads() {
    let Some(bytes) = real_map() else { return };
    let zip = ZipSource::new(Bsp::parse(&bytes).unwrap().pakfile, "map".into()).unwrap();
    let files = zip.list("", "vmt"); assert!(!files.is_empty());
    assert!(zip.read(&files[0]).unwrap().is_some());
}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass (the real-map one runs when the map is present).
- [ ] **Step 5:** Commit: `Read the files packed inside a map`.

---

### Task 6: VPK archives

**Files:**
- Create: `crates/easymesh-core/src/content/vpk.rs`

**Interfaces:**
- Produces: `pub struct VpkSource; impl VpkSource { pub fn open(dir_file: &Path) -> Result<VpkSource, ContentError> }` implementing `Source`; test-only `write_vpk(dir: &Path, base: &str, version: u32, files: &[(&str, &[u8])], split_at: Option<usize>)`.

Layout (publicly documented; not in the fetched SDK; mark unverified against real files):
- Header: `u32` signature `0x55AA1234`, `u32` version (1 or 2), `u32` tree size. Version 2 adds four `u32`s: file data section size, archive MD5 section size, other MD5 section size, signature section size. Header length is 12 (v1) or 28 (v2).
- Tree, immediately after the header: nested NUL-terminated strings. For each extension (until an empty string), for each directory path (until an empty string; a single space means the root), for each file name without extension (until an empty string; a single space means no name): an entry of `u32` CRC, `u16` preload byte count, `u16` archive index, `u32` entry offset, `u32` entry length, `u16` terminator `0xFFFF`, followed by the preload bytes.
- Data: archive index `0x7FFF` means the data is in the directory file itself, at `header length + tree size + entry offset`. Otherwise it is in the sibling file whose name replaces `_dir.vpk` with `_NNN.vpk` (three-digit index), at `entry offset`. A file's content is its preload bytes followed by `entry length` bytes of data.

The index (path → entry) is read once at `open`; data is read on demand, opening the numbered archive each time (no file handles kept). Caps: tree size at most 256 MiB; at most 4,000,000 entries; preload plus length at most `MAX_CONTENT_FILE`; the terminator must be `0xFFFF`; strings at most 512 bytes.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn v1_and_v2_read_back() { /* write_vpk for each version, files in root and nested dirs: every file reads back */ }
#[test] fn data_in_the_directory_file_and_in_numbered_archives() { /* split_at Some(2): first files in _000, later in _001; and None: all in _dir */ }
#[test] fn preload_bytes_are_prepended() {}
#[test] fn root_and_nameless_entries_use_a_space() { /* "gameinfo.txt" at the root; ".gitkeep"-style nameless file */ }
#[test] fn lookup_ignores_case() {}
#[test] fn a_missing_numbered_archive_is_an_error_for_that_file_only() {}
#[test] fn entry_past_the_end_of_its_archive_is_corrupt() {}
#[test] fn bad_signature_or_version_is_corrupt() {}
#[test] fn every_truncation_of_the_directory_file_is_handled() { /* open never panics; either Err or a source whose reads never panic */ }
#[test] fn a_tree_claiming_millions_of_entries_is_refused_quickly() {}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Read VPK archives`.

---

### Task 7: Workshop addon archives

**Files:**
- Create: `crates/easymesh-core/src/content/gma.rs`

**Interfaces:**
- Produces: `pub struct GmaSource; impl GmaSource { pub fn open(file: &Path) -> Result<GmaSource, ContentError>; pub fn title(&self) -> &str }` implementing `Source`; test-only `write_gma(file: &Path, title: &str, files: &[(&str, &[u8])])`.

Layout (publicly documented; mark unverified against real files):
- `GMAD` (4 bytes), `u8` format version (1 to 3), `u64` Steam id, `u64` timestamp.
- If version > 1: required-content strings, NUL-terminated, until an empty string.
- NUL-terminated strings: title, description, author. Then `i32` addon version.
- File entries, repeated: `u32` file number (0 ends the list), NUL-terminated path, `i64` size, `u32` CRC.
- File data follows the list, concatenated in entry order.

The index is read at `open`; data on demand. A file whose first bytes are not `GMAD` but which decompresses as LZMA (older workshop downloads, often named `.bin`) is decompressed to memory first, subject to a 1 GiB cap; beyond the cap it is `TooLarge`. Caps: at most 1,000,000 entries; strings at most 4,096 bytes; each size non-negative, at most `MAX_CONTENT_FILE`, and inside the file.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn files_read_back_with_title() {}
#[test] fn versions_1_to_3_are_accepted() {}
#[test] fn lookup_ignores_case_and_lists_maps() { /* list("maps/", "bsp") */ }
#[test] fn lzma_wrapped_archive_reads_back() {}
#[test] fn negative_or_oversized_entry_is_corrupt() {}
#[test] fn entry_data_past_the_end_is_corrupt_for_that_file() {}
#[test] fn not_an_addon_is_corrupt() {}
#[test] fn every_truncation_is_handled() {}
#[test] fn an_unterminated_string_is_corrupt_not_a_scan_to_the_end() {}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Read workshop addon archives`.

---

### Task 8: Finding Steam, Garry's Mod and other games

**Files:**
- Create: `crates/easymesh-core/src/content/kv.rs`, `crates/easymesh-core/src/steam.rs`
- Modify: `crates/easymesh-core/Cargo.toml` (`[target.'cfg(windows)'.dependencies] winreg = "0.55"`), `crates/easymesh-core/src/lib.rs`

**Interfaces:**
- Consumes: `DirSource`, `VpkSource`, `GmaSource`, `SearchPath`.
- Produces:

```rust
// content/kv.rs
pub struct Kv { pub key: String, pub value: KvValue }  pub enum KvValue { Text(String), Block(Vec<Kv>) }
pub fn parse_kv(text: &str) -> Option<Kv>;             // quoted and bare tokens, // comments, escapes \\ \" \n \t, nesting; None on malformed input
impl Kv { pub fn get(&self, key: &str) -> Option<&Kv>; pub fn text(&self) -> Option<&str>; pub fn children(&self) -> &[Kv]; }   // keys compared ignoring case

// steam.rs
pub struct Detection { pub gmod: Option<GmodInstall>, pub tried: Vec<String> }   // `tried` lists every place looked, for the "not found" message
pub struct GmodInstall { pub root: PathBuf /* .../GarrysMod */, pub libraries: Vec<PathBuf> }
pub struct OtherGame { pub app_id: u32, pub name: &'static str, pub root: PathBuf, pub game_dir: &'static str }
pub fn detect() -> Detection;                          // registry on Windows, standard locations on Linux and macOS
pub fn detect_from(steam_roots: &[PathBuf]) -> Detection;                     // testable core
pub fn is_gmod_root(dir: &Path) -> bool;               // has garrysmod/ and garrysmod/garrysmod_dir.vpk
impl GmodInstall {
    pub fn from_root(root: PathBuf) -> Option<GmodInstall>;                   // for a folder the user picked
    pub fn other_games(&self) -> Vec<OtherGame>;
    pub fn search_path(&self) -> (SearchPath, Vec<String>);                   // sources in priority order, plus warnings for sources that failed to open
}
```

Steam roots: on Windows the registry values `HKCU\Software\Valve\Steam\SteamPath` and `HKLM\SOFTWARE\WOW6432Node\Valve\Steam\InstallPath`, then `C:\Program Files (x86)\Steam`; on Linux `~/.steam/steam`, `~/.local/share/Steam`, `~/.var/app/com.valvesoftware.Steam/.local/share/Steam`; on macOS `~/Library/Application Support/Steam`. Libraries: each `path` under `libraryfolders` in `<root>/steamapps/libraryfolders.vdf` (and `<root>/config/libraryfolders.vdf`), plus the root itself. An app is installed in a library when `<library>/steamapps/appmanifest_<id>.acf` exists; its folder is `<library>/steamapps/common/<installdir>`. Garry's Mod is app 4000.

Other games recognised (app id, name, game folder): 240 Counter-Strike: Source `cstrike`; 220 Half-Life 2 `hl2`; 380 Episode One `episodic`; 420 Episode Two `ep2`; 320 Half-Life 2: Deathmatch `hl2mp`; 340 Lost Coast `lostcoast`; 440 Team Fortress 2 `tf`; 300 Day of Defeat: Source `dod`; 400 Portal `portal`; 280 Half-Life: Source `hl1`; 360 Half-Life Deathmatch: Source `hl1mp`. A game counts only if its game folder exists.

`search_path` order (earlier wins):
1. `garrysmod/` loose files.
2. `garrysmod/download/` loose files.
3. Every `garrysmod/*_dir.vpk`, sorted by name.
4. Each folder under `garrysmod/addons/` (loose), sorted by name.
5. Each `garrysmod/addons/*.gma`, sorted by name.
6. Each `.gma` or `.bin` under `<library>/steamapps/workshop/content/4000/<id>/` for every library, sorted by id then name.
7. `sourceengine/` loose files, then every `sourceengine/*_dir.vpk`, then `platform/*_dir.vpk`.
8. For each other game in the table's order: its game folder loose, then every `*_dir.vpk` in it.

The caller puts the map's own packed files in front (and, once maps are opened from inside addons in the app plan, that addon straight after them). A source that fails to open is skipped and named in the warnings.

- [ ] **Step 1: Write the failing tests** (every test builds a fake Steam tree in a temp dir; `write_vpk` and `write_gma` from Tasks 6 and 7 make the archives):

```rust
#[test] fn kv_parses_library_folders() { /* the modern nested form and the old flat "1" "D:\\Games" form */ }
#[test] fn kv_rejects_unbalanced_braces_and_survives_garbage() { /* None; and a loop over byte-flipped inputs never panics */ }
#[test] fn gmod_is_found_in_a_second_library() {}
#[test] fn windows_paths_with_escaped_backslashes_are_understood() { /* "path" "D:\\\\SteamLibrary" */ }
#[test] fn nothing_found_lists_what_was_tried() { /* detect_from(&[empty dir]): gmod None, tried names the vdf path and the manifest name */ }
#[test] fn a_manifest_pointing_at_a_missing_folder_is_not_an_install() {}
#[test] fn malformed_library_file_falls_back_to_the_root_library() {}
#[test] fn picked_folder_is_validated() { /* from_root on GarrysMod works; on its parent or on garrysmod/ itself returns None */ }
#[test] fn other_games_need_their_game_folder() {}
#[test] fn search_path_order_is_as_documented() {
    /* the same file in loose garrysmod, garrysmod_dir.vpk, a folder addon, a workshop gma, sourceengine vpk and cstrike:
       read returns the loose one; remove it and the vpk one wins; and so on down the list */
}
#[test] fn an_unreadable_archive_is_skipped_with_a_warning() {}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement. The registry lookup is the only Windows-specific code; keep it in one small `#[cfg(windows)]` function.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: all pass.
- [ ] **Step 5:** Commit: `Find Steam, Garry's Mod and other Source games`.

---

### Task 9: Static prop placements

**Files:**
- Create: `crates/easymesh-core/src/props/mod.rs`, `props/lump.rs`
- Modify: `crates/easymesh-core/src/bsp/mod.rs`, `bsp/lumps.rs`, `bsp/builder.rs`, `crates/easymesh-core/src/lib.rs`

**Interfaces:**
- Produces:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum PropSolid { None, BoundingBox, Collision }     // file values 0, 2, 6; anything else -> None
#[derive(Clone, Debug, PartialEq)] pub struct StaticProp { pub model: String, pub origin: Vec3, pub angles: Vec3 /* pitch, yaw, roll in degrees */, pub solid: PropSolid, pub scale: f32 /* 1.0 unless the lump carries one */ }
pub struct StaticProps { pub version: u16, pub props: Vec<StaticProp>, pub unsupported: Option<String> }
pub fn read_static_props(bsp_game_lump: &[u8], whole_file: &[u8]) -> Result<StaticProps, BspError>;
// Bsp gains: pub static_props: StaticProps
// MapBuilder gains: pub fn static_prop(self, model: &str, origin: Vec3, angles: Vec3, solid: u8) -> Self   (writes lump version 6)
```

The game lump (lump 35) is a directory of sub-lumps (`dgamelumpheader_t`, `dgamelump_t` in `bspfile.h`) whose offsets are relative to the start of the file; the static prop sub-lump has id `sprp`. Its content: `i32` name count, names of 128 bytes each; `i32` leaf count, `u16` leaves; `i32` prop count, then fixed-size records. Record layouts for versions 4, 5, 6 and 10 are in `.reference/sdk/src/public/gamebspfile.h` (`StaticPropLumpV4_t`, `V5_t`, `V6_t`, `StaticPropLump_t`). Because other engine branches reuse version numbers with different record sizes, compute the record size as (remaining bytes) / (prop count) and accept: 56 (v4), 60 (v5), 64 (v6), 68 (v7), 72 (v8, v9), 76 (v10 as in the SDK header, and v7-star variants). `origin`, `angles`, `prop type` and `solid` are at the same offsets in all of them (0, 12, 24 and 30). A record size outside that list sets `unsupported` to a message naming the version and size and yields no props, without failing the map. Caps: names and props at most 65,536 x 4 each; an LZMA-compressed sub-lump is decompressed as other lumps are.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn builder_props_read_back() { /* two props, one solid 6 and one solid 0: model names, origin, angles, solid as written */ }
#[test] fn record_sizes_56_to_76_are_understood() { /* hand-built sub-lumps for each size: same origin, angles, model, solid */ }
#[test] fn unknown_record_size_is_reported_not_fatal() { /* size 80: props empty, unsupported is Some, Bsp::parse is Ok */ }
#[test] fn prop_type_out_of_range_is_bad_index() {}
#[test] fn no_game_lump_means_no_props() {}
#[test] fn counts_past_the_lump_are_truncated_errors() { /* every truncation of the sub-lump: Err or Ok, never a panic */ }
#[test] fn lockdown_has_real_static_props() {
    let Some(bytes) = real_map() else { return };
    let sp = Bsp::parse(&bytes).unwrap().static_props;
    assert!(sp.unsupported.is_none());
    assert!(sp.props.len() > 100);
    assert!(sp.props.iter().all(|p| p.model.starts_with("models/") && p.model.ends_with(".mdl") && p.origin.is_finite()));
    assert!(sp.props.iter().any(|p| p.solid == PropSolid::Collision));
}
```

Record the real map's prop count, lump version and the ten most common models in the report (they guide Task 12's expectations).

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: all pass; pinned digests unchanged.
- [ ] **Step 5:** Commit: `Read static prop placements`.

---

### Task 10: Model bounds and collision pieces

**Files:**
- Create: `crates/easymesh-core/src/props/mdl.rs`, `props/phy.rs`

**Interfaces:**
- Produces:

```rust
pub struct ModelHeader { pub version: i32, pub checksum: i32, pub hull_min: Vec3, pub hull_max: Vec3, pub view_min: Vec3, pub view_max: Vec3, pub flags: i32 }
pub fn read_model_header(bytes: &[u8]) -> Result<ModelHeader, PropError>;
pub struct ConvexPiece { pub points: Vec<Vec3>, pub triangles: Vec<[u16; 3]> }      // model space, Source units
pub struct Collision { pub checksum: i32, pub solids: Vec<Vec<ConvexPiece>> }       // one list of pieces per solid; static props use solid 0
pub fn read_collision(bytes: &[u8]) -> Result<Collision, PropError>;
#[derive(Debug, thiserror::Error, Clone, PartialEq)] pub enum PropError { NotAModel, UnsupportedModelVersion(i32), Truncated, NotCollision, UnsupportedCollision(&'static str), TooMany(&'static str) }
// test-only writers: write_mdl(hull_min, hull_max, checksum) -> Vec<u8>; write_phy(checksum, solids: &[Vec<ConvexPiece>]) -> Vec<u8>
```

Model header: `studiohdr_t` in `.reference/sdk/src/public/studio.h`: id `IDST`, version, checksum, name (64 bytes), length, eye position, illumination position, hull min, hull max, view box min, view box max, flags. Accept versions 44 to 49.

Collision file: `phyheader_t` in `.reference/sdk/src/public/phyfile.h` (`i32` header size, `i32` id, `i32` solid count, `i32` checksum), then for each solid an `i32` byte size followed by that many bytes. The solid's content is not defined in the fetched SDK; the publicly documented layout (mark unverified against real files) is:
- `VPHY` (4 bytes), `i16` version, `i16` model type, `i32` surface size, 3 x `f32` drag axis areas, `i32` axis map size: 28 bytes. A solid that does not start with `VPHY` is `UnsupportedCollision("legacy solid")`. Model type other than 0 is `UnsupportedCollision("not a convex mesh")`.
- Compact surface header, 48 bytes: 3 x `f32` mass centre, 3 x `f32` rotation inertia, `f32` upper limit radius, `u32` (low 8 bits max deviation, high 24 bits byte size), `i32` offset of the ledge tree root, 3 x `i32` reserved (the last holds `IVPS`).
- Then compact ledges, back to back. Each ledge header is 16 bytes: `i32` point offset (relative to the start of this ledge header), `i32` client data or tree offset, `u32` flags and size (bits 0-1 has-children, bits 2-3 is-compact, bits 8-31 size divided by 16), `i16` triangle count, `i16` reserved. It is followed by `triangle count` triangles of 16 bytes each: `u32` (bits 0-11 triangle index, 12-23 pierce index, 24-30 material index, 31 virtual), then three edges of 4 bytes: `u32` (bits 0-15 start point index, 16-30 opposite edge index, 31 virtual). A triangle's corners are the three edges' start point indices.
- Points are 16 bytes each (3 x `f32` plus 4 bytes padding) at `ledge start + point offset`. The ledges of a solid end where the first ledge's point array begins.
- Units and axes: collision coordinates are metres in the physics engine's frame. Source position = `(x, z, -y) / 0.0254`.

Caps: at most 4,096 solids; at most 8,192 pieces per solid; at most 32,767 triangles per piece; point indices must fall inside the solid; a piece with fewer than 4 distinct finite points or no triangles is dropped (counted, not an error); file size at most `MAX_CONTENT_FILE`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn model_header_reads_back() { /* write_mdl -> hull bounds and checksum equal */ }
#[test] fn wrong_id_or_version_is_refused() { /* NotAModel; UnsupportedModelVersion(37) */ }
#[test] fn every_truncation_of_a_model_is_truncated() {}
#[test] fn a_box_piece_reads_back_in_source_units() {
    /* write_phy with one solid, one piece: a box (-16,-16,0)..(16,16,72); read_collision returns 8 points whose bounds are that box within 1e-3, and 12 triangles */
}
#[test] fn axes_are_converted() { /* a piece with one far point at Source (100, 20, 3): found at (100, 20, 3), not permuted or negated */ }
#[test] fn several_pieces_and_solids_read_back() {}
#[test] fn legacy_and_non_convex_solids_are_unsupported() {}
#[test] fn degenerate_pieces_are_dropped_not_fatal() { /* 3 points; NaN point; zero triangles: other pieces of the solid still returned */ }
#[test] fn point_index_outside_the_solid_is_truncated() {}
#[test] fn every_truncation_and_byte_flip_of_a_collision_file_is_handled() { /* no panic, no allocation beyond the caps */ }
#[test] fn too_many_pieces_is_refused_quickly() {}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement readers and test writers.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Read model bounds and collision pieces`.

---

### Task 11: Convex pieces as brushes

**Files:**
- Create: `crates/easymesh-core/src/props/hull.rs`
- Modify: `crates/easymesh-core/src/collision/brush.rs` (only if a constructor from finished sides is missing)

**Interfaces:**
- Consumes: `ConvexPiece`, `Brush`, `BrushSide`.
- Produces:

```rust
pub struct Placement { pub origin: Vec3, pub angles: Vec3, pub scale: f32 }
pub fn angle_matrix(angles: Vec3) -> glam::Mat3;                       // Source's AngleMatrix: pitch about Y, yaw about Z, roll about X, applied in that convention
pub fn piece_to_brush(piece: &ConvexPiece, at: &Placement, contents: u32) -> Option<Brush>;   // None for a degenerate piece
pub fn box_to_brush(mins: Vec3, maxs: Vec3, at: &Placement, contents: u32) -> Option<Brush>;  // an oriented box (for bounding-box solids)
```

`piece_to_brush` transforms the points (scale, rotate, translate), builds one side per distinct face plane (merge triangles whose planes agree within 1e-3 in normal and 0.01 in distance; outward normals: away from the centroid), then adds bevels so a box sweep against the brush is exact: the six axial planes at the piece's bounds, and for every edge of the piece and each world axis the plane through the edge whose normal is `edge x axis`, kept when all points lie on or behind it (both signs tried), skipping duplicates. Bevel sides carry `bevel: true`. Pieces with more than 512 sides after bevels are replaced by their oriented bounding hull's axial box (`box_to_brush` of the transformed bounds) so one pathological piece cannot dominate tracing; count these.

`angle_matrix` must match the engine's `AngleMatrix` (`mathlib`), read on demand with `git -C .reference/sdk show HEAD:src/mathlib/mathlib_base.cpp`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn unrotated_box_piece_equals_from_box() { /* sweeps against piece_to_brush(box) and Brush::from_box agree exactly on 500 fixed-seed traces */ }
#[test] fn yaw_90_turns_x_into_y() { /* a long box along +X placed with angles (0, 90, 0) blocks a sweep along its new +Y extent and not along +X */ }
#[test] fn pitch_and_roll_follow_the_engine_convention() { /* angle_matrix((90,0,0)) maps +X to -Z; ((0,0,90)) maps +Y to +Z; compare all nine entries with hand-computed values for (30, 45, 60) */ }
#[test] fn scale_and_origin_apply() {}
#[test] fn a_rotated_box_is_swept_exactly() {
    /* 45-degree yawed box, a 32-wide hull sliding past one unit clear of the true outline is not hit; aimed at a face it stops DIST_EPSILON short; compare against brute-force stepping with a static overlap test on 300 fixed-seed traces */
}
#[test] fn a_tetrahedron_gets_edge_bevels() { /* a hull passing just outside a slanted edge is not snagged */ }
#[test] fn degenerate_pieces_give_none() { /* coplanar points; duplicate points; NaN */ }
#[test] fn a_piece_with_too_many_sides_becomes_its_bounding_box() {}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: all pass.
- [ ] **Step 5:** Commit: `Turn convex collision pieces into brushes`.

---

### Task 12: Props in the collision world

**Files:**
- Modify: `crates/easymesh-core/src/props/mod.rs`, `crates/easymesh-core/src/collision/mod.rs`, `crates/easymesh-core/src/collision/entities.rs`, `crates/easymesh-core/src/gen/mod.rs`, `crates/easymesh-core/src/lib.rs`

**Interfaces:**
- Consumes: Tasks 4 to 11.
- Produces:

```rust
pub struct SolidOptions { pub brush_entities: bool /*true*/, pub static_props: bool /*true*/, pub dynamic_props: bool /*true*/, pub loose_props: bool /*false*/ }
#[derive(Clone, Debug, PartialEq)] pub enum SkipReason { ModelNotFound, ModelUnreadable(PropError), CollisionNotFound, CollisionUnreadable(PropError), ChecksumMismatch, NoUsablePieces }
#[derive(Default, Debug)] pub struct LoadReport {
    pub static_props: usize, pub dynamic_props: usize, pub loose_props: usize,     // placed in the world
    pub skipped: Vec<(String /* model */, SkipReason, usize /* how many placements */)>,   // sorted by model
    pub boxed_pieces: usize, pub warnings: Vec<String>,
}
impl World {
    pub fn from_bsp(bsp: &Bsp, opts: &SolidOptions) -> World;                                      // unchanged: no content, so no props
    pub fn from_bsp_with_content(bsp: &Bsp, content: &SearchPath, opts: &SolidOptions) -> (World, LoadReport);
}
```

Which placements become solids:
- **Static props** (`opts.static_props`): every `StaticProp` with `solid != None`. `Collision` uses solid 0 of the model's `.phy`; `BoundingBox` uses the model header's hull box, oriented by the prop's angles.
- **Dynamic props** (`opts.dynamic_props`): entities of class `prop_dynamic` and `prop_dynamic_override` with key `solid` 6 (collision) or 2 (bounding box); `solid` absent counts as 6; `StartDisabled` 1 is skipped. Also `prop_physics*` entities that are frozen at map start (spawnflag 8, "motion disabled").
- **Loose props** (`opts.loose_props`): the remaining `prop_physics`, `prop_physics_multiplayer` and `prop_physics_override` entities. `prop_ragdoll` is never included.
- `prop_door_rotating` is an entity with walk-through class `PropDoor` (its model's collision at the closed position): placed when `dynamic_props` is on, skipped by `TraceFilter::WalkThru` with the door flag, as the reference's `IsEntityWalkable` does for `prop_door*`.

A model is resolved once per distinct name: read `<model>.mdl` and `<model with .phy>` through the search path; a collision checksum different from the model's is `ChecksumMismatch`. Props share the piece list; each placement builds its own brushes. Prop brushes have `CONTENTS_SOLID` and report `Trace.entity` as `Some(index)` for entity props and `None` for static props. Index order: world brushes, displacement triangles, static props (lump order), then entities in entity order (brush entities and entity props interleaved by entity index).

Caps: at most 1,000,000 prop brushes in total; beyond that the remaining placements are skipped with a warning. Model and collision files are read at most once each.

`generate` gains nothing: the caller builds the world. `GenOutput` is unchanged.

- [ ] **Step 1: Write the failing tests** (maps from `MapBuilder::static_prop` and entities; models from `write_mdl` / `write_phy` served by a `DirSource` over a temp dir or a small in-memory test `Source`):

```rust
#[test] fn a_static_prop_blocks_a_trace_where_its_collision_is() {}
#[test] fn without_content_or_with_static_props_off_nothing_blocks() {}
#[test] fn a_bounding_box_prop_uses_the_model_hull_oriented_by_its_angles() {}
#[test] fn a_non_solid_static_prop_is_ignored() {}
#[test] fn a_missing_model_is_reported_once_with_its_count() { /* three placements of one missing model: skipped == [(model, ModelNotFound, 3)] */ }
#[test] fn an_unreadable_collision_file_is_reported_and_others_still_load() {}
#[test] fn a_checksum_mismatch_is_reported() {}
#[test] fn prop_dynamic_is_solid_by_default_and_respects_its_keys() { /* solid 0 -> ignored; StartDisabled 1 -> ignored; dynamic_props off -> ignored */ }
#[test] fn prop_physics_is_ignored_unless_loose_props_is_on_or_it_is_frozen() {}
#[test] fn a_prop_door_blocks_unfiltered_and_passes_walk_thru() {}
#[test] fn entity_props_report_their_entity_and_static_props_do_not() {}
#[test] fn the_map_s_own_packed_model_wins_over_game_content() {}
#[test] fn generating_around_a_pillar_prop_leaves_a_hole_in_the_mesh() {
    /* flat_room with a static prop whose collision is a 64x64x128 box at (50, 50, 0): no area contains (50, 50); without content the flat room is one area */
}
#[test] fn a_low_prop_can_be_stepped_onto() { /* a 16-high slab prop: nodes exist on top of it */ }
#[test] fn default_output_without_props_is_unchanged() { /* the pinned digests, through from_bsp_with_content with an empty SearchPath */ }
#[test] fn lockdown_reports_every_prop_as_missing_without_game_content() {
    let Some(bytes) = real_map() else { return };
    /* empty SearchPath plus the map's pakfile: World builds, report.skipped is non-empty, static_props placed == number resolvable from the pakfile (probably 0); generate still succeeds with the pinned real-map digest */
}
```

- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: all pass; pinned digests and the real-map digest unchanged. Pin a new digest for one prop map (`flat_room` with the pillar prop).
- [ ] **Step 5:** Commit: `Collide with static and dynamic props`.

---

### Task 13: Command line: game folder, prop switches and a props diagnostic

**Files:**
- Modify: `crates/easymesh-cli/src/main.rs`, `crates/easymesh-cli/tests/cli.rs`, `README.md`

**Interfaces:**
- Consumes: `steam::detect`, `GmodInstall`, `ZipSource`, `World::from_bsp_with_content`, `LoadReport`.
- Produces:

```
easymesh-cli generate <MAP.bsp> [existing flags] [--game <GarrysMod folder>] [--no-game] [--no-static-props] [--dynamic-props] [--loose-props]
easymesh-cli props <MAP.bsp> [--game <folder>] [--no-game]
easymesh-cli where
```

- `generate`: without `--game`, the install is detected; if none is found (or `--no-game`), generation proceeds with only the map's own packed files and a stderr line `game content: not found (props without packed models are ignored)`. With content, the search path is the map's packed files first, then the install's. After the summary line, stdout gets `props: <S> static, <D> dynamic, <L> loose` and, if any were skipped, `skipped: <N> props across <M> models (run "easymesh-cli props" for the list)`.
- `props`: prints one line per distinct model, most placements first: `<count>  <static|dynamic|loose>  <ok N pieces | reason>  <model>  [<source name>]`, then totals. It generates nothing. This is the tool for checking the collision reader against a real install.
- `where`: prints the detected Garry's Mod folder, each library, each other game found, and the number of sources in the search path, or what was tried when nothing is found.
- `--game` pointing at a folder that is not a Garry's Mod install is a one-line error.

- [ ] **Step 1: Write the failing tests** (a fake install tree in a temp dir, built with the test writers):

```rust
#[test] fn generate_with_a_game_folder_collides_with_props() { /* flat room with a pillar prop: more than 1 area; stdout has "props: 1 static, 0 dynamic, 0 loose" */ }
#[test] fn no_game_gives_the_plain_mesh_and_says_so() { /* 1 area; stderr contains "game content: not found" */ }
#[test] fn prop_switches_change_what_blocks() { /* --no-static-props: 1 area; --dynamic-props with a prop_dynamic pillar: more than 1; --loose-props with a prop_physics pillar: more than 1; neither flag: 1 area */ }
#[test] fn skipped_props_are_summarised() {}
#[test] fn props_lists_models_with_reasons() { /* one found model with "ok 1 pieces" and one "ModelNotFound"-style reason in plain words */ }
#[test] fn where_reports_the_install_or_what_was_tried() {}
#[test] fn a_wrong_game_folder_is_a_clean_error() {}
#[test] fn existing_generate_tests_still_pass_with_no_game() { /* the Task 16 tests run with --no-game so they never depend on the machine */ }
```

Reasons are printed in plain words (`model not found`, `collision file not found`, `collision file unreadable: legacy solid`, `model and collision do not match`, `no usable collision pieces`).

- [ ] **Step 2:** Run `cargo test -p easymesh-cli`; confirm failure.
- [ ] **Step 3:** Implement. Existing CLI tests gain `--no-game` so they do not pick up a real install on a developer's machine.
- [ ] **Step 4:** Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`. Expected: clean.
- [ ] **Step 5:** Update `README.md` (the three commands, the new flags, how to check props on a real install, the status section). Commit: `Use game content from the command line`.

---

## What the owner checks after this plan

- `easymesh-cli.exe where` finds the Garry's Mod folder and libraries.
- `easymesh-cli.exe props <a map with props>` shows most models as `ok`; any `unreadable` reasons are worth sending back, since the collision reader could only be tested on files built here.
- A generated nav on a map with props leaves holes where the props are, and NPCs path around them.

## Carried forward from execution and review

**Changed during the build (the design document is updated)**
- Entity props (`prop_dynamic`, `prop_physics` and prop doors) are off by default. Valve's generator collides with static props only; `--dynamic-props` and `--loose-props` turn the others on.
- Bounding-box solids are axis-aligned for static props as for entity props (unconfirmed for static props).
- Read failures are counted per content source: a source is dropped for the rest of a map after 8 failed reads, with a warning that names it.

**For the app plan's first tasks**
- Source metadata for the map list: kind (game folder, download, game archive, folder addon, workshop item with id, engine, other game with app id), path and title for each source, in step with the search path.
- Progress and cancel for building the search path and for loading props.
- Move the "picked folder plus detected libraries" logic from the command-line tool into the library; consider accepting the inner `garrysmod` folder when the user picks that.
- `DirSource::list` swallows I/O errors: a permission problem would show an empty map list without explanation.
- Cache directory listings in `DirSource`; build the search path once per session on a worker thread and reuse it.
- Show the `.phy` file's source in the props list when it differs from the model's; split `main.rs` of the command-line tool into modules.

**Needs the owner's real install**
- `easymesh-cli where` finds the game; `easymesh-cli props <map>` shows models as `ok`. Anything reported unreadable is worth sending back: the VPK, workshop addon and model collision readers have only seen files built here, plus the collision data inside one real map.
- GMod's real content order (the `path` console command): this plan puts the game's own archives ahead of addons.
- Whether game or addon folders are linked to another drive (links leading outside a folder are refused, so such models read as not found).
- The mover and door spawnflag values against GMod's own entity definitions.

**Known limits**
- A deliberately hostile map can hold prop loading for about a minute before the read limit stops it.
- Legacy compressed workshop downloads (`.bin`) are not opened; `garrysmod/cache/workshop` is searched instead (unverified).
- Static prop lumps with 80-byte records (other engine branches) are reported as unsupported.
- Only the first solid of a model is used; in the engine a multi-solid `prop_dynamic` collides through bone followers.
- The engine's stair test does see entity props; EasyMesh with the entity switches off does not.

**Test gaps worth closing when the code is next touched**
- Larger maps in the area-building differential test; `TraceFilter::Ground` in the brute-force agreement test; a CRLF case for the KeyValues reader; walking the collision file's ledge tree once real files have been seen.
