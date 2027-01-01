#!/bin/sh
# Proves a change in this checkout, with one result; the exit code is 0 only if all of it passed.
#   tools/check.sh          before a merge: format, check, all tests, database tests if server code changed
#   tools/check.sh quick    while working: format, check, tests of the changed crates and their users
#   tools/check.sh release  for release.sh: as before a merge, and always the database tests
set -eu -o pipefail
[ "$(uname)" = Darwin ] || { echo "check.sh requires macOS" >&2; exit 1; }
mode=${1:-full}
case "$#:$mode" in
	0:full | 1:quick) every= ;;
	1:release) mode=full every=1 ;;
	*) echo "usage: tools/check.sh [quick | release]" >&2; exit 2 ;;
esac
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
# Below everything else on the Mac, which costs nothing while it has nothing else to do.
[ "$(ps -o nice= -p $$)" -ge 10 ] || renice 10 -p $$ >/dev/null
. tools/env.sh
fail() { echo "FAIL: $1" >&2; exit 1; }

mkdir -p target
exec 9>>target/check.lock
lockf -s -t 0 9 || fail "another check is running in this worktree"
proof=$(git rev-parse --absolute-git-dir)/hyperidle-check
[ "$mode" = quick ] || rm -f "$proof"
free=$(df -k . | awk 'NR == 2 { print int($4 / 1048576) }')
[ "$free" -ge 8 ] || fail "only $free GB of disk free, 8 needed"

log=$root/target/check.log
: >"$log"
scratch=$(mktemp -d /private/tmp/hic.XXXXXX)
child=
status=0
passed=0 ignored=0 clean=clean

interrupted() {
	trap '' HUP INT TERM
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null || true
		wait "$child" 2>/dev/null || true
	fi
	printf '\nFAIL: interrupted\n'
	exit 130
}
trap 'rm -rf "$scratch"' EXIT
trap interrupted HUP INT TERM

# Runs a command in a process group of its own and ends all of it after the time limit.
limited='
	my $limit = shift;
	my $pid = fork // die "fork: $!";
	if (!$pid) { setpgrp 0, 0; $SIG{INT} = $SIG{QUIT} = "DEFAULT"; exec @ARGV; die "exec: $!\n" }
	sub end {
		$SIG{$_} = "IGNORE" for qw(ALRM HUP INT TERM);
		kill "TERM", -$pid;
		# Time for everything in the group to stop what it started, as db-tests.sh does its database.
		for (1 .. 300) { waitpid $pid, 1; last unless kill 0, -$pid; select undef, undef, undef, 0.1 }
		kill "KILL", -$pid;
		exit shift;
	}
	$SIG{ALRM} = sub { print "time limit of $limit seconds passed\n"; end(124) };
	$SIG{$_} = sub { end(130) } for qw(HUP INT TERM);
	alarm $limit;
	waitpid $pid, 0;
	my $code = $?;
	kill "KILL", -$pid;
	exit($code & 127 ? 128 + ($code & 127) : $code >> 8);
'

# The part of a failed step's output that says what failed, at most about 60 lines.
failures() {
	grep -E '^test .* (FAILED|running for over .* seconds)$|^time limit|^test-limit:|^no PostgreSQL' "$1" | cut -c1-400 | sed -n '1,15p' || true
	# Failed tests if there are any, otherwise the compiler's or rustfmt's complaints.
	start='^(error|warning|Diff in |FATAL:|pg_ctl:|initdb:)'
	if grep -q '^---- ' "$1"; then start='^---- |panicked at '; fi
	awk -v start="$start" '
		/^(error|warning|failures:|note: run with|test result: FAILED)|^ *(Compiling|Checking|Finished|Running|Doc-tests) / { show = 0 }
		$0 ~ start { show = 1; lines = 0 }
		show && NF && ++lines <= 12 { print substr($0,1,400) }
	' "$1" >"$scratch/failures"
	if [ -s "$scratch/failures" ]; then head -n 45 "$scratch/failures"; else tail -n 20 "$1" | cut -c1-400; fi
}

# step <name> <seconds> <command...>
step() {
	name=$1 limit=$2
	shift 2
	printf '%-9s ' "$name"
	printf '\n=== %s: %s\n' "$name" "$*" >>"$log"
	started=$(date +%s)
	perl -e "$limited" "$limit" "$@" </dev/null >"$scratch/step" 2>&1 9>&- &
	child=$!
	code=0
	wait "$child" || code=$?
	child=
	note=
	case $name in
		tests | database)
			counts=$(awk '
				/^running [0-9]+ tests?$/ { pending++; total += $2 }
				/^test result: ok\. [0-9]+ passed; 0 failed; [0-9]+ ignored;/ { pending--; p += $4; i += $8 }
				END { print p+0, i+0; exit (pending || !p || total != p+i) }
			' "$scratch/step") || { [ "$code" -ne 0 ] || echo "error: missing or incomplete test results" >>"$scratch/step"; code=1; }
			set -- $counts
			passed=$((passed + $1))
			ignored=$((ignored + $2))
			note="$1 passed, $2 ignored"
			;;
	esac
	cat "$scratch/step" >>"$log"
	if [ "$code" -eq 0 ]; then result=ok; else result=FAILED status=1; fi
	echo "$result $(($(date +%s) - started))s $note"
	[ "$code" -eq 0 ] || failures "$scratch/step"
}

