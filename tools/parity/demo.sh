#!/bin/sh
# Opens the native app on the demo company as Finn, in a throwaway profile.
# HYPERIDLE_PG_BIN is the folder holding PostgreSQL 18's programs.
set -eu
cd "$(dirname "$0")/../.."
: "${HYPERIDLE_PG_BIN:?}"
cargo build --locked -p hyperidle-parity -p hyperidle-host -p hyperidle-server -p hyperidle-runner -p hyperidle-native
profile=$(mktemp -d /tmp/hiw.XXXXXX)
trap 'rm -rf "$profile"' EXIT
"${CARGO_TARGET_DIR:-target}/debug/hyperidle-parity" "$profile"
