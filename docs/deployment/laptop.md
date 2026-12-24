# Laptop

[Install HyperIdle Native](../guides/user/getting-started.md). The app starts its own PostgreSQL runtime, server and runner. Your workspace stays on this Mac in `~/Library/Application Support/HyperIdle Native`. Development builds use `HyperIdle Development` instead.

In current source builds, the first local workspace lives in the `Local` subdirectory. Append `/Local` to the profile path in the command below for that workspace. Shared workspaces run their server remotely.

Closing the window leaves the host running. To stop a standard installation, close the window and run the following command.

```sh
"/Applications/HyperIdle Native.app/Contents/MacOS/hyperidle" stop "$HOME/Library/Application Support/HyperIdle Native"
```

Keep this directory private. It includes credentials, databases and drafts. Use a separate empty profile for experiments.
