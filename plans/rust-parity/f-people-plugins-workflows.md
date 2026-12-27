# F — People, teams, plugins, apps, workflows and your page

## Summary

- Linked agent folders are never mounted into agent session working directories, and program runs (`Claude for Pat`, `Codex for Pat`) cannot open a page or link folders; native runner also ignores saved agent `modelId` / `modelOptions` when launching harnesses.
- There is no unified "Your page", no Appearance/Looks choice (dark mode is hardcoded off), no "This app" / version / "Report a problem" section, and no Team page (crew grouping, live stand, per-team workflows/plugins, and Work's "The team ›" link are absent).
- HTML apps made in conversations or attached to tasks cannot be opened from those threads or tasks ("Metadata only"); those that do open run beside the page, on macOS only.
- Workflow editing blocks any workflow with a `filter.objectId` step as read-only, drops the 3 starter examples, cannot add multiple steps before saving or remove step 1, exposes raw cron/event/UUID strings, and drops loop badges and chain summaries.
- Human users cannot edit their own `discipline`; person and agent pages drop "Waiting for …", live session/next-run stand, clickable "On now"/"Started by" work lists, plugin provenance, memory count, direct Pause, and 2-person DM reuse, while Loop display no longer strips UUIDs from `doneWhen.how`.

---

## Results

### Teams

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F1 | Dedicated Team screen (`/teams/:name`) with breadcrumbs and Work header link `"The team ›"` | `layers/core-ui/src/People.tsx:166-399`, `layers/core-ui/src/Sidebar.tsx:909-917` | `applications/native/src/people.rs:956-995` | missing | No team screen or `"The team ›"` link from Work. Teams appear only as flat text blocks (`"Team: <name>"`, `"Members: …"`) at the bottom of People. | high |
| F2 | Team member grouping: each person (you last) with their owned agents, then `"Also here · works for the whole team"` for unowned team agents | `layers/core-ui/src/People.tsx:249-292`, `layers/core-ui/src/people-page.ts:62-84` | `applications/native/src/people.rs:930-955` | differs | Native lists all people and agents in one flat alphabetical list (`people` search) with `<name> · <kind> · <discipline/role>`, no crew/owner grouping, and no `"you last"` rule. Ready (T-b4nwnn), no screen yet: `people/words.rs` `crew_of`, `count_words`. | medium |
| F3 | Live team list stand per person (`"Waiting for N"`, `"N started"`, `"All clear"`) and per agent (`"Working on …"` + running/waiting indicator, `"On N things"`, `"Paused"`, `"Free"`) | `layers/core-ui/src/People.tsx:130-163`, `layers/core-ui/src/people-page.ts:375-425` | `applications/native/src/people.rs:930-955` | missing | Native list rows show only name, kind, and discipline/role; no live stand, running dot, waiting count, or paused state in the directory list. Ready (T-b4nwnn), no screen yet: `person_stand`, `waiting_jobs`, `agent_stand`, `running_of`, `asking`. The old stands are these sentences; it has no "N started" or "All clear". | medium |
| F4 | Hide retired users, `role === "system"`, and `run === true` rows from team/people list | `layers/core-ui/src/people-page.ts:69-70` | `applications/native/src/people.rs:146-163`, `crates/server/src/directory.rs:116-127` | same | `people/words.rs` `crew_of` hides retired people and runs the same way (T-b4nwnn). | low |
| F5 | `"Runs its agents"` default runner picker on the team (local: `"Your computer"` / `"Nobody yet"`; shared: list of team humans; updates team `defaultRunnerUserId`) | `layers/core-ui/src/People.tsx:314-354`, `layers/core-ui/src/people-page.ts:482-492` | `applications/native/src/people.rs:961-994`, `applications/native/src/defaults.rs:110-160` | differs | Native exposes `"Set default runner"` inside each team card on People (human-only, saves via `edit_team`), but uses `"Default runner: None"` instead of `"Nobody yet"` / `"Your computer"`, falls back to raw user ID if not in filtered rows, and has no dedicated team page header context. | low |
| F6 | `"Add someone to <team>"` button creates an agent in that team | `layers/core-ui/src/People.tsx:218-235` | `applications/native/src/people.rs:1011-1015`, `applications/native/src/settings.rs:342-505` | differs | Native has `"New agent"` at the top of People with a team selector (when multiple teams exist) rather than a team-scoped button; `"New agent"` is shown only to humans. | low |
| F7 | Team screen embeds that team's Workflows list (including `"or start from an example"`) and team Plugins box (`"Plugins · N installed"`) | `layers/core-ui/src/People.tsx:294-312`, `layers/core-ui/src/Workflows.tsx:129-145` | `applications/native/src/routines.rs:390-450`, `applications/native/src/plugins.rs:1190-1270` | differs | Workflows (`Routines`) and `Plugins` are separate top-level screens, not embedded on a team page; Plugins has a team filter pill row while Routines lists all visible teams together without a team filter. | medium |
| F8 | Start a hosted team conversation from a team entry | `layers/core-ui/src/People.tsx:223-233` | `applications/native/src/people.rs:985-994` | differs | Native supports `"Start team conversation"` with optional guest picks from the People team block (`people.rs:985-994`), whereas old opens a team conversation or navigates from the team page. | low |

### Your page, appearance and this app

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F9 | Unified `"You"` page (`/people/me`) from sidebar footer `"You · N waiting for you"`, combining Waiting for you, Started by you, Edit profile, Notifications + follow counts, About you, This app, and Looks | `layers/core-ui/src/Sidebar.tsx:1174-1186`, `layers/core-ui/src/People.tsx:862-1126` | `applications/native/src/you.rs`, `applications/native/src/follows.rs`, `applications/native/src/people.rs` | differs | Native splits these across `You` (only the asks/reviews queue `"All requests"`), the bell (notifications), a follow settings screen, and `People` (your profile card). There is no unified personal page. | high |
| F10 | Appearance / Looks setting (`"Light"`, `"Dark"`, `"Like this computer"`) saved in `localStorage` (`hyperidle.look`), setting `data-look`, and reacting to system `prefers-color-scheme` | `layers/core-ui/src/looks.ts:1-65`, `layers/core-ui/src/People.tsx:1106-1125` | `applications/native/src/main.rs:248`, `applications/native/src/onboarding.rs:826` | missing | No appearance setting and no dark theme. Light paper colors (`0xf7f5ef`, `0x282622`) are hardcoded. | high |
| F11 | `"This app"` section showing workspace mode (`"Running on this computer"` vs `"Connected to a shared workspace"`), app version (`v<version>`), and `"Report a problem"` link with prefilled GitHub issue URL (`title`, `labels=bug`, `body` with version & mode) | `layers/core-ui/src/People.tsx:546-578`, `layers/core-ui/src/people-page.ts:499-515` | none | missing | Completely absent from the native app. | medium |
| F12 | Human profile editing (`name`, `discipline`, `bio`) via `"Edit profile"` / `"Save"` | `layers/core-ui/src/Setup.tsx:419-489`, `layers/core-ui/src/People.tsx:1010-1030` | `applications/native/src/settings.rs:270-272,462-505` | differs | Native lets you edit your own `name`, `role` (extra), and `bio`, but guards `discipline` with `if self.agent` / `if p.agent`, so humans cannot edit their own `discipline`. No `<datalist>` autocomplete from existing `disciplinesOf`. | high |
| F13 | `"About you"` / `"About <name>"` showing bio, discipline, email, and teams | `layers/core-ui/src/People.tsx:1087-1104` | `applications/native/src/people.rs:825-875` | differs | Native shows name, kind, role, discipline, status, teams, and bio, but never shows email on a person's page (and `profile.rs` omits `email` from public fields unless own/matching). | low |
| F14 | `"How it works"` / `"What you do"` identity document section on your own or another person's page, with `"Start it"` / `"Edit"` when missing | `layers/core-ui/src/People.tsx:793-815`, `layers/core-ui/src/People.tsx:1045-1070` | `applications/native/src/people.rs:878-890`, `applications/native/src/profiles.rs:14-63` | differs | Native opens existing `"Instructions"` (and `"Rule"`/`"Skill"`/`"Document"`) via Knowledge and lets you create missing `"Instructions"` for yourself or agents you can edit (`profiles.rs:50-63`), but calls it `"Instructions"` rather than `"What you do"` / `"How it works"`. | low |

### A person's page

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F15 | `"Waiting for <first>"` section listing open questions and reviews waiting on that person, clickable to the thread/task | `layers/core-ui/src/People.tsx:748-770`, `layers/core-ui/src/people-page.ts:340-374` | `applications/native/src/people.rs:825-915` | missing | Person detail in native has no `"Waiting for …"` section at all (only your own asks appear on the separate `You` screen). Ready (T-b4nwnn), no screen yet: `waiting_jobs`. | high |
| F16 | `"Started by <first>"` section listing clickable unfinished root tasks started by the person or in threads they initiated (`askedIn`), showing owner and `"N of M done"` progress | `layers/core-ui/src/People.tsx:772-791`, `layers/core-ui/src/people-page.ts:380-405` | `applications/native/src/people.rs:265-296,861-870` | differs | Native shows a flat, non-clickable `"Work"` text list of up to 100 `startedBy` tasks as `<title> · <raw state>`, including done/killed tasks and subtasks, without `askedIn` thread tasks, owner name, or child completion counts. Ready (T-b4nwnn), no screen yet: `started_jobs`, `started_by`, `first_names`. | high |
| F17 | `"Open conversation"` with a person reuses an existing 2-person direct thread and displays `"You last talked <age>"` | `layers/core-ui/src/People.tsx:956-975` | `applications/native/src/people.rs:850-858` | differs | Native `"Start conversation"` always opens a new conversation composer prefilled with that person instead of reusing an existing 2-person direct thread, and never shows `"You last talked <age>"`. Ready (T-b4nwnn), no screen yet: `direct_thread`, `last_talked`. | high |
| F18 | Person page shows their owned agents (`"<first>'s agents"`) with live stand and click-through | `layers/core-ui/src/People.tsx:980-1002` | `applications/native/src/people.rs:825-915` | missing | Native person detail does not list the agents owned by that human. | medium |
| F19 | Server profile visibility (`get_user` / `search_users`): excludes private fields (`apiKey`, secrets) for other users; returns own/team visibility rules | `layers/core-api/user/src/actions.ts`, `framework/domain-model/src/actions/user.ts` | `crates/server/src/profile.rs`, `crates/server/src/directory.rs` | same | | low |

### An agent's page, runner, folders and model

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F20 | Linked agent folders are mounted into every agent session working directory (git repos as `agent/<space>/<workingFolder>` worktrees; plain folders as symlinks; clean worktrees removed on task done/killed) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1051`, `applications/runner/src/index.ts:494`, `docs/objects/folders.md` | `crates/runner/src/mounts.rs`, `crates/runner/src/worker.rs`, `crates/runner/src/worker/cleanup.rs` | same | Branch deletion is narrower: see I59 | low |
| F21 | Program run pages (`Claude for Pat`, `Codex for Pat`, `u.run === true`) open a run page showing `"Runs appear on tasks and in conversations."` and allow linking/unlinking folders | `layers/core-ui/src/People.tsx:523-534`, `docs/objects/folders.md` | `applications/native/src/people.rs:206`, `crates/runner/src/spaces.rs:150-154` | missing | Native returns `PERSON_UNAVAILABLE` for `run == true` in `people.rs`, and `crates/runner`'s `validate_agent` explicitly rejects `run == true` for `folder_list`, `folder_add`, and `folder_remove`. | high |
| F22 | Agent `modelId` / `modelProvider` / `modelOptions` applied when runner launches the harness (`--model {{model}}`) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1136` | `crates/runner/src/lib.rs:530-532`, `crates/runner/src/lib.rs:171-197`, `crates/runner/src/lib.rs:911-913` | same | See I8, I9 | high |
| F23 | Folder linking controls: list folders in name order, show `(git)` badge and `"missing"` state, `"Link a folder"` native picker, `"Unlink"`, reserved/invalid name rejection | `layers/core-ui/src/People.tsx:460-520`, `layers/core-ui/src/folder-section.test.tsx` | `applications/native/src/device.rs:280-430`, `crates/runner/src/folders.rs:45-190` | differs | Core folder list/add/remove/git/missing/reserved-name rules match on runner and UI, except native requires clicking `"Runner and folders"` first instead of loading inline on the agent page, and lacks `viewerMayTake` gating before showing the controls (see F28). | medium |
| F24 | Agent live state label (`"Working"`, `"Idle"`, `"Paused"`) and stand line (running session task/duration, next scheduled run `"Next run …"`) | `layers/core-ui/src/agent-state-label.ts:1-16`, `layers/core-ui/src/people-page.ts:406-440`, `layers/core-ui/src/People.tsx:705-745` | `applications/native/src/people.rs:825-880` | missing | Native shows raw status (`active`/`paused`) only; no `"Working"`/`"Idle"`/`"Paused"` label, no live running session duration, and no `"Next run …"` countdown. Ready (T-b4nwnn), no screen yet: `state_label`, `agent_stand`, `next_run`. | high |
| F25 | Agent `"On now"` clickable list (needs-first order) + collapsible `"N more, done today"` | `layers/core-ui/src/People.tsx:748-791`, `layers/core-ui/src/people-page.ts:310-339` | `applications/native/src/people.rs:265-296,861-870` | differs | Native dumps up to 100 owned tasks as non-clickable `<title> · <raw state>` text without needs-first ordering or a `"done today"` collapse. Ready (T-b4nwnn), no screen yet: `agent_jobs` (with done today). | high |
| F26 | Agent provenance & facts: `"Agent · works for <owner>"` / `"Agent · works for the whole team"`, unassigned nudge, `"Came with the plugin <name>"` clickable link, `"Skill · <title>"`, `"Memory · N notes"` | `layers/core-ui/src/People.tsx:715-740,816-860`, `layers/core-ui/src/people-page.ts:468-480` | `applications/native/src/people.rs:825-890`, `applications/native/src/profiles.rs:14-30` | differs | Native hides owner line, unassigned nudge, plugin provenance link, and memory note count. Skill links are labeled generically `"Skill"` instead of `"Skill · <title>"`. Ready (T-b4nwnn), no screen yet: `facts`, `assignment`, `plugin_of`, `Own::rows`. | medium |
| F27 | Direct `"Pause"` / `"Let it work"` button on the agent page header | `layers/core-ui/src/People.tsx:725-735` | `applications/native/src/settings.rs:515-545` | differs | Native buries `"Pause agent"` / `"Resume agent"` inside `"Edit <agent>"` instead of placing it directly on the agent page, and uses different labels. | medium |
| F28 | Runner assignment (`"Runs on <name>'s computer"` / `"Runs on your computer"` / `"Not running on any computer yet"`), `"Move here"` / `"Run on this computer"` button, `viewerMayTake` permission check, and auto-refresh on window focus | `layers/core-ui/src/People.tsx:580-665`, `layers/core-ui/src/people-page.ts:442-466` | `applications/native/src/device.rs:180-340`, `applications/native/src/people.rs:895-912` | differs | Native requires manually clicking `"Runner and folders"` to load runner status, shows the button and `"Edit <agent>"` even for agents owned by another user (failing only on server refusal), uses `"Run here"` instead of `"Move here"` / `"Run on this computer"`, and does not refresh runner status on window focus. Ready (T-b4nwnn), no screen yet: `viewer_may_take`, `runner_button`, `move_here_problem`. | medium |
| F29 | Agent edit form: name, discipline (with autocomplete), bio, program (`claude`/`codex`), owner (`"Just for me"` vs `"Whole team"`), instructions doc | `layers/core-ui/src/Setup.tsx:310-490`, `layers/core-ui/src/People.tsx:1140-1272` | `applications/native/src/settings.rs:342-555` | differs | Native supports name, discipline, bio, program (`claude`/`codex`), and owner (`Just for me` / `Whole team`) plus extra `role` field, but has no discipline autocomplete, no `modelId`/`modelProvider` selector, and no inline instructions editor on creation (instructions doc is created/opened separately via Knowledge). | medium |
| F30 | Agent `"Starts working when"` section: always shows the 2 fixed built-in rows (`"Someone assigns it a task"`, `"Someone mentions it in a conversation"`) plus workflow triggers; `"Add one"` opens `StartDialog` (event or Day/Week/Month UTC schedule) and creates+opens the prompt document in edit mode | `layers/core-ui/src/People.tsx:860-955`, `layers/core-ui/src/people-page.ts:517-533` | `applications/native/src/people.rs:910-925`, `applications/native/src/defaults.rs:162-188` | differs | Native requires clicking `"Open <name> routines"` to load routines, omits the 2 fixed built-in rows, shows raw event/cron strings, and `"Add routine"` jumps to the Workflows authoring form instead of `StartDialog` + auto-opening a prompt doc in edit mode. | high |
| F31 | Agent permissions & safety boundaries: server enforces owner/team edit rights, single-team invariant for agents, non-empty name, atomic `edit_user` | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/actions.ts` | `crates/server/src/user_edit.rs`, `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs` | same | | low |

### Notifications and follows

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F32 | Sidebar notification bell with live unread badge, popover list, and footer link to notification settings (`/people/me?open=start`) | `layers/core-ui/src/Sidebar.tsx:1100-1172` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | Bell with live count, list over the page and footer link. Follow settings (pause, resume, `Notify me`) are kept as a plain screen at the footer link `/people/me?open=start` until piece 10 builds the real page | medium |
| F33 | Clicking a notification navigates to its source object (`thread`, `task`, `document`, `user`) | `layers/core-ui/src/Sidebar.tsx:1135-1155` | `applications/native/src/sidebar/bell.rs`, `applications/native/src/design/nav.rs`, `applications/native/src/design/surfaces.rs` | same | All four kinds open, people included | medium |
| F34 | Auto-mark notification read when opening a thread, task, or document | `layers/core-ui/src/App.tsx`, `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Shift.tsx` | `applications/native/src/sidebar.rs` (`read_open_page`) | same | Threads, tasks, documents and people | low |
| F35 | Personal notification preference switches (`EVENT_CHOICES` / `PERSON_REASONS`: mentioned, assigned a task, review requested, question asked) plus per-object follow list & counts | `layers/core-ui/src/People.tsx:1032-1085`, `layers/core-ui/src/people-page.ts:50-60` | `applications/native/src/follows.rs` | differs | Plain interim screen reached by the bell's footer link, not yet on your page: allows toggling and adding the 4 core events plus extra `thread.changed` and `user.changed`, as a flat follow list without grouped switches or summary counts. | low |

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
| F41 | Plugins list screen (`/plugins`) with team scope, installed vs available sections, humanized plugin names (`"Team habits"`), summary stand (`"3 agents · 2 skills"`), and Install / Switch off / Remove actions | `layers/core-ui/src/Plugins.tsx:1-165`, `layers/core-ui/src/plugin-page.ts:1-110` | `applications/native/src/plugins.rs:1180-1355` | differs | Native shows all plugins in one flat catalog with a team selector and search input; displays raw manifest `name`/ID without `pluginName` humanization or stand summary counts, and lacks a dedicated per-plugin detail route. Ready (T-b4nwnn), no screen yet: `plugins/words.rs` `plugin_name`, `line`, `for_team`. The old catalog names already use `plugin_name`. | medium |
| F42 | Per-plugin detail page (`/plugins/:id?team=<Team>`) with grouped sections (Agents with `what` & `comes` clickable to `/people/:id`, Skills, Reasons to start, Services), `"Installed <date> by <name>"`, `"Changed by the team"` (`detachedBy` + `agoWords`), `"Put the plugin's version back"`, `"Switch off"`/`"Switch on"`, and `"Remove"` → team page with `"Undo"` banner | `layers/core-ui/src/Plugins.tsx:166-334`, `layers/core-ui/src/plugin-page.ts:111-233` | `applications/native/src/plugins.rs:950-1355` | differs | Native expands contributions inline on the catalog screen rather than on a detail page; contributed agents are not clickable to open their page; omits `installedAt`/`installedBy`, `detachedBy`/`detachedAt`, installed agent `what` description, and grouped section headings; `"Undo"` restores the prior state (`Disable` if it was disabled) instead of always re-enabling. Ready (T-b4nwnn), no screen yet: `plugins/words.rs` `page`, `ago_words`. | high |
| F43 | Install plugin from bundled catalog, local folder, zip archive, or git URL; shared servers allow bundled plugins only | `layers/core-ui/src/Plugins.tsx:70-120`, `docs/architecture/plugins.md` | `applications/native/src/plugins.rs:1215-1260`, `crates/server/src/plugin_edit.rs`, `crates/server/src/plugin_files.rs` | same | | low |
| F44 | Reinstall / update plugin preserves team-detached edits and retires stale untouched items; restore puts plugin's version back (`restore_plugin_item`); disable/enable/remove lifecycle | `layers/core-ui/src/Plugins.tsx:220-295`, `docs/architecture/plugins.md` | `crates/server/src/plugin_edit.rs`, `applications/native/src/plugins.rs:1020-1170` | same | | low |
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
| F52 | Workflows list showing humanized name, trigger summary (`cronWords` / humanized event), `"Claude → Codex → Finn"` chain summary, `"↺ Back to 1 when stopped"` loop badge, Run now, Switch off/on, and Remove | `layers/core-ui/src/Workflows.tsx:1-269`, `layers/core-ui/src/workflow-page.ts:1-121` | `applications/native/src/routines.rs:390-570` | differs | Native displays raw cron strings, raw event names, and raw user/agent UUIDs in trigger/step lines; has no `"A → B → C"` chain summary and no `"↺ Back to 1 when stopped"` loop badge. Ready (T-b4nwnn), no screen yet: `routines/words.rs` `workflow_row`, `steps_line`, `loop_words`, `starts_words`, `workflow_examples`. Old lists already say schedules and events in words. | medium |
| F53 | Editing workflows whose steps use `filter.objectId` (e.g., task-specific or object-filtered steps) | `layers/core-ui/src/Workflows.tsx:450-454,539-550`, `layers/core-ui/__e2e__/workflow.spec.ts:17-53` | `applications/native/src/authoring.rs:73-93`, `applications/native/src/routines.rs:479-484` | differs | Native `parse_editable` rejects any step filter containing `objectId`, marking the whole workflow `"Complex workflow (read-only here)"` and blocking all edits. | high |
| F54 | Three starter workflow examples (`"Ship a change"`, `"Upgrade dependencies every Monday"`, `"Codex checks Claude"`) on `"or start from an example"` | `layers/core-ui/src/Workflows.tsx:129-145,270-325` | none | missing | Native has no workflow examples or template picker. | high |
| F55 | Create a multi-step workflow before saving, and remove any unreferenced step (including step 1 when more than 1 step exists) | `layers/core-ui/src/Workflows.tsx:380-560` | `applications/native/src/authoring.rs:503-506,820` | differs | Native `"New one-step workflow"` cannot add a second step until after saving, and `chain-remove` only iterates `e.tail`, making step 1 impossible to remove. | high |
| F56 | Humanized schedule editor (Every day / Every week on <weekday> / Every month on day <N> + UTC time picker) and human-readable `cronWords` display | `layers/core-ui/src/Workflows.tsx:565-670`, `layers/core-ui/src/people-page.ts:86-210` | `applications/native/src/authoring.rs:640-715` | differs | Native requires typing a raw 5-field cron expression (`"Schedule (cron)"`) and displays raw cron text everywhere. Ready (T-b4nwnn), no screen yet: `routines/words.rs` `cron_of`, `cron_words`. The editor still asks for raw cron. | high |
| F57 | Step actor picker scoped to the workflow's team (agents + humans + programs `claude`/`codex`) | `layers/core-ui/src/Workflows.tsx:470-510` | `applications/native/src/authoring.rs:251` | differs | Native lists all workspace users/agents in the actor picker instead of scoping to the workflow's team, allowing cross-team choices that the server later rejects. | medium |
| F58 | Loop authoring (`when` step state `stopped`/`done` looping back to an earlier step) and protection against removing a step referenced by another step | `layers/core-ui/src/Workflows.tsx:420-465`, `layers/core-ui/src/workflow-page.ts:85-121` | `applications/native/src/authoring.rs:420-480,820-850` | differs | Native preserves existing loops (such as `Ship a change`) and blocks removing referenced steps, but has no UI control to add/edit a back-edge loop on a workflow step and no loop indicator badge. | medium |
| F59 | Task detail shows workflow origin link (`"Step N of M of <workflow name>"`) and opens the workflow | `layers/core-ui/src/Shift.tsx:960-985`, `layers/core-ui/__e2e__/workflow.spec.ts:55-76` | `applications/native/src/work.rs`, `applications/native/src/work/task_page.rs`, `applications/native/src/design/page.rs` | same |  | low |
| F60 | Workflow server evaluation: cron clock (dedup across clocks/restarts, mid-tick pause, failing step doesn't starve later steps), event rules, step rules, `run_workflow`, `edit_workflow` | `layers/core-api/user/src/workflow-clock.ts`, `layers/core-api/workflow/` | `crates/server/src/clock.rs`, `crates/server/src/event_rules.rs`, `crates/server/src/step_rules.rs`, `crates/server/src/workflows.rs`, `crates/server/src/workflow_edit.rs` | same | | low |

### The Loop (decisions, assumptions, done when) and run history

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F61 | `Loop` rendering of `"Decisions and assumptions"` (`reasons`) and `"Done when"` (`doneWhen`) with tallies, status glyphs, humanized labels, and stripping full/truncated UUIDs from `doneWhen.how` (`toClose`) | `layers/core-ui/src/Loop.tsx:1-160`, `layers/core-ui/src/loop.test.ts:1-41` | `applications/native/src/work.rs`, `applications/native/src/design/content.rs` | same |  | medium |
| F62 | Task `"Runs"` history auto-loaded on task detail showing agent name, `Running`/`Queued`/`Ended`, failure reason or run notes, relative time `ago(r.when)`, and `"Stop session"` button | `layers/core-ui/src/Shift.tsx:1088-1110` | `applications/native/src/work/task_box.rs` | same | Inline with agent name, state, notes, failure and time | — |

### Native-only extras

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F63 | First-start screen for creating or joining a workspace, keep awake, start at login, list of active workspaces with Stop, and keeping mutations safe to repeat after a lost connection (accepted extras per `index.md`) | none | `applications/native/src/onboarding.rs`, `applications/native/src/workspaces.rs`, `applications/native/src/people.rs`, `applications/native/src/plugins.rs`, `applications/native/src/routines.rs`, `applications/native/src/follows.rs` | extra | Accepted differences requested by the owner (`plans/rust-parity/index.md`). | low |
| F64 | Inline team creation and team membership add/remove controls on person/agent detail | none | `applications/native/src/people.rs:891-912`, `applications/native/src/teams.rs:1-204` | extra | Old `core-ui` has no team creation or team-membership editor on user pages after first start. | low |
| F65 | `Role` text field in profile and agent editor, and `Rule` document links on agent detail | none | `applications/native/src/settings.rs:466`, `applications/native/src/profiles.rs:14` | extra | Old `Setup.tsx` / `People.tsx` edit only name, discipline, bio, program, and owner; old UI does not surface separate `Rule` doc buttons. | low |
| F66 | Inline `"Add criterion, reason or note"` form on task detail (adding check criterion, review criterion, decision, assumption, or note directly) | `layers/core-ui/src/Shift.tsx:1021-1042` (only `"Ask for a review"` button) | `applications/native/src/work.rs` | same | Forms removed | low |
| F67 | Extra workflow triggers (`thread.changed`, `user.changed`, state filter on `task.created`), two-step workflow remove confirmation, and direct step prompt document links in the workflow list | none | `applications/native/src/authoring.rs:8-20`, `applications/native/src/routines.rs:487-546` | extra | Old workflow editor has fewer event types, deletes without a two-step inline confirm, and shows prompt links inside the step editor rather than on the list row. | low |
| F68 | Search input boxes on People and Plugins screens, and extra follow events (`thread.changed`, `user.changed`) | none | `applications/native/src/people.rs`, `applications/native/src/plugins.rs`, `applications/native/src/follows.rs` | extra | Not present in the old app UI. | low |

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
| `runnerButtonState`: computes `"Move here"` / `"Run on this computer"` / `"Running here"` / `"Offline"` states | `applications/native/src/page_words_tests.rs` `the_move_here_button_and_its_refusal` | Rules covered; no screen yet. |
| `applyMoveHereResult`: updates runner state optimistically/safely after take | `applications/native/src/page_words_tests.rs` `the_move_here_button_and_its_refusal` | Rules covered; no screen yet. |
| `viewerMayTake`: allows taking own agent or unowned team agent, denies another human's agent | `applications/native/src/page_words_tests.rs` `who_may_take_an_agent` | Rule covered; `device.rs` does not ask it yet. |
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
| `folder-section.test.tsx`: renders linked folders with `(git)` and missing indicators, links a folder via picker, unlinks a folder, handles errors | `crates/runner/src/folders.rs:198,223,266,304`; `applications/native/src/device.rs:580` `rune_ui_device_lifecycle_picker_unlink_and_stale_callbacks` | Covered for runner folder ops and native picker/unlink UI (excluding program runs). |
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
| `workflow-page.test.ts`: builds `"Claude → Codex → Finn"` chain summary, detects back-edge loop (`"↺ Back to 1 when stopped"`), identifies referenced steps | `applications/native/src/page_words_tests.rs` `a_loop_a_trigger_and_the_steps_in_one_line` | Rules covered; no screen yet. |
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
| Edit a workflow whose steps include `filter: { objectId, state }`, preserving filter on save | `applications/native/src/authoring.rs:1417` `refuses_complex_and_requires_exact_saved_result`; `applications/native/src/routines.rs:922` | Inverted: native tests explicitly assert `filter.objectId` workflows are refused as read-only (`"Complex workflow (read-only here)"`). |
| Start a workflow run, open resulting task, and follow `"Step N of M of <workflow>"` link back to workflow | `crates/server/tests/workflows.rs:52`; `crates/server/tests/workflow_edit.rs:6,121`; `applications/native/src/routines.rs:654`; `applications/native/src/work/page_tests.rs` (`a_whole_task_says_where_it_stands`, `the_workflow_line_names_a_removed_step_and_opens_the_workflow`) | Server workflow run + UI `run_workflow` + task-page `"Step N of M of <workflow>"` / `"A removed step of <workflow>"` link tested; no single E2E test chaining run → task → workflow. |

### `layers/core-ui/__e2e__/app.spec.ts`

| Old E2E scenario | Rust test covering same scenario | Notes |
|---|---|---|
| HTML app document made in a thread shows `MadeCard` and opens in `AppPane` beside the thread | none | Native rejects HTML documents in threads (`task.rs:653-656`). |
| HTML app document attached to a task opens in `AppPane` beside the task | `work/task_box_tests.rs` (`what_is_attached_opens_where_the_old_app_opens_it`) | Opens beside the task from the box |
| Interactive controls inside the app work without leaking network, storage, or parent access | `crates/viewer/src/webkit.rs:2` `verify` | Covered on macOS when `HYPERIDLE_TEST_WEBKIT=1` is set. |
| HTML message app opens from a conversation message | `applications/native/src/pane_tests.rs` `a_task_and_a_message_run_their_page`, `applications/native/src/reader.rs` `an_app_message_opens_the_pane_only_for_the_person_it_was_drawn_for` | Covered (beside the conversation; no card). |
| HTML document opens from Knowledge | `applications/native/src/knowledge.rs:1341,1581,1922,1989` | Covered (opens in separate macOS `NSWindow`). |
| HTML brief opens from a task description | `applications/native/src/pane_tests.rs` `a_task_brief_opens_beside_the_task_which_stays_scrolled` | Covered (opens beside the task from `Preview task brief`; no card). |
| Search in Find for an app opens the thread/task with the app open beside it | `applications/native/src/find.rs` `rune_find_back_focus_and_denial_across_categories` | Covered. |

---

## What was not covered

- Backend-only unit and integration tests under old `layers/core-api/**` and `layers/agent-orchestration/**` (only targeted server/runner files deciding user-visible behavior were read: `framework/domain-model/src/actions/user.ts`, `applications/runner/src/index.ts`, `layers/agent-orchestration/run-orchestration/src/provisioner.ts`, and native `crates/server` / `crates/runner`).
- Visual styling, spacing, typography, keyboard shortcuts outside the listed Area F files, and responsive/window-resize layout comparisons.
- Live runtime execution, build, or test runs (prohibited by the brief; all findings come from static reading of both trees).
- Non-macOS native builds beyond static platform guards (`#[cfg(target_os = "macos")]` in `crates/viewer`).
