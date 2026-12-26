use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String, String) {
    let mut client = TcpStream::connect(addr).await.unwrap();
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    client.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head.to_owned(), body.to_owned())
}

async fn get_json(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> (u16, Value) {
    let (status, head, body) = send(addr, "GET", path, headers).await;
    assert!(
        head.to_ascii_lowercase()
            .contains("content-type: application/json"),
        "expected JSON response for {path}, got headers:\n{head}\nbody:\n{body}"
    );
    (
        status,
        serde_json::from_str(&body)
            .unwrap_or_else(|err| panic!("invalid JSON for {path} ({status}): {err}: {body:?}")),
    )
}

fn assert_iso_utc_ms(value: &Value) {
    let ts = value.as_str().expect("timestamp string");
    assert_eq!(ts.len(), 24, "unexpected timestamp length: {ts}");
    assert!(ts.ends_with('Z'), "timestamp must be UTC Z: {ts}");
    let bytes = ts.as_bytes();
    assert_eq!(bytes[4], b'-');
    assert_eq!(bytes[7], b'-');
    assert_eq!(bytes[10], b'T');
    assert_eq!(bytes[13], b':');
    assert_eq!(bytes[16], b':');
    assert_eq!(bytes[19], b'.');
}

async fn connect_temp_users() -> (
    std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    tokio::task::JoinHandle<Result<(), tokio_postgres::Error>>,
) {
    let (db, connection) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    let driver = tokio::spawn(connection);
    db.batch_execute(
        "create temp table users(id text, kind text, key_hash text);
         insert into users values
           ('ada', 'human', encode(sha256('human-key'), 'hex')),
           ('sol', 'ai', encode(sha256('ai-key'), 'hex'));",
    )
    .await
    .unwrap();
    (std::sync::Arc::new(tokio::sync::RwLock::new(db)), driver)
}

async fn spawn_server(app: axum::Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, server)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn native_health_over_tcp() {
    let (db, driver) = connect_temp_users().await;

    // Deployment key must be present and non-whitespace.
    for invalid in ["", "   ", "\t\n"] {
        let err =
            hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), invalid, "1.2.3")
                .unwrap_err();
        assert_eq!(err, "missing deployment key");
    }

    let (addr, server) = spawn_server(
        hyperidle_server::router(
            hyperidle_server::Inbox::new(db.clone()),
            "deployment-secret-key",
            "1.2.3",
        )
        .unwrap(),
    )
    .await;

    // Public /api/health works unauthenticated.
    let (status, info) = get_json(addr, "/api/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["version"], "1.2.3");
    assert_iso_utc_ms(&info["timestamp"]);

    // Backward-compat /health outside /api works unauthenticated with version 0.0.0;
    // HEAD succeeds with empty body, wrong method and unknown root paths return plain-text 404.
    let (status, info) = get_json(addr, "/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["version"], "0.0.0");
    assert_iso_utc_ms(&info["timestamp"]);
    for path in ["/health", "/api/health"] {
        let (status, head, body) = send(addr, "HEAD", path, &[]).await;
        assert_eq!(status, 200, "{path}");
        assert!(head.to_ascii_lowercase().contains("application/json"));
        assert!(body.is_empty(), "{path}: {body:?}");
    }
    for (method, path) in [
        ("POST", "/health"),
        ("GET", "/nope"),
        ("POST", "/nope"),
        ("OPTIONS", "/nope"),
    ] {
        let (status, head, body) = send(addr, method, path, &[]).await;
        assert_eq!(status, 404, "{method} {path}");
        assert!(head.to_ascii_lowercase().contains("text/plain"), "{head}");
        assert!(!head.to_ascii_lowercase().contains("\r\nallow:"), "{head}");
        assert_eq!(body, "404 Not Found", "{method} {path}");
    }
    let (status, head, body) = send(addr, "HEAD", "/nope", &[]).await;
    assert_eq!(status, 404);
    assert!(head.to_ascii_lowercase().contains("text/plain"));
    assert!(body.is_empty());

    // Wrong method on /api/health requires auth first (401), then returns JSON 404 without Allow.
    let (status, head, body) = send(addr, "POST", "/api/health", &[]).await;
    assert_eq!(status, 401);
    assert!(!head.to_ascii_lowercase().contains("\r\nallow:"), "{head}");
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"})
    );
    for (method, path) in [
        ("POST", "/api/health"),
        ("PUT", "/api/health"),
        ("GET", "/api/actions/open_user"),
    ] {
        let (status, head, body) = send(
            addr,
            method,
            path,
            &[("X-API-Key", "deployment-secret-key")],
        )
        .await;
        assert_eq!(status, 404, "{method} {path}");
        assert!(!head.to_ascii_lowercase().contains("\r\nallow:"), "{head}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            json!({"error":"Not found","code":"NOT_FOUND"})
        );
    }

    // Unauthenticated POST with an unsent large Content-Length is rejected with 401 immediately
    // without reading the body.
    {
        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                b"POST /api/actions/send_message HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 10000000\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        let mut response = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_to_string(&mut response),
        )
        .await
        .expect("unauthenticated POST must reject without waiting for body")
        .unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert_eq!(status, 401);
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"})
        );
    }

    let unauthorized_body = json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"});

    // Missing, empty, wrong, different-length, bearer-only, and duplicate keys are rejected.
    let bad_requests: Vec<Vec<(&str, &str)>> = vec![
        vec![],
        vec![("X-API-Key", "")],
        vec![("X-API-Key", "   ")],
        vec![("X-API-Key", "wrong-secret-key")],
        vec![("X-API-Key", "x")],
        vec![("X-API-Key", "deployment-secret-key-with-extra-suffix")],
        vec![("Authorization", "Bearer human-key")],
        vec![("X-API-Key", "wrong"), ("X-API-Key", "human-key")],
        vec![("X-API-Key", "human-key"), ("X-API-Key", "human-key")],
    ];
    for headers in bad_requests {
        let (status, error) = get_json(addr, "/api/health/auth", &headers).await;
        assert_eq!(status, 401, "expected 401 for headers {headers:?}");
        assert_eq!(error, unauthorized_body);
        let serialized = error.to_string();
        assert!(!serialized.contains("wrong-secret-key"));
        assert!(!serialized.contains("deployment-secret-key"));
        assert!(!serialized.contains("human-key"));
    }

    // Valid person, AI, and unbound deployment keys resolve to the expected userId.
    for (header_name, key, expected_id) in [
        ("X-API-Key", "human-key", "ada"),
        ("x-api-key", "human-key", "ada"),
        ("X-API-Key", "ai-key", "sol"),
        ("X-API-Key", "deployment-secret-key", ""),
    ] {
        let (status, info) = get_json(addr, "/api/health/auth", &[(header_name, key)]).await;
        assert_eq!(status, 200);
        assert_eq!(info["status"], "ok");
        assert_eq!(info["userId"], expected_id);
        assert_iso_utc_ms(&info["timestamp"]);
    }

    // x-hyperidle-actor-id override header is ignored for both user keys and deployment key.
    for (key, expected_id) in [("human-key", "ada"), ("deployment-secret-key", "")] {
        let (status, info) = get_json(
            addr,
            "/api/health/auth",
            &[("X-API-Key", key), ("x-hyperidle-actor-id", "sol")],
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(info["userId"], expected_id);
    }

    // Laptop mode: when a user row holds the deployment key hash, that user is resolved instead of "".
    db.read().await.execute(
        "insert into users values ('laptop-owner', 'human', encode(sha256('deployment-secret-key'), 'hex'))",
        &[],
    )
    .await
    .unwrap();
    let (status, info) = get_json(
        addr,
        "/api/health/auth",
        &[("X-API-Key", "deployment-secret-key")],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(info["userId"], "laptop-owner");

    // Revoking that user's key via key_hash = NULL restores deployment key fallback to "".
    db.read()
        .await
        .execute(
            "update users set key_hash = null where id = 'laptop-owner'",
            &[],
        )
        .await
        .unwrap();
    let (status, info) = get_json(
        addr,
        "/api/health/auth",
        &[("X-API-Key", "deployment-secret-key")],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(info["userId"], "");

    // Key rotation: old key returns 401, new key resolves to the same user.
    db.read().await.execute(
        "update users set key_hash = encode(sha256('human-key-rotated'), 'hex') where id = 'ada'",
        &[],
    )
    .await
    .unwrap();
    let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", "human-key")]).await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);
    let (status, info) = get_json(
        addr,
        "/api/health/auth",
        &[("X-API-Key", "human-key-rotated")],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(info["userId"], "ada");

    // Key revocation by clearing key_hash = NULL on AI user.
    db.read()
        .await
        .execute("update users set key_hash = null where id = 'sol'", &[])
        .await
        .unwrap();
    let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", "ai-key")]).await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);

    // Key revocation by deleting the user row.
    db.read()
        .await
        .execute("delete from users where id = 'ada'", &[])
        .await
        .unwrap();
    let (status, error) = get_json(
        addr,
        "/api/health/auth",
        &[("X-API-Key", "human-key-rotated")],
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);

    // Auth middleware protects all /api/* paths and unknown authenticated /api/* returns JSON 404.
    let (status, error) = get_json(addr, "/api/nonexistent", &[]).await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);

    let (status, error) = get_json(
        addr,
        "/api/nonexistent",
        &[("X-API-Key", "deployment-secret-key")],
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(error, json!({"error":"Not found","code":"NOT_FOUND"}));

    let (status, _, body) = send(addr, "POST", "/api/health/auth", &[]).await;
    assert_eq!(status, 401);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        unauthorized_body
    );

    // Corrupted user row with NULL id returns 500 instead of panicking/dropping the socket.
    db.read()
        .await
        .execute(
            "insert into users values (null, 'human', encode(sha256('null-id-key'), 'hex'))",
            &[],
        )
        .await
        .unwrap();
    let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", "null-id-key")]).await;
    assert_eq!(status, 500);
    assert_eq!(
        error,
        json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
    );

    // DB loss: /api/health stays 200, missing key stays 401, any supplied key returns 500 without leaking secrets.
    driver.abort();
    let _ = driver.await;

    let (status, info) = get_json(addr, "/api/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");

    let (status, error) = get_json(addr, "/api/health/auth", &[]).await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);

    for key in [
        "deployment-secret-key",
        "human-key-rotated",
        "wrong-secret-key",
    ] {
        let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", key)]).await;
        assert_eq!(status, 500);
        assert_eq!(
            error,
            json!({"error":"Internal server error","code":"INTERNAL_ERROR"})
        );
        let serialized = error.to_string();
        assert!(!serialized.contains(key));
        assert!(!serialized.contains("deployment-secret-key"));
    }

    server.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn health_defaults_empty_version_to_zero() {
    let (db, driver) = connect_temp_users().await;
    let (addr, server) = spawn_server(
        hyperidle_server::router(
            hyperidle_server::Inbox::new(db),
            "deployment-secret-key",
            "  ",
        )
        .unwrap(),
    )
    .await;

    let (status, info) = get_json(addr, "/api/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["version"], "0.0.0");
    assert_iso_utc_ms(&info["timestamp"]);

    server.abort();
    driver.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn committed_inbox_changes_reach_only_the_current_owner() {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio_tungstenite::{connect_async, tungstenite::Message};
    let (db, connection) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    let driver = tokio::spawn(connection);
    db.batch_execute("create temp table users(id text, key_hash text);
 insert into users values ('ada',encode(sha256('ada-key'),'hex')),('ben',encode(sha256('ben-key'),'hex'));
 create temp table inbox(id text, user_id text, read_at text check(id!='fail' or read_at is null), seen_at text);
 insert into inbox(id,user_id) values ('mine','ada'),('mine-2','ada'),('theirs','ben'),('fail','ada')").await.unwrap();
    db.batch_execute(r#"alter table users add column owner_user_id text;
 insert into users values('bot',null,'ada');
 create temp table documents(id text,parent_kind text,scope_kind text,scope_id text,slot text);
 insert into documents values('doc',null,'user','ada','ordinary'),('other',null,'user','ben','ordinary'),('bot-doc',null,'user','bot','ordinary'),('art','task','user','ben','ordinary'),('skill',null,'user','ben','skill');
 create temp table threads(id text,host_kind text,host_id text,participants text,deleted_at text);
 insert into threads values ('owned','document','doc','[]',null),('hidden','document','other','["ada"]',null),('bot-thr','document','bot-doc','[]',null),('dangling','document','missing','[]',null),('team','team','t','[]',null),('bad-team','team','t','not-json',null),('private','user','ben','["ada"]',null),('removed','user','ben','["ada"]','2025');"#).await.unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox.clone(), "deploy", "1.0").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serve = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let token_for = |key: &'static str| async move {
        let (status, _, body) =
            send(addr, "POST", "/api/auth/ws-token", &[("X-API-Key", key)]).await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["expiresAt"].is_u64());
        v["token"].as_str().unwrap().to_owned()
    };
    let url = |t: &str| format!("ws://{addr}/api/ws?token={t}");
    macro_rules! receive {
        ($s:expr) => {{
            let frame = tokio::time::timeout(std::time::Duration::from_secs(3), $s.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str::<Value>(frame.to_text().unwrap()).unwrap()
        }};
    }
    macro_rules! send_msg {
        ($s:expr, $kind:expr, $topic:expr) => {
            $s.send(Message::text(
                json!({"type":$kind,"topic":$topic}).to_string(),
            ))
            .await
            .unwrap()
        };
    }
    macro_rules! expect_closed {
        ($s:expr) => {{
            let frame = tokio::time::timeout(std::time::Duration::from_secs(3), $s.next())
                .await
                .unwrap();
            assert!(matches!(frame, None | Some(Ok(Message::Close(_)))));
        }};
    }
    let (status, err) = get_json(addr, "/api/ws", &[]).await;
    assert_eq!((status, err["code"].as_str()), (401, Some("UNAUTHORIZED")));
    assert_eq!(send(addr, "POST", "/api/auth/ws-token", &[]).await.0, 401);
    assert!(connect_async(url("ada-key")).await.is_err());
    let dup = token_for("ada-key").await;
    // A repeated `token` counts once: the first one.
    let (mut first, _) = connect_async(format!("ws://{addr}/api/ws?token={dup}&token=other"))
        .await
        .unwrap();
    assert_eq!(receive!(first), json!({"type":"connected"}));
    // Closing is answered, so the page sees a clean close.
    first.close(None).await.unwrap();
    assert!(matches!(first.next().await, Some(Ok(Message::Close(_)))));
    let (mut deploy_sock, _) = connect_async(url(&token_for("deploy").await))
        .await
        .unwrap();
    assert_eq!(receive!(deploy_sock), json!({"type":"connected"}));
    macro_rules! cmd {
        ($s:expr, $kind:expr, $topic:expr, $want:expr) => {{
            send_msg!($s, $kind, $topic);
            assert_eq!(receive!($s)["type"], $want, "topic={}", $topic);
        }};
    }
    for topic in ["user:", "users", "thread:team"] {
        cmd!(deploy_sock, "subscribe", topic, "forbidden");
    }
    deploy_sock.close(None).await.unwrap();

    let ticket = token_for("ada-key").await;
    let (mut socket, _) = connect_async(url(&ticket)).await.unwrap();
    assert!(connect_async(url(&ticket)).await.is_err());
    let (mut ben_sock, _) = connect_async(url(&token_for("ben-key").await))
        .await
        .unwrap();
    assert_eq!(receive!(socket), json!({"type":"connected"}));
    assert_eq!(receive!(ben_sock), json!({"type":"connected"}));
    cmd!(ben_sock, "subscribe", "user:ben", "subscribed");
    cmd!(ben_sock, "subscribe", "document:bot-doc", "forbidden");
    cmd!(ben_sock, "subscribe", "document:other", "subscribed");
    for topic in "users tasks sessions:running documents conversations task:work document:doc document:bot-doc document:art document:skill thread:owned thread:bot-thr thread:team thread:private user:ada".split_whitespace() {
        cmd!(socket, "subscribe", topic, "subscribed");
    }
    for topic in "user:ben evil:1 thread: document: task: document:other document:missing thread:hidden thread:dangling thread:bad-team thread:removed thread:1".split_whitespace() {
        cmd!(socket, "subscribe", topic, "forbidden");
    }
    for topic in "thread:owned document:doc sessions:running task:work".split_whitespace() {
        inbox.changed(topic.to_owned());
        assert_eq!(receive!(socket), json!({"type":"update","topic":topic}));
    }
    inbox.changed("document:other".to_owned());
    inbox.changed("users".to_owned());
    assert_eq!(receive!(ben_sock)["topic"], "document:other");
    assert_eq!(receive!(socket), json!({"type":"update","topic":"users"}));
    db.read().await.batch_execute("update documents set scope_id='ben' where id='doc'; update threads set participants='[]' where id='private'; update users set owner_user_id=null where id='bot'").await.unwrap();
    cmd!(socket, "subscribe", "document:bot-doc", "forbidden");
    db.read()
        .await
        .batch_execute("update users set owner_user_id='ada' where id='bot'")
        .await
        .unwrap();
    "thread:owned document:doc document:bot-doc thread:private thread:hidden tasks"
        .split_whitespace()
        .for_each(|t| inbox.changed(t.to_owned()));
    for topic in ["thread:owned", "document:doc", "thread:private"] {
        assert_eq!(receive!(socket), json!({"type":"update","topic":topic}));
    }
    assert_eq!(receive!(socket), json!({"type":"update","topic":"tasks"}));
    db.read()
        .await
        .batch_execute("update documents set scope_id='ada' where id='doc'")
        .await
        .unwrap();
    inbox.changed("document:doc".to_owned());
    cmd!(socket, "unsubscribe", "tasks", "unsubscribed");
    for _ in 0..16 {
        send_msg!(socket, "subscribe", "document:art");
        inbox.changed("tasks".to_owned());
        send_msg!(socket, "subscribe", "tasks");
        assert_eq!(receive!(socket)["type"], "subscribed");
        assert_eq!(receive!(socket)["topic"], "tasks");
        inbox.changed("users".to_owned());
        assert_eq!(receive!(socket), json!({"type":"update","topic":"users"}));
        cmd!(socket, "unsubscribe", "tasks", "unsubscribed");
    }
    assert!(inbox.mark_read("ada", &["mine", "fail"]).await.is_err());
    assert_eq!(inbox.mark_read("ada", &["theirs"]).await.unwrap(), 0);
    let read = || async {
        db.read()
            .await
            .query_one("select count(*) from inbox where read_at=seen_at", &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
    };
    assert_eq!(read().await, 0);
    send_msg!(socket, "subscribe", "user:ada");
    assert_eq!(receive!(socket)["type"], "subscribed");
    assert_eq!(
        inbox
            .mark_read("ada", &["mine", "mine-2", "theirs"])
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        receive!(socket),
        json!({"type":"update","topic":"user:ada"})
    );
    assert_eq!(read().await, 2);
    send_msg!(socket, "unsubscribe", "user:ada");
    assert_eq!(receive!(socket)["type"], "unsubscribed");
    assert_eq!(inbox.mark_read("ada", &["mine"]).await.unwrap(), 1);
    send_msg!(socket, "subscribe", "user:ada");
    assert_eq!(receive!(socket)["type"], "subscribed");
    assert_eq!(inbox.mark_read("ben", &["theirs"]).await.unwrap(), 1);
    assert_eq!(
        receive!(ben_sock),
        json!({"type":"update","topic":"user:ben"})
    );
    assert_eq!(read().await, 3);
    let stale_ticket = token_for("ada-key").await;
    db.read()
        .await
        .execute(
            "update users set key_hash=encode(sha256('ada-key-2'),'hex') where id='ada'",
            &[],
        )
        .await
        .unwrap();
    assert!(connect_async(url(&stale_ticket)).await.is_err());
    send_msg!(socket, "subscribe", "user:ada");
    expect_closed!(socket);
    let (next, _) = connect_async(url(&token_for("ada-key-2").await))
        .await
        .unwrap();
    socket = next;
    assert_eq!(receive!(socket), json!({"type":"connected"}));
    assert_eq!(read().await, 3);
    send_msg!(socket, "subscribe", "user:ada");
    assert_eq!(receive!(socket)["type"], "subscribed");
    db.read()
        .await
        .execute("update users set key_hash=null where id='ada'", &[])
        .await
        .unwrap();
    inbox.mark_read("ada", &["mine"]).await.unwrap();
    expect_closed!(socket);
    cmd!(ben_sock, "unsubscribe", "user:ben", "unsubscribed");
    db.read()
        .await
        .batch_execute("update documents set scope_id='ada' where id='other'")
        .await
        .unwrap();
    cmd!(ben_sock, "subscribe", "document:other", "forbidden");
    (0..130).for_each(|_| inbox.changed("tasks".to_owned()));
    cmd!(ben_sock, "subscribe", "users", "subscribed");
    (0..130).for_each(|_| inbox.changed("users".to_owned()));
    expect_closed!(ben_sock);
    let (mut ben_sock, _) = connect_async(url(&token_for("ben-key").await))
        .await
        .unwrap();
    assert_eq!(receive!(ben_sock), json!({"type":"connected"}));
    cmd!(ben_sock, "subscribe", "users", "subscribed");
    inbox.changed("users".to_owned());
    assert_eq!(receive!(ben_sock), json!({"type":"update","topic":"users"}));
    ben_sock.close(None).await.unwrap();
    let ben_ticket = token_for("ben-key").await;
    driver.abort();
    let _ = driver.await;
    let (status, err) = get_json(addr, &format!("/api/ws?token={ben_ticket}"), &[]).await;
    assert_eq!(
        (status, err["error"].as_str()),
        (500, Some("Internal server error"))
    );
    serve.abort();
}
