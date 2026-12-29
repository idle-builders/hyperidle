# Area C — The conversation screen

## Summary

1. **Cards stand in the conversation** as before: questions, reviews, tasks, documents and apps. `Look at it` opens the review.
2. **Starting conversations works as before**: `New conversation` is a page with the box; the first message makes the conversation. Find's `Ask` still has its own panel.
3. **Huddles and dictation** (C55–C61): inline strip, Join banner, auto-opening live fold with participant names, app-owned call surviving navigation, WebRTC signaling, and composer dictation. C57, C59 and C61 describe the differences.
4. **Native `extra` capability left**: durable disk drafts with idempotent `clientKey` retry/discard (owner-requested).

---

## Results

### Thread header, loading, empty & error states, live updates

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C1 | Thread header shows `"Thread"` chip, `computedTitle`, inline `"Pin"`/`"Pinned"`, inline `"Archive"`/`"Unarchive"`, and `"Huddle"` | `layers/core-ui/src/Thread.tsx:480-515` | `applications/native/src/reader.rs`, `applications/native/src/reader/huddle.rs` | `same` | Chip, title (cut, full text as tooltip), `Pin`/`Pinned`, `Archive`/`Unarchive`, `Huddle`. | — |
| C2 | Archive button is hidden on unarchived threads that have open asks (`headMessageId !== null`) | `layers/core-ui/src/Thread.tsx:496-506` | `applications/native/src/reader.rs` | `same` | | — |
| C3 | Failed thread load shows `"This thread did not load."`, server error reason, and `"Try again"` button | `layers/core-ui/src/Thread.tsx:456-465`, `layers/core-ui/src/Failed.tsx:16-35` | `applications/native/src/reader.rs`, `applications/native/src/load.rs` | `same` | Chip-only header, reason, `Try again`, no composer; a refused refresh replaces the page too, one with no answer changes nothing. One difference: the old app loses what was typed, native keeps its disk draft (C46) and shows it again. | — |
| C4 | Empty thread renders an empty message log | `layers/core-ui/src/Thread.tsx:557-657` | `applications/native/src/reader.rs` | `same` | An empty conversation is an empty log. | — |
| C5 | Messages update live via WebSocket push (`thread:${id}`, `tasks`, `users`) and load full thread | `layers/core-ui/src/Thread.tsx:296,440-445` | `applications/native/src/reader.rs`, `applications/native/src/shown.rs` | `same` | Whole conversation by `open_thread` plus `search_users {runs:true}`; topics `thread:<id>`, `tasks`, `users`, `documents`, plus `task:<id>` for root tasks in the thread; tasks, documents and runs are read beside it, and a refused one of those leaves the messages shown. No windows or paging. A refresh with no answer keeps what is shown; a server refusal shows the failure page (C3). | — |
| C6 | Thread opens scrolled to newest message and follows new arrivals | `layers/core-ui/src/Thread.tsx:440-445` | `applications/native/src/reader.rs` | `same` | Same trigger (entries + people). | — |
| C7 | First-start empty thread (`?first=1`) prefills `"@claude "` and autofocuses composer | `layers/core-ui/src/Thread.tsx:292,662-671`, `layers/core-ui/src/App.tsx:54` | `applications/native/src/reader.rs`, `applications/native/src/composer.rs`, `applications/native/src/main.rs`, `applications/native/src/start.rs` | `same` | After the first start the app opens `?first=1`; once read, a conversation with no message holds `@claude ` with the caret at its end and the focus. A draft or a message wins; the untouched offer is not saved as a draft. | — |
| C8 | Header `"All conversations"`, `"Back to task"`, `"Back to search"`, and `"Tasks & documents"` / `"Conversation details"` controls | `none` | none | `same` | Removed `All conversations`, `Back to task`, `Back to search`, `Tasks & documents`, `Conversation details`. | — |

