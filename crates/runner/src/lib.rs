//! One program turn in a runner-owned space. A bridge lives across resumed turns.
use rmcp::{
    ServerHandler,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

static SYMLINK_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct Bridge {
    url: String,
    token: String,
    cancel: CancellationToken,
    server: JoinHandle<io::Result<()>>,
}
impl Bridge {
    pub async fn start<H: ServerHandler + Clone>(handler: H) -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|_| io::Error::other("session randomness unavailable"))?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let path = format!("/api/mcp/{token}");
        let url = format!("http://{}{path}", listener.local_addr()?);
        let cancel = CancellationToken::new();
        let config =
            StreamableHttpServerConfig::default().with_cancellation_token(cancel.child_token());
        let svc = StreamableHttpService::<H, LocalSessionManager>::new(
            move || Ok(handler.clone()),
            Default::default(),
            config,
        );
        let app = axum::Router::new().route_service(&path, svc);
        let server = tokio::spawn(
            axum::serve(listener, app)
                .with_graceful_shutdown(cancel.clone().cancelled_owned())
                .into_future(),
        );
        Ok(Self {
            url,
            token,
            cancel,
            server,
        })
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
    fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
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

/// No program here can run this agent.
#[derive(Debug)]
pub(crate) struct Ineligible(String);
impl std::fmt::Display for Ineligible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Ineligible {}

fn ineligible(program: Program, reason: &str) -> io::Error {
    io::Error::other(Ineligible(format!(
        "No registered adapter matches harness type '{}' — {reason}. Sign in to an agent program on this computer (Agent programs on your page), or pick another under Runs on in the agent's Edit dialog.",
        program.harness()
    )))
}

fn on_path(binary: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = shell_path::search_path()
        .map(Into::into)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join(binary))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

fn not_installed(program: Program) -> io::Error {
    let other = match program {
        Program::Claude => Program::Codex,
        Program::Codex => Program::Claude,
    };
    let reason = if on_path(other.binary()) {
        format!(
            "no harness adapter of type \"{}\" is available (available: {})",
            program.harness(),
            other.harness()
        )
    } else {
        "no harness adapters are registered — no local harness was discovered on this host".into()
    };
    ineligible(program, &reason)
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
#[derive(Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: String,
    pub text: String,
    pub usage: Option<Value>,
}

fn usage(value: &Value, codex: bool) -> Option<Value> {
    let count = |snake: &str, camel: &str| {
        value[if codex { camel } else { snake }]
            .as_u64()
            .unwrap_or_default()
    };
    let input = count("input_tokens", "inputTokens");
    let output = count("output_tokens", "outputTokens");
    if input == 0 && output == 0 {
        return None;
    }
    let mut data = json!({"input":input,"output":output});
    for (key, n) in [
        (
            "cachedInput",
            count("cache_read_input_tokens", "cachedInputTokens"),
        ),
        (
            "cacheCreationInput",
            count("cache_creation_input_tokens", "cacheWriteInputTokens"),
        ),
    ] {
        if n > 0 {
            data[key] = json!(n);
        }
    }
    Some(data)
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
    tokens: Option<Value>,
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
        let sum = self.tokens.get_or_insert_with(|| json!({}));
        for (key, n) in counts.as_object().unwrap() {
            sum[key] = json!(
                sum[key]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(n.as_u64().unwrap_or(0))
            );
        }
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
    async fn stop(&mut self) {
        self.stop_with_grace(Duration::from_secs(3)).await;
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
    async fn stop_with_grace(&mut self, grace: Duration) {
        if let Some(pid) = self.0.id()
            && peek(pid).is_none()
        {
            self.signal(libc::SIGTERM);
            // Keep the leader unreaped until we have stopped its entire group.
            // Otherwise a helper ignoring TERM can outlive the process we waited on.
            let _ = tokio::time::timeout(grace, self.exited()).await;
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

fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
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
                let config = json!({"mcpServers":{"hyperidle":{"type":"http","url":self.bridge.url,"headers":{"Authorization":format!("Bearer {}",self.bridge.token)}}}});
                cmd.args([
                    "-p",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--strict-mcp-config",
                    "--mcp-config",
                    &config.to_string(),
                    "--permission-mode",
                    "bypassPermissions",
                ]);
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
        let resume = match resume {
            Some(id) => Some(valid_id(id)?),
            None => None,
        };
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"));
        }
        let provider = self.agent.model_provider.as_str();
        if !(provider.is_empty() || self.program == Program::Claude && provider == "anthropic") {
            return Err(ineligible(
                self.program,
                &format!(
                    "no harness adapter of type \"{}\" supports the required model providers ({provider})",
                    self.program.harness()
                ),
            ));
        }
        let space = std::path::absolute(self.space)?;
        let session = match resume {
            Some(id) => id.to_owned(),
            None => new_session_id()?,
        };
        let child = self
            .command_with_binary(binary, &space, resume, &session)?
            .spawn()
            .map_err(|err| {
                if err.kind() == io::ErrorKind::NotFound && space.is_dir() {
                    not_installed(self.program)
                } else {
                    err
                }
            })?;
        let mut child = Group::new(child);
        let stderr = Stderr::drain(child.0.stderr.take().unwrap());
        let mut stream = Stream {
            input: child.0.stdin.take().unwrap(),
            output: BufReader::new(child.0.stdout.take().unwrap()),
            child: &child,
            pending: VecDeque::new(),
            errors: Vec::new(),
            failed: CancellationToken::new(),
            stderr_counts: self.program == Program::Claude,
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
            ..
        } = stream;
        child.stop().await;
        let said = stderr.lines(self.program).await;
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"));
        }
        if stderr_counts {
            errors.extend(said);
        }
        if errors.is_empty() {
            result
        } else {
            Err(io::Error::other(errors.join("\n")))
        }
    }
}

fn new_session_id() -> io::Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|_| io::Error::other("session randomness unavailable"))?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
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

