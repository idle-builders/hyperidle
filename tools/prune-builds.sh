#!/bin/sh
# Removes our own builds older than a day from a shared build folder; downloaded crates stay.
#   tools/prune-builds.sh [build folder]
# Cargo builds a crate anew for every worktree and every change and never removes the last one.
set -eu
dir=${1-${CARGO_TARGET_DIR-target}}
[ -n "$dir" ] || { echo "empty build folder" >&2; exit 1; }
target=$(CDPATH= cd -- "$dir" && pwd -P)
builds="$target/debug/build"
if [ ! -f "$target/CACHEDIR.TAG" ] || [ ! -d "$builds" ] || [ -L "$builds" ] || [ ! -f "$target/debug/.cargo-build-lock" ]; then
	echo "no builds in $target" >&2
	exit 1
fi
# Waits for a running cargo, and keeps a new one waiting.
cd "$builds"
lockf -k "$target/debug/.cargo-build-lock" \
	find . -mindepth 2 -maxdepth 2 -path "./hyperidle-*/*" -mtime +0 -exec rm -rf {} +
du -sh "$target"
