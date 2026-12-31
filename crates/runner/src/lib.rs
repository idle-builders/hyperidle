//! One program turn in a runner-owned space. A bridge lives across resumed turns.
use hyperidle_http::{BodyError, Request, Response};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

static SYMLINK_SEQ: AtomicU64 = AtomicU64::new(0);

pub use mcp::Tools;

const MCP_PATH: &str = "/api/mcp";
/// Another program on this Mac may not use up the runner's open files. No idle limit: it could end
/// a line just as the agent calls a tool on it.
const BRIDGE_LIMITS: hyperidle_http::Limits = hyperidle_http::Limits {
    connections: 64,
    per_address: 64,
    idle: None,
};

pub struct Bridge {
    url: String,
    token: String,
    cancel: CancellationToken,
    server: JoinHandle<()>,
}
impl Bridge {
    pub async fn start<T: Tools>(tools: T) -> io::Result<Self> {
        Self::open(tools, None).await
    }
    /// With the route the Stop hook asks before a program stops.
    async fn open<T: Tools>(tools: T, gate: Option<returns::Gate>) -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        hyperidle_domain::random::fill(&mut bytes)
            .map_err(|_| io::Error::other("session randomness unavailable"))?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let url = format!("http://{}{MCP_PATH}", listener.local_addr()?);
        let cancel = CancellationToken::new();
        let routes = Arc::new(Routes {
            tools,
            returns: gate,
            bearer: format!("Bearer {token}"),
            stop: cancel.child_token(),
        });
        let server = tokio::spawn(hyperidle_http::serve_limited(
            listener,
            BRIDGE_LIMITS,
            cancel.clone().cancelled_owned(),
            move |request| {
                let routes = routes.clone();
                Box::pin(async move { routes.answer(request).await })
            },
        ));
        Ok(Self {
            url,
            token,
            cancel,
            server,
        })
    }
    /// Where the program reaches the tools. Not a secret: it is on the program's command line,
    /// which every user of the computer can read.
    pub fn url(&self) -> &str {
        &self.url
    }
    /// What each request has to carry. Never on a command line.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.token)
    }
    pub async fn stop(mut self) {
        self.cancel.cancel();
        if tokio::time::timeout(Duration::from_secs(3), &mut self.server)
            .await
            .is_err()
        {
            self.server.abort();
            let _ = (&mut self.server).await;
        }
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.server.abort();
    }
}

/// What a bridge's server answers: the tools, and the route of the Stop hook if it has one.
struct Routes<T> {
    tools: T,
    returns: Option<returns::Gate>,
    bearer: String,
    stop: CancellationToken,
}

impl<T: Tools> Routes<T> {
    async fn answer(&self, request: &mut Request) -> Response {
        // Keeps a web page out, also one whose domain resolves here.
        if !self.from_this_computer(request) {
            return Response::new(403);
        }
        if !self.has_key(request) {
            return Response::text(401, "Unauthorized");
        }
        let route = request.head.path().strip_prefix(MCP_PATH);
        let gate = match (route, &self.returns) {
            (Some(""), _) => None,
            (Some(returns::ROUTE), Some(gate)) => Some(gate),
            _ => return Response::new(404),
        };
        if request.head.method != "POST" {
            return Response::new(405).with("allow", "POST");
        }
        if let Some(gate) = gate {
            return Response::text(200, gate.push(returns::TOOL_PREFIX).unwrap_or_default());
        }
        // Stop even while the program is still sending its body.
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => Response::new(500),
            response = self.post(request) => response,
        }
    }

    fn has_key(&self, request: &Request) -> bool {
        let mut auths = request.head.headers.all("authorization");
        match (auths.next(), auths.next()) {
            (Some(sent), None) => hyperidle_domain::same_bytes(sent, self.bearer.as_bytes()),
            _ => false,
        }
    }

    fn from_this_computer(&self, request: &Request) -> bool {
        let headers = &request.head.headers;
        let host_ok = headers
            .get("host")
            .and_then(|v| str::from_utf8(v).ok())
            .is_some_and(mcp::own_host);
        let mut origins = headers.all("origin");
        let origin_ok = match (origins.next(), origins.next()) {
            (None, _) => true,
            (Some(origin), None) => str::from_utf8(origin)
                .ok()
                .and_then(|o| o.strip_prefix("http://"))
                .is_some_and(mcp::own_host),
            (Some(_), Some(_)) => false,
        };
        host_ok && origin_ok
    }

    /// Hands a POST to the MCP server.
    async fn post(&self, request: &mut Request) -> Response {
        let body = match request.body(mcp::MAX_BODY).await {
            Ok(body) => body,
            Err(BodyError::TooLarge) => {
                return Response::text(
                    413,
                    "Failed to buffer the request body: length limit exceeded",
                );
            }
            Err(BodyError::Broken) => {
                return Response::text(
                    400,
                    "Failed to buffer the request body: error reading a body from connection",
                );
            }
        };
        let version = request
            .head
            .headers
            .get("mcp-protocol-version")
            .map(<[u8]>::to_vec);
        let tools = self.tools.clone();
        // Its own task: a client that hangs up does not stop a call half done.
        let call =
            tokio::spawn(async move { mcp::answer(&tools, version.as_deref(), &body).await });
        match call.await {
            Ok((status, Some(body))) => {
                Response::new(status).body("application/json", body.to_string())
            }
            Ok((status, None)) => Response::new(status),
            Err(_) => Response::new(500),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Claude,
    Codex,
}
impl Program {
    fn harness(self) -> &'static str {
        match self {
            Self::Claude => "claude-code",
            Self::Codex => "codex",
        }
    }
    pub(crate) fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
    /// How long a program asked to end has before it is killed.
    fn stop_grace(self) -> Duration {
        Duration::from_secs(match self {
            Self::Claude => 5,
            Self::Codex => 3,
        })
    }
}
/// What the agent's run settings say about the program it starts.
#[derive(Clone, Debug, Default)]
pub struct Agent {
    /// The agent's space, which holds its logins. The working folder when unset.
    pub space: Option<PathBuf>,
    pub own_login: bool,
    pub model: String,
    pub model_provider: String,
    /// `agent_run_config.model_options_json`, as stored.
    pub options: Option<String>,
}
pub struct Run<'a> {
    pub program: Program,
    /// The turn's working folder.
    pub space: &'a Path,
    pub bridge: &'a Bridge,
    pub agent: &'a Agent,
}

