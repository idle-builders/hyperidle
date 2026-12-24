#[allow(dead_code)]
#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::json;
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Read},
    net::{SocketAddr, TcpListener},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::Duration,
};

struct Process {
    child: Child,
    stderr: Option<mpsc::Receiver<String>>,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Process {
    fn spawn(cmd: &mut Command) -> (Self, SocketAddr) {
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let (addr_tx, addr_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = addr_tx.send(BufReader::new(out).lines().next());
        });
        let (err_tx, err_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err.read_to_string(&mut buf);
            let _ = err_tx.send(buf);
        });
        let proc = Self {
            child,
            stderr: Some(err_rx),
        };
        let addr: SocketAddr = addr_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        (proc, addr)
    }

    async fn wait_exit(&mut self) -> (ExitStatus, String) {
        let status = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(s) = self.child.try_wait().unwrap() {
                    break s;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let stderr = self
            .stderr
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        (status, stderr)
    }
}

fn command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hyperidle-server"));
    cmd.env_clear()
        .env("PORT", "0")
        .env("HYPERIDLE_API_KEY", "test-deployment")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn assert_no_secrets(text: &str) {
    for secret in [
        "private",
        "test-deployment",
        "wrong-caller-secret",
        "query-secret",
    ] {
        assert!(!text.contains(secret), "secret leaked in output: {text:?}");
    }
}

fn assert_rejected(mut cmd: Command, expected: &str) {
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "expected failure for {expected}");
    assert!(
        out.stdout.is_empty(),
        "unexpected stdout on failure: {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(expected),
        "expected {expected:?} in stderr, got: {err:?}"
    );
    assert_no_secrets(&err);
}

