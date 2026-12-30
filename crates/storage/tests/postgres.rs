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
    let wrong_dialect = hyperidle_domain::temp::TempDir::new().unwrap();
    let meta = wrong_dialect.path().join("meta");
    std::fs::create_dir(&meta).unwrap();
    std::fs::write(
        meta.join("_journal.json"),
        br#"{"dialect":"sqlite","entries":[]}"#,
    )
    .unwrap();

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
                migrate(&mut db, mode, wrong_dialect.path())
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

#[test]
#[ignore = "requires a disposable PostgreSQL service with CREATEDB"]
fn migrate_shared_tenant_with_visible_public() {
    let base: Config = std::env::var("HYPERIDLE_TEST_PG")
        .expect("test service required")
        .parse()
        .unwrap();
    let mut admin = base.connect(NoTls).unwrap();
    let workspace_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
    let suffix: String = admin
        .query_one("SELECT replace(gen_random_uuid()::text, '-', '')", &[])
        .unwrap()
        .get(0);
    let name = format!("hi_test_{suffix}");
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut config = base.clone();
        config.dbname(&name);
        let mut db = config.connect(NoTls).unwrap();

        let local_count = migrate(&mut db, LocalWorkspace, &workspace_path).unwrap();
        assert!(local_count > 0);

        // Seed legacy peer objects in public alongside migrated public.threads(pinned boolean)
        // to exercise every catalog probe (0004, 0018, 0019, 0058, 0060) and DROP IF EXISTS guard.
        db.batch_execute(
            "CREATE TABLE public.items (id text PRIMARY KEY, blocking integer DEFAULT 0);
             CREATE TABLE public.routines (
                 id text PRIMARY KEY,
                 delegation_allowed integer DEFAULT 0,
                 human_review integer DEFAULT 0,
                 silent integer DEFAULT 0,
                 active integer DEFAULT 1,
                 description text
             );
             ALTER TABLE public.tasks ADD COLUMN cross_team integer DEFAULT 0;
             CREATE TABLE public.bets (id text PRIMARY KEY, at_risk boolean DEFAULT false);
             INSERT INTO public.propagation_log (
                 id, source_level, source_id, source_event, target_level, target_id, status, created_at
             ) VALUES ('keep', 'task', 't1', 'done', 'product', 'p1', 'pending', '2026-01-01T00:00:00Z');
             CREATE TABLE public.team_members (id text PRIMARY KEY);
             ALTER TABLE public.users ADD COLUMN team_id text;
             ALTER TABLE public.users
                 ADD CONSTRAINT legacy_public_users_tm_fk
                 FOREIGN KEY (team_id) REFERENCES public.team_members(id);
             CREATE TABLE public.filesystems (id text PRIMARY KEY);
             CREATE INDEX workflows_event_idx ON public.workflows (id);",
        )
        .unwrap();

        // Mixed-case, hyphenated tenant schema with public also visible on search_path.
        db.batch_execute(r#"CREATE SCHEMA "Tenant-1"; SET search_path = "Tenant-1", public"#)
            .unwrap();
        let initial_search_path: String = db
            .query_one("SELECT current_setting('search_path')", &[])
            .unwrap()
            .get(0);

        // Failed migration rolls back and restores search_path.
        db.batch_execute(r#"CREATE TABLE "Tenant-1".workflow_steps (id text)"#)
            .unwrap();
        let err = migrate(&mut db, SharedWorkspace, &workspace_path)
            .unwrap_err()
            .to_string();
        assert!(err.contains("0130_workflow_chain"), "{err}");
        let after_rollback_path: String = db
            .query_one("SELECT current_setting('search_path')", &[])
            .unwrap()
            .get(0);
        assert_eq!(after_rollback_path, initial_search_path);
        db.batch_execute(r#"DROP TABLE "Tenant-1".workflow_steps"#)
            .unwrap();

        // Successful migration applies every entry and restores search_path.
        let tenant_count = migrate(&mut db, SharedWorkspace, &workspace_path).unwrap();
        assert_eq!(tenant_count, local_count);
        let after_commit_path: String = db
            .query_one("SELECT current_setting('search_path')", &[])
            .unwrap()
            .get(0);
        assert_eq!(after_commit_path, initial_search_path);

        // Repeat call is a no-op and preserves search_path.
        assert_eq!(
            migrate(&mut db, SharedWorkspace, &workspace_path).unwrap(),
            0
        );
        let after_noop_path: String = db
            .query_one("SELECT current_setting('search_path')", &[])
            .unwrap()
            .get(0);
        assert_eq!(after_noop_path, initial_search_path);

        // Journal hashes and timestamps match local public history exactly.
        let same_history: bool = db
            .query_one(
                r#"SELECT
                    ARRAY(SELECT ROW(created_at, hash) FROM drizzle.__drizzle_migrations ORDER BY id)
                    =
                    ARRAY(SELECT ROW(created_at, hash) FROM "Tenant-1".__drizzle_migrations ORDER BY id)"#,
                &[],
            )
            .unwrap()
            .get(0);
        assert!(same_history);

        // 0004 coerced Tenant-1.threads.pinned to boolean despite visible public.threads.
        let pinned_type: String = db
            .query_one(
                "SELECT data_type FROM information_schema.columns
                 WHERE table_schema = 'Tenant-1' AND table_name = 'threads' AND column_name = 'pinned'",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(pinned_type, "boolean");

        // Zero cross-schema foreign keys or trigger functions in Tenant-1.
        let tenant_agent_session_fks: i64 = db
            .query_one(
                r#"SELECT count(*) FROM pg_constraint c
                   JOIN pg_class dst ON dst.oid = c.confrelid
                   WHERE c.contype = 'f'
                     AND c.conrelid = '"Tenant-1".agent_sessions'::regclass
                     AND dst.relnamespace = '"Tenant-1"'::regnamespace"#,
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(tenant_agent_session_fks, 3);

        let cross_schema_fks: i64 = db
            .query_one(
                r#"SELECT count(*) FROM pg_constraint c
                   JOIN pg_class src ON src.oid = c.conrelid
                   JOIN pg_class dst ON dst.oid = c.confrelid
                   WHERE c.contype = 'f'
                     AND src.relnamespace = '"Tenant-1"'::regnamespace
                     AND dst.relnamespace <> src.relnamespace"#,
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(cross_schema_fks, 0);

        let cross_schema_triggers: i64 = db
            .query_one(
                r#"SELECT count(*) FROM pg_trigger t
                   JOIN pg_class rel ON rel.oid = t.tgrelid
                   JOIN pg_proc fn ON fn.oid = t.tgfoid
                   WHERE NOT t.tgisinternal
                     AND rel.relnamespace = '"Tenant-1"'::regnamespace
                     AND fn.pronamespace <> rel.relnamespace"#,
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(cross_schema_triggers, 0);

        let tenant_trigger_exists: bool = db
            .query_one(
                r#"SELECT EXISTS (
                       SELECT 1 FROM pg_trigger
                       WHERE tgrelid = '"Tenant-1".threads'::regclass
                         AND tgname = 'threads_host_immutable_trg'
                   )"#,
                &[],
            )
            .unwrap()
            .get(0);
        assert!(tenant_trigger_exists);

        // Public sentinel tables, columns, rows, constraints, and indexes are untouched.
        let public_intact: bool = db
            .query_one(
                "SELECT
                    (SELECT data_type FROM information_schema.columns
                     WHERE table_schema = 'public' AND table_name = 'items' AND column_name = 'blocking') = 'integer'
                 AND (SELECT data_type FROM information_schema.columns
                      WHERE table_schema = 'public' AND table_name = 'routines' AND column_name = 'active') = 'integer'
                 AND EXISTS (
                     SELECT 1 FROM information_schema.columns
                     WHERE table_schema = 'public' AND table_name = 'routines' AND column_name = 'description'
                 )
                 AND (SELECT data_type FROM information_schema.columns
                      WHERE table_schema = 'public' AND table_name = 'tasks' AND column_name = 'cross_team') = 'integer'
                 AND (SELECT data_type FROM information_schema.columns
                      WHERE table_schema = 'public' AND table_name = 'bets' AND column_name = 'at_risk') = 'boolean'
                 AND (SELECT target_level FROM public.propagation_log WHERE id = 'keep') = 'product'
                 AND EXISTS (
                     SELECT 1 FROM pg_constraint
                     WHERE conrelid = 'public.users'::regclass
                       AND conname = 'legacy_public_users_tm_fk'
                 )
                 AND to_regclass('public.filesystems') IS NOT NULL
                 AND to_regclass('public.workflows_event_idx') IS NOT NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert!(public_intact, "tenant migration mutated public objects");
    }));

    admin
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .unwrap();
    if let Err(e) = result {
        std::panic::resume_unwind(e)
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn provider_identity_schema() {
    let mut db = std::env::var("HYPERIDLE_TEST_PG")
        .unwrap()
        .parse::<Config>()
        .unwrap()
        .connect(NoTls)
        .unwrap();
    let sql = include_str!("../../../framework/db/drizzle/0135_provider_identity.sql");
    db.batch_execute(
        "CREATE TEMP TABLE users(kind text NOT NULL,email text UNIQUE);
        INSERT INTO users VALUES ('human','old@example.test')",
    )
    .unwrap();
    assert!(
        db.batch_execute(sql)
            .unwrap_err()
            .as_db_error()
            .unwrap()
            .message()
            .contains("fresh schema")
    );
    db.batch_execute("UPDATE users SET email=NULL").unwrap();
    db.batch_execute(sql).unwrap();
    let insert = "INSERT INTO users(kind,oidc_issuer,oidc_subject) VALUES ($1,$2,$3)";
    db.execute(insert, &[&"human", &"id", &"one"]).unwrap();
    for (kind, issuer, sub) in [
        ("human", "id", "one"),
        ("ai", "id", "two"),
        ("human", " ", "abc"),
        ("human", "id", "\t"),
    ] {
        assert!(db.execute(insert, &[&kind, &issuer, &sub]).is_err());
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn installed_plugins_are_read_in_before_their_folder_column_goes() {
    let base: Config = std::env::var("HYPERIDLE_TEST_PG").unwrap().parse().unwrap();
    let mut admin = base.connect(NoTls).unwrap();
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
    // The journal as it was before.
    let old = hyperidle_domain::temp::TempDir::new().unwrap();
    std::fs::create_dir(old.path().join("meta")).unwrap();
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(all.join("meta/_journal.json")).unwrap()).unwrap();
    let entries = journal["entries"].as_array_mut().unwrap();
    entries.retain(|e| e["idx"].as_i64().unwrap() < 138);
    for entry in entries {
        let file = format!("{}.sql", entry["tag"].as_str().unwrap());
        std::fs::copy(all.join(&file), old.path().join(&file)).unwrap();
    }
    std::fs::write(old.path().join("meta/_journal.json"), journal.to_string()).unwrap();

    let plugin = hyperidle_domain::temp::TempDir::new().unwrap();
    std::fs::write(
        plugin.path().join("plugin.json"),
        r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"kept"}"#,
    )
    .unwrap();
    std::fs::write(plugin.path().join("mcp.json"), r#"{"b":{},"a":{}}"#).unwrap();

    let name = format!("hi_test_takeover_{}", std::process::id());
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let mut config = base.clone();
    config.dbname(&name);
    let mut db = config.connect(NoTls).unwrap();
    migrate(&mut db, LocalWorkspace, old.path()).unwrap();
    db.batch_execute("INSERT INTO teams(id,name,created_at) VALUES('t','T','2025')")
        .unwrap();
    let insert = "INSERT INTO plugins(id,name,version,state,installed_at,updated_at,scope_team_id,source_kind,source_address,install_path)
        VALUES($1,$1,'0','enabled','2025','2025','t','folder','/x',$2)";
    for (id, path) in [
        ("there", plugin.path().to_str()),
        ("gone", Some("/no/such/folder")),
        ("never", None),
    ] {
        db.execute(insert, &[&id, &path]).unwrap();
    }
    db.batch_execute(
        r#"INSERT INTO users(id,name,kind,role,status,created_at) VALUES
        ('me','Me','human','member','active','2025');
        INSERT INTO write_receipts(user_id,key,request,reply) VALUES
        ('me',gen_random_uuid(),'a','{"id":"there","path":"/old","contributions":[]}'),
        ('me',gen_random_uuid(),'b','{"data":{"contributions":[]}}'),
        ('me',gen_random_uuid(),'c','{"id":"never","path":null,"contributions":[]}')"#,
    )
    .unwrap();
    migrate(&mut db, LocalWorkspace, &all).unwrap();

    let replies: Vec<serde_json::Value> = db
        .query("SELECT reply FROM write_receipts ORDER BY request", &[])
        .unwrap()
        .iter()
        .map(|row| serde_json::from_str(row.get(0)).unwrap())
        .collect();
    assert_eq!(
        replies,
        [
            serde_json::json!({"id":"there","mcp":r#"["b","a"]"#,"contributions":[]}),
            serde_json::json!({"data":{"contributions":[]}}),
            serde_json::json!({"id":"never","mcp":null,"contributions":[]}),
        ]
    );

    let kept: Vec<(String, Option<String>, Option<String>)> = db
        .query(
            "SELECT id,manifest::json->>'name',mcp_servers FROM plugins WHERE manifest IS DISTINCT FROM '' ORDER BY id",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    let there = (
        "there".into(),
        Some("kept".into()),
        Some(r#"["b","a"]"#.into()),
    );
    assert_eq!(kept, [("never".into(), None, None), there]);
    let gone: String = db
        .query_one("SELECT manifest FROM plugins WHERE id='gone'", &[])
        .unwrap()
        .get(0);
    assert_eq!(gone, "");
    assert!(plugin.path().join("plugin.json").is_file());

    drop(db);
    admin
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .unwrap();
}
