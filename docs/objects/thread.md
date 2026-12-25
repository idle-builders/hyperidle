# Thread

A thread is a conversation attached to one host entity. It holds an append-only sequence of typed messages.

Source: `framework/domain-model/src/thread.ts`, `framework/domain-model/src/actions/thread.ts`.

## Host kinds (closed)

`HOST_KINDS` (`thread.ts`): `document | agent | user | team | factory`.

There is no `task` host kind. A task's thread is `team`-hosted; the task holds a `threadId` column pointing to it. One thread can belong to many tasks (e.g. all tasks created inside that team conversation share it); a task has exactly one thread.

- **document** — thread on a document, visible only to current document readers. Joining the conversation grants no lasting access. Losing access to the document also ends access to the conversation.
- **agent** — thread between a person and an agent (direct message shape).
- **user** — thread between two people.
- **team** — team-wide conversation, visible to the whole team.
- **factory** — factory-wide, visible to everyone.

`team` and `factory` threads are readable by any signed-in principal. `agent` and `user` threads are readable by members only.

## Thread fields

From `ThreadSchema` (`actions/thread.ts`):

- `hostKind`, `hostId` — the entity the thread is about.
- `initiatorId` — who opened it (not the owner; threads have no owner).
- `members` — parsed from the `participants` JSON column.
- `title` — stored column (null ⇒ use `computedTitle`).
- `computedTitle` — viewer-relative, never empty.
- `pinned`, `position`, `resolvedAt`, `deletedAt`, `lastActiveAt`, `createdAt`.

Host is immutable after creation.

A new thread lists its `members`. On an existing thread, `adjust_thread` takes `addMembers` and `removeMembers`, applied to the list as it is at that moment, so two people changing members at once keep both changes. The last member cannot be removed.

The sidebar archives a thread with `adjust_thread({ id, resolved: true })`. A new message reopens it.
An approval or answer archives the thread only when no active review or question remains. A rejection
keeps it open. Deleted and superseded requests no longer count. Pinned threads use `position` in My order.

## Message types (closed)

`MESSAGE_TYPES` (`thread.ts`): `plain | review | questionnaire | verdict | answer | huddle`.

- **plain** — text, optional `format` (`html` makes the whole message an app: its text is one whole page, up to 256 KB, shown as a card that opens it beside the conversation; it cannot carry an anchor or a change, and its page mentions nobody; a text message is at most 16 KB), optional inline refs (entity refs, mention refs), optional `anchor`: where a comment points — a pin on a part of a review, or on a stretch of the text of the thread's document (see [Comments on a document](#comments-on-a-document)), and optional `change`: a change to that text it proposes.
- **review** — something produced, put to a person to judge; has a `title`, `reasoning`, and optionally `stage`, `parts`, `flags`, `previousReviewId` and `changed` (see below).
- **questionnaire** — agent asks a constrained question; has a `title`, `question`, `options` (up to 16).
- **verdict** — a human approves or rejects a review; carries `decision`, `resolvesMessageId` and an optional `note`.
- **answer** — answers a questionnaire; carries `resolvesMessageId` and exactly one of `option` (one of the questionnaire's options, word for word) or `text` (the sender's own words).
- **huddle** — a voice call between the human members of a thread. Payload: `{ startedAt, endedAt: null | string, people: [{ id, joinedAt, leftAt: null | string }] }`. Only a human can start one (`huddle_not_human`); the thread must have at least one other human member (`huddle_no_other_human`); at most one live huddle per thread (`huddle_already_live`). The starter is the first entry in `people`. Agents never appear in `people`. The huddle ends when the last person leaves (`endedAt` set). Joining an ended huddle is refused (`huddle_ended`). Plain messages posted while a huddle is live carry `payload.huddle = <huddleId>` (set by the server). Huddle messages never wake agents.

Only a message's sender can edit it: `send_message` with its `messageId` and the `version` they read replaces the payload. If the message changed since, nothing is written and the server answers `message_changed`; the app then shows the newer text above the unsaved draft, and saving again replaces it. Anyone else — person or agent — is refused (`not_your_message`). Soft-delete via `deletedAt`. Redaction replaces payload with `{ redacted: true, redactedBy, redactedAt, reason }`.

## Comments on a document

A comment on a document is a plain message in the document's thread (host kind `document`) whose `anchor` has no `review`: `part` is the document's id and `spot` a `range` — characters `start` up to `end` of its body, as they were when it was sent. `label` holds the covered words, so the page can find them again after the text around them changes. The server refuses such an anchor on a thread that is not a document's (`anchor_needs_review`), or a range outside the body (`pin_range_outside`). A reply repeats the pin, so each pin is its own little comment; the newest message's range is what it covers now.

- **A proposed change** — `change: { from, to }`: the covered text as it was, and as it should become. Anyone proposes one, on a document anchor only (`change_needs_document_anchor`). On active Markdown documents the native app reads `documentVersion` with the message. It sends `adjust_thread` with `message: { id, proposal: { state, version, from, to, start, end } }`. Apply checks the document version and exact UTF-16 range. The edit and decision commit together. Dismiss records only the decision. The web app still writes through `edit_document` first and records its decision separately with `message: { id, change: "applied" | "dismissed" }`. Each proposal settles once (`change.settled: { state, by, at }`). A repeat returns `change_settled`.
- **Resolve** — `adjust_thread` with `message: { id, resolved: true }` on the comment's first message sets its `resolvedAt`; `resolved: false` reopens it.

