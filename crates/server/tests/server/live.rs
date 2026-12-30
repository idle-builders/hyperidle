//! The live connections beside one another.
use crate::sockets::{self, Ws};
use crate::support;
use hyperidle_http::websocket::Message;
use std::{sync::Arc, time::Duration};

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_connection_that_stops_reading_holds_up_nobody_and_is_ended() {
    support::migrated(exercise)
}

async fn exercise(url: &str, schema: &str) {
    let (db, connection) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(connection);
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
         VALUES ('ada','Ada','human','member','active','2025',encode(sha256('ada'),'hex'))",
    )
    .await
    .unwrap();
    let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    // The longest topics there are, so that the network's buffers fill.
    let topic = format!("task:{}", "x".repeat(500));
    let mut deaf = sockets::ws_connect(addr, "ada", &[&topic]).await;
    let mut reading = sockets::ws_connect(addr, "ada", &[&topic]).await;
    const ROUNDS: usize = 200;
    const EACH: usize = 32;
    for _ in 0..ROUNDS {
        for _ in 0..EACH {
            inbox.changed(topic.clone());
        }
        for _ in 0..EACH {
            assert_eq!(sockets::next_ws(&mut reading).await["topic"], *topic);
        }
    }
    let got = tokio::time::timeout(Duration::from_secs(20), ended(&mut deaf))
        .await
        .expect("still open");
    assert!(got < ROUNDS * EACH, "nothing was lost: {got}");
    server.abort();
}

