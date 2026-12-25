# EasyMesh design

Date: 2026-12-25

## Intent

EasyMesh is a Windows desktop app that generates a Garry's Mod navigation
mesh (`.nav`) for a map (`.bsp`) without launching the game. In-game
`nav_generate` is slow on large maps and ties up the game while it runs.
EasyMesh follows the same method, runs it outside the game on all CPU
cores, and writes a file GMod loads as if it had generated it.

The owner uses navs for NPCs and a navigation addon, so the walkable mesh
is what matters most. Hiding spots, sniper spots and visibility are
secondary.

## Goals

- First launch finds the Garry's Mod install automatically where possible,
  otherwise asks for it. The folder can be changed later.
- Pick a map from a list of installed maps, or browse to any `.bsp`.
- Generate a `.nav` that GMod loads without a version or size warning and
  that behaves like one made by `nav_generate`.
- Noticeably faster than in-game generation.
- Several generation options: three presets up front, every individual
  setting under Advanced.
- A plain, quiet interface.

## Non-goals

- Editing a nav mesh (that stays in-game with `nav_edit`).
- Generating several maps in a queue. One map at a time.
- macOS and Linux builds. Nothing should make them impossible later, but
  only Windows is built, tested and released.
- Code signing. Windows SmartScreen will warn on first run of an unsigned
  build; that is accepted for now.
- Custom start points typed in by hand (the equivalent of
  `nav_mark_walkable`). "Seed all walkable ground" covers the same need.
- Place names (`nav_place_*`). Maps rarely carry them outside CS.

## Anti-goals

- Output that differs from GMod's by default. An untouched run copies
  GMod's behaviour, quirks included. Improvements are opt-in.
- A busy or decorative window: no sidebar, dashboard, cards, gradients or
  marketing copy.
- Results that change with the number of CPU threads. The same map and
  settings must give the same file on any machine.
- Losing an existing `.nav`. It is always backed up before being replaced.

## Constraints

- Rust for the core and app shell, Svelte for the interface (owner's
  choice). The app shell is Tauri 2.
- Windows 10 and 11, x64.
- MIT licence. The method follows Valve's published Source SDK 2013 nav
  generator (`nav_generate.cpp`, `nav_file.cpp`, `nav_area.cpp`,
  `nav_node.cpp`, `nav_ladder.cpp`, `nav_mesh.cpp`). EasyMesh's code is
  written from scratch in Rust; no SDK code is copied into the repo.
- GMod runs its own engine fork. The public SDK is the reference, so
  constants where the SDK has game-specific variants use the generic
  (non-Counter-Strike) values: jump-crouch height 64, death drop 400,
  climb-up height 200. They are listed as things to confirm against a nav
  generated in GMod.
- There is no GMod install in the development environment. Automated
  tests use small maps built for the purpose. The owner checks real
  output in-game.
- Commits go straight to `main`, authored by the owner, with no AI
  attribution.

## Approaches

Three ways to handle collision (deciding whether the player-sized box fits
somewhere), which sets both speed and fidelity:

- **A. Engine-style collision written for EasyMesh.** Sweep the player box
  against map brushes, displacement terrain and prop collision shapes the
  way Source does. Closest to GMod and fastest. Most code to write and
  test.
- **B. Off-the-shelf physics library.** Convert everything to generic
  shapes and use an existing Rust collision library. Less custom code,
  several times slower per check, slightly different at ledges and edges.
- **C. Mix.** Engine-style for brushes, a library for terrain and props.
  Two systems to keep consistent, slower on terrain-heavy maps.

**Chosen: A**, by the owner. Speed and matching GMod are the two things
asked for and A is best at both.

Rejected before the choice: a voxel-based generator (how most modern
navmesh tools work). It is not GMod's method and produces a different
mesh.

## What the owner decided

| Topic | Decision |
|---|---|
| Platform | Windows |
| Use | NPCs and a navigation addon |
| Download | Installer and a portable `.exe`, both |
| Publishing | Only when a version tag (`v*`) is pushed. Every push to `main` still builds and tests. |
| Map list | GMod's maps, addons and workshop, plus maps from other installed Source games, grouped by source |
| Batch | One map at a time |
| Fidelity | Faithful by default; fixes are opt-in switches |
| Options layout | Three presets plus a collapsed Advanced section |
| Existing `.nav` | Back it up, then write the new one. No prompt. |
| Backups | Timestamped: `<map>.nav.2026-12-25_1430.bak`. Nothing is ever overwritten. |
| Exploring order | Same order as GMod, on one core, so areas come out the same shape. Other phases use all cores. |
| Map has no `info_player_start` | Fall back automatically to the map's other spawn types and say so in the summary |
| After generating | Summary plus a top-down preview of the areas, with pan and zoom |
| Theme | Follow Windows, with a button to switch |
| Loose props | Ignored by default; a switch makes them solid |
| Fixed dynamic props | Ignored by default, as GMod's generator does; a switch makes them solid (changed during the build, under "faithful by default") |
| Collision | Engine-style, custom |
| Licence | MIT |

