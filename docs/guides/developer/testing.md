# Testing

Prove a change from its checkout on macOS. Both commands set their own variables and write the full output to `target/check.log`. In your own shell `cargo` may be missing from the PATH: it is in `~/.cargo/bin`.

| Command | What it runs |
| --- | --- |
| `tools/check.sh quick` | Format, check, and the tests of the changed crates and the crates that use them. While working. |
| `tools/check.sh` | Format, check with warnings as failures, distribution launcher check, all workspace tests with `HYPERIDLE_TEST_WEBKIT=1`, and database, recovery and launcher control tests unless only window code and docs changed. Before a merge. |

It exits 0 only if every step ran and passed and the tree did not change meanwhile. A full pass is recorded in the worktree's git folder; `tools/merge.sh` asks for it. Merge requires a clean pass on the current base. Merge removes the worktree and `target/`. It refuses locked worktrees and ignored files outside `target/`.

To stop a check, send TERM to that one process or press Ctrl-C; it ends everything it started. Never stop programs by name (`pkill`, `killall`): other worktrees run the same ones.

## Cores

A build runs at most 3 compilers and a test program 3 tests at a time, set in [`.cargo/config.toml`](../../../.cargo/config.toml); `tools/check.sh` and `tools/db-tests.sh` also run at low priority. By hand, prefer `tools/check.sh quick` to `cargo test -p <package>`, which compiles the libraries again with that package's features.

## Database tests

`tools/db-tests.sh` starts a throwaway PostgreSQL 18, runs the database tests and removes it. It takes the programs from `HYPERIDLE_PG_BIN`, or a built runtime in this or another worktree; [build one](../../../tools/postgres-mac/README.md) if there is none. With `HYPERIDLE_TEST_PG` set, as on GitHub, it uses that server instead. Never point it at a production cluster.

To run some of them, name the package and what `cargo test` should pick: `tools/db-tests.sh hyperidle-server --test server clock:: -- --include-ignored`.

A release also runs the longer backup and host tests. By hand, after `tools/check.sh` has built the programs:

```sh
tools/db-tests.sh hyperidle-storage --lib backup:: -- --ignored
HYPERIDLE_BIN_DIR="$PWD/target/debug" HYPERIDLE_RESOURCES="$PWD" \
    tools/db-tests.sh hyperidle-host --lib --test local -- --ignored
```

## Real agent programs

Some ignored tests drive a signed-in Claude Code or Codex against a real model. Run them by name on your own Mac; each test's ignore note says what it needs. A release does not run them.

## Two Macs

Both on one tailnet, each with a checkout. On the first, `tools/two-macs/office.py <folder>` runs a throwaway company server: two copies, its own database, a sign-in service that knows each Mac by name. It needs `target/PostgreSQL runtime`, a release build of `hyperidle-server` and HTTPS in Tailscale; every device of the tailnet can sign in while it runs. Its commands replace, kill or cut off the server while the others work:

| On both Macs | What it proves |
| --- | --- |
| `person.py <address> <other Mac> 240` | Both write into one conversation and one document at once: every message and line is there once and in its writer's order |
| `caller.py <address> <other Mac> 120` | A call through the app's own call page, with tones instead of microphones |
| `hyperidle join <folder> <address>` of the built app | Sign-in, live updates, agents on both Macs. `client.py` acts as this Mac's person, `holds.py` asks who runs an agent |

T3 Code can kill even detached programs when it stops an idle Claude session, often two minutes after a turn. Start long-running copies with `launchctl submit` (and `launchctl remove` the job once the app runs, or launchd starts it again), or stop them before the turn ends.

## Where each lane runs

Merges and pushes start nothing on GitHub: `tools/check.sh` proves a change before `tools/merge.sh` takes it. A release must pass everything.

| When | What runs |
| --- | --- |
| [`tools/app-mac/release.sh`](../../../tools/app-mac/release.sh), on your Mac | `tools/check.sh release`, the backup and host tests, and `tools/app-mac/test.sh` on the signed app and on the ones in the ZIP and DMG. A failure stops it before anything is staged |
| Publishing the draft, on GitHub ([release.yml](../../../.github/workflows/release.yml)) | `tools/db-tests.sh` on Linux. Homebrew and the server image wait for it |