/// The command-line arguments the agent's stored options add. Options the program does not
/// know are left out, so an agent keeps them when it changes program.
fn option_args(program: Program, stored: Option<&str>) -> Vec<String> {
    let Some(Value::Object(options)) = stored.and_then(|s| serde_json::from_str(s).ok()) else {
        return Vec::new();
    };
    match program {
        Program::Claude => match options.get("effort").and_then(Value::as_str) {
            Some(v @ ("low" | "medium" | "high" | "xhigh" | "max")) => {
                vec!["--effort".into(), v.into()]
            }
            _ => Vec::new(),
        },
        Program::Codex => {
            let value = match options.get("model_reasoning_effort") {
                Some(Value::String(v)) => v.clone(),
                Some(Value::Bool(v)) => v.to_string(),
                // The old app wrote a whole number without a decimal point.
                Some(Value::Number(v)) => match v.as_f64() {
                    Some(f) if v.is_f64() && f.fract() == 0.0 => format!("{f:.0}"),
                    _ => v.to_string(),
                },
                _ => return Vec::new(),
            };
            vec!["-c".into(), format!("model_reasoning_effort={value}")]
        }
    }
}
#[derive(Debug)]
pub(crate) struct TurnError {
    message: String,
    pub usage: Option<Usage>,
}
impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for TurnError {}

pub(crate) fn turn_error(
    kind: io::ErrorKind,
    message: impl Into<String>,
    usage: Option<Usage>,
) -> io::Error {
    match usage {
        Some(usage) => io::Error::new(
            kind,
            TurnError {
                message: message.into(),
                usage: Some(usage),
            },
        ),
        None => io::Error::new(kind, message.into()),
    }
}

/// Something for a run that is still going: a message, an answer or a verdict.
pub(crate) struct Input {
    pub text: String,
    /// An answer to what the run asked, not just a message.
    pub answer: bool,
    /// Told whether the program took it. Dropped unanswered when it did not.
    pub reply: std::sync::mpsc::Sender<bool>,
}

/// What a run that can be spoken to while it works brings along.
pub(crate) struct Steer {
    pub gate: returns::Gate,
    pub inbox: mpsc::UnboundedReceiver<Input>,
    /// Set once the program can take input.
    pub open: Arc<AtomicBool>,
    /// Told the program's own id for the conversation as soon as it is known.
    pub started: Option<oneshot::Sender<String>>,
    /// Cancelled when the runner itself quits.
    pub quit: CancellationToken,
}
impl Steer {
    fn started(&mut self, id: &str) {
        if let Some(started) = self.started.take() {
            let _ = started.send(id.to_owned());
        }
    }
}

/// The tokens a program says it used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cached_input: u64,
    pub cache_creation_input: u64,
}

impl Usage {
    /// As the session report and the task's totals hold it: empty cache counts are left out.
    pub(crate) fn json(self) -> Value {
        let mut data = json!({"input":self.input,"output":self.output});
        for (key, n) in [
            ("cachedInput", self.cached_input),
            ("cacheCreationInput", self.cache_creation_input),
        ] {
            if n > 0 {
                data[key] = json!(n);
            }
        }
        data
    }
}

fn add_usage(previous: Option<Usage>, next: Option<Usage>) -> Option<Usage> {
    let Some(next) = next else {
        return previous;
    };
    let sum = previous.unwrap_or_default();
    Some(Usage {
        input: sum.input.saturating_add(next.input),
        output: sum.output.saturating_add(next.output),
        cached_input: sum.cached_input.saturating_add(next.cached_input),
        cache_creation_input: sum
            .cache_creation_input
            .saturating_add(next.cache_creation_input),
    })
}

