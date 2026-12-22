# Rust architecture proposal

Phase 2.5 · For discussion. [Product principles](../../docs/principles.md) · [Current app assessment](current-app.md) · [Current architecture](../../docs/architecture/overview.md)

**Build one native Rust desktop around the work people already do.** Start with Rune on macOS. Keep the current TypeScript workspace and runner for the first complete user journey. The desired end state has one client, one authority for shared work and one runner on each participating computer. Replacing either backend component is a separate decision. A rewrite that only replaces the screen must still make a real task easier.

## What earns a place first?

Priority here means order of proof. It says nothing about usage frequency. The walkthrough covered a small sample. Existing features stay in scope until the founder says otherwise.

| Order | What the person can do | Why now | What the first implementation must leave possible |
| --- | --- | --- | --- |
| First complete journey | Start locally, ask an installed agent to do a task, leave, return from You, answer a question, inspect a result, request a correction, accept the new round and find the decision again. | One path crosses intent, execution, review and recovery. It exposes a shallow port that only does chat. Principles 1–3, 5–7, 11–13. | Address a specific part, question, review round and piece of evidence independently of the current page. Preserve task links, attribution and answer history. |
| Next, real teamwork | Join an existing workspace, hand a part to another agent, pause it, resume on the right machine and recover after disconnect. Compare two unrelated requests and deliberately leave one waiting. | The [handoff gaps](current-app.md#what-the-next-agent-actually-gets) have higher consequences than missing a formatting option. Principles 3, 4, 7, 9, 10. | Separate person, agent, runner and workspace identities from day one. Let assignments change without transferring private credentials. |
| Next, durable knowledge | Write and review a document in place, correct a passage, recover a conflicting edit, reuse the decision through Find or Ask. | A task ends while the reason for a choice remains useful. Principles 5, 6, 8, 12. | Keep original Markdown, stable document identity, revision, quoted context and source links. A review can refer to an earlier version. |
| Extend proven paths | Teams, agent setup, program choice, folders and services, Move here, workflows including loop-back, follows and plugin install, detach and restore. | Each extends who does the work or how it starts. Build the second real caller before generalizing. Principles 7–10, 13. | A scheduled action can run with no window. An installed program advertises its name and abilities. A plugin contributes editable team material. |

## What should block the framework choice?

Apply the [five priorities](../../docs/principles.md#our-priorities-in-order). Focus on everyday English writing, reading and correction. A demonstrated failure that makes those tasks hard warrants a pause. Test VoiceOver with the actual interface and physical audio with working calls. Neither requires a separate sign-off to choose the UI framework.

## Before building the first journey

**Try the interactions most likely to rule Rune out.** In the existing pilot, test these with representative existing content. None of these tests requires a full feature port.

- **Writing.** Try composition with a real input method, VoiceOver, selection across messages, undo, dictation and long documents. Move text across an open comment, including repeated phrases. It must follow the right passage or ask for reattachment. Check formatting, slash commands, dragging blocks and edits made while reading. A successful chat input says little about an editor.
- **Artifacts.** Inventory real HTML messages, task descriptions, documents and previews. Try a separate OS WebView only on demand. Preserve interactivity, viewport controls and pinned page comments. Verify nested content cannot use host commands, credentials, network or media outside the existing policy. If most artifacts are simple, test a smaller representation separately. Never silently downgrade saved pages.
- **Calls.** Exercise two people speaking, echo cancellation, device changes, interruption, hangup and local transcription without attributing the other voice to the local speaker. Compare native audio with an isolated system web surface. Keep media permissions and speech data separate from untrusted artifacts.

**Proceed if** everyday reading, typing and correction work natively and each special surface has a credible path. One essential failure, such as inaccessible text, is enough to pause. An occasional embedded page is reasonable. If everyday writing also needs a browser, compare the remaining native benefit with the cost of maintaining two interaction models. No standing Rune fork. First try a small upstream fix. An enduring fork or our own framework needs a separate ownership decision.

**Separate product gaps from port failures.** Replay the same example through the current service before comparing clients. Inspect the prompt for the part’s own criteria, search for the chosen answer and recover from a review with no task. Record the [known discrepancies](current-app.md#what-the-next-agent-actually-gets). Where the shared behavior blocks the journey, correct it once at its source and repeat the baseline in both clients. No extra desktop rules to paper over a missing server result. This is a Phase 3 test plan, not a cleanup project now.

**Platform scope.** Preserve the [shipping Mac targets](../../docs/deployment/releases.md), Apple Silicon and Intel, and the shared server deployment. Keep platform-specific functions small and local. Windows and Linux desktop support remains an option without a commitment or a portability layer.

### What the existing service needs to provide

| When needed | Minimum change and proof |
| --- | --- |
| Toolkit checks | None. Use disposable content and the pinned pilot. |
| First local journey | Use existing actions and one isolated profile. Before testing long histories add bounded reads around a message and revalidation of the loaded range. Verify a change to an older message and a lost permission without refetching all history. Before counting approval as complete, make verdict settlement and required wakes atomic. Interrupt the write and verify no half-applied decision. |
| Before joining or using personal data | Establish persistent workspace identity, identity checks on wake and compatibility checks. Reuse identical user and thread IDs in two test workspaces and prove no draft, agent key or queued report crosses between them. |

These are targeted service changes, not features we assume exist today. A failure reproduced through the existing client or directly through the action belongs to the service baseline. It can block shipping without disqualifying Rune.

## Who owns what?

| Owner | Owns | Does not decide |
| --- | --- | --- |
| Rune window process | Navigation, reading position, focus, selection, drafts, pending sends and menus | Who can read, whether a task advanced or whether an agent ran |
| Desktop background process | Tray, notifications, startup, local service discovery, child supervision and explicit Stop | Task scheduling, program execution or user decisions |
| Workspace, local or shared | People and access, messages, tasks, documents, review rounds, schedules, who owes the next action, accepted reports and outstanding delivery | How to render a page or run a local CLI |
| Local runner | Agent keys, local folder and service bindings, process handles, program continuation, pending reports and local recovery | Whether its old assignment is still valid or a verdict counts |

The desktop has two process lifetimes and ships as one signed bundle. The background process starts independently of the window and survives its crash. It exposes local connection details and lifecycle controls to the signed-in user. The window calls the workspace directly. No task traffic needs to pass through the tray. In local mode a background host starts the existing workspace on authenticated loopback and the runner separately. In joined mode it starts only the runner and connects to the shared service over HTTPS. For the proof use the existing processes directly. Replacing Electron in a distribution still requires a standalone Node runtime, PGlite assets and supervision until their owners are replaced. The browser UI has no future parity requirement. Keep the shipped app usable during proof. No permanent dual client.

Closing the window leaves work running. Kill the window during a live task and reconnect without starting a second runner or opening the database twice. Ordinary Quit keeps the background owner available in both modes. Explicit Stop explains what is active, stops accepting new assignments, drains work and reports while storage is available, records unresolved attempts, then closes owned storage last. Never stop a shared server from the desktop. The workspace schedules workflows even without a visible window. A shared server may queue work while its runner is absent.

### Keep the Rust code small enough to change

Start with one application crate. Put startup and lifetime in the entry point. Keep each screen’s state, actions and Rune views together by feature. A conversation owns its reading position and composer. A review owns the selected round. Both link to the same task by ID. A small shared client handles authentication, request limits and decoding. Worker results return with the originating identity and request generation. Ignore late results after navigation, cancellation or switching. No database access in views, duplicate task rules, global event bus or framework around Rune.

Use existing authenticated actions. Keep typed Rust inputs and responses for the subset consumed. Exercise them against real server responses, including refused and unknown variants. An unknown card stays visibly unsupported and cannot be approved. Change one action and its callers together. If maintaining duplicate shapes becomes a recurring source of failures, revisit generation then.

Example for a contributor adding a review reason. Define the meaning and validation once in the workspace, expose it through the same action to people and agents, display it on the relevant round and prove rejection and resubmission against a real server. Adding a CLI instead belongs in the runner adapter and its advertised program data. Neither change should require editing unrelated screens.

## Follow one decision through the system

1. **Start.** The person describes a task and what counts as done. The workspace records the assignment and its wake together. The runner receives the task’s own criteria and reasons, relevant parent goals, current decisions and prior handover notes under its own access. Verify the actual prompt handed to the program. The current app can collect more than it presents.
2. **Ask.** A question has an author and an identity independent of the newest message. You links to that exact question. A person can read around it and come back to the same position. The answer stays discoverable by its selected words. The workspace records which question was answered. Only execution evidence can say work resumed.
3. **Review.** Start with an inspectable text result. Tie evidence to the exact revision checked. A change makes earlier checks historical. The workspace checks the active round before changing task state. An older reply remains a reply. Commit a verdict, its task transition and required delivery together or leave none committed. Test a crash between them before trusting the loop.
4. **Correct.** Compare the next result with the instruction. A new decision does not imply other assignments have adopted it. Show what is known about each affected part. Keep disagreements and missing evidence explicit. A human should not need to relay the decision.

### Reads, writes and interruptions

- **Reads.** Use HTTP for the first local journey. Refresh when opening, returning to focus and completing a write. While visible, use one cancellable refresh loop for the active work, with backoff on failure. Begin with the pilot’s two seconds as an experiment. Page recent messages and fetch around an older target by ID. Keep a bounded window anchored on the reader’s message, including after deletion. The pilot’s “Show earlier” eventually mounted everything. Test typing, copy and selection across the boundary.
- **Freshness.** Skip a new WebSocket client for this proof. Recheck access and changes to loaded older content as well as new arrivals. A recent-message cursor alone misses edits and withdrawals. Measure idle traffic, time to see a question, stale display after revocation and battery cost. If background notifications, calls or shared use require faster signals, compare the existing server’s push path with one workspace-level change request. Choose one routine refresh mechanism. A missed signal must be recoverable by reading current state.
- **Writes.** Persist a scoped pending message and its existing client key before sending. On a lost reply reconcile sender, thread, key and content, or retry the identical operation with that key. Never guess success from matching prose. For documents use the expected version and preserve both authorized edits on conflict. For an uncertain action without a safe retry, read back and reconcile before retrying. After a crash around external CLI launch, surface uncertainty when execution cannot be established. Never blindly repeat external effects.
- **Privacy and switching.** Start with one active workspace per desktop. Bind local state to a stable server-issued workspace ID, person and relevant object or agent. Partition queues, folders, keys and continuations too. On switch freeze and drain or park old work, then verify the new identity. On loss of access clear protected content, selection, accessible text, drafts and pending actions from that context. On transport failure hide unverified content but preserve scoped drafts for recovery. A superseded runner cannot replay under another owner.

## How far should Rust go?

- **Rune first.** The [pilot](https://github.com/idle-builders/hyperidle/commit/3541bbf1df73f25cbb8abee7ec0a56d1b7db0b60) proved native read, compose and recovery on a Mac. At 80 mounted rows headless typing took 0.53 ms median versus 5.44 ms at 1,000. That measures rendering work, not perceived latency. A full 1,000-message read was about 408 KB. Bound both rendering and reads before blaming the toolkit. Only consider our own Rust UI framework if an essential interaction fails, a small upstream change cannot fix it and owning text, input, accessibility and platform support is cheaper over time.
- **Runner next if earned.** It is the natural next Rust candidate because it owns local processes and determines whether a joined installation can drop Node. Replay Claude and Codex startup, streaming, steering, cancellation, worktrees, credentials and crash recovery against the same cases. Count shipped runtimes and maintenance effort before switching. Local mode still needs the workspace runtime.
- **Workspace last if earned.** Preserve PGlite locally and PostgreSQL remotely for now. A Rust workspace must demonstrate simpler distribution or maintenance across both modes with the same behavior. Compare real migration, search, transaction, concurrent writes, backup and recovery costs before choosing storage. No second SQL dialect in the first phase. Require substantial use and hard-to-replace capability for every dependency. Count embedded engines, toolchains and code we maintain ourselves.

## When to switch

**After the feasibility checks, build the local journey in a disposable profile.** Run it with a real installed program, compare against the current app on the same task and record correctness, time to the right action, interruptions, lost work and recovery steps. Repeat after a lost reply and restart. Check the [attention exercise](../../docs/principles.md#one-test-of-attention) separately. Failure on any wrong decision, duplicate effect, inaccessible essential action or lost draft blocks expansion. If it adds effort, revisit the design before porting more screens.

**Before real data or replacement**, prove workspace separation with colliding IDs, access withdrawal, shared sign-in and server version mismatch. Refuse incompatible writes and explain which side needs updating. Prove backups and restore across workspace, runner and plugins, signed updates on both current Mac architectures, login, power, tray, notifications, appearance, deep navigation and every retained workflow above. Rehearse a complete migration on copies and verify counts, relationships and recovery. Move all callers and data together, then remove replaced code and the pilot. Any unavoidable one-time importer needs an explicit removal point. No product capability is retired by this plan.
