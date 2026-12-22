# Workspace contract for the first journey

[Guide](rust-architecture.md) · All fields in the first section exist today. The second section is work for Phase 3. Keep the server authoritative for human and agent callers. Validate Rust decoding with responses from the same checkout.

## Today, on a disposable local workspace

Use X-API-Key and application/json. GET /api/health/auth returns {status, timestamp, userId}. Empty userId is the unbound local bootstrap identity. Only then offer POST /api/start with {"name":"Ada","company":"Studio"}. It returns {threadId}. On conflict or lost reply read identity again. Never create another person to recover a missing first thread. Use search_threads or explicitly create a thread with adjust_thread.

POST /api/actions/NAME accepts the body directly. The [router](../../layers/core-api/src/actions/actions-router.ts) returns 200 {ok:true,data} or 422 {ok:false,problems:[{code,message}]}. Handle 400 validation, 401 invalid authentication and 403 no_person outside that envelope. Decode status before the body. A malformed success is uncertain for writes. Do not log private bodies.

### Golden conversation

Replace symbolic IDs below with returned values. H is the person, A is the installed agent acting through existing tools. A deterministic service test can mint a key for the run user via edit_user with key "new" in an isolated fixture only. Never do this alongside a live runner.

| Actor and action | Request | What to use from data |
| --- | --- | --- |
| H open_user | {} | user.id, user.teams[].id. Pick the intended team. |
| H edit_task | See below | task.id, task.ownerAgentId, task.state, threadId. State accepted requests dispatch. Omission gave proposed in the probe. |
| A send_message | {"threadId":"T","questionnaire":{"title":"Reminder","question":"When?","options":["Day 7","Day 9"]}} | message.id = Q |
| H send_message | {"threadId":"T","clientKey":"rune:trial:01","answer":{"resolvesMessageId":"Q","option":"Day 7"}} | message.id. Free text uses text instead of option. |
| A send_message | {"threadId":"T","review":{"taskId":"K","title":"Trial email","reasoning":["Day 7 reminder"],"parts":[{"kind":"text","id":"copy","label":"Email","title":"Reminder","body":"Your trial ends soon."}]}} | message.id = R. A task session can supply task identity through the caller context. |
| H send_message | {"threadId":"T","clientKey":"rune:trial:02","verdict":{"resolvesMessageId":"R","decision":"reject","note":"Name billing day"}} | message.id. Keep the reason with this round. |
| A send_message | {"threadId":"T","review":{"taskId":"K","title":"Revised","reasoning":["Added date"],"parts":[{"kind":"text","id":"copy","label":"Email","title":"Reminder","body":"Billing starts on day 10."}],"previousReviewId":"R","changed":["Day 10 billing"]}} | message.id = S |
| H send_message | {"threadId":"T","clientKey":"rune:trial:03","verdict":{"resolvesMessageId":"S","decision":"approve"}} | Refresh open_task {"id":"K"} and open_thread {"id":"T"}. |

```json
{"teamId":"TEAM","threadId":"T","title":"Trial email","state":"accepted","startRun":true,"program":"codex","doneWhen":[{"id":"d1","what":"Names billing day","by":"review","state":"open","how":null}]}
```

Replayed through the desktop server on a freshly migrated PGlite profile at 1e8fec06c. A simulated agent used the run key. Replaying the answer, rejection and approval with their respective keys returned the original message IDs. The task moved through accepted → review → in_progress → review → in_progress. Both verdicts succeeded. After each, open_task returned in_progress. Approval can resume the agent to finish. See [task semantics](../../docs/objects/task.md). No CLI ran in this exercise. search_sessions was empty even though the task said in_progress.

[Thread declarations](../../framework/domain-model/src/actions/thread.ts) define the flat input with one body per send. Plain text on an existing thread uses {threadId,clientKey,text}. Block blank text and count the 16,384 limit in UTF-16 units. Keys are 8–128 ASCII letters, digits or _-:. Use a fresh OS random UUID per create intent and persist it. Only retry creates on an explicit thread. An edit uses messageId and has different semantics. See [task inputs](../../framework/domain-model/src/actions/task.ts) for whole-list replacement. Never send a partial doneWhen as an update.

### Task progress is a separate read

Use open_task for task.state, task.need and reviewMessageId. Read search_sessions with {taskId,agentId,limit:10} for the current owner. A session state is evidence about that session only. Show the latest recorded session and its time, never claim a fresh pickup from an old attempt. If correlation to the current dispatch is missing, show “Assigned · pickup unconfirmed”. A visible unresolved ask identifies what is waiting. Only task.state done means finished. Use [session declarations](../../framework/domain-model/src/actions/session.ts).

## Required service changes

Implement the three new reads below as authenticated POST projections at /api/reads/list_requests, /api/reads/read_thread_window and /api/reads/read_message. Use the same JSON envelopes as actions. Require a bound person. Register beside [Find](../../layers/core-api/src/routes/search.ts) in core-api, validate request bodies there and delegate queries to the thread package with injected document access. Project existing facts only. No new writes, permissions or independent decision rules in routes. These are display reads, outside THREAD_ACTIONS and the agent tool list. No dummy React consumers or governance exemptions. Agent tools retain open_thread and search_threads.

### 1. Let You point to actual questions

Today search_threads with member gives one need per thread. Use it for discovery only. Add a workspace projection **list_requests** with flat input {limit?,before?}. Use the existing active asks and [viewer rules](../../framework/domain-model/src/actions/thread-need.ts). Return {items,next} with one item per unresolved, visible ask addressed to the viewer, including eligible unnamed reviews. Each contains threadId, messageId, kind (questionnaire or review), senderId, title, createdAt and nullable taskId. Never infer task from thread alone. Order createdAt then messageId descending. Default 20, max 50. next is the last returned {createdAt,messageId} or null. Strictly older on continuation. Filter access, applicability, deleted threads, deleted messages, both redaction forms and withdrawals before filling the limit. activeAsks alone is insufficient. A blocked runner without an ask belongs on the task. Recheck on open. Exercise two asks on one thread, another reviewer and revoked document access.

