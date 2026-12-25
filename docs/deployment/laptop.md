# Laptop

[Install HyperIdle Native](../guides/user/getting-started.md). The app starts its own PostgreSQL runtime, server and runner. Your workspace stays on this Mac in `~/Library/Application Support/HyperIdle Native`. Development builds use `HyperIdle Development` instead.

In current source builds, the first local workspace lives in the `Local` subdirectory. Append `/Local` to the profile path in the command below for that workspace. Shared workspaces run their server remotely.

## Switch workspaces

In the current source build, choose **Workspaces** from Home to see which workspaces are running. Open a different workspace to switch. Agents in the previous workspace keep working. The next app launch returns to your last choice.

Use **Stop** beside a running workspace to stop its services on this Mac. For a shared workspace, the server stays online for everyone else.

## Keep the Mac awake

In the current source build, **Workspaces** has a **Keep this Mac awake while agents work** switch. It is off by default and applies to every workspace on this Mac. While an agent is working, the Mac doesn't go to sleep on its own; the display still can. Closing the lid, choosing Sleep or running out of battery still puts it to sleep.

## Sleep, stops and crashes

Schedules and agents keep running while the window is closed. After sleep or a stop, a schedule that came due runs once, however many times it was missed.

If you stop a workspace while an agent is working, the agent starts that work again when the workspace next opens. Work cut off by a crash also starts again, up to two more times. Work the agent already handed in isn't repeated.

If the server or its database stops unexpectedly, HyperIdle restarts it. After a second failure within a minute the workspace stays stopped until you open it. HyperIdle doesn't start by itself after you log in or restart the Mac.

## Stop from Terminal

Closing the window leaves the host running. To stop a standard installation, close the window and run the following command.

```sh
"/Applications/HyperIdle Native.app/Contents/MacOS/hyperidle" stop "$HOME/Library/Application Support/HyperIdle Native"
```

Keep this directory private. It includes credentials, databases and drafts. Use a separate empty profile for experiments.
