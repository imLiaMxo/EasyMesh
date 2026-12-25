# EasyMesh

EasyMesh is a Rust library and command-line tool that turns Source engine `.bsp` maps into Garry's Mod `.nav` files without running the game. It is in early development. The generation method follows Valve's published navigation mesh generator from the Source SDK 2013; no SDK code is included in this repository (`scripts/fetch-reference.sh` downloads a local, git-ignored copy for development reference).

## Command line

Run the tool with `cargo run --release -p easymesh-cli --` followed by a command.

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

The output is refused if it is the map itself or ends in `.bsp`. An existing file is never overwritten. It is first renamed to `<name>.nav.<YYYY-MM-DD_HHMM>.bak` (local time, or UTC if that is unknown; `-2`, `-3` and so on are added if the name is taken). The new mesh is written to `<name>.nav.tmp` and renamed into place. If generation fails, nothing on disk changes; if writing fails, the old file is put back.

### info

```
easymesh-cli info <FILE.nav>
```

Prints the version, map size, analysed flag, area, connection and ladder counts, and the bounds of a version 16 nav file.

## Status

Props are not collided with yet, and analysis (hiding spots, visibility and so on) is not generated. GMod prints a "needs nav_analyze" note when it loads such a file; the mesh is usable. The tool has so far only been tested on Linux.
