# What runs and what ships

[Guide](rust-architecture.md) · Proposed Phase 3 layout. Paths marked new are deliverables.

For the target Rust runtime see [the current plan](migration.md). This page records the temporary desktop stack.

## First working machine

Use a disposable local profile. One foreground Node process owns the existing local workspace and starts the existing runner as a separate Node child. One independent Rune process can exit at any time. The developer starts the Node process explicitly and can watch its log. This is the first background host. Keep business logic out of it. No tray, service manager, privileged helper or new RPC server to get the first task running.

```text
Rune window ─── authenticated HTTP ───► workspace ──► PGlite
                                           ▲
runner ── existing HTTP + socket notices ──┘
  ├── runner-db, spaces and pending reports
  └── installed Claude or Codex ◄──► existing local tool bridge
```

The window never spawns an agent. The runner's existing socket is independent of the UI refresh choice. The shared server is never a child. At distribution time move process supervision to the signed menu bar owner, keeping the local workspace in its own Node process. Remove the development supervisor when the signed owner can run from source. Do not run both.

| Repository unit | Contract |
| --- | --- |
| New applications/native | One Rust 2024 binary crate, committed Cargo.lock, src/main.rs and [feature modules](client.md). Start from the pinned [pilot manifest](https://github.com/idle-builders/hyperidle/blob/3541bbf1d/applications/rune-thread/Cargo.toml). Copy only exercised behavior. Ignore target locally. No npm workspace for Rust. |
| New applications/desktop/src/native-local.ts | Node entry next to [create-server.ts](../../applications/desktop/src/create-server.ts). Import the server without importing Electron. Register src/native-local.ts! in the desktop entry array of [knip.json](../../knip.json). Keep it out of main.cjs. Use existing workspace dependencies and runner start entry. |
| applications/runner/src/runner-entry.ts | Existing standalone process. Own executable discovery, local spaces, runner database and bridge here and in the orchestration packages. No port of adapter logic. |
| framework/domain-model/src/actions and layers/core-api | Shared declarations and invariants, package-owned stores and actions, wiring in [compose.ts](../../layers/core-api/src/actions/compose.ts). Add a cross-package operation through a narrow injected function with the caller's transaction. |
| applications/remote-server | Existing shared entry and Postgres deployment. No desktop code or native build required to run a server. |

From a clean checkout with Node 24, installed CLI login and Rust 1.100.1 on Mac, the **target** developer interface after step 1 is

```sh
npm ci
profile=$(mktemp -d)
echo "$profile"
node --import tsx applications/desktop/src/native-local.ts "$profile"
# Second terminal, set profile to the path printed above
cargo run --locked --manifest-path applications/native/Cargo.toml -- --profile "$profile"
```

**Verified starting point.** On Node 24 with a fresh database, the existing server reported 1.0.0-rc.7, first start bound a person, the standalone runner logged readiness and SIGTERM exited 0. This was a direct process test without an assigned agent. The proposed host, locks and recovery behavior below still need implementation.

### Start and reconnect

1. Require an explicit absolute scratch directory. Refuse an existing nonempty directory without our profile marker. Hold a per-profile singleton lock for the process lifetime. Use a local Unix listening socket in the profile, reject a live second owner and recover a stale socket only after confirming the old owner is gone. Refuse a second window writer and point to the open window. Never silently fall back to the user's real profile.
2. Create profile directories with owner-only access. Keep a random stable local bootstrap key in a private file for this disposable profile. Use the same key on restart. Set HYPERIDLE_API_KEY, DATABASE_URL to the absolute path of the hyperidle-pg child directory and HYPERIDLE_BUNDLED_PLUGINS_DIR to the repository plugins directory. Installed plugins live beside the database. Refuse isDowngrade before running [applyMigrations](../../framework/db/src/migrate.ts) against framework/db/drizzle, then open, apply factory core state and close the bootstrap handle. Abort on failure. Only then call createServer(0, { hostname: "127.0.0.1", serverVersion }) using the root package version. Pass that exact value as HYPERIDLE_VERSION too. Raw Node otherwise risks a 0.0.0 server and a runner that exits cleanly on mismatch. Read the actual bound port. A startup failure must leave no ready file.
3. Generate a workspaceId once in the disposable workspace directory. Atomically publish connection.json with {workspaceId, bootId, protocol:1, port} after listening. bootId changes each launch. Fail startup and dispose the service if discovery cannot be saved. Refuse unknown protocols before any request. The window derives the loopback URL itself and reads the key separately. Never log credentials. Require a live owner before trusting discovery. Check [identity](contract.md) before restoring state. On transport loss reread discovery with backoff. A boot change invalidates requests, not authorized drafts.
4. Wait for a bound human before starting the runner. The host checks authenticated health until bound. Pass HYPERIDLE_SERVER_URL, HYPERIDLE_API_KEY, HYPERIDLE_DATA_DIR, HYPERIDLE_SPACES_DIR and the matching HYPERIDLE_VERSION to Node running [runner-entry.ts](../../applications/runner/src/runner-entry.ts). Use separate runner/ and spaces/ under the profile. Preserve the CLI login environment. Never issue agent keys from the UI. Verify assignment pickup via the service, not child creation.
5. Window close or normal Quit exits the UI alone. Relaunch attaches to the same host. The local workspace schedules workflows. The supervisor only manages processes. There is no closed-window alert in this proof. On return refresh You immediately. A runner exit leaves history readable. Report the exit, distinguish clean version refusal from crash and offer explicit restart after the old child exits. The following require changes to runner-entry.ts and runner/src/index.ts. Today standalone shutdown uses signals and report retry starts after pickup. On host crash stop the orphan runner on parent loss via an inherited pipe, drain locally and release a runner-directory lock. A replacement waits for that lock before starting another runner. In delivery step 4, before live delegation, run an initial pending-report retry before pickup. Keep unresolved attempts parked and block duplicate pickup for those attempts, without holding unrelated work offline. Unknown CLI effects require inspection.

### Stop is a different operation

In development Ctrl-C to the host requests Stop. Keep the child out of the terminal signal group. Withdraw discovery and stop new window commands. Signal runner shutdown once, wait for its exit while the workspace can still accept reports, then await server.dispose(). It drains requests and sockets, domain work and deliveries before closing owned storage. Log failures and release locks last. If a drain stalls, show what remains and allow another wait. Never label a forced exit clean. Kill each process in turn in an isolated run.

### Before personal data, joined mode or distribution

Replace disposable discovery of the key with OS credential storage. For real workspaces store workspaceId in backed-up workspace metadata and return it from authenticated health alongside userId and a protocol integer. Discard scratch profiles. Never migrate a scratch identity into production. Generate once per workspace, retain on restore, issue fresh identity when cloning as independent work. Require exact supported protocol before writes. Use the existing join and version policy, HTTPS and a system TLS implementation for remote use. The pilot's HTTP client only covers loopback.

One active workspace at a time. Key runner storage, credentials, folder bindings and spaces by workspaceId and person, then agent as needed. Drain or explicitly park old work before switching. Close the old window state and invalidate its requests. Never replay under new credentials without rechecking actor and ownership. The signed host owns tray, login, notifications, updater, power, Open, Stop and runner state/take. Carry existing [control messages](../../applications/runner/src/runner-control.ts) over a private inherited pipe with request IDs. Keep app traffic on HTTP. In joined mode Stop only ends local work. The shared service owns scheduling.

Bundle Node, migrations, PGlite assets, plugins and runner code until a separate replacement earns removal. Test offline startup, update and restore on both Mac architectures. Measure total installed bytes and processes, including native helpers. A small Rust binary alone does not describe this product.
