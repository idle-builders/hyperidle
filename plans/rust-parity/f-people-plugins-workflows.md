# F — People, teams, plugins, apps, workflows and your page

## Summary

- Your page, Looks, "This app", "Report a problem" and the Team page are as the old app's.
- HTML apps made in conversations or attached to tasks cannot be opened from those threads or tasks ("Metadata only"); those that do open run beside the page, on macOS only.
- A team's workflows, the examples and the workflow's page are as the old app's. A step is opened, added, removed and run in the step editor (10.9).
- Loop display no longer strips UUIDs from `doneWhen.how`.

---

## Results

### Teams

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F1 | Dedicated Team screen (`/teams/:name`) with the Team chip and Work header link `"The team ›"` | `layers/core-ui/src/People.tsx:166-399`, `layers/core-ui/src/Sidebar.tsx:909-917` | `applications/native/src/people/team.rs`, `applications/native/src/sidebar/work.rs` | same | — | high |
| F2 | Team member grouping: each person (you last) with their owned agents, then `"Also here · works for the whole team"` for unowned team agents | `layers/core-ui/src/People.tsx:249-292`, `layers/core-ui/src/people-page.ts:62-84` | `applications/native/src/people/team.rs` | same | — | medium |
| F3 | Live reviews and questions waiting for each person, and each agent’s work, wait for answers, idle or paused state | `layers/core-ui/src/People.tsx:130-163`, `layers/core-ui/src/people-page.ts:375-425` | `applications/native/src/people/team.rs` | same | — | medium |
| F4 | Hide retired users, `role === "system"`, and `run === true` rows from team/people list | `layers/core-ui/src/people-page.ts:69-70` | `applications/native/src/people/team.rs`, `crates/server/src/directory.rs` | same | `people/words.rs` `crew_of` hides retired people and runs the same way (T-b4nwnn). | low |
| F5 | “Runs its agents” names the default runner when known. Members choose from team humans using the system picker. Saves with `edit_user { id, defaultRunnerFor }`. | `layers/core-ui/src/People.tsx:314-354`, `layers/core-ui/src/people-page.ts:509-516` | `applications/native/src/people/team.rs` | same | — | low |
| F6 | `"Add someone to <team>"` button creates an agent in that team | `layers/core-ui/src/People.tsx:218-235` | `applications/native/src/people/team.rs`, `applications/native/src/people/dialogs.rs` | same | The button opens the Add someone dialog set to this team; the new agent's page opens. | low |
| F7 | Team screen embeds that team's Workflows list (including `"or start from an example"`) and team Plugins box (`"Plugins · N installed"`) | `layers/core-ui/src/People.tsx:294-312`, `layers/core-ui/src/Workflows.tsx:129-145` | `applications/native/src/people/team.rs`, `applications/native/src/workflows.rs` | same | The team's own Workflows list, with `Add a workflow` and the examples (10.8). | medium |
| F8 | Start a hosted team conversation from a team entry | `layers/core-ui/src/People.tsx:223-233` | `applications/native/src/people/team.rs` | same | — | low |

### Your page, appearance and this app

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F9 | Unified `"You"` page (`/people/me`) from sidebar footer `"You · N waiting for you"`, combining Waiting for you, Started by you, Edit profile, Notifications + follow counts, About you, This app, and Looks | `layers/core-ui/src/Sidebar.tsx:1174-1186`, `layers/core-ui/src/People.tsx:862-1126` | `applications/native/src/people/page.rs`, `applications/native/src/people/words.rs` | same | One page as the old one. `Plugins` and `Workflows` stay as two buttons at the foot of the box until 10.7 and 10.8; the interim request list is gone | high |
| F10 | Appearance / Looks setting (`"Light"`, `"Dark"`, `"Like this computer"`) saved in `localStorage` (`hyperidle.looks`), setting `data-mode`, and reacting to system `prefers-color-scheme` | `layers/core-ui/src/looks.ts:1-65`, `layers/core-ui/src/People.tsx:1139-1155` | `applications/native/src/design/mod.rs`, `applications/native/src/people/page.rs` | same | Each workspace keeps its own choice. The starting splash follows the computer. | high |
| F11 | `"This app"` section showing workspace mode (`"Lives on this computer"` vs `"Lives on a shared server"`), app version (`Version <version>`), and `"Report a problem"` link with prefilled GitHub issue URL (`title` and `body` with version and OS) | `layers/core-ui/src/People.tsx:515-549`, `layers/core-ui/src/people-page.ts:520-533` | `applications/native/src/people/page.rs`, `applications/native/src/people/words.rs` | same | — | medium |
| F12 | Human profile editing (`name`, `discipline`, `bio`) via `"Edit profile"` / `"Save"` | `layers/core-ui/src/Setup.tsx:419-489`, `layers/core-ui/src/People.tsx:1010-1030` | `applications/native/src/people/dialogs.rs` | same | `Edit` opens the dialog: name, what you do, discipline (with the ones in use offered) and the About document. | high |
| F13 | `"About you"` / `"About <name>"` showing bio, discipline, email, and teams | `layers/core-ui/src/People.tsx:1087-1104` | `applications/native/src/people/page.rs` | same | Old page shows no email (checked in `UserPage`); native matches. | low |
| F14 | `"How it works"` / `"What you do"` identity document section on your own or another person's page, with `"Start it"` / `"Edit"` when missing | `layers/core-ui/src/People.tsx:793-815`, `layers/core-ui/src/People.tsx:1045-1070` | `applications/native/src/people/page.rs` | same | Old page has no "How it works" section; its "Instructions, skills and memory" / "About" rows, hint and write buttons are all there. | low |

