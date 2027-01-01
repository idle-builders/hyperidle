# Architecture overview

The server and runner are separate processes. The server is `crates/server` (`hyperidle-server`), the runner is `crates/runner` (`hyperidle-runner`).

## Applications

| App | What it is |
|---|---|
| `applications/native` | The Mac app's window (`hyperidle-native`), written in Rune — shows this computer's own workspace or a team's server |
| `applications/website` | Rust static site generator |

The launcher (`crates/launcher`) and the menu bar (`crates/menu`) open the window. The host (`crates/host`) starts PostgreSQL, a local server and the runner on this computer; a shared server is the same `hyperidle-server` on its own machine.

Run `cargo run --locked -p hyperidle-website` to publish the landing page and user-facing docs to `applications/website/dist`. Set `HYPERIDLE_SITE_BASE` to the hosting path for a subdirectory deployment.

## Layers

```
crates/server  — task · thread · document · user · plugin · workflow · changes
crates/runner  — inbox · context · queue · sessions · return gate · MCP bridge
crates/http    — our HTTP/1.1 server: the MCP bridge and the sign-in callback
crates/domain  — access rules · task states · what needs you
applications/native — the window
```

**`crates/server`** owns the domain objects and the workspace database.

**`crates/runner`** runs sessions. It never reads the server's tables: it reads each agent's inbox and everything else through the action door, with that agent's key (see [How an agent gets work](#how-an-agent-gets-work)). It is also the only code that spawns an agent program.

**`crates/domain`** holds rules both sides use.

**`applications/native`** reads and writes through one client (`applications/native/src/api.rs`) and one WebSocket (`applications/native/src/live.rs`), and asks again when a topic it listens on changes. How the screens look is in [interface/ui-design.md](../interface/ui-design.md).

## The 21 actions

The server has one door per action, `POST /api/actions/<name>` (`crates/server/src/lib.rs`, `crates/server/src/actions.rs`):

| Area | Actions |
|---|---|
| Tasks | `search_tasks` · `open_task` · `edit_task` |
| Conversations | `search_threads` · `open_thread` · `send_message` · `adjust_thread` |
| Documents | `search_documents` · `open_document` · `edit_document` · `type_document` |
| People | `search_users` · `open_user` · `edit_user` |
| Plugins | `search_plugins` · `edit_plugin` |
| Workflows | `search_workflows` · `edit_workflow` |
| Sessions | `search_sessions` · `edit_session` · `stop_session` |

15 of them are agents' tools (`crates/runner/src/actions.json`): the task, conversation, document, people and plugin ones. A tool calls its door with the agent's own key and names its run in the `X-HyperIdle-Run` header.

Alongside them, agents have one extra tool: `return_status`, which lets an agent ask whether it has satisfied the return gate.

### Repeating a change safely

The server (`crates/server/src/receipts.rs`) accepts an `X-HyperIdle-Write` header, a UUID, on `edit_task`, `edit_document`, `type_document`, `edit_workflow`, `edit_user`, `edit_plugin` and `adjust_thread`. It keeps the answer for a day in `write_receipts`, in the same transaction as the change. The same person sending the same request with the same key gets that answer back and nothing changes twice; another request with that key is refused (`write_key_reused`). The Mac app sends one key per form (`applications/native/src/transport.rs`), so **Try again** after a lost connection cannot make a second copy. `send_message` has its own `clientKey`.

## Plumbing routes

The routes that fall outside the action loop:

- **Auth** — `GET /api/ws` (the window's and the runner's socket), `POST /api/auth/sign-out`
- **Health** — `GET /api/health` (no key), `GET /api/health/auth` (with the key)
- **Cross-object search** — `GET /api/search` (queries task, thread, document, user in one response)
- **First start** — `POST /api/start` (make the first person, team and conversation); a shared server has `GET` and `POST /api/join` and `POST /api/auth/backchannel-logout` instead
- **Reads and claims** — `/api/reads/read_message`, `/api/reads/list_requests`, `/api/runner/claim`

The MCP bridge (`POST /api/mcp/<token>`, `POST /api/mcp/<token>/return-status`) is served by the runner process, not the server, on the runner's own local port.

## Events

### Object events (`changes` table)

Every write appends a row to the `changes` table (`id`, `object`, `object_id`, `kind`, `actor`, `before`, `after`, `at`). That row is the event. Nine names:

```
task.created  task.changed
thread.created  thread.message  thread.changed
document.created  document.changed
user.created  user.changed
```

### Follow-up work

What has to happen after a write — workflows and follows that fire on it — is queued in `pending_workflow_events` in the same transaction and retried until it is done, so a restart does not lose it (`crates/server/src/events.rs`).

A change is announced with PostgreSQL's `pg_notify` inside the transaction that makes it, on a channel named after the schema. Every copy of the server listens on a connection of its own and pushes what it hears to its WebSockets; a copy that loses that connection ends. The socket serves topics `conversations`, `tasks`, `documents`, `users`, `sessions:running`, `thread:<id>`, `task:<id>`, `document:<id>` and `user:<id>`. A push is `{"type":"update","topic":…}` and nothing more; the window asks again. Who may subscribe to each: [security.md](./security.md) §WS subscribe authorization.

## Workflows and follows

