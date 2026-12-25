#!/usr/bin/env bash
# Fetch the parts of Valve's Source SDK 2013 used as the behavioural reference.
# The checkout lands in .reference/sdk, which is git-ignored.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dest="$root/.reference/sdk"

if [ -e "$dest" ]; then
    echo "Reference already present at $dest"
    exit 0
fi

# Work in a temporary directory so an interrupted run leaves no partial checkout.
mkdir -p "$root/.reference"
tmp="$(mktemp -d "$root/.reference/sdk.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

git clone --depth 1 --filter=blob:none --sparse \
    https://github.com/ValveSoftware/source-sdk-2013.git "$tmp"
git -C "$tmp" sparse-checkout set --no-cone \
    '/src/game/server/nav*' \
    '/src/public/bspfile.h' \
    '/src/public/gamebspfile.h' \
    '/src/public/bspflags.h' \
    '/src/public/phyfile.h'

mv "$tmp" "$dest"
echo "Reference fetched to $dest"