#[test]
fn invalid_start() {
    let mut bad_port = command();
    bad_port
        .env("PORT", "bad")
        .env("DATABASE_URL", "password=private");
    assert_rejected(bad_port, "PORT");

    let mut non_utf8_port = command();
    non_utf8_port
        .env("PORT", OsStr::from_bytes(b"\xff"))
        .env("DATABASE_URL", "host=127.0.0.1 password=private");
    assert_rejected(non_utf8_port, "PORT");

    let mut missing_key = command();
    missing_key
        .env_remove("HYPERIDLE_API_KEY")
        .env("DATABASE_URL", "host=127.0.0.1 password=private");
    assert_rejected(missing_key, "HYPERIDLE_API_KEY");

    let mut blank_key = command();
    blank_key
        .env("HYPERIDLE_API_KEY", "   ")
        .env("DATABASE_URL", "host=127.0.0.1 password=private");
    assert_rejected(blank_key, "HYPERIDLE_API_KEY");

    let mut non_utf8_key = command();
    non_utf8_key
        .env("HYPERIDLE_API_KEY", OsStr::from_bytes(b"\xff"))
        .env("DATABASE_URL", "host=127.0.0.1 password=private");
    assert_rejected(non_utf8_key, "HYPERIDLE_API_KEY");

    let mut missing_db = command();
    missing_db.env_remove("DATABASE_URL");
    assert_rejected(missing_db, "DATABASE_URL");

    let mut blank_db = command();
    blank_db.env("DATABASE_URL", "   ");
    assert_rejected(blank_db, "DATABASE_URL");

    let mut non_utf8_db = command();
    non_utf8_db.env("DATABASE_URL", OsStr::from_bytes(b"\xff"));
    assert_rejected(non_utf8_db, "DATABASE_URL");

    let mut malformed_db = command();
    malformed_db.env(
        "DATABASE_URL",
        "postgres://user:private@127.0.0.1:notaport/workspace",
    );
    assert_rejected(malformed_db, "DATABASE_URL");

    for url in [
        "dbname=workspace password=private",
        "postgres://user:private@/workspace",
        "postgres://user:private@192.0.2.1:5432/workspace",
        "postgres://user:private@localhost:5432/workspace",
        "host=127.0.0.1,192.0.2.1 password=private",
        "host=127.0.0.1 hostaddr=192.0.2.1 password=private",
    ] {
        let mut remote = command();
        remote.env("DATABASE_URL", url);
        assert_rejected(remote, "loopback");
    }

    let mut tls_required = command();
    tls_required.env(
        "DATABASE_URL",
        "postgres://user:private@127.0.0.1:5432/workspace?sslmode=require",
    );
    assert_rejected(tls_required, "TLS");

    let mut non_utf8_version = command();
    non_utf8_version
        .env("HYPERIDLE_VERSION", OsStr::from_bytes(b"\xff"))
        .env("DATABASE_URL", "host=127.0.0.1 password=private");
    assert_rejected(non_utf8_version, "HYPERIDLE_VERSION");

    let mut unreachable = command();
    unreachable.env(
        "DATABASE_URL",
        "host=/nonexistent/hyperidle-missing-pg password=private",
    );
    assert_rejected(unreachable, "Workspace unavailable");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn rejects_unmigrated_workspace_and_port_conflict() {
    support::migrated(async |url, db| {
        let config = format!("{url} dbname={db} application_name=private");
        let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = occupied.local_addr().unwrap().port();
        let mut conflict = command();
        conflict
            .env("PORT", port.to_string())
            .env("DATABASE_URL", &config);
        assert_rejected(conflict, "port");
        drop(occupied);

        let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        client
            .batch_execute("DROP TABLE pending_workflow_events")
            .await
            .unwrap();
        let mut unmigrated = command();
        unmigrated.env("DATABASE_URL", &config);
        assert_rejected(unmigrated, "migrations");
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn server_process() {
    support::migrated(async |url, db| {
        let config = format!("{url} dbname={db} application_name=private");
        let (client, conn) = tokio_postgres::connect(&config, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        let plugins_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let storage = tempfile::tempdir().unwrap();
        let mut system_created_at = String::new();
        for i in 0..3 {
            let mut cmd = command();
            cmd.env("DATABASE_URL", &config)
                .env("HYPERIDLE_VERSION", "9.8.7")
                .env("HYPERIDLE_INSTALLED_PLUGINS_DIR", storage.path())
                .env("HYPERIDLE_BUNDLED_PLUGINS_DIR", &plugins_dir);
            let (mut p, addr) = Process::spawn(&mut cmd);
            assert!(addr.ip().is_loopback());

            let sys = client
                .query_one(
                    "SELECT id,name,kind,role,status,agent_category,key_hash,created_at FROM users WHERE id='system:propagation'",
                    &[],
                )
                .await
                .unwrap();
            assert_eq!(sys.get::<_, &str>(0), "system:propagation");
            assert_eq!(sys.get::<_, &str>(1), "HyperIdle");
            assert_eq!(sys.get::<_, &str>(2), "ai");
            assert_eq!(sys.get::<_, &str>(3), "system");
            assert_eq!(sys.get::<_, &str>(4), "active");
            assert_eq!(sys.get::<_, Option<&str>>(5), None);
            assert_eq!(sys.get::<_, Option<&str>>(6), None);
            let created_at = sys.get::<_, String>(7);
            assert!(
                created_at.len() == 24 && created_at.ends_with('Z'),
                "unexpected created_at: {created_at}"
            );
            let sys_teams: i64 = client
                .query_one(
                    "SELECT count(*) FROM user_teams WHERE user_id='system:propagation'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(sys_teams, 0);
            if i == 0 {
                system_created_at = created_at;
            } else {
                assert_eq!(created_at, system_created_at);
            }

            let headers = [
                ("X-API-Key", "test-deployment"),
                ("Content-Type", "application/json"),
            ];
            if i == 0 {
                let (s, health) = support::raw_path(addr, "GET", "/api/health", &[], "").await;
                assert_eq!(s, 200);
                assert_eq!(health["status"], "ok");
                assert_eq!(health["version"], "9.8.7");

                let (s, _) = support::raw_path(addr, "GET", "/api/health/auth", &[], "").await;
                assert_eq!(s, 401);
                let (s, _) = support::raw_path(
                    addr,
                    "GET",
                    "/api/health/auth?token=query-secret",
                    &[("X-API-Key", "wrong-caller-secret")],
                    "",
                )
                .await;
                assert_eq!(s, 401);
                let (s, _) = support::raw_path(
                    addr,
                    "POST",
                    "/api/start",
                    &[("Content-Type", "application/json")],
                    r#"{"name":"Ada","company":"Example"}"#,
                )
                .await;
                assert_eq!(s, 401);

                let (s, pre_auth) =
                    support::raw_path(addr, "GET", "/api/health/auth", &[headers[0]], "").await;
                assert_eq!(s, 200);
                assert_eq!(pre_auth["userId"], "");

                let (status, data) = support::raw_path(
                    addr,
                    "POST",
                    "/api/start",
                    &headers,
                    r#"{"name":"Ada","company":"Example"}"#,
                )
                .await;
                assert_eq!(status, 200, "{data}");
                assert!(data["threadId"].as_str().is_some_and(|t| !t.is_empty()));

                let team: String = client
                    .query_one("SELECT id FROM teams WHERE is_global", &[])
                    .await
                    .unwrap()
                    .get(0);
                let actor: String = client
                    .query_one("SELECT id FROM users WHERE kind='human'", &[])
                    .await
                    .unwrap()
                    .get(0);
                let (s, post_auth) =
                    support::raw_path(addr, "GET", "/api/health/auth", &[headers[0]], "").await;
                assert_eq!(s, 200);
                assert_eq!(post_auth["userId"], actor);

                let (s, plugins) = support::action(
                    addr,
                    "search_plugins",
                    Some("test-deployment"),
                    json!({"state":"available"}),
                )
                .await;
                assert_eq!(s, 200, "{plugins}");
                assert!(
                    plugins["data"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty()),
                    "expected bundled plugins via HYPERIDLE_BUNDLED_PLUGINS_DIR: {plugins}"
                );

                let act = async |name: &str, v| {
                    let (s, b) = support::action(addr, name, Some("test-deployment"), v).await;
                    assert_eq!(s, 200, "{b}");
                };
                act("edit_plugin",json!({"source":{"kind":"bundled","name":"discipline-skills","scope":{"kind":"team","teamId":team}}})).await;
                assert_eq!(std::fs::read_dir(storage.path()).unwrap().count(), 1);
                act("edit_workflow",json!({"add":[{"teamId":team,"name":"Follow up","steps":[{"id":"start","who":{"type":"person","userId":actor},"event":"task.created"}]}]})).await;
                client
                    .batch_execute("UPDATE workflow_steps SET created_at='2020'")
                    .await
                    .unwrap();
                act("edit_task", json!({"teamId":team,"title":"Source"})).await;
                tokio::time::timeout(Duration::from_secs(5), async {
                    while client
                        .query_opt("SELECT id FROM tasks WHERE workflow_step_id='start'", &[])
                        .await
                        .unwrap()
                        .is_none()
                    {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();

                let _ws = sockets::ws_connect(addr, "test-deployment", &["conversations"]).await;
                assert!(
                    Command::new("kill")
                        .arg("-TERM")
                        .arg(p.child.id().to_string())
                        .status()
                        .unwrap()
                        .success()
                );
            } else if i == 1 {
                client.batch_execute("INSERT INTO users(id,name,kind,role,status,created_at) VALUES ('guest','Guest','human','member','active','2025'); UPDATE threads SET participants=(participants::jsonb || to_jsonb('guest'::text))::text").await.unwrap();
                let thread: String = client
                    .query_one("SELECT id FROM threads LIMIT 1", &[])
                    .await
                    .unwrap()
                    .get(0);
                let (status, reply) = support::action(
                    addr,
                    "send_message",
                    Some("test-deployment"),
                    json!({"threadId":thread,"huddle":{}}),
                )
                .await;
                assert_eq!(status, 200, "{reply}");
                let live_id = reply["data"]["message"]["id"].as_str().unwrap();
                client
                    .execute(
                        r#"INSERT INTO messages(id,sender_id,thread_id,type,payload,client_key,created_at,deleted_at) VALUES
                        ('redacted-huddle','guest',$1,'huddle','{"startedAt":"2025","endedAt":null,"redacted":true,"people":[{"id":"guest","joinedAt":"2025","leftAt":null}]}','rk','2025',NULL),
                        ('deleted-huddle','guest',$1,'huddle','{"startedAt":"2025","endedAt":null,"people":[{"id":"guest","joinedAt":"2025","leftAt":null}]}','dk','2025','2025')"#,
                        &[&thread],
                    )
                    .await
                    .unwrap();
                client
                    .execute(
                        r#"UPDATE messages SET payload=jsonb_set(payload::jsonb,'{people}',(payload::jsonb->'people')||'[{"id":"guest","joinedAt":"2025","leftAt":"2025-01-01T00:00:00.000Z"}]'::jsonb)::text WHERE id=$1"#,
                        &[&live_id],
                    )
                    .await
                    .unwrap();
                let (status, _) = support::raw_path(
                    addr,
                    "POST",
                    "/api/start",
                    &headers,
                    r#"{"name":"Ada","company":"Example"}"#,
                )
                .await;
                assert_eq!(status, 409);
                assert!(
                    Command::new("kill")
                        .arg("-INT")
                        .arg(p.child.id().to_string())
                        .status()
                        .unwrap()
                        .success()
                );
            } else {
                let row = client
                    .query_one(
                        "SELECT payload FROM messages WHERE type='huddle' AND id NOT IN ('redacted-huddle','deleted-huddle')",
                        &[],
                    )
                    .await
                    .unwrap();
                let h: serde_json::Value = serde_json::from_str(row.get(0)).unwrap();
                assert!(h["endedAt"].is_string());
                assert_eq!(h["people"][0]["leftAt"], h["endedAt"]);
                assert_eq!(h["people"][1]["leftAt"], "2025-01-01T00:00:00.000Z");
                for (id, expect_redacted) in [("redacted-huddle", true), ("deleted-huddle", false)]
                {
                    let row = client
                        .query_one("SELECT payload FROM messages WHERE id=$1", &[&id])
                        .await
                        .unwrap();
                    let raw: serde_json::Value = serde_json::from_str(row.get(0)).unwrap();
                    assert!(
                        raw["endedAt"].is_null(),
                        "{id} should stay untouched: {raw}"
                    );
                    if expect_redacted {
                        assert_eq!(
                            raw["redacted"], true,
                            "redacted huddle was un-redacted: {raw}"
                        );
                    }
                }
                client.batch_execute("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND backend_type='client backend'").await.unwrap();
            }

            let (exit, stderr) = p.wait_exit().await;
            assert_eq!(exit.success(), i < 2, "iteration {i} stderr: {stderr:?}");
            assert_no_secrets(&stderr);
            if i == 2 {
                assert!(
                    stderr.contains("Workspace disconnected"),
                    "unexpected DB loss stderr: {stderr:?}"
                );
            }
        }
    });
}

#[test]
fn shared_migration_arguments_fail_closed() {
    for args in [
        vec!["--migrate-shared"],
        vec!["--migrate-shared", "a,public", "/tmp"],
        vec!["--shared-schema", "pg_catalog"],
        vec!["--shared-schema", "missing", "extra"],
        vec!["--unknown"],
    ] {
        let mut cmd = command();
        cmd.args(args)
            .env_remove("HYPERIDLE_API_KEY")
            .env("DATABASE_URL", "host=192.0.2.1 password=private");
        assert_rejected(cmd, "arguments");
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn shared_migration_is_explicit_repeatable_and_isolated() {
    support::migrated(async |url, db| {
        let config = format!("{url} dbname={db} application_name=private");
        let (client, driver) = tokio_postgres::connect(&config, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(driver);
        client
            .batch_execute(
                "CREATE SCHEMA tenant;CREATE SCHEMA broken;CREATE TABLE broken.users(dummy int);",
            )
            .await
            .unwrap();
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
        let migrate = |name: &str| {
            let mut cmd = command();
            cmd.env_remove("HYPERIDLE_API_KEY")
                .env("DATABASE_URL", &config)
                .args(["--migrate-shared", name])
                .arg(&folder);
            cmd
        };
        assert_rejected(migrate("absent"), "schema");
        assert_rejected(migrate("broken"), "migration");
        assert!(client.query_one("SELECT to_regclass('broken.__drizzle_migrations') IS NULL AND to_regclass('broken.tasks') IS NULL",&[]).await.unwrap().get::<_,bool>(0));
        for first in [true, false] {
            let out = migrate("tenant").output().unwrap();
            assert!(out.status.success(), "{:?}", out);
            assert_no_secrets(&String::from_utf8_lossy(&out.stderr));
            assert_eq!(
                String::from_utf8(out.stdout)
                    .unwrap()
                    .trim()
                    .parse::<usize>()
                    .unwrap()
                    > 0,
                first
            );
        }
        let mut cmd = command();
        cmd.env("DATABASE_URL", &config)
            .args(["--shared-schema", "tenant"])
            .env("HYPERIDLE_SIGN_IN_ISSUER", "https://issuer.example")
            .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop");
        let (mut child, addr) = Process::spawn(&mut cmd);
        let (status, _) = support::raw_path(addr, "GET", "/api/health", &[], "").await;
        assert_eq!(status, 200);
        assert!(client.query_one("SELECT EXISTS(SELECT FROM tenant.users WHERE id='system:propagation') AND NOT EXISTS(SELECT FROM public.users WHERE id='system:propagation')",&[]).await.unwrap().get::<_,bool>(0));
        child.child.kill().unwrap();
        child.child.wait().unwrap();
        client
            .batch_execute("DROP TABLE tenant.provider_logouts")
            .await
            .unwrap();
        let mut stale = command();
        stale
            .env("DATABASE_URL", &config)
            .args(["--shared-schema", "tenant"])
            .env("HYPERIDLE_SIGN_IN_ISSUER", "https://issuer.example")
            .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop");
        assert_rejected(stale, "migrations required");
    });
}
