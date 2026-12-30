//! An update: both copies of the server replaced one after the other, under use.
use crate::{
    copies::{SEED, connect, copy},
    runtime::Process,
    sockets, support,
};
use hyperidle_http::websocket::Message;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, sync::mpsc};

type Serving = Arc<Mutex<Vec<SocketAddr>>>;

/// As a service does: each new connection goes to one of the copies that are not stopping.
async fn service(serving: Serving) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for n in 0.. {
            let (mut near, _) = listener.accept().await.unwrap();
            let to = serving.lock().unwrap().clone();
            tokio::spawn(async move {
                let mut far = TcpStream::connect(to[n % to.len()]).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            });
        }
    });
    addr
}

/// What an answered action gives: a refused or cut request fails the test.
async fn does(addr: SocketAddr, key: &str, name: &str, input: Value) -> Value {
    let (status, body) = support::action(addr, name, Some(key), input).await;
    assert_eq!(status, 200, "{name}: {body}");
    body["data"].clone()
}

/// The messages of the conversation, oldest first.
async fn texts(addr: SocketAddr, key: &str) -> Vec<String> {
    let thread = does(addr, key, "open_thread", json!({"id":"th"})).await;
    let messages = thread["messages"].as_array().unwrap().iter().rev();
    messages
        .filter_map(|m| m["payload"]["text"].as_str().map(str::to_owned))
        .collect()
}

/// A window or a runner. It connects anew after a second, as the app and the runner do, says
/// again which call it is in, and reads the conversation when told or back.
struct Client {
    say: mpsc::UnboundedSender<Value>,
    /// The signals that arrived.
    heard: mpsc::UnboundedReceiver<Value>,
    /// The conversation as last read.
    seen: Arc<Mutex<Vec<String>>>,
}

