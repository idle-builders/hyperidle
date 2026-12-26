#!/bin/sh
# Records what an agent reads in the old app into crates/runner/tests/recorded.
#   tools/parity/record-prompts.sh <old checkout, npm packages installed>    (Node 24 on PATH)
set -eu
old=$(cd "${1:?the old checkout}" && pwd)
cd "$(dirname "$0")/../.."
repo=$(pwd)
# Run from the old checkout: tsx reads the package paths of the folder it starts in.
cd "$old"
node_modules/.bin/tsx "$repo/tools/parity/prompts.mjs" "$old" "$repo/crates/runner/tests/recorded"
