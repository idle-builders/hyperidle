# Mac development app

The app is for Apple silicon only. Build on such a Mac. Install Xcode Command Line Tools and the repository Rust toolchain. From the repository root, choose a new directory for the PostgreSQL runtime.

```sh
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"
open "$PWD/target/HyperIdle Development.app"
```

With no workspace, the app asks for your name and company or lets you join a shared workspace. Later launches reopen the last workspace if it is still selected. Creating your first local workspace uses `~/Library/Application Support/HyperIdle Development/Local`. The test uses a temporary home directory, moves the signed bundle, and checks that the window can reopen on the same host with only system tools on PATH. Closing the window leaves the host running, and HyperIdle stays in the menu bar with **Open HyperIdle** and **Stop HyperIdle**. The icon is a small app inside the bundle (`Contents/Helpers`, from `crates/menu`). Stop the workspaces before moving or replacing the bundle.

```sh
"target/HyperIdle Development.app/Contents/MacOS/hyperidle" stop "$HOME/Library/Application Support/HyperIdle Development/Local"
```

The build includes PostgreSQL, both migration histories, bundled plugins, the speech helper, the launcher, native window, menu bar icon, host, server and runner. Agent programs and their sign-ins remain external. This build uses a local ad hoc signature. Use the release script below for distribution. macOS ties **Start at login** to the signature, so after a rebuild it may refuse to start an ad hoc build at login. A Developer ID build keeps working across updates.

## Rehearse local archives

Choose a new output directory. The script unpacks the ZIP and mounts the DMG read-only. It runs the relocated app test on both copies before saving the archives.

```sh
tools/app-mac/archives.sh "$PWD/target/HyperIdle Development.app" "$PWD/target/Test archives"
```

Keep these files local. The app has the development bundle identifier and an ad hoc signature. This checks archive integrity and startup. It does not exercise Gatekeeper on a download, notarization or an installed app upgrade.

## Cut a release

The version of the whole app is `[workspace.package] version` in the root `Cargo.toml`: `X.Y.Z`, or `X.Y.Z-rc.N` for a pre-release. The released app's name and id are in `common.sh`.

1. For a new version, update `Cargo.toml` and `appVersion` in `deploy/chart/Chart.yaml`, run `cargo check` so `Cargo.lock` follows, then commit and push.
2. Run `tools/app-mac/release.sh`. It builds PostgreSQL, runs every test, builds the app, signs, notarizes, staples and checks them, and puts `HyperIdle-<version>-arm64.dmg`, `HyperIdle-<version>-arm64.zip` and `native-mac.json` (the ZIP's name, size and SHA-512 sum) on a draft GitHub release.
3. Try the DMG, then publish the draft with the command it prints. Publishing makes the git tag, and installed apps load the release on their own (`crates/menu/src/update.rs`: they take only an app signed as they are, with the version `native-mac.json` says). If staging fails, check GitHub for an incomplete draft before retrying. The script leaves existing releases and drafts alone.

Once per Mac, run `xcrun notarytool store-credentials hyperidle-release` and enter your Apple credentials at the prompts. Before a release, export `NOTARY_PROFILE=hyperidle-release`, set `SIGN_IDENTITY` to your Developer ID Application identity and sign in with `gh auth login`.

A dry run signs ad hoc, sends nothing to Apple or GitHub and leaves the files in a new folder. `PG_RUNTIME` names a PostgreSQL runtime built before.

```sh
tools/app-mac/release.sh --dry-run "$PWD/target/rehearsal"
```

## Read a crash report

The release folder keeps the stripped Rust programs’ function names in `symbols`, including on a dry run. Keep this folder private. From that release folder, run `atos -o symbols/<program>.dSYM/Contents/Resources/DWARF/<program> -l <load-address> <address>` with the program’s load address and frame address from the crash report. Names may be mangled and have no source lines.

## Size

A release is about 22 MB as DMG, 31 MB as ZIP and 67 MB installed. In the ZIP, the window program is 17 MB (most of it the Rune UI library), PostgreSQL 5 MB, the server 3.5 MB, the runner 3 MB and the host 1.5 MB.
