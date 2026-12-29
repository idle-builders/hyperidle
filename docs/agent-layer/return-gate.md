# Return gate

A task run returns by handing over its task. A conversation run returns by posting its result. A run can ask a person a question and wait for the answer. It can request a review on a task and wait for a verdict. The runner checks for a return when the program finishes.

## The accepted-return set

Two tools can return a run (`crates/runner/src/returns.rs`):

| Tool | Satisfied when |
|---|---|
| `edit_task` | The edit is the session's own task AND hands it over: the owner changes, the state moves to `done`, or `startRun` is true. Moving to `review` is not a hand-over. An ordinary field edit, a subtask create, or an edit to a different task does not satisfy the gate. |
| `send_message` | Any message posted to any thread, except an ask (a `review` or a `questionnaire`), which makes the run wait instead. For a run that must hand over its task, a message that @mentions someone is an ask too. For a session with no task (a thread turn), `send_message` is the only accepted member — creating a task with `edit_task` does not end such a turn. |

A session on a task must hand it over: a plain `send_message` does not end it. Its prompt says so ("Finishing your task"), and the push names the task id.

Claude prefixes tool names with `mcp__hyperidle__`; the gate strips it.

## Waiting

Sending a `review` or `questionnaire` with `send_message` puts the run in `waiting`. So does a task run's message that @mentions someone: it asked them, and waits for their reply. A plain message delivered to the run in its thread ends that wait. A review or questionnaire stays pending until its verdict or answer reaches the run. The program can finish its current turn and wait in the same session. Claude keeps stdin open and Codex keeps its app-server thread.

The runner pushes the answer into the live session through Claude stdin or a Codex turn. It resets the wait and the return budget for that turn. If live delivery is unavailable, the runner resumes the program conversation by its saved ID. If no session can take the answer, the runner can start a new turn in the thread.

Handing over a run's task or marking it `done` retires the run. The runner stops any held process and releases its key and inbox listener.

## Exemptions

A turn that was stopped or that crashed is not asked to return.

## Per-harness enforcement channels

| Harness | Mechanism |
|---|---|
| `claude-code` | `.claude/settings.json` Stop hook calling `.claude/return-check.sh` (curl → `/api/mcp/<token>/return-status`); exit-2 + stderr blocks |
| `codex` | No file written; after each `turn/completed` without a return the runner starts a follow-up turn |

## Adjudication: `POST /api/mcp/<token>/return-status`

Claude's hook uses this route.

```
POST /api/mcp/<token>/return-status
Authorization: Bearer <token>
Body: {} (ignored)

Response 200 empty body     → allow stop
Response 200 non-empty body → force message; hook must block
Response 401                → Token missing, incorrect, or unknown
```

When the run needs to be prompted again, the runner counts it and returns the message.

The `return_status` tool is an agent-only MCP tool that lets an agent check its own return status before stopping.

## Force budget

A run gets at most 2 reminders for one stretch of work, and none once it has returned or is waiting. When the budget is spent the hook allows the stop — the floor below then settles the outcome.

## Drain-gate floor

When a turn ends, the runner checks the same gate:

- returned → session outcome `completed`
- waiting → the run asked; its answer brings it back
- neither → not returned: the runner tries once more after 30 seconds (`crates/runner/src/retry.rs`), then reports the session `failed`

A program that fails after it has returned still counts as returned. The server's session outcomes are `completed`, `failed`, `stopped` and `paused`.
