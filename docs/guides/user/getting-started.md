# Getting started

Use an Apple silicon Mac running macOS 14 or later. This pre-alpha starts with a fresh workspace.

## Install

Download **HyperIdle-Native-arm64.dmg** from the [native pre-release](https://github.com/idle-builders/hyperidle/releases/tag/native-prealpha.1). Open the disk image, drag **HyperIdle Native** into **Applications**, then launch it. You can also [build it from source](../developer/getting-started.md).

## First start

On first launch in the current source build, choose an existing workspace to open it directly. Later launches reopen your last workspace, including after an app update. To start fresh, choose **Create a workspace**. The first pre-release opens local setup directly.

Enter your name and company and press Return. HyperIdle creates your account and company team on this Mac. Open **Getting started** in Conversations. Command-Return sends a message. Return adds a line break.

To get an agent reply, install Claude Code or Codex and sign in to that program in a terminal. The runner uses the program on your Mac.

## Join a shared workspace
In the current source build, choose **Join a shared workspace**, enter your server address and sign in using your browser. For the first pre-release, follow the [shared workspace instructions](../../deployment/shared-backend.md).

## Local database backups

In the current source build, HyperIdle backs up a local workspace's database every hour while the workspace runs. It keeps the three newest backups and the newest backup available on each of the last seven UTC dates, including today. Backups are folders named `postgres-backup-…` next to the database folder, `postgres`, in the workspace's folder. On an installed Mac app this is `~/Library/Application Support/HyperIdle Native` or its `Local` subfolder; in Finder, use **Go → Go to Folder**. Shared workspaces are backed up by their server.

### Restore a backup

1. **Stop** the workspace from **Workspaces**, or [from Terminal](../../deployment/laptop.md#stop-from-terminal).
2. Open the workspace's folder and duplicate the backup folder you want to restore. If you're going back to an older version of HyperIdle, choose a backup from before the upgrade.
3. Rename the current `postgres` folder to `postgres-before-restore`, then rename your duplicate to `postgres`.
4. Open the workspace again. You'll see the data as it was when the backup was made.

## Logs

In the current source build, a running workspace writes what its services report to `logs/server.log` in the workspace's folder. At 10 MB it moves to `server.log.1`, and up to three older files are kept.

Next, explore [the interface](./the-interface.md).
