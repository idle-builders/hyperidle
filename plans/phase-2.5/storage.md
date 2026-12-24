# Wave 2 storage decision

[Migration plan](migration.md) · T-myy8a6 · tested on the Rust branch at `4cabab288`

## Approved direction · M-9bxtct

Use native PostgreSQL for the workspace and runner. Keep two separate databases on a single private cluster for a local Mac. A joined Mac needs only the runner database. Keep the shared server on PostgreSQL. The Rust host would own cluster startup, clean shutdown and upgrades. No global PostgreSQL installation should be required. Package and sign only the needed PostgreSQL components and libraries. Test offline launch and restore from a signed bundle before committing to distribution.

The trade-off is a background database service and engine upgrades on every Mac, including joined Macs. Packaging and resource checks remain release conditions. SQLite embeds in the process. Choosing it locally requires porting PostgreSQL behavior and testing against two engines. A third option is SQLite only for the runner, keeping a single dialect for workspace operations and avoiding local PostgreSQL on joined Macs. That still requires a runner schema conversion and a second recovery path.

## Rust migration runner · T-zy83cn

The [storage crate](../../crates/storage/src/lib.rs) accepts a dedicated PostgreSQL connection. The caller sets the shared tenant search path. Local databases retain the drizzle schema. The migrator serializes startup in one transaction per database, compares existing timestamps and SHA-256 hashes and rolls back on failure. Migration 0119 has three explicit public references. Shared installs bind those references to the tenant while hashing the original SQL.

Use a disposable PostgreSQL 18 service with database creation rights. Set `HYPERIDLE_TEST_PG` to its connection string and run `cargo test --locked -p hyperidle-storage --lib --test postgres -- --include-ignored`. The [CI job](../../.github/workflows/ci.yml) supplies an isolated service. No agents run in this test.

Local upgrade check on PostgreSQL 18.6 used the existing Drizzle journal reader to seed the first 129 workspace, 7 runner and 118 shared entries. Rust applied 1, 1 and 12 remaining entries respectively. All 268 hashes and timestamps matched Drizzle and a second run applied zero changes. This tests migration history. The installed application still uses its existing storage until its callers move.

## Initial feasibility experiment

Disposable Apple Silicon development checkout, Node 24, PGlite database major 18, Homebrew PostgreSQL 18.6, SQLite 3.43.2. No installed profile, live agent or external server. These are feasibility results. No Rust database driver, shipping importer or bundled server was tested.

1. Initialize a private PostgreSQL cluster with TCP disabled. Use a private Unix socket directory and separate empty workspace and runner databases. Apply the SQL files from each store's journal in order in a single transaction (without writing a migration tracking table). All 130 [workspace migrations](../../framework/db/drizzle) and 8 [runner migrations](../../framework/runner-db/drizzle) applied unchanged. SQLite rejected each first migration at a constraint. This measures SQL reuse only.
2. Seed the laptop demo using the setup CLI with an isolated database path. Close both PGlite stores and copy them. Add two synthetic pending reports for the same session to the runner copy. Read public tables, order by foreign key dependencies and insert each table as one batch in a destination transaction. Omit generated columns. Copying database directories between engines was never attempted.
3. Compare sorted JSONB row representations in both stores. All 286 workspace rows across 23 tables and 53 runner rows across 8 tables matched, excluding the generated document search vector. Dump both databases with pg_dump in custom format, restore into fresh databases and repeat the comparison after restart. Both reports retained distinct IDs. After restoring the sequence in this fixture, the next report received sequence 3. Rolling back left two rows.
4. Check generated search vectors separately. The C locale and PostgreSQL built-in C.UTF-8 each disagreed with PGlite on 11 of 100 documents, including keeping ‘2–5’ as one token where PGlite split it. On this Mac, libc with `LC_COLLATE=C` and `LC_CTYPE=en_US.UTF-8` matched all 100 after restore and restart. Recheck on other target systems with multilingual fixtures.
5. Race six PostgreSQL clients inserting different message IDs with the same thread, sender and client key using conflict suppression. Exactly one insert returned a row. This proves the index behavior only. Test action replay and wakes at the server boundary in Wave 3.

