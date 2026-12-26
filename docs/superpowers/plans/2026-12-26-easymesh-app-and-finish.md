# EasyMesh App and Finish Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finish EasyMesh: the desktop app (window, map list, presets and Advanced, generate with progress and cancel, summary and top-down preview), the Windows installer and release build, analysis (hiding spots, sniper spots, encounter spots, occupy times, visibility), and the two opt-in fixes (seed all walkable ground, clean up tiny areas).

**Architecture:** The core library gains what the app needs (source metadata, map listing, progress and cancel while loading) and the remaining generator features. A new library crate `easymesh-app` holds all app behaviour (settings, session, jobs, summaries) with no dependency on Tauri, so it is unit-tested like the rest. `src-tauri/` is a thin Tauri 2 shell over it. `ui/` is a Svelte 5 single-page front end that talks to a small backend interface with two implementations: Tauri, and an in-browser mock used for tests and screenshots.

**Tech Stack:** Rust 1.97; Tauri 2 (`tauri`, `tauri-build`, `tauri-plugin-dialog`, `tauri-plugin-opener`); Svelte 5, Vite, TypeScript, Vitest, Playwright; `serde` / `serde_json` in the app crates only; `rayon` in the core for visibility; GitHub Actions on `windows-latest`.

**Spec:** `docs/superpowers/specs/2026-12-25-easymesh-design.md`. This plan covers steps 3 to 7 of its "Order of work" and the follow-ups at the end of `docs/superpowers/plans/2026-12-25-easymesh-content-props.md`.

## Global Constraints

- Everything in the earlier plans' Global Constraints still binds: f32 geometry; the reference SDK is the authority for ported behaviour; port behaviour, never text; no SDK files in the repo; library code never panics or allocates without bound on bad input; output byte-identical across runs and machines; commits authored by `Liam Maundrill <liammaundrill2015@gmail.com>` with no AI attribution, co-author lines or session links.
- **Default output must not change.** With default options (no analysis, no opt-in fixes) the pinned digests in `crates/easymesh-core/tests/generate.rs` and `tests/real_map.rs` pass unchanged after every task.
- An untouched run copies GMod. Anything that goes beyond it is an opt-in switch, off by default.
- The existing `.nav` is never lost: saving goes through `easymesh_core::save::save_replacing`. Cancel or failure leaves nothing new on disk.
- The app never blocks its window: detection, content indexing, map loading and generation run off the UI thread, report progress and can be cancelled.
- Interface: one window, about 900 by 640, resizable (minimum 720 by 520). No sidebar, dashboard, cards, gradients, shadows, emoji or decorative icons. System font stack (`"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`), one accent colour, hairline rules, generous spacing, native-feeling controls, tabular numbers for counts and times. Light and dark themes follow the system by default; a header button cycles System, Light, Dark and the choice is remembered. All text is plain and literal: no marketing copy, no exclamation marks.
- `src-tauri/` is NOT a member of the Cargo workspace (it has its own lock file), so `cargo test --workspace` never needs the front end built.
- Windows 10 and 11, x64. The installer is NSIS; a portable `.exe` is also produced. Releases are published only when a tag `v*` is pushed; every push still builds and tests and attaches the installer, the portable app and the command-line tool to the build run.
- The reference SDK is at `.reference/sdk` (partial clone: read single files with `git -C .reference/sdk show HEAD:<path>`; never run `git grep` there). The real map is at `.reference/maps/dm_lockdown.bsp`.

## Review Focus

1. **Cancel at any moment** (while indexing content, reading a large map from an addon, loading props, sampling, analysing, saving): the job ends promptly, no `.nav`, `.tmp` or `.bak` is left that was not there before, and the app is ready for another run. Tests in Tasks 2 and 3.
2. **A settings file that is missing, corrupt, from a newer version, or naming a game folder that no longer exists**: the app starts with defaults, says what it ignored, and never crashes or loops on first run. Test in Task 2.
3. **A map with no usable start point**: the three cases (no spawn entity; spawn with no ground; nothing walkable) each give their own plain message, and the first two offer "seed all walkable ground". Tests in Tasks 1, 2 and 6.
4. **Analysis on a degenerate mesh** (one area; areas with no connections; thousands of tiny areas; a mesh with ladders only between two areas): no panic, no unbounded time, counts within the file format's limits (255 hiding spots per area, u8 and u16 fields), ids valid. Tests in Tasks 7 to 9.
5. **A map list that is empty, huge, or partly unreadable** (no maps anywhere; 5,000 maps; an addon that fails to open; a maps folder without permission): the window stays responsive, explains what could not be read, and Browse still works. Tests in Tasks 1, 2 and 4.

---

## File Structure

