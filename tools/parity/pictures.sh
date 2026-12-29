#!/bin/sh
# Pictures screens of the old web app and of the native app from the same demo company, as
# Finn, side by side: <name>-old-<look>.png, <name>-native-<look>.png, <name>-<look>.png.
#   tools/parity/pictures.sh <old checkout> <folder> [name prefix, or names with commas] [light|dark|narrow|keys|<width>x<height>]
# "keys" writes <name>-{old,native}-keys.txt instead: Tab stops, ⇧Tab stops and names.
# The screens and their steps are in screens.json. Needs Node 24 and, as demo.sh does,
# HYPERIDLE_PG_BIN. An old checkout's npm packages must be installed.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
old=$(cd "${1:?the old checkout}" && pwd)
mkdir -p "${2:?the folder for the pictures}"
out=$(cd "$2" && pwd)
: "${HYPERIDLE_PG_BIN:?}"
cd "$root"
cargo build --locked -p hyperidle-parity -p hyperidle-host -p hyperidle-server -p hyperidle-runner \
	-p hyperidle-native --features rune/tooling
target=$(cd "${CARGO_TARGET_DIR:-target}" && pwd)
exec node tools/parity/pictures.mjs "$old" "$out" "$target" "${3:-}" "${4:-}"