## Remaining work before replacing storage

- Prove a self-contained install with no Homebrew libraries, private sockets, single ownership, host death, stale locks, low disk space and major-version upgrade recovery. Measure installed size, idle memory and start time on both Mac architectures.
- Wire the migration runner into the Rust host and shared server when those callers move. The shared tenant journal lives on the search path. PGlite keeps its own journal in the drizzle schema.
- Use a bounded logical export on copies. Preserve sequence high-water marks even after deletions. Verify relationships, search results, settings, credentials, pending work and backup restore before switching writers. The probe buffered each whole store in memory as one batch per table (relying on single-statement inserts for self-referencing foreign keys) and reset the test sequence from the maximum existing row.
- Decide how existing installations export PGlite before removing the old runtime. A final old-app export may be needed. Never open a PGlite data directory as a native PostgreSQL cluster.

## Local process cost

Two warm pg_ctl starts on this Mac reached readiness in 129 ms with defaults and 133 ms with 16 MiB shared buffers, 20 connections and four worker slots. Each started nine processes. After disconnecting the query client, summed resident memory was about 50 MiB and 40 MiB respectively. The sum counts shared pages more than once. These samples describe the development installation immediately after startup. They do not establish steady-state usage, a performance target or a shipping configuration.

## Relocated server and restore on Apple Silicon

Copying Homebrew binaries gave a false pass. A live backend still loaded PL/pgSQL and the Snowball dictionary from Homebrew. Check the paths of loaded libraries as well as the output of pg_config.

A second probe built PostgreSQL 18.6 from the upstream source archive (SHA-256 `555610c24d53e4316da5b7d3fc25c279d96856d5e0e23ee308c328c5fa881d9f`) with a private prefix and `--without-icu --without-readline --without-zlib`. After moving the installation, initdb failed until the client tools used `@executable_path/../lib/libpq.5.dylib` and were signed again locally. The server linked only to libSystem. With Homebrew off PATH, initdb, pg_ctl, psql, pg_dump and pg_restore worked from the moved directory. A live backend loaded both modules from that directory. English search split “2–5” as expected.

The installation occupied 32 MiB. Nine processes summed to 59,152 KiB resident after a search with default settings, including shared pages counted repeatedly. The server listened only on a private Unix socket. The three partial upgrades above passed again on this build. After a restart, uncompressed custom dumps restored all 130 workspace and eight runner history entries into separate databases. A pending report kept its UUID, sequence and matching key. The next sequence was 2.

This proves local relocation for the tested tools. Distribution still needs a reproducible bundle, license notices, signing and notarization, Intel verification and sustained resource measurements. Test the installed app offline on a Mac without development tools.

## Rust host lifecycle · T-anvaqn

The [cluster owner](../../crates/storage/src/cluster.rs) takes the PostgreSQL bin directory, profile path and connection mode. It initializes PostgreSQL 18 in a staging directory on first use. A joined profile creates only the runner database. Local mode also creates the workspace database. The caller opens each store and supplies its migration journal before serving requests. The owner stays in the background host when the window closes.

Use a disposable profile. Set `HI_POSTGRES_BIN` to the directory containing initdb, postgres and pg_ctl. Run `cargo test --locked -p hyperidle-storage --test cluster --test restart -- --ignored`. The tests start real servers with TCP disabled and exercise duplicate launch, shutdown, invalid configuration, incompatible data and abrupt host loss.

A separate local probe started an empty local profile, applied 130 workspace and eight runner migrations, then saved an agent key and a terminal report. Killing the host with SIGKILL originally left a server blocking startup. With recovery enabled, reopening applied zero migrations, retained the key until the report was removed and then released it. The tests use scratch databases. Installed profiles remain untouched.

