# Rune window and interaction model

[Guide](rust-architecture.md) · One UI thread owns state. A Rune render reads state and produces elements. Only input handlers and completed work change state. Rendering never starts I/O. Keep Rune types out of HTTP decoding and persistent files.

## One crate, organized by the thing being changed

Under applications/native/src, introduce these as the first caller lands. Use ordinary Rust modules and concrete types.

| Module | State and responsibility |
| --- | --- |
| main.rs | Rune setup, window events, wake handle and worker shutdown. No product decisions. |
| app.rs | Active identity, route stack, focus target, connection status, generation counters and dispatch. Routes Start, You, Task(taskId), Conversation(threadId, optional messageId), Review(threadId, reviewId), Find(query). |
| api.rs | Loopback transport and typed functions for the [action subset](contract.md). Decode into owned domain values. Keep each feature's wire types next to it as they grow. |
| local.rs | Private profile, atomic draft and pending-write files, restoration and erasure. No message history cache on disk. |
| you.rs | Outstanding requests keyed by message ID. Separate what needs a decision from activity. One thread may contain both a review and a question. |
| task.rs | Task brief, done conditions, reason, assignment, state and links to current work. Display server facts. |
| conversation.rs | Message window, anchor, new activity cue, selection, composer and send state. Share an author row and text styles when actually repeated. |
| review.rs | Exact submitted round, evidence, previous round, verdict and correction draft. Show the exact round and state that sending the verdict is final for it. Allow a follow-up correction without rewriting history. Render the original material beside the reason on wide windows or one step away on narrow ones. |
| find.rs | Literal query, generation, visible hits and return position. Open a specific match, preserve query on Back. |

### Example event trace

From You, Ada opens question Q in thread T. Save the focused row ID and its viewport offset. Push Conversation(T,Q). Start the window and detail reads. Upon arrival verify scope, route generation and request sequence, place Q in view after layout, and offer its actual options. A newly arriving question never replaces Q. Ada chooses Day 7. Persist the exact answer before sending, show “Sending”, then refresh Q, the task if linked, and You. Back restores focus to the next surviving request if Q is gone. No forced navigation after a reply. Keep remaining requests independently addressable.

## Work away from the UI

Use one blocking HTTP worker for the first local slice, a command channel and Rune's wake callback. The UI sends typed commands such as LoadWindow, LoadRequest, Send and RefreshTask. Worker returns typed completions. No async runtime. Prioritize user actions over a refresh due next. Keep at most one requested refresh per active view. A timer never queues work behind itself. Cancel superseded work before it starts. A blocking request already sent can finish within its timeout. Measure user action delay behind an in-flight read.

- Tag work with profile, user, boot and session generation. Reads also carry route generation, object ID and increasing request sequence. Apply only the latest matching read. A newer authoritative access denial must clear a still-open resource even if the initiating view was popped. Invalidate older reads when a write succeeds. Never collapse a denial behind a later success.
- Write completions belong to the stored operation, not the screen. Match scope and immutable key. If the person navigated away, settle the original record without touching the new draft. After an identity switch leave the old record parked. Reconcile it under its original identity.
- Disable proxies and redirects for loopback. Start with the pilot's five-second deadline, 8 MiB ceiling, strict UTF-8 and duplicate-key rejection. Check requested thread and row identities. Unsupported content gets a named placeholder. Never execute HTML or approve content the viewer cannot inspect.
- Only app.rs schedules reads, using a monotonic timer. On focus, route entry and write completion, refresh immediately. While visible, start one refresh cycle two seconds after the last completes. Refresh the active window and visible request summary only. Back off to 4, 8, 16 then 30 seconds on failure. Pause periodic reads when hidden. On wake validate identity and access before repainting protected content. Keep dirty text local. No background resend loop.

## Edits and uncertain writes

