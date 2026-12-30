//! Several copies of the server program on one database, each with its own connections.
use crate::{
    heard,
    runtime::{Process, command},
    sockets::{self, Ws},
    support,
};
use hyperidle_http::websocket::Message;
use hyperidle_pg::Client;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::Path, time::Duration};

const ISSUER: &str = "http://127.0.0.1:9";

/// Ada with two signed-in devices, Bob with one, a team, an agent and a conversation.
pub(crate) const SEED: &str = r#"
 INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',true);
 INSERT INTO users(id,name,kind,role,status,created_at,oidc_issuer,oidc_subject) VALUES
   ('ada','Ada','human','founder','active','2025','http://127.0.0.1:9','ada'),
   ('bob','Bob','human','member','active','2025','http://127.0.0.1:9','bob');
 INSERT INTO users(id,name,kind,role,status,created_at,owner_user_id) VALUES
   ('bot','Bot','ai','agent','active','2025','ada');
 INSERT INTO user_teams(user_id,team_id) VALUES ('ada','t'),('bob','t'),('bot','t');
 INSERT INTO device_sessions(user_id,key_hash,issuer,subject,issued) VALUES
   ('ada',encode(sha256('ada'),'hex'),'http://127.0.0.1:9','ada',1),
   ('ada',encode(sha256('laptop'),'hex'),'http://127.0.0.1:9','ada',1),
   ('bob',encode(sha256('bob'),'hex'),'http://127.0.0.1:9','bob',1);
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
   VALUES ('th','team','t','ada','["ada","bob"]','2025','2025');
"#;

/// The built server, signing in as a shared one does, on `schema` of the database.
pub(crate) fn copy(database: &str, name: &str, schema: Option<&str>) -> (Process, SocketAddr) {
    let mut cmd = command();
    cmd.arg("--loopback")
        .env(
            "DATABASE_URL",
            format!("{database} application_name={name}"),
        )
        .env("HYPERIDLE_SIGN_IN_ISSUER", ISSUER)
        .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop");
    if let Some(schema) = schema {
        cmd.args(["--shared-schema", schema]);
    }
    Process::spawn(&mut cmd)
}

pub(crate) async fn connect(database: &str) -> Client {
    let (db, driver) = hyperidle_pg::connect(database).await.unwrap();
    tokio::spawn(driver);
    db
}

pub(crate) async fn act(addr: SocketAddr, name: &str, input: Value) -> Value {
    let (status, body) = support::action(addr, name, Some("ada"), input).await;
    assert_eq!(status, 200, "{name}: {body}");
    body["data"].clone()
}

/// Every topic told until nothing has come for a while, the connection still open.
pub(crate) async fn drain(ws: &mut Ws) -> Vec<String> {
    let mut topics = Vec::new();
    while let Ok(frame) = tokio::time::timeout(Duration::from_millis(500), ws.receive()).await {
        let frame = frame.expect("ws open");
        let frame: Value = serde_json::from_str(sockets::text(&frame)).unwrap();
        topics.push(frame["topic"].as_str().unwrap().to_owned());
    }
    topics
}