### A person's page

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F15 | `"Waiting for <first>"` section listing open questions and reviews waiting on that person, clickable to the thread/task | `layers/core-ui/src/People.tsx:748-770`, `layers/core-ui/src/people-page.ts:340-374` | `applications/native/src/people/page.rs` | same | — | high |
| F16 | `"Started by <first>"` section listing clickable unfinished root tasks started by the person or in threads they initiated (`askedIn`), showing owner and `"N of M done"` progress | `layers/core-ui/src/People.tsx:772-791`, `layers/core-ui/src/people-page.ts:380-405` | `applications/native/src/people/page.rs` | same | — | high |
| F17 | `"Open conversation"` with a person reuses an existing 2-person direct thread and displays `"You last talked <age>"` | `layers/core-ui/src/People.tsx:956-975` | `applications/native/src/people/page.rs` | same | — | high |
| F18 | Person page shows their owned agents (`"<first>'s agents"`) with live stand and click-through | `layers/core-ui/src/People.tsx:980-1002` | `applications/native/src/people/page.rs` | same | Old `UserPage` has no "<first>'s agents" section; nothing to build. | medium |
| F19 | Server profile visibility (`get_user` / `search_users`): excludes private fields (`apiKey`, secrets) for other users; returns own/team visibility rules | `layers/core-api/user/src/actions.ts`, `framework/domain-model/src/actions/user.ts` | `crates/server/src/profile.rs`, `crates/server/src/directory.rs` | same | | low |

