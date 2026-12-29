# Commands

Run from the checkout root.

| Goal | Command |
| --- | --- |
| Make a worktree that starts from built libraries | `tools/worktree.sh <folder> -b <branch> origin/main` |
| Check what you changed, while working | `tools/check.sh quick` |
| Check everything a merge needs | `tools/check.sh` |
| Merge a checked worktree into `rust` and push | `tools/merge.sh <folder> "<message>"` |
| Build optimized binaries | `cargo build --locked --workspace --release` |
| Generate the site after building | `target/release/hyperidle-website "$PWD/target/site"` |

The helper runs `tools/prune-builds.sh` across all worktrees. It clears intermediate builds in idle debug or release folders over 20 GB (`HYPERIDLE_BUILD_LIMIT_GB`) after a day without changes. Keep separate target folders so Cargo never runs another worktree’s code.

The website generator replaces its output directory. Set `HYPERIDLE_SITE_BASE=/studio/` to serve under a path prefix.

## Mac app

| Goal | Command |
| --- | --- |
| Build the PostgreSQL runtime | `tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"` |
| Build the development app | `tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"` |
| Test the built app | `tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"` |
| Rehearse a release | `tools/app-mac/release.sh --dry-run "$PWD/target/rehearsal"` |

See [Mac development app](../../../tools/app-mac/README.md) for archives and releases, and [Build HyperIdle](getting-started.md) to start.

## Database

Migrations are hand-written SQL in `framework/*/drizzle/`; see the [migration notes](../../../framework/db/drizzle/README.md). A shared server's migrations are applied as in the [shared backend guide](../../deployment/shared-backend.md#start-the-server).
