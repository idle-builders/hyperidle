//! The Model Context Protocol, Streamable HTTP, as far as tools go. No web framework here:
//! `Server::answer` takes a request's parts and gives back an answer or a stream.
//! `initialize` clients (up to 2025-11-25) get a session; 2026-07-28 ones send each request whole.
//! https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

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

const VERSIONS: [&str; 5] = [
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];
/// The newest version with `initialize` and sessions.
const LAST_WITH_SESSIONS: &str = "2025-11-25";
/// From this version on, every request stands alone.
const STATELESS: &str = "2026-07-28";
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SESSION: &str = "mcp-session-id";
const VERSION: &str = "mcp-protocol-version";
const PING: Duration = Duration::from_secs(15);
/// A session nobody has used or listened to for this long is forgotten.
const IDLE: Duration = Duration::from_secs(300);
/// How long an answer can be asked for again with `Last-Event-ID`.
const REPLAY: Duration = Duration::from_secs(60);

pub struct Request<'a> {
    pub method: &'a str,
    /// Names in lower case, repeats kept.
    pub headers: Vec<(&'a str, &'a [u8])>,
    /// The host of a request line that carries a whole URL.
    pub authority: Option<&'a str>,
    /// `None` when it is larger than `MAX_BODY`.
    pub body: Option<&'a [u8]>,
}

impl Request<'_> {
    fn all<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s [u8]> {
        self.headers
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
    fn first(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
    fn text(&self, name: &str) -> Option<&str> {
        self.first(name).and_then(visible)
    }
}

/// A header value as text, if it holds only printable ASCII.
fn visible(value: &[u8]) -> Option<&str> {
    value
        .iter()
        .all(|b| *b == b'\t' || (b' '..=b'~').contains(b))
        .then(|| std::str::from_utf8(value).ok())
        .flatten()
}

pub enum Reply {
    Full {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: String,
    },
    /// Server-sent events, status 200.
    Stream {
        headers: Vec<(&'static str, String)>,
        events: Events,
    },
}

/// The chunks of an event stream. It ends when nothing is left to send or the server stops.
pub struct Events {
    queue: UnboundedReceiver<String>,
    ping: tokio::time::Interval,
    stop: CancellationToken,
    used: Option<Used>,
}
impl Events {
    pub async fn next(&mut self) -> Option<String> {
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => None,
            chunk = self.queue.recv() => chunk,
            _ = self.ping.tick() => Some(":\n\n".into()),
        }
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        if let Some(used) = &self.used {
            touch(used);
        }
    }
}

type Used = Arc<Mutex<Instant>>;
fn touch(used: &Used) {
    *used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
}

#[derive(Default)]
struct Session {
    used: Option<Used>,
    next: u64,
    calls: HashMap<u64, Call>,
    /// Streams opened with GET. Nothing is ever pushed on them.
    listening: Vec<UnboundedSender<String>>,
}
impl Session {
    fn idle(&self) -> bool {
        let heard = self.listening.iter().any(|to| !to.is_closed())
            || self
                .calls
                .values()
                .any(|c| c.to.as_ref().is_some_and(|to| !to.is_closed()));
        !heard
            && self
                .used
                .as_ref()
                .is_some_and(|u| u.lock().unwrap_or_else(|e| e.into_inner()).elapsed() > IDLE)
    }
}

/// One request of a session, numbered for `Last-Event-ID`.
struct Call {
    id: Value,
    /// Who waits for the answer.
    to: Option<UnboundedSender<String>>,
    /// The answer's event, once there is one.
    done: Option<(String, Instant)>,
}

#[derive(Clone)]
pub struct Server<T> {
    tools: T,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    stop: CancellationToken,
}

enum Message {
    Request {
        id: Value,
        method: String,
        params: Option<Map<String, Value>>,
    },
    Notification {
        method: String,
        params: Option<Map<String, Value>>,
    },
    /// An answer to a request. This server sends none, so it only acknowledges these.
    Answer,
}

struct Failure {
    code: i64,
    message: String,
    data: Option<Value>,
}
fn failure(code: i64, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
        data: None,
    }
}

fn is_id(id: &Value) -> bool {
    id.is_string() || id.as_i64().is_some()
}

