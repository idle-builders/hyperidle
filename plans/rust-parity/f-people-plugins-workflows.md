# F — People, teams, plugins, apps, workflows and your page

## Summary

- Your page, Looks, "This app", "Report a problem" and the Team page are as the old app's.
- Apps made in conversations or attached to tasks open beside them, and a document's app runs on its page, in the workspace window (Mac only).
- A team's workflows, the examples and the workflow's page are as the old app's. A step is opened, added, removed and run in the step editor (10.9).

---

## Results

### Teams

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F1 | Dedicated Team screen (`/teams/:name`) with the Team chip and Work header link `"The team ›"` | `layers/core-ui/src/People.tsx:166-399`, `layers/core-ui/src/Sidebar.tsx:909-917` | `applications/native/src/people/team.rs`, `applications/native/src/sidebar/work.rs` | same | Renaming leaves the old address open with the missing-team message. | high |
| F2 | Team member grouping: each person (you last) with their owned agents, then `"Also here · works for the whole team"` for unowned team agents | `layers/core-ui/src/People.tsx:249-292`, `layers/core-ui/src/people-page.ts:62-84` | `applications/native/src/people/team.rs` | same | — | medium |
| F3 | Live reviews and questions waiting for each person, and each agent’s work, wait for answers, idle or paused state | `layers/core-ui/src/People.tsx:130-163`, `layers/core-ui/src/people-page.ts:375-425` | `applications/native/src/people/team.rs` | same | — | medium |
| F4 | Hide retired users, `role === "system"`, and `run === true` rows from team/people list | `layers/core-ui/src/people-page.ts:69-70` | `applications/native/src/people/team.rs`, `crates/server/src/directory.rs` | same | `people/words.rs` `crew_of` hides retired people and runs the same way (T-b4nwnn). | low |
| F5 | “Runs its agents” names the default runner when known. Members choose from team humans using the system picker. Saves with `edit_user { id, defaultRunnerFor }`. | `layers/core-ui/src/People.tsx:314-354`, `layers/core-ui/src/people-page.ts:509-516` | `applications/native/src/people/team.rs` | same | — | low |
| F6 | `"Add someone to <team>"` button creates an agent in that team | `layers/core-ui/src/People.tsx:301-304,428-460` | `applications/native/src/people/team.rs`, `applications/native/src/people/dialogs.rs` | same | The button opens the Add someone dialog set to this team; the new agent's page opens. | low |
| F7 | Team screen embeds that team's Workflows list (including `"or start from an example"`) and team Plugins box (`"Plugins · ready-made agents and skills"`) | `layers/core-ui/src/People.tsx:294-395`, `layers/core-ui/src/Workflows.tsx:129-145` | `applications/native/src/people/team.rs`, `applications/native/src/workflows.rs` | same | The team's own Workflows list, with `Add a workflow` and the examples (10.8). | medium |
| F8 | Start a hosted team conversation from a team entry | `layers/core-ui/src/People.tsx:305-312` | `applications/native/src/people/team.rs` | same | — | low |

### Your page, appearance and this app

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F9 | Unified `"You"` page (`/people/me`) from sidebar footer `"You · N waiting for you"`, combining Waiting for you, Started by you, Edit profile, Notifications + follow counts, About you, This app, and Looks | `layers/core-ui/src/Sidebar.tsx:1174-1186`, `layers/core-ui/src/People.tsx:862-1126` | `applications/native/src/people/page.rs`, `applications/native/src/people/words.rs` | same | One page as the old one. The interim request list is gone. | high |
| F10 | Appearance / Looks setting (`"Light"`, `"Dark"`, `"Like this computer"`) saved in `localStorage` (`hyperidle.looks`), setting `data-mode`, and reacting to system `prefers-color-scheme` | `layers/core-ui/src/looks.ts:1-65`, `layers/core-ui/src/People.tsx:1139-1155` | `applications/native/src/design/mod.rs`, `applications/native/src/people/page.rs` | same | Each workspace keeps its own choice. The starting splash follows the computer. | high |
| F11 | `"This app"` section showing workspace mode (`"Lives on this computer"` vs `"Lives on a shared server"`), app version (`Version <version>`), and `"Report a problem"` link with prefilled GitHub issue URL (`title` and `body` with version and OS) | `layers/core-ui/src/People.tsx:515-549`, `layers/core-ui/src/people-page.ts:520-533` | `applications/native/src/people/page.rs`, `applications/native/src/people/words.rs` | same | — | medium |
| F12 | Edit your name, what you do and discipline, with a link to your About document | `layers/core-ui/src/Setup.tsx:419-489`, `layers/core-ui/src/People.tsx:1010-1030` | `applications/native/src/people/dialogs.rs` | same | — | high |
| F13 | The side box lists teams, join date and discipline. About links to the person’s document when present. | `layers/core-ui/src/People.tsx:1087-1104` | `applications/native/src/people/page.rs` | same | — | low |
| F14 | Write what agents should know about you, or write instructions for an agent you can edit. | `layers/core-ui/src/People.tsx:793-815`, `layers/core-ui/src/People.tsx:1045-1070` | `applications/native/src/people/page.rs` | same | — | low |

