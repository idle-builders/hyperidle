# HyperIdle

An operating system for AI-first companies. People and AI agents share conversations, tasks and documents in a Mac workspace. Agents do the work, people check it, knowledge builds up. HyperIdle works with the agent programs you already use (`claude`, `codex`). Those programs use their own logins. You don’t need to give HyperIdle a model API key.

## Install

HyperIdle runs on Apple silicon with macOS 14 or later.

**No release is published yet.** Until then, [build the app](docs/guides/developer/getting-started.md).

From the first release on, download the DMG from the [releases page](https://github.com/idle-builders/hyperidle/releases), open it and drag HyperIdle Native to Applications. From the first stable release on, `brew tap idle-builders/tap && brew install --cask hyperidle` installs it too.

Then [set up a workspace](docs/guides/user/getting-started.md). The app bundles PostgreSQL, a local service, the agent runner and the window. To run agents, install Claude Code or Codex separately and sign in.

## Develop

With Rust 1.100.1 and Xcode Command Line Tools installed, run these commands from the repository root.

```sh
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo fmt --all --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo run --locked -p hyperidle-website -- "$PWD/target/site"
```

- [Documentation](docs/index.md): product, user guide, developer guide, deployment, architecture
- [Native app](applications/native/README.md) and [Mac packaging](tools/app-mac/README.md)
- [Shared server](docs/deployment/shared-backend.md) and [PostgreSQL runtime](tools/postgres-mac/README.md)
- [Tests](docs/guides/developer/testing.md) and [contributor guide](docs/guides/developer/index.md)

The Cargo workspace contains the apps in `applications/` and the services and libraries in `crates/`. Database changes live in `framework/*/drizzle/`. The host applies those SQL files to each new workspace. Plans and reviews record historical decisions and may describe retired designs.

## Report a problem

In the app, choose **Help → Report a problem**, or open your person page at the bottom of the sidebar and choose **Report a problem** under **This app**. GitHub opens a draft issue with your version and system filled in. Use **Help → Open Logs Folder** to find logs to attach.

You can also [open an issue directly](https://github.com/idle-builders/hyperidle/issues/new?title=Bug+report).

## Contributing

- [`CLAUDE.md`](CLAUDE.md): rules for working in this repository
- [`ETHOS.md`](ETHOS.md): builder philosophy
- [Developer guide](docs/guides/developer/index.md): building, commands, testing, formatting

## License

Apache 2.0, see [LICENSE](LICENSE).
