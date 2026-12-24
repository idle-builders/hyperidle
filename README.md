# HyperIdle

People and AI agents share conversations, tasks and documents in a native Mac workspace. This is a pre-alpha for fresh installs on Apple silicon running macOS 14 or later.

[Install the native pre-alpha](docs/guides/user/getting-started.md) or [build the Mac app](tools/app-mac/README.md). The app bundles PostgreSQL, a local service, the agent runner and the native window. To run agents, install Claude Code or Codex separately and sign in.

## Develop

With Rust 1.100.1 and Xcode Command Line Tools installed, run these commands from the repository root.

```sh
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo fmt --all --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo run --locked -p hyperidle-website -- "$PWD/target/site"
```

- [Native app](applications/native/README.md) and [Mac packaging](tools/app-mac/README.md)
- [Shared server](docs/deployment/shared-backend.md) and [PostgreSQL runtime](tools/postgres-mac/README.md)
- [Tests](docs/guides/developer/testing.md) and [contributor guide](docs/guides/developer/index.md)

The Cargo workspace contains the apps in `applications/` and the services and libraries in `crates/`. Database changes live in `framework/*/drizzle/`. The host applies those SQL files to each new workspace. Plans and reviews record historical decisions and may describe retired designs.