```
crates/easymesh-core/src/
  steam.rs               (modify) picked-folder logic, source metadata, load control
  maps.rs                (create) list installed maps, read a map, nav status, default save path
  content/dir.rs         (modify) cache directory listings
  collision/mod.rs       (modify) load control for prop loading
  gen/options.rs         (modify) AnalysisOptions, seed_all_walkable, clean_tiny_areas, threads
  gen/mod.rs             (modify) error split, Phase::Analyzing, pipeline hooks
  gen/seed.rs            (modify) seed all walkable ground
  gen/cleanup.rs         (create) clean up tiny isolated areas
  gen/analysis/mod.rs    (create) analysis driver
  gen/analysis/hiding.rs (create) hiding and sniper spots
  gen/analysis/encounter.rs (create) spot encounters, earliest occupy times
  gen/analysis/visibility.rs (create) area-to-area visibility
crates/easymesh-app/     (create) settings, options and presets, session, jobs, summary; no Tauri
crates/easymesh-cli/     (modify) presets, analysis and fix flags
src-tauri/               (create) Tauri 2 shell: commands, events, config, icons
ui/                      (create) Svelte 5 front end, mock backend, unit and browser tests
.github/workflows/build.yml (modify) build the app and installer; release on tag
```

---

### Task 1: Library support for the app

**Files:** modify `crates/easymesh-core/src/steam.rs`, `content/dir.rs`, `collision/mod.rs`, `collision/props.rs`, `gen/options.rs`, `gen/mod.rs`, `lib.rs`, `crates/easymesh-cli/src/main.rs`; create `crates/easymesh-core/src/maps.rs`.

**Interfaces (produces):**

```rust
// load control, used while indexing content and loading props
pub enum LoadStep<'a> { OpeningSource { name: &'a str, index: usize, total: usize }, LoadingProps { done: usize, total: usize } }
pub trait LoadControl { fn step(&mut self, _s: LoadStep<'_>) {}  fn cancelled(&self) -> bool { false } }
pub struct NoLoadControl;  impl LoadControl for NoLoadControl {}
pub struct Cancelled;

// steam.rs
pub enum SourceKind { Game, Download, GameArchive, FolderAddon, AddonFile, Workshop { id: u64 }, Engine, OtherGame { app_id: u32, name: &'static str } }
pub struct SourceInfo { pub kind: SourceKind, pub name: String, pub title: Option<String>, pub location: PathBuf }
pub struct Content { pub path: SearchPath, pub sources: Vec<SourceInfo>, pub warnings: Vec<String> }   // sources[i] describes path's i-th source
impl GmodInstall {
    pub fn with_libraries(root: PathBuf, detected: &Detection) -> Option<GmodInstall>;   // the picked-folder logic moved from the CLI; also accepts the inner `garrysmod` folder
    pub fn content(&self, ctl: &mut dyn LoadControl) -> Result<Content, Cancelled>;      // search_path() becomes a wrapper over this
}

// maps.rs
pub enum MapGroup { Game, Addon(String), Workshop { id: u64, title: String }, OtherGame(&'static str), File }
pub enum MapOrigin { File(PathBuf), Source { index: usize, path: ContentPath } }
pub enum NavStatus { None, Loose(PathBuf), BesideMap(PathBuf), InSource, InMap }
pub struct MapEntry { pub name: String, pub group: MapGroup, pub origin: MapOrigin, pub size: Option<u64>, pub nav: NavStatus }
pub fn list_maps(install: &GmodInstall, content: &Content) -> (Vec<MapEntry>, Vec<String>);   // sorted by group order then name; warnings for folders that could not be listed
pub fn entry_for_file(path: &Path, install: Option<&GmodInstall>) -> MapEntry;                // for Browse
pub const MAX_MAP_FILE: u64 = 2 * 1024 * 1024 * 1024;
pub fn read_map(entry: &MapEntry, content: Option<&Content>) -> Result<Vec<u8>, MapReadError>;
pub fn content_for_map(bsp: &Bsp, entry: &MapEntry, content: Option<&Content>) -> (SearchPath, Option<String>);   // packed files, then the map's own addon, then the rest
pub fn default_nav_path(install: Option<&GmodInstall>, entry: &MapEntry) -> PathBuf;          // <gmod>/garrysmod/maps/<name>.nav, else beside a file map
impl World { pub fn from_bsp_with_content_ctl(bsp: &Bsp, content: &SearchPath, opts: &SolidOptions, ctl: &mut dyn LoadControl) -> Result<(World, LoadReport), Cancelled>; }

// gen/options.rs
pub struct AnalysisOptions { pub hiding_spots: bool, pub sniper_spots: bool, pub encounter_spots: bool, pub occupy_times: bool, pub visibility: bool }   // all false by default
// GenOptions gains: pub analysis: AnalysisOptions, pub seed_all_walkable: bool /*false*/, pub clean_tiny_areas: bool /*false*/, pub threads: usize /*0 = automatic*/, pub max_view_distance: f32 /*6000*/
// gen/mod.rs
pub enum GenError { NoSpawn, SpawnWithoutGround { class: String }, NoAreas, Cancelled, InvalidOptions(String), TooLarge, Invalid(NavError) }   // NoSeed is replaced by the first three
pub enum Phase { Sampling, CreatingAreas, Analyzing, Finishing }
```

