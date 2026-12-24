# Native coverage and cutover ledger

Planning and coverage ledger for the native Mac migration on `origin/rust` under `T-dgpbwj`. Use the integration record below to distinguish tested paths from planned work.

## Baseline and proof rule

- **Branch model:** `origin/rust` is the parallel integration branch while `origin/main` stays shippable until cutover.
- **Main drift at planning time:** `origin/main` is `d96ac3c11` and `origin/rust` is `25828adb4` (51 commits ahead). `git rev-list --count origin/rust..origin/main` is `0` — zero `main`-only commits at these refs. Re-fetch `origin` and repeat before each milestone, comparing changed React, API, runner and desktop files rather than route names alone.
- **Validation before implementation:** Every bundle captures a real authenticated action response, checks refusal and conflict behavior, proves decoding and stale-response handling in Rust tests, and exercises the actual Rune window against scratch data. Run repository check, lint, affected tests and native crate tests (`cargo fmt --check`, `cargo test --locked`, `cargo build --release --locked`). Headless render proves layout structure only; painted output, keyboard focus, clipboard and restart recovery require window evidence. Record commit, profile, steps, results and open gaps. No row below is marked complete from source inspection.

## Already landed on `origin/rust`

Rune baseline: [main.rs](../../applications/native/src/main.rs), [app.rs](../../applications/native/src/app.rs), [api.rs](../../applications/native/src/api.rs), [reader.rs](../../applications/native/src/reader.rs), [conversation.rs](../../applications/native/src/conversation.rs), [composer.rs](../../applications/native/src/composer.rs), [send.rs](../../applications/native/src/send.rs), [task.rs](../../applications/native/src/task.rs), [task_api.rs](../../applications/native/src/task_api.rs), [asks.rs](../../applications/native/src/asks.rs), [decision.rs](../../applications/native/src/decision.rs), [you.rs](../../applications/native/src/you.rs), [find.rs](../../applications/native/src/find.rs).

- **Local developer stack (1A–1C):** `npm run dev:native` ([native-dev.ts](../../tools/setup/src/native-dev.ts), `T-rvkxj9`), reopen/stop ownership (`T-a5nfws`), and runner-free staged demo `--demo` / `--advance` ([native-demo.ts](../../tools/setup/src/native-demo.ts), `T-g2twsj`) landed at `13b84162d`. Live Codex/Claude handoff verification (`1D`, `T-nrsbse`) stays a local gate.
- **First journey & Milestone A slices:** Local bootstrap (`/api/start`), recent conversations (`search_threads`), bounded thread window reading (`read_thread_window`, `read_message`), durable plain-text send/retry (`send_message` with `clientKey`), **new conversation creation** with people and agents (`5ed4c412c`, `T-za57qy`), **targeted `@` agent mention picker** with duplicate-name `@id` fallback and one-wake retry (`25828adb4`, `T-5fkmat`), single-task handoff creation (`edit_task`), **You** open asks (`list_requests` for questionnaires and `text`-only reviews with approve/reject/answer), and **Find** over conversations (`/api/search` + anchored jump). These are narrow slices, not full parity with React.

## Integration record

The local checks used a private demo profile with the runner disabled. No external messages or live model calls were needed. A passing native test count covers the combined checkout at that commit. It does not establish that every screen has been inspected on a Mac.

