# Session

A session is one bounded agent run: started, working, finished. Many sessions can happen per task.

## Server session record

The server tracks each session in the `sessions` table. It is created by the runner calling `edit_session` with the agent's key, and updated as the run moves through its lifecycle. Everyone who can see the task or conversation can read sessions via `search_sessions`.

### States

Three: `queued`, `running`, `ended`.

- `queued` — the runner has accepted the request but the harness has not started yet.
- `running` — the harness is live.
- `ended` — the run is over. The outcome says how it ended.

### Outcomes

Set only when state is `ended`. Four values:

- `completed` — the agent returned normally.
- `failed` — the run ended in an error (harness crash, auth trouble, unrecoverable failure).
- `stopped` — a person called `stop_session` and the inbox stop row was acted on.
- `paused` — the runner paused the agent (account trouble, quota exceeded); a resume is expected.

### Handover notes and failure reason

`handoverNotes` is the agent's last session notes written to `work/session-notes.md`. Shown in the task box after the run ends, newest first. A run with no notes shows "Ended without a summary".

`failureReason` holds the plain-language reason when `outcome = "failed"`. Shown alongside the session in the task box.

## Stopping a session

`stop_session` (action name, in the house style) inserts a `stop` row in the agent's inbox carrying the session id. The runner acts on it by calling `stopSessionRun`, which kills the harness process. Only the agent's owner or a team member may stop it.

## Retry on failure

The runner classifies every failure:

- **Account trouble** (not signed in, quota exceeded, rate-limited): pause all runs for that agent and notify the desktop. Resume when a retry succeeds.
- **Likely temporary** (network, 5xx, timeout, program crash at start, unknown): retry up to 3 total attempts with growing waits (~30 s, 2 min, 10 min).
- **Won't fix itself** (no harness or model available, request too large, same error twice): no retry.
- **Not returned** (agent ran but did not answer): retry once with a short reminder, then treat as won't-fix-itself.

When retries are exhausted, the agent posts one short note in the task or conversation with the plain reason.

## Lifecycle source

Source: `layers/agent-orchestration/run-orchestration/src/`. The server session record lives in `layers/core-api/session/src/`. Working folders, notes, and token counts: [see docs/objects/session.md > Working folder / Notes / Token counts for the in-process details — documented below].

## Working folder

Every task run and subscription run gets a working folder inside the agent's space directory (`~/HyperIdle/<agentName>/` on disk, overridable via `HYPERIDLE_SPACES_DIR`). The path depends on what the session is working on:

- Task run: `<space>/tasks/<taskId>/`
- Subscription run: `<space>/subscriptions/<subscriptionId>/`
- Thread turn: `<space>/conversations/<callingThreadId>/`

The working folder persists after the session ends. All sessions on the same task share the same working folder.

The working folder contains four named zones and the agent's space folders:

- `context/` — read-only. Contains `session.toon`: a flat key-value file with task, ancestors, agent, team data.
- `knowledge/` — documents the agent may read, edit, and reorganize. Changes sync back automatically.
- `work/` — scratch area. `work/task-notes.md` and `work/session-notes.md` are watched; writes there go to `sessions.notes`. Everything else in `work/` is ignored by writeback.
- `.fabric/manifest.json` — manifest of assembled items; read-only for the agent.
- **Space folders** — each symlink in the agent's space is mounted here at session start. Git repositories appear as git worktrees; plain directories appear as symlinks. See [Folders](folders.md).

## Notes

`sessions.notes` is written by the file watcher when the agent edits `work/task-notes.md` or `work/session-notes.md`. When a new session starts on the same task, the most recently completed session's notes are seeded into `work/task-notes.md` so the agent can continue from where the previous session left off. `tasks.notes` is a separate field written only via `edit_task({ appendNote })`.

## Token counts

`sessions.modelTier` is set at session start. Token usage per tier is tracked on the task (`tasks.tokensActualJson`) and merged at session end.