### An agent's page, runner, folders and model

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F20 | Linked agent folders are mounted into every agent session working directory (git repos as `agent/<space>/<workingFolder>` worktrees; plain folders as symlinks; clean worktrees removed on task done/killed) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1051`, `applications/runner/src/index.ts:494`, `docs/objects/folders.md` | `crates/runner/src/mounts.rs`, `crates/runner/src/worker.rs`, `crates/runner/src/worker/cleanup.rs` | same | Branch deletion is narrower: see I59. Linking the folders: the `Folders` part of the agent page and of a run page (F21, F23). | low |
| F21 | Program run pages (`Claude for Pat`, `Codex for Pat`, `u.run === true`) open a run page showing `"Runs appear on tasks and in conversations."` and allow linking/unlinking folders | `layers/core-ui/src/People.tsx:523-534`, `docs/objects/folders.md` | `applications/native/src/people/page.rs`, `crates/runner/src/worker.rs` (folder calls), `crates/runner/src/spaces.rs` | same | — | high |
| F22 | Agent `modelId` / `modelProvider` / `modelOptions` applied when runner launches the harness (`--model {{model}}`) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1136` | `crates/runner/src/lib.rs:530-532`, `crates/runner/src/lib.rs:171-197`, `crates/runner/src/lib.rs:911-913` | same | See I8, I9 | high |
| F23 | Folder linking controls on the agent page, for your own agents: linked folders by name only, `"No folders linked yet."`, `"Add a folder"` with the folder question, `"Remove"`, and the raw refusal code under the list (no git or missing marks in the old screen) | `layers/core-ui/src/People.tsx:460-520`, `layers/core-ui/src/folder-section.test.tsx` | `applications/native/src/people/page.rs`, `applications/native/src/people/device.rs`, `crates/runner/src/worker.rs` | same | The old app read and changed the folders itself; native asks the runner, so with no runner the list stays empty and adding says `"Could not link folder."`. | medium |
| F24 | Agent live state label (`"Working"`, `"Idle"`, `"Paused"`) and stand line (running session task/duration, next scheduled run `"Next run …"`) | `layers/core-ui/src/agent-state-label.ts:1-16`, `layers/core-ui/src/people-page.ts:406-440`, `layers/core-ui/src/People.tsx:705-745` | `applications/native/src/people/page.rs` | same | — | high |
| F25 | Agent `"On now"` clickable list (needs-first order) + collapsible `"N more, done today"` | `layers/core-ui/src/People.tsx:748-791`, `layers/core-ui/src/people-page.ts:310-339` | `applications/native/src/people/page.rs` | same | — | high |
| F26 | Agent provenance & facts: `"Agent · works for <owner>"` / `"Agent · works for the whole team"`, unassigned nudge, `"Came with the plugin <name>"` clickable link, `"Skill · <title>"`, `"Memory · N notes"` | `layers/core-ui/src/People.tsx:715-740,816-860`, `layers/core-ui/src/people-page.ts:468-480` | `applications/native/src/people/page.rs` | same | — | medium |
| F27 | Direct `"Pause"` / `"Let it work"` button on the agent page header | `layers/core-ui/src/People.tsx:725-735` | `applications/native/src/people/page.rs` | same | `Pause` / `Let it work` on the agent's page. | medium |
| F28 | `"Move here"` on an agent page (with `"<name> now lives on another computer."` once moved away), `viewerMayTake` check, the problem line, and a fresh read on window focus | `layers/core-ui/src/People.tsx:580-665`, `layers/core-ui/src/people-page.ts:442-466` | `applications/native/src/people/page.rs`, `applications/native/src/people/device.rs` | same | — | medium |
| F29 | Agent edit form: name, discipline (with autocomplete), bio, program (`claude`/`codex`), owner (`"Just for me"` vs `"Whole team"`), instructions doc | `layers/core-ui/src/Setup.tsx:310-490`, `layers/core-ui/src/People.tsx:1140-1272` | `applications/native/src/people/dialogs.rs` | same | Same fields as the old dialog: name, what it does, discipline, Works for when adding, instructions when editing. The old dialog has no program or model field. | medium |
| F30 | Agent `"Starts working when"` section: always shows the 2 fixed built-in rows (`"Someone assigns it a task"`, `"Someone mentions it in a conversation"`) plus workflow triggers; `"Add one"` opens `StartDialog` (event or Day/Week/Month UTC schedule) and creates+opens the prompt document in edit mode | `layers/core-ui/src/People.tsx:860-955`, `layers/core-ui/src/people-page.ts:517-533` | `applications/native/src/people/page.rs`, `applications/native/src/people/dialogs.rs` | same | The page shows the two fixed rows and the reasons; `Add a time or an event` opens the start dialog and the made document opens for writing. | high |
| F31 | Agent permissions & safety boundaries: server enforces owner/team edit rights, single-team invariant for agents, non-empty name, atomic `edit_user` | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/actions.ts` | `crates/server/src/user_edit.rs`, `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs` | same | | low |

### Notifications and follows

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F32 | Sidebar notification bell with live unread badge, popover list, and footer link to notification settings (`/people/me?open=start`) | `layers/core-ui/src/Sidebar.tsx:1100-1172` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | Bell with live count, list over the page and footer link to the follow settings on your page | medium |
| F33 | Clicking a notification navigates to its source object (`thread`, `task`, `document`, `user`) | `layers/core-ui/src/Sidebar.tsx:1135-1155` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | All four kinds open, people included | medium |
| F34 | Auto-mark notification read when opening a thread, task, or document | `layers/core-ui/src/App.tsx`, `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Shift.tsx` | `applications/native/src/sidebar.rs` (`read_open_page`) | same | Threads, tasks, documents and people | low |
| F35 | Personal notification preference switches (`EVENT_CHOICES` / `PERSON_REASONS`: mentions, reviews, tasks I started done or stuck, changes to things I follow) plus per-object follow list & counts | `layers/core-ui/src/People.tsx:831-850,1090-1121`, `layers/core-ui/src/people-page.ts:135-165` | `applications/native/src/people/page.rs`, `applications/native/src/people/dialogs.rs` | same | — | low |

### Invitations, access, API keys, connected services, usage and cost

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F36 | OIDC shared-workspace join (`/api/join`), first-human founder promotion, sign-out (`/api/auth/sign-out`), and provider backchannel logout (`/api/auth/backchannel-logout`) | `layers/core-api/auth/`, `docs/objects/user.md` | `crates/server/src/join.rs`, `crates/server/src/tokens.rs` | differs | Agreed exception, stays as built: account id instead of email, a key for each device, and sign-out with provider logout | low |
| F37 | User API key rotation via server action `edit_user({ id, key: "new" })` (no manual API-key UI screen in either app) | `framework/domain-model/src/actions/user.ts`, `layers/core-ui/src/` (no UI) | `crates/server/src/user_edit.rs`, `applications/native/src/` (no UI) | same | | low |
| F38 | Invitations UI (no invitation-link management screen in old `core-ui`; joining a shared workspace is via workspace URL + OIDC sign-in) | `layers/core-ui/src/` (no invite UI), `docs/guides/user/running-your-team.md` | `applications/native/src/onboarding.rs`, `crates/server/src/join.rs` | same | | low |
| F39 | Connected services (`service_connections` / OAuth): documented in `docs/architecture/connections.md`, but not wired in old `domain-model/src/actions/user.ts`, `core-ui`, or `applications/runner/src/index.ts` | `docs/architecture/connections.md` (unwired in running old app at `33b22b39c`) | none | same | Neither the running old app at `33b22b39c` nor the native app exposes UI, API actions, or runner wiring for connected services. | low |
| F40 | Usage and cost accounting on sessions/tasks (token counts & cost recorded on server; no usage/cost UI screen in old `core-ui`) | `layers/core-api/`, `layers/core-ui/src/` (no usage UI) | `crates/server/src/report.rs`, `crates/runner/src/returns.rs`, `applications/native/src/` (no usage UI) | same | | low |

### Plugins

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F41 | Plugins of a team: listed in the team page's box with humanized names (`"Team habits"`), what each added or `not installed`; each opens its page. The old app has no `/plugins` list screen | `layers/core-ui/src/Plugins.tsx:1-165`, `layers/core-ui/src/plugin-page.ts:1-110` | `applications/native/src/people/team.rs`, `applications/native/src/plugins.rs`, `applications/native/src/plugins/writes.rs`, `applications/native/src/plugins/words.rs` | same | The interim catalog is gone. | medium |
| F42 | Per-plugin detail page (`/plugins/:id?team=<Team>`) with grouped sections (Agents with `what` & `comes` clickable to `/people/:id`, Skills, Reasons to start, Services), `"Installed <date> by <name>"`, `"Changed by the team"` (`detachedBy` + `agoWords`), `"Put the plugin's version back"`, `"Switch off"`/`"Switch on"`, and `"Remove"` → team page with `"Undo"` banner | `layers/core-ui/src/Plugins.tsx:166-334`, `layers/core-ui/src/plugin-page.ts:111-233` | `applications/native/src/plugins.rs`, `applications/native/src/plugins/writes.rs`, `applications/native/src/plugins/words.rs`, `applications/native/src/route.rs` | same | `Undo` lasts as long as the history entry, as the old app's. There is no page reload in the native app. | high |
| F43 | Install plugin from bundled catalog, local folder, zip archive, or git URL; shared servers allow bundled plugins only | `layers/core-ui/src/Plugins.tsx:70-120`, `docs/architecture/plugins.md` | `applications/native/src/plugins/writes.rs`, `applications/native/src/people/dialogs.rs`, `crates/server/src/plugin_edit.rs`, `crates/server/src/plugin_files.rs` | same | | low |
| F44 | Reinstall / update plugin preserves team-detached edits and retires stale untouched items; restore puts plugin's version back (`restore_plugin_item`); disable/enable/remove lifecycle | `layers/core-ui/src/Plugins.tsx:220-295`, `docs/architecture/plugins.md` | `crates/server/src/plugin_edit.rs`, `applications/native/src/plugins/writes.rs` | same | | low |
| F45 | Plugin `mcp.json` service metadata listed in `search_plugins` (`mcp_server` contributions); neither old live runner (`applications/runner/src/index.ts:460-496`) nor native runner injects `mcp.json` into live sessions | `layers/core-api/plugin/`, `applications/runner/src/index.ts:460-496`, `docs/architecture/plugins.md` | `crates/server/src/plugins.rs`, `crates/runner/src/lib.rs` | same | Both servers parse and expose `mcp.json` services in `search_plugins`; live session injection is unwired in both runners. | low |
| F46 | Plugin settings (no per-plugin settings form in old `Plugins.tsx` beyond enable/disable, reinstall/update, restore detached item, and remove) | `layers/core-ui/src/Plugins.tsx:1-334` | `applications/native/src/plugins.rs` | same | | low |

### Apps

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F47 | HTML apps made in a conversation or attached to a task appear as `MadeCard` (`"Open beside →"`, `"Open as a page"`) and open in `AppPane` docked beside the thread or task | `layers/core-ui/src/Apps.tsx:58-194`, `layers/core-ui/__e2e__/app.spec.ts:15-55` | `applications/native/src/reader/cards.rs`, `applications/native/src/work/task_box.rs` | same | Conversations and attached task documents open in the side pane. | — |
| F48 | App rendering surface & cross-platform support: inline/docked sandboxed iframe inside the app window | `layers/core-ui/src/Apps.tsx:110-194`, `layers/core-ui/src/app-frame.ts:1-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs`, `applications/native/src/pane.rs`, `applications/native/src/knowledge.rs` | differs | `?app=` apps run docked inside the workspace window in a macOS `WKWebView`; Knowledge document pages still open a separate macOS-only `NSWindow`, and non-macOS shows `"App previews require macOS."`. | high |
| F49 | App sandbox isolation (double iframe / CSP blocking network, storage, popups, forms, WebRTC, mic/camera, parent DOM access while allowing local script/button state and in-page `#hash` links) | `layers/core-ui/src/app-frame.ts:1-73`, `layers/core-ui/src/app-frame.test.ts` | `crates/viewer/src/mac.rs`, `crates/viewer/src/webkit.rs` | same | | low |
| F50 | Inline HTML page detection (`isInlinePage` — decodes HTML, wraps images, rejects non-HTML) and server `app_page` title/description extraction & ref masking | `layers/core-ui/src/app-ref.ts:1-22`, `layers/core-ui/src/Apps.tsx:1-56` | `applications/native/src/inline_page.rs:1-110`, `crates/server/src/app_page.rs:1-180` | same | | low |
| F51 | Finding an app in Find/Search opens its thread or task with the app immediately open beside it (`?app=<ref>`) | `layers/core-ui/__e2e__/app.spec.ts:75-86`, `layers/core-ui/src/app-ref.ts` | `applications/native/src/find.rs`, `applications/native/src/pane.rs` | same | Find opens app hits beside their conversation or task, or as their own page. | medium |

