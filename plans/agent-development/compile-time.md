# Compile time (T-sjjr5q)

10 cores (8 fast), 32 GB, Cargo and rustc 1.100.1, Apple ld 1167.5, other agents building all along (load 8 to 30). Read processor time (user + system); wall time moves with the load. "All test programs" is `cargo test --no-run --workspace`.

## Before and after

| | Before | After |
| --- | --- | --- |
| All test programs, empty target, processor time | 1396 s | 952 s |
| The same, wall time at 3 cores | 530 s | 328 s |
| One line in the server, then all test programs: processor / wall | 105 to 112 s / 32 to 38 s | 18 s / 6 to 7 s |
| One line in the runner | 40 s / 12 s | 8 s / 3 s |
| One line in the native app | 38 s / 19 s | 9 s / 6 s |
| Extra compiling inside `tools/check.sh` for the database tests | 117 crates, 314 s, 1.5 GB | none |
| Integration test programs, server and runner | 36 and 18 | 2 and 2 |
| `target/debug` of a checked worktree | 4.3 GB | about 3.5 GB |
| Compilers one build runs at once | 10 | 3 |

Measured before the package removal of T-82wbkt landed. After it, a full `tools/check.sh` under load 13 took 11 minutes: tests 421 s, database tests 213 s, against limits of 2700 s each. The longest test program in them ran 72 s, against `test-limit.sh`'s 900 s.

The first starting point, with 10 cores and load 12 rising to 91: 380 s wall, 1400 s processor. The line times for server and runner "before" were taken after the profile change, which does not touch them; the native line without incremental builds is what `tools/check.sh` did before.

## What made it slow

| Cause | Change | Gain |
| --- | --- | --- |
| `tools/check.sh` turned incremental builds off | Left on | A changed line: a third to a quarter of the processor time |
| Each `-p` in `db-tests.sh` picked other features, so libraries and our crates were compiled again | The Mac selects the workspace and `test-limit.sh` runs only that package's programs | 117 crates and 314 s a check |
| 54 test programs each linked with the whole server or runner | One program each; `plugin_sources` and the real-agent tests apart | A server line: 105 s to 60 s before incremental |
| Dependencies at level 2, procedural macros and build scripts too | Level 1; the slowest macros unoptimised | 1396 s to about 950 s |
| Nothing held a build back | 3 compilers, 3 tests at a time, checks at `nice` 10 | Room for the other systems |

## Measured, not taken

| Way | Result |
| --- | --- |
| Dependencies unoptimised | Builds in 475 s, but the tests take 322 s of processor time, not 58 s (native 114 s, not 25 s), and native's `__eh_frame` is 16.67 of the 16.78 MB ld allows |
| Debug line tables | Not needed: panics and failed tests name file and line without them |
| `taskpolicy -c utility` | A build alone took 29, 17 and 21 s where `nice -n 10` took 19, 17 and 18 s |
| `taskpolicy -b` | 114 s, not 17 s |

`split-debuginfo` has nothing to split without debug information. Release settings are unchanged.

## Cores across worktrees (not built)

Cargo takes a shared pool from `CARGO_MAKEFLAGS=--jobserver-auth=fifo:<path>` and then ignores `jobs`. Tried on a small build: empty pool 1 compiler at once, 5 tokens 6, no pool 3. With 5 tokens a build alone runs 6 compilers and five builds run at most 10, where 3 each makes 15. It needs a process that holds the pipe open and refills it, since a killed build keeps its tokens. Not built.

## Splitting `applications/native` (not done)

One crate of 96,000 lines, 41,000 of them tests. With incremental builds a changed line costs 9 s of processor time, so a split would now save little for the edit loop and would mostly help the first build and `cargo check` of a fresh worktree.

In the way: 23 of its 44 modules, 43,000 of 54,000 lines of code, use each other in one circle. A commit touches 3 modules at the median and 7 at the 75th percentile, most often `main`, `reader`, `design`, `work` and `navigation`.

If it is done: take out `design` first (12,000 lines, the second most used module). It reaches back only into `field`, `load`, `local`, `sidebar_lists` and `spelling`, 17 references. That moves well over 500 lines, and screens would be split only after the circle is broken.

## Open

- `cargo test -p <package>` by hand still compiles for that package's features. Cargo's `resolver.feature-unification = "workspace"` would end it; it is not in 1.100.1's stable settings.
- A shell that sets `CARGO_INCREMENTAL=0` and then runs `tools/check.sh` compiles our crates again at each switch between its own `cargo` and the check.
