# EasyMesh design

Date: 2026-12-25

## Intent

EasyMesh is a Windows desktop app that generates a Garry's Mod navigation
mesh (`.nav`) for a map (`.bsp`) without launching the game. In-game
`nav_generate` is slow on large maps and ties up the game while it runs.
EasyMesh follows the same method, runs it outside the game, uses all CPU
cores for the slow parts, and writes a file meant for GMod to load as if it
had generated it. (No file has been loaded in the game yet; see "To confirm
with the owner in-game".)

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
- macOS and Linux releases. Everything also builds and runs on Linux, where
  most of the tests were developed, but only Windows is released.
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
| Publishing | Only when a version tag (`v0.3.0` or `0.3.0`) is pushed. Every push to `main` still builds and tests. (Pushes that change only documents are left out, since they cannot change the build.) |
| Map list | GMod's maps, addons and workshop, plus maps from other installed Source games, grouped by source (each addon and workshop item is its own group, so that maps of one name can be told apart) |
| Batch | One map at a time |
| Fidelity | Faithful by default; fixes are opt-in switches. (So the default preset does what `nav_generate` does, analysis included; an earlier version of this design had "Mesh only" as the default.) |
| Options layout | Three presets plus a collapsed Advanced section |
| Existing `.nav` | Back it up, then write the new one. No prompt. |
| Backups | Timestamped: `<map>.nav.2026-12-25_1430.bak`. Nothing is ever overwritten. |
| Exploring order | Same order as GMod, on one core, so areas come out the same shape. Other phases use all cores. (In the end only analysis does: making the areas is quick, 0.4 s on the real test map.) |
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
EasyMesh        Game folder D:\Steam\...\GarrysMod  Change      Theme: System
──────────────────────────────────────────────────────────────────────────
[ Search installed maps ]      │ rp_downtown_v4c
Browse…  Refresh               │ Workshop: Downtown · 84 MB
                               │
Garry's Mod                    │ Preset
  gm_construct        has nav  │ (•) Same as GMod  ( ) Mesh only  ( ) Full
  gm_flatgrass                 │ What GMod's nav_generate writes: …
Workshop: Downtown             │
  rp_downtown_v4c              │ ▸ Advanced
Counter-Strike: Source         │
  de_dust2                     │ Save to  [garrysmod/maps ▾]  Choose folder…
                               │ D:\...\garrysmod\maps\rp_downtown_v4c.nav
                               │ ──────────────────────────────────────────
                               │                                [ Generate ]
```

The map list stays on the left. The right side shows the options, and after a
run the result in their place, with "Back to options" and "Generate again".

While running, the Generate button becomes Cancel and a progress line shows
the stage, a count where there is one and the elapsed time ("Sampling walkable
space · 41,200 nodes · 0:07"). The stages are: reading the map, opening game
files, loading props, sampling walkable space, creating areas, analysing areas,
saving.

When finished:

```
Done in 0:38 · 3,412 areas · 9,870 connections · 14 ladders · 1,286 hiding
spots · visibility computed
Saved to D:\...\garrysmod\maps\rp_downtown_v4c.nav   Open folder
Previous file kept as rp_downtown_v4c.nav.2026-12-25_1430.bak
Solid props: 812 static
▸ 12 props skipped: model not found

┌─────────────────────────────── preview ─────────────────────────────────┐
│  top-down drawing of the areas, coloured by height                      │
└─────────────────────────────────────────────────────────────────────────┘
```

The preview is moved by dragging and zoomed with the wheel; double-click fits
the whole mesh again. The keyboard does the same (arrows, plus, minus, zero).
Pointing at an area shows its size and height. Stairs and areas to crouch in
have their own colours.

The summary also says, when it applies: which kind of spawn was used, how many
tiny areas were removed, that the map comes with a nav of its own, that models
are damaged, that props were left out at a limit, and that the map has no usable
visibility data.

### First launch

EasyMesh looks for GMod through Steam: the Steam install path from the
registry, then each library in `libraryfolders.vdf`, then the folder for
app 4000. If found, it is used and shown in the header. If not, the window
shows a single prompt to pick the folder, and lists where it looked. A folder
is accepted when it contains `garrysmod/` with `garrysmod_dir.vpk` in it; the
inner `garrysmod` folder is accepted too. The choice is saved and can be changed
from the header.

Reading the install (its folders, archives, addons and workshop items) runs in
the background, names what it is reading, and can be cancelled. Browse works
without an install.

### Map list

Groups, in this order:

- **Garry's Mod**: `garrysmod/maps`, what was downloaded from servers, and
  maps in the game's own archives
- **Addon: <name>**, one for each folder in `garrysmod/addons/` and each
  `.gma` file there, by name
- **Workshop: <title>**, one for each item in
  `steamapps/workshop/content/4000/`, by title. The `.gma` files are read in
  place without extracting
- one for each other installed Source game, from its loose files and archives.
  Known games are looked up by their Steam app id: Counter-Strike: Source,
  Half-Life 2 and its episodes, Half-Life 2: Deathmatch, Lost Coast, Team
  Fortress 2, Day of Defeat: Source, Portal, Half-Life: Source and Half-Life
  Deathmatch: Source
- **Opened files**: maps opened with Browse. Refresh keeps the selected one

A map that is in more than one place is listed for each.

Each row shows whether a `.nav` already exists: "has nav" if it is in
`garrysmod/maps/` or beside the map, "has nav (in addon)" if it comes with the
map's addon. A map without one shows nothing. A nav packed into the map itself
is only found when a job reads the map, since looking would take reading every
map. When the addon or map carries its own nav, the summary says so, because
which file GMod prefers is not yet confirmed. The list is as it was when last
read; Refresh reads it again. A search box filters by name. Browse opens any
`.bsp`.

### Presets

- **Same as GMod** (default). The areas, connections and area flags, then
  hiding spots and visibility. The file is marked as analysed.
- **Mesh only.** Areas, connections and flags, without analysis. The quickest.
  GMod says of such a file that it needs `nav_analyze`.
- **Full.** Adds sniper spots and encounter spots, as `nav_generate` does with
  `nav_quicksave 0`.

The published source shows why the first is the default: `nav_generate` always
computes hiding spots and visibility and marks the mesh as analysed, and
`nav_quicksave`, which is 1 there, skips only sniper and encounter spots. That
GMod itself has it at 1 is assumed; the owner can check it in the console.

Choosing a preset sets every Advanced value. Changing one afterwards marks the
preset as "Custom". The command-line tool has the same three presets, `gmod`,
`mesh` and `full`, with the same default.

### Advanced

Defaults are GMod's.

- **Start from:** the map's first `info_player_start` (GMod's
  behaviour). If the map has none, EasyMesh falls back to its other spawn
  types (Counter-Strike team spawns, deathmatch spawns, GMod and TTT
  spawns) and the summary says which was used. Opt-in fix: also start from
  all walkable ground; see below.
- **GMod settings** (Valve's values): slope limit (0.7), slope
  tolerance (0.1), max area size (50), fence and obstacle tops (on), fix up jump
  areas (on), jump connections (on), coplanar slope limit (0.99, and 0.7 on
  displacements), max view distance for visibility (6000).
- **Player size:** half width 16, height 71, crouch height 55, step
  height 18, jump-crouch height 64, death drop 400. The jump height (41.8) is
  not shown, because generation does not read it.
- **Solids:** static props (on), brush entities (on; doors, breakables
  and toggle brushes are passable, as in GMod), fixed dynamic props (off),
  loose physics props (off). Valve's generator collides with static
  props only: its main traces skip every prop that is an entity, fixed
  or loose (one check, the stair test, does see them; EasyMesh with the
  switches off does not, a known small difference near entity props).
  Turning either switch on is an improvement over GMod, so both are opt-in. (Found while building; an earlier version of this design
  had fixed dynamic props on.)
- **Analysis:** hiding spots, sniper spots, encounter spots, visibility, each
  a switch. Sniper and encounter spots need hiding spots. There is no switch for
  earliest occupy times: outside Counter-Strike the reference always writes 0,
  and so does EasyMesh.
- **Opt-in fix:** remove tiny areas that connect to nothing; see below.
- **Opt-in fix:** find ladders. Valve's published generator only finds
  ladders in Left 4 Dead maps, so an untouched run writes none. With this
  on, EasyMesh makes a ladder from each ladder brush and ladder entity in
  the map, samples from its ends and connects it to the areas at its top
  and bottom. (Found while building; see "To confirm with the owner
  in-game".)
- **Save to:** `garrysmod/maps/` (default), beside the map, or a chosen
  folder. This is shown below Advanced rather than in it. Beside the map is
  not possible for a map inside an archive.
- **CPU threads:** automatic, or a fixed number. The file is the same with any
  number.
- **Reset to defaults.**

### The two opt-in fixes

**Start from all walkable ground.** Exploring also starts from the tops of the
world's brushes and from displacements: at positions 100 units apart that are
flat enough to walk on, are not sky, and have room for a crouching player.
Brush entities and props are not started from. Two kinds of place are left out:

- The outside of a sealed map. The map compiler makes the leaves of the map's
  tree solid there, and a start in a solid leaf is dropped. In a map that leaks
  they are not solid, so its outside is covered too.
- The 3D skybox. A start is dropped if it is in the same area of the map's tree
  as a `sky_camera`, unless that area also has a spawn in it. Players are never
  there, and addons that pick random nav areas would put things in it.

Roofs that players cannot get to can be covered, and a closed-off place narrower
than about 130 units can be missed. On the real test map this gives 481 areas
instead of 379, none of them outside the map.

**Remove tiny areas.** Areas that are joined by a connection, whichever way it
leads, or by a ladder are one group. A group that covers less than 10,000 square
units in all, seen from above (100 by 100), is removed with everything that
refers to it. The largest group always stays. This runs before analysis.

### Limits of analysis

- Light intensity, the reference's last step, is not computed, because it needs
  the engine's lighting. Every area has the value for full light.
- Hiding spot ids start at 1, because 0 means "no spot" in the file. The engine's
  may differ, so files are not byte for byte the same even where the spots are.
- Visibility uses the map's own data about which parts can be seen from which.
  The engine's side of that is not published, so details may differ. Without
  usable data every area within the view distance is tried, which takes longer
  and may list more areas; the summary says so.
- If the lists of visible areas would take more than 512 MB of memory, the job
  fails with a message that suggests a smaller view distance or no visibility.

### Look

System font (Segoe UI Variable on Windows), one accent colour, native-
feeling controls, generous spacing, no icons beyond what a control needs.
Light and dark themes follow Windows by default. The header button, which
reads "Theme: System", cycles System, Light, Dark and the choice is remembered.

### Errors the window must handle plainly

- The file is not a BSP, or is a version EasyMesh cannot read.
- No spawn points of any type in the map, or none with walkable ground under it:
  say so and offer "Generate from all walkable ground".
- The output folder does not exist or is not writable.
- Prop models that cannot be found: generation continues, the summary
  counts them, Details lists them.
- A map whose visibility lists would be too large.
- Cancel leaves no partial `.nav` and does not touch the existing one. It works
  in every stage until the file is being saved. Reading a map, parsing it and
  building the collision index are not interrupted part-way; Cancel takes effect
  right after them.
- Closing the window during a job cancels it first, so that no partial file is
  left.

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
   shapes, match GMod. Analysis uses all cores.
5. **Create areas.** Merge samples into rectangular areas, square them
   up, connect them, mark jump, crouch, stair and obstacle-top areas, and
   connect ladders if ladder finding is on. Remove tiny areas if that is on.
6. **Analyse** (if enabled): hiding spots, encounter spots, sniper spots,
   visibility.
7. **Write the nav.** Version 16, sub-version 0, with the map file's size
   in the header so GMod accepts it. The new file is first written in full
   to a temporary file beside the target, straight from the mesh. Then an
   existing file gets a second name with the date and local time
   (`<map>.nav.<YYYY-MM-DD_HHMM>.bak`, with `-2`, `-3` and so on if that is
   taken), and the temporary file is renamed into its place. If anything fails
   the old file is still there. Where files cannot have two names (FAT, exFAT)
   the old one is renamed instead, with the exceptions that the README gives.

Settings (game folder, theme, last-used options, save location) are kept
in the user's app data folder so both the installer and portable builds
share them.

## Build and release

- GitHub Actions on a Windows runner (`.github/workflows/build.yml`). Every push
  to `main` that changes more than documents runs the tests, builds the
  installer, the portable `.exe` and the command-line tool, and attaches them to
  the run.
- The app that was just built is then used in its real window by a script
  (`e2e/`): it lists maps, generates, cancels, opens native dialogs, checks the
  backup and the theme, reloads the page during a job and closes the window. Its
  meshes have to be byte for byte those of the command-line tool. The same script
  runs on Linux. The runner is Windows Server 2025 with an administrator's
  account, so an ordinary user on Windows 10 or 11 is not covered, and neither is
  running the installer.
- Pushing a version tag, with or without a `v`, does the same with the tag's
  version in the files, and then publishes the installer, the portable `.exe` and
  the command-line tool on a GitHub Release. A tag with a hyphen, such as
  `v0.3.0-rc1`, becomes a pre-release. The workflow can also be started by hand
  with a version, which makes such files without publishing them.
- The first such tag is the owner's call, once a generated nav has been loaded in
  the game. The publishing step has therefore never run. (The tag `0.2.0` that is
  in the repository is from before the app, and built and published nothing.)
- The installer installs for the current user and bootstraps the WebView2 runtime
  if it is missing. The portable build relies on it being present (it is on
  Windows 11 and nearly all Windows 10 machines).

## Order of work

Each step ends with something that can be checked. All of them are built; what is
left of step 4 is the first tag.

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
6. Analysis: hiding and sniper spots, then encounter spots and visibility.
7. Opt-in fix: clean up tiny areas.

## Left to the builder

- Crate and folder layout, naming, error types.
- The spatial index and the details of the sweep code.
- How the phases other than sampling are parallelised, as long as output
  does not depend on thread count.
- The exact list of fallback spawn classes.
- How test maps are produced.
- The command-line tool's shape. It exists for testing, and is offered as a
  download beside the app since it is built and documented anyway.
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
- Whether GMod's `nav_quicksave` is 1 by default, as in the published source. The
  default preset assumes so.
- Whether GMod's own `nav_generate` creates ladders on a map that has
  one. The published SDK does not; if GMod's fork does, ladder finding
  should be on by default.

## Calls made while writing this up (not the owner's decisions)

- The command-line tool exists for testing, and is published with the app.
- Cancel is included, since long runs need a way out.
- "Has nav" also looks inside the map's addon. A nav inside the map itself is
  reported in the summary instead.
- Light intensity is not computed.
- Visibility stops at 512 MB.
- "Seed all walkable ground" is built with the app rather than last.
- The first release tag waits until the owner has loaded a generated nav
  in-game.