## Inventory an offline Electron copy · T-cfvhtm

Quit Electron and its runner. Keep the original untouched. Make a private copy of the entire user data directory with its permissions and symlinks preserved. Record the source account, machine, app version and backup location separately. Run this from the Rust checkout as the owner of the copy.

```sh
cargo run --locked -p hyperidle-storage --example profile_inventory -- /absolute/path/to/offline-copy
```

The report describes files and directories. A database marker alone proves neither consistency nor ownership. An ambiguous report means the destination needs checking. It can be normal for a shared profile to retain a local workspace after joining. Preserve both stores and identify the owner of each before import. Credential markers show presence only. Never start a native host in the copy.

| Source | Check before transfer |
| --- | --- |
| Local workspace in `hyperidle-pg` and `secrets.json` | Match the original workspace and person. Restore a logical export in a fresh private cluster and verify membership, tasks, documents, revisions and conversations. |
| Shared workspace in `config.json` and `credentials.json` | Keep the remote database in place. Verify the server, person and team on sign-in. Electron protected credentials require the original OS account. Never put decrypted keys in a report. |
| Device store in `runner-pg` | Restore separately. Compare held and moved keys, queued requests, sessions and pending reports before allowing the new runner to connect. Keep the old runner stopped. |
| Installed plugins and agent spaces | Compare installed plugin files with database records. Back up configured space paths and unsaved drafts separately. Spaces can live outside the profile, including under `~/.hyperidle/spaces`. Preserve links without copying their targets. |
| Window, login and Chromium state | Keep settings, Local Storage and IndexedDB in the backup. Check drafts and user preferences against the original before discarding any source data. |

Rehearse rollback on an isolated copy. Stop the destination, restore the backup to a separate directory, verify the same account and record counts, and check a representative draft, attachment and queued report. Never run two owners against live work during rehearsal. Inventory performs no import, credential conversion or restore.

## Packaged backup rehearsal · T-rx3hsk

Run the [Mac PostgreSQL tests](../../tools/postgres-mac/README.md) against the bundled binaries. On Apple Silicon the rehearsal restored the two migrated stores into a new private cluster, restarted it and compared full logical dumps plus generated search data. The first restore attempt for each store used a truncated archive and rolled back. The source stayed unchanged. Two reports retained their order and IDs. Deleting the third before backup still left sequence 4 for the next report.

This uses small synthetic fixtures. Quiesce both writers before taking sequential dumps. Separate dumps cannot give a shared snapshot while writes continue. Keep independent checksums for both archives. Truncation checks alone cannot detect every changed byte. Back up account metadata, credentials, plugins, attachments, agent spaces and drafts separately. This rehearsal covers native database recovery only.

## Electron transfer rehearsal · T-65syyh

With the legacy development dependencies installed and `HI_POSTGRES_BIN` set to the packaged PostgreSQL bin directory, run `cargo test --locked -p hyperidle-storage --test transfer -- --ignored --nocapture`. This test creates its own demo in a temporary home. It accepts no installed profile. The old setup tool and PGlite provide the source fixture until the old runtime retires. The native app has no dependency on that fixture.

The test reads eight rows at a time. It records counts and hashes from the source, checks migration history and schema, then stages rows in PostgreSQL. It loads related rows together and recomputes generated columns. Both before and after restart, 288 workspace rows across 24 tables and 53 runner rows across 8 tables matched, including search data for 100 documents. Both retry queues retained a deleted sequence gap. A changed constraint, disabled trigger, different migration history, missing row and malformed row all caused refusal.

This proves the current demo only. Row size, temporary disk use, large profiles, older schemas and interrupted cross-store transfers need separate checks. The two transactions commit separately. Discard an incomplete destination. New JSON columns would need a way to distinguish JSON null from SQL NULL. Never run the test import against a populated destination. It replaces data in disposable databases. The rehearsal does not transfer settings, credentials, spaces or files.