### Workflows, steps, triggers, schedules and loops

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F52 | Workflows list showing humanized name, trigger summary (`cronWords` / humanized event), `"Claude → Codex → Finn"` chain summary, `"↺ Back to 1 when stopped"` loop badge, Run now, Switch off/on, and Remove | `layers/core-ui/src/Workflows.tsx:1-269`, `layers/core-ui/src/workflow-page.ts:1-121` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/words.rs` | same | List and page as the old ones (10.8). Pause and Remove are on the page. Run it now is in the step editor (10.9). | medium |
| F53 | Editing workflows whose steps use `filter.objectId` (e.g., task-specific or object-filtered steps) | `layers/core-ui/src/Workflows.tsx:450-454,539-550`, `layers/core-ui/__e2e__/workflow.spec.ts:17-53` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | A step with `filter.objectId` opens in the step editor, is shown in words, kept and sent back untouched (10.9). Checked against the real native server. | high |
| F54 | Three starter workflow examples (`"Ship a change"`, `"Upgrade dependencies every Monday"`, `"Codex checks Claude"`) on `"or start from an example"` | `layers/core-ui/src/Workflows.tsx:129-145,270-325` | `applications/native/src/workflows.rs` | same | The three examples open and close under `or start from an example` (10.8). | high |
| F55 | Create a multi-step workflow before saving, and remove any unreferenced step (including step 1 when more than 1 step exists) | `layers/core-ui/src/Workflows.tsx:380-560` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | `Add a step` after the last; any step of more than one can be removed unless another starts after it (10.9). | high |
| F56 | Humanized schedule editor (Every day / Every week on <weekday> / Every month on day <N> + UTC time picker) and human-readable `cronWords` display | `layers/core-ui/src/Workflows.tsx:565-670`, `layers/core-ui/src/people-page.ts:86-210` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | `At a time` with often, day and UTC time; a schedule the fields cannot say is kept and shown in words (10.9). The time field accepts 1430, 14:30, 930 and 9:05. Empty or unfinished times disable Save. No clock button or separate hour and minute controls. | high |
| F57 | Step actor picker scoped to the workflow's team (agents + humans + programs `claude`/`codex`) | `layers/core-ui/src/Workflows.tsx:470-510` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | The two programs, the team's agents, its people, and the one the step has (10.9). | medium |
| F58 | Loop authoring (`when` step state `stopped`/`done` looping back to an earlier step) and protection against removing a step referenced by another step | `layers/core-ui/src/Workflows.tsx:420-465`, `layers/core-ui/src/workflow-page.ts:85-121` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | A step can wait for any other step, back-edges too; the loop mark and the protection of a referenced step are as the old ones (10.9). | medium |
| F59 | Task detail shows workflow origin link (`"Step N of M of <workflow name>"`) and opens the workflow | `layers/core-ui/src/Shift.tsx:960-985`, `layers/core-ui/__e2e__/workflow.spec.ts:55-76` | `applications/native/src/work.rs`, `applications/native/src/work/task_page.rs`, `applications/native/src/design/page.rs` | same |  | low |
| F60 | Workflow server evaluation: cron clock (dedup across clocks/restarts, mid-tick pause, failing step doesn't starve later steps), event rules, step rules, `run_workflow`, `edit_workflow` | `layers/core-api/user/src/workflow-clock.ts`, `layers/core-api/workflow/` | `crates/server/src/clock.rs`, `crates/server/src/event_rules.rs`, `crates/server/src/step_rules.rs`, `crates/server/src/workflows.rs`, `crates/server/src/workflow_edit.rs` | same | No screen presses `run_workflow`, as in the old app (the interim Run now went in 10.8). | low |

### The Loop (decisions, assumptions, done when) and run history

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F61 | `Loop` rendering of `"Decisions and assumptions"` (`reasons`) and `"Done when"` (`doneWhen`) with tallies, status glyphs, humanized labels, and stripping full/truncated UUIDs from `doneWhen.how` (`toClose`) | `layers/core-ui/src/Loop.tsx:1-160`, `layers/core-ui/src/loop.test.ts:1-41` | `applications/native/src/work.rs`, `applications/native/src/design/content.rs` | same |  | medium |
| F62 | Task `"Runs"` history auto-loaded on task detail showing agent name, `Running`/`Queued`/`Ended`, failure reason or run notes, relative time `ago(r.when)`, and `"Stop session"` button | `layers/core-ui/src/Shift.tsx:1088-1110` | `applications/native/src/work/task_box.rs` | same | Inline with agent name, state, notes, failure and time | — |

### Native-only extras

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F63 | First-start screen for creating or joining a workspace, keep awake, start at login, list of active workspaces with Stop, and keeping mutations safe to repeat after a lost connection (accepted extras per `index.md`) | none | `applications/native/src/onboarding.rs`, `applications/native/src/workspaces.rs`, `applications/native/src/people.rs`, `applications/native/src/plugins.rs`, `applications/native/src/routines.rs`, `applications/native/src/follows.rs` | extra | Accepted differences requested by the owner (`plans/rust-parity/index.md`). | low |
| F64 | Inline team creation and team membership add/remove controls on person/agent detail | none | none | same | Team creation and membership controls are removed. | low |
| F65 | `Role` text field in profile and agent editor, and `Rule` document links on agent detail | none | none | same | The `Role` field and `Rule` links went with the old forms. | low |
| F66 | Inline `"Add criterion, reason or note"` form on task detail (adding check criterion, review criterion, decision, assumption, or note directly) | `layers/core-ui/src/Shift.tsx:1021-1042` (only `"Ask for a review"` button) | `applications/native/src/work.rs` | same | Forms removed | low |
| F67 | Extra workflow triggers (`thread.changed`, `user.changed`, state filter on `task.created`), two-step workflow remove confirmation, and direct step prompt document links in the workflow list | none | none | same | Gone with the interim screens (10.8). What the step editor offers is 10.9. | low |
| F68 | Extra follow events (`thread.changed`, `user.changed`) | none | `applications/native/src/workflows/words.rs` | same | Gone with the interim screens (10.8). The words for these two events are the old page's (`people-page.ts`). The People and Plugins search boxes are gone. | low |

---

## Test scenario coverage

Every old unit, component, and E2E test scenario in Area F, matched to the Rust test covering the same scenario (or `none`).

### `layers/core-ui/src/people-page.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `crewOf`: groups each person's agents under them, puts you last, puts unowned team agents in `shared` | `applications/native/src/page_words_tests.rs` `a_team_lists_each_person_with_their_agents_you_last_and_no_runs` | Rules covered; no screen yet. |
| `crewOf`: hides retired users, `role: "system"`, and `run: true` entries | `crates/server/tests/directory.rs:175` `directory_filters_edges_teams_and_defects`; `applications/native/src/people.rs:2546` `directory_uses_authenticated_action_kind_contract_and_rejects_changed_identity` | Server + native directory filtering both exclude system/retired/run rows. |
| `cronWords`: humanizes daily, weekly, weekday, monthly, interval, and fallback cron strings | `applications/native/src/page_words_tests.rs` `a_reason_at_a_time_reads_in_words` | Rules covered; no screen yet. |
| `cronOf`: converts structured Day/Week/Month + UTC hour/minute into 5-field cron | `applications/native/src/page_words_tests.rs` `a_reason_at_a_time_reads_in_words` | Rules covered; no screen yet. |
| `agentJobs`: splits agent tasks into `onNow` (needs-first) and `doneToday` | `applications/native/src/page_words_tests.rs` `an_agents_list_is_its_unfinished_parts_and_what_it_finished_today` | Rules covered; no screen yet. |
| `waitingJobs` & `personStand`: counts waiting questions/reviews and formats `"Waiting for N"` / `"N started"` / `"All clear"` | `applications/native/src/page_words_tests.rs` `what_waits_on_a_person_and_the_line_that_counts_it` | Rules covered; no screen yet. |
| `startedJobs` & `askedIn`: finds unfinished root tasks started by person or in threads they started, with child progress | `applications/native/src/page_words_tests.rs` `what_a_person_started_with_whose_it_is_and_how_far`, `a_task_an_agent_made_in_your_own_conversation_is_yours` | Rules covered; no screen yet. |
| `agentStand`: formats `"Working on …"`, `"On N things"`, `"Paused"`, `"Free"` | `applications/native/src/page_words_tests.rs` `what_an_agent_does_now` | Rules covered; no screen yet. |
| `runnerButtonState`: computes `"Move here"` / `"Run on this computer"` / `"Running here"` / `"Offline"` states | `applications/native/src/people/page_tests.rs` `an_agent_held_elsewhere_can_be_moved_here`, `where_it_runs_is_asked_again_when_the_window_is_come_back_to` | Covered on the agent page. |
| `applyMoveHereResult`: updates runner state optimistically/safely after take | `applications/native/src/people/page_tests.rs` `an_agent_held_elsewhere_can_be_moved_here` | Covered on the agent page. |
| `viewerMayTake`: allows taking own agent or unowned team agent, denies another human's agent | `applications/native/src/page_words_tests.rs` `who_may_take_an_agent`; `applications/native/src/people/page_tests.rs` `another_persons_agent_shows_its_folders_and_nothing_to_press` | Covered on the agent page. |
| `agentAssignmentLine`: `"Agent · works for <owner>"` vs `"Agent · works for the whole team"` / unassigned | `applications/native/src/page_words_tests.rs` `an_agents_box_says_who_it_works_for_and_who_runs_a_teams_agents` | Rules covered; no screen yet. |
| `defaultRunnerName`: `"Your computer"` / `"Nobody yet"` / member name | `applications/native/src/page_words_tests.rs` `an_agents_box_says_who_it_works_for_and_who_runs_a_teams_agents` | Rules covered; no screen yet. |
| `reportProblemUrl`: builds prefilled GitHub issue URL with version and mode | `applications/native/src/page_words_tests.rs` `a_bug_report_is_filled_in_with_the_version_and_system` | Rules covered; no screen yet. |
| `startRowsForAgent`: combines built-in rows + agent workflow triggers | `applications/native/src/page_words_tests.rs` `an_agent_starts_on_two_fixed_reasons_then_its_steps` | Rules covered; no screen yet. |
| `workflowWhen` & `nextRunFromWorkflows`: summarizes triggers and computes nearest upcoming scheduled run | `applications/native/src/page_words_tests.rs` `a_step_says_when_it_starts`, `the_next_run_is_the_soonest_scheduled_step_of_a_running_workflow` | Rules covered; no screen yet. |
| `EVENT_CHOICES`: lists the 4 personal notification event switches | `applications/native/src/page_words_tests.rs` `a_task_being_done_is_a_choice_of_its_own`, `a_person_is_offered_no_state_and_nothing_they_have` | Rules covered; the follows list now uses the old event words. |

