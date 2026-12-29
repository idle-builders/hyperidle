# Full Rust migration

[Architecture](rust-architecture.md) · [Desktop coverage and remaining proof](native-coverage.md) · Idle root T-84n8kc

**The entire repository moves to Rust.** A clean machine must be able to build, test, develop and ship HyperIdle without Node or npm. This covers the local and shared server, runner, client, website, developer tools and release jobs. Closing the window leaves work running by default. Explicit Stop drains local work without stopping a shared server.

## Delivery order

Each wave starts with the lead proving the difficult foundation. Discuss product trade-offs before committing to them. Sol takes isolated ports with known behavior. Claude Opus 5.6 independently reviews and fixes each change. The lead replays failures, compares outputs, drives the integrated path locally and merges into `rust`. Remove each task worktree once merged or dropped. Keep real agents and device tests local.

| Wave and Idle task | Lead decisions and proof | Independent ports after proof |
| --- | --- | --- |
| 1 · T-pvnp3m | T-xssw7p establishes one root Cargo workspace and lockfile. Run the Mac app and locked checks from a clean build. | T-t7kpgc task and conversation attention, T-n47wy7 task transitions, T-hemda9 dependency decoding. Compare with current TypeScript examples. |
| 2 · T-myy8a6 | Use [PostgreSQL for both stores](storage.md). Verify packaging, resource use, transactions and restore on copies. | Schemas, repositories, queries, migration and restore fixtures. |
| 3 · T-4e4dja | Prove Rust HTTP, authentication, transactions, events and reconnect against the client. | Port API types, validation, actions, scheduling and permissions endpoint by endpoint. |
| 4 · T-p2jsmv | Prove execution, MCP, ownership, cancellation and recovery with both installed programs locally. | Prompts, adapters, context, protocol types, event normalization, retry policy and workflows. |
| 5 · T-2zz7vq | Prove host lifecycle, folder ownership, TLS, sign-in, account isolation and Move here on two machines. | UI controls, folders, notifications and settings. |
| 6 · T-wm5aq9 | Move workspace features to the native app before removing React. Prove rich editing, isolated apps, pinned reviews, audio and OS integration. | Remaining UI, website, fixtures, evaluation, setup, governance and developer tools. Retire checks specific to deleted code. |
| 7 · T-58vkht | Rehearse installed data migration, updates, recovery and a working week. | Distribution, CI and cleanup. Verify a clean Node-free checkout, both Mac architectures and standalone shared deployment. |

Wave 1 ends at a tested shared library. Port remaining schemas with their first consuming operations. During development the existing implementation supplies expected behavior. At each replacement move all callers and data together and delete the superseded code. Never dual-write. No new Node infrastructure for the target runtime.

## Browser use

Keep the public website and the system browser for provider sign-in. Run embedded HTML in the isolated native viewer. Move workspace actions, including task briefs and review decisions, to native controls before retiring the React workspace.

The shared server serves a web bundle today. Its client expects a desktop-provided or build-time key, with a local fallback for development. The shared sign-in flow returns to the desktop app. There is no guest link that gives a reviewer access without an account. A phone or install-free client would need its own sign-in and access flow. Revisit that choice if a team needs one. Preserve direct links to workspace content and verify they open the right account.

## Wave 1 evidence

The [domain library](../../crates/domain/src/lib.rs) builds independently of Rune. Run `cargo test --locked -p hyperidle-domain` from the root. On macOS also run the [full workspace checks](../../applications/native/README.md). The development launcher was exercised with a disposable demo and a relative Cargo target directory.

Local comparisons against the TypeScript functions matched 225 version pairs, 64 task transitions, 1,296 conversation cases, 41,472 task attention cases and 204 dependency inputs. These counts describe the one-time comparison. The Rust tests retain regression cases. The decoder rejects excessively deep JSON at the library depth limit. Stored IDs are a flat array.

## Wave 3 local server proof

The [Rust API](../../crates/server/src/main.rs) runs independently against an already migrated local PostgreSQL workspace. Its [process test](../../crates/server/tests/server/runtime.rs) boots a disposable workspace, binds a founder, runs a workflow through the event queue, and checks restart, shutdown and database loss. The native client also exercised first start, Work, Find, Inbox, Knowledge and plugin changes over loopback.

