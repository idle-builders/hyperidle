# F — People, teams, plugins, apps, workflows and your page

## Summary

- Linked agent folders are never mounted into agent session working directories, and program runs (`Claude for Pat`, `Codex for Pat`) cannot open a page or link folders; native runner also ignores saved agent `modelId` / `modelOptions` when launching harnesses.
- There is no unified "Your page", no Appearance/Looks choice (dark mode is hardcoded off), no "This app" / version / "Report a problem" section, and no Team page (crew grouping, live stand, per-team workflows/plugins, and Work's "The team ›" link are absent).
- HTML apps made in conversations or attached to tasks cannot be opened from those threads or tasks ("Metadata only"), and all app previews open in a separate macOS-only window instead of beside the thread/task (failing on non-macOS).
- Workflow editing blocks any workflow with a `filter.objectId` step as read-only, drops the 3 starter examples, cannot add multiple steps before saving or remove step 1, exposes raw cron/event/UUID strings, and drops loop badges and chain summaries.
- Human users cannot edit their own `discipline`; person and agent pages drop "Waiting for …", live session/next-run stand, clickable "On now"/"Started by" work lists, plugin provenance, memory count, direct Pause, and 2-person DM reuse, while Loop display no longer strips UUIDs from `doneWhen.how`.

---

## Results

### Teams

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F1 | Dedicated Team screen (`/teams/:name`) with breadcrumbs and Work header link `"The team ›"` | `layers/core-ui/src/People.tsx:166-399`, `layers/core-ui/src/Sidebar.tsx:909-917` | `applications/native/src/people.rs:956-995` | missing | No team screen or `"The team ›"` link from Work. Teams appear only as flat text blocks (`"Team: <name>"`, `"Members: …"`) at the bottom of People. | high |
| F2 | Team member grouping: each person (you last) with their owned agents, then `"Also here · works for the whole team"` for unowned team agents | `layers/core-ui/src/People.tsx:249-292`, `layers/core-ui/src/people-page.ts:62-84` | `applications/native/src/people.rs:930-955` | differs | Native lists all people and agents in one flat alphabetical list (`people` search) with `<name> · <kind> · <discipline/role>`, no crew/owner grouping, and no `"you last"` rule. | medium |
| F3 | Live team list stand per person (`"Waiting for N"`, `"N started"`, `"All clear"`) and per agent (`"Working on …"` + running/waiting indicator, `"On N things"`, `"Paused"`, `"Free"`) | `layers/core-ui/src/People.tsx:130-163`, `layers/core-ui/src/people-page.ts:375-425` | `applications/native/src/people.rs:930-955` | missing | Native list rows show only name, kind, and discipline/role; no live stand, running dot, waiting count, or paused state in the directory list. | medium |
| F4 | Hide retired users, `role === "system"`, and `run === true` rows from team/people list | `layers/core-ui/src/people-page.ts:69-70` | `applications/native/src/people.rs:146-163`, `crates/server/src/directory.rs:116-127` | same | | low |
| F5 | `"Runs its agents"` default runner picker on the team (local: `"Your computer"` / `"Nobody yet"`; shared: list of team humans; updates team `defaultRunnerUserId`) | `layers/core-ui/src/People.tsx:314-354`, `layers/core-ui/src/people-page.ts:482-492` | `applications/native/src/people.rs:961-994`, `applications/native/src/defaults.rs:110-160` | differs | Native exposes `"Set default runner"` inside each team card on People (human-only, saves via `edit_team`), but uses `"Default runner: None"` instead of `"Nobody yet"` / `"Your computer"`, falls back to raw user ID if not in filtered rows, and has no dedicated team page header context. | low |
| F6 | `"Add someone to <team>"` button creates an agent in that team | `layers/core-ui/src/People.tsx:218-235` | `applications/native/src/people.rs:1011-1015`, `applications/native/src/settings.rs:342-505` | differs | Native has `"New agent"` at the top of People with a team selector (when multiple teams exist) rather than a team-scoped button; `"New agent"` is shown only to humans. | low |
| F7 | Team screen embeds that team's Workflows list (including `"or start from an example"`) and team Plugins box (`"Plugins · N installed"`) | `layers/core-ui/src/People.tsx:294-312`, `layers/core-ui/src/Workflows.tsx:129-145` | `applications/native/src/routines.rs:390-450`, `applications/native/src/plugins.rs:1190-1270` | differs | Workflows (`Routines`) and `Plugins` are separate top-level screens, not embedded on a team page; Plugins has a team filter pill row while Routines lists all visible teams together without a team filter. | medium |
| F8 | Start a hosted team conversation from a team entry | `layers/core-ui/src/People.tsx:223-233` | `applications/native/src/people.rs:985-994` | differs | Native supports `"Start team conversation"` with optional guest picks from the People team block (`people.rs:985-994`), whereas old opens a team conversation or navigates from the team page. | low |

### Your page, appearance and this app

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F9 | Unified `"You"` page (`/people/me`) from sidebar footer `"You · N waiting for you"`, combining Waiting for you, Started by you, Edit profile, Notifications + follow counts, About you, This app, and Looks | `layers/core-ui/src/Sidebar.tsx:1174-1186`, `layers/core-ui/src/People.tsx:862-1126` | `applications/native/src/you.rs`, `applications/native/src/inbox.rs`, `applications/native/src/people.rs` | differs | Native splits these across `You` (only the asks/reviews queue `"All requests"`), `Inbox` (notifications & follows), and `People` (your profile card). There is no unified personal page. | high |
| F10 | Appearance / Looks setting (`"Light"`, `"Dark"`, `"Like this computer"`) saved in `localStorage` (`hyperidle.look`), setting `data-look`, and reacting to system `prefers-color-scheme` | `layers/core-ui/src/looks.ts:1-65`, `layers/core-ui/src/People.tsx:1106-1125` | `applications/native/src/main.rs:248`, `applications/native/src/onboarding.rs:826` | missing | No appearance setting and no dark theme. Light paper colors (`0xf7f5ef`, `0x282622`) are hardcoded. | high |
| F11 | `"This app"` section showing workspace mode (`"Running on this computer"` vs `"Connected to a shared workspace"`), app version (`v<version>`), and `"Report a problem"` link with prefilled GitHub issue URL (`title`, `labels=bug`, `body` with version & mode) | `layers/core-ui/src/People.tsx:546-578`, `layers/core-ui/src/people-page.ts:499-515` | none | missing | Completely absent from the native app. | medium |
| F12 | Human profile editing (`name`, `discipline`, `bio`) via `"Edit profile"` / `"Save"` | `layers/core-ui/src/Setup.tsx:419-489`, `layers/core-ui/src/People.tsx:1010-1030` | `applications/native/src/settings.rs:270-272,462-505` | differs | Native lets you edit your own `name`, `role` (extra), and `bio`, but guards `discipline` with `if self.agent` / `if p.agent`, so humans cannot edit their own `discipline`. No `<datalist>` autocomplete from existing `disciplinesOf`. | high |
| F13 | `"About you"` / `"About <name>"` showing bio, discipline, email, and teams | `layers/core-ui/src/People.tsx:1087-1104` | `applications/native/src/people.rs:825-875` | differs | Native shows name, kind, role, discipline, status, teams, and bio, but never shows email on a person's page (and `profile.rs` omits `email` from public fields unless own/matching). | low |
| F14 | `"How it works"` / `"What you do"` identity document section on your own or another person's page, with `"Start it"` / `"Edit"` when missing | `layers/core-ui/src/People.tsx:793-815`, `layers/core-ui/src/People.tsx:1045-1070` | `applications/native/src/people.rs:878-890`, `applications/native/src/profiles.rs:14-63` | differs | Native opens existing `"Instructions"` (and `"Rule"`/`"Skill"`/`"Document"`) via Knowledge and lets you create missing `"Instructions"` for yourself or agents you can edit (`profiles.rs:50-63`), but calls it `"Instructions"` rather than `"What you do"` / `"How it works"`. | low |

### A person's page

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F15 | `"Waiting for <first>"` section listing open questions and reviews waiting on that person, clickable to the thread/task | `layers/core-ui/src/People.tsx:748-770`, `layers/core-ui/src/people-page.ts:340-374` | `applications/native/src/people.rs:825-915` | missing | Person detail in native has no `"Waiting for …"` section at all (only your own asks appear on the separate `You` screen). | high |
| F16 | `"Started by <first>"` section listing clickable unfinished root tasks started by the person or in threads they initiated (`askedIn`), showing owner and `"N of M done"` progress | `layers/core-ui/src/People.tsx:772-791`, `layers/core-ui/src/people-page.ts:380-405` | `applications/native/src/people.rs:265-296,861-870` | differs | Native shows a flat, non-clickable `"Work"` text list of up to 100 `startedBy` tasks as `<title> · <raw state>`, including done/killed tasks and subtasks, without `askedIn` thread tasks, owner name, or child completion counts. | high |
| F17 | `"Open conversation"` with a person reuses an existing 2-person direct thread and displays `"You last talked <age>"` | `layers/core-ui/src/People.tsx:956-975` | `applications/native/src/people.rs:850-858` | differs | Native `"Start conversation"` always opens a new conversation composer prefilled with that person instead of reusing an existing 2-person direct thread, and never shows `"You last talked <age>"`. | high |
| F18 | Person page shows their owned agents (`"<first>'s agents"`) with live stand and click-through | `layers/core-ui/src/People.tsx:980-1002` | `applications/native/src/people.rs:825-915` | missing | Native person detail does not list the agents owned by that human. | medium |
| F19 | Server profile visibility (`get_user` / `search_users`): excludes private fields (`apiKey`, secrets) for other users; returns own/team visibility rules | `layers/core-api/user/src/actions.ts`, `framework/domain-model/src/actions/user.ts` | `crates/server/src/profile.rs`, `crates/server/src/directory.rs` | same | | low |

### An agent's page, runner, folders and model

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F20 | Linked agent folders are mounted into every agent session working directory (git repos as `agent/<space>/<workingFolder>` worktrees; plain folders as symlinks; clean worktrees removed on task done/killed) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1051`, `applications/runner/src/index.ts:494`, `docs/objects/folders.md` | `crates/runner/src/folders.rs:116-160`, `crates/runner/src/spaces.rs:124-148` | missing | Native creates symlinks only in `<space>/<name>`, while sessions run inside `<space>/tasks/<taskId>` or `<space>/conversations/<threadId>`. `crates/runner` has zero worktree creation, zero `mountSpaceFolders`, and zero cleanup; linked folders are not mounted into sessions. | high |
| F21 | Program run pages (`Claude for Pat`, `Codex for Pat`, `u.run === true`) open a run page showing `"Runs appear on tasks and in conversations."` and allow linking/unlinking folders | `layers/core-ui/src/People.tsx:523-534`, `docs/objects/folders.md` | `applications/native/src/people.rs:206`, `crates/runner/src/spaces.rs:150-154` | missing | Native returns `PERSON_UNAVAILABLE` for `run == true` in `people.rs`, and `crates/runner`'s `validate_agent` explicitly rejects `run == true` for `folder_list`, `folder_add`, and `folder_remove`. | high |
| F22 | Agent `modelId` / `modelProvider` / `modelOptions` applied when runner launches the harness (`--model {{model}}`) | `layers/agent-orchestration/run-orchestration/src/provisioner.ts:1136` | `crates/runner/src/spaces.rs:196`, `crates/runner/src/lib.rs:364-428` | missing | Native runner queries only `harness_type, space_path, login` from `agent_run_config` and never passes `--model` or model options to the harness process. | high |
| F23 | Folder linking controls: list folders in name order, show `(git)` badge and `"missing"` state, `"Link a folder"` native picker, `"Unlink"`, reserved/invalid name rejection | `layers/core-ui/src/People.tsx:460-520`, `layers/core-ui/src/folder-section.test.tsx` | `applications/native/src/device.rs:280-430`, `crates/runner/src/folders.rs:45-190` | differs | Core folder list/add/remove/git/missing/reserved-name rules match on runner and UI, except native requires clicking `"Runner and folders"` first instead of loading inline on the agent page, and lacks `viewerMayTake` gating before showing the controls (see F28). | medium |
| F24 | Agent live state label (`"Working"`, `"Idle"`, `"Paused"`) and stand line (running session task/duration, next scheduled run `"Next run …"`) | `layers/core-ui/src/agent-state-label.ts:1-16`, `layers/core-ui/src/people-page.ts:406-440`, `layers/core-ui/src/People.tsx:705-745` | `applications/native/src/people.rs:825-880` | missing | Native shows raw status (`active`/`paused`) only; no `"Working"`/`"Idle"`/`"Paused"` label, no live running session duration, and no `"Next run …"` countdown. | high |
| F25 | Agent `"On now"` clickable list (needs-first order) + collapsible `"N more, done today"` | `layers/core-ui/src/People.tsx:748-791`, `layers/core-ui/src/people-page.ts:310-339` | `applications/native/src/people.rs:265-296,861-870` | differs | Native dumps up to 100 owned tasks as non-clickable `<title> · <raw state>` text without needs-first ordering or a `"done today"` collapse. | high |
| F26 | Agent provenance & facts: `"Agent · works for <owner>"` / `"Agent · works for the whole team"`, unassigned nudge, `"Came with the plugin <name>"` clickable link, `"Skill · <title>"`, `"Memory · N notes"` | `layers/core-ui/src/People.tsx:715-740,816-860`, `layers/core-ui/src/people-page.ts:468-480` | `applications/native/src/people.rs:825-890`, `applications/native/src/profiles.rs:14-30` | differs | Native hides owner line, unassigned nudge, plugin provenance link, and memory note count. Skill links are labeled generically `"Skill"` instead of `"Skill · <title>"`. | medium |
| F27 | Direct `"Pause"` / `"Let it work"` button on the agent page header | `layers/core-ui/src/People.tsx:725-735` | `applications/native/src/settings.rs:515-545` | differs | Native buries `"Pause agent"` / `"Resume agent"` inside `"Edit <agent>"` instead of placing it directly on the agent page, and uses different labels. | medium |
| F28 | Runner assignment (`"Runs on <name>'s computer"` / `"Runs on your computer"` / `"Not running on any computer yet"`), `"Move here"` / `"Run on this computer"` button, `viewerMayTake` permission check, and auto-refresh on window focus | `layers/core-ui/src/People.tsx:580-665`, `layers/core-ui/src/people-page.ts:442-466` | `applications/native/src/device.rs:180-340`, `applications/native/src/people.rs:895-912` | differs | Native requires manually clicking `"Runner and folders"` to load runner status, shows the button and `"Edit <agent>"` even for agents owned by another user (failing only on server refusal), uses `"Run here"` instead of `"Move here"` / `"Run on this computer"`, and does not refresh runner status on window focus. | medium |
| F29 | Agent edit form: name, discipline (with autocomplete), bio, program (`claude`/`codex`), owner (`"Just for me"` vs `"Whole team"`), instructions doc | `layers/core-ui/src/Setup.tsx:310-490`, `layers/core-ui/src/People.tsx:1140-1272` | `applications/native/src/settings.rs:342-555` | differs | Native supports name, discipline, bio, program (`claude`/`codex`), and owner (`Just for me` / `Whole team`) plus extra `role` field, but has no discipline autocomplete, no `modelId`/`modelProvider` selector, and no inline instructions editor on creation (instructions doc is created/opened separately via Knowledge). | medium |
| F30 | Agent `"Starts working when"` section: always shows the 2 fixed built-in rows (`"Someone assigns it a task"`, `"Someone mentions it in a conversation"`) plus workflow triggers; `"Add one"` opens `StartDialog` (event or Day/Week/Month UTC schedule) and creates+opens the prompt document in edit mode | `layers/core-ui/src/People.tsx:860-955`, `layers/core-ui/src/people-page.ts:517-533` | `applications/native/src/people.rs:910-925`, `applications/native/src/defaults.rs:162-188` | differs | Native requires clicking `"Open <name> routines"` to load routines, omits the 2 fixed built-in rows, shows raw event/cron strings, and `"Add routine"` jumps to the Workflows authoring form instead of `StartDialog` + auto-opening a prompt doc in edit mode. | high |
| F31 | Agent permissions & safety boundaries: server enforces owner/team edit rights, single-team invariant for agents, non-empty name, atomic `edit_user` | `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/actions.ts` | `crates/server/src/user_edit.rs`, `crates/server/src/user_rules.rs`, `crates/server/src/user_teams.rs` | same | | low |

### Notifications and follows

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F32 | Sidebar notification bell with live unread badge, popover list, and footer link to notification settings (`/people/me?open=start`) | `layers/core-ui/src/Sidebar.tsx:1100-1172` | `applications/native/src/inbox.rs:640-780`, `applications/native/src/navigation.rs` | differs | Native moves notifications to a separate `Inbox` destination with no sidebar bell icon or live unread count badge in the navigation rail. | medium |
| F33 | Clicking a notification navigates to its source object (`thread`, `task`, `document`, `user`) | `layers/core-ui/src/Sidebar.tsx:1135-1155` | `applications/native/src/inbox.rs:212-217,701-707` | differs | Native opens `thread`, `task`, and `document` sources, but refuses `user` notifications with `"Open source unavailable here for user."`. | medium |
| F34 | Auto-mark notification read when opening a thread, task, or document | `layers/core-ui/src/App.tsx`, `layers/core-ui/src/Thread.tsx`, `layers/core-ui/src/Shift.tsx` | `applications/native/src/seen.rs:1-215` | same | | low |
| F35 | Personal notification preference switches (`EVENT_CHOICES` / `PERSON_REASONS`: mentioned, assigned a task, review requested, question asked) plus per-object follow list & counts | `layers/core-ui/src/People.tsx:1032-1085`, `layers/core-ui/src/people-page.ts:50-60` | `applications/native/src/inbox.rs:17-33,730-860` | differs | Native places follows in `Inbox` (not on `"Your page"`), allows toggling and adding the 4 core events plus extra `thread.changed` and `user.changed`, but shows a flat follow list rather than grouped switches with `"N threads · N tasks · N docs"` summary counts. | low |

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
| F41 | Plugins list screen (`/plugins`) with team scope, installed vs available sections, humanized plugin names (`"Team habits"`), summary stand (`"3 agents · 2 skills"`), and Install / Switch off / Remove actions | `layers/core-ui/src/Plugins.tsx:1-165`, `layers/core-ui/src/plugin-page.ts:1-110` | `applications/native/src/plugins.rs:1180-1355` | differs | Native shows all plugins in one flat catalog with a team selector and search input; displays raw manifest `name`/ID without `pluginName` humanization or stand summary counts, and lacks a dedicated per-plugin detail route. | medium |
| F42 | Per-plugin detail page (`/plugins/:id?team=<Team>`) with grouped sections (Agents with `what` & `comes` clickable to `/people/:id`, Skills, Reasons to start, Services), `"Installed <date> by <name>"`, `"Changed by the team"` (`detachedBy` + `agoWords`), `"Put the plugin's version back"`, `"Switch off"`/`"Switch on"`, and `"Remove"` → team page with `"Undo"` banner | `layers/core-ui/src/Plugins.tsx:166-334`, `layers/core-ui/src/plugin-page.ts:111-233` | `applications/native/src/plugins.rs:950-1355` | differs | Native expands contributions inline on the catalog screen rather than on a detail page; contributed agents are not clickable to open their page; omits `installedAt`/`installedBy`, `detachedBy`/`detachedAt`, installed agent `what` description, and grouped section headings; `"Undo"` restores the prior state (`Disable` if it was disabled) instead of always re-enabling. | high |
| F43 | Install plugin from bundled catalog, local folder, zip archive, or git URL; shared servers allow bundled plugins only | `layers/core-ui/src/Plugins.tsx:70-120`, `docs/architecture/plugins.md` | `applications/native/src/plugins.rs:1215-1260`, `crates/server/src/plugin_edit.rs`, `crates/server/src/plugin_files.rs` | same | | low |
| F44 | Reinstall / update plugin preserves team-detached edits and retires stale untouched items; restore puts plugin's version back (`restore_plugin_item`); disable/enable/remove lifecycle | `layers/core-ui/src/Plugins.tsx:220-295`, `docs/architecture/plugins.md` | `crates/server/src/plugin_edit.rs`, `applications/native/src/plugins.rs:1020-1170` | same | | low |
| F45 | Plugin `mcp.json` service metadata listed in `search_plugins` (`mcp_server` contributions); neither old live runner (`applications/runner/src/index.ts:460-496`) nor native runner injects `mcp.json` into live sessions | `layers/core-api/plugin/`, `applications/runner/src/index.ts:460-496`, `docs/architecture/plugins.md` | `crates/server/src/plugins.rs`, `crates/runner/src/lib.rs` | same | Both servers parse and expose `mcp.json` services in `search_plugins`; live session injection is unwired in both runners. | low |
| F46 | Plugin settings (no per-plugin settings form in old `Plugins.tsx` beyond enable/disable, reinstall/update, restore detached item, and remove) | `layers/core-ui/src/Plugins.tsx:1-334` | `applications/native/src/plugins.rs` | same | | low |

### Apps

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F47 | HTML apps made in a conversation or attached to a task appear as `MadeCard` (`"Open beside →"`, `"Open as a page"`) and open in `AppPane` docked beside the thread or task | `layers/core-ui/src/Apps.tsx:58-194`, `layers/core-ui/__e2e__/app.spec.ts:15-55` | `applications/native/src/task.rs:308,653-656`, `applications/native/src/references.rs:148-151`, `applications/native/src/reader.rs:1706-1727` | missing | Native refuses HTML documents in threads (`"Metadata only. This format cannot be inspected here."`) and HTML documents attached to tasks (`"HTML or unsupported document. Metadata only."`). HTML messages in threads can open via `reader.rs`, but never beside the thread/task. | high |
| F48 | App rendering surface & cross-platform support: inline/docked sandboxed iframe inside the app window | `layers/core-ui/src/Apps.tsx:110-194`, `layers/core-ui/src/app-frame.ts:1-73` | `crates/viewer/src/lib.rs`, `crates/viewer/src/mac.rs`, `applications/native/src/knowledge.rs:924-953`, `applications/native/src/work.rs:1800-1834` | differs | Native opens HTML previews in a separate macOS-only `NSWindow` (`WKWebView`), never docked inside the workspace window, and fails on non-macOS with `"App previews require macOS."`. | high |
| F49 | App sandbox isolation (double iframe / CSP blocking network, storage, popups, forms, WebRTC, mic/camera, parent DOM access while allowing local script/button state and in-page `#hash` links) | `layers/core-ui/src/app-frame.ts:1-73`, `layers/core-ui/src/app-frame.test.ts` | `crates/viewer/src/mac.rs`, `crates/viewer/src/webkit.rs` | same | | low |
| F50 | Inline HTML page detection (`isInlinePage` — decodes HTML, wraps images, rejects non-HTML) and server `app_page` title/description extraction & ref masking | `layers/core-ui/src/app-ref.ts:1-22`, `layers/core-ui/src/Apps.tsx:1-56` | `applications/native/src/inline_page.rs:1-110`, `crates/server/src/app_page.rs:1-180` | same | | low |
| F51 | Finding an app in Find/Search opens its thread or task with the app immediately open beside it (`?app=<ref>`) | `layers/core-ui/__e2e__/app.spec.ts:75-86`, `layers/core-ui/src/app-ref.ts` | `applications/native/src/find.rs:274-305` | differs | Native Find opens document apps in Knowledge and message apps in the conversation, without automatically opening the app preview. | medium |

### Workflows, steps, triggers, schedules and loops

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F52 | Workflows list showing humanized name, trigger summary (`cronWords` / humanized event), `"Claude → Codex → Finn"` chain summary, `"↺ Back to 1 when stopped"` loop badge, Run now, Switch off/on, and Remove | `layers/core-ui/src/Workflows.tsx:1-269`, `layers/core-ui/src/workflow-page.ts:1-121` | `applications/native/src/routines.rs:390-570` | differs | Native displays raw cron strings, raw event names, and raw user/agent UUIDs in trigger/step lines; has no `"A → B → C"` chain summary and no `"↺ Back to 1 when stopped"` loop badge. | medium |
| F53 | Editing workflows whose steps use `filter.objectId` (e.g., task-specific or object-filtered steps) | `layers/core-ui/src/Workflows.tsx:450-454,539-550`, `layers/core-ui/__e2e__/workflow.spec.ts:17-53` | `applications/native/src/authoring.rs:73-93`, `applications/native/src/routines.rs:479-484` | differs | Native `parse_editable` rejects any step filter containing `objectId`, marking the whole workflow `"Complex workflow (read-only here)"` and blocking all edits. | high |
| F54 | Three starter workflow examples (`"Ship a change"`, `"Upgrade dependencies every Monday"`, `"Codex checks Claude"`) on `"or start from an example"` | `layers/core-ui/src/Workflows.tsx:129-145,270-325` | none | missing | Native has no workflow examples or template picker. | high |
| F55 | Create a multi-step workflow before saving, and remove any unreferenced step (including step 1 when more than 1 step exists) | `layers/core-ui/src/Workflows.tsx:380-560` | `applications/native/src/authoring.rs:503-506,820` | differs | Native `"New one-step workflow"` cannot add a second step until after saving, and `chain-remove` only iterates `e.tail`, making step 1 impossible to remove. | high |
| F56 | Humanized schedule editor (Every day / Every week on <weekday> / Every month on day <N> + UTC time picker) and human-readable `cronWords` display | `layers/core-ui/src/Workflows.tsx:565-670`, `layers/core-ui/src/people-page.ts:86-210` | `applications/native/src/authoring.rs:640-715` | differs | Native requires typing a raw 5-field cron expression (`"Schedule (cron)"`) and displays raw cron text everywhere. | high |
| F57 | Step actor picker scoped to the workflow's team (agents + humans + programs `claude`/`codex`) | `layers/core-ui/src/Workflows.tsx:470-510` | `applications/native/src/authoring.rs:251` | differs | Native lists all workspace users/agents in the actor picker instead of scoping to the workflow's team, allowing cross-team choices that the server later rejects. | medium |
| F58 | Loop authoring (`when` step state `stopped`/`done` looping back to an earlier step) and protection against removing a step referenced by another step | `layers/core-ui/src/Workflows.tsx:420-465`, `layers/core-ui/src/workflow-page.ts:85-121` | `applications/native/src/authoring.rs:420-480,820-850` | differs | Native preserves existing loops (such as `Ship a change`) and blocks removing referenced steps, but has no UI control to add/edit a back-edge loop on a workflow step and no loop indicator badge. | medium |
| F59 | Task detail shows workflow origin link (`"Step N of M of <workflow name>"`) and opens the workflow | `layers/core-ui/src/Shift.tsx:960-985`, `layers/core-ui/__e2e__/workflow.spec.ts:55-76` | `applications/native/src/work.rs:1734-1765`, `applications/native/src/routines.rs:451-464` | differs | Native opens the originating workflow from Work detail, but labels the button generically `"Open originating workflow"` without `"Step N of M of <name>"`. | low |
| F60 | Workflow server evaluation: cron clock (dedup across clocks/restarts, mid-tick pause, failing step doesn't starve later steps), event rules, step rules, `run_workflow`, `edit_workflow` | `layers/core-api/user/src/workflow-clock.ts`, `layers/core-api/workflow/` | `crates/server/src/clock.rs`, `crates/server/src/event_rules.rs`, `crates/server/src/step_rules.rs`, `crates/server/src/workflows.rs`, `crates/server/src/workflow_edit.rs` | same | | low |

### The Loop (decisions, assumptions, done when) and run history

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F61 | `Loop` rendering of `"Decisions and assumptions"` (`reasons`) and `"Done when"` (`doneWhen`) with tallies, status glyphs, humanized labels, and stripping full/truncated UUIDs from `doneWhen.how` (`toClose`) | `layers/core-ui/src/Loop.tsx:1-160`, `layers/core-ui/src/loop.test.ts:1-41` | `applications/native/src/work.rs:140-260,1847-1865`, `applications/native/src/asks.rs:815-880` | differs | Native labels sections `"Criteria"` / `"Reasons"` with plain text (`[Open] …`, `Decision (waiting): …`), omits tallies and glyphs, and never strips full or truncated UUIDs from `doneWhen.how`. | medium |
| F62 | Task `"Runs"` history auto-loaded on task detail showing agent name, `Running`/`Queued`/`Ended`, failure reason or run notes, relative time `ago(r.when)`, and `"Stop session"` button | `layers/core-ui/src/Shift.tsx:1088-1110` | `applications/native/src/lifecycle.rs:285-303`, `applications/native/src/history.rs:10-16`, `applications/native/src/task.rs` | differs | Native requires clicking `"Session history"` on a task (or in `"Thread tasks and documents"`) instead of showing `"Runs"` inline; `history::Entry` omits agent name, run notes, and relative timestamp, showing only `state`, `outcome`, `failure_reason`, and `"Stop session"`. | medium |

### Native-only extras

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| F63 | First-start screen for creating or joining a workspace, keep awake, start at login, list of active workspaces with Stop, and keeping mutations safe to repeat after a lost connection (accepted extras per `index.md`) | none | `applications/native/src/onboarding.rs`, `applications/native/src/workspaces.rs`, `applications/native/src/people.rs`, `applications/native/src/plugins.rs`, `applications/native/src/routines.rs`, `applications/native/src/inbox.rs` | extra | Accepted differences requested by the owner (`plans/rust-parity/index.md`). | low |
| F64 | Inline team creation and team membership add/remove controls on person/agent detail | none | `applications/native/src/people.rs:891-912`, `applications/native/src/teams.rs:1-204` | extra | Old `core-ui` has no team creation or team-membership editor on user pages after first start. | low |
| F65 | `Role` text field in profile and agent editor, and `Rule` document links on agent detail | none | `applications/native/src/settings.rs:466`, `applications/native/src/profiles.rs:14` | extra | Old `Setup.tsx` / `People.tsx` edit only name, discipline, bio, program, and owner; old UI does not surface separate `Rule` doc buttons. | low |
| F66 | Inline `"Add criterion, reason or note"` form on task detail (adding check criterion, review criterion, decision, assumption, or note directly) | `layers/core-ui/src/Shift.tsx:1021-1042` (only `"Ask for a review"` button) | `applications/native/src/standards.rs:1-168` | extra | Old task sidebar offers only `"Ask for a review"`; native adds full inline creation of check/review criteria, decisions, assumptions, and notes. | low |
| F67 | Extra workflow triggers (`thread.changed`, `user.changed`, state filter on `task.created`), two-step workflow remove confirmation, and direct step prompt document links in the workflow list | none | `applications/native/src/authoring.rs:8-20`, `applications/native/src/routines.rs:487-546` | extra | Old workflow editor has fewer event types, deletes without a two-step inline confirm, and shows prompt links inside the step editor rather than on the list row. | low |
| F68 | Search input boxes on People and Plugins screens, manual `"Mark seen"` button on documents, per-row `"Mark read"` button in Inbox, and extra Inbox follow events (`thread.changed`, `user.changed`) | none | `applications/native/src/people.rs:1020`, `applications/native/src/plugins.rs:1202`, `applications/native/src/knowledge.rs:815-821`, `applications/native/src/inbox.rs:17-33,711-723` | extra | Not present in the old app UI. | low |

---

## Test scenario coverage

Every old unit, component, and E2E test scenario in Area F, matched to the Rust test covering the same scenario (or `none`).

### `layers/core-ui/src/people-page.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `crewOf`: groups each person's agents under them, puts you last, puts unowned team agents in `shared` | none | Native has no crew grouping (`people.rs` uses a flat list). |
| `crewOf`: hides retired users, `role: "system"`, and `run: true` entries | `crates/server/tests/directory.rs:175` `directory_filters_edges_teams_and_defects`; `applications/native/src/people.rs:2546` `directory_uses_authenticated_action_kind_contract_and_rejects_changed_identity` | Server + native directory filtering both exclude system/retired/run rows. |
| `cronWords`: humanizes daily, weekly, weekday, monthly, interval, and fallback cron strings | none | Native has no `cronWords` humanizer. |
| `cronOf`: converts structured Day/Week/Month + UTC hour/minute into 5-field cron | none | Native uses raw cron text input. |
| `agentJobs`: splits agent tasks into `onNow` (needs-first) and `doneToday` | none | Native dumps flat `startedBy`/owned task list without needs-first or `doneToday`. |
| `waitingJobs` & `personStand`: counts waiting questions/reviews and formats `"Waiting for N"` / `"N started"` / `"All clear"` | none | Native has no `"Waiting for <person>"` or person stand summary. |
| `startedJobs` & `askedIn`: finds unfinished root tasks started by person or in threads they started, with child progress | none | Native lists raw `startedBy` tasks only. |
| `agentStand`: formats `"Working on …"`, `"On N things"`, `"Paused"`, `"Free"` | none | Native has no live agent stand formatting. |
| `runnerButtonState`: computes `"Move here"` / `"Run on this computer"` / `"Running here"` / `"Offline"` states | `applications/native/src/device.rs:580` `rune_ui_device_lifecycle_picker_unlink_and_stale_callbacks` | Partial: tests `"Run here"` / unlink / picker / stale callbacks, not `"Move here"` vs `"Run on this computer"` wording. |
| `applyMoveHereResult`: updates runner state optimistically/safely after take | `applications/native/src/device.rs:465` `lost_take_reads_back_and_rejects_unrelated_response`; `device.rs:510` `malformed_take_reloads_state_and_bad_boot_never_connects` | Covered (with read-back safety on uncertain network response). |
| `viewerMayTake`: allows taking own agent or unowned team agent, denies another human's agent | `applications/native/src/people.rs:3568` `agent_page_controls_do_nothing_for_another_identity`; `applications/native/src/profiles.rs:63` `can_start_identity_enforces_self_and_owned_or_team_agents` | Partial: tested for identity/settings ownership, NOT enforced before rendering `"Runner and folders"` in `device.rs`. |
| `agentAssignmentLine`: `"Agent · works for <owner>"` vs `"Agent · works for the whole team"` / unassigned | none | Native omits assignment line on agent page. |
| `defaultRunnerName`: `"Your computer"` / `"Nobody yet"` / member name | `applications/native/src/people.rs:3152` `default_runner_and_agent_routines_ui_access_and_identity`; `applications/native/src/defaults.rs:192` `runner_and_routines_wire_contracts` | Partial: tests default runner read/write & `"None"` / raw fallback, not `"Your computer"` / `"Nobody yet"`. |
| `reportProblemUrl`: builds prefilled GitHub issue URL with version and mode | none | `"Report a problem"` is missing. |
| `startRowsForAgent`: combines built-in rows + agent workflow triggers | `applications/native/src/people.rs:3493` `agent_page_creates_scheduled_and_event_routines_in_the_shared_team` | Partial: tests workflow routines for an agent, without the 2 fixed built-in trigger rows. |
| `workflowWhen` & `nextRunFromWorkflows`: summarizes triggers and computes nearest upcoming scheduled run | none | Native has no humanized `workflowWhen` or `"Next run …"` calculation. |
| `EVENT_CHOICES`: lists the 4 personal notification event switches | `applications/native/src/inbox.rs:1546` `update_uses_own_identity_for_mark_read_follow_toggle_and_fails_without_replaying`; `inbox.rs:1645` `add_general_preference_once_even_with_scoped_follow` | Covered (native also adds `thread.changed` and `user.changed`). |

### `layers/core-ui/src/agent-state-label.test.ts`, `folder-section.test.tsx`, `this-app-section.test.tsx`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `agent-state-label.test.ts`: maps active+running → `"Working"`, active+idle → `"Idle"`, paused → `"Paused"` | none | Native has no Working/Idle/Paused label. |
| `folder-section.test.tsx`: renders linked folders with `(git)` and missing indicators, links a folder via picker, unlinks a folder, handles errors | `crates/runner/src/folders.rs:198,223,266,304`; `applications/native/src/device.rs:580` `rune_ui_device_lifecycle_picker_unlink_and_stale_callbacks` | Covered for runner folder ops and native picker/unlink UI (excluding program runs). |
| `this-app-section.test.tsx`: renders local vs shared mode, app version, and Report a problem link | none | `"This app"` section is missing. |

### `layers/core-ui/src/plugin-page.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `pluginName`: humanizes slug/manifest name (`"team-habits"` → `"Team habits"`) | none | Native displays raw manifest name. |
| `pluginStand` / grouped contributions: summarizes counts and groups agents/skills/workflows/services | `applications/native/src/plugins.rs:2180` `real_search_contract_contributions_and_actual_install_body` | Partial: parses contributions, does not test grouped section headings or stand counts. |
| Detached item copy (`"Changed by the team"`, `detachedBy`, `agoWords`, restore action) | `crates/server/tests/install.rs:662` `restore_all_kinds_and_errors`; `applications/native/src/plugins.rs:1762` `lifecycle_worker_and_controls_refresh_without_duplicate_writes` | Partial: server restore & UI restore call tested; `detachedBy`/`agoWords` display missing. |
| Install/disable/remove/undo transitions | `crates/server/tests/install.rs:125,207,970,1172,1296`; `applications/native/src/plugins.rs:1362,1909,2161,2374` | Covered on server and catalog UI; undo behavior differs (restores prior disabled state). |

### `layers/core-ui/src/workflow-page.test.ts` & `loop.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `workflow-page.test.ts`: builds `"Claude → Codex → Finn"` chain summary, detects back-edge loop (`"↺ Back to 1 when stopped"`), identifies referenced steps | `applications/native/src/authoring.rs:1221` `ship_a_change_preserves_loop_and_protects_referenced_step` | Partial: protects referenced steps and preserves loop on save; no chain summary or loop badge. |
| `loop.test.ts`: `toClose` strips full UUIDs and truncated UUID prefixes from `doneWhen.how`, preserves plain prose | none | Native does not strip UUIDs from `doneWhen.how`. |

### `layers/core-ui/src/app-frame.test.ts` & `app-ref.test.ts`

| Old test scenario | Rust test covering same scenario | Notes |
|---|---|---|
| `app-frame.test.ts`: wraps HTML in sandboxed double-iframe with CSP and `NO_WEBRTC` | `crates/viewer/src/webkit.rs:2` `verify` (gated behind `HYPERIDLE_TEST_WEBKIT=1` on macOS) | Covered on macOS WebKit test (tests CSP, network, storage, WebRTC, popups, forms, mic/camera, local JS, `#hash`). |
| `app-ref.test.ts`: parses and serializes app reference tokens (`doc:<id>`, `msg:<id>`) | `applications/native/src/inline_page.rs:113,134,149`; `applications/native/src/find.rs:390` `parses_all_sources_and_exact_app_message`; `crates/server/src/app_page.rs:185,195,231,261,290` | Partial: HTML detection, image wrapping, Find app message parsing, and server `app_page` title/description extraction are tested; `?app=` URL ref routing does not exist in native. |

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
| Start a workflow run, open resulting task, and follow `"Step N of M of <workflow>"` link back to workflow | `crates/server/tests/workflows.rs:52`; `crates/server/tests/workflow_edit.rs:6,121`; `applications/native/src/routines.rs:654` | Partial: server workflow run + UI `run_workflow` tested; task-to-workflow link uses generic label and has no end-to-end test chaining run → task → workflow. |

### `layers/core-ui/__e2e__/app.spec.ts`

| Old E2E scenario | Rust test covering same scenario | Notes |
|---|---|---|
| HTML app document made in a thread shows `MadeCard` and opens in `AppPane` beside the thread | none | Native rejects HTML documents in threads (`task.rs:653-656`). |
| HTML app document attached to a task opens in `AppPane` beside the task | none | Native rejects HTML documents attached to tasks (`references.rs:148-151`). |
| Interactive controls inside the app work without leaking network, storage, or parent access | `crates/viewer/src/webkit.rs:2` `verify` | Covered on macOS when `HYPERIDLE_TEST_WEBKIT=1` is set. |
| HTML message app opens from a conversation message | `applications/native/src/reader.rs:2513` `app_cards_need_a_visible_html_message`; `reader.rs:2648` `app_click_reads_fresh_and_cannot_cross_sessions` | Covered (opens in separate macOS `NSWindow`, not docked beside). |
| HTML document opens from Knowledge | `applications/native/src/knowledge.rs:1341,1581,1922,1989` | Covered (opens in separate macOS `NSWindow`). |
| HTML brief opens from a task description | `applications/native/src/work.rs:3295` `html_brief_preview_lifetime_and_stale_callbacks` | Covered (opens in separate macOS `NSWindow`). |
| Search in Find for an app opens the thread/task with the app open beside it | `applications/native/src/find.rs:390,405` | Partial: Find parses app hits and navigates to Knowledge or conversation, without auto-opening the preview. |

---

## What was not covered

- Backend-only unit and integration tests under old `layers/core-api/**` and `layers/agent-orchestration/**` (only targeted server/runner files deciding user-visible behavior were read: `framework/domain-model/src/actions/user.ts`, `applications/runner/src/index.ts`, `layers/agent-orchestration/run-orchestration/src/provisioner.ts`, and native `crates/server` / `crates/runner`).
- Visual styling, spacing, typography, keyboard shortcuts outside the listed Area F files, and responsive/window-resize layout comparisons.
- Live runtime execution, build, or test runs (prohibited by the brief; all findings come from static reading of both trees).
- Non-macOS native builds beyond static platform guards (`#[cfg(target_os = "macos")]` in `crates/viewer`).
