# EasyMesh

EasyMesh is a Rust library and command-line tool that turns Source engine `.bsp` maps into Garry's Mod `.nav` files without running the game. It is in early development. The generation method follows Valve's published navigation mesh generator from the Source SDK 2013; no SDK code is included in this repository (`scripts/fetch-reference.sh` downloads a local, git-ignored copy for development reference).

## Getting the Windows build

Every push to `main` is tested and built on Windows by GitHub. To download the command-line tool, open the repository's **Actions** tab, pick the latest successful **Build** run, and download `easymesh-cli-windows` under **Artifacts** (you need to be signed in to GitHub; artifacts are kept for 90 days). Unzip it and run `easymesh-cli.exe` from a terminal:

```
easymesh-cli.exe generate "C:\Program Files (x86)\Steam\steamapps\common\GarrysMod\garrysmod\maps\gm_construct.bsp"
```

Windows may warn that the file is from an unknown publisher, because the build is not code-signed.

## Command line

From a checkout, run the tool with `cargo run --release -p easymesh-cli --` followed by a command. With the Windows build, use `easymesh-cli.exe` instead.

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

This is a run without the game's content (`--no-game`), so all props are skipped. The `props` line counts the props that are collided with. The `skipped` line, `damaged: <N> models lost part of their collision` and `left out: <N> props (limits reached; see warnings)`, appear only when there is something to say. So do `hiding spots`, `visibility` and `removed: <N> tiny areas`. If the map's own visibility data is missing or damaged, a line says so: visibility then takes longer and may list more areas. A second line says where the mesh was started from if that is not simply `info_player_start`: another kind of spawn, or all walkable ground with `--seed-all`.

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

`gmod` is the default because it is what `nav_generate` does in the game if no setting is changed: it always finds hiding spots and visibility, and skips the other two because `nav_quicksave` is 1. `full` is what it does with `nav_quicksave 0`. `mesh` is the quickest; GMod prints a "needs nav_analyze" note when it loads such a file, and the mesh is usable.

The switches in the table above change the preset in either direction, for example `--preset full --no-encounter-spots` or `--preset mesh --hiding-spots`. A file is marked as analysed if it has both hiding spots and visibility.

Most of the size of a file can be visibility, above all on large open maps. `--no-visibility` or a smaller `--max-view-distance` makes it smaller.

#### EasyMesh's own fixes

The game has nothing like these two, so they are off unless asked for:

- `--seed-all` covers places that cannot be reached on foot from a spawn, and maps that have no spawn at all. It leaves out the 3D skybox, as long as the map is sealed. It can also cover roofs that players cannot get to.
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

The readers for VPK archives, workshop addons and model collision files have not yet met a real install, so this check is useful:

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

## Status

Static props are collided with when their models are found, and dynamic and loose props on request. Analysis is computed too: hiding spots and visibility by default, sniper and encounter spots on request.

No file has been compared with one that the game itself wrote, so how closely they match is not known. Visibility also relies on the engine's own check of which parts of a map can be seen from which (PVS). The source of that check is not published, so EasyMesh reproduces it from the visibility data in the map, and its details may differ.

The readers for VPK archives, workshop addons and model collision files are built from documented layouts. They have been checked on synthetic files and on the collision data inside one real map, not yet on a real install. The test suite runs on Linux and on Windows; the tool has not yet been tried on real Garry's Mod maps.