For a disposable workspace, set `DATABASE_URL` to its Unix socket or loopback IP connection string, supply `HYPERIDLE_API_KEY` through the environment and run `cargo run --locked -p hyperidle-server`. Use `PORT=0` for an available port. The process prints the bound address. The host supplies `HYPERIDLE_VERSION`, `HYPERIDLE_BUNDLED_PLUGINS_DIR` and a separate writable `HYPERIDLE_INSTALLED_PLUGINS_DIR` per workspace. An install stages a new snapshot and commits its path with the contributions. An uncertain commit can leave an unused snapshot for later cleanup.

All 20 domain actions and three read endpoints are routed. The local process also serves health, first start, Find and authenticated WebSockets, and runs schedule and event workers. The installed product still runs the TypeScript stack while the runner, host and migration are being replaced. Keep the two stacks on separate databases during rehearsal.

### Rehearse a shared workspace without Node

Use a disposable PostgreSQL database on a Unix socket or numeric loopback IP. Set `DATABASE_URL` in the environment. Have the operator create an empty schema named `hyperidle` and grant the migration role permission to create objects there. Run from the checkout root.

```sh
cargo build --locked --release -p hyperidle-server
target/release/hyperidle-server --migrate-shared hyperidle "$PWD/framework/db/drizzle"
```

The command prints the number of migrations applied. Run it again and expect zero. A missing schema fails without creating one. Keep the installed workspace and its writer separate from this rehearsal.

Set `HYPERIDLE_API_KEY`, `HYPERIDLE_SIGN_IN_ISSUER`, `HYPERIDLE_SIGN_IN_CLIENT_ID` and `HYPERIDLE_VERSION` in the server environment. Start `target/release/hyperidle-server --shared-schema hyperidle` with the same database and schema. Check `/api/health` and `/api/join` on the printed address. The HTTP listener is loopback only. Remote clients need an HTTPS reverse proxy. Remote PostgreSQL and database TLS are still outside this rehearsal. The deployed image still uses Node.

## Rust host and runner rehearsal on macOS

Build from the repository root with `cargo build --release --locked --workspace`. Set `HYPERIDLE_PG_BIN` to the [relocated PostgreSQL bin directory](storage.md) and `HYPERIDLE_RESOURCES` to the repository root. Use a new absolute profile path for each account. The host refuses existing PGlite profiles.

```sh
app="$PWD/target/release/hyperidle"
profile="$HOME/Library/Application Support/HyperIdle Rehearsal/Local"
"$app" open "$profile"
"$app" stop "$profile"
```

`start` brings up the background host. `open` starts or reuses it and opens the window. Quitting the window leaves work running. `stop` drains that profile's runner, stops its local services and releases the profile lock.

For shared use, run the workspace server with a migrated workspace database, a nonempty `HYPERIDLE_VERSION`, `HYPERIDLE_SIGN_IN_ISSUER` and `HYPERIDLE_SIGN_IN_CLIENT_ID`. Register the system browser callback `http://127.0.0.1:52817/callback` with the provider. Put HTTPS in front of the loopback server. Forward HTTP and WebSocket upgrades, stripping any public path prefix.

```sh
profile="$HOME/Library/Application Support/HyperIdle Rehearsal/Shared"
"$app" join "$profile" https://workspace.example.org
"$app" open "$profile"
"$app" stop "$profile"
```

`join` opens the system browser and asks for a company name if the workspace needs one. It saves the person key in Mac Keychain and starts the host. Stop the profile before repeating sign-in. Rejoining must match its address, global team and person. A joined profile keeps its local runner database under `runner/postgres`. It never starts a workspace server or scheduler. Stopping it leaves the shared server running.

For a local test with temporary Keychain items, set `HYPERIDLE_BIN_DIR="$PWD/target/release"` and run `HYPERIDLE_TEST_KEYCHAIN=1 cargo test --locked -p hyperidle-host --test local joined_hosts -- --ignored`. This checks two separate profiles on one Mac, moving an agent, reopening the original profile and keeping the workspace online. Physical two-machine verification and signed application upgrades remain release checks.

