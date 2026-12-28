# Mac releases

HyperIdle runs on Apple silicon with macOS 14 or later. Releases start fresh at 0.1.0-rc.1, which is not published yet. Until then, [build HyperIdle](../guides/developer/getting-started.md).

A release will be on the [releases page](https://github.com/idle-builders/hyperidle/releases). Download the DMG, open it and drag HyperIdle Native to Applications. This is a fresh install. There is no import of previous workspaces.

The released app updates itself. When it starts, and every four hours, it looks for a newer release, loads it silently and puts it in its own place once HyperIdle has ended (**Stop HyperIdle**). It does not start it. A pre-release also gets newer pre-releases. What it did is in the workspace's `server.log` (`auto-update`). It cannot update an app in a folder you may not write to, such as one still on the DMG.

To make a release, see [Cut a release](../../tools/app-mac/README.md#cut-a-release).