### Timeline entries — messages, cards, and event lines

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C9 | Plain text/markdown message renders in full (up to 16 KB) inline with rich text | `layers/core-ui/src/Thread.tsx:283-286` | `applications/native/src/reader.rs`, `applications/native/src/design/content.rs` | `same` | Whole text, formatted. The window previews, `"Read full message"` and the bottom pane are gone. | — |
| C10 | Removed/redacted message renders `"This message was removed."` | `layers/core-ui/src/Thread.tsx:256-257` | `applications/native/src/reader.rs`, `applications/native/src/design/content.rs` | `same` |  | — |
| C11 | HTML app message (`format: "html"`) renders inline `AppCard` with parsed `<title>` (fallback `"An app"`), `"App"` chip, `<meta name="description">` summary, and `"Open beside →"` opening a sealed side pane | `layers/core-ui/src/Thread.tsx:283-284`, `layers/core-ui/src/Apps.tsx:37-54,130-146` | `applications/native/src/reader/cards.rs`, `applications/native/src/design/content.rs` | `same` | Card with title, `App` chip, summary and `Open beside →`, all read from the page without running it. The card opens the pane. | — |
| C12 | Questionnaire renders an inline card in the timeline with `"Stuck"` (agent) / `"Needs input"` (human) / `"Answered"` chip, title, rich-text question, clickable option buttons in place, and `"chosen by <who>"` when answered | `layers/core-ui/src/Thread.tsx:86-135,260-270` | `applications/native/src/reader/cards.rs` | `same` | Card in place: chip, title, formatted question, options; a pick is one send. Your own and answered questions cannot be picked. A refused send says why; one with no answer changes nothing; each click sends. | — |
| C13 | Review renders an inline card in the timeline with `"Review"` chip, title, status (`"Approved"`/`"Rejected"`/`"Needs review"` or reviewer avatar + `"<Name> · told <clock>"`), first reasoning line, `"{N} file(s) changed"`, sealed preview thumbnail, `"Look at it"`, and reviewer/verdict note | `layers/core-ui/src/Thread.tsx:154-230,271-281` | `applications/native/src/reader/cards.rs`, `applications/native/src/reader/thumbs.rs`, `crates/viewer/src/still.rs` | `differs` | Card in place with every state. `Look at it` opens the review. The small preview is one still picture of the page (`data:` or web address), where the old card framed the running page: a web view cannot scroll and be cut off inside the list. | low |
| C14 | Root tasks created in the thread appear inline in the timeline (`WorkItem`) at `createdAt` with title, `"<owner> owns this"`, status dot + state (`"Needs review · N review(s)"`, `"Under way"`, etc.), and `"Open ›"` to `/work/:id` | `layers/core-ui/src/Thread.tsx:58-82,300-303,608-627`, `layers/core-ui/src/thread-timeline.ts:62-84,134-146` | `applications/native/src/reader/cards.rs`, `applications/native/src/timeline.rs` | `same` | Stands at its time, with owner, state words, open review count and `Open ›` to the task. | — |
| C15 | Documents/apps created in the thread (`parent: { kind: "thread", id }`) appear inline in the timeline (`MadeCard`) at `createdAt` with title, `"App"`/`"Document"` chip, summary, and `"Open beside →"` / `"Open →"` | `layers/core-ui/src/Thread.tsx:309-312,560`, `layers/core-ui/src/Apps.tsx:57-78` | `applications/native/src/reader/cards.rs`, `applications/native/src/timeline.rs` | `same` | Stands at its time with first line or summary; an app opens beside, a document at its Knowledge address. | — |
| C16 | Option-answer timeline event reads `"<ShortName> went with <option>"`; text-answer reads `"<ShortName> answered: <text>"` | `layers/core-ui/src/thread-timeline.ts:98-102,118-127` | `applications/native/src/timeline.rs` | `same` |  | — |
| C17 | Verdict timeline event reads `"<ShortName> approved <review title>"` or `"<ShortName> rejected <review title>"` (fallback `"the review"`) | `layers/core-ui/src/thread-timeline.ts:128-131` | `applications/native/src/timeline.rs` | `same` |  | — |
| C18 | Multiple resolutions for one ask: latest visible answer/verdict wins | `layers/core-ui/src/thread-page.ts:45-56` | `applications/native/src/timeline.rs`, `crates/server/src/reads.rs` | `same` | `read_message` takes the latest resolution too. | — |
| C19 | Comment with `payload.anchor.label` shows `"· on <label>"` in the message header | `layers/core-ui/src/Thread.tsx:629-634` | `applications/native/src/reader.rs` | `same` | | — |
| C20 | Document-comment `Resolve` / `Reopen` in a document’s own conversation | `none` | `applications/native/src/reader.rs` | `same` | Neither app has them in a conversation. | — |

### Senders, grouping, and times

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C21 | Message timestamps formatted via `clock()` (`HH:MM` today, `yesterday HH:MM`, `Mon HH:MM` <7d, `1 Oct HH:MM` older) | `layers/core-ui/src/Thread.tsx:583,634`, `layers/core-ui/src/thread-timeline.ts:149-157` | `applications/native/src/timeline.rs` | `same` | Local time, worked out when drawn; `HYPERIDLE_NOW` sets the clock in debug builds. | — |
| C22 | Consecutive messages from the same sender within `<= 5 minutes` share one header; interrupted by events/huddles | `layers/core-ui/src/thread-timeline.ts:38,103-114` | `applications/native/src/timeline.rs` | `same` | Same grouping; tasks and made documents break a block as before. | — |
| C23 | Sender avatars with 2-letter initials, human styling, and program marks (`CL` for Claude, `CX` for Codex) | `layers/core-ui/src/Msg.tsx:2-15`, `layers/core-ui/src/senders.ts:43-46`, `layers/core-ui/src/sidebar-lists.ts:160-179` | `applications/native/src/reader.rs`, `applications/native/src/design/marks.rs` | `same` |  | — |
| C24 | Same-name runs in a thread numbered `#1`, `#2` by order of first message, with run `discipline` and `"ended"` badge | `layers/core-ui/src/senders.ts:26-52`, `layers/core-ui/src/Msg.tsx:25-65` | `applications/native/src/design/marks.rs` | `same` |  | — |
| C25 | Clicking an agent or run sender's avatar or name opens `/people/:senderId`; human and system senders are not clickable | `layers/core-ui/src/Thread.tsx:347-350`, `layers/core-ui/src/Msg.tsx:39-61` | `applications/native/src/reader.rs` | `same` | Name and avatar of agents and runs open `/people/<id>`; people and the system are not pressable. | low |
| C26 | System sender renders as `"HyperIdle"` even before user list loads; self renders as `"You"` | `layers/core-ui/src/thread-page.ts:20-23`, `layers/core-ui/src/senders.ts:46` | `applications/native/src/reader.rs` | `same` |  | — |