pub(crate) fn error_usage(err: &io::Error) -> Option<Usage> {
    let cause = err.get_ref()?;
    if let Some(te) = cause.downcast_ref::<TurnError>() {
        te.usage
    } else if let Some(nr) = cause.downcast_ref::<returns::NotReturned>() {
        nr.usage
    } else if let Some(ret) = cause.downcast_ref::<returns::Returned>() {
        ret.usage
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: String,
    pub text: String,
    pub usage: Option<Usage>,
}

fn usage(value: &Value, codex: bool) -> Option<Usage> {
    let count = |snake: &str, camel: &str| {
        value[if codex { camel } else { snake }]
            .as_u64()
            .unwrap_or_default()
    };
    let input = count("input_tokens", "inputTokens");
    let output = count("output_tokens", "outputTokens");
    (input > 0 || output > 0).then(|| Usage {
        input,
        output,
        cached_input: count("cache_read_input_tokens", "cachedInputTokens"),
        cache_creation_input: count("cache_creation_input_tokens", "cacheWriteInputTokens"),
    })
}
fn codex_counts(value: &Value) -> [u64; 4] {
    [
        value["inputTokens"].as_u64().unwrap_or_default(),
        value["outputTokens"].as_u64().unwrap_or_default(),
        value["cachedInputTokens"].as_u64().unwrap_or_default(),
        value["cacheWriteInputTokens"].as_u64().unwrap_or_default(),
    ]
}

#[derive(Default)]
struct CodexUsage {
    tokens: Option<Usage>,
    previous_total_tokens: Option<u64>,
    previous_total_counts: Option<[u64; 4]>,
}

impl CodexUsage {
    fn update_total_counts(&mut self, cur: [u64; 4]) {
        self.previous_total_counts = Some(match self.previous_total_counts {
            Some(prev) => [
                prev[0].max(cur[0]),
                prev[1].max(cur[1]),
                prev[2].max(cur[2]),
                prev[3].max(cur[3]),
            ],
            None => cur,
        });
    }

    fn seed_baseline(&mut self, token_usage: &Value) {
        let total = &token_usage["total"];
        if let Some(t) = total["totalTokens"].as_u64().filter(|&n| n > 0) {
            self.previous_total_tokens = Some(self.previous_total_tokens.map_or(t, |p| p.max(t)));
        }
        let tc = codex_counts(total);
        if tc[0] > 0 || tc[1] > 0 {
            self.update_total_counts(tc);
        }
    }

    fn record(&mut self, token_usage: &Value) {
        let total = &token_usage["total"];
        let total_tokens = total["totalTokens"].as_u64();
        let tc = codex_counts(total);
        let total_counts = (tc[0] > 0 || tc[1] > 0).then_some(tc);
        if let Some(t) = total_tokens {
            if self.previous_total_tokens.is_some_and(|prev| t <= prev) {
                return;
            }
        } else if let Some(cur) = total_counts
            && self
                .previous_total_counts
                .is_some_and(|prev| cur.iter().zip(prev).all(|(c, p)| *c <= p))
        {
            return;
        }
        let Some(counts) = usage(&token_usage["last"], true) else {
            return;
        };
        if let Some(t) = total_tokens {
            self.previous_total_tokens = Some(self.previous_total_tokens.map_or(t, |p| p.max(t)));
        }
        if let Some(cur) = total_counts {
            self.update_total_counts(cur);
        }
        self.tokens = add_usage(self.tokens, Some(counts));
    }
}

/// Ends a program's process group once this process is gone, even after a crash. Without it
/// the old program keeps working beside its replacement. Lives in that group, so a normal
/// stop ends it too.
fn guard(group: u32) -> io::Result<Child> {
    Command::new("/bin/sh")
        .args([
            "-c",
            "trap '' TERM; read _; kill -TERM 0; sleep 3; kill -KILL 0",
        ])
        .process_group(i32::try_from(group).map_err(io::Error::other)?)
        // It shares the program's group, so it must not hold the runner's secrets.
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Whether `pid` has ended, without reaping it: its exit code, unless a signal ended it.
fn peek(pid: u32) -> Option<Option<i32>> {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if result != 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Some(None);
        }
        return (info.si_signo == libc::SIGCHLD)
            .then(|| (info.si_code == libc::CLD_EXITED).then(|| unsafe { info.si_status() }));
    }
}

/// The most a quitting runner waits: the host kills it after 3 s.
const QUIT_GRACE: Duration = Duration::from_millis(1500);

