use hyperidle_storage::{Store::*, migrate};
use postgres::{Client, Config, NoTls};
use std::{path::Path, sync::Barrier, thread};

fn connect_store(config: &Config, tenant_role: Option<&str>) -> Client {
    let mut client = config.connect(NoTls).unwrap();
    if let Some(role) = tenant_role {
        client.batch_execute(&format!("SET ROLE {role}")).unwrap();
    }
    client
}

#[test]
#[ignore = "requires a disposable PostgreSQL service with CREATEDB"]
fn migrate_real_stores() {
    let base: Config = std::env::var("HYPERIDLE_TEST_PG")
        .expect("test service required")
        .parse()
        .unwrap();
    let mut admin = base.connect(NoTls).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework");
    let workspace_path = root.join("db/drizzle");
    let runner_path = root.join("runner-db/drizzle");
    let sqlite_archive_path = root.join("db/drizzle-sqlite-archive");

    for (mode, path, wrong_path, table, history, conflict_table, conflict_tag, expected_absent) in [
        (
            LocalWorkspace,
            workspace_path.as_path(),
            runner_path.as_path(),
            "messages",
            "drizzle.__drizzle_migrations",
            "workflow_steps",
            "0130_workflow_chain",
            "users",
        ),
        (
            SharedWorkspace,
            workspace_path.as_path(),
            runner_path.as_path(),
            "messages",
            "tenant.__drizzle_migrations",
            "workflow_steps",
            "0130_workflow_chain",
            "users",
        ),
        (
            Runner,
            runner_path.as_path(),
            workspace_path.as_path(),
            "pending_session_reports",
            "drizzle.__drizzle_migrations",
            "pending_session_reports",
            "0004_runner_pending_reports",
            "sessions",
        ),
    ] {
        let suffix: String = admin
            .query_one("SELECT replace(gen_random_uuid()::text, '-', '')", &[])
            .unwrap()
            .get(0);
        let name = format!("hi_test_{suffix}");
        let tenant_role = matches!(mode, SharedWorkspace).then(|| format!("hi_tenant_{suffix}"));
        admin
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut config = base.clone();
            config.dbname(&name);
            let mut db = config.connect(NoTls).unwrap();
            let can_restrict_role = tenant_role.as_ref().is_some_and(|role| {
                let allowed: bool = db
                    .query_one(
                        "SELECT rolsuper OR rolcreaterole FROM pg_roles WHERE rolname = current_user",
                        &[],
                    )
                    .unwrap()
                    .get(0);
                if allowed {
                    db.batch_execute(&format!(
                        "CREATE ROLE {role} NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE;
                         REVOKE CREATE ON DATABASE {name} FROM PUBLIC;
                         REVOKE ALL ON SCHEMA public FROM PUBLIC;
                         CREATE SCHEMA tenant AUTHORIZATION {role};"
                    ))
                    .unwrap();
                } else {
                    db.batch_execute(
                        "CREATE SCHEMA tenant; REVOKE CREATE ON SCHEMA public FROM PUBLIC;",
                    )
                    .unwrap();
                }
                allowed
            });
            let active_role = can_restrict_role.then(|| tenant_role.as_deref().unwrap());
            if matches!(mode, SharedWorkspace) {
                config.options("-c search_path=tenant");
                db = connect_store(&config, active_role);
            }

            // Store/journal and schema selection guards.
            assert!(
                migrate(&mut db, mode, wrong_path)
                    .unwrap_err()
                    .to_string()
                    .contains("expected")
            );
            assert!(
                migrate(&mut db, mode, &sqlite_archive_path)
                    .unwrap_err()
                    .to_string()
                    .contains("postgresql")
            );
            if matches!(mode, SharedWorkspace) {
                let mut empty_path = config.clone();
                empty_path.options("-c search_path=missing_tenant");
                let mut missing = connect_store(&empty_path, active_role);
                assert!(
                    migrate(&mut missing, mode, path)
                        .unwrap_err()
                        .to_string()
                        .contains("search_path")
                );
            } else {
                let mut wrong_schema_db = config.clone();
                db.batch_execute("CREATE SCHEMA IF NOT EXISTS other_schema")
                    .unwrap();
                wrong_schema_db.options("-c search_path=other_schema");
                let mut other = wrong_schema_db.connect(NoTls).unwrap();
                assert!(
                    migrate(&mut other, mode, path)
                        .unwrap_err()
                        .to_string()
                        .contains("public")
                );
                db.batch_execute("DROP SCHEMA other_schema").unwrap();
            }

            let journal: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path.join("meta/_journal.json")).unwrap())
                    .unwrap();
            let count = journal["entries"].as_array().unwrap().len();
            assert!(count > 0);

            // Rollback on failure leaves no applied tables or migration history.
            db.batch_execute(&format!("CREATE TABLE {conflict_table}(id text)"))
                .unwrap();
            let err = migrate(&mut db, mode, path).unwrap_err().to_string();
            assert!(err.contains(conflict_tag), "{err}");
            assert!(
                db.query_one(
                    &format!(
                        "SELECT to_regclass('{expected_absent}') IS NULL AND to_regclass('{history}') IS NULL"
                    ),
                    &[],
                )
                .unwrap()
                .get::<_, bool>(0)
            );
            db.batch_execute(&format!("DROP TABLE {conflict_table}"))
                .unwrap();

            // Synchronized concurrent first boot serializes cleanly.
            let mut second_db = connect_store(&config, active_role);
            let barrier = Barrier::new(2);
            let results = thread::scope(|s| {
                let other = s.spawn(|| {
                    barrier.wait();
                    migrate(&mut second_db, mode, path).unwrap()
                });
                barrier.wait();
                let first = migrate(&mut db, mode, path).unwrap();
                [first, other.join().unwrap()]
            });
            assert!(
                results == [0, count] || results == [count, 0],
                "{results:?}"
            );
            assert_eq!(migrate(&mut db, mode, path).unwrap(), 0);
            if matches!(mode, Runner) {
                use hyperidle_storage::{keys::*, reports::*};
                let now = "2026-12-23T10:00:00.000Z";
                persist_agent_runner_key(&mut db, "agent", "held", now).unwrap();
                persist_pending_report(&mut db, "session", "agent", "{}", now).unwrap();
                drop(db);
                db = config.connect(NoTls).unwrap();
                release_agent_runner_key(&mut db, "agent", "held").unwrap();
                assert_eq!(load_held_agent_runner_keys(&mut db).unwrap().len(), 1);
                let reports = load_pending_reports(&mut db).unwrap();
                assert_eq!(reports.len(), 1);
                delete_pending_report(&mut db, reports[0].sequence).unwrap();
                release_agent_runner_key(&mut db, "agent", "held").unwrap();
                assert!(load_held_agent_runner_keys(&mut db).unwrap().is_empty());
            }
            db.query(&format!("SELECT * FROM {table} LIMIT 0"), &[])
                .unwrap();

            let recorded: i64 = db
                .query_one(&format!("SELECT count(*) FROM {history}"), &[])
                .unwrap()
                .get(0);
            assert_eq!(recorded as usize, count);

            if matches!(mode, SharedWorkspace) {
                let drizzle_exists: bool = db
                    .query_one("SELECT to_regnamespace('drizzle') IS NOT NULL", &[])
                    .unwrap()
                    .get(0);
                assert!(
                    !drizzle_exists,
                    "SharedWorkspace must not create drizzle schema"
                );
                let fk_count: i64 = db
                    .query_one(
                        "SELECT count(*) FROM pg_constraint c
                         JOIN pg_class t ON t.oid = c.confrelid
                         WHERE c.conrelid = 'agent_sessions'::regclass
                           AND t.relnamespace = 'tenant'::regnamespace",
                        &[],
                    )
                    .unwrap()
                    .get(0);
                assert_eq!(fk_count, 3);
                let cross_schema_fks: i64 = db
                    .query_one(
                        "SELECT count(*) FROM pg_constraint c
                         JOIN pg_class src ON src.oid = c.conrelid
                         JOIN pg_class dst ON dst.oid = c.confrelid
                         WHERE c.contype = 'f'
                           AND src.relnamespace = 'tenant'::regnamespace
                           AND dst.relnamespace <> 'tenant'::regnamespace",
                        &[],
                    )
                    .unwrap()
                    .get(0);
                assert_eq!(cross_schema_fks, 0);
            }

            // Newer DB is rejected.
            db.batch_execute(&format!(
                "INSERT INTO {history} (hash, created_at) VALUES ('future', 9223372036854775807)"
            ))
            .unwrap();
            assert!(
                migrate(&mut db, mode, path)
                    .unwrap_err()
                    .to_string()
                    .contains("newer")
            );

            // Diverged history with extra rows reports mismatch rather than newer.
            let row = db
                .query_one(
                    &format!("SELECT hash, created_at FROM {history} WHERE id = 1"),
                    &[],
                )
                .unwrap();
            let orig_hash: String = row.get(0);
            let orig_when: i64 = row.get(1);
            db.batch_execute(&format!("UPDATE {history} SET hash = 'bad' WHERE id = 1"))
                .unwrap();
            assert!(
                migrate(&mut db, mode, path)
                    .unwrap_err()
                    .to_string()
                    .contains("differs")
            );

            // Tampered hash, tampered timestamp, and NULL timestamp are all rejected.
            db.batch_execute(&format!("DELETE FROM {history} WHERE hash = 'future'"))
                .unwrap();
            assert!(
                migrate(&mut db, mode, path)
                    .unwrap_err()
                    .to_string()
                    .contains("differs")
            );
            db.execute(
                &format!("UPDATE {history} SET hash = $1, created_at = $2 WHERE id = 1"),
                &[&orig_hash, &(orig_when + 1)],
            )
            .unwrap();
            assert!(
                migrate(&mut db, mode, path)
                    .unwrap_err()
                    .to_string()
                    .contains("differs")
            );
            db.batch_execute(&format!(
                "UPDATE {history} SET created_at = NULL WHERE id = 1"
            ))
            .unwrap();
            assert!(
                migrate(&mut db, mode, path)
                    .unwrap_err()
                    .to_string()
                    .contains("differs")
            );
            db.execute(
                &format!("UPDATE {history} SET created_at = $1 WHERE id = 1"),
                &[&orig_when],
            )
            .unwrap();
            assert_eq!(migrate(&mut db, mode, path).unwrap(), 0);
        }));
        admin
            .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
            .unwrap();
        if let Some(role) = tenant_role {
            let _ = admin.batch_execute(&format!("DROP ROLE IF EXISTS {role}"));
        }
        if let Err(e) = result {
            std::panic::resume_unwind(e)
        }
    }
}