async fn client(addr: SocketAddr, path: &'static str, key: &'static str, call: Value) -> Client {
    let (say, mut said) = mpsc::unbounded_channel::<Value>();
    let (signals, heard) = mpsc::unbounded_channel();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (ready, is_ready) = tokio::sync::oneshot::channel();
    let kept = seen.clone();
    tokio::spawn(async move {
        let mut ready = Some(ready);
        loop {
            if let Ok(mut ws) = sockets::connect(addr, path, key).await {
                let mut frames = vec![json!({"type":"subscribe","topic":"thread:th"})];
                if !call.is_null() {
                    frames.push(json!({"type":"huddle","huddleId":call}));
                }
                for frame in frames {
                    let _ = ws.send(Message::Text(frame.to_string())).await;
                }
                loop {
                    tokio::select! {
                        Some(frame) = said.recv() => {
                            ws.send(Message::Text(frame.to_string())).await.unwrap();
                        }
                        got = ws.receive() => {
                            let Ok(Message::Text(text)) = got else { break };
                            let frame: Value = serde_json::from_str(&text).unwrap();
                            match frame["type"].as_str().unwrap() {
                                "subscribed" | "update" => {
                                    let read = texts(addr, "bob").await;
                                    *kept.lock().unwrap() = read;
                                    if let Some(ready) = ready.take() {
                                        let _ = ready.send(());
                                    }
                                }
                                "signal" => drop(signals.send(frame)),
                                _ => {}
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    tokio::time::timeout(Duration::from_secs(10), is_ready)
        .await
        .expect("client never subscribed")
        .unwrap();
    Client { say, heard, seen }
}

/// Stops a copy as Kubernetes does: it gets no new connections, and a moment later it is told.
async fn stop(serving: &Serving, (mut process, addr): (Process, SocketAddr)) -> Instant {
    serving.lock().unwrap().retain(|a| *a != addr);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let told = Instant::now();
    let id = process.child.id().to_string();
    let sent = std::process::Command::new("kill")
        .args(["-TERM", &id])
        .status();
    assert!(sent.unwrap().success());
    let (status, errors) = process.wait_exit().await;
    assert!(status.success(), "{errors}");
    told
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn replacing_both_copies_under_use_is_not_noticed() {
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        db.batch_execute(
            "UPDATE users SET run=true WHERE id='bot';
             INSERT INTO users(id,name,kind,role,status,created_at,oidc_issuer,oidc_subject) VALUES
               ('cal','Cal','human','member','active','2025','http://127.0.0.1:9','cal');
             INSERT INTO device_sessions(user_id,key_hash,issuer,subject,issued) VALUES
               ('cal',encode(sha256('cal'),'hex'),'http://127.0.0.1:9','cal',1)",
        )
        .await
        .unwrap();
        let (a, b) = (copy(&database, "a", None), copy(&database, "b", None));
        let serving: Serving = Arc::new(Mutex::new(vec![a.1, b.1]));
        let addr = service(serving.clone()).await;

        let huddle = json!({"threadId":"th","huddle":{}});
        let call = does(addr, "ada", "send_message", huddle).await["message"]["id"].clone();
        let join = json!({"id":"th","message":{"id":call,"huddle":"join"}});
        does(addr, "bob", "adjust_thread", join).await;
        let ada = client(addr, "/api/ws", "ada", call.clone()).await;
        let mut bob = client(addr, "/api/ws", "bob", call.clone()).await;
        let runner = client(addr, "/api/ws?runner=1", "laptop", Value::Null).await;
        // Cal is at the first copy and does not come back.
        let mut cal = sockets::connect(a.1, "/api/ws", "cal").await.unwrap();
        sockets::next_ws(&mut cal).await;

        // Who is online, asked all the time: since when each was first seen not to be.
        let offline: Arc<Mutex<HashMap<String, Instant>>> = Arc::default();
        let gone = offline.clone();
        let polling = tokio::spawn(async move {
            loop {
                let input = json!({"ids":["ada","bob","bot","cal"]});
                let people = does(addr, "bob", "search_users", input).await;
                let rows = people.as_array().unwrap();
                assert_eq!(rows.len(), 4, "{people}");
                for row in rows {
                    if !row["runnerConnected"].as_bool().unwrap() {
                        let id = row["id"].as_str().unwrap().to_owned();
                        gone.lock().unwrap().entry(id).or_insert_with(Instant::now);
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        let done = Arc::new(AtomicBool::new(false));
        let enough = done.clone();
        let sending = tokio::spawn(async move {
            let mut sent = Vec::new();
            while !enough.load(Ordering::Relaxed) {
                let text = format!("m{}", sent.len());
                let input = json!({"threadId":"th","text":text});
                does(addr, "ada", "send_message", input).await;
                sent.push(text);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            sent
        });

        let (mut left, mut new_ones) = (None, Vec::new());
        for (old, new) in [(a, "c"), (b, "d")] {
            let new = copy(&database, new, None);
            serving.lock().unwrap().push(new.1);
            let told = stop(&serving, old).await;
            left.get_or_insert(told);
            // Even a runner still covered by its old online row must have come back.
            let before = texts(addr, "ada").await.len();
            tokio::time::timeout(Duration::from_secs(8), async {
                while [&ada, &bob, &runner]
                    .iter()
                    .any(|c| c.seen.lock().unwrap().len() <= before)
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("a client missed the next message");
            new_ones.push(new);
        }
        drop(cal);
        let left = left.unwrap();
        while !offline.lock().unwrap().contains_key("cal") {
            assert!(left.elapsed() < Duration::from_secs(20), "cal stays online");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let departed = offline.lock().unwrap()["cal"];
        assert!(departed >= left && departed.duration_since(left) < Duration::from_secs(20));
        done.store(true, Ordering::Relaxed);
        let sent = sending.await.unwrap();

        assert_eq!(texts(addr, "ada").await, sent);
        tokio::time::timeout(Duration::from_secs(5), async {
            while *bob.seen.lock().unwrap() != sent {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bob was not told of everything");
        assert!(!polling.is_finished(), "a read was refused");
        polling.abort();
        let offline: Vec<String> = offline.lock().unwrap().keys().cloned().collect();
        assert_eq!(offline, ["cal"]);

        // Still in the call, at the new copies too.
        let offer = json!({"type":"signal","huddleId":call,"to":"bob","data":"offer"});
        ada.say.send(offer).unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), bob.heard.recv()).await;
        assert_eq!(got.expect("no signal").unwrap()["from"], "ada");
        let in_call = db
            .query_one(
                "SELECT count(*) FROM huddle_presence h JOIN messages m ON m.id=h.huddle_id,
                 jsonb_array_elements(m.payload::jsonb->'people') p
                 WHERE p->>'id'=h.user_id AND p->>'leftAt' IS NULL",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(in_call.get::<_, i64>(0), 2);
    });
}