fn message(value: &Value) -> Option<Message> {
    let object = value.as_object()?;
    if object.get("jsonrpc")?.as_str()? != "2.0" {
        return None;
    }
    let params = match object.get("params") {
        None | Some(Value::Null) => None,
        Some(Value::Object(params)) => Some(params.clone()),
        Some(_) => return None,
    };
    if params
        .as_ref()
        .and_then(|p| p.get("_meta"))
        .is_some_and(|m| !m.is_null() && !m.is_object())
    {
        return None;
    }
    let id = object.get("id");
    let (result, error) = (object.get("result"), object.get("error"));
    if let Some(method) = object.get("method") {
        let method = method.as_str()?.to_owned();
        if result.is_some() || error.is_some() {
            return None;
        }
        return match id {
            None => Some(Message::Notification { method, params }),
            Some(id) => is_id(id).then(|| Message::Request {
                id: id.clone(),
                method,
                params,
            }),
        };
    }
    match (result, error) {
        (Some(_), None) => is_id(id?).then_some(Message::Answer),
        (None, Some(error)) => (error.get("code").and_then(Value::as_i64).is_some()
            && error.get("message").is_some_and(Value::is_string)
            && id.is_none_or(|id| id.is_null() || is_id(id)))
        .then_some(Message::Answer),
        _ => None,
    }
}

fn meta<'a>(params: &'a Option<Map<String, Value>>, key: &str) -> Option<&'a Value> {
    params.as_ref()?.get("_meta")?.get(key)
}

/// The keys a stand-alone request must carry and does not.
fn missing(params: &Option<Map<String, Value>>) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if !meta(params, META_VERSION).is_some_and(Value::is_string) {
        missing.push(META_VERSION);
    }
    if !meta(params, META_CAPABILITIES).is_some_and(Value::is_object) {
        missing.push(META_CAPABILITIES);
    }
    missing
}

fn info() -> Value {
    json!({"name": "hyperidle", "version": env!("CARGO_PKG_VERSION")})
}

/// The answer to `initialize`, if its parameters are complete.
fn initialized(params: &Option<Map<String, Value>>) -> Option<Value> {
    let params = params.as_ref()?;
    let asked = params.get("protocolVersion")?.as_str()?;
    params.get("capabilities")?.as_object()?;
    let client = params.get("clientInfo")?;
    client.get("name")?.as_str()?;
    client.get("version")?.as_str()?;
    let version = if VERSIONS.contains(&asked) && asked < STATELESS {
        asked
    } else {
        LAST_WITH_SESSIONS
    };
    Some(json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": info()}))
}

/// The name and arguments of a `tools/call`.
fn called(params: Option<Map<String, Value>>) -> Result<(String, Value), Failure> {
    let wrong = |detail: String| Failure {
        data: Some(json!({ "detail": detail })),
        ..failure(-32602, "invalid parameters for tools/call")
    };
    let kind = |value: &Value| match value {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("boolean `{b}`"),
        Value::Number(_) => "number".into(),
        Value::String(s) => format!("string {s:?}"),
        Value::Array(_) => "sequence".into(),
        Value::Object(_) => "map".into(),
    };
    let mut params = params.ok_or_else(|| wrong("missing params object for tools/call".into()))?;
    let args = match params.remove("arguments") {
        None => json!({}),
        Some(Value::Null) => {
            return Err(wrong("null value not allowed for field `arguments`".into()));
        }
        Some(args @ Value::Object(_)) => args,
        Some(other) => {
            return Err(wrong(format!(
                "invalid type: {}, expected a map",
                kind(&other)
            )));
        }
    };
    match params.remove("name") {
        Some(Value::String(name)) => Ok((name, args)),
        Some(other) => Err(wrong(format!(
            "invalid type: {}, expected a string",
            kind(&other)
        ))),
        None => Err(wrong("missing field `name`".into())),
    }
}

fn response(id: &Value, result: Result<Value, Failure>) -> Value {
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(Failure {
            code,
            message,
            data,
        }) => {
            let mut error = json!({"code": code, "message": message});
            if let Some(data) = data {
                error["data"] = data;
            }
            let mut body = json!({"jsonrpc": "2.0", "error": error});
            if !id.is_null() {
                body["id"] = id.clone();
            }
            body
        }
    }
}

