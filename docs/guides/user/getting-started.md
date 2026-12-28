# Getting started

Use an Apple silicon Mac running macOS 14 or later.

## Before you start

The app starts the runner that gives agents their work. The runner uses an **agent program** on your Mac: Claude Code or Codex. Install at least one and sign in to it in a terminal. HyperIdle uses that program's own sign-in.

## Install

**No release is published yet**, so [build HyperIdle from source](../developer/getting-started.md). From the first release on, download the DMG from the [releases page](https://github.com/idle-builders/hyperidle/releases), open it, drag **HyperIdle Native** into **Applications** and launch it. It [updates itself](../../deployment/releases.md#updates).

## First start

A Mac without a workspace opens on the first-start page. Type **Your name** and **Name your company**, then press **Start talking**. HyperIdle creates your account and company team on this Mac.

Later launches reopen your last workspace, including after an app update. If you stopped it from **Workspaces**, choose a workspace to open. **Workspaces** lists the others, and **Create a workspace** adds one.

## Your first conversation

**Start talking** opens an empty conversation called "Getting started" with `@claude ` in the message box. Type what you are working on. Command-Return sends a message. Return adds a line break. Claude needs a signed-in Claude Code program to answer. See [Conversations](./conversations.md).

## Join a shared workspace

On the first-start page, choose **Join a shared workspace instead** (in **Workspaces** it is **Join a shared workspace**). Fill in **Server address**, press **Sign in and join** and sign in through your browser. If you’re first, fill in **Name your company** when asked. See [shared workspace instructions](../../deployment/shared-backend.md#join-from-a-mac).

A shared server only coordinates work. Each agent runs on the Mac where it lives. To try an agent on your own Mac, [add one to your team](./agents.md#adding-an-agent), choose **You** under **Works for**, and press **Add**. On its page, press **Open conversation** and send it a message.

## In the app

[Your page](./your-page.md) holds your settings. The **Help** menu has **Open Logs Folder**, **Open Data Folder** and **Report a problem**.

Closing the window or pressing ⌘Q leaves your agents working, and an icon stays in the [menu bar](../../deployment/laptop.md#menu-bar). Choose **Stop HyperIdle** there to stop them.

## Local database backups

HyperIdle backs up a local workspace's database every hour while the workspace runs. It keeps the three newest backups and the newest backup available on each of the last seven UTC dates, including today. Choose **Help → Open Data Folder** to find the folders named `postgres-backup-…` next to the database folder, `postgres`. The first local workspace is in `~/Library/Application Support/HyperIdle Native/Local` for a release or `~/Library/Application Support/HyperIdle Development/Local` for a development build. For shared workspaces, the server operator must arrange database backups.

### Restore a backup

1. Open the workspace's folder. If HyperIdle can't start, use **Open Backups Folder** when it is offered, or Finder's **Go → Go to Folder** with the path for your build above.
2. If a startup dialog is still open, choose **Quit**. If the workspace is running, choose **Stop** in **Workspaces** and wait for **Stopped**, or choose **Stop HyperIdle** in the menu bar and wait for the icon to disappear. You can also [stop the first local workspace from Terminal](../../deployment/laptop.md#stop-from-terminal).
3. Duplicate the backup folder you want to restore. If you're going back to an older version of HyperIdle, choose a backup from before the upgrade.
4. Rename the current `postgres` folder to `postgres-before-restore`, then rename your duplicate to `postgres`.
5. Open the workspace again. You'll see the data as it was when the backup was made.

## Logs

A running workspace writes what its services report to `logs/server.log` in the workspace's folder. At 10 MB it moves to `server.log.1`, and up to three older files are kept.

Next, explore [the interface](./the-interface.md).
