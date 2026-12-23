# Mac development app

Build on the Mac that will run the app. Install Xcode Command Line Tools and the repository Rust toolchain. From the repository root, choose a new directory for the PostgreSQL runtime.

```sh
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"
open "$PWD/target/HyperIdle Development.app"
```

Finder opens a private workspace in `~/Library/Application Support/HyperIdle Development`. Existing Electron profiles stay separate. The test uses a temporary home directory, moves the signed bundle, and checks that the window can reopen on the same host with only system tools on PATH. Closing the window leaves the host running. Stop it before moving or replacing the bundle.

```sh
"target/HyperIdle Development.app/Contents/MacOS/hyperidle" stop "$HOME/Library/Application Support/HyperIdle Development"
```

The build includes PostgreSQL, both migration histories, bundled plugins, the speech helper, the launcher, native window, host, server and runner. Agent programs and their sign-ins remain external. This build uses a local ad hoc signature. Distribution still requires release signing, notarization and upgrade testing.
