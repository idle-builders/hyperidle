//! What the tool server says over HTTP.
use super::*;
use serde_json::{Value, json};

/// Takes a moment, then counts. The tool `no` fails.
#[derive(Clone, Default)]
struct Slow(Arc<AtomicUsize>);

impl Tools for Slow {
    fn list(&self) -> Vec<Value> {
        vec![json!({"name": "wait", "inputSchema": {"type": "object"}})]
    }
    async fn call(&self, name: String, args: Value) -> Result<String, String> {
        if name == "no" {
            return Err(format!("NO {args}"));
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(format!(
            "DONE-{}",
            self.0.fetch_add(1, Ordering::SeqCst) + 1
        ))
    }
}

struct Server {
    bridge: Bridge,
    addr: String,
    path: String,
}

impl Server {
    async fn start(slow: Slow) -> Self {
        let bridge = Bridge::start(slow).await.unwrap();
        let rest = bridge.url.strip_prefix("http://").unwrap();
        let (addr, path) = rest.split_once('/').unwrap();
        let (addr, path) = (addr.to_owned(), format!("/{path}"));
        Self { bridge, addr, path }
    }

    async fn post(&self, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
        let bearer = self.bridge.bearer();
        let headers = [headers, &[("Authorization", bearer.as_str())]].concat();
        let (status, _, body) = http_request(&self.addr, "POST", &self.path, &headers, body)
            .await
            .unwrap();
        (status, serde_json::from_str(&body).unwrap_or_default())
    }

    async fn ask(&self, method: &str, params: Value) -> (u16, Value) {
        let body = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
        self.post(&[], &body.to_string()).await
    }
}

fn result(result: Value) -> (u16, Value) {
    (200, json!({"jsonrpc": "2.0", "id": 2, "result": result}))
}

#[tokio::test]
async fn a_client_initializes_lists_and_calls() {
    let server = Server::start(Slow::default()).await;
    for (asked, given) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("2024-11-05", "2025-11-25"),
    ] {
        let (_, answer) = server
            .ask("initialize", json!({"protocolVersion": asked}))
            .await;
        assert_eq!(answer["result"]["protocolVersion"], given, "{asked}");
        assert_eq!(answer["result"]["capabilities"], json!({"tools": {}}));
    }
    for body in [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
    ] {
        assert_eq!(server.post(&[], body).await, (202, Value::Null), "{body}");
    }
    assert_eq!(server.ask("ping", json!({})).await, result(json!({})));
    let (_, answer) = server.ask("tools/list", json!({})).await;
    assert_eq!(answer["result"]["tools"][0]["name"], "wait");
    for (params, text, failed) in [
        (json!({"name": "wait"}), "DONE-1", false),
        (json!({"name": "no"}), "NO {}", true),
        (
            json!({"name": "no", "arguments": {"a": 1}}),
            "NO {\"a\":1}",
            true,
        ),
    ] {
        assert_eq!(
            server.ask("tools/call", params).await,
            result(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
        );
    }
    server.bridge.stop().await;
}

#[tokio::test]
async fn what_it_cannot_serve_is_refused() {
    let server = Server::start(Slow::default()).await;
    for (method, params, code) in [
        ("tools/call", json!({}), -32602),
        ("tools/call", json!({"name": 5}), -32602),
        (
            "tools/call",
            json!({"name": "wait", "arguments": "x"}),
            -32602,
        ),
        ("server/discover", json!({}), -32601),
        ("resources/list", json!({}), -32601),
    ] {
        let (status, answer) = server.ask(method, params).await;
        assert_eq!(
            (status, &answer["error"]["code"]),
            (200, &json!(code)),
            "{method}"
        );
    }
    for (body, code) in [
        ("{", -32700),
        ("[]", -32600),
        (r#"{"id":1}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, -32600),
    ] {
        let (status, answer) = server.post(&[], body).await;
        assert_eq!(
            (status, &answer["error"]["code"]),
            (400, &json!(code)),
            "{body}"
        );
    }
    // A newer client's first request: an error that does not list versions makes it fall back.
    let newer = [("MCP-Protocol-Version", "2026-07-28")];
    let probe = r#"{"jsonrpc":"2.0","id":7,"method":"server/discover"}"#;
    let (status, answer) = server.post(&newer, probe).await;
    assert_eq!(
        (status, &answer["error"]["code"], &answer["id"]),
        (400, &json!(-32600), &json!(7))
    );

    let bearer = server.bridge.bearer();
    for method in ["GET", "DELETE", "PUT"] {
        let key = [("Authorization", bearer.as_str())];
        let (status, _, _) = http_request(&server.addr, method, &server.path, &key, "")
            .await
            .unwrap();
        assert_eq!(status, 405, "{method}");
    }
    let large = " ".repeat(4 * 1024 * 1024 + 1);
    assert_eq!(server.post(&[], &large).await.0, 413);
    server.bridge.stop().await;
}

#[tokio::test]
async fn only_this_computers_names_are_served() {
    let server = Server::start(Slow::default()).await;
    for (host, origin, expected) in [
        ("localhost", None, 200),
        ("127.0.0.1:9", None, 200),
        ("[::1]:9", Some("http://localhost:9"), 200),
        ("evil.test", None, 403),
        ("127.0.0.1.evil.test", None, 403),
        ("localhost.", None, 403),
        ("::1", None, 403),
        ("localhost:+80", None, 403),
        ("localhost:0", None, 403),
        ("127.0.0.1:+1", None, 403),
        ("localhost", Some("http://evil.test"), 403),
        ("localhost", Some("http://localhost:+80"), 403),
        ("localhost", Some("http://localhost:0"), 403),
        ("localhost", Some("null"), 403),
    ] {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let origin = origin.map_or(String::new(), |o| format!("Origin: {o}\r\n"));
        let mut stream = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: {host}\r\n{origin}Authorization: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            server.path,
            server.bridge.bearer(),
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {expected}")),
            "{host} {origin}: {answer}"
        );
    }

    // Two origins, and a foreign host, which must not learn which path is the right one.
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let send = async |raw: String| {
        let mut stream = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    };
    let dup_origin = send(format!(
        "POST {} HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\nOrigin: https://evil.test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{ping}",
        server.path,
        ping.len()
    ))
    .await;
    assert!(dup_origin.starts_with("HTTP/1.1 403"), "{dup_origin}");

    let evil_get_valid = send(format!(
        "GET {} HTTP/1.1\r\nHost: evil.test\r\nConnection: close\r\n\r\n",
        server.path
    ))
    .await;
    let evil_get_wrong =
        send("GET /api/mcp/wrong HTTP/1.1\r\nHost: evil.test\r\nConnection: close\r\n\r\n".into())
            .await;
    assert!(
        evil_get_valid.starts_with("HTTP/1.1 403"),
        "{evil_get_valid}"
    );
    assert!(
        !evil_get_valid.to_ascii_lowercase().contains("allow:"),
        "{evil_get_valid}"
    );
    assert!(
        evil_get_wrong.starts_with("HTTP/1.1 403"),
        "{evil_get_wrong}"
    );

    server.bridge.stop().await;
}

#[tokio::test]
async fn a_call_outlives_a_client_that_hangs_up_and_does_not_hold_up_a_stop() {
    let slow = Slow::default();
    let server = Server::start(slow.clone()).await;
    let call = || server.ask("tools/call", json!({"name": "wait"}));
    let hung_up = tokio::time::timeout(Duration::from_millis(100), call());
    assert!(hung_up.await.is_err());
    let counter = &slow.0;
    let ran = |count| async move {
        while counter.load(Ordering::SeqCst) < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), ran(1))
        .await
        .unwrap();