## Inline refs

A plain message may carry `refs: InlineRef[]`. `InlineRef` is a discriminated union:

- `EntityRef` — kind `document | task | message`.
- `MentionRef` — kind `mention`; carries `identityId`, `displayName`, `sourceText`.

## Verdicts and answers

A review is resolved by a verdict; a questionnaire is resolved by an answer. Nothing else resolves either. Resolving sets `resolvedAt` on the resolved message.

- **Verdict** — two decisions, `approve` and `reject` (`VERDICT_DECISIONS`, `thread.ts`). A `reject` must carry a non-empty `note` saying why; `send_message` refuses one without (`reject_needs_reason`). There is no "request changes" verdict — to ask for a change, comment. A task in review remembers the card it waits on (`reviewMessageId`): the newest card filed for it, or a message turned into one; editing a card does not change it. A verdict on any other card is only a reply. Turning that card back into a plain message puts the task back to work. Only a human gives a verdict, and never on their own review. A verdict also updates the review's task: `approve` marks its open person-review lines met; if the asking agent is brought back the task returns to `in_progress` and the agent hands it over with `edit_task`, and if no agent comes back it moves to `done` once no line is left open; `reject` moves it to `in_progress`.
- **Answer** — names one of the questionnaire's options (`answer_unknown_option` if it is not one of them) or gives non-empty text of its own. Humans and agents answer the same way.

## The review flow

An agent asks for a human decision by sending a review or a questionnaire (`send_message({ review: ... })` / `send_message({ questionnaire: ... })`). The run waits for the person’s reply. The agent's runner records which session filed it (`review_sessions`). When the verdict or answer arrives, `send_message` (`thread-actions.ts`) writes a `review_answered` row into the asking agent's inbox. Its runner brings the session that asked back — the answer goes into it while it is still live, or it is resumed; if neither can happen, the agent gets a new turn in the thread ([How an agent gets work](../architecture/overview.md#how-an-agent-gets-work)). The session reads a message that says what came back — approved (with the note), rejected (with the reason), or the option picked or words written (`verdict-message.ts`).

No interception exists. The agent elects to ask; nothing blocks a tool call pending approval.

## Idempotency

Appends carry a `clientKey`. The unique constraint `(thread_id, sender_id, client_key)` dedupes retries: a duplicate returns the canonical id, not a new row.

## Who may post

Anyone who can read a thread may also post to it (`canWriteThread = canReadThread`). For `team` and `factory` hosts that is any signed-in user; for `agent` and `user` hosts it is members only. One exception, for posting only: HyperIdle itself (the system actor, shown as "HyperIdle") may post a notice into any thread (`canPostToThread`). It cannot read, adjust or join it, and its messages wake no agent.

## Huddle join and leave

`adjust_thread { id: threadId, message: { id: huddleMessageId, huddle: "join" | "leave" } }` adds or removes the actor from the huddle's `people` list. Joining appends a new `{ id, joinedAt, leftAt: null }` entry (a person who left and rejoins gets a second entry). Leaving sets `leftAt` on the most-recent open entry. When the last person leaves `endedAt` is set on the payload and the huddle is over. Errors: `not_a_huddle`, `huddle_ended`, `huddle_corrupt`.

The server auto-leaves any live huddles for a person when their last WebSocket connection closes (handled in `layers/core-api/src/boot.ts`).

## Wake rule

A program mention such as `@claude` or `@codex` creates a run and adds it to the thread. It retires an earlier active run of the same program and owner in that thread. Use `@claude/<discipline>` to pick a discipline or `@<name>` to reach a named agent. Anyone, a run included, can be reached by their id: `@<id>`. Run display names can repeat, so their `@<id>` is their handle. The same rules apply to document comments.

After a message lands, the send can wake agents under these conditions.

- They were mentioned in the message text.
- Their own latest message in the thread mentioned the sender: they asked, and this is the reply.
- The thread has exactly two members, the sender is one of them, and the other one is an agent.

The sender is never woken. Huddle messages never wake agents. Code: `agentsToWake`, `actions/thread.ts`.

Waking an agent writes a `message` row into its inbox. The runner can deliver to a live session, continue a finished session, or start a fresh turn. See [How an agent gets work](../architecture/overview.md#how-an-agent-gets-work) and [Helpers in a task's thread](session.md#helpers-in-a-tasks-thread).

## Review parts, pins, flags and rounds

Source: `framework/domain-model/src/review.ts`.

- **Parts** — a review is made of parts of six kinds: `preview`, `code`, `image`, `numbers`, `text`, `items`. Each has an `id`, a `label` and a `title`.
- **Pins** — where a flag or a comment points: a part, a few words naming the spot, and a `spot` pointed at the way that part is (an element, a line, a region, a figure, a range of text, an item).
- **Flags** — the sender's own pointers, in the review payload: a pin and what it `says`.
- **Comments** — plain messages whose `anchor` is a pin plus the `review` they are on; a reply repeats the pin, so each pin is its own little thread.
- **Rounds** — a retry is a new review naming the one it follows in `previousReviewId`, in the same thread.

See [interface/reviews.md](../interface/reviews.md) for the whole account.
