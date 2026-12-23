# Wave 2 storage decision

[Migration plan](migration.md) · T-myy8a6 · tested on the Rust branch at `4cabab288`

## Recommendation to confirm

Use native PostgreSQL for the workspace and runner. Keep two separate databases on a single private cluster for a local Mac. A joined Mac needs only the runner database. Keep the shared server on PostgreSQL. The Rust host would own cluster startup, clean shutdown and upgrades. No global PostgreSQL installation should be required. Package and sign only the needed PostgreSQL components and libraries. Test offline launch and restore from a signed bundle before committing to distribution.

The trade-off is a background database process and engine upgrades on every Mac, including joined Macs. SQLite embeds in the process. Choosing it locally requires porting PostgreSQL behavior and testing against two engines. A third option is SQLite only for the runner, keeping a single dialect for workspace operations and avoiding local PostgreSQL on joined Macs. That still requires a runner schema conversion and a second recovery path.

## What was exercised

Disposable Apple Silicon development checkout, Node 24, PGlite database major 18, Homebrew PostgreSQL 18.6, SQLite 3.43.2. No installed profile, live agent or external server. These are feasibility results. No Rust database driver, shipping importer or bundled server was tested.

1. Initialize a private PostgreSQL cluster with TCP disabled. Use a private Unix socket directory and separate empty workspace and runner databases. Apply the SQL files from each store's journal in order in a single transaction (without writing a migration tracking table). All 130 [workspace migrations](../../framework/db/drizzle) and 8 [runner migrations](../../framework/runner-db/drizzle) applied unchanged. SQLite rejected each first migration at a constraint. This measures SQL reuse only.
2. Seed the laptop demo using the setup CLI with an isolated database path. Close both PGlite stores and copy them. Add two synthetic pending reports for the same session to the runner copy. Read public tables, order by foreign key dependencies and insert each table as one batch in a destination transaction. Omit generated columns. Copying database directories between engines was never attempted.
3. Compare sorted JSONB row representations in both stores. All 286 workspace rows across 23 tables and 53 runner rows across 8 tables matched, excluding the generated document search vector. Dump both databases with pg_dump in custom format, restore into fresh databases and repeat the comparison after restart. Both reports retained distinct IDs. After restoring the sequence in this fixture, the next report received sequence 3. Rolling back left two rows.
4. Check generated search vectors separately. The C locale and PostgreSQL built-in C.UTF-8 each disagreed with PGlite on 11 of 100 documents, including keeping ‘2–5’ as one token where PGlite split it. On this Mac, libc with `LC_COLLATE=C` and `LC_CTYPE=en_US.UTF-8` matched all 100 after restore and restart. Recheck on other target systems with multilingual fixtures.
5. Race six PostgreSQL clients inserting different message IDs with the same thread, sender and client key using conflict suppression. Exactly one insert returned a row. This proves the index behavior only. Test action replay and wakes at the server boundary in Wave 3.

## Remaining work before replacing storage

- Prove a self-contained install with no Homebrew libraries, private sockets, single ownership, host death, stale locks, low disk space and major-version upgrade recovery. Measure installed size, idle memory and start time on both Mac architectures.
- Choose a Rust driver and implement migrations with the correct journal location, ordered transactions and downgrade checks. The shared tenant journal lives on the search path. PGlite keeps its own journal in the drizzle schema.
- Use a bounded logical export on copies. Preserve sequence high-water marks even after deletions. Verify relationships, search results, settings, credentials, pending work and backup restore before switching writers. The probe buffered each whole store in memory as one batch per table (relying on single-statement inserts for self-referencing foreign keys) and reset the test sequence from the maximum existing row.
- Decide how existing installations export PGlite before removing the old runtime. A final old-app export may be needed. Never open a PGlite data directory as a native PostgreSQL cluster.

## Local process cost

Two warm pg_ctl starts on this Mac reached readiness in 129 ms with defaults and 133 ms with 16 MiB shared buffers, 20 connections and four worker slots. Each started nine processes. After disconnecting the query client, summed resident memory was about 50 MiB and 40 MiB respectively. The sum counts shared pages more than once. These samples describe the development installation immediately after startup. They do not establish steady-state usage, a performance target or a shipping configuration.