| Area | Changes on `rust` | Observed behavior and scope |
| --- | --- | --- |
| Home and conversations | 6cc693060, f0739f617, 4d46cc4e0, afa865256 | Opened People and returned to the trial conversation in the Mac app. Verified title, pin, resolution, follows and membership changes on scratch data. Edited a message and refused an edit after its source changed. A concurrent write after preflight can still win. |
| Conversation content | b67d00320, 178be50c2, 5cc07f24d, 6978d7f8a | Read thread Markdown, checked mention replay and inspected a mixed review without enabling approval. Service tests cover redacted huddle metadata. HTML execution and interactive review remain separate. |
| Directory | 85f87ee9d, 24c57d9a5, 8fee92280 | Created an agent with a workspace team and read back its AI identity. Added and removed a team membership. Team renaming has no action. |
| Work and sessions | 088c7fc91, 078b86ae6 | Read real tasks. Task and thread session lists correctly returned empty on the runner-free profile. Start and stop controls have wire tests. 124 combined native tests passed. |
| Knowledge, workflows, Inbox and Ask | 95b3ad3b4, 2d8aaeda2, df82a35aa, e92ba4029 | Read a Markdown document, paused and resumed a workflow, loaded notifications and follows, and created Ask conversations for agent and program targets. |
| Plugins | 2d12a9dec, ffffa5a35 | Installed a bundled plugin, disabled it and enabled it again. |
| Authoring and task changes | a2bbc28d5, bd51200ed, f2449eef0 | Created and revised Markdown and refused a stale save. Paused, resumed and cancelled a task. Added a review requirement, check, assumption, decision and note. |
| Conversation ordering | 354d64a96 | Loaded 12 recent conversations from the demo. Verified paging and position requests in automated tests. |

At f2449eef0 the Mac window showed Harbor Studio tasks, trial task controls and the published Checklist under Welcome with revision 2 and its Markdown body. Escape returned from task detail to results and Home. Owner, author and scope labels included raw IDs. The combined native suite passed 133 tests. At 078b86ae6 repository verification, 861 affected tests and 1,117 service tests passed.

### Rust development bundle

The [development app](../../tools/app-mac/README.md) at `529f91134` includes the Rust services, PostgreSQL, migrations, plugins and speech helper. A local Mac check moved the signed app, opened it twice with a temporary home and only system tools on PATH, confirmed the host identity stayed the same and stopped the host. All five launcher tests passed.

The native test run through `91c548ade` passed 244 tests. The PostgreSQL read check returned an app placeholder in the conversation and full HTML on a separate read. WebKit checks exercised isolated pages and pinned feedback. The audio checks used synthetic peers and local samples through mute and teardown. The server rejected late speech after leave (`fa0fdf41e`).

Keep real microphone permissions, speech recognition, calls between machines, installed profile migration, release signing and update checks open. The earlier demo observations below refer to the Node host.

### Integrated desktop workflows

These checks used the Mac client and a private local host with the runner disabled. The host ran the normal actions against a migrated database. The scenario names below identify scratch data.

| Area | Rust commits | What was checked |
| --- | --- | --- |
| History and Find | c938bd9c2, 0f97434d4 | Opened the matching transcript message in an ended one-minute huddle. A search for Trial returned conversation, Work and document hits. Only transcript rows in the loaded window fold. HTML apps stay closed. |
| Work | 9e3e100c5, ae830a31f, 3bf763bb9, 34b167262 | Created Scratch plan, verified follow and unfollow, and read back the archive flag after archiving and restoring the finished task. Attachment titles load in a batch. The Rune test opened Markdown, refused HTML and cleared inaccessible material. |
| People | d4ca21725, 88a486f84 | Set the team's default runner and checked its identity. The signed-in person's profile showed Scratch plan. Human profiles list work they started. Agent profiles list assigned tasks. |
| Routines and plugins | e853f858b, 9a4ab530b | Saved a manual workflow. Installed test plugins from a folder and a ZIP. Git installation has request coverage only. |
| Inbox and You | c7a077c05, 6b2c35193 | In the Mac window, opened the trial reminder task from its notification, opened Reminder timing, saw Mira's question with Day 7 and returned to the same task. The next Escape lost the Inbox origin in this build. |
| Knowledge | afcfeffc2 | Published Checklist and verified team and workspace visibility in successive revisions. A regression test caught a blank sharing title after creation and passed after the fix. |
| Scoped notifications | 88627f4de | Marked the current conversation read. The unrelated task notification stayed unread. |
| Readable names | c670f1d5a | Verified Mira as owner of the trial task. Missing names use unavailable labels. |
| Workflow chains | e1e9fd070 | Ran and removed a manual workflow, then appended a step to a separate workflow and read it back. The live check exposed a crash serializing new steps and a false mismatch after the database reordered filter keys. The corrected client passed the same check. |
| Knowledge comments and icons | 126a6f214, 2ede3a78f | Followed and unfollowed Checklist, opened its discussion, posted a scratch comment, resolved and reopened it. Set, changed and cleared its icon. Resolve controls appear only through Open discussion. The window response lacks host kind for other routes. |
| Profile documents | 51da73bdb | Created a missing About document for Ada. Two subsequent opens returned the same document ID and the expected identity slot. |
| Nested task navigation | 6627674f7 | Replayed the Inbox path above in the Mac release build. Escape restored Inbox with keyboard focus on the same notification. Rune tests also covered Find and the original Work list including its team, order and query. |