    let mut waiting = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"wait"}}"#;
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nAuthorization: {}\r\nContent-Length: {}\r\n\r\n{body}",
        server.path,
        server.addr,
        server.bridge.bearer(),
        body.len()
    );
    waiting.write_all(request.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.bridge.stop().await;
    let mut answer = String::new();
    waiting.read_to_string(&mut answer).await.unwrap();
    // Answered at the stop, not when the call would have ended.
    assert!(answer.starts_with("HTTP/1.1 500"), "{answer}");
    tokio::time::timeout(Duration::from_secs(5), ran(2))
        .await
        .unwrap();
}

#[tokio::test]
async fn dropping_the_bridge_closes_a_partial_post() {
    let server = Server::start(Slow::default()).await;
    // Unauthenticated Expect: 100-continue gets 401 and never 100 Continue.
    let mut unauth = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
    let no_key = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n",
        server.path, server.addr
    );
    unauth.write_all(no_key.as_bytes()).await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(2), unauth.read_to_string(&mut reply))
        .await
        .expect("unauthenticated Expect stayed open")
        .unwrap();
    assert!(reply.starts_with("HTTP/1.1 401"), "{reply}");
    assert!(!reply.contains("100 Continue"), "{reply}");

    let mut stream = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nAuthorization: {}\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n",
        server.path,
        server.addr,
        server.bridge.bearer()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut buf = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
    stream.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"HTTP/1.1 100 Continue\r\n\r\n");
    drop(server.bridge);
    let mut answer = Vec::new();
    tokio::time::timeout(Duration::from_secs(1), stream.read_to_end(&mut answer))
        .await
        .expect("partial body stayed open")
        .unwrap();
}

#[tokio::test]
async fn idle_connections_cannot_use_up_the_runner() {
    let server = Server::start(Slow::default()).await;
    let mut held = Vec::new();
    for _ in 0..64 {
        held.push(tokio::net::TcpStream::connect(&server.addr).await.unwrap());
    }
    let mut extra = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
    let mut buf = [0u8; 16];
    let n = tokio::time::timeout(Duration::from_secs(1), extra.read(&mut buf))
        .await
        .expect("extra connection over cap stayed open")
        .unwrap();
    assert_eq!(n, 0, "extra connection must be closed unanswered");
    // A place that comes free is given again.
    drop(held.pop());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut next = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
            next.write_all(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n")
                .await
                .ok();
            let mut answer = Vec::new();
            next.read_to_end(&mut answer).await.ok();
            if answer.starts_with(b"HTTP/1.1") {
                break;
            }
        }
    })
    .await
    .expect("no place came free");
}
