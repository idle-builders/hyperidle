# Settings check.sh, merge.sh and pictures.sh share. Source it with $root set to the checkout.

# The integration branch: what changes are compared with and merged into.
base=rust

# CI's PATH and settings. Cargo's incremental builds stay on: after one changed line they take a
# third to a quarter of the processor time, for about 1.5 GB a worktree.
export PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export MACOSX_DEPLOYMENT_TARGET=14.0 RUNE_VERIFY_MEMO=panic
export CARGO_TARGET_DIR="$root/target"
unset CARGO_INCREMENTAL CARGO_PROFILE_DEV_DEBUG RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_TARGET CARGO_BUILD_WARNINGS RUSTUP_TOOLCHAIN HYPERIDLE_TEST_PG HYPERIDLE_TEST_PACKAGES

# Sets HYPERIDLE_PG_BIN. A runtime found in another worktree is cloned here: that one may be removed.
find_postgres() {
	runtime="$root/target/PostgreSQL runtime"
	if [ -z "${HYPERIDLE_PG_BIN-}" ]; then
		if [ ! -x "$runtime/bin/pg_ctl" ]; then
			found=$({ echo "worktree $root"; git -C "$root" worktree list --porcelain; } | sed -n 's/^worktree //p' |
				while IFS= read -r tree; do
					for dir in "$tree/target/PostgreSQL runtime" "$tree/target/HyperIdle Development.app/Contents/Resources/postgres"; do
						if [ -x "$dir/bin/pg_ctl" ]; then printf '%s\n' "$dir" && exit 0; fi
					done
				done)
			if [ -n "$found" ]; then
				mkdir -p "$root/target"
				rm -rf "$runtime.part"
				cp -c -R "$found" "$runtime.part" && rm -rf "$runtime" && mv "$runtime.part" "$runtime"
			fi
		fi
		HYPERIDLE_PG_BIN="$runtime/bin"
	fi
	if ! "$HYPERIDLE_PG_BIN/pg_ctl" --version 2>/dev/null | grep -q ' 18\.'; then
		echo "no PostgreSQL 18 in $HYPERIDLE_PG_BIN; build it: tools/postgres-mac/build.sh \"$runtime\""
		unset HYPERIDLE_PG_BIN
		return 1
	fi
	export HYPERIDLE_PG_BIN HI_POSTGRES_BIN="$HYPERIDLE_PG_BIN"
}
