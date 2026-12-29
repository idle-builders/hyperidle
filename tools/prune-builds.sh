#!/bin/sh
# Drops Cargo's intermediate builds in oversized, idle profile folders.
#   tools/prune-builds.sh [worktree...]       all worktrees of this repository by default
set -eu
[ "$(uname)" = Darwin ] || { echo "prune-builds.sh requires macOS" >&2; exit 1; }
limit=${HYPERIDLE_BUILD_LIMIT_GB-20}
tools=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)

if [ $# -eq 0 ]; then
	git -C "$tools" worktree list --porcelain | sed -n 's/^worktree //p'
else
	printf '%s\n' "$@"
fi | while IFS= read -r tree; do
	tree=$(CDPATH= cd -- "$tree" && pwd -P) || continue
	[ ! -L "$tree/target" ] && [ -f "$tree/target/CACHEDIR.TAG" ] || continue
	for profile in "$tree/target/debug" "$tree/target/release"; do
		[ ! -L "$profile" ] && [ -f "$profile/.cargo-build-lock" ] || continue
		[ "$(du -sk "$profile" 2>/dev/null | cut -f1)" -gt $((limit * 1024 * 1024)) ] || continue
		(
			lockf -s -t 0 9 || exit 0
			# Cargo releases its lock before running tests. Even a day-old test may be running.
			[ -z "$(find "$profile" -mtime -1 -print -quit)" ] || exit 0
			lsof -Fnc -d txt,cwd | awk -v tree="n$tree/" -v profile="n$profile/" '
				/^c/ { cargo = ($0 == "ccargo") }
				index($0, profile) == 1 || (cargo && index($0 "/", tree) == 1) { busy = 1 }
				END { exit !busy }
			' && exit 0
			echo "pruning $profile (over $limit GB)"
			rm -rf "$profile/build" "$profile/incremental"
		) 9<"$profile/.cargo-build-lock"
	done
done