### A person's page

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F15 | `"Waiting for <first>"` section listing open questions and reviews waiting on that person, clickable to the thread/task | `layers/core-ui/src/People.tsx:748-770`, `layers/core-ui/src/people-page.ts:340-374` | `applications/native/src/people/page.rs` | same | — | high |
| F16 | `"Started by <first>"` section listing clickable unfinished root tasks started by the person or in threads they initiated (`askedIn`), showing owner and `"N of M done"` progress | `layers/core-ui/src/People.tsx:772-791`, `layers/core-ui/src/people-page.ts:380-405` | `applications/native/src/people/page.rs` | same | — | high |
| F17 | `"Open conversation"` with a person reuses an existing 2-person direct thread and displays `"You last talked <age>"` | `layers/core-ui/src/People.tsx:956-975` | `applications/native/src/people/page.rs` | same | — | high |
| F18 | A person’s agents appear under them on the team page only. | `layers/core-ui/src/People.tsx:226-300` | `applications/native/src/people/team.rs` | same | — | medium |
| F19 | Server profile visibility (`open_user` / `search_users`): excludes private fields (`apiKey`, secrets) for other users; returns own/team visibility rules | `layers/core-api/user/src/user-actions.ts`, `framework/domain-model/src/actions/user.ts` | `crates/server/src/profile.rs`, `crates/server/src/directory.rs` | same | | low |

