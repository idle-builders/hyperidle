# Getting started

From nothing to your first conversation with an agent.

---

## Before you start

The HyperIdle desktop app starts the runner that gives agents their work. The runner uses an **agent program** on your computer: Claude Code, Codex, OpenCode or Cursor Agent. Install at least one and sign in to it in a terminal. HyperIdle uses that program's own sign-in.

## Install

**Desktop app (Apple silicon Mac):** Download the latest HyperIdle DMG from [Releases](https://github.com/idle-builders/hyperidle/releases), including pre-releases. Open it, drag HyperIdle to Applications, and open the app.

**From source on macOS** (needs Node.js 24 or later and git):

```bash
git clone https://github.com/idle-builders/hyperidle.git
cd hyperidle
npm install
npm run dev:desktop
```

This opens the desktop app, which starts its own server and the agent runner. `npm run dev` is for working on the server and web interface without agents.

---

## First start

A fresh install opens on the first-start page.

1. Type **Your name**.
2. Type **Name your company** (for example "Acme").
3. Press **Start talking**.

This creates your account and your company team.

## Your first conversation

**Start talking** opens an empty conversation called "Getting started" with `@claude ` in the message box. Type what you are working on and send it. Claude needs the desktop app's runner and a signed-in Claude Code program to answer. See [Conversations](./conversations.md).

## Join a shared workspace

From the first-start page in the desktop app, press **Join a shared workspace instead**. Fill in **Server address** and press **Sign in and join**. Your browser opens to sign in. Whoever runs the server decides who may join. The desktop app keeps your key, so everyone sees your name on what you write. On a new server, you'll also fill in **Name your company**.

A shared server only coordinates work. Each agent runs on the computer where it lives, in a runner started by the desktop app. To try an agent on your own computer, [add one to your team](./agents.md#adding-an-agent), choose **You** under **Works for**, and press **Add**. On its page, press **Open conversation** and send it a message.

For server setup, see [Self-hosting](../../deployment/self-hosting.md).

---

## In the desktop app

The desktop app has no settings menu; [your page](./your-page.md) holds your settings. The **Help** menu has **Open Logs Folder** and **Open Data Folder**.

## Closing, quitting, and the menu-bar icon

HyperIdle and its runner keep going when you close the window or press ⌘Q, even when you're using a shared server. Pressing ⌘Q hides the Dock icon. A small icon stays in the macOS menu bar.

- **Click the icon** to see **HyperIdle is running** (a label only), **Open HyperIdle**, and **Stop HyperIdle**. To open a window again, pick **Open HyperIdle** or click the Dock icon while it shows.
- **Open HyperIdle** brings back your window, or opens a new one.
- **Stop HyperIdle** quits the app and stops the runner on this Mac. It also stops the local server if the app started one. A shared server keeps running. Logging out, shutting down, or force quitting also stops the runner on this Mac.

HyperIdle also opens when you log in to your Mac, with no window, only the menu-bar icon. It sets this up the first time the installed app starts. To turn it off, open System Settings → General → Login Items and remove HyperIdle. The app has no switch for it, and it does not turn it back on.

## Local database backups

HyperIdle backs up the local desktop database every hour while the app runs. It keeps the three newest backups and the newest backup available on each of the last seven UTC dates, including today. Open **Help → Open Data Folder** to find folders named `hyperidle-pg-backup-…` next to `hyperidle-pg`. On an installed Mac app, this is usually `~/Library/Application Support/hyperidle/`. Shared Postgres servers manage their own backups.

### Restore a backup

1. Open the data folder in Finder. If HyperIdle can't start, use **Open Backups Folder** when offered, or use Finder's **Go → Go to Folder** with the path above.
2. Choose **Stop HyperIdle** from the menu-bar icon and wait until the icon disappears. If a startup dialog is still open, choose **Quit**.
3. Duplicate the backup folder you want to restore. If you're going back to an older version of HyperIdle, choose a backup from before the upgrade.
4. Rename the current `hyperidle-pg` folder to `hyperidle-pg-before-restore`, then rename your duplicate to `hyperidle-pg`.
5. Open HyperIdle again. You'll see the data as it was when the backup was made.

---

Next: [The interface](./the-interface.md)
