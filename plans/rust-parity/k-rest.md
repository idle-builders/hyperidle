# Area K — Remaining files, cross-cutting surfaces, and unmapped tests

Standalone `hyperidle-server` drops old automatic fallbacks for bundled and installed plugins: omitting `HYPERIDLE_BUNDLED_PLUGINS_DIR` hides all bundled plugins from `search_plugins` and omitting `HYPERIDLE_INSTALLED_PLUGINS_DIR` breaks every `edit_plugin` install (whereas old fell back to `<repo>/plugins` and derived `<dirname(dbUrl)>/installed-plugins` automatically).
Native database migrations (`crates/storage`) add single-transaction advisory-locked application with SHA-256 history verification and downgrade rejection across both stores, and introduce five new server migrations (`0131`–`0135`) plus one runner migration (`0008`) where `0134` clears all non-system AI agent keys on email-based shared DBs and `0135` aborts migration on existing `users.email` rows.
Startup env contracts tightened across server and runner: partial or non-HTTPS OIDC sign-in config now fails fast instead of silently booting without OIDC, `PORT` rejects non-`u16` and binds an ephemeral port on `0`, server `/api/health` version now reads `HYPERIDLE_VERSION` instead of `package.json`, `PG_POOL_SIZE` and Postgres TLS (`verify-ca`/`verify-full`/`sslrootcert`) are dropped, and the runner replaces `HYPERIDLE_DATA_DIR` with local PostgreSQL `DATABASE_URL` plus mandatory `HYPERIDLE_SPACES_DIR` and HTTPS/loopback `HYPERIDLE_SERVER_URL`.
Independent walks of all 20 HTTP actions, 15 agent MCP catalog actions, HTTP routes, 20 `EventBus` event types, 25 database tables (264 columns), 9 scheduled timers, and 24+ environment variables confirm that all other observable gaps are already captured in reports A–J (while correcting two factual slips: `HYPERIDLE_WS_TOKEN_TTL_MS`/`HYPERIDLE_WS_TOKEN_MAX` existed in old too, and the 15-tool MCP catalog names match identically on both sides).
Across the 37 previously unmapped old test files (222 individual scenarios), core domain invariants, document/user/plugin actions, and migration integrity are well covered in Rust, while 8 brownfield migration tests, governance/scaffolding drift guards, `return-status` hook/real-binary enforcement tests, `PG_POOL_SIZE`, and PGlite fixture lifecycle tests have no Rust equivalent (`none`).

## Results

### Environment variables & startup contracts

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| K1 | Bundled plugins folder and installed plugins storage directory when env vars are unset | `applications/remote-server/src/create-server.ts:66-70,91`, `layers/core-api/src/installed-plugins-dir.ts:8-10` | `crates/server/src/main.rs:162-169` | same | Without the variables the server reads the checkout's `plugins` and keeps installs in `installed-plugins`. The old server put that folder beside its own database; with PostgreSQL there is no such place, so it is the folder the server starts in. | medium |
| K2 | Partial or malformed OIDC sign-in configuration (`HYPERIDLE_SIGN_IN_ISSUER`, `HYPERIDLE_SIGN_IN_CLIENT_ID`) at server startup | `applications/remote-server/src/index.ts:47-51` | `crates/server/src/main.rs:122-131`, `crates/server/src/join.rs:125-133` | differs | With either sign-in variable missing or empty, sign-in is off, as before. Kept (shared sign-in as built): a set issuer that is not HTTPS or loopback, or has a query, fragment, credentials or spaces, stops the start with `Invalid sign-in configuration`; the old server found out at the first sign-in. `--shared-schema`, which is new, needs sign-in. | medium |
| K3 | Standalone runner startup env vars (`HYPERIDLE_DATA_DIR`, `HYPERIDLE_RUNNER_DRIZZLE_DIR`, `HYPERIDLE_SERVER_URL`, `DATABASE_URL`) | `applications/runner/src/runner-entry.ts:35-44`, `applications/runner/src/index.ts:108-115` | `crates/runner/src/main.rs:75-96` | differs | Old runner requires `HYPERIDLE_SERVER_URL`, `HYPERIDLE_API_KEY`, and `HYPERIDLE_DATA_DIR` (creating local PGlite DB inside it), accepts optional `HYPERIDLE_RUNNER_DRIZZLE_DIR` and optional `HYPERIDLE_SPACES_DIR` (falling back to `<dataDir>/spaces` in dev or `~/.hyperidle/spaces`), and allows any `HYPERIDLE_SERVER_URL`. Native runner drops `HYPERIDLE_DATA_DIR` and `HYPERIDLE_RUNNER_DRIZZLE_DIR`, requires local-only `DATABASE_URL` (Unix socket or loopback IP, no `sslmode=require`), and requires `HYPERIDLE_SPACES_DIR`. | medium |
| K4 | `PORT` environment variable parsing and `PORT=0` behavior | `applications/remote-server/src/index.ts:46` | `crates/server/src/main.rs:107-111,173-175` | differs | Anything but a port number gives 3001, as before. Kept: `0` takes any free port, which the Mac's own host uses, and `"80x"` is not read as 80. | low |
| K5 | Server version reported on `GET /api/health` (`HYPERIDLE_VERSION` vs `package.json`) | `applications/remote-server/src/create-server.ts:34-36`, `layers/core-api/src/app.ts:151` | `crates/server/src/main.rs:117-121`, `crates/server/src/lib.rs:220-224` | same | Unset or blank, the server reports `1.0.0`, so Mac apps can join without any setting. `HYPERIDLE_VERSION` still overrides it. | low |
| K6 | `HYPERIDLE_WS_TOKEN_TTL_MS` and `HYPERIDLE_WS_TOKEN_MAX` env var parsing | `layers/core-api/user/src/upgrade-token-store.ts:35-51` | `crates/server/src/live.rs:32-41` | same | Same variables and defaults (trimming surrounding whitespace); checked on a running server. A value that is not a whole positive number gives the default (the old server read `30s` as 30). | low |
| K7 | `CODEX_HOME` env var for Codex owner login `auth.json` lookup | `layers/agent-execution/harness-registry/src/codex-app-server-adapter.ts:110` | `crates/runner/src/lib.rs:321-334,405-408` | differs | Both read `CODEX_HOME` with fallback to `$HOME/.codex`. Old uses `??` (leaving empty `CODEX_HOME=""` as `""`); native treats empty `CODEX_HOME` as unset, resolves to an absolute path, and fails with `"CODEX_HOME or HOME is not set"` if neither variable is set. | low |
| K8 | `PG_POOL_SIZE` positive-integer validation and Postgres TLS options (`verify-ca`, `verify-full`, `sslrootcert`) | `framework/db/src/connection.ts:16-61`, `framework/db/src/pg-ssl.ts:19-63` | `crates/server/src/main.rs:79-91,133` | differs | All `sslmode` choices and `sslrootcert` as before. `verify-full` now checks the host name given: the old driver checked `localhost` when the host was an IP address. `PG_POOL_SIZE` is gone: the server holds one connection and has no pool. | low |

