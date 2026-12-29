# Worktrees share what is already built (T-krjg37)

`tools/worktree.sh` clones the `target/debug/build` folder of another worktree (`cp -c`, an APFS clone: seconds, no space) and keeps only registry and pinned git packages listed in the matching lockfile. As with any Cargo build, leave downloaded sources untouched.

## Numbers

Apple silicon, 10 cores, Cargo 1.100.1, other agents building at the same time (load 8 to 35, so read differences under 30 percent as noise). Command: `cargo build --workspace --all-targets`. "Lean" is `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`. Since [compile-time](compile-time.md) there is no debug information by default, checks build incrementally, and the profile differs from the one measured here.

| Lean | Empty | Clone (chosen) | sccache 0.23 |
| --- | --- | --- | --- |
| First build in a fresh worktree | 267 s | 32 to 38 s | 57 s (filling the cache: 242 s) |
| Two worktrees at once | 658 s | 76 s | 108 s |
| After one line in the native app | 17 s | 18 s | 16 s |
| After one line in the server | 21 s | 25 s | 23 s |
| Disk for one more worktree | about 3.9 GB | 1.2 to 1.6 GB | 2.8 GB |

| Cargo's defaults | Empty | Clone |
| --- | --- | --- |
| First build | 364 s | 69 s |
| Two at once | 863 s | 150 s |
| After one line in the native app | 5 s | 5 s |
| After one line in the server | 12 s | 11 s |
| Disk for one more worktree | about 10 GB | about 6 GB |

`cargo check --workspace --all-targets` in a fresh worktree: 77 s empty, 12 s cloned from a worktree that had checked.

In the empty lean build library crates are 1600 of 1845 compile seconds (longest: rune-runtime 118 s, aws-lc-sys's build script 70 s, rune-text 63 s).

## Why our crates are always compiled

Cargo decides by file times, and does not see that `env!("CARGO_MANIFEST_DIR")` points into another worktree. Tried: worktree 2 was checked out, then worktree 1 changed a constant and built. With our builds left in the clone, worktree 2 printed worktree 1's constant and path and compiled nothing. With them removed it printed its own, built and passed the workspace's default tests (1551) after worktree 1 was deleted. Build script records can retain old paths. Cargo resolves the new output directory when linking.

Setting file times from the source worktree would save at most the 30 seconds our crates take, so it is not done.

## Limits

- The donor is the worktree with the same `Cargo.lock` and the most crates built. A donor built with another profile or other settings gives less or nothing; Cargo then compiles as usual.
- Only `target/debug` is cloned. Release builds start cold.
- A worktree made by plain `git worktree add` gets the libraries when `tools/worktree.sh <folder>` is run on it before its first build.
- The script clears intermediate builds in idle debug or release folders over 20 GB after a day without changes.

## Ways not chosen

- **One `build.build-dir` for all worktrees.** Unsafe: our crates have the same identity in every worktree. A second worktree compiled nothing after the first had built (1 s) and so ran the first one's programs. Builds also queue on one lock.
- **sccache 0.23.0** (`SCCACHE_BASEDIRS_GIT_ROOT`). Works, but slower than the clone, uses more disk, compiles binaries and proc macros every time, needs a server and an install on each machine, and needs `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR` or it reuses another worktree's path.
- **kache** (read, not run). Young (first public in February 2026) wrapper around the compiler that decides by itself what counts as the same input; a wrong decision is a wrong build. Needs an install.
- **Cargo's fine-grained locking** and **checksum freshness** are nightly only.
- **Linker and split-debuginfo**: unchanged. macOS dev builds already default to `split-debuginfo = "unpacked"`, and a one-line change builds in seconds. Other linkers were not measured.