Address files by workspaceId, userId, object kind, object ID and intent. Include the target ask or review ID for a decision. Encode IDs as safe path segments. One file per intent stores the draft or its pending operation, including schema version, exact body and clientKey. Write a private temporary sibling, sync, rename and sync the directory. Use a serial file writer. A late draft save cannot replace a pending send or resurrect a cleared entry. On failed persistence keep text visible, explain the failure and do not send. After server success a failed local clear keeps the operation in reconciliation, never a fresh send. Quarantine unreadable records and offer recovery instead of silently clearing them.

| Event | Transition and visible result |
| --- | --- |
| Input | Rune TextEdit owns caret, selection, marked text and undo. Save committed text off the paint path. Flush before leaving or clean Quit. A crash can lose only unflushed edits. |
| Send or Cmd-Return | Ignore while composing marked text. Return inserts a newline. Validate locally. Count UTF-16 with encode_utf16().count() and test emoji at both preview and send limits. Freeze that draft, persist pending, then send. Disable repeat activation. |
| Valid success | Replace pending with cleared state durably, then refresh. If interrupted before clearing, recovery uses the same key. Never clear an unrelated draft. |
| Timeout, disconnect, invalid reply, server error or restart | Show “Delivery unknown”. Verify identity and thread access. Reconcile an exact server match by sender, thread, key and body. A missing match on a page proves nothing. Offer Retry with identical payload and key, or discard the local record with wording that delivery may already have happened. Never resend a changed answer automatically. |
| Definite validation refusal | Return to editable text with the specific problem. Allocate a new key after correction. On conflict or already answered, reload the target before offering any new action. A historical verdict reply is never a successful approval of the current task. |
| Authentication expired | Hide protected UI immediately, suspend writes and restore only after same-person authentication and fresh resource checks. On definitive revocation purge the affected records. |
| Resource denied, deleted or redacted | Invalidate pending reads, clear affected text, selections, accessibility nodes and saved drafts including queued writes. Redaction removes the affected message and its linked decisions from local detail state. Never let an old completion restore them. |

For edit_task creation there is no comparable replay contract. Persist the submitted brief and mark the attempt uncertain on interruption. Use search_tasks with {threadId,startedBy} to read tasks linked to its thread and let the person inspect before initiating another create. Do not infer success from a title. Do not add a generic operation ledger. For a document use the expected server version. Preserve an authorized conflict side by side and require an explicit choice.

## Stable reading and writing

Start with 40 messages. Keep at most 80 mounted in normal use. Use message IDs as keys. Store the first visible ID and its screen offset before replacement. After layout correct the scroll by the offset difference. Follow the tail only when already there or after explicit Jump to latest. Preserve the editor instance across reads. Growing from two to five lines must keep the caret visible. Replacing unrelated content never changes focus.

At an edge load the adjacent page, deduplicate by ID and evict from the far side. During selection keep endpoints mounted. If the next page would evict a selected row, pause paging and offer Copy or clear selection. Access withdrawal overrides selection. Recheck retained rows on refresh, including both pages when spanning a boundary. Verify from real pixels and clipboard that expanding earlier history, resizing and deleting a row above the anchor preserve the reading position.

## Later components keep the same ownership

- Documents retain server Markdown exactly. Unsupported constructs open in source mode without a lossy conversion. Map text edits and block moves in one undo group. Store comment revision, range with explicit units, quote and neighboring context. Map offsets within the known revision, reattach only on unique evidence, otherwise ask. Scroll after layout to the actual caret rectangle. Exercise headings, moves, paste, slash commands and long documents before switching editors.
- Generated apps in messages, tasks and documents open on demand in isolated nonpersistent WebKit. Preserve the current sandboxed frame and pin behavior. Remote previews have a separate navigation policy. No workspace key, native commands or speech bridge in generated pages. Test focus return and nested content with saved fixtures before shipping.
- Calls use a separate trusted surface. Keep existing signaling semantics. Verify real two-person audio, echo, device switching, hangup and local speech attribution before replacement. Keep English composer dictation usable independently. Neither microphone access nor WebKit is needed for the first task.
