//! Who is online and who is still in a call, known to every copy of the server.
use crate::{
    copies::{SEED, act, connect, copy, drain},
    heard,
    runtime::Process,
    sockets::{self, Ws},
    support,
};
use hyperidle_http::websocket::Message;
use hyperidle_pg::Client;
use serde_json::{Value, json};
use std::{net::SocketAddr, process::Command, sync::Arc, time::Duration};

async fn socket(addr: SocketAddr, path: &str, key: &str) -> Ws {
    let mut ws = sockets::connect(addr, path, key).await.unwrap();
    assert_eq!(sockets::next_ws(&mut ws).await, json!({"type":"connected"}));
    ws
}

async fn window(addr: SocketAddr, key: &str) -> Ws {
    socket(addr, "/api/ws", key).await
}

async fn runner(addr: SocketAddr, key: &str) -> Ws {
    socket(addr, "/api/ws?runner=1", key).await
}

async fn say(ws: &mut Ws, huddle: Option<&str>) {
    let frame = json!({"type":"huddle","huddleId":huddle});
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

/// Ada and her agent, as Bob at `addr` sees them.
async fn online(addr: SocketAddr) -> (bool, bool) {
    let input = json!({"ids":["ada","bot"]});
    let (status, body) = support::action(addr, "search_users", Some("bob"), input).await;
    assert_eq!(status, 200, "{body}");
    let row = |id: &str| {
        let rows = body["data"].as_array().unwrap();
        let row = rows.iter().find(|r| r["id"] == id).unwrap();
        row["runnerConnected"].as_bool().unwrap()
    };
    (row("ada"), row("bot"))
}

/// Polls until `done`, for what a copy does on its own time.
async fn until(seconds: u64, what: &str, mut done: impl AsyncFnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(seconds), async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never: {what}"));
}

async fn count(db: &Client, sql: &str) -> i64 {
    db.query_one(&format!("SELECT count(*) FROM {sql}"), &[])
        .await
        .unwrap()
        .get(0)
}

fn signal(process: &Process, name: &str) {
    let sent = Command::new("kill")
        .args([name, &process.child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_locked_presence_row_does_not_keep_live_connections_open() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (mut server, addr) = copy(&database, "a", None);
        let mut ada = window(addr, "ada").await;
        db.batch_execute("BEGIN; SELECT * FROM presence FOR UPDATE")
            .await
            .unwrap();
        signal(&server, "-TERM");
        let end = tokio::time::timeout(Duration::from_secs(4), ada.receive()).await;
        assert!(matches!(
            end.expect("still open"),
            Err(_) | Ok(Message::Close(_))
        ));
        db.batch_execute("COMMIT").await.unwrap();
        assert!(server.wait_exit().await.0.success());
        assert_eq!(count(&db, "presence WHERE user_id='ada'").await, 1);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn somebody_at_one_copy_is_online_at_another_until_their_rows_run_out() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute("UPDATE users SET run=true WHERE id='bot'")
            .await
            .unwrap();
        let (mut polite, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);
        let (killed, c) = copy(&database, "c", None);
        let mut bob = sockets::ws_connect(b, "bob", &["users"]).await;
        drain(&mut bob).await;
        assert_eq!(online(b).await, (false, false));

        let mut ada = window(a, "ada").await;
        assert_eq!(online(b).await, (true, false));
        assert_eq!(drain(&mut bob).await, ["users"]);
        // The owner's runner runs the agent.
        let mut ran = runner(a, "laptop").await;
        assert_eq!(online(b).await, (true, true));
        ran.close().await.unwrap();
        until(5, "no runner", async || online(b).await == (true, false)).await;
        ada.close().await.unwrap();
        until(5, "gone", async || online(b).await == (false, false)).await;

        // A stopping copy gives its rows ten more seconds, to connect elsewhere in.
        let _ada = runner(a, "ada").await;
        assert_eq!(online(b).await, (true, true));
        signal(&polite, "-TERM");
        assert!(polite.wait_exit().await.0.success());
        assert_eq!(online(b).await, (true, true));
        let soon = "presence WHERE until<=clock_timestamp()+interval '10 seconds'";
        assert_eq!(count(&db, soon).await, 1);
        db.batch_execute("UPDATE presence SET until=clock_timestamp()")
            .await
            .unwrap();
        assert_eq!(online(b).await, (false, false));

        // A killed copy cannot: its rows run out.
        let _ada = window(c, "ada").await;
        drop(killed);
        assert_eq!(online(b).await, (true, false));
        drain(&mut bob).await;
        db.batch_execute("UPDATE presence SET until=clock_timestamp() WHERE user_id='ada'")
            .await
            .unwrap();
        assert_eq!(online(b).await, (false, false));
        // And a beat of another removes them and says so.
        let told = tokio::time::timeout(Duration::from_secs(12), bob.receive()).await;
        assert!(sockets::text(&told.unwrap().unwrap()).contains("users"));
        assert_eq!(count(&db, "presence WHERE user_id='ada'").await, 0);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn coming_and_going_quickly_ends_in_the_right_state() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let mut kept = Vec::new();
        for i in 0..200 {
            let next = if i % 3 == 0 {
                runner(a, "ada").await
            } else {
                window(a, "ada").await
            };
            // Now two are open, now none, and the one dropped is not waited for.
            kept.push(next);
            if i % 2 == 1 {
                kept.clear();
            }
        }
        kept.push(window(a, "ada").await);
        let row = "presence WHERE user_id='ada' AND NOT runner";
        until(5, "one window", async || count(&db, row).await == 1).await;
        kept.clear();
        let row = "presence WHERE user_id='ada'";
        until(5, "nothing", async || count(&db, row).await == 0).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(count(&db, row).await, 0);
    });
}

async fn start(addr: SocketAddr) -> String {
    let sent = act(addr, "send_message", json!({"threadId":"th","huddle":{}})).await;
    sent["message"]["id"].as_str().unwrap().to_owned()
}

async fn adjust(addr: SocketAddr, key: &str, huddle: &str, op: &str) {
    let input = json!({"id":"th","message":{"id":huddle,"huddle":op}});
    let (status, body) = support::action(addr, "adjust_thread", Some(key), input).await;
    assert_eq!(status, 200, "{body}");
}

/// Who is in the call by its message, and whether it has ended.
async fn inside(db: &Client, huddle: &str) -> (Vec<String>, bool) {
    let row = db
        .query_one("SELECT payload FROM messages WHERE id=$1", &[&huddle])
        .await
        .unwrap();
    let payload: Value = serde_json::from_str(row.get(0)).unwrap();
    let people = payload["people"].as_array().unwrap();
    let mut here: Vec<String> = people
        .iter()
        .filter(|p| p["leftAt"].is_null())
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    here.sort();
    (here, !payload["endedAt"].is_null())
}

async fn silent_for(db: &Client, user: &str, seconds: i32) {
    db.execute(
        "UPDATE huddle_presence SET seen=clock_timestamp()-$2::int*interval '1 second'
         WHERE user_id=$1",
        &[&user, &seconds],
    )
    .await
    .unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_call_outlives_a_copy_and_takes_out_only_who_stays_away() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let id = start(a).await;
        adjust(a, "bob", &id, "join").await;
        let mut ada = window(a, "ada").await;
        say(&mut ada, Some(&id)).await;

        // A copy that starts leaves the call alone.
        let (_b, b) = copy(&database, "b", None);
        assert_eq!(
            inside(&db, &id).await,
            (vec!["ada".into(), "bob".into()], false)
        );
        let mut bob = sockets::ws_connect(b, "bob", &["thread:th"]).await;
        say(&mut bob, Some(&id)).await;

        // Ada's line is lost and she comes back at the other copy within the time.
        drop(ada);
        silent_for(&db, "ada", 60).await;
        let mut ada = window(b, "ada").await;
        say(&mut ada, Some(&id)).await;
        let renewed = "huddle_presence WHERE user_id='ada' AND seen > clock_timestamp()-interval '20 seconds'";
        until(12, "renewed", async || count(&db, renewed).await == 1).await;
        assert_eq!(inside(&db, &id).await.0, ["ada", "bob"]);
        assert_eq!(drain(&mut bob).await, Vec::<String>::new());

        // She stays away, though another window and her runner stay, and two copies sweep at once.
        let _other = window(a, "laptop").await;
        let mut ran = runner(b, "laptop").await;
        say(&mut ran, Some(&id)).await;
        let lock = connect(&database).await;
        lock.batch_execute("BEGIN; SELECT id FROM threads WHERE id='th' FOR UPDATE")
            .await
            .unwrap();
        drop(ada);
        silent_for(&db, "ada", 76).await;
        let sweeping = "pg_stat_activity WHERE datname=current_database()
                        AND application_name IN ('a','b') AND wait_event_type='Lock'";
        until(15, "both sweep", async || count(&db, sweeping).await == 2).await;
        lock.batch_execute("COMMIT").await.unwrap();
        sockets::told(&mut bob, "thread:th").await;
        assert_eq!(inside(&db, &id).await, (vec!["bob".into()], false));
        tokio::time::sleep(Duration::from_millis(500)).await;
        let left = r#"changes WHERE "after"::jsonb->'message'->>'huddle'='leave'"#;
        assert_eq!(count(&db, left).await, 1);

        // Saying a call gets nobody into it.
        let mut ada = window(a, "ada").await;
        say(&mut ada, Some(&id)).await;
        // Stating no call leaves at once, and the last one ends the call.
        say(&mut bob, None).await;
        until(3, "ended", async || inside(&db, &id).await.1).await;
        assert_eq!(count(&db, "huddle_presence").await, 0);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_renewal_or_a_new_join_at_the_moment_of_the_sweep_wins() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (writer, driver) = hyperidle_pg::connect(&database).await.unwrap();
        tokio::spawn(driver);
        let writer = Arc::new(tokio::sync::RwLock::new(writer));
        let inbox = heard::inbox(writer, url).await;
        let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(hyperidle_server::serve(listener, app));
        db.batch_execute(
            "UPDATE users SET key_hash=encode(sha256(convert_to(id,'UTF8')),'hex') WHERE kind='human'",
        )
        .await
        .unwrap();
        let id = start(addr).await;
        adjust(addr, "bob", &id, "join").await;

        // A renewal that lands while the sweep waits for the message.
        let lock = connect(&database).await;
        lock.batch_execute("BEGIN; SELECT id FROM threads WHERE id='th' FOR UPDATE")
            .await
            .unwrap();
        silent_for(&db, "ada", 76).await;
        let sweep = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.beat().await.map_err(|_| ()) }
        });
        let waiting =
            "pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'";
        until(5, "sweep waits", async || count(&db, waiting).await == 1).await;
        silent_for(&lock, "ada", 0).await;
        lock.batch_execute("COMMIT").await.unwrap();
        sweep.await.unwrap().unwrap();
        assert_eq!(inside(&db, &id).await.0, ["ada", "bob"]);

        // A new join against the sweep, in one order and the other.
        for seed in 0..40_u64 {
            silent_for(&db, "ada", 76).await;
            let sweep = async {
                tokio::time::sleep(Duration::from_micros(seed * 7919 % 4000)).await;
                inbox.beat().await.map_err(|_| ()).unwrap();
            };
            tokio::join!(sweep, adjust(addr, "ada", &id, "join"));
            assert_eq!(inside(&db, &id).await.0, ["ada", "bob"], "seed {seed}");
            let row = "huddle_presence WHERE user_id='ada'";
            assert_eq!(count(&db, row).await, 1, "seed {seed}");
        }

        // Somebody who may no longer press the button is taken out all the same.
        db.batch_execute(
            r#"UPDATE threads SET participants='["bob"]';
               UPDATE users SET status='retired' WHERE id='ada'"#,
        )
        .await
        .unwrap();
        silent_for(&db, "ada", 76).await;
        inbox.beat().await.map_err(|_| ()).unwrap();
        assert_eq!(inside(&db, &id).await.0, ["bob"]);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn editing_a_call_into_text_removes_every_callers_row() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_server, addr) = copy(&database, "a", None);
        let id = start(addr).await;
        adjust(addr, "bob", &id, "join").await;
        assert_eq!(count(&db, "huddle_presence").await, 2);
        let edit = json!({"threadId":"th","messageId":id,"text":"Cancelled"});
        act(addr, "send_message", edit).await;
        assert_eq!(count(&db, "huddle_presence").await, 0);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_stopping_copy_refuses_upgrades_while_presence_drains() {
    support::migrated(async |url, name| {
        let db = connect(&format!("{url} dbname={name}")).await;
        let inbox = heard::inbox(Arc::new(tokio::sync::RwLock::new(db)), url).await;
        let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(hyperidle_server::serve(listener, app));
        let _open = socket(addr, "/api/ws", "deployment").await;
        inbox.stop_presence();
        assert!(
            sockets::connect(addr, "/api/ws", "deployment")
                .await
                .is_err()
        );
    });
}