## The app

One window, about 900 by 640, resizable.

```
EasyMesh                    Game: D:\Steam\...\GarrysMod  [Change]  [◐]
──────────────────────────────────────────────────────────────────────
Map   [ Search installed maps…              ]  [Browse…]
      Garry's Mod
        gm_construct                has nav
        gm_bigcity                  no nav
      Workshop
        rp_downtown_v4c             no nav
      Counter-Strike: Source
        de_dust2                    no nav

Preset   (•) Mesh only   ( ) Mesh + hiding spots   ( ) Full
▸ Advanced

Save to  garrysmod/maps/rp_downtown_v4c.nav   [Change]

[ Generate ]
```

While running, the Generate button becomes Cancel and a progress line
shows the phase, a count and elapsed time ("Sampling walkable space,
41,200 nodes, 0:07").

When finished:

```
Done in 0:38      3,412 areas · 9,870 connections · 14 ladders
Saved to D:\...\garrysmod\maps\rp_downtown_v4c.nav   [Open folder]
Previous file kept as rp_downtown_v4c.nav.2026-12-25_1430.bak
12 props skipped: model not found   [Details]

┌─────────────────────────────── preview ───────────────────────────────┐
│  top-down drawing of the areas, drag to pan, wheel to zoom            │
└───────────────────────────────────────────────────────────────────────┘
```

### First launch

EasyMesh looks for GMod through Steam: the Steam install path from the
registry, then each library in `libraryfolders.vdf`, then the folder for
app 4000. If found, it is used and shown in the header. If not, the window
shows a single prompt to pick the folder. A folder is accepted when it
contains `garrysmod/` and the game's content archives. The choice is
saved and can be changed from the header.

### Map list

Sources, each its own group:

- `garrysmod/maps/*.bsp`
- folder addons: `garrysmod/addons/*/maps/*.bsp`
- workshop addons: `.gma` files in `garrysmod/addons/` and in
  `steamapps/workshop/content/4000/*/`, read in place without extracting
- other installed Source games found in the Steam libraries (their loose
  `maps/` folders)

Each row shows whether a `.nav` already exists: loose in
`garrysmod/maps/` or beside the map, or packed inside the map's addon or
the map itself ("has nav (in addon)"). When the source addon or map
carries its own nav, the summary says so, because which file GMod prefers
is not yet confirmed. A search box filters by name. Browse opens any `.bsp`.

### Presets

- **Mesh only** (default). The walkable mesh, connections and area
  flags. Analysis skipped, as with `nav_quicksave 1`.
- **Mesh + hiding spots.** Adds hiding spots and sniper spots.
- **Full.** Everything in-game `nav_generate` does: hiding spots,
  encounter spots, sniper spots, earliest occupy times and visibility.

Choosing a preset sets the Advanced values. Changing an Advanced value
afterwards marks the preset as "Custom".

### Advanced

Defaults are GMod's.

- **Start from:** the map's first `info_player_start` (GMod's
  behaviour). If the map has none, EasyMesh falls back to its other spawn
  types (Counter-Strike team spawns, deathmatch spawns, GMod and TTT
  spawns) and the summary says which was used. Opt-in fix: also seed
  every walkable surface, which catches ground unreachable from a spawn.
- **GMod settings:** slope limit (0.7), slope tolerance (0.1), max area
  size (50), fence and obstacle tops (on), fix up jump areas (on), jump
  connections (on), coplanar slope limit (0.99, and 0.7 on
  displacements), max view distance for visibility (6000).
- **Player size:** half width 16, height 71, crouch height 55, step
  height 18, jump height 41.8, jump-crouch height 64, death drop 400.
- **Solids:** static props (on), brush entities (on; doors, breakables
  and toggle brushes are passable, as in GMod), fixed dynamic props (off),
  loose physics props (off). Valve's generator collides with static
  props only: its main traces skip every prop that is an entity, fixed
  or loose (one check, the stair test, does see them; EasyMesh with the
  switches off does not, a known small difference near entity props). Turning either switch on is an improvement over GMod, so both
  are opt-in. (Found while building; an earlier version of this design
  had fixed dynamic props on.)
- **Analysis:** hiding spots, sniper spots, encounter spots, earliest
  occupy times, visibility, each a switch.
