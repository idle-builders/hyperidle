#!/bin/sh
# Squash-merges a checked worktree's branch into the integration branch, pushes it and removes the worktree.
#   tools/merge.sh <worktree> "<message>" [integration branch]
set -eu -o pipefail
[ $# -ge 2 ] && [ $# -le 3 ] || { echo "usage: tools/merge.sh <worktree> \"<message>\" [branch]" >&2; exit 2; }
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
. "$root/tools/env.sh"
refuse() { echo "not merged: $1" >&2; exit 1; }
into=${3:-$base}
message=$2
git check-ref-format "refs/heads/$into" || refuse "invalid branch"
case $into in
	-* | main | */main) refuse "main only takes pull requests" ;;
esac
work=$(CDPATH= cd -- "$1" && pwd -P) || refuse "no such worktree: $1"
[ "$(git -C "$work" rev-parse --show-toplevel)" = "$work" ] || refuse "not a worktree: $work"
branch=$(git -C "$work" symbolic-ref -q HEAD) || refuse "$work is not on a branch"
branch=${branch#refs/heads/}
[ "$branch" != "$into" ] && [ "$branch" != main ] || refuse "$work is on $branch"
gitdir=$(git -C "$work" rev-parse --absolute-git-dir)
[ -d "$work/target" ] || refuse "run tools/check.sh in $work"
exec 9>>"$work/target/check.lock"
lockf -s -t 0 9 || refuse "check in progress"
clean() {
	changes=$(git -C "$1" status --porcelain --ignore-submodules=none)
	[ -z "$changes" ] || refuse "uncommitted work in $1"
}
removable() {
	[ ! -f "$gitdir/locked" ] || refuse "worktree locked: $work"
	ignored=$(git -C "$work" ls-files -oi --exclude-standard --directory | sed '/^target\/$/d')
	[ -z "$ignored" ] || refuse "ignored files outside target in $work: $(echo "$ignored" | sed -n '1,5p' | tr '\n' ' ')"
}
clean "$work"
removable
head=$(git -C "$work" rev-parse HEAD)
checkout=$(git -C "$work" worktree list --porcelain | awk -v branch="branch refs/heads/$into" '
	/^worktree / { tree = substr($0, 10) } $0 == branch { print tree }')
[ -n "$checkout" ] || refuse "no worktree has $into checked out"
clean "$checkout"
cd "$checkout"
git fetch -q origin "refs/heads/$into" || refuse "cannot fetch $into from origin"
before=$(git rev-parse FETCH_HEAD)
git merge-base --is-ancestor "$before" "$head" ||
	refuse "$branch is behind origin/$into: rebase, run tools/check.sh and merge again"
grep -Fxq "$head clean $before" "$gitdir/hyperidle-check" 2>/dev/null ||
	refuse "no clean pass for $head on $before; run tools/check.sh in $work"
git merge-base --is-ancestor HEAD "$before" || refuse "$into has commits origin does not have"
[ "$(git rev-parse "$head^{tree}")" != "$(git rev-parse "$before^{tree}")" ] || refuse "nothing to merge"

# Push the exact checked tree before touching the checkout. A rejected push needs no reset.
merged=$(git commit-tree "$head^{tree}" -p "$before" -m "$message")
git push -q --force-with-lease="refs/heads/$into:$before" origin "$merged:refs/heads/$into" ||
	refuse "origin refused the push; rebase, check and merge again"
[ "$(git ls-remote origin "refs/heads/$into" | cut -f1)" = "$merged" ] ||
	{ echo "pushed $merged but could not verify origin/$into; kept $work" >&2; exit 1; }
[ "$(git symbolic-ref HEAD)" = "refs/heads/$into" ] && git merge -q --ff-only --no-overwrite-ignore "$merged" ||
	{ echo "pushed $merged; could not update $checkout" >&2; exit 1; }
echo "merged $branch into $into as $(git -C "$checkout" rev-parse --short HEAD) and pushed"

# New worktrees clone libraries from a built checkout, and those only change with Cargo.lock:
# the crates of this repository are compiled again anyway, so no build is needed otherwise.
if [ ! -d "$checkout/target/debug/build" ] || ! git -C "$checkout" diff --quiet "$before" HEAD -- Cargo.lock; then
	echo "building $checkout for new worktrees to clone"
	(cd "$checkout" && CARGO_TARGET_DIR="$checkout/target" perl -e 'alarm 1800; exec @ARGV' \
		cargo build -q --locked --workspace --all-targets) || echo "warning: merged, but that build failed" >&2
fi

# Keep a PostgreSQL runtime before the worktree that may hold the only one goes.
(root=$checkout find_postgres) >/dev/null || true
[ "$(git -C "$work" symbolic-ref HEAD)" = "refs/heads/$branch" ] &&
	[ "$(git -C "$work" rev-parse HEAD)" = "$head" ] || { echo "worktree changed; kept $work"; exit 1; }
removable
git worktree remove "$work"
git update-ref -d "refs/heads/$branch" "$head"
git config --remove-section "branch.$branch" 2>/dev/null || true
echo "removed $work and $branch"
