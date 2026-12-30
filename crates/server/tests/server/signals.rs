//! A huddle's setup messages between windows at one copy of the server or at two, and when a
//! window's statement takes its person out.
use crate::{
    copies::{SEED, act, connect, copy},
    runtime::Process,
    sockets::{self, Ws},
    support,
};
use hyperidle_http::websocket::Message;
use hyperidle_pg::Client;
use serde_json::{Value, json};
use std::{net::SocketAddr, process::Command, time::Duration};

/// Two conversations on documents, so that the right to one can be taken away.
const CALLS: &str = r#"
 INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at)
   VALUES ('d1','One','','markdown','active','ada','2025','2025'),
          ('d2','Two','','markdown','active','ada','2025','2025');
 INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title)
   VALUES ('c1','["ada","bob"]','2025','document','d1','ada','2025','One'),
          ('c2','["ada","bob"]','2025','document','d2','ada','2025','Two');
"#;

async fn open(addr: SocketAddr, path: &str, key: &str) -> Ws {
    let mut ws = sockets::connect(addr, path, key).await.unwrap();
    assert_eq!(sockets::next_ws(&mut ws).await, json!({"type":"connected"}));
    ws
}

async fn say(ws: &mut Ws, frame: Value) {
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

/// States the call, or none, and returns once the server has read that.
async fn state(ws: &mut Ws, call: Option<&str>) {
    say(ws, json!({"type":"huddle","huddleId":call})).await;
    say(ws, json!({"type":"unsubscribe","topic":"x"})).await;
    assert_eq!(sockets::next_ws(ws).await["type"], "unsubscribed");
}

async fn window(addr: SocketAddr, key: &str, call: &str) -> Ws {
    let mut ws = open(addr, "/api/ws", key).await;
    state(&mut ws, Some(call)).await;
    ws
}

fn signal(call: &str, to: &str, data: &Value) -> Value {
    json!({"type":"signal","huddleId":call,"to":to,"data":data})
}

fn relayed(call: &str, from: &str, data: &Value) -> Value {
    json!({"type":"signal","from":from,"huddleId":call,"data":data})
}

async fn start(addr: SocketAddr, thread: &str) -> String {
    let sent = act(addr, "send_message", json!({"threadId":thread,"huddle":{}})).await;
    let id = sent["message"]["id"].as_str().unwrap().to_owned();
    adjust(addr, "bob", thread, &id, "join").await;
    id
}

async fn adjust(addr: SocketAddr, key: &str, thread: &str, call: &str, op: &str) {
    let input = json!({"id":thread,"message":{"id":call,"huddle":op}});
    let (status, body) = support::action(addr, "adjust_thread", Some(key), input).await;
    assert_eq!(status, 200, "{body}");
}

async fn count(db: &Client, sql: &str) -> i64 {
    db.query_one(&format!("SELECT count(*) FROM {sql}"), &[])
        .await
        .unwrap()
        .get(0)
}

async fn until(seconds: u64, what: &str, mut done: impl AsyncFnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(seconds), async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never: {what}"));
}

async fn here(db: &Client, user: &str, call: &str) -> bool {
    let sql = format!("huddle_presence WHERE user_id='{user}' AND huddle_id='{call}'");
    count(db, &sql).await == 1
}

fn process(copy: &Process, name: &str) {
    let sent = Command::new("kill")
        .args([name, &copy.child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn signals_reach_the_window_that_states_the_call_at_any_copy() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(CALLS).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);
        let call = start(a, "c1").await;
        let mut ada = window(a, "ada", &call).await;
        let mut bob = window(b, "bob", &call).await;
        let mut same = window(a, "laptop", &call).await;
        let mut silent = open(b, "/api/ws", "bob").await;
        let mut runner = open(b, "/api/ws?runner=1", "bob").await;

        // An offer and twenty candidates, one way and the other, and then within one copy.
        let mut sent = vec![json!({"type":"offer","sdp":"v=0\r\n\u{0}é"})];
        sent.extend((0..20).map(|n| json!({"type":"candidate","n":n})));
        for data in &sent {
            say(&mut ada, signal(&call, "bob", data)).await;
        }
        for data in &sent {
            assert_eq!(
                sockets::next_ws(&mut bob).await,
                relayed(&call, "ada", data)
            );
        }
        sent[0]["type"] = json!("answer");
        for data in &sent {
            say(&mut bob, signal(&call, "ada", data)).await;
        }
        for data in &sent {
            let expected = relayed(&call, "bob", data);
            assert_eq!(sockets::next_ws(&mut ada).await, expected);
            assert_eq!(sockets::next_ws(&mut same).await, expected);
        }
        let mut near = window(a, "bob", &call).await;
        for data in &sent {
            say(&mut ada, signal(&call, "bob", data)).await;
        }
        for data in &sent {
            let expected = relayed(&call, "ada", data);
            assert_eq!(sockets::next_ws(&mut near).await, expected);
            assert_eq!(sockets::next_ws(&mut bob).await, expected);
        }
        sockets::expect_no_ws(&mut silent).await;
        sockets::expect_no_ws(&mut runner).await;
        drop(near);

        // Exactly the socket limit, with escaped data.
        let room = (1 << 20) - signal(&call, "bob", &json!("")).to_string().len();
        let large = json!("\\".repeat(room / 2) + &"x".repeat(room % 2));
        for _ in 0..4 {
            say(&mut ada, signal(&call, "bob", &large)).await;
            assert_eq!(
                sockets::next_ws(&mut bob).await,
                relayed(&call, "ada", &large)
            );
        }
        let kept = count(&db, "signals WHERE sender='ada'").await;
        assert_eq!(kept, 1, "the relayed frame is slightly larger than 1 MiB");

        // A refused one leaves no row.
        db.batch_execute("DELETE FROM signals").await.unwrap();
        say(&mut ada, signal(&call, "bot", &large)).await;
        assert_eq!(
            sockets::next_ws(&mut ada).await,
            json!({"type":"signal_denied","huddleId":call})
        );
        assert_eq!(count(&db, "signals").await, 0);

        // Old rows go.
        say(&mut ada, signal(&call, "bob", &sent[0])).await;
        sockets::next_ws(&mut bob).await;
        db.batch_execute("UPDATE signals SET at=at-interval '61 seconds'")
            .await
            .unwrap();
        until(12, "swept", async || count(&db, "signals").await == 0).await;
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_kept_signal_is_checked_again_where_it_arrives() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(CALLS).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (far, b) = copy(&database, "b", None);
        let call = start(a, "c1").await;
        let mut ada = window(a, "ada", &call).await;
        let mut bob = window(b, "bob", &call).await;
        let data = json!({"type":"offer"});

        // B stands still while the signal is kept and something changes, then looks at it.
        let mut held = async |change: &str| {
            db.batch_execute("DELETE FROM signals").await.unwrap();
            process(&far, "-STOP");
            say(&mut ada, signal(&call, "bob", &data)).await;
            until(5, "kept", async || count(&db, "signals").await == 1).await;
            match change {
                "leave" => adjust(a, "bob", "c1", &call, "leave").await,
                sql => db.batch_execute(sql).await.unwrap(),
            }
            process(&far, "-CONT");
        };

        held("leave").await;
        sockets::expect_no_ws(&mut bob).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        sockets::expect_no_ws(&mut bob).await;
        adjust(a, "bob", "c1", &call, "join").await;

        held("UPDATE documents SET scope_kind='user',scope_id='ada' WHERE id='d1'").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        sockets::expect_no_ws(&mut bob).await;
        db.batch_execute("UPDATE documents SET scope_kind=DEFAULT,scope_id=DEFAULT WHERE id='d1'")
            .await
            .unwrap();

        held(
            "UPDATE device_sessions SET key_hash='away' WHERE key_hash=encode(sha256('ada'),'hex')",
        )
        .await;
        sockets::expect_no_ws(&mut bob).await;
        state(&mut bob, Some(&call)).await;
        db.batch_execute(
            "UPDATE device_sessions SET key_hash=encode(sha256('ada'),'hex') WHERE key_hash='away'",
        )
        .await
        .unwrap();
        held("DELETE FROM device_sessions WHERE user_id='bob'").await;
        let end = tokio::time::timeout(Duration::from_secs(5), bob.receive()).await;
        assert!(matches!(end.expect("still open"), Ok(Message::Close(_))));
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn only_a_statement_takes_a_person_out_at_once() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(CALLS).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let one = start(a, "c1").await;
        let two = start(a, "c2").await;

        // A window that reconnects closes first and is still in its call.
        let mut ada = window(a, "ada", &one).await;
        ada.close().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(here(&db, "ada", &one).await);

        // Another window here that states the call keeps them in.
        let mut ada = window(a, "ada", &one).await;
        let mut other = window(a, "laptop", &one).await;
        state(&mut ada, None).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(here(&db, "ada", &one).await);
        state(&mut other, None).await;
        until(3, "left", async || !here(&db, "ada", &one).await).await;

        // A delayed statement from before a leave and rejoin cannot cancel the new join.
        adjust(a, "ada", "c1", &one, "join").await;
        state(&mut ada, Some(&one)).await;
        adjust(a, "ada", "c1", &one, "leave").await;
        adjust(a, "ada", "c1", &one, "join").await;
        state(&mut ada, None).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(here(&db, "ada", &one).await);

        // Going from one call to another leaves the first.
        adjust(a, "ada", "c1", &one, "join").await;
        state(&mut ada, Some(&one)).await;
        state(&mut ada, Some(&two)).await;
        until(3, "left the first", async || !here(&db, "ada", &one).await).await;
        assert!(here(&db, "ada", &two).await);
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_huddle_flood_or_signal_burst_does_not_starve_or_disconnect_others() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(CALLS).await.unwrap();
        let (_a, a) = copy(&database, "a", None);
        let (_b, b) = copy(&database, "b", None);
        let call = start(a, "c1").await;

        // 1. Flooding `huddle` statements on 8 sockets must not starve another user's reads/writes.
        let stop = Arc::new(AtomicBool::new(false));
        let mut flooders = Vec::new();
        for _ in 0..8 {
            let stop = stop.clone();
            let call_id = call.clone();
            flooders.push(tokio::spawn(async move {
                let mut ws = open(a, "/api/ws", "ada").await;
                let f1 = Message::Text(json!({"type":"huddle","huddleId":call_id}).to_string());
                let f2 = Message::Text(json!({"type":"huddle","huddleId":"missing"}).to_string());
                for i in 0usize.. {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if ws
                        .send(if i % 2 == 0 { f1.clone() } else { f2.clone() })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        for _ in 0..5 {
            let (s, body) = tokio::time::timeout(
                Duration::from_secs(2),
                support::action(a, "open_thread", Some("bob"), json!({"id":"c1"})),
            )
            .await
            .expect("open_thread starved by huddle flood");
            assert_eq!(s, 200, "{body}");
        }
        stop.store(true, Ordering::Relaxed);
        for f in flooders {
            f.abort();
        }

        // 2. A burst of 1 MiB signals during a brief read pause must not disconnect the receiver
        //    nor starve another user's writes. In another call: the server may still be reading
        //    that Ada leaves the first one.
        let call = start(a, "c2").await;
        let room = (1 << 20) - signal(&call, "bob", &json!("")).to_string().len();
        let big = signal(&call, "bob", &json!("x".repeat(room)));
        let mut ada1 = window(a, "ada", &call).await;
        let mut ada2 = window(a, "laptop", &call).await;
        let mut ada3 = window(a, "ada", &call).await;
        let mut bob = window(b, "bob", &call).await;
        for _ in 0..2 {
            tokio::join!(
                say(&mut ada1, big.clone()),
                say(&mut ada2, big.clone()),
                say(&mut ada3, big.clone()),
            );
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut heard = 0;
        while let Ok(res) = tokio::time::timeout(Duration::from_millis(300), bob.receive()).await {
            assert!(
                !matches!(res, Ok(Message::Close(_)) | Err(_)),
                "peer signal burst closed victim websocket: {res:?}"
            );
            heard += 1;
        }
        assert!(heard > 0, "nothing of the burst arrived");
        say(&mut ada1, signal(&call, "bob", &json!({"alive":1}))).await;
        assert_eq!(
            sockets::next_ws(&mut bob).await,
            relayed(&call, "ada", &json!({"alive":1}))
        );
    });
}