### Database migrations & schema

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| K9 | Database migration atomicity, history hash verification, downgrade refusal, and shared-schema upgrade mutations (`0134`, `0135`) | `framework/db/src/migrate.ts:31-82`, `framework/db/src/migrate-pg.ts:19-65`, `framework/runner-db/src/migrate.ts:31-85` | `crates/storage/src/lib.rs:94-200`, `framework/db/drizzle/0134_runner_devices.sql:1-5`, `framework/db/drizzle/0135_provider_identity.sql:1-16`, `crates/server/src/main.rs:42-67` | differs | Kept on purpose: history hashes, the lock, one transaction and refusing a newer database. A fresh install migrates from empty in both stores; old databases are not imported. | high |
| K10 | Baseline DDL parity across all 130 old server migrations (`0000`–`0130`, 17 tables) and all 8 old runner migrations (`0000`–`0007`, 8 tables) | `framework/db/drizzle/0000_easy_ted_forrester.sql`..`0130_workflow_chain.sql`, `framework/runner-db/drizzle/0000_runner_init.sql`..`0007_agent_run_config_login.sql` | `framework/db/drizzle/0000_easy_ted_forrester.sql`..`0130_workflow_chain.sql`, `framework/runner-db/drizzle/0000_runner_init.sql`..`0007_agent_run_config_login.sql` | same | | medium |

### Actions, MCP catalog, harness events, scheduled jobs & domain rules

