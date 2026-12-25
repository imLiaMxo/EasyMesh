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

Writes the nav mesh of a map, by default next to the map with a `.nav` extension. Progress goes to stderr and a summary to stdout.

| Flag | Effect |
|---|---|
| `-o <OUT.nav>` | Write somewhere else |
| `--no-brush-entities` | Ignore brush entities when colliding |
| `--no-spawn-fallback` | Only start from `info_player_start`, as GMod does. Without this, maps that lack one start from another kind of spawn |
| `--ladders` | Also find the map's ladders (off by default) |
| `--slope-limit <F>` | Steepest walkable ground, as the upward part of its normal, above 0 and at most 1 (default 0.7) |
| `--max-area-size <N>` | Longest side of an area in 25-unit steps, 1 to 200 (default 50) |
| `--no-fence-tops` | Do not make areas on the tops of fences |

The output is refused if it is the map itself or ends in `.bsp`. The new mesh is first written in full to a temporary file next to the output (`<name>.nav.tmp`, or `.tmp-2`, `.tmp-3` and so on if that name is taken). An existing file then gets a second name, `<name>.nav.<YYYY-MM-DD_HHMM>.bak` (local time, or UTC if that is unknown; `-2`, `-3` and so on are added after the time if the name is taken), and only after that is the temporary file renamed into its place. No other file is overwritten.

If generation or writing fails, the existing file is still there unchanged. If the tool is killed or the power fails, the output is either the old file or the complete new one, but a temporary file may be left behind.

On filesystems without hard links, such as FAT and exFAT, the old file has to be renamed to its backup name instead, and there are exceptions to both:

- If the new file cannot be put in place and the old one then cannot be renamed back, there is no file at the output path. The old file is in the backup, which the error message names.
- Being stopped between the two renames leaves only the backup, which holds the old file, and the temporary file. Being stopped just before them can leave an empty `.bak` file, with the old file still in place.

### info

```
easymesh-cli info <FILE.nav>
```

Prints the version, map size, analysed flag, area, connection and ladder counts, and the bounds of a version 16 nav file.

## Status

Props are not collided with yet, and analysis (hiding spots, visibility and so on) is not generated. GMod prints a "needs nav_analyze" note when it loads such a file; the mesh is usable. The test suite runs on Linux and on Windows; the tool has not yet been tried on real Garry's Mod maps.