At 6627674f7, formatting, locked checks for all targets, 184 locked native tests and the locked macOS release build passed. The two main-only commits through 33b22b39c changed only the worktree cleanup rule already present on rust via 1e0fafb30.

At 2ede3a78f, 177 locked tests passed and the Mac release build succeeded. In the Mac window, Checklist showed Ada as author. Open discussion led to its two comments with separate Resolve controls.

At 34b167262, repository verification, 861 affected tests, 2,004 full unit and component tests and 1,117 service tests passed. The changes through 6627674f7 after that host check touched only the native client. At afcfeffc2, 165 locked native tests passed.

The Work action to add a review criterion serves the same purpose as React's Ask for a review. Both append a requirement to `doneWhen`. Neither creates a review card. Questions belong to the conversation, so parts sharing one conversation can show the same question. Work displays up to 100 matches and disables reorder on incomplete results.

## Actual surface inventory

React route authority: [App.tsx](../../layers/core-ui/src/App.tsx). Sidebar destinations and overlays: [Sidebar.tsx](../../layers/core-ui/src/Sidebar.tsx). Desktop bridge inventory: [preload.ts](../../applications/desktop/src/preload.ts) (`join`, `cancelJoin`, `runner.state`, `runner.moveHere`, `folders.pick/list/add/remove`, `speech.start/stop/audio`) — every retained bridge capability needs a native host path before Electron deletion. Paths in the evidence column are under `layers/core-ui/src` unless qualified.

| Surface | Native behavior and evidence | Work still open |
| --- | --- | --- |
| Conversations | `reader.rs`, `threads.rs` and `ordering.rs` cover recent, search, new conversations, members, rename, pin, follow, archive and reopen. | Check cleanup if the first message fails. React uses deletion to roll back creation. Check return position across long threads. |
| Messages and Inbox | `composer.rs`, `messages.rs` and `inbox.rs` cover send, edit, mentions, follows, titles and opening sources. | Check recovery after interruptions and unread changes while a conversation remains open. |
| People | `people.rs` and `settings.rs` cover agents, teams, profiles and instructions. | Confirm ownership and account changes on two installed Macs. |
| Work | `work.rs`, `lifecycle.rs` and `task.rs` cover detail, parts, dependencies, criteria, assignment, steering, run history and outcomes. | Rehearse a live handoff and verify long-running work after sleep. |
| Local control and joining | `b4413e039`, `945fe7bf6`, `0067c88fb`, `6027d6162` and `7764a4cd3` cover ownership, folders, profile isolation and shared HTTPS transport. | Joining uses the command line. Build join, cancellation and workspace selection in the window. Test the system picker and Move here on two machines. |
| Knowledge | `knowledge.rs`, `documents.rs` and `discussion.rs` support tree navigation, Markdown source edits, conflict comparison and proposal decisions. | Check range display in discussions, rich editing and Markdown round trips. |
| Workflows and plugins | `routines.rs`, `authoring.rs` and `plugins.rs` support workflow editing, agent triggers and plugin lifecycle controls. | Test a real installation and update. |
| Apps and reviews | `840f1caa1`, `2c9f8dd8b` and `asks.rs` cover isolated HTML, pins and reviews with text, code, numbers, items, images and previews. | Test external revisions, cross-device replies and recovery of unsent comments. |
| Calls and speech | `adfa2b412`, `f3c484baf` and `ff25db730` cover signaling, the call window and dictation. | Test physical devices and permissions. |