| # | Result | Old | Native | Verdict | What differs | Weight |
|---|---|---|---|---|---|---|
| K11 | Full HTTP action surface (20 actions at `POST /api/actions/<name>`) and agent MCP action catalog (15 actions: `DOCUMENT`, `TASK`, `THREAD`, `USER`, `PLATFORM`) | `layers/core-api/src/actions/compose.ts:681-740`, `applications/runner/src/index.ts:117-129` | `crates/server/src/lib.rs:238-336`, `crates/runner/src/actions.json` | same | (Note: I34 misstated 3 catalog names in prose; both old and native expose the exact same 15 MCP action names, with the 2 description diffs already recorded in I34.) | high |
| K12 | Claude `stream-json` result error detection and malformed stdout line handling | `layers/agent-execution/harness-registry/src/harness-event-normalization.ts:36-78,125-185` | `crates/runner/src/lib.rs:519-592` | differs | Old treats Claude `result` as an error only when `is_error === true` and converts unknown/non-object JSON lines into `UnknownHarnessEvent` error events while continuing to read stdout. Native also treats any `result` whose `subtype` starts with `"error"` as a failure (`"Claude turn failed"` fallback), aborts immediately with `InvalidData` (`"Expected JSON object from program"`) on non-object JSON lines, and returns `"Program ended before result"` if stdout closes before a `result` event. | low |
| K13 | Runner polling timers (queue drain, inbox sweep, pending-report retry) and WS keep-alive timeout | `layers/agent-orchestration/run-orchestration/src/start-runtime.ts:397`, `layers/agent-orchestration/src/runner/agent-runner.ts:421`, `applications/runner/src/index.ts:184,450`, `applications/runner/src/pending-report-retrier.ts:32` | `crates/runner/src/worker.rs:601-634`, `crates/runner/src/main.rs:150-165`, `crates/runner/src/worker/live.rs:10-24` | differs | Old runs three independent `setInterval` timers (1 s queue drain, 30 s inbox sweep, 10 s pending-report retrier) plus a 30 s WS ping without a pong/subscribe timeout. Native consolidates polling into one event-driven loop woken immediately by WS nudges (`idle_seconds()` sleeps 1 s while active, otherwise `clamp(1..=30)` s until the earliest pending request, claim expiry, or due report) and keeps the 30 s WS ping while adding 5 s connect/subscribe/ping-timeout reconnection. | low |
| K14 | `edit_plugin` pure invariants (`one_change`, `id_with_source`, `plugin_id_required`) and strict wire schemas (`folder`/`git`/`zip`/`bundled`, rejecting `git.ref`, `factory` scope, and `search_plugins` `state: "removed"`) | `framework/domain-model/src/actions/platform.ts:16-205` | `crates/server/src/plugin_input.rs:1-120`, `crates/server/src/plugins.rs:1-35` | same | | medium |
| K15 | `org_edges` idempotent `(from_user_id, mechanism, target)` upsert and case-insensitive `discipline` edge resolution (`resolvedUserIds`) | `layers/core-api/user/src/org-edges.ts:53-127` | `crates/server/src/directory.rs:130-185`, `crates/server/src/user_links.rs:85-115` | same | | medium |
| K16 | `agentSpaceSlug` directory slug derivation (rewrites `"<Program> for <Owner>"` runs to `"Claude for <Owner>"`, strips `/\\<>:"\|?*` & control chars, collapses whitespace to `-`, trims `-`, caps at 64 UTF-16 units, fallback `"agent"`) | `framework/domain-model/src/agent-space-name.ts:1-14` | `crates/runner/src/spaces.rs:67-105` | differs | Same rules across normal names; native additionally falls back to `"agent"` if the cleaned slug is literally `"."` or `".."` (`component(&value).is_ok()`), whereas old returns `"."` / `".."`. | low |
| K17 | `versionFits` major-version compatibility rule (same leading integer major fits; different major fails; missing/empty/non-numeric fails open) | `framework/domain-model/src/version-fit.ts:8-15` | `crates/domain/src/lib.rs:9-19` | same | (Call-site differences on missing `/api/health` version and runner skipping the check are already in J27 and I69.) | low |
| K18 | `RESERVED_SPACE_NAMES` and `validateSpaceFolderName` (`INVALID_NAME` for empty/`.`/`..`/`/`/`\`; `RESERVED_NAME` case-insensitive across all 14 reserved names) | `framework/domain-model/src/space-folder.ts:1-32` | `crates/runner/src/folders.rs:45-70` | same | (Native also rejects embedded NUL `\0` with `INVALID_NAME`.) | low |

## Disposition of all 67 source files (`unsrc.txt`)

Every file in `unsrc.txt` was read in full and mapped either to an existing report row (`A`–`J`), a new `K` row above, or confirmed as pure wiring/types/dev-config with no independent observable result.

| Old source file | Disposition |
|---|---|
| `framework/event-bus/src/events.ts` | Event types & `objectEvent` decoder — observable subscribers covered in G29, G35, G71, G72, G77, G79, H20, H22, H29, H56, I31, I37, I43, I44, I46; unused bus events have zero production subscribers. |
| `layers/agent-orchestration/src/services/run-orchestration-composition.ts` | Pure wiring/composition root — no independent observable result (behaviors covered across Area I). |
| `layers/agent-orchestration/run-orchestration/src/contracts.ts` | Pure TypeScript port/interface declarations — no observable result. |
| `framework/domain-model/src/run-bake.ts` | Baked run config, `toBakedContextDocuments` (`agentBindingId` from `parentKind === "agent"`), and resume payload shapes — covered in I20, I22, I30 (`crates/runner/src/bake.rs`). |
| `layers/agent-orchestration/run-orchestration/src/agent-run-config-store.ts` | `agent_run_config` persistence (`harnessType`, `modelId`, `modelProvider`, `modelOptions`, `spacePath`, `login`) — covered in I7, I8, I9, I56. |
| `framework/domain-model/src/actions/platform.ts` | `search_plugins` / `edit_plugin` schemas, descriptions, and `editPluginInvariants` — covered in K14 (and H31, H35, H38, I34). |
| `layers/agent-execution/harness-registry/src/harness-event-normalization.ts` | Claude/Codex stdout event normalization — covered in K12 (and I37, I63). |
| `framework/domain-model/src/errors.ts` | Error classes and dead `ASSISTANT_TURN_TIMEOUT_MS` constant (zero production callers) — HTTP error mapping covered in G10, H59; task dependency/transition errors in G16, G21. |
| `layers/core-api/settings/src/plugin-contributions.ts` | `plugin_contributions` DB helpers (`recordContribution`, `markDetached`, `clearDetached`, `forgetContributionsExcept`) — observable detach/reinstall/restore behaviors covered in H31, H37, H39. |
| `layers/core-api/user/src/org-edges.ts` | `org_edges` CRUD/upsert and case-insensitive `resolveDisciplineUsers` — covered in K15 (and H14, H16). |
| `framework/domain-model/src/types.ts` | Shared enum tuples (`TASK_STATES`, `MODEL_TIERS`, `AGENT_CATEGORIES`, `HARNESS_TYPES`, `RUN_PROGRAMS`, `ORG_EDGE_MECHANISMS`, `SCOPE_KINDS`, `TASK_OUTCOME_VERDICTS`) and `scopeKindToLabel` (`"Shared"`/`"Team"`/`"Private"`) — covered in G13, I1, E-series, H-series. |
| `layers/core-ui/playwright.config.ts` | Development test-runner config (Playwright E2E) — no production observable result. |
| `layers/agent-execution/harness-registry/src/return-enforcement.ts` | Per-session return gate state machine (`observe`, `waiting`, `resumed`, `evaluate`) — covered in I38, I39, I40. |
| `framework/domain-model/src/session-request.ts` | Zod schemas for `agent_session_requests` (`task`/`assistant`/`knowledge`/`review_resume`) — covered in I42. |
| `framework/harness-capability/src/harness/harness-capability-descriptor.ts` | Pure TypeScript capability descriptor types — discovery behavior covered in I10. |
| `framework/harness-protocol/src/harness/tool-seam.ts` | Pure TypeScript tool-seam types and `ok()`/`err()` helpers — no independent observable result. |
| `layers/agent-orchestration/run-orchestration/src/errors.ts` | Runner error classes (`GitMountError`, `ConcurrencyLimitError`, `TargetAgentNotRunnableError`, `NoEligibleHarnessError`, `PoolAtCapacityError`, `NoAvailableHarnessError`) — failure classification and missing git mount/pool covered in I11, I43, I57. |
| `framework/runner-db/src/migrate.ts` | Runner PGlite migration runner & `isRunnerDowngrade` — covered in K9. |
| `framework/db/src/migrate.ts` | Server PGlite migration runner & `isDowngrade` — covered in K9 (and J38). |
| `framework/domain-model/src/session-activity.ts` | Pure TypeScript `ActivityEntry` union types — no observable result. |
| `framework/db/drizzle.config.ts` | Dev CLI config (`drizzle-kit`, inlines `pg-ssl` helpers) — SSL/migration behavior covered in K8, K9. |
| `framework/db/src/migrate-pg.ts` | Shared-cluster PostgreSQL migration CLI — covered in K9 (and H62, J46). |
| `framework/runner-db/src/connection.ts` | Runner DB connection factories (PGlite / Postgres) — covered in K3, K9. |
| `framework/db/src/pg-ssl.ts` | Postgres `sslmode` / `sslrootcert` parsing and URL sanitization — covered in K8 (and J48). |
| `framework/db/src/connection.ts` | `PG_POOL_SIZE` parsing (default 10) and DB connection factories — covered in K8 (and J47, J48). |
| `applications/desktop/src/preload.ts` | Electron IPC preload bridge (`window.__HYPERIDLE__`) — all exposed user features (`join`, `runner`, `folders`, `speech`) covered in J24–J35, I53, I58. |
| `layers/core-api/src/actions/install-plugin-outside-server.ts` | Demo-seed wrapper calling `edit_plugin` outside HTTP — demo seeding covered in J45. |
| `layers/agent-orchestration/tool-handlers/src/tool-types.ts` | Tool definition types & `toClaudeToolSpec` JSON-schema adapter — MCP tool exposure covered in I34, K11. |
| `layers/core-api/user/src/user-key.ts` | 32-byte hex `newUserKey`, SHA-256 `findUserByKey`, `findPersonByEmail`, `giveUserKey` — covered in G2, H45, H47. |
| `layers/core-api/user/src/factory-writers.ts` | Idempotent `insertUserIfAbsent` and `setAgentsStatus` helpers — covered in G35, H38, H61, J42. |
| `layers/agent-orchestration/src/runner/core-door.ts` | HTTP action client (`POST /api/actions/<name>` with `X-API-Key` & `X-HyperIdle-Run`, returning `200`/`422`/`403` JSON and throwing on other statuses) — covered in I36. |
| `layers/core-api/user/src/action-types.ts` | Pure TypeScript types (structural mirror of `ActionContext`/`Action`) — no observable result. |
| `layers/core-api/src/api-middleware-stack.ts` | Pure wiring assembling CORS, error handler, and auth middleware — behaviors covered in G2, G10, G11, H45, H58, H59. |
| `layers/agent-execution/harness-registry/src/provision-harness-environment.ts` | Wiring combining `writeHarnessMcpConfig` and `installReturnHook` — behaviors covered in I4, I40. |
| `layers/agent-orchestration/src/pending-report-relay.ts` | Pure re-export wrappers over `pending-reports` DB functions — behavior covered in I62, I68. |
| `framework/domain-model/src/connection.ts` | Pure TypeScript `ServiceConnectionView` & auth-source types — connections covered in I72–I74. |
| `layers/core-api/src/actions/action.ts` | Pure TypeScript `ActionContext` / `Action` interfaces — no observable result. |
| `applications/website/src/lib/wrap-tables.ts` | Build-time rehype plugin wrapping `<table>` in `<div class="table-wrap">` — covered in J56. |
| `framework/harness-protocol/src/harness/harness-events.ts` | Pure TypeScript `HarnessEvent` union types — no observable result. |
| `applications/desktop/src/migrate.ts` | Desktop `resolveMigrationsFolder` + downgrade-checking `runMigrations` — covered in K9, J38. |
| `layers/agent-execution/harness-registry/src/enforcement-registry.ts` | Pure TypeScript `EnforcementEntry`/`EnforcementRegistry` interfaces — behavior covered in I40. |
| `layers/core-api/user/src/runnable-agent.ts` | `isRunnableAgent` / `requireRunnableAgent` (`kind === "ai"`, `role !== "system"`, `status` in `active`/`idle`) — covered in G24, H16. |
| `framework/domain-model/src/space-folder.ts` | `SANDBOX_SCAFFOLDING_PATHS`, `RESERVED_SPACE_NAMES`, `validateSpaceFolderName` — covered in K18 (and I58, J31). |
| `layers/agent-orchestration/run-orchestration/src/mounter-ports.ts` | Pure TypeScript `MountingGitRunner` port types — git worktree mounting covered in I57. |
| `layers/agent-orchestration/connections/src/types.ts` | Pure TypeScript `InheritedConnectionFact` interface — inherited probes covered in I74. |
| `framework/domain-model/src/actions/action.ts` | Pure TypeScript `Problem`, `ActionDeclaration`, `ActionResult` types — no observable result. |
| `layers/core-api/thread/src/action-types.ts` | Pure TypeScript types (mirror of `ActionContext`/`Action`) — no observable result. |
| `layers/core-api/task/src/action-types.ts` | Pure TypeScript types (mirror of `ActionContext`/`Action`) — no observable result. |
| `framework/domain-model/src/configuration.ts` | Pure constants/types (`PluginState`, `PLUGIN_CONTRIBUTION_KINDS`, `PLUGIN_SOURCE_KINDS`) — covered in K14, H31. |
| `layers/core-api/session/src/action-types.ts` | Pure TypeScript types (mirror of `ActionContext`/`Action`) — no observable result. |
| `layers/core-api/document/src/action-types.ts` | Pure TypeScript types (mirror of `ActionContext`/`Action`) — no observable result. |
| `applications/website/src/content.config.ts` | Astro content collection config selecting the 4 doc sections — covered in J56. |
| `layers/core-ui/vite.config.ts` | Dev Vite server config (`5173`, proxy `/api` → `HYPERIDLE_API_URL` default `http://localhost:3001`) — browser workspace omitted per `index.md` / J7. |
| `applications/website/src/lib/base-path.ts` | `normalizeBase` for `HYPERIDLE_SITE_BASE` — covered in J60. |
| `framework/domain-model/src/api-types.ts` | Pure TypeScript `ApiErrorResponse` & `API_ERROR_CODES` constants — error shapes covered in G8, G10, G12, H59. |
| `layers/agent-orchestration/run-orchestration/src/manifest-types.ts` | Pure TypeScript `.fabric/manifest.json` interfaces — writeback covered in I31, I32. |
| `framework/domain-model/src/version-fit.ts` | `versionFits` major-version check — covered in K17 (and J27, I69). |
| `framework/domain-model/src/types/money.ts` | Pure TypeScript `TierTokenCount` / `TokenUsage` types — token accounting covered in I63. |
| `framework/domain-model/src/agent-space-name.ts` | `agentSpaceSlug` directory slug helper — covered in K16 (and I56). |
| `layers/agent-orchestration/run-orchestration/src/end-run-for-handoff.ts` | Unconditional `sessions.state = 'done'` update on handoff inside caller tx — covered in I49 (`crates/runner/src/sessions.rs`). |
| `layers/core-api/task/src/errors.ts` | Pure re-exports of task error classes from `@hyperidle/domain-model` — no observable result. |
| `layers/core-api/src/installed-plugins-dir.ts` | Derives `<dirname(dbPath)>/installed-plugins` beside DB — covered in K1. |
| `framework/domain-model/src/model-provider.ts` | Pure `MODEL_PROVIDERS` constant (`anthropic`, `openrouter`, `openai-compatible`) — model selection covered in I8, I10. |
| `layers/core-api/policy/src/errors.ts` | Pure re-exports of transition error classes — no observable result. |
| `applications/website/src/lib/docs-loader.ts` | `docEntryId` stripping `docs/`, `.md`, `/index` for website routes — covered in J56. |
| `framework/db/src/write-executor.ts` | Pure TypeScript `WriteExecutor` type alias — no observable result. |
| `layers/agent-orchestration/run-orchestration/src/scaffolding.ts` | Pure re-exports of `createContextAssembler` and `createProvisioner` — no observable result. |

## Independent surface walk (coverage cross-check)

- **Actions (20 HTTP / 15 MCP)**: All 20 HTTP actions (`search_tasks`, `open_task`, `edit_task`, `search_threads`, `open_thread`, `send_message`, `adjust_thread`, `search_documents`, `open_document`, `edit_document`, `search_plugins`, `edit_plugin`, `search_users`, `open_user`, `edit_user`, `search_workflows`, `edit_workflow`, `edit_session`, `search_sessions`, `stop_session`) and all 15 MCP catalog actions are present (`K11`, plus `return_status` missing in `I35`).
- **HTTP routes**: Every old route is accounted for — `GET /health` (`G5`/`H53`/`J51`), `GET /api/health` (`G5`/`H52`/`J49`), `GET /api/health/auth` (`G5`/`H52`/`J50`), `POST /api/auth/ws-token` (`G74`/`H51`), `GET /api/ws` (`G74`–`G85`/`H54`–`H55`), `POST /api/actions/:name` (`G1`/`K11`), `GET /api/search` (`H40`–`H42`), `POST /api/start` (`H50`/`J43`), `GET/POST /api/join` (`H46`–`H47`/`J24`–`J26`), `ALL /api/mcp/:token` (`I71`), `POST /api/mcp/:token/return-status` (`I40`/`I71`), static SPA (`J7`). Native extras are already covered in `G89`–`G97`, `H21`, `H48`–`H49`, `H62`.
- **Events (all 20 `EVENT_TYPES`)**: All 9 object events (`task.*`, `thread.*`, `document.*`, `user.*`) are covered via WS pushes, follows, workflows, dep-watcher, and lifecycle propagation (`G29`, `G35`, `G71`–`G79`, `H20`, `H22`, `H29`, `H56`). Of the 11 non-object events, every one with a production subscriber is covered (`run_failed_permanently` & `agent_run_admission_failed` → `I46`; `session_ended` & `agent_run_lifecycle_changed` → `I43`/`I44`/`I49`; `sandbox_writeback_changes_detected` → `I31`/`I32`), and the remaining 6 (`session_started`, `session_not_returned`, `propagation_applied`, `propagation_failed`, `tool_call_recorded`, `session_request_queued`) have zero production subscribers in old (`I37`, `G35`/`H56` already note `tool_call_recorded` and propagation).
- **Database tables & columns (17 server tables / 8 runner tables)**: All 130 old server migrations and 8 old runner migrations are identical (`K10`). Migration engine differences and new migrations (`0131`–`0135`, `0008`) are covered in `K9`, `G71`, `H21`, `H29`, `H47`–`H49`, `I51`. Unused runner tables/columns (`service_connections`, `service_connection_withholds`, `agent_run_config.{model_id,model_provider,model_options_json}`) are covered in `I8`, `I9`, `I72`; `agent_session_requests.termination_requested_by` is written in old but never read anywhere.
- **Scheduled jobs (all 9 intervals)**: Workflow 30 s clock (`G86`/`H30`), 6 h retention reaper (`G87`/`H57`), 4 h auto-update (`J22`), hourly DB backup (`J52`), 30 s UI timestamp tick (`C21`), and runner queue/inbox/report/WS-ping timers (`K13`, `I45`).
- **Environment variables (all 24+ vars)**: Covered across `K1`–`K8`, `G11`, `H45`, `H58`, `I11`, `I56`, `J7`, `J47`, `J48`, `J60`.

## Test scenarios

Every scenario (every `it`/`test`/`test.each` title) across all 37 files in `untested.txt`, mapped to the Rust test that asserts the same scenario, or `none`.

| Old test file | Scenario (test title) | Native Rust test |
|---|---|---|
| `framework/db/src/__tests__/governance-model.test.ts` | `reproduces every production verdict` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `reproduces every development verdict` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `names a clause and a reason for every decision — no unexplained verdict` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `uses every clause it declares — a clause nothing reaches is dead` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `dependency injection is legal only within one layer` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `a composition root reaches a layer's public face but never inside it` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `a layer never reaches sideways, even to another layer's public face` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `an unowned table has no legal accessor at all` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `lets a test write a foreign table, but not leave a companion row unwritten` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `holds the one runtime door in production only — the door relaxes for development` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `an undeclared surface is forbidden rather than silently permitted` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `is total — every kind against every target sort returns a verdict` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `fails loudly when a new table has no owner — the completeness property` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `fails when an owner names a package that does not exist` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `reports an unowned table as unowned rather than throwing, and an unknown table as an error` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `accepts the architecture registry and rejects a surface reachable by a non-existent package` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `rejects a one-door surface that is not a declared surface` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `lets the owner in and keeps everyone else out, for every owned table` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `keeps all six unowned tables closed to everyone` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `gives a layer, its services and a tool their declared roles` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `refuses a package no glob claims rather than leaving it ungoverned` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `refuses a role rule that claims nothing — a rule matching zero packages reads as clean forever` | `none` |
| `framework/db/src/__tests__/governance-model.test.ts` | `refuses a glob shape it does not understand instead of silently mis-roling` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `moves an AI agent's craft to discipline and collapses its role to 'agent'` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `collapses the person's own agent's dead 'assistant' role to 'agent' with no discipline` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `leaves an AI system user's role and discipline alone` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `keeps a human founder's role and discipline unchanged` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `moves a human's craft (Maya's 'operations') to discipline and collapses her role to 'member'` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `leaves role holding only founder, member, agent, system` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `renames org_edges.mechanism from 'function' to 'discipline', leaving other mechanisms untouched` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `recovers a leftover practice scope_id as discipline and clears scope_id` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `leaves the practice folder/topic items 0080 built (never carrying a scope_id) untagged` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `clears a task-writeback row's leftover scope_id (0080's other leak) without inventing a discipline` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `leaves an unrelated document's discipline NULL` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `leaves no factory-scoped document carrying a scope_id` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `rejects a factory-scoped document carrying a scope_id` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `enforces the agent_file parent constraint: rejects an unbound agent_file` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `accepts an agent_file bound to its agent parent` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `adds users.discipline and documents.discipline, both empty` | `crates/storage/tests/postgres.rs:15` (`migrate_real_stores` applies full fresh migrations, does not specifically assert `discipline` empty) — `none` for direct assertion |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `the agent_file parent constraint exists` | `none` |
| `framework/db/src/__tests__/migration-0097-brownfield.integration.test.ts` | `the factory-scope_id constraint exists` | `none` |
| `framework/db/src/__tests__/migration-0098-brownfield.integration.test.ts` | `non-empty done_condition with needs_review=false → single check line in done_when` | `none` |
| `framework/db/src/__tests__/migration-0098-brownfield.integration.test.ts` | `non-empty done_condition with needs_review=true → two lines: check then review` | `none` |
| `framework/db/src/__tests__/migration-0098-brownfield.integration.test.ts` | `null done_condition with needs_review=true → single review line` | `none` |
| `framework/db/src/__tests__/migration-0098-brownfield.integration.test.ts` | `null done_condition with needs_review=false → empty done_when array` | `none` |
| `framework/db/src/__tests__/migration-0099-brownfield.integration.test.ts` | `$id: the stored verdict and its history land on approve or reject` (8 cases: `v-awc`, `v-edit`, `v-rc-note`, `v-rc-bare`, `v-rc-blank`, `v-approve`, `v-reject`, `v-redacted`) | `none` |
| `framework/db/src/__tests__/migration-0099-brownfield.integration.test.ts` | `a decision 0099 does not know stops the migration` | `none` |
| `framework/db/src/__tests__/migration-0100-brownfield.integration.test.ts` | `$userId lands in $expected` (5 cases: `u-maya`, `u-teamless`, `a-builder`, `a-designer`, `a-factory`) | `none` |
| `framework/db/src/__tests__/migration-0103-brownfield.integration.test.ts` | `$id: the message and its history land on the new shape` (9 cases: `m-review`, `m-review-empty`, `m-block`, `m-block-bare`, `m-spot`, `m-refs`, `m-refs-only-canvas`, `m-plain`, `m-redacted`) | `none` |
| `framework/db/src/__tests__/migration-0103-brownfield.integration.test.ts` | `a review whose canvases cannot be read at all stops the migration` | `none` |
| `framework/db/src/__tests__/migration-0108-brownfield.integration.test.ts` | `removes the every-change set of an agent and keeps written reasons and a person's` | `none` |
| `framework/db/src/__tests__/migration-0118-brownfield.integration.test.ts` | `deletes factory install and all its contributions` | `none` |
| `framework/db/src/__tests__/migration-0118-brownfield.integration.test.ts` | `sets global team on oldest, default runner on first person, adds humans to global team` | `none` |
| `framework/db/src/__tests__/migration-0118-brownfield.integration.test.ts` | `unique index prevents a second team being marked global` | `none` |
| `framework/db/src/__tests__/migration-0123-brownfield.integration.test.ts` | `retires agents, archives documents, deletes contributions, marks plugin removed` | `none` |
| `framework/db/src/__tests__/pg-connection.integration.test.ts` | `parsePgPoolSize returns default when undefined` | `none` |
| `framework/db/src/__tests__/pg-connection.integration.test.ts` | `parsePgPoolSize accepts numeric strings (env-var path)` | `none` |
| `framework/db/src/__tests__/pg-connection.integration.test.ts` | `parsePgPoolSize returns override when positive integer` | `none` |
| `framework/db/src/__tests__/pg-connection.integration.test.ts` | `parsePgPoolSize rejects non-positive and non-integer` | `none` |
| `framework/db/src/__tests__/test-fixture-lifecycle.integration.test.ts` | `fixture release joins late owner work before checkin and the next truncate` | `none` |
| `framework/db/src/__tests__/test-fixture-lifecycle.integration.test.ts` | `fixture release settles every owner, aggregates in invocation order, and still checks in` | `none` |
| `framework/db/src/__tests__/test-fixture-lifecycle.integration.test.ts` | `fixture release preserves one owner failure and rejects non-fixture registration` | `none` |
| `framework/db/src/__tests__/users-table.integration.test.ts` | `inserts an AI user with kind defaulting to ai` | `none` |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `title_required: create with a whitespace-only title` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `empty_edit: an id alone, on an existing row` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_scope_fixed: as memory with an explicit scopeKind, on a create` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot: as:'document', scopeKind:'user', no parent, slot:'skill'` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot fires with no explicit as too` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot does not fire when a parent is given` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot does not fire for a non-user scope` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot: narrowing scope on an already-root slotted document` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot does NOT fire on a body-only edit of an existing agent_file` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_needs_ordinary_slot DOES fire on an edit touching scopeKind` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_scope_fixed: editing an existing memory's scope WITHOUT repeating as` | `crates/server/src/document_rules.rs:242` (`existing_memory_uses_its_own_scope_error`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory_scope_fixed: widening an EXISTING memory gets the clearer message` | `crates/server/src/document_rules.rs:242` (`existing_memory_uses_its_own_scope_error`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a private tree document's scope CAN change without as` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_parent_kind: as artifact with a document parent` | `crates/server/src/document_rules.rs:211,263` (`reports_combined_problems_in_typescript_order`, `artifact_move_distinguishes_omitted_and_explicit_kind`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_no_parent: as artifact, no parent, caller has neither` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_no_parent does not fire when the caller has a calling task` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `scope_needs_id: scopeKind team with no scopeId` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `as_is_create_only: as memory on a row whose derived as is document` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `slot_is_create_only: slot changes away from the stored one` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `slotted_document_cannot_move: a move on a slotted document` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `self_parent: parent.id equals the document's own id` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `status_from_archived: a field other than status changes on an archived row` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `status_from_archived does not fire when only status itself changes` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_cannot_be_private: as artifact with scopeKind user` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_cannot_be_private: editing an existing artifact's scope to user WITHOUT repeating as` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `graduating an existing artifact by moving its parent to a document root` | `crates/server/src/document_rules.rs:263` (`artifact_move_distinguishes_omitted_and_explicit_kind`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a well-formed create has no problems` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a well-formed edit has no problems` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `forbidden_parent_kind: a non-internal caller names an agent parent` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `forbidden_parent_kind: a non-internal caller names a workflow parent` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `forbidden_parent_kind does not fire for an internal caller` | `crates/server/tests/install.rs:125` (`install`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `forbidden_parent_kind does not fire for a client-writable parent kind` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_search_needs_parent: as artifact with no parent filter` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `artifact_search_needs_parent does not fire when a parent filter is given` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `parent_needs_id: a parent filter with neither id nor ids` | `crates/server/src/document_input.rs:96`, `crates/server/tests/documents.rs:6` |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `parent_needs_id fires for every parent kind, not only artifact` | `crates/server/src/document_input.rs:96` (`strips_parent_fields_and_checks_query_shapes_in_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `parent_needs_id: both id and ids given together is refused too` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `parent_needs_id does not fire when only id is given` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `parent_needs_id does not fire when only ids is given` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `two_shapes: inTree and parent given together` | `crates/server/src/document_input.rs:96`, `crates/server/tests/documents.rs:6` |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a well-formed search has no problems` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a memory can never be in the tree — refused by memory_has_parent` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `a move of a slotted document is refused by slotted_document_cannot_move before forbidden_parent_kind` | `crates/server/src/document_rules.rs:211` (`reports_combined_problems_in_typescript_order`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `memory + slot on create raises no problem — the forcing is silent` | `crates/server/tests/document_edit.rs:9` (`document_writes`) |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `documentAs` (6 scenarios: task artifact, thread artifact, user ordinary memory, user non-ordinary document, user in-tree document, team document) | `crates/server/src/document_rules.rs:211,242,263`, `crates/server/tests/documents.rs:6` |
| `framework/domain-model/src/__tests__/document-invariants.test.ts` | `canReadDocument` (8 scenarios: task artifact, own memory, own private tree doc, foreign private tree doc, foreign memory, user named slot exempt, team readable, factory readable) | `crates/domain/src/access.rs:65,78,84` (`attached_documents_are_readable_even_in_private_scope`, `other_scope_or_slot_is_readable`, `private_ordinary_documents_require_a_matching_subject`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `ordinary items have slot='ordinary' and agentBindingId=null` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `skill items have slot='skill' and agentBindingId=null` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `rule items have slot='rule' and agentBindingId=null` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `agent_file items derive agentBindingId from parentKind='agent' + parentId` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `agent_file with no parent has null agentBindingId (unbound)` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `an agent_file whose parent is not 'agent' has null agentBindingId` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/document-slot-mapping.test.ts` | `a prompt item has slot='prompt' and agentBindingId=null` | `crates/runner/src/bake.rs:168` (`projects_runnable_config_and_document_binding`) |
| `framework/domain-model/src/__tests__/http.test.ts` | `the handler receives the transformed body after async validation` | `none` (Hono/Zod `validateBody` middleware helper) |
| `framework/domain-model/src/__tests__/http.test.ts` | `a rejected body carries validation issues at the failing field` | `crates/server/src/input.rs:322`, `crates/server/src/user_input.rs:304` (`rejects_nested_invalid_paths_and_strict_keys`) |
| `framework/domain-model/src/__tests__/http.test.ts` | `malformed JSON is rejected before schema parsing` | `crates/server/tests/start.rs:44` (differs: native returns JSON `400 VALIDATION_ERROR` instead of plain text; see G8) |
| `framework/domain-model/src/__tests__/http.test.ts` | `the client sends schema input and the handler reads transformed output` | `none` (Hono RPC client helper) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `one_change: no change field at all` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `one_change: two change fields together` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `id_with_source: a source install names an id` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `id_with_source does not fire on a source install with no id` | `crates/server/src/plugin_input.rs:128` (`parses_all_source_kinds_and_projects_scope`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `plugin_id_required: state given with no id` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `plugin_id_required: remove given with no id` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `plugin_id_required: restore given with no id` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `plugin_id_required does not fire on a well-formed state edit` | `crates/server/src/plugin_input.rs:175` (`returns_invariants_in_order`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `a well-formed source install / state edit / remove / restore has no problems` (4 cases) | `crates/server/src/plugin_input.rs:128,175` |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `PluginScopeSchema`: accepts team scope, rejects null teamId, rejects factory scope (3 cases) | `crates/server/src/plugin_input.rs:128,147` (`validates_literals_and_strict_objects`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `EditPluginInputSchema`: rejects top-level scope, parses zip source, rejects `git.ref` (3 cases) | `crates/server/src/plugin_input.rs:128,147` (`parses_all_source_kinds_and_projects_scope`, `validates_literals_and_strict_objects`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `SearchPluginsInputSchema`: empty filter parses; rejects `'removed'` state filter (2 cases) | `crates/server/tests/plugins.rs:97` (`bundled_team_coverage_states_and_filters`) |
| `framework/domain-model/src/__tests__/platform-invariants.test.ts` | `PluginViewSchema`: parses a plugin with a contribution | `crates/server/tests/plugins.rs:97,257` (`bundled_team_coverage_states_and_filters`, `contributions_visibility_and_mcp_metadata`) |
| `framework/domain-model/src/__tests__/session-request-contract.test.ts` | `accepts every current LLM-capable source kind with required correlation` | `crates/runner/tests/queue.rs:57` (`enqueue_projection_validation_and_idempotency` — partial: tests `task`/`assistant`/`review_resume`, no `knowledge` promptMode) |
| `framework/domain-model/src/__tests__/session-request-contract.test.ts` | `rejects missing source-specific correlation instead of accepting optional-field bags` | `crates/runner/tests/queue.rs:57` (`enqueue_projection_validation_and_idempotency`) |
| `framework/domain-model/src/__tests__/session-request-contract.test.ts` | `lifecycle events carry request/source correlation and taskId is optional` | `none` (in-memory EventBus lifecycle event shape) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `editUserInvariants — create` (10 cases: `kind_required`, `name_required` missing/blank, `person_has_no_owner`, `agent_fields_for_agents`, person with About, agent with fields, well-formed human/owned-agent/team-agent) | `crates/server/src/user_rules.rs:169` (`create_invariants_and_omitted_defaults`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `editUserInvariants — edit` (6 cases: `kind_is_create_only`, `owner_is_create_only`, `identity: ""`, blank name, profile edit, status edit) | `crates/server/src/user_rules.rs:249` (`edit_invariants_and_key_alone`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `editUserInvariants — teams` (8 cases: `belonging_required` ×4, `agent_one_team`, valid person 2 teams / owned agent 1 team / edit 2 teams) | `crates/server/src/user_rules.rs:169,249` (`create_invariants_and_omitted_defaults`, `edit_invariants_and_key_alone`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `teamMembershipProblems` (7 cases: person 2/0 teams, agent 1/2/0 teams, owned agent in/outside owner teams) | `crates/server/src/user_teams.rs:431` (`teams_create_edit_default_runner_permissions_and_rollback`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `editUserInvariants — follows` (5 cases: personal reason, `follow_needs_object_event`, object event with `objectId`, `event_required`, valid event-only follow) | `crates/server/src/user_rules.rs:289` (`follow_invariants_on_create_and_edit`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `SearchUsersInputSchema` (4 cases: empty, unknown field, `limit: 501`, `kind: "ai"`) | `crates/server/tests/directory.rs:47` (`public_people`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `OpenUserInputSchema` (2 cases: no id, with id) | `crates/server/tests/profile.rs:42` (`profile_visibility`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `EditUserInputSchema` (5 cases: unknown field, teams by name, unknown follow event, `inbox.seen: "all"`, rejects `email`) | `crates/server/src/user_input.rs:244,304,400` (`accepts_empty_and_preserves_input_without_injecting_defaults`, `rejects_nested_invalid_paths_and_strict_keys`, `validates_inbox_seen_union_like_zod`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `UserRowSchema` (2 cases: parses full row, carries no `email`) | `crates/server/tests/directory.rs:47,175` (`public_people`, `directory_filters_edges_teams_and_defects`) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `ChangeRowSchema` (2 cases: round-trips user change, rejects kind outside `created`/`changed`/`message`) | `crates/server/tests/user_edit.rs:20` (`atomic_user_edits` — asserts written `changes` rows) |
| `framework/domain-model/src/__tests__/user-invariants.test.ts` | `USER_ACTIONS` (2 cases: map keys match names, object identity) | `none` (TS export-map integrity check) |
| `framework/domain-model/src/__tests__/version-fit.test.ts` | `versionFits(%j, %j) is %j` (13 cases: same major, rc, different major, empty/unknown fail-open) | `crates/domain/src/lib.rs:25` (`version_compatibility_uses_only_known_major_strings`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `returns 401 when X-API-Key header is missing` | `crates/server/tests/health.rs:86` (`native_health_over_tcp`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `returns 401 when X-API-Key header is wrong` | `crates/server/tests/health.rs:86` (`native_health_over_tcp`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `allows access with correct API key` | `crates/server/tests/health.rs:86`, `crates/server/tests/tasks.rs:115` |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `GET /health returns ok without auth (backward compat)` | `none` (root `GET /health` missing — see H53, J51) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `GET /api/health returns ok without auth` | `crates/server/tests/health.rs:86` (`native_health_over_tcp`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `edit_task (no id) creates a root task, and search_tasks lists it` | `crates/server/tests/task_edit.rs:9` (`task_edit`), `crates/server/tests/tasks.rs:115` |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `edit_task (no id) is refused when neither teamId nor parentTaskId is supplied` | `crates/server/tests/task_edit.rs:9` (`task_edit`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `open_task returns 422 with not_found for a nonexistent task` | `crates/server/tests/tasks.rs:311` (`open_task_hierarchy_attachments_visibility_tokens_cycles_and_contract`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `search_tasks lists all tasks` | `crates/server/tests/tasks.rs:115` (`task_search_filters_parsing_visibility_and_contract`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `search_tasks filters by parentTaskId` | `crates/server/tests/tasks.rs:115` (`task_search_filters_parsing_visibility_and_contract`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `returns 404 JSON for unknown /api routes` | `crates/server/tests/health.rs:86` (`native_health_over_tcp`) |
| `layers/core-api/src/__tests__/api-e2e.integration.test.ts` | `returns 404 text for unknown non-/api routes` | `none` (differs: native returns empty 404 body — see H60) |
| `layers/core-api/src/__tests__/assistant-lane-gate-verdict.test.ts` | `empty content makes the distinct-reply condition false` | `none` |
| `layers/core-api/src/__tests__/assistant-lane-gate-verdict.test.ts` | `welcome-text-only reply is not distinct from welcome` | `none` |
| `layers/core-api/src/__tests__/assistant-lane-gate-verdict.test.ts` | `non-empty distinct reply satisfies the condition` | `none` |
| `layers/core-api/src/__tests__/assistant-lane-gate-verdict.test.ts` | `single space is technically non-empty and distinct` | `none` |
| `layers/core-api/src/__tests__/mcp-bridge-registry.test.ts` | `opens a production tool registry and preserves result codes` | `crates/runner/tests/action_bridge.rs:73,662`, `crates/runner/src/tests.rs:707` (`agent_calls`, `mcp_results_over_streamable_http`, `bridge_isolates_tokens_supports_resumed_clients_and_stops_cleanly`) |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `FULL BINARY PROOF: spawn real claude -p headless → LLM turn completes → Stop hook POSTs to bridge (callCount>=1)` | `none` (Stop hook & `/return-status` absent — see I40) |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `LIVE: provision .claude/settings.json Stop hook script → execute script → POSTs to bridge (callCount>=1)` | `none` |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `provision .claude/settings.json → hook file structure correct, injection-safe` | `none` |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `LIVE: claude binary is reachable and version is valid` | `crates/runner/tests/live.rs:64` (`claude` — runs live turn, not `--version`) |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `LIVE: codex binary is reachable, auth present, and version is valid` | `crates/runner/tests/live.rs:69` (`codex` — runs live turn, not `login status`) |
| `layers/core-api/src/__tests__/real-harness-return-enforcement-realbinary.integration.test.ts` | `on claude` / `on codex` (`/return-status` route names `mcp__hyperidle__reply`) | `none` |
| `layers/core-api/src/__tests__/return-status-route.test.ts` | `the bridge and return tool mutate the same enforcement resource` | `none` |
| `layers/core-api/src/__tests__/return-status-route.test.ts` | `returned, exempt, exhausted, and unknown sessions are allowed without mutation` | `none` |
| `layers/core-api/src/__tests__/return-status-route.test.ts` | `rejects missing, malformed, and mismatched bearer credentials` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `covers context assembly's public filesystem contract` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `covers the public session instruction files` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `covers the public MCP configuration file` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `covers skill dirs written by writeSkillItem` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `covers every harness environment artifact emitted by the product writer` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `SANDBOX_SCAFFOLDING_PATHS has no duplicate entries` | `none` |
| `layers/core-api/src/__tests__/scaffolding-drift-guard.test.ts` | `SANDBOX_SCAFFOLDING_PATHS is non-empty` | `none` |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `returns exactly the composed action tools` (20 core actions) | `crates/runner/tests/action_bridge.rs:73,662` (asserts the 15-tool MCP catalog; no 20-action registry test) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `each definition has a non-empty description and a Zod input schema` | `crates/runner/tests/action_bridge.rs:73` (`agent_calls` verifies non-empty descriptions + draft-07 object schemas) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `returns NOT_FOUND when tool name is unknown` | `crates/runner/tests/action_bridge.rs:73` (`agent_calls`) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `routes to the matching handler by name` | `crates/runner/tests/action_bridge.rs:73,662` (`agent_calls`, `mcp_results_over_streamable_http`) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `returns INVALID_INPUT when args fail Zod validation` | `crates/runner/tests/action_bridge.rs:341` (`refusals_and_http_response_shapes` — server returns 400 validation error) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `returns one Claude tool spec per definition` | `crates/runner/tests/action_bridge.rs:73,662` (`tools/list` schema specs) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `preserves tool names exactly` | `crates/runner/tests/action_bridge.rs:73,662` (`EXPECTED_CATALOG` equality) |
| `layers/core-api/src/__tests__/tool-registry.integration.test.ts` | `edit_document's spec teaches the model its as: memory/artifact split` | `none` (description text contains both words in `actions.json`, but no assertion tests for `"memory"`/`"artifact"`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `installing materialises the agent and its identity document` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `the identity appears in the plugin's contributions` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `uninstalling takes the identity down with the agent` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `restoring an edited identity brings the plugin's version back` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `a plugin-contributed workflow's prompt is parented to the workflow` | `crates/server/tests/install.rs:207,662` (`reinstall_preserves_edits_and_retires_stale`, `restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-agent-identity.integration.test.ts` | `an agent with no identity file is still installed, just bare` | `crates/server/tests/install.rs:207` (`reinstall_preserves_edits_and_retires_stale`) |
| `layers/core-api/src/routes/__tests__/plugin-contributions-view.integration.test.ts` | `the shipped plugin's agent, workflows and skills all appear` | `crates/server/tests/install.rs:125`, `crates/server/tests/plugins.rs:97,257` |
| `layers/core-api/src/routes/__tests__/plugin-contributions-view.integration.test.ts` | `each contribution names the row it points at` | `crates/server/tests/plugins.rs:257` (`contributions_visibility_and_mcp_metadata`) |
| `layers/core-api/src/routes/__tests__/plugin-contributions-view.integration.test.ts` | `each contribution carries a label a person can read` | `crates/server/tests/plugins.rs:97,257` (`bundled_team_coverage_states_and_filters`, `contributions_visibility_and_mcp_metadata`) |
| `layers/core-api/src/routes/__tests__/plugin-contributions-view.integration.test.ts` | `nothing is detached until a person edits it` | `crates/server/tests/install.rs:125,662` (`install`, `restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `editing a contributed document marks it detached in the view` | `crates/server/tests/install.rs:207` (`reinstall_preserves_edits_and_retires_stale`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `a reinstall leaves an edited contribution alone` | `crates/server/tests/install.rs:125,207` (`install`, `reinstall_preserves_edits_and_retires_stale`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `restore re-imports the plugin's version and hands ownership back` | `crates/server/tests/install.rs:125,662` (`install`, `restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `restoring something the plugin never contributed is unknown_contribution` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `editing the plugin's agent marks it changed by you; restore puts the plugin's agent back` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `editing the plugin's reason to start marks it yours, a reinstall keeps it, restore puts its trigger back` | `crates/server/tests/install.rs:207,662` (`reinstall_preserves_edits_and_retires_stale`, `restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugin-detach-restore.integration.test.ts` | `search_plugins names the folder it was added from, who added it, and what it is` | `crates/server/tests/plugins.rs:97,257`, `crates/server/tests/plugin_sources.rs:323` |
| `layers/core-api/src/routes/__tests__/plugin-reinstall-revives.integration.test.ts` | `install over a DISABLED plugin brings its agent and workflows back` | `crates/server/tests/install.rs:207,970` (`reinstall_preserves_edits_and_retires_stale`, `disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugin-reinstall-revives.integration.test.ts` | `install over a REMOVED plugin brings its agent and workflows back` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugin-reinstall-revives.integration.test.ts` | `a workflow the plugin disabled comes back unpaused` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugin-skill-reinstall.integration.test.ts` | `install writes the contributed document with slot: skill` | `crates/server/tests/install.rs:125,207` |
| `layers/core-api/src/routes/__tests__/plugin-skill-reinstall.integration.test.ts` | `a reinstall over a person-edited body leaves the body alone` | `crates/server/tests/install.rs:125,207` |
| `layers/core-api/src/routes/__tests__/plugin-skill-reinstall.integration.test.ts` | `disable archives exactly the contributed ids` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugin-skill-reinstall.integration.test.ts` | `a skill with discipline frontmatter stores that discipline on the document` | `crates/server/src/plugin_manifest.rs:501` (`manifest_contributions_and_warning_order`), `crates/server/tests/plugins.rs:412` |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `a person sees both bundled plugins available, each with its install scope` | `crates/server/tests/plugins.rs:97` (`bundled_team_coverage_states_and_filters`) |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `an owned agent judges availability by its own team; a person in two teams until both have it; a no-team viewer sees nothing` | `crates/server/tests/plugins.rs:97` (`bundled_team_coverage_states_and_filters`) |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `a team can install and reinstall seven skill documents after the persona plugin was removed` | `crates/server/tests/plugins.rs:97`, `crates/server/tests/install.rs:125` (partial: `discipline-skills` 7 adds + reinstall tested separately; no `role-personas@team-a` removed tombstone pre-seed) |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `two teams install independently; removing one leaves the other` | `crates/server/tests/plugins.rs:97`, `crates/server/tests/install.rs:1296` (`concurrent_installs`) |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `installing document-management for a team makes it installed for that team only` | `crates/server/tests/plugins.rs:97`, `crates/server/tests/install.rs:125` |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `a name that is not one of the bundled folders is install_failed, never a path` | `crates/server/tests/plugin_sources.rs:138,323` (`shared_server_allows_bundled_only_before_io`, `folder_zip_and_git_sources_stage_and_handle_edge_cases`) |
| `layers/core-api/src/routes/__tests__/plugins-bundled.integration.test.ts` | `a folder that does not exist is install_failed, not a crash` | `crates/server/tests/plugin_sources.rs:323` (`folder_zip_and_git_sources_stage_and_handle_edge_cases`) |
| `layers/core-api/src/routes/__tests__/plugins.document-management-install.integration.test.ts` | `materializes the librarian agent, its three workflows, and the retro prompt's guards — reinstall restores an unedited trigger` | `crates/server/tests/install.rs:125,207` (`install`, `reinstall_preserves_edits_and_retires_stale`) |
| `layers/core-api/src/routes/__tests__/plugins.document-management-install.integration.test.ts` | `refuses a source folder with no plugin.json` | `crates/server/tests/plugin_sources.rs:323` (`folder_zip_and_git_sources_stage_and_handle_edge_cases`) |
| `layers/core-api/src/routes/__tests__/plugins.document-management-install.integration.test.ts` | `two teams installing at team scope get independent agent, workflow, and skill-document rows` | `crates/server/tests/install.rs:1296` (`concurrent_installs`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `state on a non-existent id is unknown_plugin` | `crates/server/tests/install.rs:125` (`install`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `disable on a non-existent id is unknown_plugin` | `crates/server/tests/install.rs:125` (`install`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `remove on a non-existent id is unknown_plugin` | `crates/server/tests/install.rs:125` (`install`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `restore on a non-existent id is unknown_plugin` | `crates/server/tests/install.rs:125` (`install`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `remove on a removed (state=removed) plugin is plugin_removed` | `crates/server/tests/install.rs:125,970` (`install`, `disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.integration.test.ts` | `search_plugins returns an empty list when no plugins are installed` | `crates/server/tests/plugins.rs:97` (`bundled_team_coverage_states_and_filters`) |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `after install: workflows and agent have pluginId set and are active` | `crates/server/tests/install.rs:125,970` |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `after disable: workflows paused, agent inactive` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `after disable: skills archived` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `after enable: workflows live, agent active` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `after remove: workflows paused, agent inactive, documents archived` | `crates/server/tests/install.rs:970` (`disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.lifecycle.integration.test.ts` | `switching a removed plugin on brings it back as it was` | `crates/server/tests/install.rs:125,970` (`install`, `disable_remove_and_reenable`) |
| `layers/core-api/src/routes/__tests__/plugins.skill-restore.integration.test.ts` | `restore re-imports skill body from plugin source` | `crates/server/tests/install.rs:125,662` (`install`, `restore_all_kinds_and_errors`) |
| `layers/core-api/src/routes/__tests__/plugins.skill-restore.integration.test.ts` | `restore without install_path answers no_install_path` | `crates/server/tests/install.rs:662` (`restore_all_kinds_and_errors`) |
| `layers/core-api/src/services/__tests__/session-documents-ranking-parity.integration.test.ts` | `returns exactly the expected item-id set for the fixed corpus (scope filter)` | `crates/server/tests/documents.rs:6` (`document_reads` — `forSession` scope filter) |
| `layers/core-api/src/services/__tests__/session-documents-ranking-parity.integration.test.ts` | `each returned item carries the scope that put it in reach` | `crates/server/tests/documents.rs:6` (`document_reads`) |
| `layers/core-api/src/services/__tests__/session-documents-ranking-parity.integration.test.ts` | `sanity check: assembleSessionDocuments genuinely excludes out-of-scope items` | `crates/server/tests/documents.rs:6` (`document_reads`) |

## What was not covered

- Live builds, test runs, and running servers/apps (forbidden by brief; every row and test mapping is verified by direct source reading on both sides).
- UI screens, visual tokens, and interactions in `layers/core-ui/` and `applications/native/src/` (already covered in Areas A–F; only `playwright.config.ts` and `vite.config.ts` appeared in `unsrc.txt`).
- Internal TypeScript monorepo tooling (`tools/governance`, `tools/repo-gates`, `tools/eval`) beyond noting that `governance-model.test.ts` has no Rust equivalent.