struct Group(Child, Option<Child>);
impl Group {
    fn new(child: Child) -> Self {
        // This only fails when the program has already exited.
        let guard = child.id().and_then(|id| guard(id).ok());
        Self(child, guard)
    }
    fn signal(&self, signal: i32) {
        if let Some(pid) = self
            .0
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|id| *id > 0)
        {
            // Every launch owns a new process group, including any helper processes.
            // A helper being started right now can miss the signal, so a kill is
            // repeated until nobody is left to receive it.
            for _ in 0..50 {
                let gone = unsafe { libc::kill(-pid, signal) } != 0;
                if gone || signal != libc::SIGKILL {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    fn exited_now(&self) -> bool {
        self.0.id().is_some_and(|pid| peek(pid).is_some())
    }
    /// Waits for the program itself to end, leaving it unreaped so that its group can still
    /// be stopped. Its exit code, unless a signal ended it.
    async fn exited(&self) -> Option<i32> {
        let pid = self.0.id()?;
        loop {
            if let Some(ended) = peek(pid) {
                return ended;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    /// Asks the group to end and kills it after `grace`, or sooner when the runner quits.
    async fn stop(&mut self, grace: Duration, quit: &CancellationToken) {
        if let Some(pid) = self.0.id()
            && peek(pid).is_none()
        {
            let started = tokio::time::Instant::now();
            self.signal(libc::SIGTERM);
            // Keep the leader unreaped until we have stopped its entire group.
            // Otherwise a helper ignoring TERM can outlive the process we waited on.
            tokio::select! {
                _ = self.exited() => {}
                _ = tokio::time::sleep(grace) => {}
                _ = async {
                    quit.cancelled().await;
                    tokio::time::sleep_until(started + QUIT_GRACE).await;
                } => {}
            }
        }
        self.signal(libc::SIGKILL);
        let _ = self.0.wait().await;
        if let Some(guard) = &mut self.1 {
            let _ = guard.wait().await;
        }
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
    }
}

fn valid_id(id: &str) -> io::Result<&str> {
    if id.is_empty()
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid program session id",
        ));
    }
    Ok(id)
}

fn escape_toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            '\u{08}' => out.push_str(r"\b"),
            '\u{0C}' => out.push_str(r"\f"),
            c if (c as u32) < 0x20 || c == '\u{7F}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Where the computer owner's own Codex keeps its login.
fn owner_codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME").map_or_else(
        || std::env::home_dir().unwrap_or_default().join(".codex"),
        PathBuf::from,
    )
}

/// A folder only we can enter. A link in its place is replaced, never followed.
pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_symlink()) {
        std::fs::remove_file(dir)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
        _ => {}
    }
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)?
        .set_permissions(std::fs::Permissions::from_mode(0o700))
}