/// How many frames arrive before the connection is over.
async fn ended(ws: &mut Ws) -> usize {
    let mut frames = 0;
    while let Ok(Message::Text(_)) = ws.receive().await {
        frames += 1;
    }
    frames
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_change_while_a_subscription_is_being_checked_is_told_after_it() {
    support::migrated(change_during_check)
}

async fn change_during_check(url: &str, schema: &str) {
    let connect = async || {
        let (db, connection) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(connection);
        db
    };
    let (db, holder) = (connect().await, connect().await);
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
         VALUES ('ada','Ada','human','member','active','2025',encode(sha256('ada'),'hex'));
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
         VALUES ('t','user','ada','ada','[\"ada\"]','2025','2025')",
    )
    .await
    .unwrap();
    let pid: i32 = db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let released = Arc::downgrade(&db);
    let inbox = hyperidle_server::Inbox::new(db);
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    let mut ws = sockets::ws_connect(addr, "ada", &[]).await;

    // The check of the thread waits for the table.
    holder
        .batch_execute("BEGIN; LOCK TABLE threads")
        .await
        .unwrap();
    ws.send(Message::Text(
        r#"{"type":"subscribe","topic":"thread:t"}"#.into(),
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !holder
            .query_one(
                "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                &[&pid],
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the check never reached the lock");
    inbox.changed("thread:t".into());
    holder.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        sockets::next_ws(&mut ws).await,
        serde_json::json!({"type":"subscribed","topic":"thread:t"})
    );
    sockets::told(&mut ws, "thread:t").await;
    drop(ws);
    drop(inbox);
    server.abort();
    tokio::time::timeout(Duration::from_secs(2), async {
        while released.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("delivery kept the database alive");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn nul_in_topic_or_signal_does_not_abort_shared_delivery_for_others() {
    support::migrated(nul_isolation)
}

async fn nul_isolation(url: &str, schema: &str) {
    let connect = async || {
        let (db, connection) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(connection);
        db
    };
    let (db, holder) = (connect().await, connect().await);
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('ada','Ada','human','member','active','2025',encode(sha256('ada'),'hex')),
           ('eve','Eve','human','member','active','2025',encode(sha256('eve'),'hex'));
         INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
         VALUES ('doc','team','t1','Doc','','markdown','active',1,'ordinary','ada','2025','2025');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
         VALUES ('t','team','t1','ada','[\"ada\",\"eve\"]','2025','2025')",
    )
    .await
    .unwrap();
    let pid: i32 = db
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0);
    let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    let mut blocker = sockets::ws_connect(addr, "eve", &[]).await;
    let mut attacker_sub = sockets::ws_connect(addr, "eve", &[]).await;
    let mut attacker_sig = sockets::ws_connect(addr, "eve", &[]).await;
    let mut victim = sockets::ws_connect(addr, "ada", &[]).await;

    // Hold messages so blocker's signal stalls batch 1 while batch 2 collects attacker + victim.
    holder
        .batch_execute("BEGIN; LOCK TABLE messages")
        .await
        .unwrap();
    blocker
        .send(Message::Text(
            serde_json::json!({"type":"signal","huddleId":"wait","to":"eve","data":{}}).to_string(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !holder
            .query_one(
                "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                &[&pid],
            )
            .await
            .unwrap()
            .get::<_, bool>(0)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("blocker reached messages lock");

    attacker_sub
        .send(Message::Text(
            serde_json::json!({"type":"subscribe","topic":"thread:bad\u{0000}id"}).to_string(),
        ))
        .await
        .unwrap();
    attacker_sig
        .send(Message::Text(
            serde_json::json!({"type":"signal","huddleId":"h\u{0000}id","to":"eve","data":{}})
                .to_string(),
        ))
        .await
        .unwrap();
    victim
        .send(Message::Text(
            r#"{"type":"subscribe","topic":"thread:t"}"#.into(),
        ))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    holder.batch_execute("COMMIT").await.unwrap();

    assert_eq!(
        sockets::next_ws(&mut attacker_sub).await["type"],
        "forbidden"
    );
    assert_eq!(
        sockets::next_ws(&mut attacker_sig).await["type"],
        "signal_denied"
    );
    assert_eq!(
        sockets::next_ws(&mut victim).await,
        serde_json::json!({"type":"subscribed","topic":"thread:t"})
    );
    // Victim can still subscribe to a document afterwards without any aborted transaction.
    victim
        .send(Message::Text(
            r#"{"type":"subscribe","topic":"document:doc"}"#.into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        sockets::next_ws(&mut victim).await,
        serde_json::json!({"type":"subscribed","topic":"document:doc"})
    );
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn connect_storm_does_not_disconnect_healthy_users_subscriber() {
    support::migrated(connect_storm)
}

async fn connect_storm(url: &str, schema: &str) {
    let (db, connection) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(connection);
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('ada','Ada','human','member','active','2025',encode(sha256('ada'),'hex')),
           ('eve','Eve','human','member','active','2025',encode(sha256('eve'),'hex'))",
    )
    .await
    .unwrap();
    let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    let mut alice = sockets::ws_connect(addr, "ada", &["users", "tasks"]).await;
    // Open 150 connections of one user, then drop all 150 at once.
    let mut storm = Vec::with_capacity(150);
    for _ in 0..150 {
        storm.push(sockets::ws_connect(addr, "eve", &[]).await);
    }
    drop(storm);
    tokio::time::sleep(Duration::from_millis(150)).await;
    inbox.changed("tasks".into());
    // Alice must remain alive and receive the tasks update (draining at most a couple users nudges).
    let mut saw_tasks = false;
    for _ in 0..10 {
        let frame = sockets::next_ws(&mut alice).await;
        if frame["topic"] == "tasks" {
            saw_tasks = true;
            break;
        }
    }
    assert!(saw_tasks, "healthy subscriber was disconnected by storm");
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn large_signal_queue_ends_stalled_receiver_before_128_frames() {
    support::migrated(large_signal_cap)
}

async fn large_signal_cap(url: &str, schema: &str) {
    let (db, connection) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(connection);
    db.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('ada','Ada','human','member','active','2025',encode(sha256('ada'),'hex')),
           ('ben','Ben','human','member','active','2025',encode(sha256('ben'),'hex'));
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
         VALUES ('t','team','t1','ada','[\"ada\",\"ben\"]','2025','2025')",
    )
    .await
    .unwrap();
    let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    let (st, started) = support::action(
        addr,
        "send_message",
        Some("ada"),
        serde_json::json!({"threadId":"t","huddle":{}}),
    )
    .await;
    assert_eq!(st, 200, "{started:?}");
    let huddle = started["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut deaf = sockets::ws_connect(addr, "ada", &[]).await;
    let mut sender = sockets::ws_connect(addr, "ada", &[]).await;
    // Each number grows when it is written anew, together to more than one signal may have.
    sender
        .send(Message::Text(format!(
            r#"{{"type":"signal","huddleId":"{huddle}","to":"ada","data":[{}1]}}"#,
            "1e9,".repeat(200_000)
        )))
        .await
        .unwrap();
    assert_eq!(sockets::next_ws(&mut sender).await["type"], "signal_denied");
    let payload = serde_json::json!({
        "type": "signal",
        "huddleId": huddle,
        "to": "ada",
        "data": "A".repeat(700 * 1024),
    })
    .to_string();
    for _ in 0..16 {
        sender.send(Message::Text(payload.clone())).await.unwrap();
        assert_eq!(sockets::next_ws(&mut sender).await["type"], "signal");
    }
    let got = tokio::time::timeout(Duration::from_secs(10), ended(&mut deaf))
        .await
        .expect("deaf signal receiver stayed open");
    assert!(
        got < 16,
        "expected byte cap to drop deaf receiver, got {got}"
    );
    server.abort();
}