## Implementation order

Initial bundles under `T-dgpbwj` in dependency order. The integration record above tracks later splits and actual results.

- **Foundation first:** `T-47kmbc` (shared home destination switch and authenticated worker path).
- **Independent module reads & core writes:** `T-8vxadw` (thread metadata/pin/resolve/follow), `T-6mzx9w` (group participant add/remove), `T-gcqqgr` (own plain-text edit & ordinary reply), `T-snra6v` (inbox notifications & follow prefs), `T-akasey` (people/teams reads), `T-nb9dyw` (work/task reads), `T-xbsxg7` (document tree/search/read), `T-5zan5f` (workflow read + pause/resume), `T-rz6598` (plugin inventory + bundled install).
- **Dependent write modules (after their read contracts):** `T-gnqstc` (own profile/prefs, agent/team writes, pause), `T-hs32zc` (task create/edit, ownership, parts/dependencies, pause/resume/cancel), `T-v8ehns` (Markdown create + version-checked source edit), `T-a4sd6x` (workflow create/edit & outcomes).
- **After core screens** — team membership `T-j6vxka`, task lifecycle `T-82h5w5`, task attachments and source documents `T-bnjdra`.
- **Cross-cutting finish:** `T-9rx6aj` (entity cross-links, origin/reading position restore, remaining ordinary navigation).

### Follow-on checks on the Rust branch

These checks cover HTTP responses, database state and controls rendered in Rune tests. They do not establish that each flow has been exercised in the packaged window.

| Area | Evidence | Remaining limit |
| --- | --- | --- |
| Conversations | `f2194bbe0` shows verdict notes while hiding redacted data. `b64529b3e` skips history on controls and reorder. `9329842dc` creates a team-hosted conversation without copying the roster. `e1d14c9cc` opens the exact question or review after a fresh read. | Team conversations are readable across the workspace. A review outside the window appears as “the review”. |
| Conversation list | `21caf8926` shows needs, keeps those rows in Inbox and supports Archive and Reopen with keyboard focus recovery. | A new need can arrive between a click and the server write. |
| Comments | `c390a8ef9` resolves and reopens a comment beside a 9 MB message. The change and the fresh message read each returned under 4 KB in PostgreSQL tests. | If the target itself exceeds the client read limit, the update remains unconfirmed. |
| Work | `f55820366` displays the saved outcome and preserves task and message drafts on a round trip to the conversation. `e9b69d3cf` covers start, stop, restart, live session history and reassignment in the native client and PostgreSQL. | Work results are bounded. Incomplete searches cannot be reordered. |
| Notifications | `1ded2a661` adds general preferences and checks existing follows before a write. | Simultaneous writes from two clients can still duplicate a follow. |
| Workflows | `929824e01` covers Claude and Codex steps, event and state filters, later schedules, loops and step IDs. `13a0d7aa8` covers routine creation from agent profiles, pause, resume and prompt navigation. | Save a new step before referencing it. Specific-object filters stay read-only. A reassignment can still race an edit. |
| Knowledge and plugins | The app supports publishing, sharing, moving, reordering, version comparison and manual draft recovery. Plugin controls include disable, remove, undo and contribution restore. | Verify Git installation and conflict recovery on real work. |
| Reviews | Current, supported multipart evidence permits decisions. Invalid targets and changed evidence block the write. The viewer supports element pins and inline images. | Recheck superseded cards and exact external artifact versions. |
| People | `6a841576e` checks team and owner choices when creating an agent. | Native starts with team ownership. It refuses ambiguous team names. |
| Task origins | `35816b32c` opens the originating workflow and scrolls to its step even with duplicate titles. | Back goes home. Unsaved task drafts block this jump. |
| Inbox sources | `0c662fa0e` resolves titles by kind and ID. `583be5259` marks matching unread notifications after the source loads in a visible window. | The packaged Inbox displayed “Winter launch plan” for a 9 MiB document using the title query in `ef5ddf927`. A slow title lookup still delays the list. A failed automatic mark leaves Mark seen available. |
| Background updates | `0a536190c` refreshes visible Work and Inbox views after five seconds, backing off to 30 seconds after failures. Tests cover focus, typing, in-flight writes and account changes. | People, Knowledge, Workflows and Plugins still require manual refresh. Hiding the window discards results. Reads already in progress can finish. |
| Child documents | `2f90c5aa2` creates a team document under its parent in one request and separates its draft from other edits. | Search again to refresh the tree. Leaving Knowledge clears parked drafts. |
| Review comments | `7d612c059` targets the author’s flag, retries a lost reply with the same key and opens the conversation at that review. The timeline returns to the saved verdict note. | T-59d62h restores a draft and its retry key only for the same account, workspace, review and evidence. A send interrupted before acknowledgement can still show as uncertain. Retry is explicit. |

