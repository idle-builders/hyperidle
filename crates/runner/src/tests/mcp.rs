//! What the tool server says over HTTP, with known values.
use super::*;
use serde_json::{Value, json};

const BOTH: (&str, &str) = ("Accept", "application/json, text/event-stream");
const JSON: (&str, &str) = ("Content-Type", "application/json");

/// Takes a moment, then counts.
#[derive(Clone, Default)]
struct Slow(Arc<AtomicUsize>);

impl Tools for Slow {
    fn list(&self) -> Vec<Value> {
        vec![json!({"name": "wait", "inputSchema": {"type": "object"}})]
    }
    async fn call(&self, _: String, _: Value) -> Result<String, String> {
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

    /// The status, the head and every JSON message of the answer.
    async fn send(
        &self,
        method: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, Vec<Value>) {
        let (status, head, body) = http_request(&self.addr, method, &self.path, headers, body)
            .await
            .unwrap();
        let messages = body
            .lines()
            .filter_map(|l| serde_json::from_str(l.strip_prefix("data: ").unwrap_or(l)).ok())
            .filter(Value::is_object)
            .collect();
        (status, head, messages)
    }

    async fn post(&self, extra: &[(&str, &str)], body: &Value) -> (u16, String, Vec<Value>) {
        let headers = [&[BOTH, JSON], extra].concat();
        self.send("POST", &headers, &body.to_string()).await
    }

    async fn session(&self) -> String {
        let (status, head, _) = self.post(&[], &initialize("2025-06-18")).await;
        assert_eq!(status, 200);
        let session = header_value(&head, "mcp-session-id").unwrap();
        let (status, _, _) = self
            .post(
                &[("mcp-session-id", &session)],
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            )
            .await;
        assert_eq!(status, 202);
        session
    }
}

fn initialize(version: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": version, "capabilities": {},
        "clientInfo": {"name": "t", "version": "1"},
    }})
}

fn request(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params})
}

/// A request as a 2026-07-28 client sends it.
fn alone(method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    request(method, params)
}

fn code(messages: &[Value]) -> i64 {
    messages[0]["error"]["code"].as_i64().unwrap()
}

#[tokio::test]
async fn a_session_client_negotiates_lists_and_calls() {
    let server = Server::start(Slow::default()).await;
    for (asked, given) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("1999-01-01", "2025-11-25"),
    ] {
        let (status, head, answer) = server.post(&[], &initialize(asked)).await;
        assert_eq!(status, 200, "{asked}");
        assert_eq!(
            header_value(&head, "content-type").as_deref(),
            Some("text/event-stream")
        );
        assert!(header_value(&head, "mcp-session-id").is_some());
        assert_eq!(answer[0]["result"]["protocolVersion"], given, "{asked}");
        assert_eq!(answer[0]["result"]["capabilities"], json!({"tools": {}}));
    }
    let session = server.session().await;
    assert_ne!(session, server.session().await);
    let session = [("mcp-session-id", session.as_str())];

    let (_, _, answer) = server.post(&session, &request("ping", json!({}))).await;
    assert_eq!(answer[0], json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
    let (_, _, answer) = server
        .post(&session, &request("tools/list", json!({})))
        .await;
    assert_eq!(answer[0]["result"]["tools"][0]["name"], "wait");
    assert!(answer[0]["result"].get("resultType").is_none());
    let (_, _, answer) = server
        .post(&session, &request("tools/call", json!({"name": "wait"})))
        .await;
    assert_eq!(
        answer[0]["result"],
        json!({"content": [{"type": "text", "text": "DONE-1"}], "isError": false})
    );
    for (params, detail) in [
        (json!({}), "missing field `name`"),
        (
            json!({"name": 5}),
            "invalid type: number, expected a string",
        ),
        (
            json!({"name": "wait", "arguments": "x"}),
            "invalid type: string \"x\", expected a map",
        ),
        (
            json!({"name": "wait", "arguments": null}),
            "null value not allowed for field `arguments`",
        ),
    ] {
        let (status, _, answer) = server
            .post(&session, &request("tools/call", params.clone()))
            .await;
        assert_eq!((status, code(&answer)), (200, -32602), "{params}");
        assert_eq!(answer[0]["error"]["data"]["detail"], detail, "{params}");
    }
    for method in ["resources/list", "nope/x"] {
        let (status, _, answer) = server.post(&session, &request(method, json!({}))).await;
        assert_eq!((status, code(&answer)), (200, -32601), "{method}");
        assert_eq!(answer[0]["error"]["message"], method);
    }
    server.bridge.stop().await;
}