async fn ended(ws: &mut Ws) {
    let end = tokio::time::timeout(Duration::from_secs(5), ws.receive()).await;
    assert!(
        matches!(end.expect("still open"), Ok(Message::Close(_))),
        "not closed"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn what_one_copy_changes_reaches_those_at_another() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);

        let topics = ["thread:th", "tasks", "users", "conversations"];
        let mut bob = sockets::ws_connect(b, "bob", &topics).await;
        drain(&mut bob).await;

        let sent = act(a, "send_message", json!({"threadId":"th","text":"Hello"})).await;
        let told = drain(&mut bob).await;
        assert!(told.contains(&"thread:th".into()), "{told:?}");
        assert!(told.contains(&"conversations".into()), "{told:?}");
        // A read begun after the event sees the change.
        let read = support::action(b, "open_thread", Some("bob"), json!({"id":"th"})).await;
        assert!(
            read.1
                .to_string()
                .contains(sent["message"]["id"].as_str().unwrap()),
            "{read:?}"
        );

        let task = act(a, "edit_task", json!({"teamId":"t","title":"Draft"})).await;
        let task = &task["task"]["id"];
        assert!(drain(&mut bob).await.contains(&"tasks".into()));
        act(a, "edit_task", json!({"id":task,"title":"Draft again"})).await;
        assert!(drain(&mut bob).await.contains(&"tasks".into()));

        let step = json!({"id":"step","who":{"type":"agent","agentId":"bot"},"prompt":"Draft"});
        let workflow = json!({"add":[{"teamId":"t","name":"Daily","steps":[step]}]});
        act(a, "edit_workflow", workflow).await;
        drain(&mut bob).await;
        act(a, "edit_workflow", json!({"run":["step"]})).await;
        let told = drain(&mut bob).await;
        assert!(told.contains(&"tasks".into()), "{told:?}");

        // Somebody comes, at the other copy.
        let _bot_owner = sockets::ws_connect(a, "laptop", &[]).await;
        assert_eq!(drain(&mut bob).await, ["users"]);

        // A change that fails as it is committed is not told. Nothing else fails before.
        db.batch_execute(
            "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
               AS 'BEGIN RAISE EXCEPTION ''refused''; END';
             CREATE CONSTRAINT TRIGGER refuse AFTER INSERT ON messages
               DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION refuse()",
        )
        .await
        .unwrap();
        let input = json!({"threadId":"th","text":"Rolled back"});
        let (status, body) = support::action(a, "send_message", Some("ada"), input).await;
        assert_eq!(status, 500, "{body}");
        assert_eq!(drain(&mut bob).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_key_that_ends_at_one_copy_ends_quiet_connections_at_another() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        connect(&database).await.batch_execute(SEED).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);
        // It follows nothing and says nothing.
        let mut quiet = sockets::ws_connect(b, "ada", &[]).await;
        let mut other_device = sockets::ws_connect(b, "laptop", &[]).await;

        let key = act(a, "edit_user", json!({"id":"bot","key":"new"})).await;
        let mut agent = sockets::ws_connect(b, key["key"].as_str().unwrap(), &[]).await;
        let new = act(a, "edit_user", json!({"id":"bot","key":"new"})).await;
        ended(&mut agent).await;

        let mut runner = sockets::ws_connect(b, new["key"].as_str().unwrap(), &[]).await;
        let headers = [("X-API-Key", "ada")];
        let out = support::raw_path(a, "POST", "/api/auth/sign-out", &headers, "{}").await;
        assert_eq!(out.0, 200, "{out:?}");
        ended(&mut quiet).await;
        ended(&mut runner).await;
        sockets::expect_no_ws(&mut other_device).await;
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn two_schemas_of_one_database_do_not_hear_each_other() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute("CREATE SCHEMA other").await.unwrap();
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
        let migrated = command()
            .env("DATABASE_URL", &database)
            .args(["--migrate-shared", "other"])
            .arg(folder)
            .output()
            .unwrap();
        assert!(migrated.status.success(), "{migrated:?}");
        let other = connect(&database).await;
        other.batch_execute("SET search_path=other").await.unwrap();
        other.batch_execute(SEED).await.unwrap();

        let (_a, a) = copy(&database, "a", None);
        let (_c, c) = copy(&database, "c", Some("other"));
        let mut here = sockets::ws_connect(a, "bob", &["thread:th"]).await;
        let mut there = sockets::ws_connect(c, "bob", &["thread:th"]).await;
        act(a, "send_message", json!({"threadId":"th","text":"Here"})).await;
        assert!(drain(&mut here).await.contains(&"thread:th".into()));
        assert_eq!(drain(&mut there).await, Vec::<String>::new());
        act(c, "send_message", json!({"threadId":"th","text":"There"})).await;
        assert!(drain(&mut there).await.contains(&"thread:th".into()));
        assert_eq!(drain(&mut here).await, Vec::<String>::new());
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_copy_that_loses_its_listening_connection_ends() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (mut a, _) = copy(&database, "a", None);
        let killed = db
            .query(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                 WHERE datname=current_database() AND application_name='a' AND query LIKE 'LISTEN %'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(killed.len(), 1);
        let (status, errors) = a.wait_exit().await;
        assert!(!status.success());
        assert!(errors.contains("Workspace disconnected"), "{errors}");
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_burst_of_changes_arrives_merged_and_ends_nobody() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_b, b) = copy(&database, "b", None);
        let mut bob = sockets::ws_connect(b, "bob", &["thread:th"]).await;
        drain(&mut bob).await;
        // While who holds which key cannot be read, what is heard piles up.
        let lock = connect(&database).await;
        lock.batch_execute("BEGIN; LOCK TABLE users").await.unwrap();
        // Block exactly one update before the burst. A small first batch is delivered
        // unmerged, so racing the first snapshot makes the frame count arbitrary.
        heard::announce(&db, "thread:th").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while !db
                .query_one(
                    "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database()
                 AND application_name='b' AND wait_event_type='Lock')",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("delivery never blocked");
        for _ in 1..500 {
            heard::announce(&db, "thread:th").await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        lock.batch_execute("ROLLBACK").await.unwrap();
        let told = drain(&mut bob).await;
        // The one it was looking at, and all that waited as one.
        assert_eq!(told, ["thread:th", "thread:th"]);
        heard::announce(&db, "thread:th").await;
        sockets::told(&mut bob, "thread:th").await;
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn malformed_and_spoofed_notifications_do_not_disconnect_clients() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);
        let mut bob = sockets::ws_connect(b, "bob", &["conversations", "tasks", "thread:th"]).await;
        let mut ada = sockets::ws_connect(b, "ada", &["conversations"]).await;
        drain(&mut bob).await;
        drain(&mut ada).await;

        let channel: String = db
            .query_one(
                "SELECT 'hyperidle_' || quote_ident(current_schema())::regnamespace::oid",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        // Spoofed JSON payloads with \u0000 in thread or topic, oversized topics, and rubbish
        // must be ignored rather than aborting the delivery transaction and kicking clients.
        for payload in [
            r#"["conversations","bad\u0000thread",0]"#,
            r#"["task:1","bad\u0000thread",0]"#,
            r#"["thread:bad\u0000topic",null,0]"#,
            &format!(r#"["{}",null,0]"#, "x".repeat(7000)),
            "not-json",
        ] {
            db.execute("SELECT pg_notify($1, $2)", &[&channel, &payload])
                .await
                .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        act(
            a,
            "send_message",
            json!({"threadId":"th","text":"Still live"}),
        )
        .await;
        assert!(drain(&mut bob).await.contains(&"thread:th".into()));
        assert!(drain(&mut ada).await.contains(&"conversations".into()));
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn user_edit_does_not_deadlock_with_concurrent_changes_or_sign_in() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(
            "UPDATE user_teams SET is_default_runner=true WHERE user_id='ada' AND team_id='t';
             UPDATE users SET owner_user_id=NULL, key_hash=encode(sha256('bk'),'hex') WHERE id='bot'",
        )
        .await
        .unwrap();
        let (_a, a) = copy(&database, "a", None);

        // Hold FOR NO KEY UPDATE on team 't' (as a concurrent edit_user does), while edit_user
        // updates 'ada' (which locks user 'ada' then team 't'). Then insert referencing user 'ada'
        // (as INSERT INTO changes or device_sessions does, taking FOR KEY SHARE on user 'ada').
        // If edit_user took FOR UPDATE instead of FOR NO KEY UPDATE on users, this deadlocks.
        let holder = connect(&database).await;
        holder
            .batch_execute("BEGIN; SELECT id FROM teams WHERE id='t' FOR NO KEY UPDATE")
            .await
            .unwrap();
        let edit = tokio::spawn(support::action(
            a,
            "edit_user",
            Some("ada"),
            json!({"id":"ada","name":"Ada 2","teams":["Team"]}),
        ));
        // Wait until edit_user blocks on teams FOR NO KEY UPDATE.
        tokio::time::timeout(Duration::from_secs(5), async {
            while !db
                .query_one(
                    "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database()
                     AND application_name='a' AND wait_event_type='Lock')",
                    &[],
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("edit_user never blocked on team lock");
        // Now holder takes FOR KEY SHARE on user 'ada' (as INSERT INTO changes or device_sessions does).
        let fk_result = holder
            .execute(
                "INSERT INTO device_sessions(user_id,key_hash,issuer,subject,issued)
                 VALUES('ada',encode(sha256('newdev'),'hex'),'http://127.0.0.1:9','ada',2)",
                &[],
            )
            .await;
        holder.batch_execute("COMMIT").await.unwrap();
        fk_result.expect("deadlock between edit_user and FK on users");
        let (status, body) = edit.await.unwrap();
        assert_eq!(status, 200, "{body}");
    });
}