### Document decisions and release checks

`284fbee76` adds Apply and Dismiss to the full proposal in a document conversation. Apply checks the exact UTF-16 range and version of an active Markdown document. Two writers applying the same proposal produced one edit and one refusal. A forced settlement failure rolled back the edit. Native button tests cover repeated clicks and a changed account. Draft-document decisions remain open. The web client still saves and settles in two calls.

In the packaged window at `284fbee76`, a disposable Harbor Studio profile showed “old dates” and “Friday” before Apply. The window confirmed the change. An authenticated read returned “😀 Friday” at version 2 and the message recorded “applied”.

At that revision 297 native tests passed and one Keychain test was skipped. The PostgreSQL run passed 18 cases across thread adjustments, reads, tasks, documents, users and workflows. The last check of `origin/main` found two commits outside `origin/rust`, both for the worktree cleanup rule.

At `2c6801627`, 301 native tests passed with one Keychain test skipped. All 18 PostgreSQL cases passed again, along with 33 package type checks, lint and 1,968 affected tests. In the development app built from `2d9d7f1e4`, the Getting started conversation displayed bold and italic text, bullets, code, a quote and an underlined task link. Clicking the link opened Publish the launch checklist. Escape and Back to conversation each returned to the same message. Closing the window left authenticated host health at `ok`. Explicit stop then shut down the disposable profile.