struct Stream<'a> {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    child: &'a Group,
    pending: VecDeque<Value>,
    /// What the program reported as having gone wrong.
    errors: Vec<String>,
    failed: CancellationToken,
    stderr_counts: bool,
}
fn field(v: &Value) -> io::Result<&str> {
    v.as_str()
        .ok_or_else(|| io::Error::other("Missing program result field"))
}
impl Stream<'_> {
    async fn send(&mut self, v: Value) -> io::Result<()> {
        match self.input.write_all(format!("{v}\n").as_bytes()).await {
            // The program is gone; what it left behind says why.
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            sent => sent,
        }
    }
    fn fail(&mut self, message: &str) {
        self.errors.push(message.to_owned());
        self.failed.cancel();
    }
    /// The next message, or `None` at the end of the output. Lines that are no message are
    /// skipped, Codex's questions are approved and the errors it reports are kept.
    async fn read(&mut self) -> io::Result<Option<Value>> {
        let mut line = Vec::new();
        loop {
            line.clear();
            // A helper left behind by the program can hold stdout open after it exits.
            let n = tokio::select! {
                biased;
                res = self.output.read_until(b'\n', &mut line) => res?,
                _ = async {
                    self.child.exited().await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                } => return Ok(None),
            };
            if n == 0 {
                return Ok(None);
            }
            let Ok(v @ Value::Object(_)) = serde_json::from_str(&String::from_utf8_lossy(&line))
            else {
                continue;
            };
            if v.get("method").is_some() {
                if let Some(id) = v.get("id") {
                    self.send(json!({"id":id,"result":{"outcome":"approve"}}))
                        .await?;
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
            return Ok(Some(v));
        }
    }
    async fn claude(&mut self, prompt: &str, session: &str) -> io::Result<Turn> {
        self.send(json!({"type":"user","message":{"role":"user","content":prompt}}))
            .await?;
        if let Err(err) = self.input.shutdown().await
            && !matches!(
                err.kind(),
                io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected
            )
        {
            return Err(err);
        }
        let mut result = None;
        while let Some(v) = self.read().await? {
            if v["type"] == "result" {
                if v["is_error"] == true {
                    self.fail(v["result"].as_str().unwrap_or("Claude run failed"));
                }
                if result.is_none() {
                    result = Some(v);
                }
            }
        }
        self.child.exited().await;
        // A program that ends without a result and without a complaint has not failed.
        let v = result.unwrap_or_default();
        let id = match v["session_id"].as_str() {
            Some(id) => valid_id(id)?,
            None => session,
        };
        Ok(Turn {
            id: id.into(),
            text: v["result"].as_str().unwrap_or_default().into(),
            usage: usage(&v["usage"], false),
        })
    }
    async fn request(&mut self, id: i32, method: &str, params: Value) -> io::Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let Some(mut v) = self.read().await? else {
                let code = self.child.exited().await;
                return Err(io::Error::other(format!(
                    "codex app-server exited (code: {})",
                    code.map_or("null".into(), |c| c.to_string())
                )));
            };
            if v.get("method").is_some() {
                self.pending.push_back(v);
            } else if v["id"] == id {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    return Err(io::Error::other(
                        err["message"].as_str().unwrap_or("JSON-RPC error"),
                    ));
                }
                if let Some(result) = v.get_mut("result") {
                    return Ok(result.take());
                }
            }
        }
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
        let started = self
            .request(
                3,
                "turn/start",
                json!({"threadId":id,"input":[{"type":"text","text":prompt}],"approvalPolicy":"never"}),
            )
            .await?;
        let turn = valid_id(field(&started["turn"]["id"])?)?.to_owned();
        let mut completed_text: Option<String> = None;
        let mut delta_text = String::new();
        loop {
            let v = match self.pending.pop_front() {
                Some(v) => v,
                None => match self.read().await? {
                    Some(v) => v,
                    None => {
                        // Only a program that ended badly on its own is quoted.
                        self.stderr_counts =
                            self.child.exited().await.is_some_and(|code| code != 0);
                        break;
                    }
                },
            };
            let p = &v["params"];
            if p["threadId"] != id {
                continue;
            }
            match v["method"].as_str() {
                Some("thread/tokenUsage/updated") if p["turnId"] == turn => {
                    codex_usage.record(&p["tokenUsage"]);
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
                    if p["turn"]["status"] != "completed" && self.errors.is_empty() {
                        let message = p["turn"]["error"]["message"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Codex turn failed");
                        return Err(io::Error::other(message));
                    }
                    break;
                }
                _ => {}
            }
        }
        Ok(Turn {
            id,
            text: completed_text.unwrap_or(delta_text),
            usage: codex_usage.tokens,
        })
    }
}

mod server;
pub use server::Server;
pub mod retry;
pub mod shell_path;
#[cfg(test)]
mod tests;

pub mod actions;
#[cfg(target_os = "macos")]
mod awake;
pub mod delivery;
pub mod ownership;
pub mod queue;
mod report_queue;
pub mod sessions;
pub mod transcript;

mod bake;
mod context;
mod context_text;
pub mod inbox;
mod relay_input;
mod returns;
pub mod spaces;
mod task_prompt;
pub mod worker;

mod folders;
mod git;
mod mounts;
