# Mac releases

HyperIdle runs on Apple silicon with macOS 14 or later. Releases start fresh at 0.1.0-rc.1, which is not published yet. Until then, [build HyperIdle](../guides/developer/getting-started.md).

A release will be on the [releases page](https://github.com/idle-builders/hyperidle/releases). Download the DMG, open it and drag HyperIdle Native to Applications. This is a fresh install. There is no import of previous workspaces.

The released app updates itself. When it starts, and every four hours, it looks for a newer release, loads it silently and puts it in its own place once HyperIdle has ended (**Stop HyperIdle**). It does not start it. A pre-release also gets newer pre-releases. What it did is in the workspace's `server.log` (`auto-update`). It cannot update an app in a folder you may not write to, such as one still on the DMG.

To make a release, see [Cut a release](../../tools/app-mac/README.md#cut-a-release).

## Publishing

Publishing a release on GitHub runs [release.yml](../../.github/workflows/release.yml), from the released commit. Homebrew and the image builds start independently. A final job combines the two images after both builds succeed.

| Job | Stable release | Pre-release (`-rc.N`) |
|---|---|---|
| Homebrew | Sends the version and the DMG's SHA-256 to [homebrew-tap](https://github.com/idle-builders/homebrew-tap), which updates the cask | Nothing |
| Server image | `ghcr.io/idle-builders/hyperidle-server:<version>` and `latest`, for amd64 and arm64 | `:<version>` only |

The Homebrew job needs the repository secret `HOMEBREW_TAP_TOKEN`, a token that may write to the tap. Before the first stable release, update the tap for HyperIdle Native.app and macOS 14. Check that the existing server package grants this repository write access under **Manage Actions access**. Make the package public for anonymous pulls.

Use **Re-run failed jobs** on GitHub to retry. Re-running an older stable release can move the cask and `latest` back to that version.