### An agent's page, runner, folders and model

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F20 | Linked agent folders are mounted into every agent session working directory (git repos as `agent/<space>/<workingFolder>` worktrees; plain folders as symlinks; clean worktrees removed on task done/killed) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1051`, `applications/runner/src/index.ts:494`, `docs/objects/folders.md` | `crates/runner/src/mounts.rs`, `crates/runner/src/worker.rs`, `crates/runner/src/worker/cleanup.rs` | same | Branch deletion is narrower: see I59. Linking the folders: the `Folders` part of the agent page and of a run page (F21, F23). | low |
| F21 | Program run pages (`Claude for Pat`, `Codex for Pat`, `u.run === true`) open a run page showing `"Runs appear on tasks and in conversations."` and allow linking/unlinking folders | `layers/core-ui/src/People.tsx:523-534`, `docs/objects/folders.md` | `applications/native/src/people/page.rs`, `crates/runner/src/worker.rs` (folder calls), `crates/runner/src/spaces.rs` | same | — | high |
| F22 | Agent `modelId` / `modelProvider` / `modelOptions` applied when runner launches the harness (`--model {{model}}`) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1136` | `crates/runner/src/lib.rs:530-532`, `crates/runner/src/lib.rs:171-197`, `crates/runner/src/lib.rs:911-913` | same | See I8, I9 | high |
| F23 | Folder linking controls on the agent page, for your own agents: linked folders by name only, `"No folders linked yet."`, `"Add a folder"` with the folder question, `"Remove"`, and the raw refusal code under the list (no git or missing marks in the old screen) | `layers/core-ui/src/People.tsx:460-520`, `layers/core-ui/src/folder-section.test.tsx` | `applications/native/src/people/page.rs`, `applications/native/src/people/device.rs`, `crates/runner/src/worker.rs` | same | The old app read and changed the folders itself; native asks the runner, so with no runner the list stays empty and adding says `"Could not link folder."`. | medium |
| F24 | Agent state (Working, Idle, Paused), current work and duration, and “Its next run is …” when scheduled and idle | `layers/core-ui/src/agent-state-label.ts:1-16`, `layers/core-ui/src/people-page.ts:406-440`, `layers/core-ui/src/People.tsx:705-745` | `applications/native/src/people/page.rs` | same | — | high |
| F25 | Agent `"On now"` clickable list (needs-first order) + collapsible `"N more, done today"` | `layers/core-ui/src/People.tsx:748-791`, `layers/core-ui/src/people-page.ts:310-339` | `applications/native/src/people/page.rs` | same | — | high |
| F26 | Agent provenance & facts: `"Agent · works for <owner>"` / `"Agent · works for the whole team"`, unassigned nudge, `"Came with the plugin <name>"` clickable link, `"Skill · <title>"`, `"Memory · N notes"` | `layers/core-ui/src/People.tsx:715-740,816-860`, `layers/core-ui/src/people-page.ts:468-480` | `applications/native/src/people/page.rs` | same | — | medium |
| F27 | Pause or let an agent work from its side box when it works for you or has no owner. | `layers/core-ui/src/People.tsx:1016-1025` | `applications/native/src/people/page.rs` | same | — | medium |
| F28 | `"Move here"` on an agent page (with `"<name> now lives on another computer."` once moved away), `viewerMayTake` check, the problem line, and a fresh read on window focus | `layers/core-ui/src/People.tsx:580-665`, `layers/core-ui/src/people-page.ts:442-466` | `applications/native/src/people/page.rs`, `applications/native/src/people/device.rs` | same | — | medium |
| F29 | Name, what it does and discipline with suggestions. Choose who it works for when adding, open its instructions when editing. | `layers/core-ui/src/Setup.tsx:310-490`, `layers/core-ui/src/People.tsx:1140-1272` | `applications/native/src/people/dialogs.rs` | same | — | medium |
| F30 | Agent `"Starts working when"` section: always shows the 2 fixed built-in rows (`"Someone mentions @<name>"`, `"A task is handed to it"`) plus workflow triggers; `"Add a time or an event"` opens `StartDialog` (event or Day/Week/Month UTC schedule) and creates+opens the prompt document in edit mode | `layers/core-ui/src/People.tsx:860-955`, `layers/core-ui/src/people-page.ts:517-533` | `applications/native/src/people/page.rs`, `applications/native/src/people/dialogs.rs` | same | The page shows the two fixed rows and the reasons; `Add a time or an event` opens the start dialog and the made document opens for writing. | high |
| F31 | Agent permissions & safety boundaries: server enforces owner/team edit rights, single-team invariant for agents, non-empty name, atomic `edit_user` | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/user-actions.ts` | `crates/server/src/user_edit.rs`, `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs` | same | | low |

### Notifications and follows

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F32 | Sidebar notification bell with live unread badge, popover list, and footer link to notification settings (`/people/me?open=start`) | `layers/core-ui/src/Sidebar.tsx:1100-1172` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | Bell with live count, list over the page and footer link to the follow settings on your page | medium |
| F33 | Clicking a notification navigates to its source object (`thread`, `task`, `document`, `user`) | `layers/core-ui/src/Sidebar.tsx:1135-1155` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | All four kinds open, people included | medium |
| F34 | Auto-mark notification read when opening a thread, task, or document | `layers/core-ui/src/App.tsx`, `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Shift.tsx` | `applications/native/src/sidebar.rs` (`read_open_page`) | same | Threads, tasks, documents and people | low |
| F35 | Notification switches and counts of followed documents, tasks and conversations on your own page | `layers/core-ui/src/People.tsx:831-850,1090-1121`, `layers/core-ui/src/people-page.ts:135-165` | `applications/native/src/people/page.rs`, `applications/native/src/people/dialogs.rs` | same | — | low |

### Invitations, access, API keys, connected services, usage and cost

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F36 | OIDC shared-workspace join (`/api/join`), first join and sign-out | `layers/core-api/src/routes/join.ts`, `docs/objects/user.md` | `crates/server/src/join.rs`, `crates/server/src/tokens.rs` | differs | Agreed exception, stays as built: account id instead of email, a key for each device, and sign-out with provider logout | low |
| F37 | Agent API key rotation via server action `edit_user({ id, key: "new" })` (no manual API-key UI screen in either app) | `framework/domain-model/src/actions/user.ts`, `layers/core-ui/src/` (no UI) | `crates/server/src/user_edit.rs`, `applications/native/src/` (no UI) | same | | low |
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
| F45 | Plugin `mcp.json` service metadata listed in `search_plugins` (`mcp_server` contributions); neither old live runner (`applications/runner/src/index.ts:460-496`) nor native runner injects `mcp.json` into live sessions | `layers/core-api/settings/src/platform-actions.ts`, `applications/runner/src/index.ts:460-496`, `docs/architecture/plugins.md` | `crates/server/src/plugins.rs`, `crates/runner/src/lib.rs` | same | Both servers parse and expose `mcp.json` services in `search_plugins`; live session injection is unwired in both runners. | low |
| F46 | Plugin settings (no per-plugin settings form in old `Plugins.tsx` beyond enable/disable, reinstall/update, restore detached item, and remove) | `layers/core-ui/src/Plugins.tsx:1-334` | `applications/native/src/plugins.rs` | same | | low |

### Apps

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F47 | HTML apps made in a conversation or attached to a task appear as `MadeCard` (`"Open beside →"`, `"Open as a page"`) and open in `AppPane` docked beside the thread or task | `layers/core-ui/src/Apps.tsx:58-194`, `layers/core-ui/__e2e__/app.spec.ts:15-55` | `applications/native/src/reader/cards.rs`, `applications/native/src/work/task_box.rs` | same | Conversations and attached task documents open in the side pane. | — |
| F48 | App rendering surface & cross-platform support: inline/docked sandboxed iframe inside the app window | `layers/core-ui/src/Apps.tsx:110-194`, `layers/core-ui/src/app-frame.ts:1-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs`, `applications/native/src/pane.rs`, `applications/native/src/knowledge.rs` | same | Apps beside a page and on a document's page run inside the workspace window in a macOS `WKWebView`. Mac only, as the native app is: elsewhere it says `"App previews require macOS."`. | high |
| F49 | App sandbox isolation (double iframe / CSP blocking network, storage, popups, forms, WebRTC, mic/camera, parent DOM access while allowing local script/button state and in-page `#hash` links) | `layers/core-ui/src/app-frame.ts:1-73`, `layers/core-ui/src/app-frame.test.ts` | `crates/viewer/src/mac.rs`, `crates/viewer/src/webkit.rs` | same | | low |
| F50 | Inline HTML page detection (`isInlinePage` — decodes HTML, wraps images, rejects non-HTML) and server `app_page` title/description extraction & ref masking | `layers/core-ui/src/app-ref.ts:1-22`, `layers/core-ui/src/Apps.tsx:1-56` | `applications/native/src/inline_page.rs:1-110`, `crates/domain/src/app_page.rs` | same | | low |
| F51 | Finding an app in Find/Search opens its thread or task with the app immediately open beside it (`?app=<ref>`) | `layers/core-ui/__e2e__/app.spec.ts:75-86`, `layers/core-ui/src/app-ref.ts` | `applications/native/src/find.rs` (`app_route`), `applications/native/src/pane.rs` | same | Find opens app hits beside their conversation or task, or as their own page. | medium |