### `layers/core-ui/src/agent-state-label.test.ts`, `folder-section.test.tsx`, `this-app-section.test.tsx`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `agent-state-label.test.ts`: maps active+running → `"Working"`, active+idle → `"Idle"`, paused → `"Paused"` | `applications/native/src/page_words_tests.rs` `every_recorded_answer_of_the_old_app_is_given_again` | All 16 inputs, recorded from the old code. |
| `folder-section.test.tsx`: renders linked folders with `(git)` and missing indicators, links a folder via picker, unlinks a folder, handles errors | `applications/native/src/people/page_tests.rs` `a_folder_is_linked_from_the_macs_question_and_unlinked`, `a_link_nothing_answers_says_so`, `a_folder_picked_after_leaving_is_still_linked_and_shows_nowhere_else`, `a_runs_page_says_where_runs_are_seen_and_links_its_folders`; `crates/runner/src/folders.rs`, `crates/runner/tests/process.rs` | Covered. The old screen shows no git or missing marks. |
| `this-app-section.test.tsx`: renders local vs shared mode, app version, and Report a problem link | none | `"This app"` section is missing. |

### `layers/core-ui/src/plugin-page.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `pluginName`: humanizes slug/manifest name (`"team-habits"` → `"Team habits"`) | `applications/native/src/page_words_tests.rs` `every_recorded_answer_of_the_old_app_is_given_again` | Recorded from the old code. |
| `pluginStand` / grouped contributions: summarizes counts and groups agents/skills/workflows/services | `applications/native/src/page_words_tests.rs` `an_installed_plugin_lists_what_it_added_and_what_the_team_changed`, `a_plugin_not_installed_says_what_installing_adds`, `a_switched_off_plugin_pauses_its_agents` | Rules covered; no screen yet. |
| Detached item copy (`"Changed by the team"`, `detachedBy`, `agoWords`, restore action) | `applications/native/src/page_words_tests.rs` `an_installed_plugin_lists_what_it_added_and_what_the_team_changed`, `how_long_ago` | Rules covered; no screen yet. |
| Install/disable/remove/undo transitions | `crates/server/tests/install.rs:125,207,970,1172,1296`; `applications/native/src/plugins.rs:1362,1909,2161,2374` | Covered on server and catalog UI; undo behavior differs (restores prior disabled state). |

