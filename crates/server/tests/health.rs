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
    std::sync::Arc<tokio_postgres::Client>,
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
    (std::sync::Arc::new(db), driver)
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
        let err = hyperidle_server::router(db.clone(), invalid, "1.2.3").unwrap_err();
        assert_eq!(err, "missing deployment key");
    }

    let (addr, server) = spawn_server(
        hyperidle_server::router(db.clone(), "deployment-secret-key", "1.2.3").unwrap(),
    )
    .await;

    // Public /api/health works unauthenticated.
    let (status, info) = get_json(addr, "/api/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["version"], "1.2.3");
    assert_iso_utc_ms(&info["timestamp"]);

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
    db.execute(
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
    db.execute(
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
    db.execute(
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
    db.execute("update users set key_hash = null where id = 'sol'", &[])
        .await
        .unwrap();
    let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", "ai-key")]).await;
    assert_eq!(status, 401);
    assert_eq!(error, unauthorized_body);

    // Key revocation by deleting the user row.
    db.execute("delete from users where id = 'ada'", &[])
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

    // Corrupted user row with NULL id returns 503 instead of panicking/dropping the socket.
    db.execute(
        "insert into users values (null, 'human', encode(sha256('null-id-key'), 'hex'))",
        &[],
    )
    .await
    .unwrap();
    let (status, error) = get_json(addr, "/api/health/auth", &[("X-API-Key", "null-id-key")]).await;
    assert_eq!(status, 503);
    assert_eq!(error, json!({"error":"Workspace unavailable"}));

    // DB loss: /api/health stays 200, missing key stays 401, any supplied key returns 503 without leaking secrets.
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
        assert_eq!(status, 503);
        assert_eq!(error, json!({"error":"Workspace unavailable"}));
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
    let (addr, server) =
        spawn_server(hyperidle_server::router(db, "deployment-secret-key", "  ").unwrap()).await;

    let (status, info) = get_json(addr, "/api/health", &[]).await;
    assert_eq!(status, 200);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["version"], "0.0.0");
    assert_iso_utc_ms(&info["timestamp"]);

    server.abort();
    driver.abort();
}