#[tokio::test]
async fn a_2026_client_sends_each_request_whole() {
    let server = Server::start(Slow::default()).await;
    let version = ("MCP-Protocol-Version", "2026-07-28");
    let send = async |method: &str, params: Value, name: Option<&str>| {
        let mut headers = vec![version, ("Mcp-Method", method)];
        headers.extend(name.map(|name| ("Mcp-Name", name)));
        server.post(&headers, &alone(method, params)).await
    };

    let (status, head, answer) = send("server/discover", json!({}), None).await;
    assert_eq!(status, 200);
    assert!(header_value(&head, "mcp-session-id").is_none());
    assert_eq!(
        answer[0]["result"]["supportedVersions"],
        json!([
            "2024-11-05",
            "2025-03-26",
            "2025-06-18",
            "2025-11-25",
            "2026-07-28"
        ])
    );
    let (_, _, answer) = send("tools/list", json!({}), None).await;
    assert_eq!(answer[0]["result"]["tools"][0]["name"], "wait");
    assert_eq!(answer[0]["result"]["resultType"], "complete");
    let (_, _, answer) = send("tools/call", json!({"name": "wait"}), Some("wait")).await;
    assert_eq!(answer[0]["result"]["content"][0]["text"], "DONE-1");
    let (status, _, answer) = send("ping", json!({}), None).await;
    assert_eq!((status, code(&answer)), (404, -32601));
    // The mirrored headers must be there and agree with the body.
    let (status, _, answer) = send("tools/call", json!({"name": "wait"}), Some("other")).await;
    assert_eq!((status, code(&answer)), (400, -32020));
    let (status, _, answer) = server
        .post(&[version], &alone("tools/list", json!({})))
        .await;
    assert_eq!((status, code(&answer)), (400, -32020));
    let (status, _, answer) = server
        .post(
            &[version, ("Mcp-Method", "tools/list")],
            &request("tools/list", json!({})),
        )
        .await;
    assert_eq!((status, code(&answer)), (400, -32602));
    server.bridge.stop().await;
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let server = Server::start(Slow::default()).await;
    let session = server.session().await;
    let session = ("mcp-session-id", session.as_str());
    let ping = request("ping", json!({})).to_string();
    for (headers, body, status) in [
        (vec![JSON, session], ping.as_str(), 406),
        (
            vec![("Accept", "application/json"), JSON, session],
            &ping,
            406,
        ),
        (vec![BOTH, session], &ping, 415),
        (
            vec![BOTH, ("Content-Type", "text/plain"), session],
            &ping,
            415,
        ),
        (vec![BOTH, JSON], &ping, 400),
        (vec![BOTH, JSON, ("mcp-session-id", "nope")], &ping, 404),
        (vec![BOTH, JSON, session, session], &ping, 400),
        (
            vec![BOTH, JSON, session, ("MCP-Protocol-Version", "junk")],
            &ping,
            400,
        ),
        (
            vec![BOTH, JSON, session, ("Origin", "http://evil.test")],
            &ping,
            200,
        ),
    ] {
        let (got, _, _) = server.send("POST", &headers, body).await;
        assert_eq!(got, status, "{headers:?}");
    }
    for (body, expected) in [("{", -32700), ("[]", -32600), ("{\"id\":1}", -32600)] {
        let (status, _, answer) = server.send("POST", &[BOTH, JSON, session], body).await;
        assert_eq!((status, code(&answer)), (400, expected), "{body}");
    }
    let large = format!("{ping}{}", " ".repeat(4 * 1024 * 1024));
    let (status, _, _) = server.send("POST", &[BOTH, JSON, session], &large).await;
    assert_eq!(status, 413);
    for (method, status) in [("GET", 406), ("PUT", 405), ("DELETE", 202)] {
        let (got, _, _) = server.send(method, &[session], "").await;
        assert_eq!(got, status, "{method}");
    }
    let (status, _, _) = server.send("POST", &[BOTH, JSON, session], &ping).await;
    assert_eq!(status, 404, "a deleted session is gone");
    server.bridge.stop().await;
}

#[tokio::test]
async fn only_this_computers_names_are_served() {
    let server = Server::start(Slow::default()).await;
    for (host, expected) in [
        ("localhost", 200),
        ("127.0.0.1:9", 200),
        ("[::1]:9", 200),
        ("evil.test", 403),
        ("127.0.0.1.evil.test", 403),
        ("localhost.", 403),
        ("a b", 400),
        ("::1", 400),
    ] {
        let body = initialize("2025-06-18").to_string();
        let mut stream = tokio::net::TcpStream::connect(&server.addr).await.unwrap();
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            server.path,
            BOTH.1,
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {expected}")),
            "{host}: {answer}"
        );
    }
    server.bridge.stop().await;
}

#[tokio::test]
async fn a_cancelled_call_gets_no_answer_and_a_hung_up_one_still_runs() {
    let slow = Slow::default();
    let server = Server::start(slow.clone()).await;
    let session = server.session().await;
    let session = [("mcp-session-id", session.as_str())];
    let call = request("tools/call", json!({"name": "wait"}));
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": {"requestId": 2}});

    let ((status, _, answer), ()) = tokio::join!(server.post(&session, &call), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(server.post(&session, &cancel).await.0, 202);
    });
    assert_eq!((status, answer.len()), (200, 0));

    let hung_up = tokio::time::timeout(Duration::from_millis(100), server.post(&session, &call));
    assert!(hung_up.await.is_err());
    let ran = async {
        while slow.0.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), ran)
        .await
        .unwrap();
    server.bridge.stop().await;
}