### `layers/core-ui/src/workflow-page.test.ts` & `loop.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `workflow-page.test.ts`: a loop shows on the later step a trigger points back from; forward chains show nothing | `applications/native/src/page_words_tests.rs` `a_loop_a_trigger_and_the_steps_in_one_line`; `applications/native/src/workflows/page_tests.rs` `an_example_just_made_shows_its_loop_and_when_each_step_starts` | On the page. |
| `workflow-page.test.ts`: a step's trigger reads as when it starts | `applications/native/src/page_words_tests.rs` `a_loop_a_trigger_and_the_steps_in_one_line`, `a_step_says_when_it_starts`; `applications/native/src/workflows/page_tests.rs` `a_page_shows_its_team_state_and_steps` | On the page. |
| `workflow-page.test.ts`: a list shows who does each step in one line | `applications/native/src/page_words_tests.rs` `a_loop_a_trigger_and_the_steps_in_one_line`; `applications/native/src/workflows/page_tests.rs` `a_teams_list_says_each_workflows_steps_and_what_starts_it` | On the list. |
| `loop.test.ts`: `toClose` strips full UUIDs and truncated UUID prefixes from `doneWhen.how`, preserves plain prose | `applications/native/src/design/content_tests.rs` (`done_when_evidence_is_shown_without_ids`, `ids_are_stripped_as_the_old_pattern_stripped_them`) | Covered |

