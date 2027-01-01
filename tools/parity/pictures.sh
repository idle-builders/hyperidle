#!/bin/sh
# Pictures screens of the old web app and of the native app from the same demo company, as
# Finn, side by side: <name>-old-<look>.png, <name>-native-<look>.png, <name>-<look>.png.
#   tools/parity/pictures.sh <old checkout> <folder> [name prefix, or names with commas] [light|dark|narrow|keys|<width>x<height>]
# "keys" writes <name>-{old,native}-keys.txt instead: Tab stops, ⇧Tab stops and names.
# One run at a time: a second one waits. The screens and their steps are in screens.json.
# Needs Node 24 and PostgreSQL 18 (found as check.sh finds it; HYPERIDLE_NODE_BIN and
# HYPERIDLE_PG_BIN override). An old checkout's npm packages must be installed.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
old=$(cd "${1:?the old checkout}" && pwd)
mkdir -p "${2:?the folder for the pictures}"
out=$(cd "$2" && pwd)
. "$root/tools/env.sh"
find_postgres
node=${HYPERIDLE_NODE_BIN:-/opt/homebrew/opt/node@24/bin}
case $("$node/node" --version 2>/dev/null) in
	v24.*) ;;
	*) echo "no Node 24 in $node; install node@24 or set HYPERIDLE_NODE_BIN" >&2; exit 1 ;;
esac
PATH="$node:$PATH"
cd "$root"
cargo build --locked -p hyperidle-parity -p hyperidle-host -p hyperidle-server -p hyperidle-runner \
	-p hyperidle-native --features rune/tooling
target=$CARGO_TARGET_DIR
exec node tools/parity/pictures.mjs "$old" "$out" "$target" "${3:-}" "${4:-}"
