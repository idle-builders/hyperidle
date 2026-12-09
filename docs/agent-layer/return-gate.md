# Return gate

Every agent turn that completes normally must invoke one of two return actions — or ask a person and wait (see [Waiting](#waiting)) — before stopping. A turn that does not is never recorded as `completed` — enforcement is provisioned per-harness at sandbox setup time, adjudicated via a real HTTP route, and backstopped by a drain-end gate that no harness can bypass.

## The accepted-return set

Two tool names form the closed accepted-return set (`RETURN_ACTION_NAMES` in `framework/harness-protocol/src/harness/return-actions.ts`):

| Tool | Satisfied when |
|---|---|
| `edit_task` | The edit is the session's own task AND hands it over: the owner changes, or the state moves to `done`. Moving to `review` is not a hand-over. An ordinary field edit, a subtask create, or an edit to a different task does not satisfy the gate. |
| `send_message` | Any message posted to any thread, except an ask (a `review` or a `questionnaire`), which makes the run wait instead. For a session with no task (a thread turn), `send_message` is the only accepted member — creating a task with `edit_task` does not end such a turn. |

A session on a task must hand it over: its required set is `["edit_task"]`, so a plain `send_message` does not end it. Its prompt says so ("Finishing your task"), and the push names the task id.

The set is closed: `isReturnAction(toolName, args, taskId)` is the single runtime check. CLI harnesses decorate tool names with dialect prefixes; `stripMcpNamespace` (`return-actions.ts`) strips the `mcp__<server>__` MCP-protocol prefix and the `hyperidle_` OpenCode prefix before the membership check.

## Waiting

An ask — `send_message` carrying a `review` or a `questionnaire` (`isAsk` in `return-actions.ts`) — is not a return. After core accepts the message, the gate marks the run `waiting`: the turn may end (`shouldForceReturn` never forces a waiting run, and `evaluateReturn` counts it as returned), but the session stays open. Each adapter reads `SessionConfig.holdOpen` at turn end and keeps its process instead of ending it — claude keeps stdin open after `result`, codex keeps the app-server and its thread, opencode keeps the serve session. There is no hold timeout: the process waits until the answer arrives.

The answer goes into the same session: `recordReviewVerdict` calls `deliverToSession`, the adapter resets the gate's wait and force budget as it sends the answer. The next turn must return or ask again. If the process died while waiting (crash, runner restart, kill), the stream ends with the run `returned`, and the answer queues a resume of the same harness conversation by its `harnessSessionId` (`resumeSession`: claude `--resume`, codex `thread/resume`, opencode a new prompt on the same session id). cursor-agent has no live delivery, so its answer always resumes. A resumed or reconnected program is a new MCP client on the run's same bridge token; the bridge gives each client that initializes its own MCP session, so it keeps its HyperIdle tools.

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
| `opencode` | `process-reengage` | No native hook; adapter re-invokes `opencode run <forceMessage>` after detecting `step_finish` on stdout |
| `cursor-agent` | `none` | No artifact written; drain-gate floor only |

## Adjudication: `POST /api/mcp/:token/return-status`

Claude-code and codex hooks call this route:

```
POST /api/mcp/:token/return-status
Authorization: Bearer <token>
Body: {} (ignored)

Response 200 empty body     → allow stop
Response 200 non-empty body → force message; hook must block
Response 401                → Authorization header missing the token
```

An unknown or already-ended token returns 200 empty (allow stop). The route resolves the token to a session, reads the `EnforcementEntry` from the `EnforcementRegistry`, calls `shouldForceReturn(entry.gate, entry.forceCount)`, and if a force is needed increments `forceCount` and returns the message.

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