A **workflow** is a team's chain of routines: steps, each with a trigger (a cron schedule, an object event with an optional `{objectId?, state?, step?}` filter, or by hand), a who (a program, a named agent or a person) and a prompt. Each firing makes a task in the team (started by the system actor) for that step's who. The `step` filter — "step X's task became done, stopped, …" — chains steps and loops back. See [Workflows](../objects/user.md#workflows). Workflows are managed via `edit_workflow`.

A **follow** is a person-only notification rule (`edit_user({ follows })`): an event and an optional `objectId`. When the event fires for that object, a `follow` row lands in the person's inbox.

The install itself creates only the hidden `system:propagation` actor. First start (`POST /api/start`, from the start page) creates the person, their team and an empty first conversation. The composer starts with `@claude `.

## How an agent gets work

The server never starts an agent run and never builds a run request. Every reason for an agent to act is a row in its **inbox** — the same `inbox` table people's notifications live in. The server writes rows only for an agent that can run (active or idle, never the system actor), and nudges the `user:<agentId>` WebSocket topic.

Each row has a reason and a key that is unique per user, so the same wake is one row:

| Reason | Written when |
|---|---|
| `message` | `send_message` wakes the agent: it is mentioned, or it is the other member of a two-person thread |
| `review_answered` | a verdict or answer resolves the agent's own review or question — instead of a `message` row for the same message |
| `task_run` | `edit_task` gives the agent work: a task accepted with it as owner, a retry, a restart after a stop, or a hand-off to it. Core still records each try in `task_dispatch_attempts` |
| `task_stop` | the agent's task is killed, paused to stopped, or handed to another agent |
| `stop` | a person stops the agent's session |
| `follow` | one of the person's follows fires on a change |

### The runner

The **runner** (`crates/runner`) holds the agents' keys and works their inboxes. The host starts it as a separate process (`crates/host/src/lib.rs`) and points it at the server it is using — local or shared. The server process itself never starts a runner.

- **Keys.** At start it calls as the person on this computer, with their own key, and looks for active or idle agents without keys: their own and unowned agents on teams where they are the default runner. Each gets a key (`POST /api/runner/claim`), and the runner keeps it. Moving an agent to this Mac asks for a fresh one (`edit_user({ id, key: "new" })`). It looks again whenever a user is created or changed.
- **Reading the inbox.** For each agent it reads the unread rows (task_stop rows first, then oldest) via `open_user({ unread: true })`, acts on each as that agent, and marks it read (`edit_user({ inbox: { read: [id] } })`). It does this once at start (whatever waited while it was off), on every nudge, and every 30 seconds. A row whose task or thread is gone, or no longer the agent's, is marked read with nothing done; a failed pass leaves the rows unread for the next one.
- **Building the run.** Everything it reads — the thread, the task and its parents, the agent's identity document, and the ranked documents (`search_documents({ forSession: { about } })`) — comes through the normal action door, `POST /api/actions/<name>`, with the agent's key. From that it builds the run and puts it in its own queue.

What each reason does (`crates/runner/src/inbox.rs`):

- **`message`** — a plain message goes into the agent's live run in that thread, if it has one. Otherwise, if the agent's latest finished session in that thread can be continued, the message continues it ([Session continuation](../agent-layer/harnesses.md#session-resumption)). Otherwise the agent gets a new turn in the thread, reading the whole conversation. Messages from other people and agents include their `@<id>`. Every session is told its own handle. In a task's thread, a helper can share the owner's repo checkout ([Helpers in a task's thread](../objects/session.md#helpers-in-a-tasks-thread)).
- **`review_answered`** — the session that asked comes back: the answer goes into it if it is still live, or it is resumed. If no session can come back, the agent gets a new turn in the thread.
- **`task_run`** — if the task is still ready, accepted or in progress and still the agent's, a run on the task with the task, its parents and its documents.
- **`task_stop`** — the agent's run on the task is stopped. When the task was handed to another agent, the run only ends, and the new owner carries the work on.
- **`follow`** — a notification row for a person; the runner does not start an agent run for it.

**The agent's tools** for the server's actions call the same door, with the agent's key and an `X-HyperIdle-Run` header naming its session, task and thread (`crates/runner/src/actions.rs`). That run becomes the action's `caller`; the actions check the task or thread, never the run ([Security](./security.md#trust-mode)). When an agent files a review or a question, the runner records which session filed it (`review_sessions`), so the answer can bring that session back.

**A run that never starts.** For a thread turn the runner posts "<agent> could not start …" into the thread (only if a person is in it); for a task run it logs the refusal.

## Server and runner

The server never calls the runner to start work; work reaches the runner only through inboxes. Run configuration (`agent_run_config`) and folders live in the runner's own database (`framework/runner-db`) — the server never reads them.

**Signalling back** — the runner changes task state via the action door (`edit_task`), the same path any other caller uses.

## Session path

1. The runner queues a run for an inbox row (above); its queue starts it.
2. It builds a working folder under the agent's space, writes `AGENTS.md` / `CLAUDE.md`, the context and skill files, and a return-enforcement hook.
3. It spawns the agent program (Claude Code or Codex).
4. The MCP bridge (hosted by the runner) serves the agent's tools: the 15 actions above, called through the door as the agent, plus `return_status`.
5. On turn end, the return gate evaluates whether the agent returned. Changes in `knowledge/` are synced back to documents.
6. The session ends.

See [agent-layer/harnesses.md](../agent-layer/harnesses.md) and [agent-layer/return-gate.md](../agent-layer/return-gate.md) for step 3 and 5.

## What HyperIdle does not do

HyperIdle is not a git host, a CI runner, or a deployment platform. It does not:

- Run CI pipelines or build jobs
- Host or mirror git repositories
- Own OAuth apps for any service (agents use what their program is signed in to)
- Deploy or release software

Agents can reach these things through [folders](../objects/folders.md). HyperIdle wires the agent to the work; it does not replace the tools the work needs.

## Where data lives

No distributed message queue. The server and the runner are two processes. The server keeps its data in PostgreSQL (bundled with the app on a Mac, your own on a shared server); the runner keeps its own tables in a database on this computer. Clocks and cleanups run inside them (`crates/server/src/clock.rs`, `cleanup.rs`). Agent programs are children of the runner, not of the server.
