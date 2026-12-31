//! The Model Context Protocol over Streamable HTTP, as far as tools go: one JSON answer to each
//! POST, no sessions, no streams. A client that opens with a newer version than these is refused
//! and falls back to `initialize`.
//! https://modelcontextprotocol.io/specification/2025-11-25/basic/transports
use serde_json::{Map, Value, json};
use std::future::Future;

/// What a run's program can call.
pub trait Tools: Clone + Send + Sync + 'static {
    /// The tools as `tools/list` shows them: name, description and inputSchema.
    fn list(&self) -> Vec<Value>;
    /// The result's text; `Err` marks the call as failed.
    fn call(
        &self,
        name: String,
        args: Value,
    ) -> impl Future<Output = Result<String, String>> + Send;
}

/// The largest request body that is read.
pub const MAX_BODY: usize = 4 * 1024 * 1024;

/// The newest last.
const VERSIONS: [&str; 2] = ["2025-06-18", "2025-11-25"];

/// Answers one POST: the `MCP-Protocol-Version` header and the body in, the status and the JSON
/// body out. No body goes with status 202.
pub async fn answer(
    tools: &impl Tools,
    version: Option<&[u8]>,
    body: &[u8],
) -> (u16, Option<Value>) {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return refuse(Value::Null, -32700, "Parse error");
    };
    let id = message.get("id").cloned();
    let method = message["method"].as_str();
    let answers = message.get("result").or(message.get("error")).is_some();
    if message["jsonrpc"] != "2.0"
        || id
            .as_ref()
            .is_some_and(|id| !id.is_string() && !id.is_number() && !id.is_null())
        || method.is_none() && !answers
    {
        return refuse(Value::Null, -32600, "Invalid request");
    }
    // `initialize` is where a version is agreed; every later request names it.
    if method != Some("initialize")
        && version.is_some_and(|v| !VERSIONS.iter().any(|own| own.as_bytes() == v))
    {
        return refuse(
            id.unwrap_or_default(),
            -32600,
            "Unsupported protocol version",
        );
    }
    // Notifications, and answers to requests this server never sends.
    let (Some(method), Some(id)) = (method, id) else {
        return (202, None);
    };
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str();
            let version = VERSIONS
                .iter()
                .find(|v| asked == Some(v))
                .unwrap_or(&VERSIONS[1]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "hyperidle", "version": env!("CARGO_PKG_VERSION")},
            })
        }
        "ping" => json!({}),
        // Moved in: `json!` would copy the whole list.
        "tools/list" => Value::Object(Map::from_iter([("tools".into(), tools.list().into())])),
        "tools/call" => {
            let args = match &params["arguments"] {
                Value::Null => json!({}),
                args => args.clone(),
            };
            let (Some(name), true) = (params["name"].as_str(), args.is_object()) else {
                return error(200, id, -32602, "Invalid params for tools/call");
            };
            let (text, failed) = match tools.call(name.to_owned(), args).await {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => return error(200, id, -32601, "Method not found"),
    };
    let mut reply = json!({"jsonrpc": "2.0", "id": id});
    reply["result"] = result;
    (200, Some(reply))
}

fn refuse(id: Value, code: i64, message: &str) -> (u16, Option<Value>) {
    error(400, id, code, message)
}

fn error(status: u16, id: Value, code: i64, message: &str) -> (u16, Option<Value>) {
    let error = json!({"code": code, "message": message});
    (
        status,
        Some(json!({"jsonrpc": "2.0", "id": id, "error": error})),
    )
}

/// Whether a `Host` header asks for this computer by one of its own names.
pub fn own_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .filter_map(|name| host.strip_prefix(name))
        .any(|rest| {
            rest.is_empty()
                || rest.strip_prefix(':').is_some_and(|port| {
                    !port.is_empty()
                        && port.bytes().all(|b| b.is_ascii_digit())
                        && port.parse::<u16>().is_ok_and(|p| p > 0)
                })
        })
}
