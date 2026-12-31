#!/bin/sh
# The database tests, one list for CI's "Rust PostgreSQL" job and tools/check.sh. Every line runs.
# CI names its server in HYPERIDLE_TEST_PG; without it a throwaway PostgreSQL 18 runs here (macOS).
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
[ "$(ps -o nice= -p $$)" -ge 10 ] || renice 10 -p $$ >/dev/null # as check.sh does

database=
output=
if [ -z "${HYPERIDLE_TEST_PG-}" ]; then
	. tools/env.sh
	find_postgres
	database=$root/target/check-pg
	stop_database() {
		[ -f "$database/postmaster.pid" ] || return 0
		"$HYPERIDLE_PG_BIN/pg_ctl" -D "$database" -w -t 20 -m fast stop >/dev/null 2>&1 ||
			"$HYPERIDLE_PG_BIN/pg_ctl" -D "$database" -w -t 5 -m immediate stop >/dev/null 2>&1 || return 1
	}
	stop_database # left by a run that was killed
	rm -rf "$database" "$database.log"
	cleanup() {
		result=$?
		trap "" HUP INT TERM
		rm -f "$output"
		stop_database || exit 1
		rm -rf "$database"
		# Kept after a failure, until the next run: tests cause errors on purpose, so its end says little.
		if [ "$result" -eq 0 ]; then rm -f "$database.log"; else echo "PostgreSQL's log: $database.log"; fi
	}
	trap cleanup EXIT
	trap 'exit 130' HUP INT TERM
	"$HYPERIDLE_PG_BIN/initdb" -D "$database" -U hyperidle -A trust -E UTF8 --locale=C >/dev/null
	# A random port; if something else holds it the server does not start, so try another.
	for _ in 1 2 3 4 5; do
		port=$((20000 + $(od -An -N2 -tu2 /dev/urandom) % 20000))
		if "$HYPERIDLE_PG_BIN/pg_ctl" -D "$database" -w -t 60 -l "$database.log" -o "-c listen_addresses=127.0.0.1 -p $port \
			-c unix_socket_directories='' -c max_connections=200 -c fsync=off" start >/dev/null; then
			export HYPERIDLE_TEST_PG="host=127.0.0.1 port=$port user=hyperidle dbname=postgres"
			break
		fi
	done
	[ -n "${HYPERIDLE_TEST_PG-}" ] || { tail -n 10 "$database.log"; echo "PostgreSQL did not start"; exit 1; }
fi

# Each integration test migrates an independent database. Bound concurrent DDL locks.
export RUST_TEST_THREADS=2
status=0
output=$(mktemp)
if [ -z "$database" ]; then trap 'rm -f "$output"' EXIT; fi
# Require both Cargo success and at least one passing test for each filter, also in CI.
tests() {
	package=$1
	shift
	# Cargo picks a library's features by what is selected, so `-p` compiles it and all that uses it
	# again. The Mac selects the workspace, as check.sh does; Linux cannot build the Mac's window.
	if [ "$(uname)" = Darwin ]; then
		run() { HYPERIDLE_TEST_PACKAGES=$package cargo test --locked --no-fail-fast --workspace "$@"; }
	else
		run() { cargo test --locked --no-fail-fast -p "$package" "$@"; }
	fi
	if run "$@" >"$output" 2>&1; then ok=1; else ok=0; fi
	cat "$output"
	{ [ "$ok" = 1 ] && grep -q '^test result: ok\. [1-9]' "$output"; } || { echo "error: failed or empty test run: $package $*"; status=1; }
}
# Named tests only: a package, then what cargo test takes.
if [ $# -gt 0 ]; then tests "$@"; exit $status; fi
tests hyperidle-pg --test postgres -- --ignored
tests hyperidle-storage --lib --test postgres -- --include-ignored --skip backup::
tests hyperidle-server --lib --bins --tests -- --include-ignored
tests hyperidle-runner --lib -- --ignored
tests hyperidle-runner --test database -- --ignored
tests hyperidle-parity --test compare -- --ignored the_rust
if [ -n "${database-}" ]; then
	export HYPERIDLE_BIN_DIR="$root/target/debug" HYPERIDLE_RESOURCES="$root"
	# Also builds the programs the launcher starts.
	cargo test --locked --workspace --no-run &&
		tests hyperidle --test control -- --ignored &&
		tests hyperidle-host --test startup -- --ignored || status=1
	tests hyperidle-storage --test cluster --test restart --test restore -- --ignored
fi
exit $status