The relocated bundle test also checks the catalog against bundled plugins, compares manifests with the checkout and inspects library references in the app and PostgreSQL. The checkout remained present. The test checks speech helper packaging without recording audio. See [offline copy inventory](storage.md#inventory-an-offline-electron-copy--t-cfvhtm) before any import.

In the T-zmbtqw development window, selecting “Friday” in “😀 Friday” opened the comment form. Sending a replacement opened the document conversation. Reading and applying that proposal produced one message with UTF-16 offsets 3–9, recorded as applied, and “😀 Monday” at revision 3. Tests cover preserving the retry key on a lost reply and reselecting after a revision change. A single comment draft stays in memory while using Knowledge. A concurrent edit can still land after the last read and before posting. Apply independently verifies the saved text.

On Apple Silicon, a clean source archive at `37faf5f97` built the release workspace with cached Rust dependencies, no installed JavaScript packages and only Cargo and system tools on PATH. The generator wrote 26 pages. PostgreSQL 18.6 built from pinned source. The relocated app opened twice on one host and stopped. The [archive rehearsal](../../tools/app-mac/archives.sh) repeated that check with the extracted ZIP and read-only DMG. These checks used disposable profiles and ad hoc signatures. They do not cover an upgrade or a download through Gatekeeper.

### Remaining platform and contract checks

1. **Device control.** Host and runner exchange ownership requests. The native client reads back lost replies and supports folder links. Check the real Mac picker, program availability and key movement across two machines.
2. **Shared accounts.** Browser sign-in, Keychain storage and HTTPS workspace routing are implemented. Rehearse expired login, revocation and colliding IDs with installed accounts. Keep the public site and system sign-in. Revisit browser workspace access if a concrete install-free use case emerges.
3. **Concurrent changes.** Message edits can race a fresh read. Participant edits replace membership. Inspect uncertain non-message creates after dropped replies where replay keys are unavailable.
4. **Document editing.** Prove rich editing, inline ranges, selection, IME, undo and Markdown fidelity. Verify proposed changes against real documents.
5. **Media.** Isolated previews and a separate trusted call window have WebKit coverage. Synthetic audio and scripted speech cases leave physical microphones, device switches, real dictation, transcription and two-machine reconnects to check.
6. **Mac distribution.** The development bundle includes the private host and speech helper. Build OS notifications, app links, app-specific menus and dark appearance. Check power behavior, accessibility, copied profile migration and signed updates on both architectures.

## Remaining milestones through cutover

| Stage | Work and evidence source | Required proof / release condition |
| --- | --- | --- |
| Local stack | [migration.md](migration.md) 1A–1D (`T-rvkxj9`, `T-a5nfws`, `T-g2twsj` landed at `13b84162d`; `T-nrsbse` local gate); [native README](../../applications/native/README.md), [native-local.ts](../../applications/desktop/src/native-local.ts) | Keep clean profile, isolated second launch, reopen/stop ownership and runner-free demo green; prove real Codex and Claude handoff separately (`1D`). |
| Daily workflows | All A–F rows and follow-on checks above | Cross-examine each bundle with real data, wrong/denied/empty responses and restart; preserve evidence per row. Hard rows remain explicit blockers to parity. |
| Early app package | [Native development bundle](../../tools/app-mac/README.md), [electron-builder.yml](../../applications/desktop/electron-builder.yml), [bundle.ts](../../applications/desktop/__scripts__/bundle.ts), [Cargo.toml](../../applications/native/Cargo.toml) | Launch without terminal/global Node; include host, runner, DB migrations/assets, plugins and speech helper; Quit vs Stop and crash recovery. |
| Installed profile map | [main.ts](../../applications/desktop/src/main.ts), [migrate.ts](../../applications/desktop/src/migrate.ts), [safe-credentials.ts](../../applications/desktop/src/safe-credentials.ts), [folder-entries.ts](../../applications/desktop/src/folder-entries.ts) | Copy installed `userData` and configured spaces; map each store to workspace/person, preserve ambiguous files; never import scratch profile. |
| Restore and account migration | [runtime.md](runtime.md), [sign-in.ts](../../applications/desktop/src/sign-in.ts) | Verified backup/restore before stopping old writer; same identity, drafts, pending reports, settings, folder links and plugin state; cancelled or different-account sign-in cannot unlock parked work. |
| Working week | [migration.md](migration.md) real-work milestone | Record every Electron return and close missing workflows; compare attention, typing, reviews and resource use on the same workload. |
| Electron → native update | [auto-update.ts](../../applications/desktop/src/auto-update.ts), [release.sh](../../applications/desktop/__scripts__/release.sh) | Signed successor on copy, or proven one-time signed installer handoff with retirement window. |
| Native → native update | No selected native updater contract yet | Two signed releases; interruption, invalid signature, relaunch and recovery. ZIP alone is insufficient. |
| Release/distribution | [release-guard.yml](../../.github/workflows/release-guard.yml), [hyperidle.rb](../../deploy/homebrew/Casks/hyperidle.rb), [releases.md](../../docs/deployment/releases.md) | Move manifest inputs, scripts/checksums and packaging together; notarized DMG/update on Apple Silicon and Intel, browser sign-in, links, microphone and prior-version upgrade. |
| Single writer cutover | [migration.md](migration.md) switch-once rules | Compare counts, relationships, permissions, contents and outstanding work. Stop new writer on failure; restore only before new writes, otherwise preserve/reconcile those writes. Delete replaced Electron callers/packaging/probes after retained browser entry points have explicit owners. |

## Review gate

Before any claim of full migration, every row needs either linked observed proof or an owned blocking task. Re-fetch `origin` to check `origin/rust..origin/main` drift, verify API contract snapshots against current code, replay the working week and update/restore rehearsals, then delete old paths in the same cutover. This ledger is validated by source inspection and local-link checks; it does not prove runtime product behavior.