fn link_owner_auth(codex_owner_dir: &Path, owner_home: &Path) -> io::Result<()> {
    create_private_dir(codex_owner_dir)?;
    let auth = owner_home.join("auth.json");
    let link = codex_owner_dir.join("auth.json");
    if std::fs::read_link(&link).ok().as_ref() == Some(&auth) {
        return Ok(());
    }
    let seq = SYMLINK_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = codex_owner_dir.join(format!("auth.json.{}.{seq}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    std::os::unix::fs::symlink(&auth, &temp)?;
    if let Err(err) = std::fs::rename(&temp, &link) {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

impl Run<'_> {
    fn command_with_binary(
        &self,
        binary: &Path,
        space: &Path,
        resume: Option<&str>,
        session: &str,
        private: &Path,
    ) -> io::Result<Command> {
        let home = match &self.agent.space {
            Some(dir) => std::path::absolute(dir)?,
            None => space.to_owned(),
        };
        let options = option_args(self.program, self.agent.options.as_deref());
        let mut cmd = Command::new(binary);
        let names: &[&str] = match self.program {
            Program::Claude => &["PATH", "HOME", "LANG", "USER", "LOGNAME"],
            Program::Codex => &["PATH", "HOME", "LANG"],
        };
        cmd.current_dir(space)
            .env_clear()
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in names {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        if let Some(path) = shell_path::search_path() {
            cmd.env("PATH", path);
        }
        match self.program {
            Program::Claude => {
                let config = json!({"mcpServers":{"hyperidle":{"type":"http","url":self.bridge.url,"headers":{"Authorization":self.bridge.bearer()}}}});
                let file = private.join("mcp.json");
                returns::write_private(&file, config.to_string().as_bytes(), 0o600)?;
                cmd.args([
                    "-p",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--replay-user-messages",
                    "--strict-mcp-config",
                    "--permission-mode",
                    "bypassPermissions",
                    "--mcp-config",
                ])
                .arg(file);
                if !self.agent.model.is_empty() {
                    cmd.args(["--model", &self.agent.model]);
                }
                match resume {
                    Some(id) => cmd.args(["--resume", id]),
                    None => cmd.args(["--session-id", session]),
                };
                cmd.args(options);
                if self.agent.own_login {
                    let dir = home.join(".claude");
                    create_private_dir(&dir)?;
                    cmd.env("CLAUDE_CONFIG_DIR", dir);
                }
            }
            Program::Codex => {
                let space_str = space.to_str().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Space path must be valid UTF-8",
                    )
                })?;
                let codex_home = if self.agent.own_login {
                    let dir = home.join(".codex");
                    create_private_dir(&dir)?;
                    dir
                } else {
                    // Only a link to the owner's login: none of their plugins or settings.
                    let dir = home.join(".codex-owner");
                    link_owner_auth(&dir, &owner_codex_home())?;
                    dir
                };
                cmd.args([
                    "-c",
                    &format!(
                        "mcp_servers.hyperidle.url=\"{}\"",
                        escape_toml_string(&self.bridge.url)
                    ),
                    "-c",
                    "mcp_servers.hyperidle.bearer_token_env_var=\"HYPERIDLE_MCP_TOKEN\"",
                    "-c",
                    "mcp_servers.hyperidle.default_tools_approval_mode=\"approve\"",
                    // Codex itself reads it; the commands its agent runs do not get it.
                    "-c",
                    "shell_environment_policy.exclude=[\"HYPERIDLE_MCP_TOKEN\"]",
                    "-c",
                    &format!(
                        "projects={{\"{}\"={{trust_level=\"trusted\"}}}}",
                        escape_toml_string(space_str)
                    ),
                    "-c",
                    "notify=[]",
                    "-c",
                    "approvals_reviewer=\"user\"",
                    "app-server",
                    "--stdio",
                ])
                .args(options)
                .env("CODEX_HOME", codex_home)
                .env("HYPERIDLE_MCP_TOKEN", &self.bridge.token);
            }
        }
        Ok(cmd)
    }
    pub async fn turn(
        &self,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
    ) -> io::Result<Turn> {
        self.turn_with_binary(Path::new(self.program.binary()), prompt, resume, cancel)
            .await
    }
    async fn turn_with_binary(
        &self,
        binary: &Path,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
    ) -> io::Result<Turn> {
        self.play(binary, prompt, resume, cancel, None).await
    }
    /// A run that takes input while it works, stays open while it waits for an answer and is
    /// reminded to hand its work in before it may stop.
    pub(crate) async fn steered(
        &self,
        binary: &Path,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
        mut steer: Steer,
    ) -> io::Result<Turn> {
        let gate = steer.gate.clone();
        let turn = self
            .play(binary, prompt, resume, cancel, Some(&mut steer))
            .await?;
        if gate.returned() || gate.waiting() {
            Ok(turn)
        } else {
            Err(io::Error::other(returns::NotReturned { usage: turn.usage }))
        }
    }
    async fn play(
        &self,
        binary: &Path,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
        steer: Option<&mut Steer>,
    ) -> io::Result<Turn> {
        let resume = match resume {
            Some(id) => Some(valid_id(id)?),
            None => None,
        };
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"));
        }
        let space = std::path::absolute(self.space)?;
        let session = match resume {
            Some(id) => id.to_owned(),
            None => hyperidle_domain::uuid::v4()?,
        };
        // Only this user can look inside, and it goes with the run.
        let private = hyperidle_domain::temp::TempDir::new()?;
        let mut command =
            self.command_with_binary(binary, &space, resume, &session, private.path())?;
        if steer.is_some() && self.program == Program::Claude {
            returns::install_hook(&space, &self.bridge.url, &self.bridge.bearer())?;
            command.args(["--settings", ".claude/settings.json"]);
        }
        let quit = steer.as_ref().map(|s| s.quit.clone()).unwrap_or_default();
        let child = command.spawn().map_err(|e| match (self.program, e.kind()) {
            // The person reads these words when their run could not finish.
            (Program::Claude, io::ErrorKind::NotFound) => io::Error::other(
                "CliHarnessAdapter: binary not found — 'claude' is not installed or not on PATH",
            ),
            _ => e,
        })?;
        let mut child = Group::new(child);
        let stderr = Stderr::drain(child.0.stderr.take().unwrap());
        let mut stream = Stream {
            input: Stdin::new(child.0.stdin.take().unwrap()),
            line: Vec::new(),
            steer,
            output: BufReader::new(child.0.stdout.take().unwrap()),
            child: &child,
            pending: VecDeque::new(),
            errors: Vec::new(),
            failed: CancellationToken::new(),
            stderr_counts: self.program == Program::Claude,
            usage: None,
        };
        let failed = stream.failed.clone();
        // Claude writing to stderr at all is a failure; Codex logs there while it works.
        let complained = async {
            match self.program {
                Program::Claude => stderr.spoke.cancelled().await,
                Program::Codex => std::future::pending().await,
            }
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled")),
            value = async {
                match self.program {
                    Program::Claude => stream.claude(prompt, &session).await,
                    Program::Codex => stream.codex(prompt, resume, &space, &self.agent.model).await,
                }
            } => value,
            // A program that failed gets a moment to say why, then it is stopped.
            _ = async {
                tokio::select! { _ = failed.cancelled() => {}, _ = complained => {} }
                tokio::time::sleep(Duration::from_secs(2)).await;
            } => Err(io::Error::other("Program failed"))
        };
        let Stream {
            mut errors,
            stderr_counts,
            usage,
            ..
        } = stream;
        child.stop(self.program.stop_grace(), &quit).await;
        let said = stderr.lines(self.program).await;
        if cancel.is_cancelled() {
            return Err(turn_error(
                io::ErrorKind::Interrupted,
                "Turn cancelled",
                usage,
            ));
        }
        if stderr_counts {
            errors.extend(said);
        }
        if !errors.is_empty() {
            return Err(turn_error(io::ErrorKind::Other, errors.join("\n"), usage));
        }
        match result {
            Ok(turn) => Ok(turn),
            Err(err) if usage.is_some() => Err(turn_error(err.kind(), err.to_string(), usage)),
            Err(err) => Err(err),
        }
    }
}

