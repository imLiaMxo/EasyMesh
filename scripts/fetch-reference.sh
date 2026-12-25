#!/usr/bin/env bash
# Fetch the parts of Valve's Source SDK 2013 used as the behavioural reference,
# and one of its maps for the tests. The checkout lands in .reference/sdk and
# the map in .reference/maps; both are git-ignored. Whatever is there already is
# left alone.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dest="$root/.reference/sdk"
map="$root/.reference/maps/dm_lockdown.bsp"

# Everything is made under a temporary name first, so an interrupted run leaves
# no partial checkout or map.
tmp=""
trap 'rm -rf "$tmp"' EXIT

if [ -e "$dest" ]; then
    echo "Reference already present at $dest"
else
    mkdir -p "$root/.reference"
    tmp="$(mktemp -d "$root/.reference/sdk.XXXXXX")"
    git clone --depth 1 --filter=blob:none --sparse \
        https://github.com/ValveSoftware/source-sdk-2013.git "$tmp"
    # On stdin, because Git Bash rewrites arguments that begin with a slash as
    # Windows paths.
    git -C "$tmp" sparse-checkout set --no-cone --stdin <<'PATTERNS'
/src/game/server/nav*
/src/public/bspfile.h
/src/public/gamebspfile.h
/src/public/bspflags.h
/src/public/phyfile.h
PATTERNS
    mv "$tmp" "$dest"
    echo "Reference fetched to $dest"
fi

if [ -s "$map" ]; then
    echo "Map already present at $map"
else
    mkdir -p "$root/.reference/maps"
    tmp="$(mktemp "$map.XXXXXX")"
    git -C "$dest" show HEAD:game/mod_hl2mp/maps/dm_lockdown.bsp > "$tmp"
    mv "$tmp" "$map"
    echo "Map fetched to $map"
fi