fn full(status: u16, body: impl Into<String>) -> Reply {
    Reply::Full {
        status,
        headers: Vec::new(),
        body: body.into(),
    }
}
fn accepted() -> Reply {
    full(202, "")
}
fn plain(status: u16, body: &str) -> Reply {
    Reply::Full {
        status,
        headers: vec![("content-type", "text/plain; charset=utf-8".into())],
        body: body.into(),
    }
}
fn not_allowed(allow: &str) -> Reply {
    Reply::Full {
        status: 405,
        headers: vec![("allow", allow.into())],
        body: "Method Not Allowed".into(),
    }
}
/// An error as a JSON body. A `Value::Null` id is left out.
fn refuse(status: u16, id: &Value, failure: Failure) -> Reply {
    Reply::Full {
        status,
        headers: vec![("content-type", "application/json".into())],
        body: response(id, Err(failure)).to_string(),
    }
}
fn session_required() -> Reply {
    full(400, "Bad Request: Session ID is required")
}
fn no_session() -> Reply {
    full(404, "Not Found: Session not found")
}

fn event_headers() -> Vec<(&'static str, String)> {
    vec![
        ("content-type", "text/event-stream".into()),
        ("cache-control", "no-cache".into()),
        ("x-accel-buffering", "no".into()),
    ]
}
/// The first event, which tells a client where to resume from.
fn priming(id: &str) -> String {
    format!("data: \nid: {id}\nretry: 3000\n\n")
}

/// Splits at `delimiter` outside quoted strings.
fn split_unquoted(value: &str, delimiter: char) -> impl Iterator<Item = &str> {
    let (mut quoted, mut escaped) = (false, false);
    value.split(move |c| {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else {
            return !quoted && c == delimiter;
        }
        false
    })
}

/// Whether an `Accept` header lists `wanted` with a weight above zero.
fn accepts(request: &Request, wanted: &str) -> bool {
    let zero = |weight: &str| {
        let (whole, fraction) = weight.split_once('.').unwrap_or((weight, ""));
        whole == "0" && fraction.len() <= 3 && fraction.bytes().all(|b| b == b'0')
    };
    request
        .all("accept")
        .filter_map(visible)
        .flat_map(|value| split_unquoted(value, ','))
        .any(|entry| {
            let mut parts = split_unquoted(entry, ';');
            parts
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(wanted))
                && !parts.any(|p| {
                    p.split_once('=')
                        .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("q") && zero(v.trim()))
                })
        })
}

/// Only this computer's own names may be asked for, which keeps a web page from reaching the
/// server through a domain that resolves here.
fn check_host(request: &Request) -> Result<(), Reply> {
    let host = match request.first("host") {
        Some(value) => {
            visible(value).ok_or_else(|| plain(400, "Bad Request: Invalid Host header encoding"))?
        }
        None => request
            .authority
            .ok_or_else(|| plain(400, "Bad Request: missing Host header"))?,
    };
    let invalid = || plain(400, "Bad Request: Invalid Host header");
    let host = host.trim();
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@[]%".contains(&b))
    {
        return Err(invalid());
    }
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    if host.is_empty() || host.contains('%') {
        return Err(invalid());
    }
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').ok_or_else(invalid)?.0
    } else if host.matches(':').count() > 1 {
        return Err(invalid());
    } else {
        host.split(':').next().unwrap_or_default()
    };
    if ["localhost", "127.0.0.1", "::1"]
        .iter()
        .any(|own| name.eq_ignore_ascii_case(own))
    {
        Ok(())
    } else {
        Err(full(403, "Forbidden: Host header is not allowed"))
    }
}

fn check_repeats(request: &Request, id: &Value) -> Result<(), Reply> {
    if request.all(VERSION).nth(1).is_some() {
        return Err(refuse(
            400,
            id,
            failure(-32020, "duplicate MCP-Protocol-Version header"),
        ));
    }
    if request.all(SESSION).nth(1).is_some() {
        return Err(plain(400, "Bad Request: duplicate Mcp-Session-Id header"));
    }
    Ok(())
}

/// A version header must name a version we know, unless the request's body names one too.
fn check_version(request: &Request, body_names_one: bool) -> Result<(), Reply> {
    let Some(value) = request.first(VERSION) else {
        return Ok(());
    };
    let value = visible(value).ok_or_else(|| {
        full(
            400,
            "Bad Request: Invalid MCP-Protocol-Version header encoding",
        )
    })?;
    if body_names_one || VERSIONS.contains(&value) {
        Ok(())
    } else {
        Err(full(
            400,
            format!("Bad Request: Unsupported MCP-Protocol-Version: {value}"),
        ))
    }
}

