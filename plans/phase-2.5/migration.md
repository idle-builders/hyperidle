# From one native workflow to a desktop replacement

Use `rust` as the integration branch. Keep shipping from `main`. Follow the [product principles](../../docs/principles.md) and [test guide](../../docs/guides/developer/testing.md#where-each-lane-runs). The first [local handoff](../../applications/native/README.md) works on scratch data. It gives us a regression case for every step below.

## Next three tasks

1. **Exercise the real boundary in CI.** Start the local host on a fresh temporary profile on macOS. Drive the production Rust client against it without a window or model credentials. Bind, send, drop the acknowledgement, reopen, reconcile by key and find the original answer. Check the stored row count through an independent read. Fail on duplicate rows, wrong identity, a timeout or leftover children. Keep the rendered window check local.
2. **Check the cost of staying in flow.** Repeat the [attention exercise](../../docs/principles.md#one-test-of-attention) on both clients. Match the seed, view, burst, hardware and measurement points. Measure keyboard input to paint, time to see an ask, interruptions, idle bytes and time to verify the correct revision. Include slow disk and a forced exit while typing. If saving blocks typing, move writes off the UI thread with ordered saves and a durable barrier before send. Retest recovery before expanding.
3. **Prove two workspaces stay separate.** Start two disposable servers with matching person, thread and agent IDs. Switch during a pending send and an active assignment. Check drafts, keys, folders, runner queues and pending reports. Revoke access, disconnect and reconnect. A denied resource disappears, offline work stays recoverable and no operation crosses the workspace boundary. Include a server version mismatch. See the [runtime](runtime.md) and [client](client.md) contracts.

## Order of migration

| Work | Evidence needed to move on |
| --- | --- |
| Shared sign-in and teamwork | Join a second machine, hand off work, pause, change ownership, resume and deliver a delayed report once. Check both installed programs. |
| Knowledge and review | Edit an existing Markdown page, resolve a concurrent edit, review the exact revision and recover the decision through Find. Preserve unsupported content. |
| Remaining workflows | Use the [current app inventory](current-app.md). Assign a task and a passing example to each retained path, including teams, agents, folders, services, plugins, workflows, follows, notifications, HTML apps, calls and dictation. |
| Mac distribution | Test signed install and update on both supported Mac architectures. Verify login, tray, links, window close, sleep, wake and explicit Stop with work running. |
| Data move and cutover | Back up and restore copies of local and shared data, runner state, folders and plugins. Compare counts, links, ownership and pending work. Rehearse an interrupted upgrade and restore. Move all data and callers together, remove the replaced paths and rerun the journey. |

Keep a single writer for each record. The [architecture decision](rust-architecture.md#how-far-should-rust-go) keeps the TypeScript runner and workspace for now. Evaluate replacing the runner separately against real Claude and Codex runs. Evaluate the workspace last against local and shared storage, migration and recovery. A native desktop can ship independently of those decisions.
