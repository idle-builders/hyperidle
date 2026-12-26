# Recheck of all `same` verdicts (`a-` through `j-*.md`)

Independent code-level verification of all 148 rows marked `same` across `a-design-system.md` through `j-desktop-deployment.md`.

**Summary:** 148 rows checked · **122 `yes`** · **24 `partly`** (10 `medium`, 14 `low`) · **2 `no`** (2 `high`).

| Row | Holds (yes/no/partly) | What differs, exactly | Old file:line | Rust file:line | Weight |
|---|---|---|---|---|---|
| A3 | yes | | `layers/core-ui/src/fonts/space-mono-700.woff2`, `layers/core-ui/src/fonts/archivo-black-latin-400-normal.woff2` | none | low |
| B30 | partly | macOS-only `WKWebView` separate `NSWindow` (`"App previews require macOS."` on other OSes) instead of cross-platform embedded iframe; also deletes `navigator.mediaDevices`/`getUserMedia`, locks `window.open`, blocks non-`#` link clicks, and requires user action for media playback (`WKAudiovisualMediaTypes::All`). | `layers/core-ui/src/app-frame.ts:13-73` | `crates/viewer/src/lib.rs:3-6`, `crates/viewer/src/mac.rs:51-116,384-451`, `applications/native/src/reader.rs:1329` | medium |
| C6 | partly | Old unconditionally jumps `scrollTop = scrollHeight` on every arrival; native uses `ScrollSpec::stick_bottom()` and skips auto-follow if the user has scrolled up (`!reader.following(tx)`). | `layers/core-ui/src/Thread.tsx:440-445` | `applications/native/src/reader.rs:1244,1274,1824` | low |
| C26 | partly | Self renders as `"You"` in both; system sender relies on server `authorName` fallback (`"HyperIdle"` only if `users.name` is empty/missing rather than client-side `SYSTEM_ACTOR_ID` map), and missing/unknown sender names render as `"Unknown participant"` / `"Assistant"` / `"Unknown author"` instead of `""`. | `layers/core-ui/src/thread-page.ts:20-23`, `layers/core-ui/src/senders.ts:39-46` | `crates/server/src/reads.rs:6-20`, `applications/native/src/reader.rs:348-355` | low |
| C28 | yes | | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs`, `applications/native/src/messages.rs` | low |
| C29 | yes | | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs` | low |
| C30 | yes | | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | low |
| C31 | yes | | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | low |
| C38 | yes | | `layers/core-ui/src/Composer.tsx:146-182` | `applications/native/src/composer.rs:689-720` | low |
| C44 | partly | Native silently disables Send when text exceeds 16,384 UTF-16 code units (old keeps Send enabled so server returns `text_too_long`) and sends untrimmed draft text (old trims leading/trailing whitespace via `text.trim()` before `send_message`). | `layers/core-ui/src/Composer.tsx:114-117,199` | `applications/native/src/composer.rs:352-354,465-483`, `applications/native/src/send.rs:120` | low |
| C53 | yes | | `framework/domain-model/src/actions/thread.ts:648-664` | `crates/domain/src/access.rs:3-15`, `crates/server/src/visibility.rs:15-75`, `crates/server/src/send.rs:547-557` | low |
| C59 | partly | Same STUN, echo/noise/AGC, offer/answer, ICE queue, and peer teardown, but native huddle audio/WebRTC is macOS-only (`#[cfg(target_os = "macos")]`), caps queued ICE candidates at 128 per peer and drops empty `candidate.candidate`, drops >64 KB signal frames, and offers only to `members[..pos]`. | `layers/core-ui/src/huddle-call.ts:10-373` | `crates/audio/src/lib.rs:1`, `crates/audio/src/call.html:18-216`, `crates/connect/src/huddle.rs:44`, `applications/native/src/reader/huddle.rs:502-508` | medium |
| D3 | partly | For a parent task with subtasks (`parts.length > 0`) in `blocked` or `review` state with `need === null` and `paused === null`, old formats `state` as `"X of Y done"` (not in `NEED_WORDS`) so it ranks `2` (active), while native checks `matches!(t.state, Blocked \| Review)` directly and ranks it `1` (needing attention). | `layers/core-ui/src/sidebar-lists.ts:52-60,322-350` | `applications/native/src/work/order.rs:50-85` | low |
| D11 | yes |  | `layers/core-ui/src/Sidebar.tsx:585-596` | `applications/native/src/sidebar.rs` (`read_open_page`) | medium |
| E22 | yes | | `layers/core-api/document/src/document-actions.ts:224-247,628-631` | `crates/server/src/document_edit.rs:142-147`, `crates/server/src/user_edit.rs:287-323` | low |
| E24 | partly | Server `422 stale` check and message match, and both clients send `version`, but native client copy differs (`"Version conflict. Your draft is here. Compare it with the latest revision before saving."` + compare UI vs old `"Someone else saved this document while you were writing. Your text is still here: copy it, then reload to see theirs."`). | `layers/core-ui/src/Think.tsx:562-595`, `layers/core-api/document/src/document-actions.ts:550-560,837-848` | `applications/native/src/documents.rs:6-7,212-218`, `crates/server/src/document_edit.rs:9-13,134-136` | low |
| E27 | yes | | `layers/core-api/document/src/document-actions.ts:390-407,810-865` | `crates/server/src/document_edit.rs:76-94,264` | low |
| E28 | partly | Server `status_from_archived` rule and Markdown UI reopen match, but native only renders `sharing::view` (which has the `"Publish"` button) when `doc.format == Format::Markdown`; archived HTML documents have no `"Publish"` button in native UI (old header shows `"Publish"` for all non-active docs, including HTML). | `framework/domain-model/src/actions/document.ts:579-589`, `layers/core-ui/src/Think.tsx:723-726,987-991` | `crates/server/src/document_rules.rs:172-184`, `applications/native/src/knowledge.rs:905-907`, `applications/native/src/sharing.rs:344-347` | medium |
| E42 | yes | | `framework/domain-model/src/actions/document.ts:207-629`, `layers/core-api/document/src/document-actions.ts`, `document-store.ts`, `session-documents.ts` | `crates/server/src/documents.rs`, `document_edit.rs`, `document_input.rs`, `document_rows.rs`, `document_rules.rs`, `document_tree.rs` | low |
| E45 | partly | Same as B30: identical CSP, double-nested `sandbox="allow-scripts"`, and WebRTC deletion on macOS, but macOS-only separate `NSWindow` (`"App previews require macOS."` on other OSes) plus extra JS/media restrictions (`mediaDevices`/`getUserMedia`, `window.open`, non-`#` link blocking, user-action-only media). | `layers/core-ui/src/app-frame.ts:14-73` | `crates/viewer/src/lib.rs:3-6`, `crates/viewer/src/mac.rs:52-125,384-451`, `applications/native/src/knowledge.rs:956` | medium |
| E48 | yes | | `framework/domain-model/src/app-page.ts:1-32` | `crates/server/src/app_page.rs:1-106` | low |
| E49 | partly | Markdown has no image upload or inline image rendering in both; HTML `data:` images/media/fonts work on macOS, but HTML app previews are macOS-only in native (`"App previews require macOS."`). | `layers/core-ui/src/DocEditor.tsx:87-93`, `layers/core-ui/src/app-frame.ts:22-24` | `applications/native/src/knowledge.rs:914,956`, `crates/viewer/src/mac.rs:52` | low |
| E52 | yes | | `layers/core-api/document/src/document-actions.ts`, `layers/core-ui/src/Think.tsx` | `crates/server/src/document_edit.rs`, `applications/native/src/knowledge.rs` | low |
| F4 | yes | | `layers/core-ui/src/people-page.ts:40,69-70`, `layers/core-api/user/src/user-actions.ts:270-273` | `applications/native/src/people.rs:73-75,205-207`, `crates/server/src/directory.rs:42-43` | low |
| F19 | yes | | `layers/core-api/user/src/user-actions.ts:200-385` | `crates/server/src/profile.rs:1-64`, `crates/server/src/directory.rs:1-160`, `crates/server/src/actions.rs:621-757` | low |
| F31 | yes | | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/user-actions.ts:400-680` | `crates/server/src/user_rules.rs:1-250`, `crates/server/src/user_teams.rs:1-160`, `crates/server/src/user_edit.rs:36-80`, `crates/server/src/actions.rs:880-899` | low |
| F34 | yes |  | `layers/core-ui/src/Sidebar.tsx:424,585-596` | `applications/native/src/sidebar.rs` (`read_open_page`) | medium |
| F36 | no | Old `/api/join` requires `email_verified === true`, matches returning users by lowercase `email`, overwrites a single `users.keyHash`, falls back to `email` as name, and has **no** `/api/auth/sign-out` or `/api/auth/backchannel-logout` routes (`routes/auth.ts` only has `/ws-token`). Native matches by `(oidc_issuer, oidc_subject)` (`sub`) without requiring `email`/`email_verified`, falls back to `preferred_username` -> `"Member"`, stores multi-device sessions in `device_sessions`, and adds `/api/auth/sign-out` and `/api/auth/backchannel-logout`. | `layers/core-api/src/routes/join.ts:85-135`, `layers/core-api/src/routes/auth.ts:1-20` | `crates/server/src/join.rs:251-565`, `crates/server/src/lib.rs:277` | high |
| F37 | yes | | `layers/core-api/user/src/user-actions.ts:620-660` | `crates/server/src/user_rules.rs:111-120`, `crates/server/src/user_edit.rs:64-78` | low |
| F38 | yes | | `layers/core-ui/src/` (no invite UI) | `applications/native/src/onboarding.rs`, `crates/server/src/join.rs` | low |
| F39 | yes | | `layers/agent-orchestration/connections/` (unwired in `core-ui`, `user-actions.ts`, `runner/src/index.ts`) | none | low |
| F40 | yes | | `layers/core-api/session/src/session-actions.ts:116-123` (no usage UI) | `crates/server/src/report.rs:80-100`, `crates/server/src/effects.rs:46-75` (no usage UI) | low |
| F43 | yes | | `layers/core-ui/src/Plugins.tsx:265-334`, `layers/core-api/settings/src/platform-actions.ts:600-660` | `applications/native/src/plugins.rs:1270-1330`, `crates/server/src/plugin_files.rs:146-225`, `crates/server/src/actions.rs:1395-1425` | low |
| F44 | partly | Server reinstall/preserve-detached/retire-stale/restore/enable/disable/remove semantics match, but UI button copy differs (`"Disable"`/`"Enable"`/`"Restore <label>"` + `"Undo remove <name>"` in native vs `"Switch off"`/`"Switch on"`/`"Put the plugin's version back"` in old `Plugins.tsx`). | `layers/core-ui/src/Plugins.tsx:167-235`, `layers/core-api/settings/src/platform-actions.ts:621-900` | `applications/native/src/plugins.rs:1120-1180`, `crates/server/src/plugin_edit.rs:1-449` | low |
| F45 | yes | | `layers/core-api/settings/src/platform-actions.ts:470-486`, `applications/runner/src/index.ts:455-505` | `crates/server/src/plugins.rs:108-115`, `crates/runner/src/lib.rs:365-430` | low |
| F46 | yes | | `layers/core-ui/src/Plugins.tsx:1-334` | `applications/native/src/plugins.rs` | low |
| F49 | partly | Same as B30/E45: macOS-only separate `NSWindow` (`WKWebView`) instead of cross-platform embedded iframe, plus extra JS/media restrictions (`mediaDevices`/`getUserMedia`, `window.open`, non-`#` link clicks, user-action-only media). | `layers/core-ui/src/app-frame.ts:1-73` | `crates/viewer/src/lib.rs:3-6`, `crates/viewer/src/mac.rs:51-125,384-451` | medium |
| F50 | partly | Server `app_page` title/description extraction and preview masking match, but client `data:` validation is stricter in native: `inline_page.rs` requires `text/html` (UTF-8/ASCII charset) for `preview` and 11 explicit `image/*` MIME types + valid percent-escapes/base64/non-empty bytes for `image`, whereas old `isInlinePage` accepts any `^data:` URL. | `layers/core-ui/src/app-frame.ts:9`, `framework/domain-model/src/app-page.ts:1-32` | `applications/native/src/inline_page.rs:19-82`, `crates/server/src/app_page.rs:1-180` | low |
| F60 | yes | | `layers/core-api/user/src/workflow-clock.ts:1-74`, `workflow-fire.ts:1-302`, `workflow-actions.ts:1-406` | `crates/server/src/clock.rs:1-160`, `event_rules.rs:1-111`, `step_rules.rs:1-150`, `workflows.rs:1-101`, `workflow_edit.rs:1-290` | low |
| G1 | yes | | `layers/core-api/src/actions/actions-router.ts:21-55` | `crates/server/src/lib.rs:240-346`, `crates/server/src/actions.rs:1079-1084` | low |
| G2 | yes | | `layers/core-api/src/middleware/auth.ts:56-75` | `crates/server/src/lib.rs:413-445` | low |
| G3 | yes | | `layers/core-api/src/actions/actions-router.ts:29-42` | `crates/server/src/actions.rs:266-281,621-628` | low |
| G4 | yes | | `layers/core-api/src/middleware/auth.ts:72-74`, `framework/domain-model/src/http.ts:43-65` | `crates/server/src/actions.rs:1129-1143`, `crates/server/src/send.rs:473-478` | low |
| G5 | yes | | `layers/core-api/src/app.ts:154-161`, `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs:267,348,371-373,447-451` | low |
| G6 | partly | Protected `/api/*` unknown paths/methods return `404 { error: "Not found", code: "NOT_FOUND" }`, but `.fallback(not_found)` / `.method_not_allowed_fallback(not_found)` are attached only to `protected` (`lib.rs:344-351`), so wrong HTTP methods on `/api/health`, `/api/ws`, or `/api/join` return Axum's empty-body `405` (old returns `404 NOT_FOUND` JSON for all unmatched `/api/*` requests). | `layers/core-api/src/compose-api-application.ts:40-45` | `crates/server/src/lib.rs:344-351,391-396` | low |
| G12 | yes | | `framework/domain-model/src/http.ts:62-76`, `node_modules/zod/v4/core/checks.js:265-285` | `crates/server/src/actions.rs:25-30`, `crates/server/src/input.rs:1-100` | low |
| G13 | yes | | `framework/domain-model/src/actions/task.ts:11-23` | `crates/domain/src/transitions.rs:28-40` | low |
| G14 | yes | | `framework/domain-model/src/actions/task-need.ts:1-40` | `crates/domain/src/needs.rs:22-39` | low |
| G15 | yes | | `framework/domain-model/src/actions/task.ts:27-39` | `crates/domain/src/dependencies.rs:29-45` | low |
| G16 | yes | | `framework/domain-model/src/actions/task.ts:269-385` | `crates/server/src/task_rules.rs:1-125` | low |
| G19 | yes | | `layers/core-api/task/src/task-actions.ts:690-780,1010-1045` | `crates/server/src/task_input.rs:110-185`, `crates/server/src/task_edit.rs:380-470` | low |
| G20 | yes | | `layers/core-api/task/src/task-actions.ts:1050-1060` | `crates/server/src/task_edit.rs:434-437,472` | low |
| G21 | yes | | `layers/core-api/task/src/task-actions.ts:710-875` | `crates/server/src/task_edit.rs:90-140,565-610` | low |
| G22 | yes | | `layers/core-api/task/src/task-actions.ts:950-995`, `layers/core-api/src/actions/compose.ts:146-175` | `crates/server/src/program_run.rs:1-85`, `crates/server/src/task_edit.rs:610-650` | low |
| G23 | yes | | `layers/core-api/task/src/task-actions.ts:875-925,996-1003` | `crates/server/src/task_edit.rs:140-156,380-405,675-690` | low |
| G24 | yes | | `layers/core-api/task/src/task-dispatch.ts:1-31`, `layers/core-api/src/actions/compose.ts:135-144`, `layers/core-api/user/src/runnable-agent.ts:18-20` | `crates/server/src/task_edit.rs:160-190,655-705` | low |
| G25 | yes | | `layers/core-api/task/src/task-actions.ts:545-595,1070-1105` | `crates/server/src/task_edit.rs:245-315` | low |
| G27 | yes | | `layers/core-api/task/src/task-actions.ts:545-645` | `crates/server/src/task_edit.rs:320-378` | low |
| G31 | yes | | `layers/core-api/task/src/task-actions.ts:433-475`, `layers/core-api/src/actions/compose.ts:286-294` | `crates/server/src/task_rows.rs:1-185`, `crates/server/src/task_search.rs:1-49` | low |
| G32 | partly | Native `open_task` adds an extra top-level `"activeRunOwner": true` field when the root task is owned by a non-retired run user, which old `open_task` never emits. | `layers/core-api/task/src/task-actions.ts:340-425` | `crates/server/src/task_view.rs:84-92` | low |
| G34 | yes | | `layers/core-api/task/src/task-actions.ts:740-760,1010-1030` | `crates/server/src/task_input.rs:65,121,150`, `crates/server/src/task_edit.rs:460-475` | low |
| G36 | yes | | `framework/domain-model/src/actions/thread.ts:648-664` | `crates/domain/src/access.rs:3-15`, `crates/server/src/send.rs:547-557`, `crates/server/src/adjust.rs:274-285` | low |
| G37 | yes | | `framework/domain-model/src/actions/thread-need.ts:1-40` | `crates/domain/src/needs.rs:41-58` | low |
| G38 | partly | Native `search_threads` adds an extra `"matchedMessageId"` field (message ID or `null`) on every returned thread row, which old `search_threads` (`ThreadListRowSchema`) does not emit. | `framework/domain-model/src/actions/thread.ts:249-256`, `layers/core-api/thread/src/thread-actions.ts:770-850` | `crates/server/src/conversations.rs:125-245` | low |
| G41 | yes | | `layers/core-api/thread/src/title-ladder.ts:1-174` | `crates/server/src/thread_titles.rs:1-168` | low |
| G42 | partly | Native `open_thread` adds a `"version"` field (MD5 hex or `null` when redacted) to every message and supports an optional `X-HyperIdle-Thread-View: metadata` header to omit `messages`, neither present in old `open_thread`. | `framework/domain-model/src/actions/thread.ts:212-222`, `layers/core-api/thread/src/thread-actions.ts:219-243,645-670` | `crates/server/src/conversations.rs:390-420`, `crates/server/src/actions.rs:1089-1093` | low |
| G44 | yes | | `layers/core-api/thread/src/thread-actions.ts:900-1015`, `layers/core-api/src/actions/compose.ts:118-133` | `crates/server/src/send_target.rs:1-140`, `crates/server/src/send.rs:24-59` | low |
| G45 | yes | | `framework/domain-model/src/actions/thread.ts:360-535` | `crates/server/src/send_rules.rs:1-250`, `crates/server/src/send_input.rs` | low |
| G48 | yes | | `framework/domain-model/src/mention.ts`, `layers/core-api/thread/src/mention-resolver.ts` | `crates/server/src/mentions.rs:1-275`, `crates/server/src/program_run.rs:88-120` | low |
| G50 | yes | | `framework/domain-model/src/app-page.ts:1-32`, `framework/domain-model/src/actions/thread.ts:305-320` | `crates/server/src/app_page.rs:1-125`, `crates/server/src/send_rules.rs:73-88`, `crates/server/src/send.rs:680-710` | low |
| G51 | yes | | `layers/core-api/thread/src/thread-actions.ts:1415-1465` | `crates/server/src/send.rs:160-210` | low |
| G52 | no | Breaking API change on existing threads: old `adjust_thread` updates membership via full-replacement `members: string[]` and has no `addMembers`, `removeMembers`, or `message.proposal`. Native **refuses** `members` on an existing thread with `422 adjust_members_on_existing`, replacing it with `addMembers`/`removeMembers`, and adds `message.proposal`. | `framework/domain-model/src/actions/thread.ts:346-356`, `layers/core-api/task/src/task-actions.ts:906-915` | `crates/server/src/adjust.rs:17-50,79-88,312-328` | high |
| G55 | yes | | `framework/domain-model/src/review.ts`, `layers/core-api/thread/src/thread-actions.ts:1370-1495` | `crates/server/src/review_fields.rs:1-190`, `crates/server/src/send_rules.rs:250-360`, `crates/server/src/send.rs:103-160` | low |
| G58 | yes | | `framework/domain-model/src/actions/thread.ts:500-535`, `layers/core-api/thread/src/thread-actions.ts:1510-1620` | `crates/server/src/send_rules.rs:140-210`, `crates/server/src/send.rs:650-740` | low |
| G59 | yes | | `layers/core-api/thread/src/thread-actions.ts:675-690,1575-1600` | `crates/server/src/conversations.rs:275-370`, `crates/server/src/send.rs:660-725` | low |
| G61 | partly | Overwriting an open review with a `plain` message still moves the task to `in_progress` and clears `review_message_id`, but native requires an explicit `version` on overwrites and refuses calls without it with `422 overwrite_needs_version`, whereas old `send_message` accepts `{ threadId, messageId, text }` without `version`. | `framework/domain-model/src/actions/thread.ts:302-322`, `layers/core-api/thread/src/thread-actions.ts:1718-1742` | `crates/server/src/send.rs:410-465,640-646,792-810` | medium |
| G62 | yes | | `layers/core-api/thread/src/huddle-operations.ts:1-44`, `layers/core-api/thread/src/thread-service.ts:240-290` | `crates/server/src/adjust_message.rs:60-135`, `crates/server/src/send.rs:680-715`, `crates/server/src/live/huddles.rs:55-115`, `crates/server/src/main.rs:172-175` | low |
| G63 | yes | | `layers/core-api/src/routes/ws.ts:112-128`, `layers/core-api/thread/src/huddle-operations.ts:39-44` | `crates/server/src/live.rs:265-299`, `crates/server/src/live/huddles.rs:42-52` | low |
| G64 | yes | | `layers/core-api/session/src/session-actions.ts:75-135`, `layers/core-api/session/src/session-service.ts:60-125` | `crates/server/src/report.rs:1-103` | low |
| G65 | yes | | `layers/core-api/session/src/session-actions.ts:95-125` | `crates/server/src/effects.rs:1-85`, `crates/server/src/report.rs:80-100` | low |
| G67 | yes | | `layers/core-api/session/src/session-actions.ts:150-175`, `layers/core-api/session/src/session-service.ts:127-149` | `crates/server/src/sessions.rs:1-108` | low |
| G68 | yes | | `layers/core-api/session/src/session-actions.ts:177-220` | `crates/server/src/stop.rs:1-60` | low |
| G69 | yes | | `layers/core-api/changes/src/changes-repository.ts` | `crates/server/src/changes.rs:20-62` | low |
| G70 | yes | | `layers/core-api/user/src/inbox-tell.ts:1-60` | `crates/server/src/live.rs:68-70`, `crates/server/src/changes.rs:130-132` | low |
| G73 | yes | | `layers/core-api/user/src/user-actions.ts`, `layers/core-api/user/src/inbox-tell.ts` | `crates/server/src/user_links.rs:175-186`, `crates/server/src/user_edit.rs:475-476`, `crates/server/src/live.rs:108-127` | low |
| G74 | yes | | `layers/core-api/src/routes/auth.ts:1-20`, `layers/core-api/src/routes/ws.ts:35-82` | `crates/server/src/tokens.rs:1-75`, `crates/server/src/live.rs:135-235` | low |
| G75 | yes | | `layers/core-api/src/ws-subscribe-authorizer.ts:1-100`, `layers/core-api/src/routes/ws.ts:95-107` | `crates/server/src/visibility.rs:76-105`, `crates/server/src/live.rs:305-322` | low |
| G76 | yes | | `layers/core-api/thread/src/thread-actions.ts:395-465` | `crates/server/src/live.rs:76-95` | low |
| G77 | yes | | `layers/core-api/task/src/task-live-updates.ts` | `crates/server/src/changes.rs:63-134` | low |
| G78 | yes | | `layers/core-api/session/src/session-actions.ts:132-146` | `crates/server/src/sessions.rs:110-141` | low |
| G80 | yes | | `layers/core-api/src/routes/ws.ts:73-77,149-151` | `crates/server/src/live.rs:425-455` | low |
| G85 | yes | | `layers/core-api/src/ws-connection-hub.ts:95-120` | `crates/server/src/live.rs:360-375` | low |
| G86 | yes | | `layers/core-api/user/src/workflow-clock.ts:1-74` | `crates/server/src/clock.rs:1-160`, `crates/server/src/main.rs:186` | low |
| H1 | yes | | `framework/domain-model/src/actions/document.ts:75-125` | `crates/server/src/document_input.rs:1-90` | low |
| H2 | yes | | `layers/core-api/document/src/document-store.ts:395-455` | `crates/server/src/document_rows.rs:45-135` | low |
| H3 | yes | | `layers/core-api/document/src/document-store.ts:360-370` | `crates/server/src/document_rows.rs:1-3` | low |
| H4 | yes | | `layers/core-api/document/src/document-store.ts:455-470` | `crates/server/src/document_rows.rs:75-85` | low |
| H5 | yes | | `layers/core-api/document/src/document-actions.ts:104-110` | `crates/server/src/document_rows.rs:19-34` | low |
| H7 | yes | | `framework/domain-model/src/actions/document.ts:130-150`, `layers/core-api/document/src/document-actions.ts:465-510` | `crates/server/src/documents.rs:41-88` | low |
| H8 | yes | | `framework/domain-model/src/actions/document.ts:152-198` | `crates/server/src/document_input.rs:125-178` | low |
| H9 | yes | | `framework/domain-model/src/actions/document.ts:450-600`, `layers/core-api/document/src/document-actions.ts:515-875` | `crates/server/src/document_edit.rs:1-284`, `crates/server/src/document_rules.rs:1-200`, `crates/server/src/document_tree.rs:1-145` | low |
| H10 | yes | | `layers/core-api/document/src/document-actions.ts:414-425` | `crates/server/src/document_edit.rs:153-180` | low |
| H11 | yes | | `layers/core-api/document/src/document-actions.ts:360-385` | `crates/server/src/changes.rs:125-128`, `crates/server/src/live.rs:97-107` | low |
| H12 | yes | | `layers/core-api/document/src/session-documents.ts:220-360` | `crates/server/src/documents.rs:130-175` | low |
| H13 | yes | | `layers/core-api/document/src/session-documents.ts:20-185,365-373` | `crates/server/src/documents.rs:90-175` | low |
| H14 | yes | | `layers/core-api/user/src/user-actions.ts:160-280` | `crates/server/src/directory.rs:1-160`, `crates/server/src/actions.rs:728-757` | low |
| H16 | yes | | `layers/core-api/user/src/user-actions.ts:390-680` | `crates/server/src/user_rules.rs:1-160`, `crates/server/src/user_teams.rs:1-160`, `crates/server/src/user_edit.rs:36-80`, `crates/server/src/actions.rs:880-899` | low |
| H17 | yes | | `layers/core-api/user/src/user-actions.ts:480-520`, `layers/core-api/user/src/team-lookup.ts` | `crates/server/src/user_teams.rs:160-280`, `crates/server/src/user_edit.rs:450-470` | low |
| H22 | yes | | `layers/core-api/user/src/follow-fire.ts:1-250`, `layers/core-api/user/src/inbox-tell.ts:1-60` | `crates/server/src/notices.rs:1-82`, `crates/server/src/concerned.rs:1-70`, `crates/server/src/live.rs:68-71` | low |
| H23 | yes | | `layers/core-api/user/src/inbox-tell.ts`, `layers/core-api/user/src/user-actions.ts` | `crates/server/src/user_links.rs:175-186`, `crates/server/src/user_edit.rs:475-476`, `crates/server/src/live.rs:108-127` | low |
| H24 | yes | | `layers/core-api/user/src/follows-store.ts` | `crates/server/src/inbox_rows.rs:28-55` | low |
| H25 | yes | | `layers/core-api/user/src/workflow-actions.ts:140-210` | `crates/server/src/workflows.rs:1-101` | low |
| H26 | yes | | `layers/core-api/user/src/workflow-actions.ts:70-406` | `crates/server/src/step_rules.rs:1-110`, `crates/server/src/workflow_edit.rs:1-290` | low |
| H28 | yes | | `layers/core-api/user/src/cron.ts:1-131` | `crates/server/src/cron.rs:1-150` | low |
| H31 | yes | | `layers/core-api/settings/src/platform-actions.ts:470-550` | `crates/server/src/plugins.rs:1-200` | low |
| H32 | yes | | `layers/core-api/settings/src/plugin-manifest.ts` | `crates/server/src/plugin_manifest.rs:1-200` | low |
| H35 | yes | | `layers/core-api/settings/src/platform-actions.ts:600-630` | `crates/server/src/actions.rs:1395-1425` | low |
| H41 | partly | Native `GET /api/search` omits `parentTaskId: null` when querying tasks, returning child subtasks in `work` instead of root tasks only (old passes `parentTaskId: null`), and adds `"matchedMessageId"` to each conversation hit (absent in old). | `layers/core-api/src/routes/search.ts:126-132,183-187` | `crates/server/src/find.rs:64-65,189` | medium |
| H42 | yes | | `layers/core-api/src/routes/excerpt.ts:1-28` | `crates/server/src/excerpt.rs:1-75` | low |
| H43 | yes | | `framework/domain-model/src/app-page.ts:1-32` | `crates/server/src/app_page.rs:1-106` | low |
| H44 | yes | | `framework/domain-model/src/app-page.ts:1-32`, `layers/core-api/thread/src/thread-actions.ts` | `crates/server/src/app_page.rs:108-180`, `crates/server/src/preview.rs:1-190` | low |
| H51 | yes | | `layers/core-api/src/routes/auth.ts:1-20` | `crates/server/src/live.rs:135-148`, `crates/server/src/tokens.rs:1-75` | low |
| H52 | yes | | `layers/core-api/src/app.ts:154-161`, `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs:267,348,371-373,447-451` | low |
| H55 | yes | | `layers/core-api/src/ws-subscribe-authorizer.ts:1-100`, `layers/core-api/src/ws-connection-hub.ts:95-120` | `crates/server/src/live.rs:305-375`, `crates/server/src/visibility.rs:1-105` | low |
| H61 | yes | | `tools/setup/src/factory-bootstrap-runner.ts` | `crates/server/src/main.rs:152` | low |
| I1 | yes | | `layers/agent-execution/harness-registry/src/adapter-pool.ts`, `codex-app-server-adapter.ts` | `crates/runner/src/worker.rs:329-336` | low |
| I6 | yes | | `layers/agent-execution/harness-registry/src/codex-app-server-adapter.ts` | `crates/runner/src/lib.rs:328-353,404-410,468-471` | low |
| I19 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:753-768` | `crates/runner/src/context.rs:208,334-340,556-558` | low |
| I24 | partly | YAML frontmatter stripping, `{{product}}` substitution (preserving unknown `{{...}}`), and 4000-token persona budget match, but native adds a 12,000-char ceiling clip on truncated personas (`clip_text(&truncated, 12_000)`), which old `truncatePersona` does not apply. | `layers/agent-orchestration/run-orchestration/src/context.ts:154-205` | `crates/runner/src/context_text.rs:115-232` | low |
| I25 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:878` | `crates/runner/src/context.rs:565-567` | low |
| I27 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:590-645` | `crates/runner/src/context.rs:150-245` | low |
| I36 | yes | | `layers/agent-orchestration/src/runner/action-tools.ts:1-51` | `crates/runner/src/actions.rs:120-219` | low |
| I38 | yes | | `framework/harness-protocol/src/harness/return-actions.ts:1-120` | `crates/runner/src/returns.rs:16-87` | low |
| I48 | yes | | `layers/agent-orchestration/src/runner/inbox-work.ts` | `crates/runner/src/inbox.rs:395-417`, `crates/runner/src/sessions.rs`, `crates/runner/src/worker.rs` | low |
| I49 | yes | | `layers/agent-orchestration/src/runner/inbox-work.ts` | `crates/runner/src/inbox.rs:236-270`, `crates/runner/src/inbox/relay.rs` | low |
| I65 | yes | | `layers/core-api/session/src/session-service.ts:60-125` | `crates/server/src/sessions.rs:1-15`, `crates/runner/src/transcript.rs` | low |
| I68 | yes | | `applications/runner/src/deliver-pending-reports.ts:1-45` | `crates/runner/src/delivery.rs:1-165`, `crates/runner/src/report_queue.rs` | low |
| I70 | yes | | `applications/runner/src/crash-handlers.ts:1-29` | `crates/runner/src/main.rs:1-65` | low |
| J15 | yes | | `applications/desktop/src/main.ts` | `applications/native/src/main.rs` | low |
| J16 | yes | | `applications/desktop/electron-builder.yml` | `tools/app-mac/Info.plist` | low |
| J24 | partly | Loopback `127.0.0.1:52817/callback`, PKCE S256, `prompt=select_account`, 5 min timeout, stale state 400, non-`/callback` 404, and browser text match, but native requests `scope=openid profile` (dropping `email` from old's `scope=openid email profile`) and drops the provider's `error_description` / `error` detail on callback failure. | `applications/desktop/src/sign-in.ts:35-100` | `crates/connect/src/lib.rs:155-208` | medium |
| J28 | partly | Encrypted macOS Keychain storage and fail-closed behavior match on macOS, but native unconditionally returns `Unsupported` on non-macOS (`#[cfg(not(target_os = "macos"))]`), whereas old Electron `safeStorage` also works on Windows/Linux keyrings. | `applications/desktop/src/safe-credentials.ts:1-45` | `crates/profile/src/lib.rs:28-69` | low |
| J33 | yes | | `applications/desktop/electron-builder.yml` | `tools/app-mac/Info.plist` | low |
| J34 | yes | | `applications/desktop/native/speech/main.swift:1-294` | `applications/native/speech/main.swift:1-294` | low |
| J42 | yes | | `tools/setup/src/factory-bootstrap-runner.ts` | `crates/server/src/main.rs:152` | low |
| J49 | yes | | `layers/core-api/src/app.ts:154-161` | `crates/server/src/lib.rs:348,371-373` | low |
| J50 | yes | | `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs:267,447-451` | low |
| J56 | yes | | `applications/website/src/pages/index.astro`, `applications/website/src/lib/docs-nav.ts:1-74`, `applications/website/src/components/*.astro` | `applications/website/src/home.html:1-140`, `applications/website/src/page.html:1-55`, `applications/website/src/nav.rs:1-64`, `applications/website/src/main.rs:345-355` | low |
