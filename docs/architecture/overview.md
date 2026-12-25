# Architecture overview

HyperIdle runs as two Node.js processes — the server and the runner — built from four layers and two shipped applications.

## Applications

| App | What it is |
|---|---|
| `applications/desktop` | Electron shell — runs the server and its agents on this computer over a local database, or opens a team's server; keeps that server's key encrypted with the computer's keychain (Electron `safeStorage`) |
| `applications/remote-server` | Node HTTP server for shared-backend deployments |

The website (`applications/website`) is a Rust static site generator. Run `cargo run --locked -p hyperidle-website` to publish the landing page and user-facing docs to `applications/website/dist`. Set `HYPERIDLE_SITE_BASE` to the hosting path for a subdirectory deployment.

## Layers

```
core-api          — task · thread · document · user · policy · changes · settings
agent-orchestration — runner · run-orchestration · session-requests · connections · tool-handlers
agent-execution   — harness-registry (adapter pool, MCP bridge, return gate)
core-ui           — React + Vite front end, plain CSS
```

**`core-api`** owns the domain objects and the one database. Its modules are `task`, `thread`, `document`, `user`, `changes` (the event log), `policy` (lifecycle propagation, approval rate), and `settings` (server config, bundled plugins, plugin installer).

**`agent-orchestration`** runs sessions. It never reads a core-api table directly: its runner reads each agent's inbox and everything else through the action door, with that agent's key (see [How an agent gets work](#how-an-agent-gets-work)), and it signals back via bus events. Its modules are `runner`, `run-orchestration`, `session-requests`, `connections`, and `tool-handlers`.

**`agent-execution`** is the harness adapter layer: `harness-registry` holds the adapter pool, the MCP bridge, return-gate enforcement, and event normalization. It runs inside the same process as agent-orchestration and is the only code that spawns a harness subprocess.

**`core-ui`** is the browser client: plain React and plain CSS with tokens. It reads and writes through one client, `call(action, input)` in `layers/core-ui/src/api.ts`, and one hook, `useAction` (`layers/core-ui/src/useAction.ts`), which asks again when a WebSocket topic it listens on changes. The only other requests are the WebSocket token, cross-object search and first start (below). How the screens look is in [interface/ui-design.md](../interface/ui-design.md).

## The 15 actions

Every capability is declared once as an `ActionDeclaration` in `framework/domain-model/src/actions/`:

| File | Actions |
|---|---|
| `task.ts` | `search_tasks` · `open_task` · `edit_task` |
| `thread.ts` | `search_threads` · `open_thread` · `send_message` · `adjust_thread` |
| `document.ts` | `search_documents` · `open_document` · `edit_document` |
| `user.ts` | `search_users` · `open_user` · `edit_user` |
| `platform.ts` | `search_plugins` · `edit_plugin` |

Each declaration carries a name, a sentence description, a Zod input schema, a set of pure invariant functions, and a `run` handler. The same list is projected three ways without duplication:

- **HTTP routes** — `createActionsRouter` (`layers/core-api/src/actions/actions-router.ts`) mounts `POST /api/actions/<name>` for every action.
- **MCP tools** — `actionToolsThroughDoor` (`layers/agent-orchestration/src/runner/action-tools.ts`) makes each of core's actions an agent's tool. A tool calls `POST /api/actions/<name>` with the agent's own key and names its run in the `X-HyperIdle-Run` header.
- **UI client** — `call` in `layers/core-ui/src/api.ts` posts to `POST /api/actions/<name>`; its types come from the same declarations.

One governance lint rule verifies that every declared action is projected onto all three surfaces.

Alongside the 15 actions, agents have one extra tool: `return_status` (`layers/agent-execution/harness-registry/src/return-status-tool.ts`), which lets an agent ask whether it has satisfied the return gate.

### Repeating a change safely

The Rust server (`crates/server/src/receipts.rs`) accepts an `X-HyperIdle-Write` header, a UUID, on `edit_task`, `edit_document`, `edit_workflow`, `edit_user`, `edit_plugin` and `adjust_thread`. It keeps the answer for a day in `write_receipts`, in the same transaction as the change. The same person sending the same request with the same key gets that answer back and nothing changes twice; another request with that key is refused (`write_key_reused`). The Mac app sends one key per form (`applications/native/src/transport.rs`), so **Try again** after a lost connection cannot make a second copy. `send_message` has its own `clientKey`.

## Plumbing routes

The routes that fall outside the action loop remain as explicit Hono route files:

- **Auth** — `POST /api/auth/ws-token` (one-time token for the browser's socket at `/api/ws`)
- **Health** — `GET /api/health` (no key), `GET /api/health/auth` (with the key)
- **Cross-object search** — `GET /api/search` (hand-written; queries task, thread, document, user in one response)
- **First start** — `POST /api/start` (make the first person, team, agent and conversation)

The MCP bridge (`POST /api/mcp/:token`, `POST /api/mcp/:token/return-status`) is served by the runner process, not the core server — `agent-execution` mounts it on the runner's own HTTP port.

## Events

### Object events (`changes` table)

Every write appends a row to the `changes` table (`id`, `object`, `object_id`, `kind`, `actor`, `before`, `after`, `at`). That row is the event. Nine names, declared in `framework/domain-model/src/actions/user.ts`:

```
task.created  task.changed
thread.created  thread.message  thread.changed
document.created  document.changed
user.created  user.changed
```

### Bus events

An in-memory event bus carries lifecycle signals after commit. A crash between commit and emit loses the event — the bus is not durable. Bus events:

```
agent_run_admission_failed  agent_run_lifecycle_changed
session_started  session_ended  session_not_returned
sandbox_writeback_changes_detected
propagation_applied  propagation_failed
tool_call_recorded
```

WebSocket pushes to the browser come from the bus. The socket serves topics `conversations`, `tasks`, `documents`, `users`, `thread:<id>`, `task:<id>`, `document:<id>`, `user:<id>` and `session:<id>`. A push only says that something changed; the page asks again. Who may subscribe to each: [security.md](./security.md) §WS subscribe authorization.

## Workflows and follows

A **workflow** is a team's chain of routines: steps, each with a trigger (a cron schedule, an object event with an optional `{objectId?, state?, step?}` filter, or by hand), a who (a program, a named agent or a person) and a prompt. Each firing makes a task in the team (started by the system actor) for that step's who. The `step` filter — "step X's task became done, stopped, …" — chains steps and loops back. See [Workflows](../objects/user.md#workflows). Workflows are managed via `edit_workflow`.

A **follow** is a person-only notification rule (`edit_user({ follows })`): an event and an optional `objectId`. When the event fires for that object, a `follow` row lands in the person's inbox.

The install itself creates only the hidden `system:propagation` actor. First start (`POST /api/start`, from the `/start` page) creates the person, their team and an empty first conversation. The composer starts with `@claude `.

## How an agent gets work

The server never starts an agent run and never builds a run request. Every reason for an agent to act is a row in its **inbox** — the same `inbox` table people's notifications live in (`framework/db/src/schema.ts`). Core writes rows with `tellUser` (`layers/core-api/user/src/inbox-tell.ts`), only for an agent that can run (`isRunnableAgent`: an active or idle agent, never the system actor), and nudges the `user:<agentId>` WebSocket topic.

Each row has a reason (`INBOX_REASONS`, `framework/domain-model/src/actions/user.ts`) and a key that is unique per user, so the same wake is one row:

| Reason | Written when |
|---|---|
| `message` | `send_message` wakes the agent: it is mentioned, or it is the other member of a two-person thread |
| `review_answered` | a verdict or answer resolves the agent's own review or question — instead of a `message` row for the same message |
| `task_run` | `edit_task` gives the agent work: a task accepted with it as owner, a retry, a restart after a stop, or a hand-off to it. Core still records each try in `task_dispatch_attempts` |
| `task_stop` | the agent's task is killed, paused to stopped, or handed to another agent |
| `follow` | one of the person's follows fires on a change |

### The runner

The **runner** (`applications/runner/`) holds the agents' keys and works their inboxes. The desktop app forks it as a separate process (`applications/desktop/src/main.ts`) and points it at the server it is using — local or shared. The server process itself never starts a runner.

- **Keys.** At start it calls as the person on this computer, with their own key, and lists the agents that person may hold: their own, and any unowned agent in one of their teams. For each it asks for a fresh key (`edit_user({ id, key: "new" })`). It looks again whenever a user is created or changed.
- **Reading the inbox.** For each agent it reads the unread rows (task_stop rows first, then oldest) via `open_user({ unread: true })`, acts on each as that agent, and marks it read (`edit_user({ inbox: { read: [id] } })`). It does this once at start (whatever waited while it was off), on every nudge, and every 30 seconds. A row whose task or thread is gone, or no longer the agent's, is marked read with nothing done; a failed pass leaves the rows unread for the next one.
- **Building the run.** Everything it reads — the thread, the task and its parents, the agent's identity document, and the ranked documents (`search_documents({ forSession: { about } })`) — comes through the normal action door, `POST /api/actions/<name>`, with the agent's key. From that it builds the run and puts it in its own queue of session requests (`queueRun`, `session-requests`).

What each reason does (`inbox-work.ts`):

- **`message`** — a plain message goes into the agent's live run in that thread, if it has one. Otherwise, if the agent's latest finished session in that thread can be continued, the message continues it ([Session continuation](../agent-layer/harnesses.md#session-resumption)). Otherwise the agent gets a new turn in the thread, reading the whole conversation. Messages from other people and agents include their `@<id>`. Every session is told its own handle. In a task's thread, a helper can share the owner's repo checkout ([Helpers in a task's thread](../objects/session.md#helpers-in-a-tasks-thread)).
- **`review_answered`** — the session that asked comes back: the answer goes into it if it is still live, or it is resumed. If no session can come back, the agent gets a new turn in the thread.
- **`task_run`** — if the task is still ready, accepted or in progress and still the agent's, a run on the task with the task, its parents and its documents.
- **`task_stop`** — the agent's run on the task is stopped. When the task was handed to another agent, the run only ends, and the new owner carries the work on.
- **`follow`** — a notification row for a person; the runner does not start an agent run for it.

**The agent's tools** for core's actions call the same door, with the agent's key and an `X-HyperIdle-Run` header naming its session, task and thread (`action-tools.ts`). That run becomes the action's `caller`; the actions check the task or thread, never the run ([Security](./security.md#trust-mode)). When an agent files a review or a question, the runner records which session filed it (`review_sessions`), so the answer can bring that session back.

**A run that never starts.** The run side emits `agent_run_admission_failed`. The runner reacts: for a thread turn it posts "<agent> could not start …" into the thread (only if a person is in it); for a task run it logs the refusal.

## Core and orchestration

`core-api` never calls agent-orchestration to start work; work reaches the runner only through inboxes. Run configuration (`agent_run_config`), space-folders, and connections live in the runner's own database (`framework/runner-db`) — the server never reads them.

**Signalling back** — the runner changes task state via the action door (`edit_task`), the same path any other caller uses. Core-api's own bus carries object events only; `session_started` and `session_ended` are runner-process events on the runner's bus and are not visible to the server.

## Session path

1. The runner queues a run request for an inbox row (above); the session-request queue starts it.
2. The run provisioner builds a working directory in `HYPERIDLE_WORKSPACES_DIR` (default: OS temp), writes `AGENTS.md` / `CLAUDE.md`, `.mcp.json`, held connection files, and a return-enforcement hook.
3. The harness adapter (for example `CliHarnessAdapter`) spawns the process.
4. The MCP bridge (hosted by the runner process) serves the agent's tools: the 16 actions, called through the door as the agent.
5. On turn end, the return gate evaluates whether the agent returned. The `knowledge/` watcher syncs any file changes back to documents.
6. The session ends; a bus event signals core-api.

See [agent-layer/harnesses.md](../agent-layer/harnesses.md) and [agent-layer/return-gate.md](../agent-layer/return-gate.md) for step 3 and 5.

## What HyperIdle does not do

HyperIdle is not a git host, a CI runner, or a deployment platform. It does not:

- Run CI pipelines or build jobs
- Host or mirror git repositories
- Own OAuth apps for any service (agents use connection tokens or harness-inherited auth)
- Deploy or release software

Agents can reach these things through [connections](./connections.md) and [folders](../objects/folders.md). HyperIdle wires the agent to the work; it does not replace the tools the work needs.

## Two processes, one database

No distributed message queue. The server and the runner are two `node` processes that share one Postgres database (PGlite locally, Postgres on the shared backend). In-process `setInterval` schedulers run inside `layers/core-api/*/src/` and `layers/agent-orchestration/*/src/`. Harness subprocesses are children of the runner, not of the server.