# The crates that differ from the base and those that use them; nothing means all.
affected() {
	crates=
	while IFS= read -r file; do
		case $file in
			'') ;;
			crates/*/* | applications/*/*)
				manifest=$(printf '%s\n' "$file" | cut -d/ -f1,2)/Cargo.toml
				crate=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$manifest" 2>/dev/null | sed -n '1p' || true)
				[ -n "$crate" ] || return 0
				crates="$crates $crate"
				;;
			docs/*) crates="$crates hyperidle-website" ;;
			*) return 0 ;;
		esac
	done <<END
$changed
END
	for crate in $(printf '%s\n' $crates | awk '!seen[$0]++'); do
		perl -e 'alarm 120; exec @ARGV' cargo tree --locked --workspace -i "$crate" --prefix none --format '{p}' 2>>"$log" || echo --workspace
	done | awk -v root="($root/" '$1 == "--workspace" { all = 1 } index($0, root) && !seen[$1]++ { list = list (list ? " " : "") $1 }
		END { if (!all) print list }'
}

# Include edits undone during the run and ignored build inputs.
tree() {
	git rev-parse HEAD
	dirty=$(git status --porcelain --ignore-submodules=none)
	ignored_inputs=$(git ls-files -oi --exclude-standard -- crates applications framework plugins tools docs .cargo ':!applications/website/dist' ':!**/.DS_Store')
	[ -z "$dirty$ignored_inputs" ] || clean=dirty
	printf '%s\n' "$dirty" "$ignored_inputs"
	git ls-files -z -co --exclude-standard | xargs -0 stat -f '%Fm %z %N' 2>&1 || [ -n "$(git ls-files -d)" ]
}
tree >"$scratch/before"
head=$(head -1 "$scratch/before")
ref=origin/$base
git rev-parse -q --verify "$ref" >/dev/null || ref=$base
fork=$(git merge-base "$head" "$ref") || fail "no common commit with $ref"
changed=$({ git diff --name-only --no-renames "$fork"; git ls-files -o --exclude-standard; printf '%s\n' "$ignored_inputs"; } | sed '/^$/d' | sort -u)
export CARGO_BUILD_WARNINGS=deny

step format 120 cargo fmt --all --check
step check 1800 cargo check --locked --workspace --all-targets --keep-going
if [ "$mode" = full ]; then
	step launcher 1800 cargo check --locked --workspace --features hyperidle/distribution --all-targets
	selected=
else
	selected=$(affected)
fi
step tests 2700 env HYPERIDLE_TEST_WEBKIT=1 HYPERIDLE_TEST_PACKAGES="$selected" \
	cargo test --locked --no-fail-fast --workspace

# Only these cannot change what the database tests see. An empty difference runs them.
window='^(applications/(native|website)|crates/(audio|editor|spell|viewer|login|menu)|docs)/'
if [ "$mode" = full ] && { [ -n "$every" ] || [ -z "$changed" ] || printf '%s\n' "$changed" | grep -vE "$window" >/dev/null; }; then
	step database 2700 tools/db-tests.sh
elif [ "$mode" = full ]; then
	echo "database  not needed: only window code and documents differ from $ref"
fi

tree >"$scratch/after"
if ! cmp -s "$scratch/before" "$scratch/after"; then
	status=1
	echo "the tree changed during the run; run it again:"
	diff "$scratch/before" "$scratch/after" | sed -n 's/^[<>] //p' | sed 's/^[0-9.]* [0-9]* //; s/^[ MADRCU?!]\{2\} //' | sort -u | sed -n '1,8p' || true
fi

if [ "$mode" = quick ]; then
	echo "quick, not a merge check: no database or distribution; tests ran for ${selected:-every package}"
elif [ "$status" -eq 0 ]; then
	printf '%s %s %s\n' "$head" "$clean" "$fork" >"$proof.tmp" || fail "cannot write $proof"
	mv "$proof.tmp" "$proof"
fi
if [ "$status" -eq 0 ]; then result=PASS; else result=FAIL; fi
echo "$result $(git rev-parse --short "$head") ($clean tree): $passed passed, $ignored ignored. Log: $log"
exit "$status"
