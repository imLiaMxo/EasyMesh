#!/usr/bin/env bash
# Sets the version that the app, its installer and the command-line tool say they are.
# The release workflow runs this with the version of the tag.
#
#   scripts/set-version.sh 0.3.0
#   scripts/set-version.sh 0.3.0-beta.1
set -euo pipefail

version=${1-}
number='(0|[1-9][0-9]*)'
word='(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
if [[ $# -ne 1 || ! $version =~ ^$number\.$number\.$number(-$word(\.$word)*)?$ ]]; then
  echo "\"$version\" is not a version. It has to be like 0.3.0 or 0.3.0-beta.1." >&2
  exit 1
fi

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Replaces what is between the quotes on the one line that starts as given.
stamp() {
  local file=$1 start=$2
  if [[ $(grep -c "^$start\"" "$file") -ne 1 ]]; then
    echo "$file does not have exactly one version." >&2
    exit 1
  fi
  sed -i.old "s/^\($start\)\"[^\"]*\"/\1\"$version\"/" "$file"
  rm "$file.old"
}

stamp Cargo.toml 'version = '
stamp src-tauri/Cargo.toml 'version = '
stamp src-tauri/tauri.conf.json '  "version": '
stamp ui/package.json '  "version": '
echo "The version is $version."