## Existing desktop milestones and proof

The sections below describe the desktop workstream. References to Electron, Node, PGlite and npm describe the current baseline and rehearsal inputs. The wave order above governs replacement.

Use `origin/rust` as the parallel integration branch. Ship from `main` until cutover. Keep the [principles](../../docs/principles.md), [runtime](runtime.md), [service contract](contract.md) and [client design](client.md) together. These describe intent. Check each assumption against the running app. The [original assessment](current-app.md) predates the Phase 3 fixes.

The [native coverage ledger](native-coverage.md) tracks implementation bundles, open technical questions and cutover checks.

## 1. Give every developer a real local app

[Run the local app](../../applications/native/README.md) with `npm run dev:native` to start a scratch host and a Rune window. The host owns authenticated loopback HTTP and migrated PGlite. After first setup it launches the runner with its own database and spaces. Local launcher/reopen/demo (`1A–1C`, `13b84162d`), reading, writing, new conversations (`5ed4c412c`), targeted agent `@` mentions (`25828adb4`), task delegation, You, text review and conversation Find already work together on `origin/rust`. Keep this path and make it reproducible from a clean checkout.

Use the following checks when changing the developer launcher or the handoff flow.

| Work item and owner | Deliverable | Drive it by hand |
| --- | --- | --- |
| 1A · `T-rvkxj9` · Developer launcher | Add `npm run dev:native` under developer tooling in `tools/` using the existing [host](../../applications/desktop/src/native-local.ts) and [native client](../../applications/native/src/main.rs). Check prerequisites, start a fresh private profile and print its path. Wait for authenticated readiness. Show host, runner and build errors separately. Never print keys. | Start with no data, bind Ada at Studio, open Getting started. Start a second copy and prove isolation. A failed build leaves no hidden orphan. |
| 1B · `T-a5nfws` · Reopen and stop | Support `-- --profile PATH` for a known development profile. Reuse a verified live host or restart a stopped one. Window quit leaves work running. Ctrl-C in the owning terminal drains children. A second launcher never stops another owner. | Quit during work, rebuild just the window, reopen the same conversation. Kill the runner and restart it. Restart the host, verify the same person, pending draft and single runner, then stop twice. Never open installed user data. |
| 1C · `T-g2twsj` · Repeatable team | Add an opt-in `-- --demo` on a fresh profile. Build a separate staged scenario with real actions. Reuse setup helpers only from developer tooling. Include a team, two people, two agents, unrelated open asks, a corrected review, a long thread, a task with parts and a linked document. Stage the decision sequence so a tester can trigger the next event. No scheduled model calls, real credentials in fixtures or external sends. | Answer Day 7 while Tone stays open. Reject missing billing, advance the fixture, compare and approve the new wording. Restart, find the exact answer and confirm one effect. Refuse reseeding a used profile. |
| 1D · `T-nrsbse` · Live program | Use the installed program through the normal runner. Keep fixture actions separate from live runs. A person deliberately starts a task and can see login errors, pickup, waiting and completion. | Repeat the [trial reminder](../../applications/native/README.md#try-a-full-handoff) locally with Codex and Claude, one at a time. Save a result only when the task finishes and the session ends. No actual email. |

**Demo ownership.** The [Northwind fixture](../../tools/setup/src/demo-fixture.ts) already has a layout review. It does not implement the two questions and two text revisions here. Keep it intact. The launcher owns the demo flag and invokes a separate setup command in `tools/`. No shipping application imports setup code. For demo mode, start the real service with runner pickup disabled before binding the first person. Drive later steps through authenticated actions as the synthetic actors. Reopening the demo must preserve this mode. Check that no CLI starts, including after restart. Use a separate unseeded profile with the normal runner for 1D.

1A and fixture preparation can proceed in parallel. 1B needs 1A. Combine 1A–C before 1D. Use the same seed in separate profiles to compare old and new clients. Keep a short reset recipe that creates a fresh directory and preserves the old one for diagnosis. Never run two hosts over the same database.

**Where checks run.** Keep [CI](../../docs/guides/developer/testing.md#where-each-lane-runs) deterministic. Run existing unit, component, database, service, Rust and build checks. Keep native window driving, real CLIs, microphone and multi-machine exercises local. No new full-stack CI service. During development check the changed path in the actual window. Record commit, setup, steps, observed state and unresolved gaps. Repeat the whole local cycle at milestones.

## 2. Build the workflows needed for daily use

Use the [current routes](../../layers/core-ui/src/App.tsx), [desktop controls](../../applications/desktop/src/preload.ts) and [user guide](../../docs/guides/user/index.md) as the starting inventory. Keep the outcome of each workflow. Change the interaction when it saves the person work. Each row is a milestone to split into small tasks, not a single implementation assignment.

| Milestone | What to build or finish | Acceptance example |
| --- | --- | --- |
| A · Get oriented and start work | Navigation, recent and new conversations, participants, mentions, ordinary thread replies, own plain-text edits, follows, notifications, Find or Ask, deep links and return position. Carry drafts and selection across navigation. (New conversations and agent `@` mentions already landed on `origin/rust`; React Reply is an ordinary send with no nested replies.) | Start a group conversation from scratch. Address one agent, follow a notification, inspect its source, then return to unfinished writing without losing place. |
| B · Run a team | Your page and preferences, people and teams, agent setup (profile, discipline, teams, owner, instructions, routines), default team runner, folder picker, folder bindings, pause and runner health. | Add an agent, give it a scratch repository, run a task, disconnect the folder and recover a missing program from inside the app. |
| C · Coordinate parallel work | Work list and task detail, parts, dependencies, ownership, linked documents and attachments, assumptions, criteria, progress, steering, handoffs, pause, resume, cancel, retry where supported, archive and session stop. Extend You and reviews beyond text-only cards. | Split one task between two agents. Correct a shared assumption while one is busy. Confirm what each received, keep an unrelated question open and verify final evidence for each part. |
| D · Join and move work | Persistent workspace identity, Mac credential storage, browser sign-in and cancellation, TLS and version checks, runner ownership and Move here. Keep one workspace active. | Join from two machines. Move an assignment, disconnect and replay a pending report once. Switch between servers with colliding IDs during a send. Prove keys, drafts, folder links, queues and reports stay separate. Revoke access and verify visible and accessible text clear. |
| E · Build shared knowledge | Document tree, Markdown editing, comments and quotes, visibility, publishing, proposals, conflict recovery and links from tasks and search. Include agent edits and writeback. | Two authors edit the same passage. Preserve both changes, reattach or explicitly detach a comment, review the exact revision and recover it from a later task. Never silently discard unsupported content. |
| F · Reuse work and inspect rich results | Workflows (step chains, schedules, events, manual runs), plugin install, enable/disable, remove and contribution restore, generated apps, pinned feedback, reviews of documents and artifacts, huddles and dictation. Separate generated HTML from trusted call controls. | Run a scheduled workflow with the window closed. Inspect a generated page and pin a correction. Check the next revision. Restore an edited plugin contribution. On real devices check dictation and a call through mute, reconnect and hangup. |

Start A and B after the local stack. C joins them. Start the identity and storage work in D alongside A, before using personal data. E can proceed on scratch data once navigation and revision identity are stable. Split F into automation, artifacts and audio. Automation depends on team and task ownership, artifacts on revision review, audio on the desktop host. Use [Phase 2 findings](../phase-2/README.md) as leads for those tasks. None of the probes proves a shipping feature.

### Dependencies to settle before building the screens

- **B and D need local controls.** The [current control handler](../../applications/runner/src/runner-control.ts) expects an Electron parent. The [native socket](../../applications/runner/src/native-lifetime.ts) advertises programs. Keep fd 3 for parent loss. Give the host and runner a separate inherited duplex channel for state, take, notices and shutdown. Reuse the handler through a port adapter. Correlate replies with request IDs. The window asks the host over private local IPC for runner state, Move here and folder list, add and remove. The Mac picker supplies paths. Reuse [folder rules](../../applications/desktop/src/folder-entries.ts). Test a dropped connection during a move by reading ownership again before offering another attempt.
- **D needs a joined host.** First prove system HTTPS, browser sign-in, cancellation and protocol checks with a test server. Replace hardcoded loopback endpoints across all native requests with one verified connection for the active workspace. Keep loopback for local use. In joined mode supervise only the local runner. Verify no local workspace database or scheduler starts and Stop leaves the shared server running. Keep visible reads on HTTP. Test wake and revocation before deciding if notifications need push.
- **F needs two distinct Mac integrations.** First open an existing generated app in an isolated WebKit view, resize it and follow a pin. Verify it cannot use native controls or the microphone. Separately test a trusted call surface with existing signaling, real audio, echo cancellation, mic permission and speech teardown. Decide how to host each surface in Rune from those results. A call signaling requirement alone does not change how ordinary screens refresh.

## 3. Replace the installed app

- **Package early.** Once the local stack works, build a development app that starts without a terminal or a globally installed Node. Include host, runner, both migration sets, the private PostgreSQL runtime, bundled plugins and speech helper. Check tray, login, power, appearance, notifications, URLs, offline launch, Quit versus Stop and crash recovery. Keep shared scheduling on the server.
- **Map the installed profile before writing an importer.** Use the [installed paths](../../applications/desktop/src/main.ts) on copies. Retain the local database in `userData/hyperidle-pg` and verify the existing local identity from `secrets.json`. Read the current runner store rooted at `userData`, configured space roots (default `~/.hyperidle/spaces`), folder links and settings. Record the destination for each under its verified workspace and person. Never infer ownership from matching filenames. Preserve ambiguous stores for recovery. The scratch `key`, `runner/` and `spaces/` layout is not an upgrade format.
- **Rejoin shared accounts.** The old [credential reader](../../applications/desktop/src/safe-credentials.ts) uses Electron safeStorage. Ask for browser sign-in once on migration, store the new credential in Keychain and match workspace and person before unlocking any parked work. Test cancellation and a different account. Do not export decrypted keys or silently start a new local workspace.
- **Rehearse on copies.** Inventory the installed local database, shared server identity, credentials, settings, drafts, runner database, pending reports, spaces, folder links and installed plugins. Assign each an owner and destination. Reuse unchanged stores. Stop writers, back up and verify restore first. Reconcile in-flight work before allowing pickup. Restore keeps workspace identity. An independent clone receives a new one. Never import a disposable profile into production.
- **Use it for real work.** After A–F and the restore rehearsal, repeat a representative week on a controlled workspace. Record every return to Electron and why. Resolve missing workflows first. Then compare [attention under load](../../docs/principles.md#one-test-of-attention), typing, question arrival, review effort, idle traffic and resource use on the same workload. Optimize measured problems here. Fix data loss or unusable interactions whenever found.
- **Prove two updates separately.** The [current updater](../../applications/desktop/src/auto-update.ts) belongs to Electron. First test whether it can install a signed native successor on a copy. If that fails, plan a one-time signed installer handoff from the last Electron release. Retire that handoff after the documented upgrade window. Separately select and prove a native updater across two signed native releases, including interruption, invalid signature and relaunch. A ZIP alone proves neither path.
- **Move release checks with the app.** The [release guard](../../.github/workflows/release-guard.yml) reads Electron package and manifest paths and requires both DMGs. Change those inputs, publishing scripts and checksums together before removing the old paths. Verify both architectures on real targets. A single hosted Mac build does not prove Intel support. Keep the [Homebrew cask](../../deploy/homebrew/Casks/hyperidle.rb) on its current Apple Silicon scope and verify the separate Intel download.
- **Prove distribution.** Follow the [release checklist](../../docs/deployment/releases.md) on Apple Silicon and Intel. Verify signing, notarization, DMG, update ZIP, checksums, Homebrew, microphone permission, update from the previous release and interrupted upgrade recovery. Verify shared browser sign-in and direct links. Verify every remaining workspace entry point has a native destination before removing web assets.
- **Switch once.** Compare counts, relationships, permissions, file contents and outstanding work before and after migration. On failure stop the new writer, preserve diagnostics and restore the verified snapshot before reopening the old app. Prevent writes during this rehearsal. Once new writes begin, preserve them during recovery. Never restore a stale snapshot over them. Move all callers and data together. Delete replaced Electron paths, packaging and obsolete probes after every retained path has a replacement. Keep one writer per store.
