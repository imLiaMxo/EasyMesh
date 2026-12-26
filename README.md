# EasyMesh

EasyMesh makes navigation meshes (`.nav` files) for Garry's Mod maps without starting the game. It is a Windows app, with a command-line tool that does the same. It reads a map (`.bsp`), works out where a player can walk, and writes a `.nav` file for the game to load. It follows the method of `nav_generate`, going by the source code that Valve has published in the Source SDK 2013. None of that code is included here.

No file made by EasyMesh has been loaded in Garry's Mod yet. See [Status and limits](#status-and-limits) for what has been checked and what has not.

- [Download](#download)
- [Using the app](#using-the-app)
- [Command-line tool](#command-line-tool)
- [Status and limits](#status-and-limits)
- [Building from source](#building-from-source)
- [Licence](#licence)

## Download

EasyMesh runs on Windows 10 and 11, 64-bit.

Versions are published on the repository's [Releases](../../releases) page. **None has been published yet.** Until then, and for the latest build at any time:

1. Sign in to GitHub. Without that, the files below cannot be downloaded.
2. Open the repository's [Actions](../../actions/workflows/build.yml) tab and choose the latest **Build** run with a green tick.
3. Under **Artifacts** at the bottom of the page, download one of these. Each is a `.zip` with one file in it.

| Artifact | What it is |
|---|---|
| `easymesh-setup` | The installer. Installs the app for the current user |
| `easymesh-portable` | The app as a single `.exe`, which runs without installing |
| `easymesh-cli-windows` | The [command-line tool](#command-line-tool) |

GitHub deletes the artifacts of a run after a while (90 days unless the repository says otherwise).

The app needs Microsoft's WebView2 runtime. Windows 11 includes it. The installer downloads it if it is missing. The portable `.exe` does not, so there it has to be present already.

**Windows will warn about these files**, because they are not signed with a certificate that says who made them. A blue window with the title "Windows protected your PC" says that an unrecognised app was kept from starting. To go on, choose **More info** and then **Run anyway**. The warning appears for any unsigned program that few people have downloaded. It does not mean that something was found in the file, and it does not mean that the file was found to be safe. Only go on if you downloaded it from this repository.

## Using the app

### First start

EasyMesh looks for Garry's Mod through Steam and shows its folder at the top of the window. It then reads the game's files, addons and workshop downloads, which can take a while if there are many. **Cancel** stops that, and **Refresh** starts it again.

- If the game is not found, choose the `GarrysMod` folder inside your Steam library.
- **Change**, beside the folder, picks another one.
- **Browse…** opens a map file from anywhere, also if the game was not found. Props are then only solid if their models are packed into the map.

The button at the top right switches between the system's theme, light and dark. Your choices are remembered, in `%APPDATA%\io.github.imliamxo.easymesh`. The installed app and the portable one share them.

### Choosing a map

The list on the left has every map that was found, in groups: Garry's Mod, each addon, each workshop item, and other installed Source games such as Counter-Strike: Source. Type in the box above it to search by name.

**has nav** beside a map means that there is a `.nav` file for it already. **has nav (in addon)** means that its addon comes with one. This is as it was when the maps were last read, so a mesh that you have just made shows after **Refresh**.

### Presets

| Preset | What it writes |
|---|---|
| **Same as GMod** (default) | The areas and their connections, hiding spots, and which areas can be seen from each other (visibility) |
| **Mesh only** | The areas and their connections, and nothing else. The quickest. The game should say that the mesh needs `nav_analyze`, and use it all the same |
| **Full** | The same as the first, and also sniper spots and encounter spots. The slowest |

The first is the default because it is what `nav_generate` does if no setting is changed, going by Valve's published source. **Full** is what it does with `nav_quicksave 0`.

On the map used for testing (`dm_lockdown`, 379 areas) the three took 0.7, 0.4 and 1.2 seconds on a computer with 4 cores, without props. Large maps take longer.

### Advanced

**Advanced** has the individual settings, in these groups: Start from, GMod settings, Player size, Solids, Analysis, Fixes, and Performance. The defaults are Valve's values. A changed setting shows its default beside it, the preset becomes **Custom**, and **Reset to defaults** undoes all changes. Most people need none of it. Two settings do something that Valve's generator cannot:

- **Also start from all walkable ground** (under Start from). Normally the mesh covers what can be reached from one spawn point. This also starts from the tops of the map's brushes and from its terrain, wherever a player has room. It adds places that cannot be reached on foot from the spawn, and makes maps without any spawn possible. It leaves out the outside of sealed maps and the 3D skybox (the small model of the surroundings). In a map that leaks, the outside is covered too. It can add roofs that players cannot get to.
- **Remove tiny areas that connect to nothing** (under Fixes). Removes groups of areas that together cover less than 10,000 square units (100 by 100) and that no connection or ladder joins to the rest. The largest group always stays.

### Saving

The file goes to `garrysmod/maps`, with the name of the map. **Save to** can change that to the folder of the map or to a folder of your choice.

A `.nav` file that is already there is never lost. It is kept beside the new one with the date and time in its name, such as `gm_construct.nav.2026-12-26_1430.bak`. To go back to it, delete the new file and remove everything after `.nav` from the name of the old one.

### Generating

Choose **Generate**. The line at the bottom shows what is being done and for how long. **Cancel** stops it, and then nothing is written and an existing file is not touched. Once the file is being saved it is too late to cancel.

If the map has no spawn point, or no ground under it, the window says so and offers to generate from all walkable ground instead. That turns on the setting of the same name under Advanced, which then stays on for other maps too. The result says so.

### The result

The result shows the time, the number of areas, connections, ladders and hiding spots, where the file was saved (**Open folder** goes there) and the name under which the previous file was kept.

Below is the mesh from above. The colour shows the height; stairs and areas to crouch in have colours of their own.

| To | Do this |
|---|---|
| Move | Drag, or use the arrow keys |
| Zoom | Turn the mouse wheel, or press `+` and `-` |
| See the whole mesh again | Double-click, or press `0` |
| See the size and height of an area | Point at it |

### Messages about props

Props (models such as crates and pillars) block the way with the collision shape in their model's files. EasyMesh has to find and read those.

- **Solid props: 812 static** is how many were used. By default only static props count, as in Valve's generator. The others can be switched on under Advanced, in Solids.
- **12 props skipped: model not found** means that these were treated as if they were not there, so the mesh can run through them. The line opens to show the model, the reason and the number of each.

| Reason | What it means |
|---|---|
| model not found | The model is neither in the map nor in the game, your addons or the other Source games that you have installed. Often it belongs to a game or addon that you do not have |
| collision file not found | The model is there, but not the file with its collision shape |
| model unreadable, collision file unreadable, could not be read | The file is damaged, or of a kind that EasyMesh does not know |
| model and collision do not match | The two files are from different versions of the model |
| no usable collision pieces | The collision file has no shape that can be used |
| position, angles or scale not usable | The map places the prop in a way that makes no sense |

Check places with skipped props in the game, and correct the mesh there if it matters.

Other messages say that a map comes with a nav mesh of its own (then it is not known which of the two the game uses), or that it has no usable visibility data (then visibility takes longer and may list more areas).

### Trying it in the game

1. Start the map in single player. If it was running already when the file was made, start it again, since the game reads the file when a map starts.
2. Open the console and enter `sv_cheats 1`, then `nav_edit 1`. The mesh around you is drawn on the ground.
3. `nav_edit 0` hides it.

These commands are from Valve's source and have not been tried in Garry's Mod with a file from EasyMesh.

## Command-line tool

Unzip `easymesh-cli-windows` and run `easymesh-cli.exe` in a terminal:

```
easymesh-cli.exe generate "C:\Program Files (x86)\Steam\steamapps\common\GarrysMod\garrysmod\maps\gm_construct.bsp"
```

It opens maps that are files of their own, not those inside a workshop addon. The app can open both. `easymesh-cli.exe generate --help` lists every option.

### generate

```
easymesh-cli generate <MAP.bsp> [-o <OUT.nav>]
```

Writes the nav mesh of a map, by default next to the map with a `.nav` extension. Progress and warnings go to stderr and a summary to stdout:

```
379 areas, 1334 connections, 0 ladders, 10281 nodes in 1.04s -> dm_lockdown.nav
hiding spots: 215
visibility: computed for 379 areas
props: 0 static, 0 dynamic, 0 loose
skipped: 229 props across 46 models (run "easymesh-cli props" for the list)
```

This is a run without the game's content (`--no-game`), so all props are skipped. The `props` line counts the props that are collided with. The `skipped` line, `damaged: <N> models lost part of their collision` and `left out: <N> props (limits reached; see warnings)` appear only when there is something to say. So do `hiding spots`, `visibility` and `removed: <N> tiny areas`. If the map's own visibility data is missing or damaged, a line says so: visibility then takes longer and may list more areas. Another line says where the mesh was started from if that is not simply `info_player_start`: another kind of spawn, or all walkable ground with `--seed-all`.

| Flag | Effect |
|---|---|
| `-o <OUT.nav>` | Write somewhere else |
| `--game <folder>` | Take game content from this `GarrysMod` folder (the one that contains `garrysmod/`) instead of looking for it |
| `--no-game` | Use only the files packed into the map. Cannot be combined with `--game` |
| `--no-brush-entities` | Ignore brush entities when colliding |
| `--no-static-props` | Ignore static props when colliding |
| `--dynamic-props` | Also collide with fixed entity props (`prop_dynamic`, frozen `prop_physics`) and prop doors |
| `--loose-props` | Also collide with loose physics props |
| `--no-spawn-fallback` | Only start from `info_player_start`, as GMod does. Without this, maps that lack one start from another kind of spawn |
| `--ladders` | Also find the map's ladders (off by default) |
| `--slope-limit <F>` | Steepest walkable ground, as the upward part of its normal, above 0 and at most 1 (default 0.7) |
| `--max-area-size <N>` | Longest side of an area in 25-unit steps, 1 to 200 (default 50) |
| `--no-fence-tops` | Do not make areas on the tops of fences |
| `--preset <gmod\|mesh\|full>` | What to work out about the areas (default `gmod`); see below |
| `--hiding-spots`, `--no-hiding-spots` | Find places to hide, or do not |
| `--sniper-spots`, `--no-sniper-spots` | Tell which hiding spots suit a sniper, or do not. Needs hiding spots |
| `--encounter-spots`, `--no-encounter-spots` | Find the hiding spots that come into view on the way through each area, or do not. Needs hiding spots |
| `--visibility`, `--no-visibility` | Work out which areas can be seen from each area, or do not |
| `--max-view-distance <UNITS>` | How far apart areas can be and still see each other, 100 to 100000 (default 6000) |
| `--threads <N>` | Threads for analysis, 0 to 256 (default 0, as many as suit the machine). The file is the same with any number |
| `--seed-all` | Also start from all walkable ground inside the map, not only from a spawn (off by default) |
| `--clean-tiny-areas` | Remove tiny groups of areas that are cut off from the rest (off by default) |

#### Presets

Once the areas are made, they can be analysed. A preset chooses how much of that is done:

| Preset | Hiding spots | Visibility | Sniper spots | Encounter spots | Marked as analysed |
|---|---|---|---|---|---|
| `gmod` (default) | yes | yes | no | no | yes |
| `mesh` | no | no | no | no | no |
| `full` | yes | yes | yes | yes | yes |

`gmod` is the default because it is what `nav_generate` does in the game if no setting is changed, going by Valve's published source: it always finds hiding spots and visibility, and skips the other two because `nav_quicksave` is 1. Whether Garry's Mod itself has `nav_quicksave` at 1 has not been checked. `full` is what it does with `nav_quicksave 0`. `mesh` is the quickest; by the same source, the game prints a note that the mesh needs `nav_analyze` when it loads such a file, and uses it all the same.

The switches in the table above change the preset in either direction, for example `--preset full --no-encounter-spots` or `--preset mesh --hiding-spots`. A file is marked as analysed if it has both hiding spots and visibility.

Most of the size of a file can be visibility, above all on large open maps. `--no-visibility` or a smaller `--max-view-distance` makes it smaller. If visibility would take more than 512 MB of memory, `generate` stops with a message that says to use one of the two, and nothing is written.

#### EasyMesh's own fixes

Valve's generator has nothing like these two, so they are off unless asked for:

- `--seed-all` also starts from the tops of the map's brushes and from its terrain, wherever there is room to stand. That covers places that cannot be reached on foot from a spawn, and maps that have no spawn at all. It leaves out the outside of a sealed map, and the 3D skybox (the part of the map that has a `sky_camera` and no spawn). In a map that leaks, it covers the outside too. It can also cover roofs that players cannot get to, and can miss closed-off places narrower than about 130 units.
- `--clean-tiny-areas` removes groups of areas that together cover less than 10,000 square units (100 by 100) and that no connection or ladder joins to the rest. The largest group is always kept.

#### Game content and props

Props are collided with using their model files. These are looked for first among the files packed into the map, then in the Garry's Mod install: its loose files, VPK archives and addons, the workshop downloads, and other installed Source games. The install is found through Steam. If none is found, `generate` says `game content: not found` and only props whose models are packed into the map are collided with.

By default only static props are solid, along with the map's brushes and brush entities. Dynamic and loose props are opt-in, because Valve's published generator, which this follows, ignores entity props in nearly all of its checks. `--dynamic-props` and `--loose-props` therefore go beyond what the game does. A prop whose model cannot be used is skipped, never fatal.

The output is refused if it is the map itself or ends in `.bsp`. The new mesh is first written in full to a temporary file next to the output (`<name>.nav.tmp`, or `.tmp-2`, `.tmp-3` and so on if that name is taken). An existing file then gets a second name, `<name>.nav.<YYYY-MM-DD_HHMM>.bak` (local time, or UTC if that is unknown; `-2`, `-3` and so on are added after the time if the name is taken), and only after that is the temporary file renamed into its place. No other file is overwritten.

If generation or writing fails, the existing file is still there unchanged. If the tool is killed or the power fails, the output is either the old file or the complete new one, but a temporary file may be left behind.

When the old file cannot be hard-linked, as on FAT and exFAT, it has to be renamed to its backup name instead, and there are exceptions to both:

- If the new file cannot be put in place and the old one then cannot be renamed back, there is no file at the output path. The old file is in the backup, which the error message names.
- Being stopped between the two renames leaves only the backup, which holds the old file, and the temporary file. Being stopped just before them can leave an empty `.bak` file, with the old file still in place.

### props

```
easymesh-cli props <MAP.bsp> [--game <folder>] [--no-game]
```

Lists what became of each prop model of a map, without generating anything. It looks at every solid prop, static, dynamic and loose, whatever `generate` would do by default. Props that the map marks as not solid are not listed.

There is one line for each model, most placements first, with tabs between the columns so that it can be pasted into a spreadsheet:

```
2	static	ok 1 pieces	models/x/pillar.mdl	[garrysmod_dir.vpk]
1	static	ok 1 pieces (damaged)	models/x/crate.mdl	[garrysmod_dir.vpk]
1	static	model not found	models/x/gone.mdl	[-]
1	static	collision file not found	models/x/old.mdl	[garrysmod_dir.vpk]
1	loose	ok 1 pieces	models/x/pillar.mdl	[garrysmod_dir.vpk]

4 models, 6 placements: 4 ok, 2 skipped, 0 left out
```

The columns are the number of props, their kind, the outcome, the model and where its `.mdl` file was read from (`map` for the files packed into the map, `-` if it was not read). A model has more than one line if its props are of different kinds or ended up differently. In the outcome, `pieces` are the convex shapes the model collides as, `boxed` counts pieces that could only be used as the box around them, `damaged` means that parts of the collision file could not be read, and `(bounding box)` marks props that collide with the box around the model, so that their collision file is not read.

### where

```
easymesh-cli where [--game <folder>]
```

Shows the Garry's Mod folder that is used, the Steam libraries, the other Source games found and the number of content sources. If Garry's Mod is not found, it lists where it looked.

### Checking props on a real install

The readers for VPK archives, workshop addons and model collision files have not been tried on a real install, so this check is useful:

1. Run `easymesh-cli.exe where`. Check the folder, libraries and games, and read any warnings.
2. Run `easymesh-cli.exe props <MAP.bsp> > props.txt 2>&1` (in Command Prompt) on a map you know.
3. If models show as unreadable or not found although the game shows them, send back `props.txt`, the output of `where`, and which game or addon those models come from.

### info

```
easymesh-cli info <FILE.nav>
```

Describes a version 16 nav file, one value to a line:

```
version 16
subversion 0
bsp_size 11384400
analyzed 1
areas 379
connections 1334
ladders 0
hiding_spots 215
sniper_spots 0
encounters 0
visibility_areas 379
visibility_entries 12972
visibility_inherited 233
bounds -4600 1350 -6.9163733 -2450 6975 256.03125
```

`bsp_size` is the size of the map the file was made for, and `analyzed` is 1 if the file is marked as analysed. `sniper_spots` counts the hiding spots that suit a sniper, and `encounters` the ways through areas that spots were looked for on. `visibility_areas` is the number of areas that say what can be seen, `visibility_entries` the total length of their lists, and `visibility_inherited` the number of areas that only store how they differ from a neighbour. `bounds` are the lowest X, Y and Z and then the highest.

## Status and limits

### What has been checked

- The steps of the generator were written and reviewed against Valve's source, with tests on small maps built for the purpose and on one real Valve map, `dm_lockdown`. The same map and settings give the same file with any number of threads.
- Visibility was compared with a second implementation written separately from Valve's source. On three meshes the two gave the same result for every area.
- The real app is driven from start to end by a script, on Linux and on GitHub's Windows Server 2025 machine: choosing maps, generating, cancelling, dialogs, closing. The Windows run is part of every build.

### What has not been checked

- **Nothing made by EasyMesh has been loaded in Garry's Mod, or compared with a file that the game wrote.** How close the two are is not known.
- There was no real install to test with. The readers for game archives, workshop addons and model collision files have only read files that were built for tests, and the collision data inside that one map. [Checking props on a real install](#checking-props-on-a-real-install) says how to help.
- The app has not been run on a Windows 10 or 11 desktop, and the installer has been built but not run.
- That Garry's Mod has `nav_quicksave` at 1, which decides what **Same as GMod** writes, is assumed from Valve's source.
- Visibility uses the map's own data about which parts can be seen from which (PVS). The engine's code for that is not published, so details may differ.

### Known limits

- Light intensity, which the game stores for each area, is not computed. Every area is written as fully lit.
- Ladders are not looked for unless **Find ladders** or `--ladders` is on, because Valve's source only does that for Left 4 Dead.
- Props that are entities (`prop_dynamic`, `prop_physics` and prop doors) are not solid unless switched on, because Valve's generator ignores them in nearly all of its checks. The exception is visibility: there Valve's generator does not see through them, so on maps with large props of this kind EasyMesh can list more areas as visible.
- If the lists of what can be seen would take more than 512 MB of memory, generating stops with a message. A smaller view distance, or no visibility, gets around it. This takes a very large open map.
- Maps compiled without visibility data take longer. A made-up map with 38,062 areas in many rooms took 17 minutes on one thread.
- Old workshop downloads that are compressed `.bin` files are not opened.
- Links that lead out of a game or addon folder are not followed, so what is behind them is reported as not found.

## Building from source

You need [Rust](https://rustup.rs) 1.97 or later. The app also needs [Node.js](https://nodejs.org) (version 22 is used here) and [what Tauri needs](https://v2.tauri.app/start/prerequisites/). Only Windows builds are published. On Linux everything builds and runs too, which the tests use. All commands are for the root of the repository.

The core library, the app's library and the command-line tool:

```
cargo test --workspace
cargo run --release -p easymesh-cli -- generate path/to/map.bsp
```

The interface, which is needed before the app can be built:

```
npm --prefix ui ci
npm --prefix ui run build
```

| Command | What it does |
|---|---|
| `npm --prefix ui run dev` | Serves the interface at `http://localhost:5173`. In a browser it works with made-up maps and results, so no game is needed |
| `npm --prefix ui run check` | Checks the types |
| `npm --prefix ui test` | Runs the unit tests |
| `npm --prefix ui run test:e2e` | Builds the interface and uses it in a browser. Needs `npx playwright install chromium` once, in `ui/` |

The app:

```
cargo test --manifest-path src-tauri/Cargo.toml
npm --prefix ui exec tauri build
```

This makes `src-tauri/target/release/easymesh.exe`, which is the portable app, and on Windows the installer in `src-tauri/target/release/bundle/nsis/`. Elsewhere, leave out the installer with `npm --prefix ui exec -- tauri build --no-bundle`.

To work on the app, keep `npm --prefix ui run dev` running and start `npm --prefix ui exec tauri dev` in a second terminal. An app made with plain `cargo build` looks for that server too, so use the build command above for one that works on its own.

[e2e/README.md](e2e/README.md) tells how to run the test that uses the app in its real window.

### Publishing a version

Push a tag with the version, with or without a `v` in front:

```
git tag v0.3.0
git push origin v0.3.0
```

[The workflow](.github/workflows/build.yml) then puts that version into the files, builds and tests everything on Windows, and publishes the installer, the portable app and the command-line tool as a release. A tag with a suffix, such as `v0.3.0-beta.1`, becomes a pre-release. If the tag is not a version of that form, or a test fails, nothing is published. The version in the repository's own files does not matter for this and can stay as it is.

To try it without publishing, choose **Run workflow** on the [Actions](../../actions/workflows/build.yml) tab and enter a version. The files are then attached to the run. `scripts/set-version.sh 0.3.0` sets the version in a local copy.

If a dependency was added or updated, run `node scripts/third-party-notices.mjs` before.

### Reference material

`scripts/fetch-reference.sh` downloads the parts of Valve's Source SDK 2013 that the generator follows, and the map `dm_lockdown`, into `.reference/`. On Windows, run it in Git Bash. Tests that use the map are skipped without it, unless the environment variable `EASYMESH_REQUIRE_REAL_MAP` is set. The folder is ignored by Git and must never be committed.

### Where things are

| Folder | What is in it |
|---|---|
| `crates/easymesh-core` | Reading maps and game content, collision, generating, analysis, writing `.nav` files |
| `crates/easymesh-app` | What the app does, without a window: settings, the list of maps, jobs, results |
| `crates/easymesh-cli` | The command-line tool |
| `src-tauri` | The window: a thin layer over `easymesh-app`, and the installer's settings |
| `ui` | The interface, in Svelte |
| `e2e` | The test that uses the app in its real window |
| `scripts` | Fetching the reference material, drawing the icon, setting the version, listing licences |
| `docs` | The design and the plans it was built by |

## Licence

MIT. See [LICENSE](LICENSE).

The app and the command-line tool contain open-source code by others, some of it under other licences. [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) lists it with its licences, and the installer puts that file beside the app.
