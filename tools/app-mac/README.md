# Mac development app

Build on the Mac that will run the app. Install Xcode Command Line Tools and the repository Rust toolchain. From the repository root, choose a new directory for the PostgreSQL runtime.

```sh
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/test.sh "$PWD/target/HyperIdle Development.app"
open "$PWD/target/HyperIdle Development.app"
```

First launch opens the workspace chooser. Later launches reopen the last workspace. Creating your first local workspace uses `~/Library/Application Support/HyperIdle Development/Local`. The test uses a temporary home directory, moves the signed bundle, and checks that the window can reopen on the same host with only system tools on PATH. Closing the window leaves the host running, and HyperIdle stays in the menu bar with **Open** and **Stop**. The icon is a small app inside the bundle (`Contents/Helpers`, from `crates/menu`). Stop the workspaces before moving or replacing the bundle.

```sh
"target/HyperIdle Development.app/Contents/MacOS/hyperidle" stop "$HOME/Library/Application Support/HyperIdle Development/Local"
```

The build includes PostgreSQL, both migration histories, bundled plugins, the speech helper, the launcher, native window, menu bar icon, host, server and runner. Agent programs and their sign-ins remain external. This build uses a local ad hoc signature. Use the release script below for distribution. macOS ties **Start at login** to the signature, so after a rebuild it may refuse to start an ad hoc build at login. A Developer ID build keeps working across updates.

## Rehearse local archives

Choose a new output directory. The script unpacks the ZIP and mounts the DMG read-only. It runs the relocated app test on both copies before saving the archives and their checksums.

```sh
tools/app-mac/archives.sh "$PWD/target/HyperIdle Development.app" "$PWD/target/Test archives"
(cd "target/Test archives" && shasum -a 256 -c SHA256SUMS)
```

Keep these files local. The app has the development bundle identifier and an ad hoc signature. This checks archive integrity and startup. It does not exercise Gatekeeper on a download, notarization or an installed app upgrade.

## Sign a fresh pre-alpha

Build the PostgreSQL runtime from a clean checkout first. Once per Mac, run `xcrun notarytool store-credentials hyperidle-release` and enter your Apple credentials at the prompts. Export `NOTARY_PROFILE=hyperidle-release` and set `SIGN_IDENTITY` to your Developer ID Application signing identity with `export`. Run the following on an Apple silicon Mac.

```sh
tools/app-mac/release.sh "$PWD/target/signed" "$PWD/target/PostgreSQL runtime"
```

This signs the native launcher, helpers and bundled database with Developer ID. It submits the app and disk image to Apple, staples their tickets and checks Gatekeeper. Publish the DMG and SHA256SUMS together after checking the mounted copy. The release app uses its own HyperIdle Native profile.