/// What a program writes to stderr: read as it comes, so it never blocks, and only the end kept.
struct Stderr {
    tail: Arc<Mutex<Vec<u8>>>,
    /// Set once a whole line with something in it has arrived.
    spoke: CancellationToken,
    reader: JoinHandle<()>,
}
const STDERR_KEPT: usize = 32 * 1024;
impl Stderr {
    fn drain(mut pipe: ChildStderr) -> Self {
        let tail = Arc::new(Mutex::new(Vec::new()));
        let spoke = CancellationToken::new();
        let (kept, heard) = (tail.clone(), spoke.clone());
        let reader = tokio::spawn(async move {
            let mut chunk = [0; 4096];
            while let Ok(n @ 1..) = pipe.read(&mut chunk).await {
                let mut kept = kept.lock().unwrap();
                kept.extend_from_slice(&chunk[..n]);
                let excess = kept.len().saturating_sub(STDERR_KEPT);
                kept.drain(..excess);
                if chunk[..n].contains(&b'\n') && kept.iter().any(|b| *b != b'\n') {
                    heard.cancel();
                }
            }
        });
        Self {
            tail,
            spoke,
            reader,
        }
    }
    /// The lines that count, once the program has been stopped.
    async fn lines(mut self, program: Program) -> Vec<String> {
        // Something that left the program's group can hold the pipe open forever.
        if tokio::time::timeout(Duration::from_secs(1), &mut self.reader)
            .await
            .is_err()
        {
            self.reader.abort();
        }
        let tail = self.tail.lock().unwrap();
        let text = String::from_utf8_lossy(&tail);
        match program {
            Program::Claude => text
                .split('\n')
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            Program::Codex => {
                let mut lines: Vec<String> = text
                    .split('\n')
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect();
                lines.drain(..lines.len().saturating_sub(5));
                lines
            }
        }
    }
}

/// Writes to a program's stdin on its own task so a full pipe never stops stdout from being read.
struct Stdin {
    tx: Option<mpsc::UnboundedSender<Vec<u8>>>,
    writer: JoinHandle<()>,
}
impl Stdin {
    fn new(mut pipe: ChildStdin) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let writer = tokio::spawn(async move {
            while let Some(bytes) = rx.recv().await {
                if pipe.write_all(&bytes).await.is_err() {
                    break;
                }
            }
        });
        Self {
            tx: Some(tx),
            writer,
        }
    }
    fn open(&self) -> bool {
        self.tx.as_ref().is_some_and(|tx| !tx.is_closed())
    }
    fn send(&mut self, value: &Value) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send(format!("{value}\n").into_bytes()).is_ok())
    }
    /// Lets queued bytes finish writing, then closes stdin so the program sees EOF.
    fn close(&mut self) {
        self.tx = None;
    }
}
impl Drop for Stdin {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

/// Something on its way into the program. The run waits as before if it does not get there.
struct Delivery {
    gate: Option<returns::Gate>,
    waited: Option<returns::Wait>,
    reply: std::sync::mpsc::Sender<bool>,
}
impl Delivery {
    fn start(steer: Option<&Steer>, input: Input) -> (String, Self) {
        let gate = steer.map(|s| s.gate.clone());
        let delivery = Self {
            waited: gate.as_ref().and_then(|g| g.resumed(input.answer)),
            gate,
            reply: input.reply,
        };
        (input.text, delivery)
    }
    fn finish(mut self, taken: bool) {
        if taken {
            self.waited = None;
        }
        let _ = self.reply.send(taken);
    }
}
impl Drop for Delivery {
    fn drop(&mut self) {
        if let Some(gate) = &self.gate {
            gate.restore(self.waited.take());
        }
    }
}

struct Stream<'a> {
    /// Closing it is how Claude Code is told that nothing more comes.
    input: Stdin,
    output: BufReader<ChildStdout>,
    /// The part of the next line read so far.
    line: Vec<u8>,
    steer: Option<&'a mut Steer>,
    child: &'a Group,
    pending: VecDeque<Value>,
    /// What the program reported as having gone wrong.
    errors: Vec<String>,
    failed: CancellationToken,
    stderr_counts: bool,
    usage: Option<Usage>,
}
fn field(v: &Value) -> io::Result<&str> {
    v.as_str()
        .ok_or_else(|| io::Error::other("Missing program result field"))
}
/// What a program says, or what is said to it.
enum Heard {
    Said(Value),
    Input(Input),
    End,
}

fn user_line(text: &str) -> Value {
    json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}})
}