### Editing, deleting, reactions, replies, attachments, commands

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C27 | In-thread message editing UI (`"Edit"` on own plain messages, conflict view, `"Save edit"` / `"Cancel edit"`, `Escape`) | `none` (API-only in `docs/objects/thread.md:48`) | none | `same` | Removed. | — |
| C28 | No in-thread message delete/redact button | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs` | `same` | | low |
| C29 | No message reactions | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs` | `same` | | low |
| C30 | No file attachments / uploads in composer | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | `same` | | low |
| C31 | No slash commands in composer | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | `same` | | low |
| C32 | Flat thread reply box: label `"Reply"`, placeholder `"Reply, or @someone…"` | `layers/core-ui/src/Thread.tsx:663-670` | `applications/native/src/composer.rs` `composer()`, `design/compose.rs` | `same` | Same words, box, focus ring, growth and scroll of a long text; compared in pictures light, dark and narrow. | low |

### Formatting, rich text, and paste

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C33 | Composer format bar has 7 buttons in order: `Mention`, `Link`, `Bold`, `Italic`, `List`, `Quote`, `Code` | `layers/core-ui/src/FormatBar.tsx:24-45,130-163`, `layers/core-ui/src/Composer.tsx:184` | `applications/native/src/composer.rs`, `applications/native/src/design/compose.rs` | `same` | Same 7 buttons, icons, separator and row with `Record` and `Send`; wraps in a narrow window; stays while recording. Formatting still works while recording. The next speech result overwrites it in both apps. | — |
| C34 | Format button insertions for `Bold`, `Italic`, `Link`, `Code`, `List`, `Quote`, `Mention` | `layers/core-ui/src/rich-text.ts:81-110` | `applications/native/src/design/compose.rs` | `same` | Same text and selection as `addFormat` for all seven, box keeps the keyboard. As before, it cannot be undone. | — |
| C35 | `Cmd+B`, `Cmd+I`, `Cmd+K` formatting shortcuts and grouped undo/redo in composer | `none` | `applications/native/src/composer.rs` | `same` | No formatting shortcuts, as in the old app. When typing into an empty box, the first two letters form one undo step. Each later letter forms its own step. A formatting button or a picked name cannot be undone past, as before (BX22 in `walk.md`). | — |
| C36 | Inline markdown rendering: `**bold**`, `*italic*`, `` `code` ``, `- ` lists, `> ` quotes, resolved `@mentions`, external `http(s)://` links | `layers/core-ui/src/RichText.tsx:4-67`, `layers/core-ui/src/rich-text.ts:22-72` | `applications/native/src/design/content.rs` | `same` |  | — |
| C37 | In-app markdown links (`[label](/path)`) open any valid in-app route while blocking `//`, `\`, `%5C`, `javascript:` | `layers/core-ui/src/RichText.tsx:21-26`, `layers/core-ui/src/rich-text.ts:27` | `applications/native/src/design/content.rs`, `applications/native/src/navigation.rs` | `same` | Every in-app path opens what the app has at that address. | — |
| C38 | Plain text paste into composer | `layers/core-ui/src/Composer.tsx:146-182` | `applications/native/src/composer.rs:689-720` | `same` | | low |

### Mentions

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C39 | Typing bare `@` opens the mention picker immediately with all people, agents, and programs | `layers/core-ui/src/Composer.tsx:73-75`, `layers/core-ui/src/mentionables.ts:105-112` | `applications/native/src/composer.rs`, `applications/native/src/composer/mention.rs` | `same` | Bare `@` offers everyone and both programs, from the live people list the app already holds. | — |
| C40 | Mention picker options are clickable with the mouse as well as selectable via `↑`/`↓` + `Enter`/`Tab`, dismissed by `Escape` | `layers/core-ui/src/MentionPicker.tsx:45-59`, `layers/core-ui/src/Composer.tsx:163-176` | `applications/native/src/composer.rs`, `applications/native/src/design/surfaces.rs` | `same` | Click, `↑`/`↓` going round, `Enter`, `Tab`; `Escape` closes only that `@`. No hover style, as before. Starting dictation leaves the picker open until the text no longer matches. | low |
| C41 | Mention picker displays above composer with header (`"Hand to"` / `"Bring in"` + `"agents and people, same list"`), avatars, role/owner/discipline (`what`), `load` (`idle`/`away`), full list, and footer key hints | `layers/core-ui/src/MentionPicker.tsx:37-74`, `layers/core-ui/src/mentionables.ts:24-69` | `applications/native/src/composer.rs`, `applications/native/src/design/surfaces.rs` | `same` | Over the box, with head, avatars, name, what, load and footer keys; no cap and no height limit, as before. | — |
| C42 | Mention query boundaries, exact > prefix > contains ranking, and program shadowing by non-run users | `layers/core-ui/src/mentionables.ts:53-112` | `applications/native/src/composer/mention.rs` | `same` | Same 40-unit query, ranking, program shadowing, list and order, inserted text and caret. `mentioned_in` is ported for piece 6.5; a reply sends only the text and the server resolves names, as before. Equal ids are ordered by plain string order (old: `localeCompare`). | — |

### Drafts, sending, and failure

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C43 | `Enter` sends message; `Shift+Enter` inserts a newline | `layers/core-ui/src/Composer.tsx:177-180`, `docs/interface/messages.md:33` | `applications/native/src/composer.rs` | `differs` | `Enter` sends, `Shift+Enter` starts a line. With Japanese composition active, Chromium sent the unfinished にほん on Return (CDP, key code 229, isComposing true). Native leaves Return to the input method. No physical IME was tried. | — |
| C44 | Empty/whitespace-only messages cannot be sent; send disabled while sending or recording | `layers/core-ui/src/Composer.tsx:114,199` | `applications/native/src/composer.rs` | `same` | Off while empty, recording, or this conversation's message is on its way. The box stays writable while sending, and another conversation can still send, as before. | low |
| C45 | Outgoing text is trimmed before sending; server failure displays `problems[0].message` (fallback `"It did not send."`) while keeping text in box | `layers/core-ui/src/Composer.tsx:116-122`, `layers/core-ui/src/Thread.tsx:447-454` | `applications/native/src/composer.rs`, `applications/native/src/send.rs` | `same` | Text is trimmed; a refusal shows the server’s `problems[0].message`, else `It did not send.`, and keeps the text; no length limit in the app. | — |
| C46 | Durable per-(workspace, user, thread) disk drafts, pre-send UUID `clientKey`, read-only reconciliation after lost connection, `"Retry"` / `"Check delivery"` / two-step `"Discard…"` -> `"Discard local copy"`, corrupt-draft quarantine | `none` | `applications/native/src/draft.rs:1-175`, `applications/native/src/composer.rs:373-656,770-835`, `applications/native/src/send.rs:1-235` | `extra` | Owner-requested safe retry after lost connection (stays per `index.md`). Its controls show only when delivery is unknown. | low |

### New conversation

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C47 | `"New conversation"` opens directly into a composer with `"Bring in"` mention picker open, derives title from first line without `@mentions` (`titleFrom`, max 64 chars + `…`, fallback `"With <names>"`), creates thread + sends first message (deleting thread if send fails), and allows starting with `@claude`/`@codex` | `layers/core-ui/src/Thread.tsx:676-743`, `layers/core-ui/src/thread-timeline.ts:160-171` | `applications/native/src/conversation/new.rs` | `same` | Same page, texts, order of checks, title, team and programs; unsent text is thrown away on leaving. Kept from native (`extra and stay`): a lost create answer is asked again under the same key, and a lost send answer opens the conversation with the saved message to check (C46). | — |
| C48 | No separate Ask panel: asking is the other side of Find (B29) | `none` | `applications/native/src/find/ask.rs` | `same` | The native-only panel and `conversation.rs` are gone | low |

### Running agent states, run links, and session transcripts

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C49 | Running-agent banner in thread (`"<Agent> is working on this"` / `"waiting for an answer"` / `"waiting for your review"` / `"waiting for <Reviewer>'s review"`) with inline `"Stop"` button | `layers/core-ui/src/Thread.tsx:313,323-336,543-552`, `layers/core-ui/src/thread-timeline.ts:212-231` | `applications/native/src/reader/banners.rs`, `applications/native/src/design/surfaces.rs` | `same` | Same words, rules, place and `Stop`: each press sends, a refusal shows above the box, a lost answer says nothing, success reads only the runs again. | — |
| C50 | Queued-session & pending-agent-mention waiting banner (`"<Agent> is waiting to work on this"`, `"Waiting for <name> to respond"`, and `"— No runner is connected. Open the HyperIdle app to let it reply."`) | `layers/core-ui/src/Thread.tsx:338-341,553-557`, `layers/core-ui/src/thread-page.ts:62-98` | `applications/native/src/reader/banners.rs`, `applications/native/src/design/surfaces.rs` | `same` | Same words and order of precedence, only while nothing runs; follows the runs, messages and runner by itself. | — |
| C51 | Agent state label (`"Working"` / `"Idle"` / `"Paused"` / `"You"` / `"Person"`) on user/agent summary | `layers/core-ui/src/agent-state-label.ts:5-16`, `layers/core-ui/src/People.tsx:1003-1009` | `applications/native/src/people/page.rs`, `applications/native/src/people/words.rs` (`state_label`) | same | On the person's page. All 16 cases recorded from the old code (`page_words_tests.rs`). | medium |
| C52 | `"Thread sessions (up to 40)"` history list inside `"Tasks & documents"` showing ended/queued/running session IDs, outcomes, and failure reasons | `none` | none | `same` | The panel is removed. | — |

### Archive, members, follow, and access

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C53 | Thread readability/writability by host kind (`team`/`factory` any signed-in user; `user`/`agent` members only; `document` current doc readers) and system actor posting | `docs/objects/thread.md:9-20,86-88` | `crates/server/src/visibility.rs`, `crates/server/src/send.rs` | `same` | | low |
| C54 | `"Conversation details"` screen: edit/clear custom title (512 UTF-16 limit), view participants, add/remove members on private threads (cannot remove self), Follow/Unfollow (`thread.message`) with muted-follows notice | `none` (API-only in `docs/objects/thread.md`; no UI in `Thread.tsx`) | none | `same` | The screen is removed; the server actions stay. | — |

### Huddles and dictation

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| C55 | `"Huddle"` button appears only when desktop, no live huddle, and at least one other human member is in the thread | `layers/core-ui/src/Thread.tsx:378-379,509-513` | `applications/native/src/reader/huddle.rs` | `same` |  | low |
| C56 | Inline in-call strip (`"In huddle"` / `"Waiting for the microphone. If macOS asks, allow it."`, inline `"Mute"`/`"Unmute"`, `"Leave"`) and live-huddle banner (`"<Starter> started a huddle"` + `"Join"`) | `layers/core-ui/src/Thread.tsx:517-540` | `applications/native/src/reader/huddle.rs`, `crates/audio/src/lib.rs` | `same` | The page that holds the call is invisible inside the app's window. It is told never to be suspended, or macOS stops it seconds after the window is out of sight. | low |
| C57 | Staying in a huddle while navigating to another thread or screen | `layers/core-ui/src/huddle-call.ts:44-48`, `layers/core-ui/src/Thread.tsx:354-438` | `applications/native/src/huddle.rs` | `differs` | The call belongs to the app. It ends on leave, drop, microphone failure, sign-out, another person or workspace, closing the window and quit, and nothing of it shows elsewhere except `Record` off. As before, a closed app stays listed in the huddle while another connection in the same name (the local runner) is open. One difference: a call the server no longer counts you in also ends (old kept it going, hidden, with the microphone open). Accepted by the lead 2026-12-27. | low |
| C58 | Huddle fold in timeline shows `"Huddle · <Deduplicated participant first names> · <duration \| live>"` and auto-opens live huddle when you are in it | `layers/core-ui/src/Thread.tsx:381-386,561-607`, `layers/core-ui/src/thread-timeline.ts:173-189` | `applications/native/src/reader.rs`, `applications/native/src/reader/cards.rs` | `same` |  | low |
| C59 | Huddle WebRTC signaling (joiner offers to already-joined peers, ICE candidate queueing, STUN `stun.cloudflare.com:3478`, echo/noise/AGC, closing peers on leave) | `layers/core-ui/src/huddle-call.ts:10-373` | `applications/native/src/huddle.rs`, `crates/audio/src/call.html` | `differs` | Same order: the joiner offers, the others answer, leavers are closed. The connections are kept right wherever the person is (old: only while a conversation page was open), and a second offer replaces the connection (old: set on the old one, after which no sound passes). Muting sends silence to the speech helper, as before. The lead kept audio on quick rejoin because the old silence was a timing accident (finding 26 in `walk.md`). | low |
| C60 | Huddle error messages for mic denial, WS disconnect, and Dictation-off transcription error | `layers/core-ui/src/huddle-call.ts:195-210,256-277` | `applications/native/src/huddle.rs`, `applications/native/src/huddle/speech.rs` | `same` | Same words, places and dismissal. | low |
| C61 | Composer dictation (`Record` -> `Stop`, on-device macOS `speech-helper`, `putSpoken` spacing at cursor, read-only while recording, focuses box on final, surfaces Dictation/Speech/Mic System Settings errors) | `layers/core-ui/src/Composer.tsx:91-111,185-196`, `layers/core-ui/src/spoken.ts:5-15`, `applications/desktop/native/speech/main.swift` | `applications/native/src/composer/speech.rs`, `applications/native/speech/main.swift` | `differs` | If dictation hears nothing, selected words survive instead of disappearing. Dictated words stay in the draft. A stuck helper is stopped after 6 seconds. Accepted by the lead only. | low |

---

## Test scenarios

Every test scenario in the old Area C test files, paired with the Rust test covering the same scenario (or `none`).

| Old test file & scenario | Rust test covering same scenario | Coverage / Assertion notes |
|---|---|---|
| `thread-timeline.test.ts`: timeline events, work item where minted, answers & verdicts as events | `applications/native/src/timeline/tests.rs::close_messages_group_and_a_task_answers_and_verdicts_stand_where_they_happened`, `a_typed_answer_and_a_verdict_on_a_missing_review_say_so`, `a_block_holds_messages_at_most_five_minutes_apart` | Covered. |
| `thread-timeline.test.ts`: made-here doc sits where made, between what was said | `applications/native/src/timeline/tests.rs::what_was_made_sits_where_it_was_made_and_splits_the_senders_block` | Covered. |
| `thread-timeline.test.ts`: huddle message and marked plain messages fold into one huddle entry | `applications/native/src/timeline/tests.rs::huddle_message_and_marked_messages_fold_into_one_entry`, `applications/native/src/huddle/tests.rs::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | Covered. |
| `thread-timeline.test.ts`: unmarked plain messages stay outside the huddle fold | `applications/native/src/timeline/tests.rs::unmarked_messages_stay_outside_the_huddle` | Covered. |
| `thread-timeline.test.ts`: `huddleLabel` dedupes names when a person has rejoined | `applications/native/src/huddle/tests.rs::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | Covered. |
| `thread-timeline.test.ts`: `huddleLabel` says `'live'` for an ongoing huddle | `applications/native/src/huddle/tests.rs::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | Covered. |
| `thread-timeline.test.ts`: `huddleLabel` shows duration when huddle ended | `applications/native/src/huddle/tests.rs::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | Covered. |
| `thread-timeline.test.ts`: `workState` (5 cases: Needs review · 2 reviews, Stuck, Under way, Done, Queued) | `applications/native/src/timeline/tests.rs::a_tasks_state_reads_as_on_the_old_page` | Covered (plus 1 review, 0 reviews, Needs input, Stopped). |
| `thread-timeline.test.ts`: `duration` (`12m`, `1h`, `4h 20m`) | `applications/native/src/reader/tests.rs::a_huddle_is_named_by_who_was_in_it_and_how_long_it_lasted` | Covered. |
| `thread-timeline.test.ts`: `clock` (today `08:12`, `yesterday 08:12`, `1 Oct 08:12`) | `applications/native/src/timeline/tests.rs::a_message_today_shows_its_time_and_an_older_one_names_its_day` | Covered. |
| `thread-timeline.test.ts`: `titleFrom` (5 cases: strip mentions, first line, `With ...` fallback, first sentence, 64-char `…`) | `applications/native/src/conversation/new_tests.rs::a_title_is_the_first_sentence_without_the_names` | All 5 cases. |
| `thread-timeline.test.ts`: `runBanner` (10 cases: working, waiting for review/someone else's review/answer, answered, older ask, removed, other sender) | `applications/native/src/reader/tests/banners.rs` (`a_run_with_no_ask_is_working` to `someone_elses_review_does_not_count`) | All 10 cases; "for anyone" and "for you" share one test. |
| `thread-page.test.ts`: `answer` uses the last visible resolution (ignores deleted/redacted) | `applications/native/src/timeline/tests.rs::an_answer_or_verdict_uses_the_last_visible_resolution`; `crates/server/tests/server/reads.rs` (two answers) | Covered. |
| `thread-page.test.ts`: `verdict` uses the last visible resolution (ignores deleted/redacted) | `applications/native/src/timeline/tests.rs::an_answer_or_verdict_uses_the_last_visible_resolution` | Covered. |
| `thread-page.test.ts`: system actor is present even before users load | `applications/native/src/reader/tests.rs::a_conversation_reads_oldest_first_with_names_times_and_events` | Shows `"HyperIdle"`. |
| `thread-page.test.ts`: unloaded thread has no visible messages or resolutions | `applications/native/src/timeline/tests.rs::an_unloaded_thread_has_no_messages` | Covered. |
| `mentionables.test.ts`: agents and people in one list with owner, discipline, load (`idle`/`away`/empty), excluding self/system/retired | `applications/native/src/composer/mention.rs::agents_and_people_are_one_list_with_whose_their_craft_and_their_load` | Covered. |
| `mentionables.test.ts`: `matching` — exact/prefix before contains, no match empty | `applications/native/src/composer/mention.rs::exact_names_lead_then_prefixes_then_names_containing_it` | Covered. |
| `mentionables.test.ts`: longer person mention wins over program with same prefix; `@claude/design` matches program | `applications/native/src/composer/mention.rs::a_longer_name_wins_over_a_program_with_the_same_start` | Covered. |
| `mentionables.test.ts`: `@CLAUDE/Équipe-2` and named `claude` winning over program (lowest id) | `applications/native/src/composer/mention.rs::the_winning_name_stands_for_the_alias_and_for_equal_names` | Covered. |
| `mentionables.test.ts`: hidden user (self or retired) shadows program with same name | `applications/native/src/composer/mention.rs::a_hidden_person_still_takes_a_programs_name` | Covered. |
| `mentionables.test.ts`: offers agent programs unless a named agent already answers to its name | `applications/native/src/composer/mention.rs::programs_are_offered_unless_a_named_agent_answers_to_the_name` | Covered. |
| `mentionables.test.ts`: `typedMention` (`@bu`, `hi @Maya Ch`, `hi @`, `me@maya` -> null, `@ bu` -> null) | `applications/native/src/composer/mention.rs::a_mention_is_an_at_starting_a_word_right_before_the_caret`, `applications/native/src/composer_tests.rs::box_and_picker::a_bare_at_offers_everyone_over_the_box_with_what_they_do` | Covered. |
| `rich-text.test.ts`: `parseRich` bold, italic, code, external link inline | `applications/native/src/design/content_tests.rs::bold_italic_code_and_a_link_inside_a_line` | Covered. |
| `rich-text.test.ts`: `parseRich` in-app link (`/people/me`) | `applications/native/src/design/content_tests.rs::a_link_to_a_page_inside_the_app`; `applications/native/src/reader/tests.rs::links_in_a_message_open_what_they_name` | Covered. |
| `rich-text.test.ts`: only server-resolved mentions highlight, longest name wins, unknown/email stay plain | `applications/native/src/design/content_tests.rs::only_a_mention_the_server_resolved_is_one_the_longest_name_winning` | Covered. |
| `rich-text.test.ts`: `- ` makes list, `> ` makes quote, blank lines skipped | `applications/native/src/design/content_tests.rs::dash_lines_make_one_list_angle_lines_a_quote_blank_lines_nothing` | Covered. |
| `rich-text.test.ts`: unsafe links rejected (`/\evil.com`, `//evil.com`, `/%5Cevil.com`, `/a\b`, `javascript:alert(1)`) | `applications/native/src/design/content_tests.rs::addresses_that_leave_the_app_are_not_in_app_links` | Covered. |
| `rich-text.test.ts`: `addFormat` (`bold`, `italic`, `link`, `list`, `mention`) | `applications/native/src/design/page_tests.rs::each_button_writes_what_rich_text_ts_writes`, `a_button_is_one_step_to_undo` | Covered for all 7 formats. |
| `msg-run-link.test.tsx`: a run's name and avatar open its page | `applications/native/src/reader/tests.rs::the_name_and_avatar_of_agents_open_their_page_and_people_are_not_pressable` | Covered. |
| `senders.test.ts`: `senderLooks` (run numbering `#1`/`#2`, `CL`/`CX`, `You`, discipline, `ended`) | `applications/native/src/design/tests.rs` (`runs_of_one_name_are_numbered_and_say_their_discipline_and_end`); `applications/native/src/reader/tests.rs::a_conversation_reads_oldest_first_with_names_times_and_events` | Covered. |
| `spoken.test.ts`: `putSpoken` (6 spacing cases: empty, after word, after space, before word, before punctuation, empty said) | `applications/native/src/composer/speech.rs::spoken_words_get_the_spaces_around_them`, `selection_is_replaced_once_with_each_result`, `empty_final_without_speech_preserves_existing_selection` | All six cases; also Unicode and a selection kept on an empty result. |
| `agent-state-label.test.ts`: `agentStateLabel` (5 cases: Working, Idle, Paused, You, Person) | `none` | Not implemented in native. |
| `huddle-call.test.ts`: stops tracks granted after call ends | `crates/audio/src/probe.rs::verify_end_while_asking` | Covered (`HYPERIDLE_TEST_WEBKIT=1`). |
| `huddle-call.test.ts`: leaves replacement call alone when previous mic request rejects | `crates/audio/src/probe.rs::verify_reject_after_end_leaves_replacement_alone`, `applications/native/src/huddle/tests.rs::starting_another_ends_the_first_only_once_the_server_has_let_you_in` | Covered in both WebKit probe and native state tests. |
| `huddle-call.test.ts`: does not send offer completed after hangup | `crates/audio/src/probe.rs::verify_offer_completed_after_end` | Covered (`HYPERIDLE_TEST_WEBKIT=1`). |
| `huddle-call.test.ts`: stops speech helper if it finishes starting after hangup | `applications/native/src/huddle/tests.rs::a_call_left_before_the_microphone_opens_never_starts_the_helper_and_leaving_stops_it` | Covered. |
| `huddle-call.test.ts`: keeps peer that answered an offer queued during mic permission | `crates/audio/src/probe.rs::verify_offer_while_asking`, `applications/native/src/huddle/tests.rs::another_persons_huddle_is_named_and_joining_offers_once_the_microphone_opens`, `signals_reach_the_page_only_for_this_huddle_and_from_others_and_its_own_go_out` | Covered in both WebKit probe and native state tests. |
| `huddle-call.test.ts`: closes audio context and stops speech when hangup happens during audio worklet setup | `crates/audio/src/probe.rs::verify_end_while_the_worklet_loads` | Covered (`HYPERIDLE_TEST_WEBKIT=1`). |
| `pending-mention.test.ts`: run-row with `runnerConnected: false`, `runnerConnected: true`, named agent, + 6 null cases | `applications/native/src/reader/tests/banners.rs` (`a_mentioned_run_with_no_runner_says_why_before_anything_else`, `…_gives_no_why_and_the_queue_comes_first`, `a_named_agent_that_is_no_run_…`, `nobody_is_waited_for_…`) | All 9 cases. |
| `__e2e__/thread.spec.ts`: hand-off opens at newest message, reviews (`Maya Chen · told`, `"Look at it"` -> `?review=`), work item strip (`Builder owns this`, `Needs review · 2 reviews` -> `/work/:id`) | `applications/native/src/reader/tests/cards.rs::a_review_says_where_it_stands_and_who_it_waits_for`, `tasks_stand_where_they_were_started_and_open_their_page`, `a_card_that_arrives_goes_to_the_newest_and_a_run_does_not` | Covered (`Look at it` navigates to `/conversations/t?review=r`; work item opens `/work/:id`). |
| `__e2e__/thread.spec.ts`: picking an option answers Maya's question in place (`aria-pressed`, `chosen by you`, disabled, event `"You went with …"`, sidebar clears `Needs input`) | `applications/native/src/reader/tests/cards.rs::picking_an_option_answers_in_place`, `a_question_says_who_is_stuck_and_marks_what_was_chosen` | Covered in timeline (sidebar clears on `"conversations"` reload). |
| `__e2e__/thread.spec.ts`: sender name and avatar open agent's Folders page (`/people/:id`); human sender not a button | `applications/native/src/reader/tests.rs::the_name_and_avatar_of_agents_open_their_page_and_people_are_not_pressable` | Covered (run pages not yet built in `people.rs`). |
| `__e2e__/thread.spec.ts`: writing a message with mention picker (`Thanks @`, `Escape`, backspace + `@Ma`, `Enter` inserts `@Maya Chen `, `Enter` sends, clears box, appears with bold `@Maya Chen`) | `applications/native/src/composer_tests.rs::box_and_picker::a_message_is_written_with_the_picker_and_sent_with_return` | Covered up to the send and the cleared box; the bold `@name` in the timeline is `design/content_tests.rs::only_a_mention_the_server_resolved_is_one_the_longest_name_winning`. |
| `__e2e__/thread.spec.ts`: new conversation starts with `"Bring in"` picker, first message + `@Ma` + `Enter` + `Enter` creates thread titled by first line without mentions and navigates to it | `applications/native/src/conversation/new_tests.rs::a_new_conversation_starts_with_the_picker_and_its_first_message_makes_it_a_thread` | Covered. |
| `__e2e__/start.spec.ts`: first start lands in its first conversation with `@claude ` in the focused box | `applications/native/src/conversation/new_tests.rs::a_first_start_lands_in_its_conversation_with_an_agent_offered`, `a_first_start_offers_nothing_over_a_draft_or_a_message` | The page itself: `applications/native/src/start_tests.rs`. |

---

## Not covered

- Full review-judging screen internals (`Judge.tsx` / `ReviewPart.tsx` vs `you.rs` / `you/pins.rs`) beyond the in-timeline review card and `"Open review"` / `"Show <label> in preview"` entry points (owned by the reviews area).
- Sidebar conversation list ordering, unread badges, and sidebar archive actions (`Sidebar.tsx` / `sidebar-lists.ts` vs `ordering.rs`) beyond thread-screen header actions (owned by the navigation/sidebar area).
- Deep server-side wake-rule, notification fan-out, and runner session-delivery internals (`crates/server/src/send.rs` wake logic, `crates/runner/`) beyond how they surface on the conversation screen.
- Visual styling tokens, spacing, typography, and Paper CSS layout (`app.css` / `tokens.css` vs Rune styles) except where functional UI elements (chips, icons, separators, thumbnails, avatars) are present or absent.
