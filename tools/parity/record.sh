#!/bin/sh
# Records the old server's answers to crates/parity/cases into crates/parity/recorded.
#   tools/parity/record.sh <old checkout, npm packages installed>    (Node 24 on PATH)
# Compare the Rust server with them (a throwaway PostgreSQL in HYPERIDLE_TEST_PG):
#   cargo test --locked -p hyperidle-parity --test compare -- --ignored the_rust_server
# After a fix, the same with HYPERIDLE_PARITY_ACCEPT=1 rewrites crates/parity/open.txt.
set -eu
old=$(cd "${1:?the old checkout}" && pwd)
cd "$(dirname "$0")/../.."
HYPERIDLE_PARITY_OLD="$old" cargo test --locked -p hyperidle-parity --test compare -- --ignored --exact record
