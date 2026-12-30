//! What a stranger on the open internet cannot make the server do.
use super::*;
use hyperidle_http::websocket::{Message, WebSocket};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const KEY: &str = "human-key";

async fn start(change: impl FnOnce(&mut App)) -> SocketAddr {
    let (db, driver) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
        .await
        .unwrap();
    tokio::spawn(driver);
    db.batch_execute(
        "create temp table presence(copy text,user_id text,runner bool,until timestamptz,primary key(copy,user_id));
 create temp table users(id text, kind text, key_hash text);
         insert into users values ('ada', 'human', encode(sha256('human-key'), 'hex'));",
    )
    .await
    .unwrap();
    let inbox = Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
    let mut app = router(inbox, "deployment", "1").unwrap();
    change(&mut app);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, app));
    addr
}

/// Everything until the server closes. A server that never does fails the test.
async fn rest(stream: &mut TcpStream) -> String {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out))
        .await
        .expect("the connection stayed open");
    String::from_utf8_lossy(&out).into_owned()
}

/// The status and body of one request on a connection of its own.
async fn ask(addr: SocketAddr, request: &str, fields: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let sent = format!("{request} HTTP/1.1\r\n{fields}Connection: close\r\n\r\n");
    stream.write_all(sent.as_bytes()).await.unwrap();
    let answer = rest(&mut stream).await;
    let (head, body) = answer.split_once("\r\n\r\n").expect("no answer");
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

/// The head of the answer to a live connection's opening, and what carries on after it.
async fn open(addr: SocketAddr, fields: &str) -> (String, TcpStream) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let sent = format!(
        "GET /api/ws HTTP/1.1\r\nHost: localhost\r\nX-API-Key: {KEY}\r\n{fields}\
         Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    stream.write_all(sent.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    (String::from_utf8(head).unwrap(), stream)
}

async fn live(addr: SocketAddr) -> WebSocket<TcpStream> {
    let (head, stream) = open(addr, "").await;
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    let mut socket = WebSocket::new(stream, Vec::new(), false);
    assert_eq!(said(&mut socket).await["type"], "connected");
    socket
}

/// The next thing said, pings answered and passed over.
async fn said(socket: &mut WebSocket<TcpStream>) -> Value {
    let next = async {
        loop {
            match socket.receive().await {
                Ok(Message::Text(text)) => return serde_json::from_str(&text).unwrap(),
                Ok(Message::Ping(_)) => {}
                other => return json!({"ended": format!("{other:?}")}),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .expect("nothing was said")
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_persons_own_computer_answers_only_to_its_own_name() {
    let addr = start(|_| {}).await;
    for (host, expected) in [
        ("localhost", 200),
        ("127.0.0.1:3001", 200),
        ("[::1]:3001", 200),
        ("evil.example", 403),
        ("localhost.evil.example", 403),
    ] {
        let (status, _) = ask(addr, "GET /health", &format!("Host: {host}\r\n")).await;
        assert_eq!(status, expected, "{host}");
    }
    // Behind a proxy the server has whatever name the proxy serves.
    let addr = start(|app| app.trust_proxy = true).await;
    let (status, _) = ask(addr, "GET /health", "Host: evil.example\r\n").await;
    assert_eq!(status, 200);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn each_sender_a_proxy_names_has_a_share_of_its_own() {
    let addr = start(|app| app.trust_proxy = true).await;
    // The last address is the one the proxy wrote; what a client wrote before it counts not.
    let mut held = Vec::new();
    for first in 0..PER_ADDRESS {
        let fields = format!("X-Forwarded-For: 10.0.0.{first}, 192.0.2.1\r\n");
        let (head, stream) = open(addr, &fields).await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        held.push(stream);
    }
    for (sender, expected) in [("192.0.2.1", 503), ("192.0.2.2", 200)] {
        let fields = format!("Host: localhost\r\nX-Forwarded-For: {sender}\r\n");
        assert_eq!(ask(addr, "GET /health", &fields).await.0, expected);
    }
    // Non-ASCII bytes before the proxy's comma, or a trailing empty header, must not bypass the cap.
    for raw_xff in [
        &b"X-Forwarded-For: \x80, 192.0.2.1\r\n"[..],
        b"X-Forwarded-For: 192.0.2.1\r\nX-Forwarded-For: \r\n",
    ] {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut req = b"GET /health HTTP/1.1\r\nHost: localhost\r\n".to_vec();
        req.extend_from_slice(raw_xff);
        req.extend_from_slice(b"Connection: close\r\n\r\n");
        stream.write_all(&req).await.unwrap();
        let answer = rest(&mut stream).await;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    }
    drop(held);

    // IPv6 spellings and addresses within one /64 share a forwarded bucket; missing XFF is also capped.
    let mut v6 = Vec::new();
    for _ in 0..PER_ADDRESS {
        let (head, stream) = open(addr, "X-Forwarded-For: 2001:db8:1:2::1\r\n").await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        v6.push(stream);
    }
    for sender in ["2001:0DB8:0001:0002::1", "2001:db8:1:2::9"] {
        let fields = format!("Host: localhost\r\nX-Forwarded-For: {sender}\r\n");
        assert_eq!(ask(addr, "GET /health", &fields).await.0, 503, "{sender}");
    }
    drop(v6);

    let mut missing = Vec::new();
    for _ in 0..PER_ADDRESS {
        let (head, stream) = open(addr, "").await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        missing.push(stream);
    }
    assert_eq!(ask(addr, "GET /health", "Host: localhost\r\n").await.0, 503);
    drop(missing);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn one_address_does_not_get_all_the_places_of_a_small_server() {
    let addr = start(|app| app.connections = 8).await;
    // With 8 connections total, one address gets at most 2 (8/4), leaving room for others.
    let mut held = Vec::new();
    for _ in 0..2 {
        let (head, stream) = open(addr, "").await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        held.push(stream);
    }
    let mut extra = TcpStream::connect(addr).await.unwrap();
    let _ = extra
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await;
    assert_eq!(rest(&mut extra).await, "");
    drop(held);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_quiet_connection_and_a_body_past_any_real_size_are_not_waited_for() {
    let addr = start(|_| {}).await;
    let mut silent = TcpStream::connect(addr).await.unwrap();
    assert_eq!(rest(&mut silent).await, "");

    // Only the head is sent: the answer comes without a byte of the body.
    let fields = format!(
        "Host: localhost\r\nX-API-Key: {KEY}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n",
        MAX_BODY + 1
    );
    let (status, _) = ask(addr, "POST /api/actions/open_user", &fields).await;
    assert_eq!(status, 500);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_live_connection_follows_only_so_many_and_takes_only_so_much() {
    let addr = start(|_| {}).await;
    let mut socket = live(addr).await;
    // A topic anyone may follow, were it not so long.
    let long = format!("task:{}", "x".repeat(508));
    // Two topics under test.
    for (topic, answer) in [
        ("user:ada", "subscribed"),
        (long.as_str(), "forbidden"),
        ("tasks", "subscribed"),
        ("users", "forbidden"),
        ("user:ada", "subscribed"),
    ] {
        let command = json!({"type":"subscribe","topic":topic}).to_string();
        socket.send(Message::Text(command)).await.unwrap();
        assert_eq!(said(&mut socket).await["type"], answer, "{topic}");
    }
    // Refused from its head, which may reset the connection while the rest is on its way.
    let _ = socket.send(Message::Text("x".repeat((1 << 20) + 1))).await;
    assert!(said(&mut socket).await["ended"].is_string());
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_live_connection_that_stops_answering_pings_is_ended() {
    let addr = start(|_| {}).await;
    // Answering keeps it past the silence allowed.
    let mut answering = live(addr).await;
    let still_open = tokio::time::timeout(Duration::from_millis(1500), said(&mut answering)).await;
    assert!(still_open.is_err(), "{still_open:?}");

    let (_, mut deaf) = open(addr, "").await;
    rest(&mut deaf).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_sender_waits_behind_their_own_key_lookups_only() {
    let mut lanes = None;
    let addr = start(|app| {
        app.trust_proxy = true;
        lanes = Some(app.lanes.clone());
    })
    .await;
    let lanes = lanes.unwrap();
    let busy = lanes.of(Some([192, 0, 2, 1].into()));
    // Addresses share lanes at random: one that got another lane.
    let other = (2..=255)
        .find(|&last| !std::ptr::eq(busy, lanes.of(Some([192, 0, 2, last].into()))))
        .unwrap();
    let held = busy.acquire_many(Lanes::EACH as u32).await.unwrap();
    let asked = async |last: u8| {
        let fields =
            format!("Host: localhost\r\nX-API-Key: made-up\r\nX-Forwarded-For: 192.0.2.{last}\r\n");
        ask(addr, "GET /api/health/auth", &fields).await.0
    };
    assert_eq!(asked(other).await, 401);
    let mut waiting = std::pin::pin!(asked(1));
    let early = tokio::time::timeout(Duration::from_millis(300), &mut waiting).await;
    assert!(early.is_err(), "{early:?}");
    drop(held);
    assert_eq!(waiting.await, 401);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_proxy_supplied_key_does_not_admit_a_foreign_page() {
    let addr = start(|app| app.trust_proxy = true).await;
    let (head, _) = open(addr, "Origin: https://elsewhere.example\r\n").await;
    assert!(head.starts_with("HTTP/1.1 403"), "{head}");

    // HTTP/1.0 without Host must not match Origin: http:// against an empty host.
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/ws HTTP/1.0\r\nX-API-Key: {KEY}\r\nOrigin: http://\r\n\
         Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let answer = rest(&mut stream).await;
    assert!(answer.starts_with("HTTP/1.0 403"), "{answer}");
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn doubled_key_hash_in_local_mode_identifies_neither_user() {
    let (db, driver) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
        .await
        .unwrap();
    tokio::spawn(driver);
    db.batch_execute(
        "create temp table users(id text, kind text, key_hash text);
         insert into users values
           ('ada', 'human', encode(sha256('dup-key'), 'hex')),
           ('ben', 'human', encode(sha256('dup-key'), 'hex'));",
    )
    .await
    .unwrap();
    let app = router(
        Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
        "deployment",
        "1",
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, app));
    let (status, _) = ask(
        addr,
        "GET /api/health/auth",
        "Host: localhost\r\nX-API-Key: dup-key\r\n",
    )
    .await;
    assert_eq!(status, 401);
}
