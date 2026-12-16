# Return gate

A task run returns by handing over its task. A conversation run returns by posting its result. A run can ask a person a question and wait for the answer. It can request a review on a task and wait for a verdict. The runner checks for a return when the program finishes.

## The accepted-return set

Two tool names form the closed accepted-return set (`RETURN_ACTION_NAMES` in `framework/harness-protocol/src/harness/return-actions.ts`):

| Tool | Satisfied when |
|---|---|
| `edit_task` | The edit is the session's own task AND hands it over: the owner changes, or the state moves to `done`. Moving to `review` is not a hand-over. An ordinary field edit, a subtask create, or an edit to a different task does not satisfy the gate. |
| `send_message` | Any message posted to any thread, except an ask (a `review` or a `questionnaire`), which makes the run wait instead. For a session with no task (a thread turn), `send_message` is the only accepted member — creating a task with `edit_task` does not end such a turn. |

A session on a task must hand it over: its required set is `["edit_task"]`, so a plain `send_message` does not end it. Its prompt says so ("Finishing your task"), and the push names the task id. The exception is a non-owner collaborator — an agent woken in the task's thread who does not own the task. Its required set is `["send_message"]`; it reports back to the thread and cannot hand over a task it does not own.

A subscription run without a task returns through `return_status`. The gate checks the tool against the return required for the session using `isRequiredReturnAction`. CLI harnesses decorate tool names with dialect prefixes; `stripMcpNamespace` (`return-actions.ts`) strips the `mcp__<server>__` MCP-protocol prefix and the `hyperidle_` OpenCode prefix before the membership check.

## Waiting

Sending a `review` or `questionnaire` with `send_message` puts the run in `waiting`. The program can finish its current turn and wait for the answer in the same session. Claude keeps stdin open, Codex keeps its app-server thread, and OpenCode keeps its serve session.

The runner pushes the answer into the live session through Claude stdin, a Codex turn, or an OpenCode prompt. It resets the wait and the return budget for that turn. If live delivery is unavailable, the runner resumes the program conversation by its saved ID. Cursor uses this resume path. If no session can take the answer, the runner can start a new turn in the thread.

Handing over a run's task or marking it `done` retires the run. The runner stops any held process and releases its key and inbox subscription.

## Exemptions

- **Internal-extraction drains** (sessions provisioned with `tools: []`) — no tools means no return action is possible; enforcement is skipped, not waived.
- **Non-`completed` end-reasons** (`crashed`, `stopped`) — `evaluateReturn` returns `"returned"` for any non-`completed` reason.

## Per-harness enforcement channels

`provisionReturnHook` (`layers/agent-execution/harness-registry/src/provision-return-hook.ts`) is called before `startSession`. It dispatches on the adapter's `returnEnforcement` channel (non-optional; every adapter must declare one):

| Harness | Channel | Mechanism |
|---|---|---|
| `claude-code` | `settings-claude` | `.claude/settings.json` Stop hook calling `.claude/return-check.sh` (curl → `/api/mcp/:token/return-status`); exit-2 + stderr blocks |
| `codex` | `settings-codex` | No artifact written; `CodexAppServerAdapter` calls the return-status route after each `turn/completed` and starts a follow-up turn when it blocks |
| `opencode` | `process-reengage` | Adapter checks the return gate when the session goes idle and sends a follow-up prompt when needed |
| `cursor-agent` | `none` | No artifact written; drain-gate floor only |

## Adjudication: `POST /api/mcp/:token/return-status`

Claude, Codex, and OpenCode use this route.

```
POST /api/mcp/:token/return-status
Authorization: Bearer <token>
Body: {} (ignored)

Response 200 empty body     → allow stop
Response 200 non-empty body → force message; hook must block
Response 401                → Token missing, incorrect, or unknown
```

A known token with no enforcement entry returns an empty 200. Otherwise the route resolves the token to a session and calls `shouldForceReturn`. When it needs to prompt the agent again, it increments the force count and returns the message.

The `return_status` tool (`layers/agent-execution/harness-registry/src/return-status-tool.ts`) is an agent-only MCP tool that lets an agent check its own return status before stopping.

## Force budget

`MAX_FORCE_RETURNS = 2` (`framework/harness-protocol/src/harness/return-actions.ts`). `shouldForceReturn(gate, forceCount)` returns the `FORCE_RETURN_MESSAGE` when `!gate.returned && !gate.waiting && forceCount < 2`, and `null` when the budget is spent, the agent already returned, or it waits on an answer. When the budget is spent the hook allows the stop — the drain-gate floor then settles the verdict.

## Drain-gate floor

`createReturnGate` provides a `ReturnGate` reference (`{ returned, waiting, resumed() }`) held by the `EnforcementEntry`. The event-stream observer sets `gate.returned` when a return action is recorded and `gate.waiting` when an ask is. Every harness — including `cursor-agent` with channel `none` — goes through `evaluateReturn(gate, endReason)` at session end:

- `completed` + `gate.returned = true` → `"returned"` → session outcome `completed`
- `completed` + `gate.waiting = true` → `"returned"` (the run asked; its answer brings it back)
- `completed` + neither → `"not_returned"` → session outcome `not_returned`; `session_not_returned` bus event; `sessions.outcome` written as `"not_returned"`
- `crashed` or `stopped` → `"returned"` regardless of the gate

`SessionOutcome` is `"completed" | "crashed" | "stopped" | "not_returned"`. Every `switch(outcome)` consumer must handle all four.

The server session record (`ServerSessionOutcome` in `framework/domain-model`) uses a user-facing vocabulary: `completed`, `failed`, `stopped`, `paused`. The runner maps internal outcomes to server outcomes when reporting via `edit_session`: `completed → completed`, `crashed | not_returned → failed`, `stopped → stopped`.
