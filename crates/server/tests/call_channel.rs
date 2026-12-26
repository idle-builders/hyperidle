#[allow(dead_code)]
mod support;
use axum::{
    Json, Router,
    extract::{
        Request,
        ws::{Message as WsMessage, WebSocketUpgrade},
    },
    http::StatusCode,
    middleware::{self, Next},
    response::IntoResponse,
    routing::{any, get, post},
};
use futures_util::{SinkExt, StreamExt};
use hyperidle_connect::{Error, huddle::Channel};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{
    Notify,
    mpsc::{UnboundedSender, unbounded_channel},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
struct ReadGate {
    target_key: Mutex<Option<String>>,
    entered: Notify,
    release: Notify,
}

impl ReadGate {
    fn arm(&self, key: &str) {
        *self.target_key.lock().unwrap() = Some(key.to_owned());
    }
    fn disarm_and_release(&self) {
        *self.target_key.lock().unwrap() = None;
        self.release.notify_waiters();
    }
}

/// A huddle with the live connection it would hang on in the app.
struct Peer {
    channel: Channel,
    out: UnboundedSender<String>,
}

impl std::ops::Deref for Peer {
    type Target = Channel;
    fn deref(&self) -> &Channel {
        &self.channel
    }
}

impl std::ops::DerefMut for Peer {
    fn deref_mut(&mut self) -> &mut Channel {
        &mut self.channel
    }
}

impl Peer {
    async fn open(
        base: &str,
        key: &str,
        user: &str,
        thread: &str,
        join: Option<&str>,
    ) -> Result<Self, Error> {
        let (hear, heard) = unbounded_channel();
        let (out, mut outgoing) = unbounded_channel::<String>();
        if let Some(mut ws) = subscribed(base, key, thread, &hear).await {
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        frame = outgoing.recv() => match frame {
                            Some(frame) => {
                                let _ = ws.send(Message::Text(frame.into())).await;
                            }
                            None => break,
                        },
                        message = ws.next() => match message {
                            Some(Ok(Message::Text(text))) => {
                                let _ = hear.send(serde_json::from_str(&text).unwrap());
                            }
                            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                            _ => break,
                        },
                    }
                }
            });
        }
        let channel = Channel::open(base, key, user, thread, join, heard).await?;
        Ok(Self { channel, out })
    }

    async fn signal(&mut self, to: &str, data: &Value) -> Result<(), Error> {
        let frame = self.channel.signal(to, data)?;
        self.out
            .send(frame.to_string())
            .map_err(|_| Error::Unavailable)
    }

    async fn leave(self) -> Result<(), Error> {
        self.channel.leave().await
    }
}

/// A socket that already listens to the thread, so nothing falls between joining and listening.
async fn subscribed(
    base: &str,
    key: &str,
    thread: &str,
    hear: &UnboundedSender<Value>,
) -> Option<Ws> {
    let ticket: Value = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .ok()?
        .post(format!("{base}/api/auth/ws-token"))
        .header("X-API-Key", key)
        .json(&json!({}))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let url = format!(
        "ws{}/api/ws?token={}",
        base.strip_prefix("http")?,
        ticket["token"].as_str()?
    );
    let (mut ws, _) = connect_async(url).await.ok()?;
    let topic = format!("thread:{thread}");
    let subscribe = json!({"type":"subscribe","topic":topic}).to_string();
    ws.send(Message::Text(subscribe.into())).await.ok()?;
    loop {
        let Message::Text(text) = ws.next().await?.ok()? else {
            continue;
        };
        let frame: Value = serde_json::from_str(&text).ok()?;
        if frame["topic"] == topic {
            return (frame["type"] == "subscribed").then_some(ws);
        }
        let _ = hear.send(frame);
    }
}

