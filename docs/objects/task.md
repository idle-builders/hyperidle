# Task

A task is a unit of work. Tasks form a tree via `parentTaskId`; a root task has no parent. Every task has a thread (`tasks.threadId NOT NULL`, team-hosted).

Source: `framework/domain-model/src/actions/task.ts`, `framework/domain-model/src/types.ts`, `layers/core-api/task/src/`.

## States

Eight states, declared in `TASK_STATES` (`types.ts`):

| State | Meaning |
|---|---|
| `proposed` | Drafted, not yet picked up |
| `accepted` | Owner committed; dispatch attempt queued |
| `hold` | Waiting — for a dependency or by hand |
| `in_progress` | At least one session has run |
| `blocked` | Owner hit something it cannot resolve alone |
| `review` | Awaiting a human verdict |
| `done` | Finished |
| `killed` | Abandoned |

`done` and `review` are legal targets from every non-terminal state. That lets the auto-completion cascade reach any ancestor, even one that was never personally worked.

## Transitions

Full transition map in `TASK_STATE_TRANSITIONS` (`actions/task.ts`). Key edges:

- `proposed → hold` — entering the dependency-wait chain.
- `hold → accepted` — dependency watcher fires when all deps are `done`.
- `hold → proposed` — a dependency of a task outside a workflow was killed; the task returns for re-planning.
- `in_progress → review` when the run requests a review. The run waits for the verdict. It can mark the task `done` with `edit_task`.
- `done → killed` — only terminal edge; killing is always a subtree operation.

## Dependencies

`tasks.dependencies` is a JSON array of task ids. A task is born `proposed`; if it has unmet dependencies it is moved to `hold`. The dependency watcher (`checkAndUnblockDependents`, `layers/core-api/task/src/dependency-watcher.ts`) runs on every `task.changed` event: when all deps of a `hold` task are `done`, it calls `edit_task({ id, state: "accepted" })`. No notification is sent — the transition is the event. A killed dependency is dropped from dependents that carried it. A held workflow keeps its assigned worker and starts when its remaining dependencies are done. Other held tasks return to `proposed` for re-planning.

A cycle, a self-dependency, or a dependency on a non-existent task is refused at the time it is set.

## Finishing: done by default, review when requested

`tasks.doneWhen` is a JSON array of `DoneWhenLine` objects. Each line has an `id`, a `what` description, a `by` field (`"check"` or `"review"`), a `state` (`"open"`, `"met"`, or `"failed"`), and an optional `how`.

A run finishes its task with `edit_task` by marking it `done` or changing its owner. A review with a task attached moves the task to `review` and leaves the run waiting. Approval marks open review lines met. If the run is brought back, it carries on and hands the task over itself. If nobody comes back and every line is met, the task goes to `done`. Rejection moves the task to `in_progress`.

`tasks.reasons` is a JSON array of `Reason` objects — decisions and assumptions the task records. Each reason has a `kind` (`"decision"` or `"assumption"`), a `what`, a `state` (decision: `"made"` or `"waiting"`; assumption: `"held"`, `"open"`, or `"broke"`), and an optional `why`.

Code: `layers/core-api/policy/src/lifecycle-propagation.ts`.

## Upward propagation

When a child reaches a terminal state, `propagateTaskToParent` checks its ancestors. An ancestor can close once all of its direct children are `done` or `killed`. An unmet review line keeps it open. For an ancestor below the root, the agent sends the review. For the root, the system sends the shipping review.

A race (two children finishing at once) produces an `InvalidTransitionError` from the second one — swallowed silently. The first finisher wins.

## Ship-confirmation message

When all children of a root task finish and the cascade reaches it, `system:propagation` posts a review message ("Confirm shipping?") into the task's thread. Idempotent: the `clientKey` is stable so a retriggered event posts the same message, not a second one.

Code: `createShipConfirmationThread`, `lifecycle-propagation.ts`.

## Ownership and handoff

Only a program run or named agent can own a task. Both use `ownerAgentId`. **Start** creates a Claude run and assigns it to the task. In `edit_task`, `startRun: true` creates the run, and `program` can override Claude. Use `ownerAgentId` to assign an existing agent or run. Start is available once the previous program run retires or the task has no program run owner.