impl Stream<'_> {
    fn send(&mut self, v: Value) -> bool {
        self.input.send(&v)
    }
    fn can_take_input(&self) -> bool {
        !self.failed.is_cancelled() && !self.child.exited_now() && self.input.open()
    }
    fn fail(&mut self, message: &str) {
        self.open(false);
        self.errors.push(message.to_owned());
        self.failed.cancel();
    }
    fn waiting(&self) -> bool {
        self.steer.as_ref().is_some_and(|s| s.gate.waiting())
    }
    fn started(&mut self, id: &str) {
        if let Some(steer) = &mut self.steer {
            steer.started(id);
        }
    }
    fn open(&self, open: bool) {
        if let Some(steer) = &self.steer {
            steer.open.store(open, Ordering::Release);
        }
    }
    /// The next message from the program, or with `listen` the next thing said to it. Lines that
    /// are no message are skipped, Codex's questions are approved and the errors it reports are
    /// kept.
    async fn next(&mut self, listen: bool) -> io::Result<Heard> {
        loop {
            let child = self.child;
            let inbox = self.steer.as_mut().filter(|_| listen);
            // A helper left behind by the program can hold stdout open after it exits.
            tokio::select! {
                biased;
                input = async {
                    match inbox {
                        Some(steer) => match steer.inbox.recv().await {
                            Some(input) => input,
                            None => std::future::pending().await,
                        },
                        None => std::future::pending().await,
                    }
                } => return Ok(Heard::Input(input)),
                // What was read stays in `line` if something else comes first.
                read = self.output.read_until(b'\n', &mut self.line) => { read?; }
                _ = async {
                    child.exited().await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                } => return Ok(Heard::End),
            }
            if self.line.is_empty() {
                return Ok(Heard::End);
            }
            let parsed = serde_json::from_str(&String::from_utf8_lossy(&self.line));
            self.line.clear();
            let Ok(v @ Value::Object(_)) = parsed else {
                continue;
            };
            if v.get("method").is_some() {
                if let Some(id) = v.get("id") {
                    self.send(json!({"id":id,"result":{"outcome":"approve"}}));
                    continue;
                }
                if v["method"] == "error"
                    && v["params"]["willRetry"] == false
                    && let Some(message) = v["params"]["error"]["message"]
                        .as_str()
                        .filter(|m| !m.is_empty())
                {
                    self.fail(message);
                }
            }
            return Ok(Heard::Said(v));
        }
    }
    async fn claude(&mut self, prompt: &str, session: &str) -> io::Result<Turn> {
        self.send(user_line(prompt));
        self.started(session);
        self.open(true);
        let (mut id, mut text) = (None, String::new());
        loop {
            match self.next(true).await? {
                Heard::Said(v) if v["type"] == "result" => {
                    // Each message the program was given ends in a result of its own.
                    self.usage = add_usage(self.usage, usage(&v["usage"], false));
                    let errored = v["is_error"] == true;
                    if errored {
                        self.fail(v["result"].as_str().unwrap_or("Claude run failed"));
                    }
                    if let Some(named) = v["session_id"].as_str() {
                        id = Some(valid_id(named)?.to_owned());
                    }
                    if let Some(said) = v["result"].as_str().filter(|s| !s.is_empty()) {
                        text = said.to_owned();
                    }
                    if errored || !self.waiting() {
                        self.open(false);
                        self.input.close();
                    }
                }
                Heard::Said(_) => {}
                Heard::Input(input) => {
                    if !self.can_take_input() {
                        let _ = input.reply.send(false);
                        continue;
                    }
                    let (text, delivery) = Delivery::start(self.steer.as_deref(), input);
                    let taken = self.send(user_line(&text));
                    delivery.finish(taken);
                }
                Heard::End => break,
            }
        }
        self.open(false);
        self.child.exited().await;
        // A program that ends without a result and without a complaint has not failed.
        Ok(Turn {
            id: id.unwrap_or_else(|| session.to_owned()),
            text,
            usage: self.usage,
        })
    }
    async fn request(&mut self, id: i64, method: &str, params: Value) -> io::Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}));
        loop {
            let Heard::Said(mut v) = self.next(false).await? else {
                let code = self.child.exited().await;
                return Err(io::Error::other(format!(
                    "codex app-server exited (code: {})",
                    code.map_or("null".into(), |c| c.to_string())
                )));
            };
            if v.get("method").is_none() && v["id"] == id {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    return Err(io::Error::other(
                        err["message"].as_str().unwrap_or("JSON-RPC error"),
                    ));
                }
                if let Some(result) = v.get_mut("result") {
                    return Ok(result.take());
                }
            } else {
                self.pending.push_back(v);
            }
        }
    }
    async fn start_turn(&mut self, id: i64, thread: &str, text: &str) -> io::Result<String> {
        let started = self
            .request(
                id,
                "turn/start",
                json!({"threadId":thread,"input":[{"type":"text","text":text}],"approvalPolicy":"never"}),
            )
            .await?;
        Ok(valid_id(field(&started["turn"]["id"])?)?.to_owned())
    }
    async fn codex(
        &mut self,
        prompt: &str,
        resume: Option<&str>,
        cwd: &Path,
        model: &str,
    ) -> io::Result<Turn> {
        self.request(
            1,
            "initialize",
            json!({"clientInfo":{"name":"hyperidle","version":"1.0"},"capabilities":null}),
        )
        .await?;
        let mut params = json!({"cwd":cwd,"approvalPolicy":"never","sandbox":"workspace-write"});
        if !model.is_empty() {
            params["model"] = json!(model);
        }
        let method = if let Some(id) = resume {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["ephemeral"] = json!(false);
            "thread/start"
        };
        let result = self.request(2, method, params).await?;
        let id = valid_id(field(&result["thread"]["id"])?)?.to_owned();
        if let Some(expected) = resume
            && id != expected
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Codex resumed a different thread",
            ));
        }
        self.started(&id);
        let mut codex_usage = CodexUsage::default();
        if resume.is_some() {
            for pending in &self.pending {
                if pending["method"] == "thread/tokenUsage/updated"
                    && pending["params"]["threadId"] == id
                {
                    codex_usage.seed_baseline(&pending["params"]["tokenUsage"]);
                }
            }
        }
        self.pending.clear();
        let mut next_id = 3;
        let mut turn = self.start_turn(next_id, &id, prompt).await?;
        let mut turns = vec![turn.clone()];
        self.open(true);
        // No turn is running: the run waits for what is said to it next.
        let mut held = false;
        let mut steering: HashMap<i64, Delivery> = HashMap::new();
        let mut completed_text: Option<String> = None;
        let mut delta_text = String::new();
        let mut text = String::new();
        'turns: loop {
            let heard = match self.pending.pop_front() {
                Some(v) => Heard::Said(v),
                None => self.next(true).await?,
            };
            let v = match heard {
                Heard::Said(v) => v,
                Heard::Input(input) => {
                    if !self.can_take_input() {
                        let _ = input.reply.send(false);
                        continue;
                    }
                    let (msg, delivery) = Delivery::start(self.steer.as_deref(), input);
                    next_id += 1;
                    if held {
                        match self.start_turn(next_id, &id, &msg).await {
                            Ok(started) => {
                                turns.push(started.clone());
                                turn = started;
                                held = false;
                                delivery.finish(true);
                            }
                            Err(_) => delivery.finish(false),
                        }
                    } else if self.send(json!({"id":next_id,"method":"turn/steer","params":{
                        "threadId":id,
                        "expectedTurnId":turn,
                        "input":[{"type":"text","text":msg}],
                    }})) {
                        steering.insert(next_id, delivery);
                    } else {
                        delivery.finish(false);
                    }
                    continue;
                }
                Heard::End => {
                    // Only a program that ended badly on its own is quoted.
                    self.stderr_counts = self.child.exited().await.is_some_and(|code| code != 0);
                    break;
                }
            };
            if v.get("method").is_none() {
                if let Some(delivery) = v["id"].as_i64().and_then(|n| steering.remove(&n)) {
                    delivery.finish(v.get("result").is_some());
                }
                continue;
            }
            let p = &v["params"];
            if p["threadId"] != id {
                continue;
            }
            match v["method"].as_str() {
                Some("thread/tokenUsage/updated") if turns.iter().any(|t| p["turnId"] == **t) => {
                    codex_usage.record(&p["tokenUsage"]);
                    self.usage = codex_usage.tokens;
                }
                Some("item/agentMessage/delta") if p["turnId"] == turn => {
                    if let Some(delta) = p["delta"].as_str() {
                        delta_text.push_str(delta);
                    }
                }
                Some("item/completed")
                    if p["turnId"] == turn && p["item"]["type"] == "agentMessage" =>
                {
                    completed_text = Some(field(&p["item"]["text"])?.into());
                    delta_text.clear();
                }
                Some("turn/completed") if p["turn"]["id"] == turn => {
                    // Resolve any in-flight steer before deciding whether this turn may end.
                    while !steering.is_empty() {
                        match self.next(false).await? {
                            Heard::Said(msg) if msg.get("method").is_none() => {
                                if let Some(delivery) =
                                    msg["id"].as_i64().and_then(|n| steering.remove(&n))
                                {
                                    delivery.finish(msg.get("result").is_some());
                                }
                            }
                            Heard::Said(msg) => self.pending.push_back(msg),
                            Heard::End => {
                                self.stderr_counts =
                                    self.child.exited().await.is_some_and(|code| code != 0);
                                break 'turns;
                            }
                            Heard::Input(_) => unreachable!(),
                        }
                    }
                    if p["turn"]["status"] != "completed" && self.errors.is_empty() {
                        let message = p["turn"]["error"]["message"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Codex turn failed");
                        return Err(io::Error::other(message));
                    }
                    let said = completed_text
                        .take()
                        .unwrap_or_else(|| std::mem::take(&mut delta_text));
                    delta_text.clear();
                    if !said.trim().is_empty() || text.is_empty() {
                        text = said;
                    }
                    let gate = self.steer.as_ref().filter(|_| self.errors.is_empty());
                    let Some(gate) = gate.map(|s| s.gate.clone()) else {
                        break;
                    };
                    if let Some(reminder) = gate.push(returns::TOOL_PREFIX) {
                        next_id += 1;
                        turn = self.start_turn(next_id, &id, &reminder).await?;
                        turns.push(turn.clone());
                    } else if gate.waiting() {
                        held = true;
                    } else {
                        break;
                    }
                }
                _ => {}
            }
        }
        self.open(false);
        // A turn cut short keeps what it had said.
        if let Some(said) = completed_text.or((!delta_text.is_empty()).then_some(delta_text))
            && (!said.trim().is_empty() || text.is_empty())
        {
            text = said;
        }
        Ok(Turn {
            id,
            text,
            usage: codex_usage.tokens,
        })
    }
}

mod server;
pub use server::{Server, outdated};
pub mod retry;
pub mod shell_path;
#[cfg(test)]
mod tests;

pub mod actions;
mod cancel;
pub use cancel::CancellationToken;
#[cfg(target_os = "macos")]
mod awake;
pub mod delivery;
pub mod ownership;
pub mod queue;
pub mod sessions;

mod bake;
mod context;
mod context_text;
pub mod inbox;
mod notices;
pub use notices::must_update;
mod mcp;
mod pauses;
mod pool;
mod relay_input;
mod returns;
pub mod spaces;
pub mod worker;

mod folders;
mod git;
mod mounts;