In this task the new `GenOptions` fields exist and are validated but do nothing yet (Tasks 6 to 9 give them behaviour); `Phase::Analyzing` is defined but not reported. Nav status rules: `Loose` when `garrysmod/maps/<name>.nav` exists; `BesideMap` when a `.nav` sits next to a file map; `InSource` when the map's own source holds `maps/<name>.nav`; `InMap` when the map's packed files hold it (checked lazily: `list_maps` reports `InSource` or the loose states only, since opening every map would be slow; `InMap` is set by `content_for_map`'s caller after parsing). `DirSource` caches each directory's listing for its lifetime behind a mutex. `list_maps` must list 5,000 maps over 300 sources in well under a second (measure and report).

- [ ] **Step 1:** Write failing tests: source metadata lines up with the search path and names each kind; `with_libraries` for a picked folder, the inner `garrysmod` folder and a wrong folder; `content` reports each source to the control and stops with `Cancelled` when asked; `list_maps` over a fake install with a game map, a folder-addon map, two workshop maps (titles shown), a Counter-Strike: Source map, a loose nav and an in-addon nav; a maps folder that cannot be listed gives a warning; `read_map` from a file and from inside a `.gma` (and refuses over the cap); `content_for_map` order (packed, own addon, rest) shown by which copy of a model wins; `default_nav_path`; prop loading stops when cancelled and reports progress; the three start-point errors (no spawn entity, spawn over the void with `spawn_fallback` off, a spawn whose surroundings yield no areas); the CLI prints a distinct line for each.
- [ ] **Step 2:** Run them; confirm failure.
- [ ] **Step 3:** Implement. Move the CLI's `install_at` logic into `GmodInstall::with_libraries` and make the CLI use it and the new errors.
- [ ] **Step 4:** `cargo test --workspace` and clippy clean; pinned digests unchanged.
- [ ] **Step 5:** Commit: `Give the library what the app needs: sources, maps and load control`.

---

### Task 2: The app library

**Files:** create `crates/easymesh-app/` (`Cargo.toml`, `src/lib.rs`, `settings.rs`, `options.rs`, `session.rs`, `job.rs`, `summary.rs`); modify workspace `Cargo.toml`.

**Interfaces (produces; every type that crosses to the UI derives `serde::Serialize` / `Deserialize` with `camelCase` field names):**

```rust
pub enum Theme { System, Light, Dark }
pub enum Preset { MeshOnly, HidingSpots, Full, Custom }
pub enum SaveTo { GameMaps, BesideMap, Folder(PathBuf) }
pub struct Options { /* every Advanced value: seed_all_walkable, slope_limit, slope_tolerance, area_max_size, fence_tops, fixup_jump_areas, jump_connections,
                        coplanar_slope_limit, coplanar_slope_limit_displacement, max_view_distance, hull numbers, static_props, brush_entities, dynamic_props, loose_props,
                        hiding_spots, sniper_spots, encounter_spots, occupy_times, visibility, clean_tiny_areas, ladders, spawn_fallback, threads */ }
impl Options { pub fn for_preset(p: Preset) -> Options; pub fn preset(&self) -> Preset; pub fn to_core(&self) -> Result<(GenOptions, SolidOptions), String>; }
pub struct Settings { pub game_folder: Option<PathBuf>, pub theme: Theme, pub options: Options, pub save_to: SaveTo }
pub fn load_settings(dir: &Path) -> (Settings, Vec<String>);          // never fails: defaults plus notes about what was ignored
pub fn save_settings(dir: &Path, s: &Settings) -> std::io::Result<()>; // temp file then rename

pub struct MapRow { pub id: u32, pub name: String, pub group: String, pub nav: String /* "", "has nav", "has nav (in addon)" */, pub size: Option<u64> }
pub struct SessionView { pub game_folder: Option<String>, pub looked_in: Vec<String>, pub maps: Vec<MapRow>, pub warnings: Vec<String>, pub other_games: Vec<String> }
pub struct Session;   // owns detection, Content and the map list
impl Session {
    pub fn open(settings: &Settings, ctl: &mut dyn LoadControl) -> Result<Session, Cancelled>;   // detect, or use settings.game_folder; index content; list maps
    pub fn view(&self) -> SessionView;
    pub fn add_file(&mut self, path: &Path) -> MapRow;                 // Browse
    pub fn save_path(&self, map: u32, save_to: &SaveTo) -> Option<PathBuf>;
}

pub enum Stage { ReadingMap, LoadingContent, LoadingProps, Sampling, CreatingAreas, Analyzing, Saving }
pub struct Progress { pub stage: Stage, pub current: u64, pub total: Option<u64>, pub seconds: f32 }
pub struct AreaRect { pub x0: f32, pub y0: f32, pub x1: f32, pub y1: f32, pub z: f32, pub flags: u32 }
pub struct SkippedModel { pub model: String, pub reason: String, pub count: usize }
pub struct Summary { pub areas: usize, pub connections: usize, pub ladders: usize, pub nodes: usize, pub hiding_spots: usize, pub seconds: f32,
                     pub saved_to: String, pub backup: Option<String>, pub started_from: Option<String>,
                     pub props: [usize; 3], pub skipped: Vec<SkippedModel>, pub warnings: Vec<String>, pub preview: Vec<AreaRect>, pub bounds: [f32; 4] }
pub enum JobError { NoSpawn, SpawnWithoutGround, NoAreas, Cancelled, Failed(String) }       // serialised as { kind, message }
pub fn run_job(session: &Session, map: u32, options: &Options, save_to: &SaveTo, stamp: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(Progress)) -> Result<Summary, JobError>;
```

Presets: `MeshOnly` = defaults; `HidingSpots` = hiding and sniper spots; `Full` = all five analysis switches. `preset()` returns the preset whose options equal the current ones, else `Custom`. `run_job` is synchronous (the shell runs it on a thread); it polls `cancel` at every progress point and through the library's controls, saves with `save_replacing`, and builds the preview from the final mesh (one rectangle per area, `z` the mean corner height). Progress is throttled to at most 20 reports a second. Messages are plain sentences.

- [ ] **Step 1:** Write failing tests (fake installs from the core's test-support writers): settings round trip; missing file gives defaults silently; corrupt JSON, unknown fields, a wrong type for one field, and a game folder that no longer exists each give defaults for that part plus a note; `for_preset` and `preset` agree for the three presets and report `Custom` after any single change; `to_core` rejects out-of-range values with the library's message; `Session::open` on a fake install lists maps with groups and nav status, and with no install gives `looked_in`; `add_file`; `save_path` for each `SaveTo`; `run_job` on the flat room writes a nav, returns a summary with one preview rectangle and the right counts, and a second run reports the backup; a prop map reports props and skipped models; cancelling at each stage (a counter in the progress callback sets the flag at the Nth call, for N from 1 to the total) returns `Cancelled` and leaves the directory exactly as it was; each start-point error maps to its `JobError`; a 5,000-map session view builds in under a second.
- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --workspace` and clippy clean.
- [ ] **Step 5:** Commit: `Add the app library: settings, session and jobs`.

---

### Task 3: The Tauri shell

**Files:** create `src-tauri/` (`Cargo.toml`, `build.rs`, `tauri.conf.json`, `capabilities/default.json`, `icons/`, `src/main.rs`, `src/commands.rs`, `src/state.rs`); `scripts/make-icons.mjs`.

**Interfaces (produces; command names are what the front end calls):**

- `load() -> { settings, session, notes }`: read settings, open the session (off the main thread), return both.
- `set_game_folder(path | null) -> session`; `refresh() -> session`; `pick_game_folder() -> path | null`; `pick_map_file() -> path | null`; `pick_folder() -> path | null` (native dialogs).
- `add_map_file(path) -> MapRow`; `save_settings(settings)`; `save_path(map, saveTo) -> string | null`.
- `generate(map, options, saveTo)`: starts a job on a worker thread; emits `progress` events (`Progress`) and one `finished` event (`{ ok: Summary } | { error: { kind, message } }`). `cancel()`. Only one job at a time; a second `generate` while one runs is refused.
- `open_folder(path)`: opens the folder containing a file.
- `session_progress` events while a session is being opened (`{ name, index, total }`).

Config: product name `EasyMesh`, identifier `io.github.imliamxo.easymesh`, version from the workspace (`0.1.0`), one window titled `EasyMesh`, 900 x 640, minimum 720 x 520, `frontendDist` `../ui/dist`, `devUrl` `http://localhost:5173`, bundle target `nsis`, WebView2 install mode `downloadBootstrapper`. No remote content, no shell access, capabilities limited to the dialog and opener plugins and events. Settings live in the app config directory. The backup stamp is local time formatted `YYYY-MM-DD_HHMM`. Icons come from `scripts/make-icons.mjs`, which draws the icon as SVG (a dark rounded square holding a few plain rectangles of different sizes in the accent colour, like a mesh seen from above), rasterises it with the installed Playwright Chromium and runs `tauri icon`.

- [ ] **Step 1:** Write failing tests for `state.rs`: the job slot refuses a second job and frees itself on finish, error and cancel; the stamp format; command argument parsing for `saveTo`.
- [ ] **Step 2:** Implement. The shell holds no logic beyond threading, events and dialogs.
- [ ] **Step 3:** Build here: `npm --prefix ui run build` (Task 4 may still be a stub: a placeholder `ui/dist/index.html` is enough for this task), then `cargo build --manifest-path src-tauri/Cargo.toml`; run the unit tests; `cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`; and `cargo check --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu` if it works without extra tooling (report if not).
- [ ] **Step 4:** Commit: `Add the Tauri shell`.

---

### Task 4: The interface

**Files:** create `ui/` (`package.json`, `vite.config.ts`, `tsconfig.json`, `index.html`, `src/main.ts`, `src/App.svelte`, `src/app.css`, `src/lib/backend.ts`, `src/lib/backend.tauri.ts`, `src/lib/backend.mock.ts`, `src/lib/types.ts`, `src/lib/state.svelte.ts`, `src/lib/format.ts`, components `Header`, `FirstRun`, `MapPicker`, `Presets`, `Advanced`, `SaveTo`, `RunBar`, `Result`, `Preview`, `Details`), unit tests beside the modules, `tests/app.spec.ts` (Playwright).

**Behaviour (the window, top to bottom):**

- **Header:** `EasyMesh`; the game folder (middle-truncated) with `Change`; a theme button that cycles System, Light, Dark.
- **First run / not found:** in place of the map list: `Garry's Mod was not found.` with `Choose folder…`, the list of places looked in behind a `Where I looked` disclosure, and the note that a map file can still be opened with Browse.
- **Map:** a search box, `Browse…`, `Refresh`, and a list grouped by source (group heading, then rows of name and nav status). Typing filters by substring, case-insensitive; arrow keys move, Enter selects. The list is virtualised or windowed so 5,000 rows stay smooth. One row is selected at a time. Warnings from the session appear as one quiet line with a `Details` disclosure.
- **Preset:** three radio choices (`Mesh only`, `Mesh + hiding spots`, `Full`); shows `Custom` when Advanced values no longer match a preset.
- **Advanced:** collapsed by default; groups `Start from`, `GMod settings`, `Player size`, `Solids`, `Analysis`, `Fixes`, `Performance`; each field with its unit or meaning in a short label; values that differ from GMod's defaults are marked; `Reset to defaults`. Invalid values show the library's message under the field and disable Generate.
- **Save to:** the resolved path, with a choice of `garrysmod/maps`, `Next to the map`, `Choose folder…`.
- **Run bar:** `Generate` (disabled with a reason when no map is selected or a value is invalid). While running: `Cancel`, the stage in words, a count and elapsed time (`Sampling walkable space · 41,200 nodes · 0:07`), and a thin determinate or indeterminate bar.
- **Result:** `Done in 0:38`, counts (`3,412 areas · 9,870 connections · 14 ladders`), `Saved to <path>` with `Open folder`, `Previous file kept as <name>`, `Started from <class> (the map has no info_player_start)`, props line, `<N> props skipped: model not found` with `Details` (a table of model, reason, count), warnings. Errors replace the result with one sentence; for the two start-point cases with a button `Generate from all walkable ground` that turns that option on and runs again.
- **Preview:** a canvas drawing every area as a rectangle from above, coloured along one ramp by height, hairline outlines, stairs and crouch areas tinted; drag to pan, wheel to zoom about the pointer, double-click to fit; hovering shows the area's size and height. Handles 50,000 rectangles (draw only what is on screen; redraw on animation frame).

State lives in one `state.svelte.ts` store built on runes; components are presentational. The mock backend returns a realistic session (several groups, 300 maps, some with navs), simulates progress over a few seconds, supports cancel, returns a summary with a few thousand preview rectangles laid out like a real map, and can be told through the query string to start in each special state (`?state=notfound`, `?state=empty`, `?state=error-nospawn`, `?state=many`, `?state=running`, `?state=done`).

- [ ] **Step 1:** Write failing unit tests (Vitest): `format.ts` (durations, thousands separators, middle truncation, byte sizes); preset logic mirrored from the app library's rules (a table shared as JSON fixture: options → preset); map filtering and grouping; preview transforms (fit, zoom about a point, hit test); the store's transitions (idle → running → done / error / cancelled; a second generate refused; cancel while running).
- [ ] **Step 2:** Implement the store, backend interface, mock, then components and styles.
- [ ] **Step 3:** Playwright against the built front end with the mock (`npm run build && npx playwright test`, `--trace off`): one test per special state, each asserting the visible text for that state, keyboard selection in the map list, Advanced marking a changed value and showing `Custom`, the cancel flow returning to idle, and the preview canvas being non-blank after `done`. Each test saves a screenshot under `ui/test-results/` in light and dark (not committed).
- [ ] **Step 4:** `npm run check` (svelte-check, tsc) clean; unit tests and Playwright pass.
- [ ] **Step 5:** Commit: `Add the interface`.

---

### Task 5: Windows build, installer and release

**Files:** modify `.github/workflows/build.yml`, `README.md`; create `.github/workflows/release.yml` only if one file cannot express both.

**Behaviour:** on every push to `main` (and manual runs): set up Node, `npm ci` and build `ui/`, run the front-end unit tests, fetch the reference map, `cargo test --workspace` (with the real map required), build the command-line tool, build the app with `npx tauri build` (NSIS installer and the bare `.exe`), run the shell's unit tests, and upload three artifacts: `easymesh-setup` (the installer), `easymesh-portable` (the app `.exe`), `easymesh-cli-windows`. On a tag `v*`: the same build, then create a GitHub Release for the tag with the three files (`gh release create`, using the workflow token with `contents: write` on that job only), marked as a pre-release when the tag has a suffix (`v0.1.0-rc1`). Cache cargo and npm downloads keyed on the lock files. The README gains "Download" (Releases for tagged versions; the Actions artifacts for the latest build), "Using the app" and "Building from source" sections.

- [ ] **Step 1:** Write the workflow; validate its YAML and expressions by reading them against the Actions documentation you know; keep third-party actions to `actions/checkout`, `actions/setup-node`, `actions/cache`, `actions/upload-artifact`.
- [ ] **Step 2:** Commit: `Build the app and installer on Windows; release on tags`. The controller pushes and watches the run; failures come back to this task.

---

### Task 6: Seed all walkable ground, and clean up tiny areas

**Files:** modify `crates/easymesh-core/src/gen/seed.rs`, `gen/mod.rs`; create `gen/cleanup.rs`.

**Behaviour:** both are EasyMesh's own opt-in fixes (the reference has neither), off by default and documented as such in code.

- `seed_all_walkable`: after the normal seed (if any), add seeds found by scanning the world: over the XY bounds of every world brush and displacement that has an upward face (normal z at least `slope_limit`, not sky), at grid positions every 100 units snapped to the 25-unit grid, drop the generator's ground search from just above that surface; keep a position when ground is found within 2 units of the surface it came from, the standing or crouching hull fits there, and no kept seed already has the same snapped XY within 18 units of height. Seeds are ordered by (z, y, x) after the normal seed so the result is deterministic. At most 200,000 candidate positions are tried (named constant); beyond that, the scan coarsens its grid by doubling until it fits. With this option on, a map with no spawn entity generates instead of returning `NoSpawn`.
- `clean_tiny_areas`: after all area passes and before analysis, find groups of areas joined by connections in either direction or by ladders; remove every group other than the largest whose total XY area is under 10,000 square units (named constant), fixing every connection and ladder reference. Removed counts go in `Stats` (`removed_areas`).

- [ ] **Step 1:** Write failing tests: a room split by a full-height wall with the spawn on one side: default covers one side, `seed_all_walkable` covers both; a rooftop reachable only by this option is included; no spawn entity plus the option generates; seeds are identical across two runs and independent of brush order within ties; the candidate cap coarsens instead of running long (inject a small cap); sky surfaces are not seeded; default output unchanged (digests). For cleanup: an island of two cells is removed and the main mesh keeps exact ids and connections; an island over the limit stays; a group joined only by a ladder counts as joined; nothing dangling (`validate`); default output unchanged.
- [ ] **Step 2:** Run; confirm failure. **Step 3:** Implement. **Step 4:** `cargo test --workspace`, clippy clean. **Step 5:** Commit: `Add the two opt-in fixes: seed all walkable ground, clean up tiny areas`.

---

### Task 7: Hiding spots and sniper spots

**Files:** create `crates/easymesh-core/src/gen/analysis/mod.rs`, `analysis/hiding.rs`; modify `gen/mod.rs`, `nav/mod.rs` if a field is missing.

**Behaviour:** port `CNavArea::ComputeHidingSpots`, `CNavArea::ComputeSniperSpots`, `ClassifySniperSpot`, the `HidingSpot` flags and id assignment, and the helpers they call, from `nav_area.cpp` and `nav_mesh.cpp` (read the functions; they are the authority, including what they do under `nav_quicksave`). The analysis driver runs after area creation (and after `clean_tiny_areas`), in the reference's order of analysis states (`UpdateGeneration` in `nav_generate.cpp`): hiding spots, encounter spots, sniper spots, visibility, earliest occupy times; each is run only when its switch is on. `Phase::Analyzing` is reported with `current` = areas done and `total` = areas times the number of enabled steps; cancel is polled at least every 256 areas. `NavMesh.analyzed` is written as the reference would for the steps that ran (read where `m_isAnalyzed` is set and what `nav_quicksave` changes). Spot ids are global and start at 1; at most 255 hiding spots per area are written (the reference truncates): encounter data must never refer to a spot that was cut. `validate` gains: hiding spot ids unique and non-zero.

- [ ] **Step 1:** Write failing tests on purpose-built maps: a room with a pillar has corner spots where the reference's corner rules put them (derive positions by hand from the functions and assert them exactly); an open floor far from walls has none; flags (in cover, sniper spot kinds, exposed) on a map with a high ledge overlooking a long floor; spot ids unique and sequential in area order; two runs identical; default options produce no spots and the pinned digests; a mesh of 3,000 tiny areas finishes and respects the 255 limit; cancel during analysis returns `Cancelled`.
- [ ] **Step 2:** Run; confirm failure. **Step 3:** Implement. **Step 4:** `cargo test --workspace`, clippy clean. **Step 5:** Commit: `Compute hiding and sniper spots`.

---

### Task 8: Encounter spots and earliest occupy times

**Files:** create `crates/easymesh-core/src/gen/analysis/encounter.rs`; modify `analysis/mod.rs`.

**Behaviour:** port `CNavArea::ComputeSpotEncounters`, `CNavArea::AddSpotEncounters` and what they call (`ComputePortal`, `ComputeClosestPointInPortal`, the spot-visibility test, the ordering by parametric distance) and `CNavArea::ComputeEarliestOccupyTimes` with the path-cost search it uses, following exactly what the non-Counter-Strike build does (check every `#ifdef`; where the generic build does nothing, EasyMesh writes the same defaults: say so in the report). Encounters need hiding spots: `GenOptions::validate` rejects `encounter_spots` without `hiding_spots` with a plain message, and the app's presets never produce that combination. Limits: 255 spots per encounter (u8), `t` stored as a byte as the reference does.

- [ ] **Step 1:** Write failing tests: a corridor with a side room produces an encounter on the corridor area from one end to the other listing the side room's spots in order along the path (positions and order derived by hand); areas with fewer than two connections have no encounters; every encounter's area ids and spot ids exist (`validate` gains these checks and rejects `from`/`to` of 0 and unknown spot ids); occupy times on a two-room map against hand-computed path lengths at the reference's speed, or the generic build's defaults if that is what it writes; two runs identical; default output unchanged; cancel works.
- [ ] **Step 2:** Run; confirm failure. **Step 3:** Implement. **Step 4:** `cargo test --workspace`, clippy clean. **Step 5:** Commit: `Compute encounter spots and earliest occupy times`.

---

### Task 9: Visibility

**Files:** create `crates/easymesh-core/src/gen/analysis/visibility.rs`; modify `analysis/mod.rs`, `Cargo.toml` (`rayon`), `bsp` if the map's visibility lump is needed.

**Behaviour:** port `CNavArea::ComputeVisibilityToMesh`, `IsPotentiallyVisible` / the area-to-area sampling it uses, `CNavMesh::BeginVisibilityComputations` / `EndVisibilityComputations`, the "inherit visibility from" compression with `nav_max_vis_delta_list_length` (64), `nav_max_view_distance` (= `opts.max_view_distance`, default 6000) and `nav_potentially_visible_dot_tolerance`, from `nav_area.cpp` and `nav_mesh.cpp`. If the reference consults the engine's PVS, read the map's visibility lump and reproduce that test; if the lump is absent, treat everything as potentially visible, as the engine does without vis data (verify). Per-area work runs in parallel with `rayon` (pool size `opts.threads`, 0 = automatic) but results are assembled in area order so the output is identical for any thread count; the compression pass that depends on earlier areas runs in the reference's order. Visibility attribute bits as the reference writes them.

- [ ] **Step 1:** Write failing tests: two rooms joined by a doorway: areas in line with the door see across, areas beside it do not (exact sets derived by hand); a wall between two areas blocks; beyond `max_view_distance` nothing is listed; the inherit-from compression produces the same expanded sets as the uncompressed data (expand and compare) and never chains more than the reference allows; thread counts 1, 2 and 8 give identical nav bytes; default output unchanged; a 2,000-area mesh completes and cancel during visibility returns promptly; `validate` covers visible-area ids and the inherit id.
- [ ] **Step 2:** Run; confirm failure. **Step 3:** Implement. **Step 4:** `cargo test --workspace`, clippy clean; in release mode time Full analysis on dm_lockdown and on a 20,000-area synthetic map and report. **Step 5:** Commit: `Compute area visibility`.

---

### Task 10: Command line for analysis and fixes

**Files:** modify `crates/easymesh-cli/src/main.rs`, `tests/cli.rs`, `README.md`.

**Behaviour:** `generate` gains `--preset <mesh|hiding|full>` (default `mesh`), individual switches `--hiding-spots`, `--sniper-spots`, `--encounter-spots`, `--occupy-times`, `--visibility`, `--max-view-distance <F>`, `--seed-all`, `--clean-tiny-areas`, `--threads <N>`. The summary gains `hiding spots: <N>` and `removed: <N> tiny areas` lines when non-zero, and analysis progress on stderr. `info` prints hiding spot, encounter and visibility counts and the analysed flag.

- [ ] **Step 1:** Failing tests for each flag's effect on a small map, the preset mapping, an invalid combination's message, and `info` on an analysed file. **Step 2:** Implement. **Step 3:** `cargo test --workspace`, clippy clean. **Step 4:** Update README. Commit: `Add presets, analysis and fixes to the command line`.

---

## Execution order

Task 1 is done in two parts so that work can run side by side: **1a** (the `GenOptions` / `GenError` / `Phase` changes, the file-format checks for analysis data, and an analysis driver with empty steps wired into the pipeline) and **1b** (everything else in Task 1). After 1a: Tasks 6, 7 then 8, and 9 each run in their own git worktree and are brought onto `main` in that order; 1b then 2 then 3 run on `main`; Task 4 runs alongside from the start. Tasks 5 and 10 follow.

## After the tasks

- Wire the app's presets to the finished analysis (nothing to change if Tasks 2 and 7 to 9 kept to the interfaces; verify with one end-to-end app-library test per preset).
- Whole-plan review, one fix wave, re-review.
- The release workflow is proven by a manual run that builds the release files without publishing. Publishing (pushing a tag `v0.1.0`) is the owner's call: the design says the first tag comes after a nav has been loaded in the game.

---

## Carried forward from execution and review

**Changed during the build (the design document is updated)**
- The presets are "Same as GMod" (default: hiding spots and visibility, marked as analysed), "Mesh only" and "Full" (adds sniper and encounter spots). The published source always computes hiding spots and visibility, and `nav_quicksave`, 1 by default there, skips only the other two; this plan had taken "Mesh only" for what GMod does. The command line has the same presets (`gmod`, `mesh`, `full`). `GenOptions::default()` in the library stays without analysis.
- Earliest occupy times are always 0.0, as the reference writes outside Counter-Strike, and have no switch. The first plan's 120.0 was a mistake; correcting it changed every pinned digest once. On the real map only those numbers differ between the old and new files.
- Light intensity is not computed: it needs the engine's lighting. Areas keep 1.0.
- Hiding spot ids start at 1, since 0 means "no spot" in the file.
- Starting from all walkable ground leaves out candidates in solid leaves (the outside of a sealed map) and in the map area of a `sky_camera` that has no spawn (the 3D skybox).
- Analysis needed faster long traces: the trace index now skips boxes that a line misses, with results identical to before. The core is optimised in test builds too.
- Visibility fails with a message above 512,000,000 bytes of lists, and does not use a map's visibility data that is damaged so that looking things up in it takes too long.
- The settings, a running job and its result survive the page being loaded again, and closing the window cancels a job and saves the settings first.
- The real app is driven end to end on Linux and, in every build, on Windows.
- The installer, the portable app and the command-line tool are attached to every build. No version was published: the first `v*` tag waits for the owner's check in the game.

**Needs the owner's real install or the game**
- Load a generated nav in the game (`sv_cheats 1`, `nav_edit 1`): no warning, NPCs path across it. Compare area count and coverage with one from `nav_generate` on the same map.
- `easymesh-cli where` finds the game, and `easymesh-cli props <map>` shows models as `ok`. The VPK, workshop addon and model collision readers have still only seen files built here, plus the collision data inside one real map.
- The console says what `nav_quicksave` is by default in GMod (the default preset assumes 1), and `path` gives the real order of the content.
- Which nav GMod loads if an addon has one and there is another in `garrysmod/maps/`. The summary only says that there are two.
- Whether GMod's `nav_generate` makes ladders. If it does, finding them should be on by default.
- The installer on a real Windows 10 or 11 desktop: installing, the start menu, uninstalling, fetching WebView2 where it is missing. Then the app as an ordinary user, with display scaling other than 100 %, with folders whose names are not ASCII, and with a Steam that is found through the registry. CI covers none of these.
- A map with a 3D skybox and "Also start from all walkable ground": the rule has only been tested on maps built here, as the real test map has no `sky_camera`.

**Before the first version**
- The app, its installer and the crates have version 0.1.0 (`Cargo.toml`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `ui/package.json`). The repository already has a tag `0.2.0`, on a commit from before the app. It has no `v`, so it published nothing. Choose the first version with that in mind, and set it in those files.
- The workflow's publishing job has never run, since only a `v*` tag starts it.

**Known limits**
- The engine's side of the visibility data (PVS) is not in the published source. How EasyMesh reads it is the most defensible reading, not a verified one.
- Large open maps with very many small areas can go over the visibility limit: a made-up floor with 20,164 areas does, one with 19,961 does not.
- Maps without visibility data take longer: 38,062 areas in rooms took 17 minutes on one thread.
- Reading a map, parsing it, building the trace index and the first look for Steam cannot be interrupted. Cancel takes effect right after them.
- In a map that leaks, starting from all walkable ground covers the outside too. A closed-off place narrower than about 130 units can be missed.
- "Has nav" in the list is as of the last time the maps were read.
- The previous plan's limits on content still hold: compressed `.bin` workshop downloads, links that lead outside a folder, static prop lumps with 80-byte records, models with more than one solid.

**Follow-ups not done**
- "Open folder" on Windows opens the right folder, but the first click may not select the file. Seen on the CI machine; the known workaround could open two windows.
- Boxed collision pieces are not mentioned in the app's result, only by `easymesh-cli props`.
- The app's result does not give the size of the file or warn that it is large.
- Whether a page being reloaded is stopped by the keys in WebView2 itself was only tested with simulated key presses. If one got through, the page recovers.
- The limits of options are written twice, in the core and in `ui/src/lib/options.ts`. The core has the last word, but the two have to be changed together.
- `main.rs` of the command-line tool is still one file.