/// The one value of a header that must not repeat.
fn single<'a>(request: &'a Request, name: &'a str, shown: &str) -> Result<Option<&'a str>, String> {
    let mut values = request.all(name);
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(format!("duplicate {shown} header"));
    }
    visible(value)
        .map(Some)
        .ok_or_else(|| format!("{shown} header contains invalid characters"))
}

/// Standard base64, padded.
fn base64(text: &str) -> Option<String> {
    let body = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - body.len() > 2 {
        return None;
    }
    let (mut bytes, mut held, mut bits) = (Vec::new(), 0u32, 0);
    for c in body.bytes() {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = held << 6 | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
        }
    }
    String::from_utf8(bytes).ok()
}

/// From 2026-07-28 the method, and the name it is about, are repeated in headers.
fn check_mirrored(
    request: &Request,
    method: &str,
    params: &Option<Map<String, Value>>,
) -> Result<(), String> {
    match single(request, "mcp-method", "Mcp-Method")? {
        None => return Err("missing required Mcp-Method header".into()),
        Some(value) if value != method => {
            return Err(format!(
                "Mcp-Method header `{value}` does not match body method `{method}`"
            ));
        }
        Some(_) => {}
    }
    let key = match method {
        "tools/call" | "prompts/get" => "name",
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => "uri",
        "tasks/get" | "tasks/update" | "tasks/cancel" => "taskId",
        _ => return Ok(()),
    };
    let Some(expected) = params
        .as_ref()
        .and_then(|p| p.get(key))
        .and_then(Value::as_str)
    else {
        return Ok(());
    };
    let Some(sent) = single(request, "mcp-name", "Mcp-Name")? else {
        return Err(format!("missing required Mcp-Name header for `{method}`"));
    };
    let decoded = match sent
        .strip_prefix("=?base64?")
        .and_then(|s| s.strip_suffix("?="))
    {
        Some(inner) => base64(inner).ok_or("Mcp-Name header is not valid Base64")?,
        None => sent.to_owned(),
    };
    if decoded == expected {
        Ok(())
    } else {
        Err(format!(
            "Mcp-Name header `{decoded}` does not match body value `{expected}`"
        ))
    }
}

impl<T: Tools> Server<T> {
    pub fn new(tools: T, stop: CancellationToken) -> Self {
        Self {
            tools,
            sessions: Default::default(),
            stop,
        }
    }

