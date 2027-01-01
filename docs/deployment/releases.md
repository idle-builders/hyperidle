# Releases

HyperIdle runs on Apple silicon with macOS 14 or later. Releases start at 0.1.0-rc.1.

**No release is published yet.** Until then, [build HyperIdle](../guides/developer/getting-started.md).

Each release is on the [releases page](https://github.com/idle-builders/hyperidle/releases). Download the DMG, open it and drag HyperIdle Native to Applications. A stable release can also be installed with `brew tap idle-builders/tap && brew install --cask hyperidle`. There is no import of workspaces from earlier versions of HyperIdle.

## Updates

The released app checks for updates when the menu bar icon starts and every four hours after that. It checks for a newer stable release first. If it finds none, a release candidate also checks for a newer release candidate.

HyperIdle downloads the update in the background and installs it after the app exits. Choose **Stop HyperIdle** in the menu bar, then open the app again yourself. The app must be in a writable folder, so move it off the DMG first.

Look for `auto-update` in `logs/server.log`. HyperIdle writes to the most recently used log among running workspaces, or the most recent log if none are running.

## Pre-releases

A version with an `-rc.N` suffix, such as `0.1.0-rc.1`, is a pre-release for testing. It is on the releases page, is never marked Latest and is not sent to Homebrew. A pre-release uses the same workspaces as a stable release. Its database changes carry the data forward, and an older version may not open that data again.

## Making a release

The version is `[workspace.package] version` in `Cargo.toml`. See [Cut a release](../../tools/app-mac/README.md#cut-a-release).

## Publishing

Publishing a release on GitHub runs [release.yml](../../.github/workflows/release.yml), from the released commit. The database tests run first, on Linux. Homebrew and the image builds wait for them and then start independently. A final job combines the two images after both builds succeed.

| Job | Stable release | Pre-release (`-rc.N`) |
|---|---|---|
| Homebrew | Sends the version and the DMG's SHA-256 to [homebrew-tap](https://github.com/idle-builders/homebrew-tap), which updates the cask | Nothing |
| Server image | `ghcr.io/idle-builders/hyperidle-server:<version>` and `latest`, for amd64 and arm64 | `:<version>` only |

The Homebrew job needs the repository secret `HOMEBREW_TAP_TOKEN`, a token that may write to the tap. Before the first stable release, update the tap for HyperIdle Native.app and macOS 14. Check that the existing server package grants this repository write access under **Manage Actions access**. Make the package public for anonymous pulls.

Use **Re-run failed jobs** on GitHub to retry. Re-running an older stable release can move the cask and `latest` back to that version.