Changing the owner or marking the task `done` retires the program run that owned it. The runner gets a `task_stop` inbox row for the old owner. When an `accepted` or `in_progress` task changes hands, the new owner gets a `task_run` row. The task’s **Runs** list shows its sessions and handover notes. See [How an agent gets work](../architecture/overview.md#how-an-agent-gets-work).

## Hold and stop

A person pauses a task with `edit_task({ id, paused })`. `paused` is set on the task and on every part of it not done; the state stays as it was, so nothing is undone.

- `"hold"` — the agents finish what they are doing, then wait. Nothing new starts in the subtree: moving a paused task to `accepted` is refused (`paused`), so the dependency watcher leaves its waiting parts in `hold`. A new part made under a paused task is paused with it.
- `"stopped"` — the same, and the running sessions of the task and its subtree stop at once.
- `null` — lifts it. Every waiting part whose dependencies are all `done` is accepted. After a stop, each leaf still `in_progress` that waits on nobody's answer or review gets a `task_dispatch_attempts` row with `occasion: "restart"`, so its agent picks up where it stopped. A restart may happen once per stop, so it is left out of the one-dispatch-per-occasion index.

A finished task cannot be paused (`paused_closed`). Stop is not kill: `killed` is terminal; a stopped task starts again.

## Archive

A person archives a finished (`done`) task with `edit_task({ id, archived: true })`, setting `archivedAt`. Only `done` tasks may be archived (`archive_needs_done`); `state` stays `done` so dependencies and completion history stay intact. `edit_task({ id, archived: false })` clears `archivedAt`.

## Kill

Moving a task to `killed` via `edit_task` kills every task beneath it in the same transaction, and stops their running sessions. Kill never travels up. A kill is not a completion — propagation ignores killed subtrees.

## Outcome verdict

When a task reaches `review`, a human may record an outcome. Four values: `met`, `met_with_rework`, `partially_met`, `not_met`. Stored in `outcomeVerdict` + `outcomeSummary`. Not set automatically — always explicit.

## Description

`tasks.description` says what the task is after. `descriptionFormat` is `markdown`, or `html` to make it an app: one whole page that shows what the task is trying to do. The task page shows an app description as a card that opens beside the task; its parts, done when, decisions and assumptions stay as they are.

## Notes

`tasks.notes` is only written via `edit_task({ appendNote })` — atomic append. It is not written by sessions; sessions write `sessions.notes`.

## Source document

`tasks.sourceDocumentId` points at the document a task was promoted from. It is set by `edit_task({ sourceDocumentId })`; the app does not set it.

## Token rollup

`tasks.tokensActualJson` is a JSON string of per-tier token counts, merged by the session-end handler and written back via `edit_task({ tokensActualJson })`. The app does not show it.

## Derived need

`task.need` is a derived, never-stored field computed at read time from the task's state, thread messages, and reasons. It signals what kind of human attention the task requires right now.

| Value | When |
|---|---|
| `"stuck"` | `state === "blocked"` |
| `"input"` | An unresolved `questionnaire` message in the thread, OR a `decision` reason with `state: "waiting"` — unless the thread has questions and every one is answered |
| `"review"` | An unresolved `review` message in the thread, OR `state === "review"` with no review message in the thread yet |
| `null` | None of the above |

Precedence (highest first): `stuck > input > review > null`.

Once every question is answered and every review decided, nothing waits on a person: the agent has the task back, even before it records the decision or leaves the `review` state.

Both `search_tasks` and `open_task` return `need` on every task item. `open_task` also returns `openBelow: { input: number, review: number }` on each `TaskNode` in the `children` subtree, counting descendants (not the node itself) whose need is `input` or `review` respectively. The opened task itself carries the same count for everything below it as `openBelow` at the top of the view. Work stays live through two WebSocket topics: `tasks` is nudged on any task change, and `task:<id>` on a change to that task, to any task below it, or a message in its thread.

Source: `framework/domain-model/src/actions/task-need.ts` (pure logic), `layers/core-api/task/src/task-actions.ts` (wiring and batch message fetch).
