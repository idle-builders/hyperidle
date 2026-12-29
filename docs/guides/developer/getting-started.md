# Build HyperIdle

Use an Apple silicon Mac with macOS 14 or later. Install Xcode Command Line Tools, Git and Rust 1.100.1 with rustfmt.

```sh
git clone --branch rust https://github.com/idle-builders/hyperidle.git
cd hyperidle
export MACOSX_DEPLOYMENT_TARGET=14.0
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"
open "$PWD/target/HyperIdle Development.app"
```

The PostgreSQL build downloads pinned source and verifies the checksum. Both packaging scripts expect fresh output paths, so move the old app and runtime away before building again.

To run agents, install Claude Code or Codex and sign in to it. The [user guide](../user/getting-started.md) covers the first start. A development build keeps its workspaces in `~/Library/Application Support/HyperIdle Development`, apart from a released app's (see [Laptop](../../deployment/laptop.md)).

On macOS, run `tools/worktree.sh .worktrees/fix -b fix/name origin/main` to create a worktree and copy cached libraries from an idle worktree with the same `Cargo.lock`. For an existing worktree without a `target` folder, run `tools/worktree.sh <folder>`. `rust-toolchain.toml` pins Rust and requests rustfmt.

## Project layout

| Folder | What lives there |
|---|---|
| `applications/` | The Mac window (`native`) and the site generator (`website`) |
| `crates/` | Server, runner, host, launcher, storage and the other libraries and programs |
| `framework/` | Database migrations for the server and the runner |
| `plugins/` | The plugins the app and the server ship with |
| `tools/` | Mac packaging, the PostgreSQL build, release helpers |

Next: [commands](commands.md) and [testing](testing.md).