### `layers/core-ui/src/app-frame.test.ts` & `app-ref.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `app-frame.test.ts`: wraps HTML in sandboxed double-iframe with CSP and `NO_WEBRTC` | `crates/viewer/src/webkit.rs:2` `verify` (gated behind `HYPERIDLE_TEST_WEBKIT=1` on macOS) | Covered on macOS WebKit test (tests CSP, network, storage, WebRTC, popups, forms, mic/camera, local JS, `#hash`). |
| `app-ref.test.ts`: parses and serializes app reference tokens (`doc:<id>`, `msg:<id>`) | `applications/native/src/route_tests.rs`, `applications/native/src/pane_tests.rs`; `applications/native/src/find.rs` `parses_all_sources_and_exact_app_message`; `crates/server/src/app_page.rs` | Covered. |

### `layers/core-ui/__e2e__/people.spec.ts`

| Old E2E scenario | Rust test covering same scenario | Notes |
|---|---|---|
| Open team page from Work (`"The team ›"`), see crew grouping and `"Also here"` | none | No team page or crew grouping. |
| Edit own human profile (`name`, `discipline`, `bio`) on `/people/me` and persist | `applications/native/src/people.rs:1849` `settings_failed_load_hides_fields_and_escape_respects_ime_and_editor`; `crates/server/tests/user_edit.rs:20` `atomic_user_edits` | Partial: human cannot edit `discipline` in native UI. |
| Switch Looks (`Dark` / `Light` / `Like this computer`) and persist across reload | none | Looks feature is missing. |
| Create a new agent in a team (`name`, `discipline`, `bio`, `program`, owner) | `applications/native/src/settings.rs:619,687`; `applications/native/src/people.rs:1995,3371` | Covered (with team/owner/program/null optional fields). |
| Pause and resume an agent from its page | `applications/native/src/settings.rs:751` `agent_pause_resume_refusal_and_uncertain_outcomes` | Covered inside Edit form (not direct header button). |
| Add a scheduled or event trigger from an agent's page and open prompt doc | `applications/native/src/people.rs:3493` `agent_page_creates_scheduled_and_event_routines_in_the_shared_team`; `people.rs:3553` `agent_page_opens_exactly_the_prompt_pressed` | Partial: creates routines via Workflows editor and opens existing prompts; no `StartDialog` auto-creating/editing prompt doc. |
| Set team default runner | `applications/native/src/people.rs:3152` `default_runner_and_agent_routines_ui_access_and_identity` | Covered. |
| Start/open 2-person conversation from a person's page and reuse existing thread | `applications/native/src/people.rs:2121` (team conversation only) | No 2-person direct-thread reuse test or behavior. |

### `layers/core-ui/__e2e__/plugins.spec.ts`

| Old E2E scenario | Rust test covering same scenario | Notes |
|---|---|---|
| Browse bundled plugins and install one for a team | `crates/server/tests/plugins.rs:97`; `crates/server/tests/install.rs:125`; `applications/native/src/plugins.rs:1362,2180` | Covered. |
| Open plugin detail page and navigate to a contributed agent's page | none | No plugin detail page or clickable contributed agent link. |
| Edit a contributed item, see `"Changed by the team"`, and `"Put the plugin's version back"` | `crates/server/tests/install.rs:207,662`; `applications/native/src/plugins.rs:1762` | Partial: server detach/reinstall/restore and UI restore call tested; `"Changed by the team"` attribution copy untested/missing. |
| Switch plugin off and back on | `crates/server/tests/install.rs:970`; `applications/native/src/plugins.rs:1762,2161` | Covered. |
| Remove plugin and click `"Undo"` on the team page | `applications/native/src/plugins.rs:1762,2161` | Partial: tested on Plugins screen (no team page); undo restores prior state instead of always enabling. |
| Install plugin from local folder / zip / git (and refuse non-bundled on shared server) | `crates/server/tests/plugin_sources.rs:138,263,323,554`; `applications/native/src/plugins.rs:1362` | Covered. |

### `layers/core-ui/__e2e__/workflow.spec.ts`

| Old E2E scenario | Rust test covering same scenario | Notes |
|---|---|---|
| Editing prompts keeps manual, filtered event and unfiltered chain triggers | `applications/native/src/workflows/editor_tests.rs` `a_prompt_saved_on_each_kind_of_step_keeps_its_trigger` | Also a kept schedule. |
| A workflow from an example can have a step's trigger changed, and its row says so | `applications/native/src/workflows/page_tests.rs` `the_examples_open_and_close_and_each_adds_what_it_says`, `an_example_just_made_shows_its_loop_and_when_each_step_starts` | The example, its page and its loop are covered. Changing the trigger to a time: `applications/native/src/workflows/editor_tests.rs` `a_time_replaces_a_loop_and_its_mark`. |

The link from a task (`Step N of M of <workflow>`) is covered by `applications/native/src/work/page_tests.rs` `the_workflow_line_names_a_removed_step_and_opens_the_workflow`.

## 10.9: scenarios to prove

The interim screens (`routines.rs`, `authoring.rs`) went in 10.8. What their tests proved of the old app, and where it is proven now:

| Removed test | Old behaviour it proved | Proven now |
|---|---|---|
| `run_and_remove_use_exact_wire_contract` | Remove sends `{"remove":[id]}` and Run it now sends `{"run":[step.id]}` | `applications/native/src/workflows/page_tests.rs` `removing_leads_to_the_team_even_after_the_page_was_left`. Run it now and Started: `applications/native/src/workflows/editor_tests.rs` `run_it_now_needs_a_saved_step_and_says_started_beside_the_loop_words` |
| `parses_real_action_shape_triggers_and_rejects_malformed` | Paused, name, triggers and steps in words | `applications/native/src/workflows/page_tests.rs` `a_teams_list_says_each_workflows_steps_and_what_starts_it`, `a_page_shows_its_team_state_and_steps`. Refusing a malformed answer was the interim screen's own. |
| `toggle_sends_single_write_blocks_repeats_and_restores_keyboard_focus` | Pause and resume send one write; nothing more is taken while it is saved | `applications/native/src/workflows/page_tests.rs` `pausing_sends_the_change_turns_everything_off_and_shows_the_answer`. Its Refresh button and focus moves were the interim screen's own. |
| `identity_change_blocks_write_and_clears_screen_state` | A change does not reach another workspace or person | `applications/native/src/navigation.rs` `a_write_keeps_its_own_answer_when_the_workspace_drops` and `applications/native/src/workflows/page_tests.rs` `a_different_person_cannot_submit_the_open_workflow`. |
| `author_selects_team_person_creates_edits_triggers_and_preserves_complex` | Adding for a team; who can do a step; saving steps and triggers; a step prompt | Adding: `applications/native/src/workflows/page_tests.rs` `no_workflows_draw_no_list_and_adding_one_opens_it`. The rest: `applications/native/src/workflows/editor_tests.rs` `who_offers_the_programs_the_teams_agents_its_people_and_the_one_it_has`, `a_prompt_saved_on_each_kind_of_step_keeps_its_trigger`. |
| `clicked_programs_and_events_save_and_survive_reopening` | A step's program and event are saved and shown again | `applications/native/src/workflows/editor_tests.rs` `each_event_sends_its_own_and_only_a_done_task_a_state`, `a_saved_event_opens_as_itself_and_one_outside_the_choices_is_kept` |
| `later_step_shows_and_changes_its_own_task_state` | A later step's task state | `applications/native/src/workflows/editor_tests.rs` `a_later_step_shows_and_changes_the_state_it_waits_for` |
| `ship_a_change_preserves_loop_and_protects_referenced_step` | The loop survives a save; a step another points at cannot be removed | `applications/native/src/workflows/editor_tests.rs` `a_time_replaces_a_loop_and_its_mark`, `a_step_another_starts_after_cannot_be_removed_and_others_keep_their_schedules`, `run_it_now_needs_a_saved_step_and_says_started_beside_the_loop_words` |
| `dropping_a_step_dependency_keeps_the_task_state` | Removing what a step waits for keeps its task state | `applications/native/src/workflows/editor_tests.rs` `a_later_step_shows_and_changes_the_state_it_waits_for`, `a_saved_event_opens_as_itself_and_one_outside_the_choices_is_kept` |
| `later_schedules_stay_with_their_steps_through_edits_and_removal` | A later step's schedule stays with it | `applications/native/src/workflows/editor_tests.rs` `a_step_another_starts_after_cannot_be_removed_and_others_keep_their_schedules` |
| `later_schedule_is_shown_and_added_step_works_without_people` | A later schedule is shown; a step can be added with no people | Shown: `applications/native/src/workflows/page_tests.rs` `a_page_shows_its_team_state_and_steps`. Adding: `applications/native/src/workflows/editor_tests.rs` `a_new_step_starts_after_the_one_before_and_keeps_the_others_as_they_are` |
| `refuses_a_step_filter_on_task_created` | Which filters an event takes | Only `A task is done` sends a filter: `applications/native/src/workflows/editor_tests.rs` `each_event_sends_its_own_and_only_a_done_task_a_state` |
| `programs_and_independent_events_roundtrip` | Programs and separate events are saved as chosen | `applications/native/src/workflows/editor_tests.rs` `each_event_sends_its_own_and_only_a_done_task_a_state`, `who_offers_the_programs_the_teams_agents_its_people_and_the_one_it_has` |
| `appended_step_confirmation_accepts_server_id_but_checks_actor` | An added step shows as the server saved it | `applications/native/src/workflows/editor_tests.rs` `a_new_step_starts_after_the_one_before_and_keeps_the_others_as_they_are` |
| `chain_rename_filter_key_order_and_task_states` | Renaming keeps filters and task states | Name: `applications/native/src/workflows/page_tests.rs` `the_name_is_changed_cancelled_and_refused`. Filters and states: `applications/native/src/workflows/editor_tests.rs` `a_prompt_saved_on_each_kind_of_step_keeps_its_trigger` |
| `chain_save_keeps_ids_and_filters_and_rejects_changed_tail` | A save keeps step ids and filters | `applications/native/src/workflows/editor_tests.rs` `a_new_step_starts_after_the_one_before_and_keeps_the_others_as_they_are` |
| `refuses_complex_and_requires_exact_saved_result` | Nothing old: the old editor opens every workflow and takes the saved answer | Nothing old: the old editor opens every workflow and takes the saved answer. `filter.objectId` is kept: `applications/native/src/workflows/editor_tests.rs` `a_prompt_saved_on_each_kind_of_step_keeps_its_trigger` |

Also proven for the step editor (old `workflow.spec.ts`, tests above): prompts saved on a manual, a filtered event and a chained step keep their triggers; a trigger changed to a time shows `Every day at 14:30 UTC`, drops the loop mark and survives a reload. Who does a step is picked from the workflow's team and the two programs.

Removed elsewhere, interim only: the read-again counter's test in `navigation.rs`, and the tests that the sidebar, a person's page and the team page led to the interim screens.

---

## What was not covered

- Backend-only unit and integration tests under old `layers/core-api/**` and `layers/agent-orchestration/**` (only targeted server/runner files deciding user-visible behavior were read: `framework/domain-model/src/actions/user.ts`, `applications/runner/src/index.ts`, `layers/agent-orchestration/run-orchestration/src/provisioner.ts`, and native `crates/server` / `crates/runner`).
- Visual styling, spacing, typography, keyboard shortcuts outside the listed Area F files, and responsive/window-resize layout comparisons.
- Live runtime execution, build, or test runs (prohibited by the brief; all findings come from static reading of both trees).
- Non-macOS native builds beyond static platform guards (`#[cfg(target_os = "macos")]` in `crates/viewer`).