### 2. Read only what is on screen

Keep open_thread for existing full-history consumers. Add **read_thread_window** as a distinct bounded projection in the thread package using the same access checks. Share row conversion. No second message store. Example proposed input

```json
{"id":"T","around":"Q","limit":40}
```

- One of around, before, after or none. around is a message ID. before and after are exclusive {createdAt,id} tuples using stored precision. No selector means newest. Ascending tuple order defines chronology. Query both sides of around, include target once, fill unused side from the other. Return newest first like open_thread. Default 40, max 80. Reject incompatible selectors at the read boundary.
- Return {thread:{id,computedTitle},rows,older,newer,headMessageId}. older/newer are the oldest/newest returned tuples when more exist on that side, otherwise null. Empty list has null cursors. Each row includes id, threadId, senderId, authorName, createdAt, type, redactedAt, clientKey for own sends only, resolvedAt and a display payload. Redacted rows have no source content. Exclude deleted rows. Use the server's title ladder and sender fallback. Return only projected data. Do not call listMessages without bounds.
- Keep page size predictable. Cap each preview at 2,048 UTF-16 units on a scalar boundary, mark truncation explicitly. Return only a label for HTML, an unknown kind or large review. For full content add **read_message** {threadId,messageId} returning {message} under the same checks. Open exact content before deciding or comparing a retry. Keep the pilot's 8 MiB response ceiling. An oversized detail stays visibly unavailable.
- Refresh by replacing the whole visible range around its anchor, including older content. Keep a separate latest head indicator. A missing anchor on a readable thread returns a specific anchor_missing problem. Purge the old page, try the nearest previously visible neighbor once, then latest with an explanation. Inaccessible thread or missing document returns not_found with no metadata. Never use cached titles as an access fallback.

### 3. Make the decision apply once

For the first slice the reviewed revision **is the immutable message** containing the text result in its review parts. A correction creates a new review linked by previousReviewId. Proposed change for every caller: reject in-place alterations to submitted question or review content. Retain the existing withdrawal operation, replacing an open review with plain text via send_message with messageId. Block withdrawal of decided rounds. Keep read-side redaction handling. No new redaction writer. Today a named reviewer guides routing. Enforcing that reviewer on submission of a verdict would change who can act. Preserve current human and non-self eligibility, show whom it was addressed to and test both named and unnamed routing. No promise that mutable external URLs name a revision. Later documents need document ID and version, code needs a commit and checks for that commit. Preserve access to the underlying evidence.

Today [send_message](../../layers/core-api/thread/src/thread-actions.ts) resolves the ask inside a transaction but calls settleTaskAfterVerdict after it. Before relying on approval, move all required effects inside the same transaction.

1. Recheck thread access before idempotent replay. Return the original result for an identical sender, thread, key and body even after resolution. A changed body is idempotency_conflict. Serialize competing resolutions in the transaction. Recheck eligibility, current task round, target type, live status and exact option. Reject withdrawn or already resolved targets. Preserve the [historical reply rule](../../layers/core-api/src/__tests__/review-card.integration.test.ts). Disable verdict buttons on a known old round. If a newer round wins the race, a valid reply to the old one stays on that card only. Never settle the task or wake its agent from it. Add a verdict-only result field data.verdictEffect with current, historical or standalone, persisted with the decision for identical replay. On historical show “Reply saved on an earlier version” and open the current round on request. Never transfer a decision.
2. Thread owns message and resolution. Inject a task-owned function accepting WriteExecutor to check the current review link, apply [existing review rules](../../docs/objects/task.md), change task state and criteria, and append task changes. No nested edit_task transaction. Extract the existing edit_task transition work, including clearing reviewMessageId on exit, retiring a completed run and staging task_stop where required. Move moveTaskToReview, withdrawReview and settleTaskAfterVerdict into the transaction together. Return task changes and nudges to the caller. Match edit_task(startRun) and addRunToThread by locking task before thread, then target message. Discover candidate IDs before the transaction, recheck their relationships under lock and abort on mismatch. Never take a late task lock from a thread-only operation. Test concurrent assignment and verdict with a timeout.
3. Stage required asker wakes and other durable inbox rows with the same executor. Use actual wake eligibility for the resume branch. No task mutation for standalone questions. Publish both thread and task changes and socket nudges only after commit. Preserve task.changed delivery to dependent tasks, lifecycle propagation, follows and workflows. A failed nudge cannot undo durable delivery. On verdict_race reload the exact decision and show who already acted.
4. Inject failure after resolution and before settlement, and again after settlement before commit. Verify no message, resolution, partial task change, wake or event escapes. Race two humans on Postgres. Retry after dropping the success reply. Assert one decision and exactly the required deliveries.

### 4. Close the loop

Check the actual durable request received by each CLI against [known gaps](current-app.md). Include the task's criteria and reasons, the addressed question and answer, prior correction and relevant notes. Distinguish the named agent from the person. Carry explicit references across handoff. Update existing Find and thread text search to include visible question text, selected option or free answer, review title and verdict note. Share display extraction, preserve caller visibility and literal query rules, exclude hidden JSON, HTML source and redactions. Add nullable matchedMessageId to GET /api/search?q=Day%207 conversation hits and search_threads ThreadListRow. Select the same visible message as the excerpt, null for title-only and non-text listing results. Prove that “Day 7” finds the answer after a restart.