- **Opt-in fix:** clean up tiny isolated areas.
- **Opt-in fix:** find ladders. Valve's published generator only finds
  ladders in Left 4 Dead maps, so an untouched run writes none. With this
  on, EasyMesh makes a ladder from each ladder brush and ladder entity in
  the map, samples from its ends and connects it to the areas at its top
  and bottom. (Found while building; see "To confirm with the owner
  in-game".)
- **Save to:** `garrysmod/maps/` (default), beside the map, or a chosen
  folder.
- **CPU threads:** automatic, or a fixed number.
- **Reset to defaults.**

### Look

System font (Segoe UI Variable on Windows), one accent colour, native-
feeling controls, generous spacing, no icons beyond what a control needs.
Light and dark themes follow Windows by default. The header button cycles
System, Light, Dark and the choice is remembered.

### Errors the window must handle plainly

- The file is not a BSP, or is a version EasyMesh cannot read.
- No spawn points of any type in the map: say so and offer "seed all
  walkable ground".
- The output folder is not writable.
- Prop models that cannot be found: generation continues, the summary
  counts them, Details lists them.
- Cancel leaves no partial `.nav` and does not touch the existing one.

## How it works

1. **Read the map.** Entities, brushes, displacement terrain, static
   props, and the files packed inside the map. Handle compressed lumps.
2. **Find game content.** Prop collision shapes come from model files in
   the map's own packed files, the addon the map came from, GMod's
   content archives and loose files, then other installed Source games.
3. **Build collision.** Brushes, displacement triangles and prop shapes
   in a spatial index, with box sweeps and line traces that honour the
   same content masks and walk-through rules as the game.
4. **Sample walkable space.** From the start point, flood outward on the
   25-unit grid in the same order as the game, testing each step the way
   the game does (ground, step height, slope, head room, crouch). This
   phase runs on one core so the visiting order, and therefore the area
   shapes, match GMod. Collision setup, analysis and visibility use all
   cores.
5. **Create areas.** Merge samples into rectangular areas, square them
   up, connect them, mark jump, crouch, stair and obstacle-top areas, and
   connect ladders if ladder finding is on.
6. **Analyse** (if enabled): hiding spots, encounter spots, sniper spots,
   occupy times, visibility.
7. **Write the nav.** Version 16, sub-version 0, with the map file's size
   in the header so GMod accepts it. Back up any existing file first,
   write to a temporary file, then rename.

Settings (game folder, theme, last-used options, save location) are kept
in the user's app data folder so both the installer and portable builds
share them.

## Build and release

- GitHub Actions on a Windows runner. Every push to `main` runs the tests
  and a build.
- Pushing a tag `v*` builds the installer and the portable `.exe` and
  publishes both on a GitHub Release.
- The installer bootstraps the WebView2 runtime if it is missing. The
  portable build relies on it being present (it is on Windows 11 and
  nearly all Windows 10 machines).

## Order of work

Each step ends with something that can be checked.

1. Core, mesh only: read a map, brush and displacement collision,
   sampling, area creation, nav writer. Driven by a small command-line
   tool and tests on purpose-built maps.
2. Game content: Steam and GMod detection, archive readers, static and
   dynamic prop collision.
3. The app: first launch, map list, presets, Advanced, generate,
   progress, cancel, summary, theme. Includes "seed all walkable ground",
   since the no-spawn error offers it.
4. Windows build and release workflow. First tag once the owner has
   loaded a generated nav in-game.
5. Top-down preview.
6. Analysis: hiding and sniper spots, then encounter spots, occupy times
   and visibility.
7. Opt-in fix: clean up tiny areas.

## Left to the builder

- Crate and folder layout, naming, error types.
- The spatial index and the details of the sweep code.
- How the phases other than sampling are parallelised, as long as output
  does not depend on thread count.
- The exact list of fallback spawn classes.
- How test maps are produced.
- The command-line tool's shape. It exists for testing and is not a
  product feature; it may ship or not.
- How "other installed Source games" are recognised.
- Preview rendering details (colouring by height for stacked floors,
  hover details).
- Which static prop lump versions and BSP versions to support first,
  guided by what GMod itself loads.

## To confirm with the owner in-game

- A generated nav loads with no warning and NPCs path across it.
- Jump-crouch height and death drop match GMod's (compare against a nav
  generated in-game on the same map).
- Area count and coverage are close to GMod's on the same map.
- Which nav GMod loads when a workshop addon ships its own and a loose
  one also exists in `garrysmod/maps/`.
- Whether GMod's own `nav_generate` creates ladders on a map that has
  one. The published SDK does not; if GMod's fork does, ladder finding
  should be on by default.

## Calls made while writing this up (not the owner's decisions)

- The command-line tool exists for testing only.
- Cancel is included, since long runs need a way out.
- "Has nav" also looks inside the map's addon and the map itself.
- "Seed all walkable ground" is built with the app rather than last.
- The first release tag waits until the owner has loaded a generated nav
  in-game.
