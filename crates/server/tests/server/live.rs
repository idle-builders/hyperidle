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