    pub async fn answer(&self, request: Request<'_>) -> Reply {
        if let Err(reply) = check_host(&request) {
            return reply;
        }
        let answered = match request.method {
            "POST" => self.post(&request).await,
            "GET" => self.get(&request),
            "DELETE" => self.delete(&request),
            _ => Err(not_allowed("GET, POST, DELETE")),
        };
        answered.unwrap_or_else(|reply| reply)
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The session, marked as used. One left idle too long is dropped here.
    fn session<R>(&self, id: &str, with: impl FnOnce(&mut Session) -> R) -> Result<R, Reply> {
        let mut sessions = self.sessions();
        if sessions.get(id).is_some_and(Session::idle) {
            sessions.remove(id);
        }
        let session = sessions.get_mut(id).ok_or_else(no_session)?;
        session.used.iter().for_each(touch);
        Ok(with(session))
    }

    fn events(&self, used: Option<Used>) -> (UnboundedSender<String>, Events) {
        let (to, queue) = unbounded_channel();
        let events = Events {
            queue,
            ping: tokio::time::interval_at(Instant::now() + PING, PING),
            stop: self.stop.child_token(),
            used,
        };
        (to, events)
    }

    /// A stream that holds `chunk` and then ends.
    fn once(&self, chunk: Option<String>) -> Reply {
        let (to, events) = self.events(None);
        if let Some(chunk) = chunk {
            let _ = to.send(chunk);
        }
        Reply::Stream {
            headers: event_headers(),
            events,
        }
    }

    fn get(&self, request: &Request) -> Result<Reply, Reply> {
        if !accepts(request, "text/event-stream") {
            return Err(full(
                406,
                "Not Acceptable: Client must accept text/event-stream",
            ));
        }
        check_repeats(request, &Value::Null)?;
        check_version(request, false)?;
        if request.text(VERSION).is_some_and(|v| v >= STATELESS) {
            return Err(not_allowed("POST"));
        }
        let id = request.text(SESSION).ok_or_else(session_required)?;
        let last = request.text("last-event-id");
        // `<event>/<request>` resumes one request's answer, a bare number the GET stream.
        let resume = last.and_then(|last| {
            let (event, call) = last.split_once('/')?;
            Some((event.parse::<u64>().ok()?, call.parse::<u64>().ok()?))
        });
        if last.is_some_and(|l| resume.is_none() && l.parse::<u64>().is_err()) {
            self.session(id, |_| ())?;
            return Ok(self.once(None));
        }
        let (to, events) = self.events(self.session(id, |s| s.used.clone())?);
        self.session(id, |session| {
            if let Some((event, call)) = resume {
                if let Some(call) = session.calls.get_mut(&call) {
                    // The answer is event 1; who already has it gets nothing more.
                    call.to = None;
                    match &call.done {
                        Some((answer, _)) if event == 0 => {
                            let _ = to.send(answer.clone());
                        }
                        None if event == 0 => call.to = Some(to),
                        _ => {}
                    }
                }
            } else {
                if last.is_none() {
                    let _ = to.send(priming("0"));
                }
                session.listening.retain(|to| !to.is_closed());
                session.listening.push(to);
            }
        })?;
        Ok(Reply::Stream {
            headers: event_headers(),
            events,
        })
    }

    fn delete(&self, request: &Request) -> Result<Reply, Reply> {
        check_repeats(request, &Value::Null)?;
        check_version(request, false)?;
        if request.text(VERSION).is_some_and(|v| v >= STATELESS) {
            return Err(not_allowed("POST"));
        }
        let id = request.text(SESSION).ok_or_else(session_required)?;
        self.session(id, |_| ())?;
        // Dropping it ends its streams. Calls already running finish.
        self.sessions().remove(id);
        Ok(accepted())
    }

    async fn post(&self, request: &Request<'_>) -> Result<Reply, Reply> {
        if !accepts(request, "application/json") || !accepts(request, "text/event-stream") {
            return Err(full(
                406,
                "Not Acceptable: Client must accept both application/json and text/event-stream",
            ));
        }
        if !request.text("content-type").is_some_and(|kind| {
            kind.split(';')
                .next()
                .is_some_and(|k| k.trim().eq_ignore_ascii_case("application/json"))
        }) {
            return Err(full(
                415,
                "Unsupported Media Type: Content-Type must be application/json",
            ));
        }
        let body = request.body.ok_or_else(|| {
            full(
                413,
                format!("Payload Too Large: request body exceeds {MAX_BODY} bytes"),
            )
        })?;
        let value: Value = serde_json::from_slice(body).map_err(|e| {
            refuse(
                400,
                &Value::Null,
                failure(-32700, format!("Parse error: {e}")),
            )
        })?;
        let message = message(&value).ok_or_else(|| {
            let id = value
                .get("id")
                .filter(|id| is_id(id))
                .unwrap_or(&Value::Null);
            refuse(
                400,
                id,
                failure(-32600, "Invalid request: unrecognized JSON-RPC message"),
            )
        })?;

        let null = Value::Null;
        let (id, method, params) = match &message {
            Message::Request { id, method, params } => (id, Some(method.as_str()), params),
            Message::Notification { method, params } => (&null, Some(method.as_str()), params),
            Message::Answer => (&null, None, &None),
        };
        let asks = matches!(message, Message::Request { .. });
        check_repeats(request, id)?;
        let named = if asks {
            meta(params, META_VERSION).and_then(Value::as_str)
        } else {
            None
        };
        check_version(request, named.is_some())?;
        let header = request.text(VERSION);
        let initialize = if asks && method == Some("initialize") {
            initialized(params)
        } else {
            None
        };
        let discover = asks && method == Some("server/discover") && params.is_some();
        if initialize.is_some() {
            let asked = params
                .as_ref()
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(header) = header.filter(|h| *h != asked) {
                return Err(refuse(
                    400,
                    id,
                    failure(
                        -32600,
                        format!(
                            "Invalid Request: MCP-Protocol-Version header ({header}) does not match initialize params.protocolVersion ({asked})"
                        ),
                    ),
                ));
            }
        } else if asks {
            match (named, header) {
                (None, header) if discover || header.is_some_and(|h| h >= STATELESS) => {
                    return Err(refuse(
                        400,
                        id,
                        failure(
                            -32602,
                            format!(
                                "Invalid params: request _meta is missing or has malformed required fields: {}",
                                missing(params).join(", ")
                            ),
                        ),
                    ));
                }
                (Some(_), None) => {
                    return Err(refuse(
                        400,
                        id,
                        failure(
                            -32020,
                            "request _meta protocolVersion requires MCP-Protocol-Version header",
                        ),
                    ));
                }
                (Some(named), Some(header)) if named != header => {
                    return Err(refuse(
                        400,
                        id,
                        failure(
                            -32020,
                            format!(
                                "MCP-Protocol-Version header ({header}) does not match request _meta protocolVersion ({named})"
                            ),
                        ),
                    ));
                }
                _ => {}
            }
        }

        let stands_alone = asks && missing(params).is_empty();
        let in_session =
            initialize.is_some() || !stands_alone && named.or(header).is_none_or(|v| v < STATELESS);
        if !in_session {
            if let Some(method) = method
                && header.is_some_and(|h| h >= STATELESS)
            {
                check_mirrored(request, method, params)
                    .map_err(|reason| refuse(400, id, failure(-32020, reason)))?;
            }
            return Ok(match message {
                Message::Request { id, method, params } => self.alone(id, method, params).await,
                Message::Notification { .. } => accepted(),
                Message::Answer => refuse(
                    400,
                    &null,
                    failure(
                        -32600,
                        "stateless server does not accept JSON-RPC responses",
                    ),
                ),
            });
        }

        if let Some(session) = request.text(SESSION) {
            self.session(session, |_| ())?;
            return match message {
                Message::Request { id, method, params } => {
                    self.in_session(session, id, method, params)
                }
                Message::Notification { method, params } => {
                    let cancelled = params
                        .as_ref()
                        .filter(|_| method == "notifications/cancelled")
                        .and_then(|p| p.get("requestId"));
                    if let Some(cancelled) = cancelled {
                        // The call runs on; only its answer is no longer sent.
                        self.session(session, |s| {
                            s.calls
                                .retain(|_, c| c.done.is_some() || c.id != *cancelled);
                        })?;
                    }
                    Ok(accepted())
                }
                Message::Answer => Ok(accepted()),
            };
        }
        if discover && let Message::Request { id, method, params } = message {
            if header.is_some_and(|h| h >= STATELESS) {
                check_mirrored(request, &method, &params)
                    .map_err(|reason| refuse(400, &id, failure(-32020, reason)))?;
            }
            return Ok(self.alone(id, method, params).await);
        }
        let result = initialize.ok_or_else(session_required)?;
        if header.is_some_and(|h| h >= STATELESS) {
            let mut sent = request.all("mcp-method");
            let wrong = match (sent.next(), sent.next()) {
                (None, _) => None,
                (Some(_), Some(_)) => Some(
                    "multiple Mcp-Method header values supplied; initialize requires exactly one"
                        .to_owned(),
                ),
                (Some(one), None) => (one != b"initialize").then(|| {
                    format!(
                        "Mcp-Method header `{}` does not match body method `initialize`",
                        String::from_utf8_lossy(one)
                    )
                }),
            };
            if let Some(wrong) = wrong {
                return Err(refuse(400, id, failure(-32020, wrong)));
            }
        }
        self.open(response(id, Ok(result)))
    }

    /// A new session, answered with the `initialize` result.
    fn open(&self, answer: Value) -> Result<Reply, Reply> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| full(500, "session randomness unavailable"))?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let used: Used = Arc::new(Mutex::new(Instant::now()));
        self.sessions().insert(
            id.clone(),
            Session {
                used: Some(used.clone()),
                ..Default::default()
            },
        );
        let (to, events) = self.events(Some(used));
        let _ = to.send(priming("0"));
        let _ = to.send(format!("data: {answer}\n\n"));
        let mut headers = event_headers();
        headers.push((SESSION, id));
        Ok(Reply::Stream { headers, events })
    }

    /// A request inside a session. Its answer can be resumed, so it is kept for a while.
    fn in_session(
        &self,
        session: &str,
        id: Value,
        method: String,
        params: Option<Map<String, Value>>,
    ) -> Result<Reply, Reply> {
        let (to, events) = self.events(self.session(session, |s| s.used.clone())?);
        let number = self.session(session, |s| {
            s.calls
                .retain(|_, c| c.done.as_ref().is_none_or(|d| d.1.elapsed() < REPLAY));
            let number = s.next;
            s.next += 1;
            let _ = to.send(priming(&format!("0/{number}")));
            s.calls.insert(
                number,
                Call {
                    id: id.clone(),
                    to: Some(to),
                    done: None,
                },
            );
            number
        })?;
        let (server, session) = (self.clone(), session.to_owned());
        tokio::spawn(async move {
            let named = meta(&params, META_VERSION).and_then(Value::as_str);
            let result = match named.filter(|v| !VERSIONS.contains(v)) {
                Some(version) => Err(unsupported(version)),
                None => match (method.as_str(), initialized(&params)) {
                    ("ping", _) => Ok(json!({})),
                    ("initialize", Some(result)) => Ok(result),
                    _ => server.run(method, params).await,
                },
            };
            let answer = format!("data: {}\nid: 1/{number}\n\n", response(&id, result));
            let mut sessions = server.sessions();
            let Some(session) = sessions.get_mut(&session) else {
                return;
            };
            if let Some(call) = session.calls.get_mut(&number) {
                session.used.iter().for_each(touch);
                if let Some(to) = call.to.take() {
                    let _ = to.send(answer.clone());
                }
                call.done = Some((answer, Instant::now()));
            }
        });
        Ok(Reply::Stream {
            headers: event_headers(),
            events,
        })
    }

    /// The methods that are about tools.
    async fn run(
        &self,
        method: String,
        params: Option<Map<String, Value>>,
    ) -> Result<Value, Failure> {
        match method.as_str() {
            "tools/list" => Ok(json!({"tools": self.tools.list()})),
            "tools/call" => {
                let (name, args) = called(params)?;
                let (text, failed) = match self.tools.call(name, args).await {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
            }
            _ => Err(failure(-32601, method)),
        }
    }

    /// A request that stands alone.
    async fn alone(&self, id: Value, method: String, params: Option<Map<String, Value>>) -> Reply {
        let version = meta(&params, META_VERSION)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !VERSIONS.contains(&version.as_str()) {
            return refuse(400, &id, unsupported(&version));
        }
        let new = version.as_str() >= STATELESS;
        let missing = missing(&params);
        if (new || method == "server/discover") && !missing.is_empty() {
            return refuse(
                400,
                &id,
                failure(
                    -32602,
                    format!(
                        "request _meta is missing or has malformed required fields: {}",
                        missing.join(", ")
                    ),
                ),
            );
        }
        let result = if method == "server/discover" {
            Ok(json!({
                "resultType": "complete", "supportedVersions": VERSIONS,
                "capabilities": {"tools": {}}, "ttlMs": 0, "cacheScope": "private",
                "_meta": {"io.modelcontextprotocol/serverInfo": info()},
            }))
        } else {
            // Its own task: a client that hangs up does not stop a call half done.
            let (server, name) = (self.clone(), method.clone());
            let call = tokio::spawn(async move { server.run(name, params).await });
            let result = tokio::select! {
                result = call => result.ok(),
                _ = self.stop.cancelled() => None,
            };
            let Some(result) = result else {
                return full(500, "Encounter an error when empty response");
            };
            result.map(|mut result| {
                if new {
                    result["resultType"] = "complete".into();
                    if method == "tools/list" {
                        result["ttlMs"] = 0.into();
                        result["cacheScope"] = "private".into();
                    }
                }
                result
            })
        };
        if matches!(&result, Err(f) if f.code == -32601) {
            return refuse(404, &id, failure(-32601, method));
        }
        self.once(Some(format!("data: {}\n\n", response(&id, result))))
    }
}

fn unsupported(version: &str) -> Failure {
    Failure {
        data: Some(json!({"requested": version, "supported": VERSIONS})),
        ..failure(-32022, "Unsupported protocol version")
    }
}
