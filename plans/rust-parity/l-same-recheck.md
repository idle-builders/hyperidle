# Recheck of all `same` verdicts (`a-` through `j-*.md`)

Independent code-level verification of all 148 rows marked `same` across `a-design-system.md` through `j-desktop-deployment.md`.

**Summary:** 148 rows checked · **139 `yes`** · **8 `partly`** (3 `medium`, 5 `low`) · **1 `no`** (1 `high`). The `partly` and `no` rows are Apple silicon only, shared sign-in, C26, F50 and H25.

| Row | Holds (yes/no/partly) | What differs, exactly | Old file:line | Rust file:line | Weight |
|---|---|---|---|---|---|
| A3 | yes | | `layers/core-ui/src/fonts/space-mono-700.woff2`, `layers/core-ui/src/fonts/archivo-black-latin-400-normal.woff2` | none | low |
| B30 | partly | macOS-only `WKWebView` separate `NSWindow` (`"App previews require macOS."` on other OSes) instead of cross-platform embedded iframe; also deletes `navigator.mediaDevices`/`getUserMedia`, locks `window.open`, blocks non-`#` link clicks, and requires user action for media playback (`WKAudiovisualMediaTypes::All`). Stays: the native app is for Apple silicon Macs only (owner). | `layers/core-ui/src/app-frame.ts:13-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs`, `applications/native/src/reader.rs` | medium |
| C6 | yes | Jumps to the newest whenever more arrives, as old. | `layers/core-ui/src/Thread.tsx:440-445` | `applications/native/src/reader.rs` (`follow_newest`) | low |
| C26 | partly | Self renders as `"You"` in both; system sender relies on server `authorName` fallback (`"HyperIdle"` only if `users.name` is empty/missing rather than client-side `SYSTEM_ACTOR_ID` map), and missing/unknown sender names render as `"Unknown participant"` / `"Assistant"` / `"Unknown author"` instead of `""`. | `layers/core-ui/src/thread-page.ts:20-23`, `layers/core-ui/src/senders.ts:39-46` | `crates/server/src/reads.rs`, `applications/native/src/reader.rs` | low |
| C28 | yes | | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs` | low |
| C29 | yes | | `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Msg.tsx` | `applications/native/src/reader.rs` | low |
| C30 | yes | | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | low |
| C31 | yes | | `layers/core-ui/src/Composer.tsx` | `applications/native/src/composer.rs` | low |
| C38 | yes | | `layers/core-ui/src/Composer.tsx:146-182` | `applications/native/src/composer.rs` | low |
| C44 | yes | Send stays on for long text; the text is trimmed as old. | `layers/core-ui/src/Composer.tsx:114-117,199` | `applications/native/src/composer.rs` | low |
| C53 | yes | | `framework/domain-model/src/actions/thread.ts:648-664` | `crates/domain/src/access.rs`, `crates/server/src/visibility.rs`, `crates/server/src/send.rs` | low |
| C59 | yes | Checked again: same servers, microphone settings, offers to everyone already in, candidate queueing and peer teardown. The WebKit check sends 300 early candidates and a synthetic offer over 64 KB. | `layers/core-ui/src/huddle-call.ts:10-373` | `crates/audio/src/lib.rs`, `crates/audio/src/call.html`, `crates/audio/src/probe.rs` (`verify_waiting_candidates`), `applications/native/src/huddle.rs` (`begin`) | medium |
| D3 | yes | Ranked by the same words as old. | `layers/core-ui/src/sidebar-lists.ts` | `applications/native/src/sidebar_lists.rs` | low |
| D11 | yes |  | `layers/core-ui/src/Sidebar.tsx:585-596` | `applications/native/src/sidebar.rs` (`read_open_page`) | medium |
| E22 | yes | | `layers/core-api/document/src/document-actions.ts:224-247,628-631` | `crates/server/src/document_edit.rs`, `crates/server/src/user_edit.rs` | low |
| E24 | yes | Same words. | `layers/core-ui/src/Think.tsx:562-595`, `layers/core-api/document/src/document-actions.ts:550-560,837-848` | `applications/native/src/knowledge.rs`, `crates/server/src/document_edit.rs` | low |
| E27 | yes | | `layers/core-api/document/src/document-actions.ts:390-407,810-865` | `crates/server/src/document_edit.rs` | low |
| E28 | yes | `Publish` shows on every draft, HTML too. | `framework/domain-model/src/actions/document.ts:579-589`, `layers/core-ui/src/Think.tsx:723-726,987-991` | `applications/native/src/knowledge.rs` | medium |
| E42 | yes | | `framework/domain-model/src/actions/document.ts:207-629`, `layers/core-api/document/src/document-actions.ts`, `document-store.ts`, `session-documents.ts` | `crates/server/src/documents.rs`, `document_edit.rs`, `document_input.rs`, `document_rows.rs`, `document_rules.rs`, `document_tree.rs` | low |
| E45 | partly | Same as B30: identical CSP, double-nested `sandbox="allow-scripts"`, and WebRTC deletion on macOS, but macOS-only separate `NSWindow` (`"App previews require macOS."` on other OSes) plus extra JS/media restrictions (`mediaDevices`/`getUserMedia`, `window.open`, non-`#` link blocking, user-action-only media). Stays: the native app is for Apple silicon Macs only (owner). | `layers/core-ui/src/app-frame.ts:14-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs`, `applications/native/src/knowledge.rs` | medium |
| E48 | yes | | `framework/domain-model/src/app-page.ts:1-32` | `crates/domain/src/app_page.rs` | low |
| E49 | partly | Markdown has no image upload or inline image rendering in both; HTML `data:` images/media/fonts work on macOS, but HTML app previews are macOS-only in native (`"App previews require macOS."`). Stays: the native app is for Apple silicon Macs only (owner). | `layers/core-ui/src/DocEditor.tsx:87-93`, `layers/core-ui/src/app-frame.ts:22-24` | `applications/native/src/knowledge.rs`, `crates/viewer/src/mac.rs` | low |
| E52 | yes | | `layers/core-api/document/src/document-actions.ts`, `layers/core-ui/src/Think.tsx` | `crates/server/src/document_edit.rs`, `applications/native/src/knowledge.rs` | low |
| F4 | yes | | `layers/core-ui/src/people-page.ts:40,69-70`, `layers/core-api/user/src/user-actions.ts:270-273` | `applications/native/src/people.rs`, `crates/server/src/directory.rs` | low |
| F19 | yes | | `layers/core-api/user/src/user-actions.ts:200-385` | `crates/server/src/profile.rs`, `crates/server/src/directory.rs`, `crates/server/src/actions.rs` | low |
| F31 | yes | | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/user-actions.ts:400-680` | `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs`, `crates/server/src/user_edit.rs`, `crates/server/src/actions.rs` | low |
| F34 | yes |  | `layers/core-ui/src/Sidebar.tsx:424,585-596` | `applications/native/src/sidebar.rs` (`read_open_page`) | medium |
| F36 | no | Old `/api/join` requires `email_verified === true`, matches returning users by lowercase `email`, overwrites a single `users.keyHash`, falls back to `email` as name, and has **no** `/api/auth/sign-out` or `/api/auth/backchannel-logout` routes (`routes/auth.ts` only has `/ws-token`). Native matches by `(oidc_issuer, oidc_subject)` (`sub`) without requiring `email`/`email_verified`, falls back to `preferred_username` -> `"Member"`, stores multi-device sessions in `device_sessions`, and adds `/api/auth/sign-out` and `/api/auth/backchannel-logout`. Stays: shared sign-in as built (owner). | `layers/core-api/src/routes/join.ts:85-135`, `layers/core-api/src/routes/auth.ts:1-20` | `crates/server/src/join.rs`, `crates/server/src/lib.rs` | high |
| F37 | yes | | `layers/core-api/user/src/user-actions.ts:620-660` | `crates/server/src/user_rules.rs`, `crates/server/src/user_edit.rs` | low |
| F38 | yes | | `layers/core-ui/src/` (no invite UI) | `applications/native/src/onboarding.rs`, `crates/server/src/join.rs` | low |
| F39 | yes | | `layers/agent-orchestration/connections/` (unwired in `core-ui`, `user-actions.ts`, `runner/src/index.ts`) | none | low |
| F40 | yes | | `layers/core-api/session/src/session-actions.ts:116-123` (no usage UI) | `crates/server/src/report.rs`, `crates/server/src/effects.rs` (no usage UI) | low |
| F43 | yes | | `layers/core-ui/src/Plugins.tsx:265-334`, `layers/core-api/settings/src/platform-actions.ts:600-660` | `applications/native/src/plugins.rs`, `crates/server/src/plugin_files.rs`, `crates/server/src/actions.rs` | low |
| F44 | yes | Same words. | `layers/core-ui/src/Plugins.tsx:167-235`, `layers/core-api/settings/src/platform-actions.ts:621-900` | `applications/native/src/plugins.rs`, `crates/server/src/plugin_edit.rs` | low |
| F45 | yes | | `layers/core-api/settings/src/platform-actions.ts:470-486`, `applications/runner/src/index.ts:455-505` | `crates/server/src/plugins.rs`, `crates/runner/src/lib.rs` | low |
| F46 | yes | | `layers/core-ui/src/Plugins.tsx:1-334` | `applications/native/src/plugins.rs` | low |
| F49 | partly | Same as B30/E45: macOS-only separate `NSWindow` (`WKWebView`) instead of cross-platform embedded iframe, plus extra JS/media restrictions (`mediaDevices`/`getUserMedia`, `window.open`, non-`#` link clicks, user-action-only media). Stays: the native app is for Apple silicon Macs only (owner). | `layers/core-ui/src/app-frame.ts:1-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs` | medium |
| F50 | partly | Server `app_page` title/description extraction and preview masking match, but client `data:` validation is stricter in native: `inline_page.rs` requires `text/html` (UTF-8/ASCII charset) for `preview` and 11 explicit `image/*` MIME types + valid percent-escapes/base64/non-empty bytes for `image`, whereas old `isInlinePage` accepts any `^data:` URL. | `layers/core-ui/src/app-frame.ts:9`, `framework/domain-model/src/app-page.ts:1-32` | `applications/native/src/inline_page.rs`, `crates/domain/src/app_page.rs` | low |
| F60 | yes | | `layers/core-api/user/src/workflow-clock.ts:1-74`, `workflow-fire.ts:1-302`, `workflow-actions.ts:1-406` | `crates/server/src/clock.rs`, `event_rules.rs`, `step_rules.rs`, `workflows.rs`, `workflow_edit.rs` | low |
| G1 | yes | | `layers/core-api/src/actions/actions-router.ts:21-55` | `crates/server/src/lib.rs`, `crates/server/src/actions.rs` | low |
| G2 | yes | | `layers/core-api/src/middleware/auth.ts:56-75` | `crates/server/src/lib.rs` | low |
| G3 | yes | | `layers/core-api/src/actions/actions-router.ts:29-42` | `crates/server/src/actions.rs` | low |
| G4 | yes | | `layers/core-api/src/middleware/auth.ts:72-74`, `framework/domain-model/src/http.ts:43-65` | `crates/server/src/actions.rs`, `crates/server/src/send.rs` | low |
| G5 | yes | | `layers/core-api/src/app.ts:154-161`, `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs` | low |
| G6 | yes | A wrong method answers `404 NOT_FOUND` as old. | `layers/core-api/src/compose-api-application.ts:40-45` | `crates/server/src/lib.rs` | low |
| G12 | yes | | `framework/domain-model/src/http.ts:62-76`, `node_modules/zod/v4/core/checks.js:265-285` | `crates/server/src/actions.rs`, `crates/server/src/input.rs` | low |
| G13 | yes | | `framework/domain-model/src/actions/task.ts:11-23` | `crates/domain/src/transitions.rs` | low |
| G14 | yes | | `framework/domain-model/src/actions/task-need.ts:1-40` | `crates/domain/src/needs.rs` | low |
| G15 | yes | | `framework/domain-model/src/actions/task.ts:27-39` | `crates/domain/src/dependencies.rs` | low |
| G16 | yes | | `framework/domain-model/src/actions/task.ts:269-385` | `crates/server/src/task_rules.rs` | low |
| G19 | yes | | `layers/core-api/task/src/task-actions.ts:690-780,1010-1045` | `crates/server/src/task_input.rs`, `crates/server/src/task_edit.rs` | low |
| G20 | yes | | `layers/core-api/task/src/task-actions.ts:1050-1060` | `crates/server/src/task_edit.rs` | low |
| G21 | yes | | `layers/core-api/task/src/task-actions.ts:710-875` | `crates/server/src/task_edit.rs` | low |
| G22 | yes | | `layers/core-api/task/src/task-actions.ts:950-995`, `layers/core-api/src/actions/compose.ts:146-175` | `crates/server/src/program_run.rs`, `crates/server/src/task_edit.rs` | low |
| G23 | yes | | `layers/core-api/task/src/task-actions.ts:875-925,996-1003` | `crates/server/src/task_edit.rs` | low |
| G24 | yes | | `layers/core-api/task/src/task-dispatch.ts:1-31`, `layers/core-api/src/actions/compose.ts:135-144`, `layers/core-api/user/src/runnable-agent.ts:18-20` | `crates/server/src/task_edit.rs` | low |
| G25 | yes | | `layers/core-api/task/src/task-actions.ts:545-595,1070-1105` | `crates/server/src/task_edit.rs` | low |
| G27 | yes | | `layers/core-api/task/src/task-actions.ts:545-645` | `crates/server/src/task_edit.rs` | low |
| G31 | yes | | `layers/core-api/task/src/task-actions.ts:433-475`, `layers/core-api/src/actions/compose.ts:286-294` | `crates/server/src/task_rows.rs`, `crates/server/src/task_search.rs` | low |
| G32 | yes | No extra field. | `layers/core-api/task/src/task-actions.ts:340-425` | `crates/server/src/task_view.rs` | low |
| G34 | yes | | `layers/core-api/task/src/task-actions.ts:740-760,1010-1030` | `crates/server/src/task_input.rs`, `crates/server/src/task_edit.rs` | low |
| G36 | yes | | `framework/domain-model/src/actions/thread.ts:648-664` | `crates/domain/src/access.rs`, `crates/server/src/send.rs`, `crates/server/src/adjust.rs` | low |
| G37 | yes | | `framework/domain-model/src/actions/thread-need.ts:1-40` | `crates/domain/src/needs.rs` | low |
| G38 | yes | No extra field. | `framework/domain-model/src/actions/thread.ts:249-256`, `layers/core-api/thread/src/thread-actions.ts:770-850` | `crates/server/src/conversations.rs` | low |
| G41 | yes | | `layers/core-api/thread/src/title-ladder.ts:1-174` | `crates/server/src/thread_titles.rs` | low |
| G42 | yes | Neither the `version` field nor the `X-HyperIdle-Thread-View` header exists any more. | `framework/domain-model/src/actions/thread.ts:212-222`, `layers/core-api/thread/src/thread-actions.ts:219-243,645-670` | `crates/server/src/conversations.rs`, `crates/server/src/actions.rs` | low |
| G44 | yes | | `layers/core-api/thread/src/thread-actions.ts:900-1015`, `layers/core-api/src/actions/compose.ts:118-133` | `crates/server/src/send_target.rs`, `crates/server/src/send.rs` | low |
| G45 | yes | | `framework/domain-model/src/actions/thread.ts:360-535` | `crates/server/src/send_rules.rs`, `crates/server/src/send_input.rs` | low |
| G48 | yes | | `framework/domain-model/src/mention.ts`, `layers/core-api/thread/src/mention-resolver.ts` | `crates/server/src/mentions.rs`, `crates/server/src/program_run.rs` | low |
| G50 | yes | | `framework/domain-model/src/app-page.ts:1-32`, `framework/domain-model/src/actions/thread.ts:305-320` | `crates/domain/src/app_page.rs`, `crates/server/src/send_rules.rs`, `crates/server/src/send.rs` | low |
| G51 | yes | | `layers/core-api/thread/src/thread-actions.ts:1415-1465` | `crates/server/src/send.rs` | low |
| G52 | yes | `members` replaces the list, as old. | `framework/domain-model/src/actions/thread.ts:346-356`, `layers/core-api/task/src/task-actions.ts:906-915` | `crates/server/src/adjust.rs` | high |
| G55 | yes | | `framework/domain-model/src/review.ts`, `layers/core-api/thread/src/thread-actions.ts:1370-1495` | `crates/server/src/review_fields.rs`, `crates/server/src/send_rules.rs`, `crates/server/src/send.rs` | low |
| G58 | yes | | `framework/domain-model/src/actions/thread.ts:500-535`, `layers/core-api/thread/src/thread-actions.ts:1510-1620` | `crates/server/src/send_rules.rs`, `crates/server/src/send.rs` | low |
| G59 | yes | | `layers/core-api/thread/src/thread-actions.ts:675-690,1575-1600` | `crates/server/src/conversations.rs`, `crates/server/src/send.rs` | low |
| G61 | yes | An overwrite without `version` is accepted, as old. | `framework/domain-model/src/actions/thread.ts:302-322`, `layers/core-api/thread/src/thread-actions.ts:1718-1742` | `crates/server/src/send.rs` | medium |
| G62 | yes | | `layers/core-api/thread/src/huddle-operations.ts:1-44`, `layers/core-api/thread/src/thread-service.ts:240-290` | `crates/server/src/adjust_message.rs`, `crates/server/src/send.rs`, `crates/server/src/live/huddles.rs`, `crates/server/src/main.rs` | low |
| G63 | yes | | `layers/core-api/src/routes/ws.ts:112-128`, `layers/core-api/thread/src/huddle-operations.ts:39-44` | `crates/server/src/live.rs`, `crates/server/src/live/huddles.rs` | low |
| G64 | yes | | `layers/core-api/session/src/session-actions.ts:75-135`, `layers/core-api/session/src/session-service.ts:60-125` | `crates/server/src/report.rs` | low |
| G65 | yes | | `layers/core-api/session/src/session-actions.ts:95-125` | `crates/server/src/effects.rs`, `crates/server/src/report.rs` | low |
| G67 | yes | | `layers/core-api/session/src/session-actions.ts:150-175`, `layers/core-api/session/src/session-service.ts:127-149` | `crates/server/src/sessions.rs` | low |
| G68 | yes | | `layers/core-api/session/src/session-actions.ts:177-220` | `crates/server/src/stop.rs` | low |
| G69 | yes | | `layers/core-api/changes/src/changes-repository.ts` | `crates/server/src/changes.rs` | low |
| G70 | yes | | `layers/core-api/user/src/inbox-tell.ts:1-60` | `crates/server/src/live.rs`, `crates/server/src/changes.rs` | low |
| G73 | yes | | `layers/core-api/user/src/user-actions.ts`, `layers/core-api/user/src/inbox-tell.ts` | `crates/server/src/user_links.rs`, `crates/server/src/user_edit.rs`, `crates/server/src/live.rs` | low |
| G74 | yes | | `layers/core-api/src/routes/auth.ts:1-20`, `layers/core-api/src/routes/ws.ts:35-82` | `crates/server/src/tokens.rs`, `crates/server/src/live.rs` | low |
| G75 | yes | | `layers/core-api/src/ws-subscribe-authorizer.ts:1-100`, `layers/core-api/src/routes/ws.ts:95-107` | `crates/server/src/visibility.rs`, `crates/server/src/live.rs` | low |
| G76 | yes | | `layers/core-api/thread/src/thread-actions.ts:395-465` | `crates/server/src/live.rs` | low |
| G77 | yes | | `layers/core-api/task/src/task-live-updates.ts` | `crates/server/src/changes.rs` | low |
| G78 | yes | | `layers/core-api/session/src/session-actions.ts:132-146` | `crates/server/src/sessions.rs` | low |
| G80 | yes | | `layers/core-api/src/routes/ws.ts:73-77,149-151` | `crates/server/src/live.rs` | low |
| G85 | yes | | `layers/core-api/src/ws-connection-hub.ts:95-120` | `crates/server/src/live.rs` | low |
| G86 | yes | | `layers/core-api/user/src/workflow-clock.ts:1-74` | `crates/server/src/clock.rs`, `crates/server/src/main.rs` | low |
| H1 | yes | | `framework/domain-model/src/actions/document.ts:75-125` | `crates/server/src/document_input.rs` | low |
| H2 | yes | | `layers/core-api/document/src/document-store.ts:395-455` | `crates/server/src/document_rows.rs` | low |
| H3 | yes | | `layers/core-api/document/src/document-store.ts:360-370` | `crates/server/src/document_rows.rs` | low |
| H4 | yes | | `layers/core-api/document/src/document-store.ts:455-470` | `crates/server/src/document_rows.rs` | low |
| H5 | yes | | `layers/core-api/document/src/document-actions.ts:104-110` | `crates/server/src/document_rows.rs` | low |
| H7 | yes | | `framework/domain-model/src/actions/document.ts:130-150`, `layers/core-api/document/src/document-actions.ts:465-510` | `crates/server/src/documents.rs` | low |
| H8 | yes | | `framework/domain-model/src/actions/document.ts:152-198` | `crates/server/src/document_input.rs` | low |
| H9 | yes | | `framework/domain-model/src/actions/document.ts:450-600`, `layers/core-api/document/src/document-actions.ts:515-875` | `crates/server/src/document_edit.rs`, `crates/server/src/document_rules.rs`, `crates/server/src/document_tree.rs` | low |
| H10 | yes | | `layers/core-api/document/src/document-actions.ts:414-425` | `crates/server/src/document_edit.rs` | low |
| H11 | yes | | `layers/core-api/document/src/document-actions.ts:360-385` | `crates/server/src/changes.rs`, `crates/server/src/live.rs` | low |
| H12 | yes | | `layers/core-api/document/src/session-documents.ts:220-360` | `crates/server/src/documents.rs` | low |
| H13 | yes | | `layers/core-api/document/src/session-documents.ts:20-185,365-373` | `crates/server/src/documents.rs` | low |
| H14 | yes | | `layers/core-api/user/src/user-actions.ts:160-280` | `crates/server/src/directory.rs`, `crates/server/src/actions.rs` | low |
| H16 | yes | | `layers/core-api/user/src/user-actions.ts:390-680` | `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs`, `crates/server/src/user_edit.rs`, `crates/server/src/actions.rs` | low |
| H17 | yes | | `layers/core-api/user/src/user-actions.ts:480-520`, `layers/core-api/user/src/team-lookup.ts` | `crates/server/src/user_teams.rs`, `crates/server/src/user_edit.rs` | low |
| H22 | yes | | `layers/core-api/user/src/follow-fire.ts:1-250`, `layers/core-api/user/src/inbox-tell.ts:1-60` | `crates/server/src/notices.rs`, `crates/server/src/concerned.rs`, `crates/server/src/live.rs` | low |
| H23 | yes | | `layers/core-api/user/src/inbox-tell.ts`, `layers/core-api/user/src/user-actions.ts` | `crates/server/src/user_links.rs`, `crates/server/src/user_edit.rs`, `crates/server/src/live.rs` | low |
| H24 | yes | | `layers/core-api/user/src/follows-store.ts` | `crates/server/src/inbox_rows.rs` | low |
| H25 | partly | A team filter can change the old store’s order (H25). | `layers/core-api/user/src/workflow-actions.ts:140-210` | `crates/server/src/workflows.rs` | low |
| H26 | yes | | `layers/core-api/user/src/workflow-actions.ts:70-406` | `crates/server/src/step_rules.rs`, `crates/server/src/workflow_edit.rs` | low |
| H28 | yes | | `layers/core-api/user/src/cron.ts:1-131` | `crates/server/src/cron.rs` | low |
| H31 | yes | | `layers/core-api/settings/src/platform-actions.ts:470-550` | `crates/server/src/plugins.rs` | low |
| H32 | yes | | `layers/core-api/settings/src/plugin-manifest.ts` | `crates/server/src/plugin_manifest.rs` | low |
| H35 | yes | | `layers/core-api/settings/src/platform-actions.ts:600-630` | `crates/server/src/actions.rs` | low |
| H41 | yes | Both answer subtasks: the old text search ignores `parentTaskId`. | `layers/core-api/src/routes/search.ts:126-132,183-187` | `crates/server/src/find.rs` | medium |
| H42 | yes | | `layers/core-api/src/routes/excerpt.ts:1-28` | `crates/server/src/excerpt.rs` | low |
| H43 | yes | | `framework/domain-model/src/app-page.ts:1-32` | `crates/domain/src/app_page.rs` | low |
| H44 | yes | | `framework/domain-model/src/app-page.ts:1-32`, `layers/core-api/thread/src/thread-actions.ts` | `crates/domain/src/app_page.rs` | low |
| H51 | yes | | `layers/core-api/src/routes/auth.ts:1-20` | `crates/server/src/live.rs`, `crates/server/src/tokens.rs` | low |
| H52 | yes | | `layers/core-api/src/app.ts:154-161`, `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs` | low |
| H55 | yes | | `layers/core-api/src/ws-subscribe-authorizer.ts:1-100`, `layers/core-api/src/ws-connection-hub.ts:95-120` | `crates/server/src/live.rs`, `crates/server/src/visibility.rs` | low |
| H61 | yes | | `tools/setup/src/factory-bootstrap-runner.ts` | `crates/server/src/main.rs` | low |
| I1 | yes | | `layers/agent-execution/harness-registry/src/adapter-pool.ts`, `codex-app-server-adapter.ts` | `crates/runner/src/worker.rs` | low |
| I6 | yes | | `layers/agent-execution/harness-registry/src/codex-app-server-adapter.ts` | `crates/runner/src/lib.rs` | low |
| I19 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:753-768` | `crates/runner/src/context.rs` | low |
| I24 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:154-205` | `crates/runner/src/context_text.rs` | low |
| I25 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:878` | `crates/runner/src/context.rs` | low |
| I27 | yes | | `layers/agent-orchestration/run-orchestration/src/context.ts:590-645` | `crates/runner/src/context.rs` | low |
| I36 | yes | | `layers/agent-orchestration/src/runner/action-tools.ts:1-51` | `crates/runner/src/actions.rs` | low |
| I38 | yes | | `framework/harness-protocol/src/harness/return-actions.ts:1-120` | `crates/runner/src/returns.rs` | low |
| I48 | yes | | `layers/agent-orchestration/src/runner/inbox-work.ts` | `crates/runner/src/inbox.rs`, `crates/runner/src/sessions.rs`, `crates/runner/src/worker.rs` | low |
| I49 | yes | | `layers/agent-orchestration/src/runner/inbox-work.ts` | `crates/runner/src/inbox.rs`, `crates/runner/src/inbox/relay.rs` | low |
| I65 | yes | | `layers/core-api/session/src/session-service.ts:60-125` | `crates/server/src/sessions.rs`, `crates/runner/src/context_text.rs` | low |
| I68 | yes | | `applications/runner/src/deliver-pending-reports.ts:1-45` | `crates/runner/src/delivery.rs`, `crates/runner/src/report_queue.rs` | low |
| I70 | yes | | `applications/runner/src/crash-handlers.ts:1-29` | `crates/runner/src/main.rs` | low |
| J15 | yes | | `applications/desktop/src/main.ts` | `applications/native/src/main.rs` | low |
| J16 | yes | | `applications/desktop/electron-builder.yml` | `tools/app-mac/Info.plist` | low |
| J24 | yes | Checked again: the provider’s `error_description` / `Sign-in denied: <code>` is shown (tested). Native asks for `openid profile` without `email`: the agreed shared sign-in exception (J25) | `applications/desktop/src/sign-in.ts:35-100` | `crates/connect/src/lib.rs` | medium |
| J28 | partly | Encrypted macOS Keychain storage and fail-closed behavior match on macOS, but native unconditionally returns `Unsupported` on non-macOS (`#[cfg(not(target_os = "macos"))]`), whereas old Electron `safeStorage` also works on Windows/Linux keyrings. Stays: the native app is for Apple silicon Macs only (owner). | `applications/desktop/src/safe-credentials.ts:1-45` | `crates/profile/src/lib.rs` | low |
| J33 | yes | | `applications/desktop/electron-builder.yml` | `tools/app-mac/Info.plist` | low |
| J34 | yes | | `applications/desktop/native/speech/main.swift:1-294` | `applications/native/speech/main.swift:1-294` | low |
| J42 | yes | | `tools/setup/src/factory-bootstrap-runner.ts` | `crates/server/src/main.rs` | low |
| J49 | yes | | `layers/core-api/src/app.ts:154-161` | `crates/server/src/lib.rs` | low |
| J50 | yes | | `layers/core-api/src/routes/health.ts:17-25` | `crates/server/src/lib.rs` | low |
| J56 | yes | | `applications/website/src/pages/index.astro`, `applications/website/src/lib/docs-nav.ts:1-74`, `applications/website/src/components/*.astro` | `applications/website/src/home.html:1-140`, `applications/website/src/page.html:1-55`, `applications/website/src/nav.rs`, `applications/website/src/main.rs` | low |
