#!/bin/sh
# Makes a worktree whose first build reuses the libraries another worktree already built.
#   tools/worktree.sh <folder> [git worktree add arguments]
#   tools/worktree.sh .worktrees/T-1 -b feat/T-1-name origin/main
# An existing worktree without a target folder only gets the libraries.
set -eu
[ "$(uname)" = Darwin ] || { echo "worktree.sh requires macOS" >&2; exit 1; }
[ $# -ge 1 ] || { echo "usage: tools/worktree.sh <folder> [git worktree add arguments]" >&2; exit 2; }
tools=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
folder=$1
shift
if [ ! -e "$folder/.git" ]; then
	# Git can leave a new branch behind when the destination is occupied.
	if [ -d "$folder" ] && [ -n "$(ls -A "$folder")" ]; then
		echo "not an empty folder or worktree: $folder" >&2
		exit 1
	fi
	git worktree add "$folder" "$@"
fi
folder=$(CDPATH= cd -- "$folder" && pwd -P)
trees=$(git -C "$tools" worktree list --porcelain | sed -n 's/^worktree //p')
printf '%s\n' "$trees" | grep -Fxq -- "$folder" || { echo "not a worktree of this repository: $folder" >&2; exit 1; }

"$tools/prune-builds.sh"
if [ -e "$folder/target" ] || [ ! -f "$folder/Cargo.lock" ]; then
	exit 0
fi

# Cargo compares file times across checkouts. Only keep names exclusively from registry or
# pinned git sources. Local packages (including path patches) and obsolete names must go.
libraries=$(awk -F '"' '
	/^name = / { name = $2; count[name]++ }
	/^source = "(registry|git)\+/ { count[name]-- }
	END { for (name in count) if (!count[name]) printf " %s ", name }
' "$folder/Cargo.lock")

# Prefer the matching worktree with the most crates built.
donors=$(printf '%s\n' "$trees" | while IFS= read -r tree; do
	[ -d "$tree/target/debug/build" ] && [ ! -L "$tree/target/debug/build" ] || continue
	[ -f "$tree/target/CACHEDIR.TAG" ] || continue
	cmp -s "$tree/Cargo.lock" "$folder/Cargo.lock" || continue
	printf '%s %s\n' "$(ls "$tree/target/debug/build" | wc -l | tr -d ' ')" "$tree"
done | sort -rn | cut -d' ' -f2-)

part=$(mktemp -d "$folder/target.part.XXXXXXXX")
trap 'rm -rf "$part"' EXIT
trap 'exit 1' HUP INT TERM
while IFS= read -r tree; do
	[ -n "$tree" ] || continue
	rm -rf "$part/debug"
	mkdir "$part/debug"
	# Clone under Cargo's lock. A busy donor or a failed copy leaves no usable target.
	lockf -kns -t 0 "$tree/target/debug/.cargo-build-lock" \
		cp -c -R "$tree/target/debug/build" "$part/debug/build" || continue
	for crate in "$part/debug/build/"*; do
		case "$libraries" in
			*" ${crate##*/} "*) continue ;;
		esac
		rm -rf "$crate"
	done
	cp "$tree/target/CACHEDIR.TAG" "$part/"
	# Unlike mv, rename never nests the copy inside a concurrent build.
	perl -e 'rename $ARGV[0], $ARGV[1] or die "$!\n"' "$part" "$folder/target"
	echo "libraries cloned from $tree"
	exit 0
done <<EOF_TREES
$donors
EOF_TREES
echo "nothing built to clone; the first build compiles everything"
