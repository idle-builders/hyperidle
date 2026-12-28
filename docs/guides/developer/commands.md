# Commands

Run from the checkout root.

| Goal | Command |
| --- | --- |
| Check formatting | `cargo fmt --all --check` |
| Check all targets | `cargo check --locked --workspace --all-targets` |
| Run the default tests | `cargo test --locked --workspace` |
| Build optimized binaries | `cargo build --locked --workspace --release` |
| Generate the site after building | `target/release/hyperidle-website "$PWD/target/site"` |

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