### Workflows, steps, triggers, schedules and loops

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F52 | The team list shows each workflow’s name, chain and trigger summary or Paused. Its page shows loops, Pause it and Remove this workflow. Run it now is in the step editor. | `layers/core-ui/src/Workflows.tsx:1-269`, `layers/core-ui/src/workflow-page.ts:1-121` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/words.rs` | same | — | medium |
| F53 | Editing workflows whose steps use `filter.objectId` (e.g., task-specific or object-filtered steps) | `layers/core-ui/src/Workflows.tsx:450-454,539-550`, `layers/core-ui/__e2e__/workflow.spec.ts:17-53` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | A step with `filter.objectId` opens in the step editor, is shown in words, kept and sent back untouched (10.9). Checked against the real native server. | high |
| F54 | Three starter workflow examples (`"Ship a change"`, `"Upgrade dependencies every Monday"`, `"Codex checks Claude"`) on `"or start from an example"` | `layers/core-ui/src/Workflows.tsx:129-145,270-325` | `applications/native/src/workflows.rs` | same | The three examples open and close under `or start from an example` (10.8). | high |
| F55 | New workflow starts with one Claude step. Add steps one at a time and remove any unreferenced step while another remains. | `layers/core-ui/src/Workflows.tsx:118-135,380-560` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | — | high |
| F56 | Humanized schedule editor (Every day / Every week on <weekday> / Every month on day <N> + UTC time picker) and human-readable `cronWords` display | `layers/core-ui/src/Workflows.tsx:565-670`, `layers/core-ui/src/people-page.ts:86-210` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | differs | `At a time` with often, day and UTC time; a schedule the fields cannot say is kept and shown in words (10.9). The hour and minute parts clamp digits, wrap independently and disable Save when either is empty. The clock opens two scrolling lists in `design/time.rs`. The picker differs from Chromium’s and only the 24-hour format is implemented (WF19). | high |
| F57 | Step actor picker scoped to the workflow's team (agents + humans + programs `claude`/`codex`) | `layers/core-ui/src/Workflows.tsx:470-510` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | The two programs, the team's agents, its people, and the one the step has (10.9). | medium |
| F58 | Loop authoring (`when` step state `stopped`/`done` looping back to an earlier step) and protection against removing a step referenced by another step | `layers/core-ui/src/Workflows.tsx:420-465`, `layers/core-ui/src/workflow-page.ts:85-121` | `applications/native/src/workflows.rs`, `applications/native/src/workflows/editor.rs` | same | A step can wait for any other step, back-edges too; the loop mark and the protection of a referenced step are as the old ones (10.9). | medium |
| F59 | Task detail shows workflow origin link (`"Step N of M of <workflow name>"`) and opens the workflow | `layers/core-ui/src/Shift.tsx:960-985`, `layers/core-ui/__e2e__/workflow.spec.ts:55-76` | `applications/native/src/work.rs`, `applications/native/src/work/task_page.rs`, `applications/native/src/design/page.rs` | same |  | low |
| F60 | Workflow server evaluation: cron clock (dedup across clocks/restarts, mid-tick pause, failing step doesn't starve later steps), event rules, step rules, running a step by hand through `edit_workflow` | `layers/core-api/user/src/workflow-clock.ts`, `layers/core-api/user/src/workflow-actions.ts` | `crates/server/src/clock.rs`, `crates/server/src/event_rules.rs`, `crates/server/src/step_rules.rs`, `crates/server/src/workflows.rs`, `crates/server/src/workflow_edit.rs` | same | Run it now sends the saved step id in `edit_workflow.run`. | low |

### The Loop (decisions, assumptions, done when) and run history

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F61 | `Loop` rendering of `"Decisions and assumptions"` (`reasons`) and `"Done when"` (`doneWhen`) with tallies, status glyphs, humanized labels, and stripping full/truncated UUIDs from `doneWhen.how` (`toClose`) | `layers/core-ui/src/Loop.tsx:1-160`, `layers/core-ui/src/loop.test.ts:1-41` | `applications/native/src/work.rs`, `applications/native/src/design/content.rs` | same |  | medium |
| F62 | Task `"Runs"` history auto-loaded on task detail showing agent name, `Running`/`Queued`/`Ended`, failure reason or run notes, relative time `ago(r.when)`, and `"Stop session"` button | `layers/core-ui/src/Shift.tsx:1088-1110` | `applications/native/src/work/task_box.rs` | same | Inline with agent name, state, notes, failure and time | — |

### Native-only extras

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F63 | First-start screen for creating or joining a workspace, keep awake, start at login, list of active workspaces with Stop, and keeping mutations safe to repeat after a lost connection (accepted extras per `index.md`) | none | `applications/native/src/onboarding.rs`, `applications/native/src/workspaces.rs`, `applications/native/src/design/first.rs`, `applications/native/src/send.rs`, `applications/native/src/draft.rs` | extra | Accepted differences requested by the owner (`plans/rust-parity/index.md`). | low |
| F64 | Inline team creation and team membership add/remove controls on person/agent detail | none | none | same | Team creation and membership controls are removed. | low |
| F65 | `Role` text field in profile and agent editor, and `Rule` document links on agent detail | none | none | same | The `Role` field and `Rule` links went with the old forms. | low |
| F66 | Inline `"Add criterion, reason or note"` form on task detail (adding check criterion, review criterion, decision, assumption, or note directly) | `layers/core-ui/src/Shift.tsx:1021-1042` (only `"Ask for a review"` button) | `applications/native/src/work.rs` | same | Forms removed | low |
| F67 | Extra workflow triggers (`thread.changed`, `user.changed`, state filter on `task.created`), two-step workflow remove confirmation, and direct step prompt document links in the workflow list | none | none | same | Gone with the interim screens (10.8). What the step editor offers is 10.9. | low |
| F68 | Extra follow events (`thread.changed`, `user.changed`) | none | `applications/native/src/workflows/words.rs` | same | Gone with the interim screens (10.8). The words for these two events are the old page's (`people-page.ts`). The People and Plugins search boxes are gone. | low |

---

## Test scenario coverage

Every old unit, component and E2E test of this area and the Rust test that proves it. `words` =
`applications/native/src/page_words_tests.rs`, `team` / `person` / `dialogs` =
`applications/native/src/people/{team,page,dialogs}_tests.rs`, `plugins` =
`applications/native/src/plugins/page_tests.rs`, `flow` / `editor` =
`applications/native/src/workflows/{page,editor}_tests.rs`.

The old unit tests of `people-page`, `plugin-page`, `workflow-page` and `agent-state-label` call pure
functions; `words` `every_recorded_answer_of_the_old_app_is_given_again` replays answers recorded
from that code.

| Old test | Rust test |
|---|---|
| `people-page.test.ts`: crew grouping | words `a_team_lists_each_person_with_their_agents_you_last_and_no_runs`; `crates/server/tests/server/directory.rs` |
| `people-page.test.ts`: schedules in words and back | words `a_reason_at_a_time_reads_in_words` |
| `people-page.test.ts`: an agent's lists, what waits, what was started, what an agent does now | words `an_agents_list_is_its_unfinished_parts_and_what_it_finished_today`, `what_waits_on_a_person_and_the_line_that_counts_it`, `what_a_person_started_with_whose_it_is_and_how_far`, `a_task_an_agent_made_in_your_own_conversation_is_yours`, `what_an_agent_does_now` |
| `people-page.test.ts`: move here, who may take, who it works for, default runner | words `the_move_here_button_and_its_refusal`, `who_may_take_an_agent`, `an_agents_box_says_who_it_works_for_and_who_runs_a_teams_agents`; person `an_agent_held_elsewhere_can_be_moved_here` |
| `people-page.test.ts`: report address, start rows, next run, follow choices | words `a_bug_report_is_filled_in_with_the_version_and_system`, `an_agent_starts_on_two_fixed_reasons_then_its_steps`, `the_next_run_is_the_soonest_scheduled_step_of_a_running_workflow`, `a_task_being_done_is_a_choice_of_its_own`, `a_person_is_offered_no_state_and_nothing_they_have` |
| `agent-state-label.test.ts` | words `every_recorded_answer_of_the_old_app_is_given_again` (all 16 inputs) |
| `folder-section.test.tsx` | person `a_folder_is_linked_from_the_macs_question_and_unlinked`, `another_persons_agent_shows_its_folders_and_nothing_to_press`, `a_link_nothing_answers_says_so`, `a_runs_page_says_where_runs_are_seen_and_links_its_folders`; `crates/runner/src/folders.rs`. The old browser-only message has no native case. |
| `this-app-section.test.tsx` | words `a_shared_workspace_is_named_by_its_server`; person `report_a_problem_opens_the_old_address`, `your_box_holds_its_parts_in_the_old_order` |
| `plugin-page.test.ts` | words `an_installed_plugin_lists_what_it_added_and_what_the_team_changed`, `a_plugin_not_installed_says_what_installing_adds`, `a_switched_off_plugin_pauses_its_agents`, `how_long_ago` |
| `workflow-page.test.ts` | words `a_loop_a_trigger_and_the_steps_in_one_line`, `a_step_says_when_it_starts`; flow `a_page_shows_its_team_state_and_steps`, `a_teams_list_says_each_workflows_steps_and_what_starts_it` |
| `loop.test.ts` | `applications/native/src/design/content_tests.rs` `done_when_evidence_is_shown_without_ids`, `ids_are_stripped_as_the_old_pattern_stripped_them` |
| `people.spec`: team pages list people, agents and plugins | team `a_team_lists_its_people_with_their_agents_its_runner_and_its_plugins` |
| `people.spec`: editing an agent; pausing says so | dialogs `editing_an_agent_saves_what_it_does_and_its_discipline`, `pausing_an_agent_and_letting_it_work_are_on_its_page` |
| `people.spec`: a new reason opens its document | dialogs `an_agents_reasons_are_listed_added_and_their_document_opens` |
| `people.spec`: adding an agent; writing its instructions | dialogs `adding_someone_asks_who_they_work_for_and_opens_their_page`; person `an_agent_with_nothing_and_no_instructions_says_so_and_has_them_written` |
| `people.spec`: notification and appearance changes are kept | person `a_switch_sends_the_change_and_shows_what_the_server_then_says`, `pressing_a_look_repaints_at_once_and_is_kept_for_this_workspace` |
| `people.spec`: the bell's link opens the dialog on your page | dialogs `your_address_asks_for_what_you_are_told_about`; `sidebar_bell_tests.rs` `an_empty_list_says_so_and_the_footer_leads_to_what_you_are_told_about` |
| `people.spec`: run rows are not agents; a run's page | words `a_team_lists_each_person_with_their_agents_you_last_and_no_runs`; person `a_run_only_says_where_runs_are_seen` |
| `people.spec`: opening what a notification is about reads it | `sidebar_bell_tests.rs` `opening_something_reads_what_you_were_told_about_it_and_what_arrives_after` |
| `plugins.spec`: what Team habits lists; its agent's page says where it came from | plugins `a_teams_box_opens_the_page_which_lists_what_the_plugin_added_and_changed`; person `an_agents_page_says_what_it_does_now_and_how_it_is_set_up` |
| `plugins.spec`: put the version back; switch off and on | plugins `switching_and_putting_the_version_back_send_the_press_and_read_again`; words `a_switched_off_plugin_pauses_its_agents`; `crates/server/tests/server/install.rs` |
| `plugins.spec`: remove, then Undo | plugins `remove_goes_to_the_team_where_undo_switches_it_on_again` |
| `plugins.spec`: install a bundled plugin; add one from a folder | plugins `install_takes_the_page_of_the_new_plugin_in_place_of_this_one`, `each_source_is_sent_as_typed_and_the_added_plugin_opens`; `crates/server/tests/plugin_sources.rs` |
| `workflow.spec`: saving prompts keeps triggers | editor `a_prompt_saved_on_each_kind_of_step_keeps_its_trigger` |
| `workflow.spec`: an example's trigger can change | flow `an_example_just_made_shows_its_loop_and_when_each_step_starts`; editor `a_time_replaces_a_loop_and_its_mark` |
| Every address of the area: a link, Back, Forward | `applications/native/src/navigation.rs` `links_open_the_screen_their_address_names`; `route_tests.rs`. A restart opens `/conversations` in both apps (B9) |

`app-frame`, `app-ref` and `app.spec` belong to the apps rows (F47-F51): `crates/viewer/src/webkit.rs`,
`applications/native/src/route_tests.rs`, `pane_tests.rs`. There is no old test of follows beyond the
ones above. The link from a task (`Step N of M of <workflow>`) is
`applications/native/src/work/page_tests.rs` `the_workflow_line_names_a_removed_step_and_opens_the_workflow`.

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
