# Native Mac workspace

[Build the app](../../tools/app-mac/README.md). Opening a local workspace starts a host, PostgreSQL, a server and an agent runner. The window can close and reopen while the host keeps running.

## Try a clean workspace

Use a private temporary profile and keep its path for the next launch.

```sh
launcher="$PWD/target/HyperIdle Development.app/Contents/MacOS/hyperidle"
profile=$(mktemp -d /tmp/hyperidle.XXXXXXXX)
"$launcher" open "$profile"
```

Enter your name and company. Create a conversation and a Markdown document. Close and reopen the window with the same command. Check the conversation and document again. Use Command-Return to send a message and Return for a line break.

After closing the window, run `"$launcher" stop "$profile"` to stop the host. Keep the folder private. It contains local credentials and workspace data.

For a [shared workspace](../../docs/deployment/shared-backend.md), use a new profile and sign in with the system browser.