async fn ws_open_extra(addr: SocketAddr, base_path: &str, key: &str) -> Ws {
    let (st, tok) = support::raw_path(
        addr,
        "POST",
        &format!("{base_path}/api/auth/ws-token"),
        &[("Content-Type", "application/json"), ("X-API-Key", key)],
        "{}",
    )
    .await;
    assert_eq!(st, 200, "{tok}");
    let (mut ws, _) = connect_async(format!(
        "ws://{addr}{base_path}/api/ws?token={}",
        tok["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let msg: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(msg, json!({"type":"connected"}));
    ws
}

#[tokio::test]
async fn rejects_redirects_and_insecure_addresses() {
    let trap_hits = Arc::new(AtomicUsize::new(0));
    let hits = trap_hits.clone();
    let trap_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let trap_base = format!("http://{}", trap_listener.local_addr().unwrap());
    let trap_app = Router::new().fallback(any(move || {
        let hits = hits.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            StatusCode::OK
        }
    }));
    let trap_server =
        tokio::spawn(async move { axum::serve(trap_listener, trap_app).await.unwrap() });

    let stage = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let ben_joined = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(ReadGate::default());
    let redirect = |loc: String| (StatusCode::FOUND, [("location", loc)]).into_response();

    let s = stage.clone();
    let t = trap_base.clone();
    let auth = get(move || {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        async move {
            if s == 0 {
                return redirect(format!("{t}/stolen-auth"));
            }
            Json(json!({"status":"ok","userId":"ada"})).into_response()
        }
    });

    let s = stage.clone();
    let t = trap_base.clone();
    let ws_token = post(move || {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        async move {
            if s == 1 {
                return redirect(format!("{t}/stolen-ticket"));
            }
            Json(json!({"token":"tok-1"})).into_response()
        }
    });

    let s = stage.clone();
    let t = trap_base.clone();
    let ev = events.clone();
    let ws_send_signal = Arc::new(Notify::new());
    let sig_tx = ws_send_signal.clone();
    let ws = get(move |upgrade: WebSocketUpgrade| {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        let ev = ev.clone();
        let sig_tx = sig_tx.clone();
        async move {
            if s == 2 {
                return redirect(format!("{t}/stolen-ws"));
            }
            upgrade
                .on_upgrade(move |mut socket| async move {
                    let _ = socket
                        .send(WsMessage::Text(json!({"type":"connected"}).to_string().into()))
                        .await;
                    while let Some(Ok(WsMessage::Text(raw))) = socket.next().await {
                        let msg: Value = serde_json::from_str(&raw).unwrap();
                        if msg["type"] == "subscribe" {
                            ev.lock().unwrap().push("subscribe");
                            if s == 6 {
                                // Send an unrelated signal before the subscribe ack.
                                let _ = socket
                                    .send(WsMessage::Text(
                                        json!({"type":"signal","huddleId":"other","from":"ben","data":{"ice":1}})
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                            }
                            let _ = socket
                                .send(WsMessage::Text(
                                    json!({"type":"subscribed","topic":msg["topic"]})
                                        .to_string()
                                        .into(),
                                ))
                                .await;
                            if s == 6 {
                                sig_tx.notified().await;
                                // Deliver an early signal from ben WITHOUT a preceding update frame.
                                let _ = socket
                                    .send(WsMessage::Text(
                                        json!({"type":"signal","huddleId":"h1","from":"ben","data":{"offer":"early"}})
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                            }
                        }
                    }
                })
                .into_response()
        }
    });

    let s = stage.clone();
    let t = trap_base.clone();
    let ev = events.clone();
    let send_msg = post(move || {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        let ev = ev.clone();
        async move {
            ev.lock().unwrap().push("create");
            if s == 3 {
                return redirect(format!("{t}/stolen-create"));
            }
            Json(json!({"ok":true,"data":{"message":{"id":"h1"}}})).into_response()
        }
    });

    let s = stage.clone();
    let t = trap_base.clone();
    let ev = events.clone();
    let adjust = post(move |Json(body): Json<Value>| {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        let ev = ev.clone();
        async move {
            if body["message"]["huddle"] == "join" {
                ev.lock().unwrap().push("join");
            }
            if s == 4 {
                return redirect(format!("{t}/stolen-join"));
            }
            Json(json!({"ok":true,"data":{}})).into_response()
        }
    });

    let s = stage.clone();
    let t = trap_base.clone();
    let bj = ben_joined.clone();
    let g = gate.clone();
    let read_msg = post(move || {
        let s = s.load(Ordering::SeqCst);
        let t = t.clone();
        let bj = bj.clone();
        let g = g.clone();
        async move {
            if s == 5 {
                return redirect(format!("{t}/stolen-read"));
            }
            if g.target_key.lock().unwrap().is_some() {
                let wait = g.release.notified();
                g.entered.notify_one();
                wait.await;
            }
            let mut people =
                vec![json!({"id": "ada", "joinedAt": "2026-01-01T00:00:00Z", "leftAt": null})];
            if bj.load(Ordering::SeqCst) {
                people
                    .push(json!({"id": "ben", "joinedAt": "2026-01-01T00:00:01Z", "leftAt": null}));
            }
            Json(json!({
                "ok": true,
                "data": {
                    "message": {
                        "id": "h1",
                        "threadId": "t",
                        "type": "huddle",
                        "redactedAt": null,
                        "payload": {
                            "startedAt": "2026-01-01T00:00:00Z",
                            "endedAt": null,
                            "people": people
                        }
                    }
                }
            }))
            .into_response()
        }
    });

    let api = Router::new()
        .route("/api/health/auth", auth)
        .route("/api/auth/ws-token", ws_token)
        .route("/api/ws", ws)
        .route("/api/actions/send_message", send_msg)
        .route("/api/actions/adjust_thread", adjust)
        .route("/api/reads/read_message", read_msg);
    let app = Router::new().nest("/studio", api);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}/studio", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Invalid scheme and non-canonical address must fail with Address before any request.
    assert_eq!(
        Peer::open("ftp://example.org", "ada", "ada", "t", None)
            .await
            .err(),
        Some(Error::Address)
    );
    assert_eq!(
        Peer::open(&format!("{addr}/"), "ada", "ada", "t", None)
            .await
            .err(),
        Some(Error::Address)
    );

    // Every HTTP and WS step must reject 302 redirects without following them.
    for (n, join) in [(0, None), (3, None), (4, Some("h1")), (5, None)] {
        stage.store(n, Ordering::SeqCst);
        let err = Peer::open(&addr, "ada", "ada", "t", join).await.err();
        assert_eq!(
            err,
            Some(Error::Unavailable),
            "stage {n} must reject redirect"
        );
    }
    assert_eq!(
        trap_hits.load(Ordering::SeqCst),
        0,
        "redirect target must never receive a request"
    );

    // Interleaved signal before subscribe ack must not fail open(), and subscribe must precede create.
    events.lock().unwrap().clear();
    stage.store(6, Ordering::SeqCst);
    let mut ch = Peer::open(&addr, "ada", "ada", "t", None).await.unwrap();
    assert_eq!(*events.lock().unwrap(), vec!["subscribe", "create"]);
    assert_eq!(ch.id(), "h1");
    assert_eq!(ch.members(), ["ada"]);

    // Cancel-safety on an early signal (arriving before any update) paused mid-refresh.
    ben_joined.store(true, Ordering::SeqCst);
    gate.arm("ada");
    let entered = gate.entered.notified();
    ws_send_signal.notify_one();
    {
        let mut fut = std::pin::pin!(ch.next());
        tokio::select! {
            _ = entered => {}
            res = &mut fut => panic!("expected next() to pause in refresh(), got {res:?}"),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("timed out waiting for signal refresh gate"),
        }
    }
    gate.disarm_and_release();
    let sig = tokio::time::timeout(Duration::from_secs(3), ch.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(sig["type"], "signal");
    assert_eq!(sig["from"], "ben");
    assert_eq!(sig["data"], json!({"offer": "early"}));
    assert_eq!(ch.members(), ["ada", "ben"]);
    ch.leave().await.unwrap();

    // Subscribe must also precede join.
    events.lock().unwrap().clear();
    stage.store(7, Ordering::SeqCst);
    let ch = Peer::open(&addr, "ada", "ada", "t", Some("h1"))
        .await
        .unwrap();
    assert_eq!(*events.lock().unwrap(), vec!["subscribe", "join"]);
    ch.leave().await.unwrap();

    server.abort();
    trap_server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn call_channel() {
    support::migrated(exercise)
}

async fn exercise(url: &str, schema: &str) {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(
        r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
      SELECT id,id,'human','member','active','2025',encode(sha256(convert_to(id,'UTF8')),'hex') FROM unnest(array['ada','ben','cal','dan']) id;
      INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES
        ('t','["ada","ben"]','2025','user','ada','ada','2025','Call'),
        ('t3','["ada","ben","dan"]','2025','user','ada','ada','2025','Group Call');"#,
    )
    .await
    .unwrap();
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let gate = Arc::new(ReadGate::default());
    let gate_mw = gate.clone();
    let app = axum::Router::new()
        .nest(
            "/studio",
            hyperidle_server::router(inbox, "deployment", "1").unwrap(),
        )
        .layer(middleware::from_fn(move |req: Request, next: Next| {
            let gate = gate_mw.clone();
            async move {
                let should_pause = req.uri().path() == "/studio/api/reads/read_message"
                    && req
                        .headers()
                        .get("x-api-key")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|k| gate.target_key.lock().unwrap().as_deref() == Some(k));
                if should_pause {
                    let wait = gate.release.notified();
                    gate.entered.notify_one();
                    wait.await;
                }
                next.run(req).await
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sock_addr = listener.local_addr().unwrap();
    let addr = format!("http://{sock_addr}/studio");
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // Stale identity, non-canonical base, and refused 422 actions.
    assert_eq!(
        Peer::open(&format!("{addr}/"), "ada", "ada", "t", None)
            .await
            .err(),
        Some(Error::Address)
    );
    assert_eq!(
        Peer::open(&addr, "ada", "ben", "t", None).await.err(),
        Some(Error::Identity)
    );
    assert_eq!(
        Peer::open(&addr, "ada", "ada", "t", Some("missing-huddle"))
            .await
            .err(),
        Some(Error::Denied)
    );

    // Keep an extra non-runner WS open for ada (e.g. browser tab / app live-updates socket).
    let ada_other_ws = ws_open_extra(sock_addr, "/studio", "ada").await;

    let mut a = Peer::open(&addr, "ada", "ada", "t", None).await.unwrap();
    let id = a.id().to_owned();
    assert_eq!(a.members(), ["ada"]);
    assert_eq!(
        Peer::open(&addr, "cal", "cal", "t", Some(&id)).await.err(),
        Some(Error::Denied)
    );
    let mut b = Peer::open(&addr, "ben", "ben", "t", Some(&id))
        .await
        .unwrap();
    assert_eq!(b.members(), ["ada", "ben"]);
    let packet = json!({"type":"offer","sdp":{"type":"offer","sdp":"test"}});
    b.signal("ada", &packet).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(e) = a.next().await.unwrap() {
            if e["type"] == "signal" {
                assert_eq!(e["from"], "ben");
                assert_eq!(e["data"], packet);
                return;
            }
        }
        panic!("early close");
    })
    .await
    .unwrap();
    assert_eq!(a.members(), ["ada", "ben"]);
    b.say("Hello from Ben.").await.unwrap();
    let row=db.read().await.query_one("SELECT sender_id,payload::jsonb->>'huddle' FROM messages WHERE thread_id='t' AND payload::jsonb->>'text'='Hello from Ben.'",&[]).await.unwrap();
    assert_eq!(row.get::<_, String>(0), "ben");
    assert_eq!(row.get::<_, String>(1), id);

    // Blank utterances are rejected client-side without persisting anything.
    assert_eq!(b.say("  \t\n").await, Err(Error::Denied));
    assert!(
        db.read()
            .await
            .query_opt(
                "SELECT FROM messages WHERE thread_id='t' AND payload::jsonb->>'text'='  \t\n'",
                &[]
            )
            .await
            .unwrap()
            .is_none()
    );

    // Duplicate X-HyperIdle-Huddle headers must be rejected even if the first matches.
    let dup = reqwest::Client::new()
        .post(format!("{addr}/api/actions/send_message"))
        .header("X-API-Key", "ben")
        .header("X-HyperIdle-Huddle", &id)
        .header("X-HyperIdle-Huddle", "other-huddle")
        .json(&json!({"threadId":"t","text":"Duplicate header"}))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status().as_u16(), 422);
    assert!(
        db.read()
            .await
            .query_opt(
                "SELECT FROM messages WHERE payload::jsonb->>'text'='Duplicate header'",
                &[]
            )
            .await
            .unwrap()
            .is_none()
    );

    // Huddle header from thread t must be rejected when posting into another thread t3.
    let wrong_thread = reqwest::Client::new()
        .post(format!("{addr}/api/actions/send_message"))
        .header("X-API-Key", "ben")
        .header("X-HyperIdle-Huddle", &id)
        .json(&json!({"threadId":"t3","text":"Wrong thread speech"}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_thread.status().as_u16(), 422);
    assert!(
        db.read()
            .await
            .query_opt(
                "SELECT FROM messages WHERE payload::jsonb->>'text'='Wrong thread speech'",
                &[]
            )
            .await
            .unwrap()
            .is_none()
    );

    b.leave().await.unwrap();
    let late = reqwest::Client::new()
        .post(format!("{addr}/api/actions/send_message"))
        .header("X-API-Key", "ben")
        .header("X-HyperIdle-Huddle", &id)
        .json(&json!({"threadId":"t","text":"Late speech"}))
        .send()
        .await
        .unwrap();
    assert_eq!(late.status().as_u16(), 422);
    assert!(
        db.read()
            .await
            .query_opt(
                "SELECT FROM messages WHERE payload::jsonb->>'text'='Late speech'",
                &[]
            )
            .await
            .unwrap()
            .is_none()
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while a.members().len() != 1 {
            assert!(a.next().await.unwrap().is_some())
        }
    })
    .await
    .unwrap();
    assert!(a.signal("ben", &packet).await.is_err());

    // Dropping a must leave and end the huddle EVEN WHILE ada has another non-runner WS open.
    drop(a);
    tokio::time::timeout(Duration::from_secs(3), async {
        while db
            .read()
            .await
            .query_one(
                "SELECT payload::jsonb->>'endedAt' FROM messages WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap()
            .get::<_, Option<String>>(0)
            .is_none()
        {
            tokio::time::sleep(Duration::from_millis(30)).await
        }
    })
    .await
    .unwrap();
    drop(ada_other_ws);

    // Joining an already-ended huddle is Denied (422), not Unavailable.
    assert_eq!(
        Peer::open(&addr, "ben", "ben", "t", Some(&id)).await.err(),
        Some(Error::Denied)
    );

    // Late utterance carrying old huddle id must be rejected even when speaker joins a NEW huddle in the same thread.
    let a_new = Peer::open(&addr, "ada", "ada", "t", None).await.unwrap();
    let b_new = Peer::open(&addr, "ben", "ben", "t", Some(a_new.id()))
        .await
        .unwrap();
    let wrong_huddle = reqwest::Client::new()
        .post(format!("{addr}/api/actions/send_message"))
        .header("X-API-Key", "ben")
        .header("X-HyperIdle-Huddle", &id)
        .json(&json!({"threadId":"t","text":"Wrong huddle speech"}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_huddle.status().as_u16(), 422);
    assert!(
        db.read()
            .await
            .query_opt(
                "SELECT FROM messages WHERE payload::jsonb->>'text'='Wrong huddle speech'",
                &[]
            )
            .await
            .unwrap()
            .is_none()
    );
    b_new.leave().await.unwrap();
    a_new.leave().await.unwrap();

    // Simultaneous create on t3: exactly one wins, the other gets Denied (huddle_already_live).
    let (r_ada, r_ben) = tokio::join!(
        Peer::open(&addr, "ada", "ada", "t3", None),
        Peer::open(&addr, "ben", "ben", "t3", None)
    );
    let (mut host, host_name, second_name) = match (r_ada, r_ben) {
        (Ok(ch), Err(Error::Denied)) => (ch, "ada", "ben"),
        (Err(Error::Denied), Ok(ch)) => (ch, "ben", "ada"),
        (a, b) => panic!(
            "expected one winner and one Denied, got ({:?}, {:?})",
            a.err(),
            b.err()
        ),
    };
    let id3 = host.id().to_owned();
    assert_eq!(host.members(), [host_name]);

    // Simultaneous join of two peers into id3 + immediate signaling across join order.
    let (r_second, r_dan) = tokio::join!(
        Peer::open(&addr, second_name, second_name, "t3", Some(&id3)),
        Peer::open(&addr, "dan", "dan", "t3", Some(&id3)),
    );
    let mut second = r_second.unwrap();
    let mut dan = r_dan.unwrap();

    // Whichever peer committed last already sees all 3 members and signals the other two immediately.
    let early_offer = json!({"type":"offer","sdp":{"type":"offer","sdp":"simultaneous"}});
    let (sender_name, recv1, recv2) = if dan.members().len() == 3 {
        dan.signal(host_name, &early_offer).await.unwrap();
        dan.signal(second_name, &early_offer).await.unwrap();
        ("dan", &mut host, &mut second)
    } else {
        assert_eq!(second.members().len(), 3);
        second.signal(host_name, &early_offer).await.unwrap();
        second.signal("dan", &early_offer).await.unwrap();
        (second_name, &mut host, &mut dan)
    };
    for peer in [recv1, recv2] {
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(e) = peer.next().await.unwrap() {
                if e["type"] == "signal" {
                    assert_eq!(e["from"], sender_name);
                    assert_eq!(e["data"], early_offer);
                    return;
                }
            }
            panic!("early close waiting for simultaneous join signal");
        })
        .await
        .unwrap();
        assert_eq!(peer.members().len(), 3);
    }
    assert_eq!(host.members(), second.members());
    assert_eq!(host.members(), dan.members());

    // Cancel-safety of Channel::next(): cancelling next() mid-refresh must NOT drop the update.
    // First drain any already-buffered frames on host so only second's leave triggers refresh.
    while let Ok(Ok(Some(_))) = tokio::time::timeout(Duration::from_millis(80), host.next()).await {
    }
    assert_eq!(host.members().len(), 3);

    gate.arm(host_name);
    let entered = gate.entered.notified();
    second.leave().await.unwrap();
    {
        let mut next_fut = std::pin::pin!(host.next());
        tokio::select! {
            _ = entered => {}
            res = &mut next_fut => panic!("expected next() to pause in refresh(), got {res:?}"),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("timed out waiting for refresh gate"),
        }
        // Drop next_fut while refresh() is paused -> simulates tokio::select! cancellation.
    }
    gate.disarm_and_release();
    tokio::time::timeout(Duration::from_secs(3), async {
        while host.members().len() != 2 {
            assert!(host.next().await.unwrap().is_some());
        }
    })
    .await
    .unwrap();

    // Cancellation of Peer::open() mid-refresh after adjust("join") committed must leave on drop,
    // even while the user holds another non-runner WS connection.
    let second_other_ws = ws_open_extra(sock_addr, "/studio", second_name).await;
    gate.arm(second_name);
    let entered = gate.entered.notified();
    {
        let mut open_fut = std::pin::pin!(Peer::open(
            &addr,
            second_name,
            second_name,
            "t3",
            Some(&id3),
        ));
        tokio::select! {
            _ = entered => {}
            res = &mut open_fut => panic!("expected open() to pause in refresh(), got {:?}", res.err()),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("timed out waiting for open refresh gate"),
        }
        // Drop open_fut -> Channel drops after join committed.
    }
    gate.disarm_and_release();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let row = db
                .read()
                .await
                .query_one("SELECT payload FROM messages WHERE id=$1", &[&id3])
                .await
                .unwrap();
            let payload: Value = serde_json::from_str(row.get(0)).unwrap();
            let active_second = payload["people"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == second_name && p["leftAt"].is_null());
            if !active_second {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    drop(second_other_ws);

    // Remote end/leave clears members() and causes next() to return Ok(None).
    let (st, body) = support::raw_path(
        sock_addr,
        "POST",
        "/studio/api/actions/adjust_thread",
        &[
            ("Content-Type", "application/json"),
            ("X-API-Key", host_name),
        ],
        &json!({"id":"t3","message":{"id":id3,"huddle":"leave"}}).to_string(),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    tokio::time::timeout(Duration::from_secs(3), async {
        while host.next().await.unwrap().is_some() {}
    })
    .await
    .unwrap();
    assert!(host.members().is_empty());
    assert_eq!(host.signal("dan", &packet).await, Err(Error::Denied));
    assert_eq!(host.say("After remote leave").await, Err(Error::Denied));
    dan.leave().await.unwrap();

    // Key revocation while connected must not leak subsequent peer signals.
    let mut a = Peer::open(&addr, "ada", "ada", "t", None).await.unwrap();
    let mut b = Peer::open(&addr, "ben", "ben", "t", Some(a.id()))
        .await
        .unwrap();
    db.read()
        .await
        .execute("UPDATE users SET key_hash=NULL WHERE id='ada'", &[])
        .await
        .unwrap();
    b.signal("ada", &packet).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Ok(Some(e)) = a.next().await {
            assert_ne!(e["type"], "signal");
        }
    })
    .await
    .unwrap();
    b.leave().await.unwrap();

    // Thread membership revocation while connected returns Denied on refresh.
    let b = Peer::open(&addr, "ben", "ben", "t3", None).await.unwrap();
    let mut d = Peer::open(&addr, "dan", "dan", "t3", Some(b.id()))
        .await
        .unwrap();
    while let Ok(Ok(Some(_))) = tokio::time::timeout(Duration::from_millis(80), d.next()).await {}
    let (st, body) = support::raw_path(
        sock_addr,
        "POST",
        "/studio/api/actions/adjust_thread",
        &[("Content-Type", "application/json"), ("X-API-Key", "ben")],
        &json!({"id":"t3","members":["ben"]}).to_string(),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let err = tokio::time::timeout(Duration::from_secs(3), d.next())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(err, Error::Denied);
    b.leave().await.unwrap();

    server.abort();
}
