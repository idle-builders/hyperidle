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

The runner classifies every crash into one of six kinds and applies the matching policy:

| Kind | Examples | Policy |
|---|---|---|
| **account** | not signed in, invalid API key | Pause all runs on that harness type. Never give up. Send one desktop notice. |
| **rate_limit** | rate-limited, quota exceeded | Same pause-and-wait as account; no desktop notice. |
| **network (runner)** | connection refused, ENOTFOUND, socket hang up | Pause the whole runner. Never give up. Notice only after 2 min of continuous pause. |
| **network (provider)** | "Failed to reach the Cursor API", Codex WS connect failure | Pause only that harness type's provider scope. Same backoff and notice rules. |
| **agent** | harness not installed, agent deactivated | Pause that agent for 1 hour. Post one note in the conversation. |
| **run** | unknown crash, internal error | Retry up to 3 total attempts (backoff: ~30 s, 2 min, 10 min). If the error is the same two runs in a row, stop after the 2nd attempt. Post one note if retries are exhausted. |
| **not_returned** | session ran but sent no return action | Retry once after 30 s. Post one note if the second attempt also does not return. |

**Pause scope** is per harness type for account/rate-limit, per harness type for provider-unreachable network errors, per runner for runner-unreachable network errors, and per agent for the agent kind. Agents with no fixed harness (`harnessType` null) are gated under the `account:unknown` scope and never see a real account pause.

**Probe behaviour**: when a scope's backoff window expires, exactly one queued run is allowed through as a probe. All other blocked runs wait. If the probe succeeds the scope is cleared and all waiting runs resume. If the probe fails the backoff is extended (capped at ~5 min) and a new probe will fire after the next window expires.

Each scope sends at most one desktop notice per pause episode.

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

`sessions.notes` is written by the file watcher when the agent edits `work/task-notes.md` or `work/session-notes.md`. At session end the notes are reported to the server as the session's `handoverNotes` (`edit_session`). When a new run starts on the task — on any runner — the newest ended session's handover notes are read from the server (`search_sessions`) and seeded into `work/task-notes.md`, so the agent continues where the last one stopped. With none handed over, notes already in the working folder are kept. `tasks.notes` is a separate field written only via `edit_task({ appendNote })`.

## Token counts

`sessions.modelTier` is set at session start. Token usage per tier is tracked on the task (`tasks.tokensActualJson`) and merged at session end.
