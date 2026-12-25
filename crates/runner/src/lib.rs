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
    ffi::OsString,
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::TcpListener,
    process::{Child, ChildStdin, ChildStdout, Command},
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
pub struct Run<'a> {
    pub program: Program,
    pub space: &'a Path,
    pub bridge: &'a Bridge,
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
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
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
    async fn stop_with_grace(&mut self, grace: Duration) {
        self.signal(libc::SIGTERM);
        let Some(pid) = self.0.id() else { return };
        // Keep the leader unreaped until we have stopped its entire group.
        // Otherwise a helper ignoring TERM can outlive the process we waited on.
        let until = tokio::time::Instant::now() + grace;
        while tokio::time::Instant::now() < until {
            {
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
                    break;
                }
                if info.si_signo == libc::SIGCHLD {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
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

fn resolve_owner_codex_home(
    codex_home: Option<OsString>,
    home: Option<OsString>,
) -> io::Result<PathBuf> {
    let owner = match codex_home.filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            let home_dir = home.filter(|v| !v.is_empty()).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "CODEX_HOME or HOME is not set")
            })?;
            PathBuf::from(home_dir).join(".codex")
        }
    };
    std::path::absolute(owner)
}

fn link_owner_auth(codex_owner_dir: &Path, owner_home: &Path) -> io::Result<()> {
    std::fs::create_dir_all(codex_owner_dir)?;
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
    ) -> io::Result<Command> {
        let mut cmd = match self.program {
            Program::Claude => {
                let mut c = Command::new(binary);
                let config = json!({"mcpServers":{"hyperidle":{"type":"http","url":self.bridge.url,"headers":{"Authorization":format!("Bearer {}",self.bridge.token)}}}});
                c.args([
                    "-p",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--strict-mcp-config",
                    "--mcp-config",
                    &config.to_string(),
                    "--allowedTools",
                    "mcp__hyperidle",
                    "Read(./knowledge/**)",
                    "Edit(./knowledge/**)",
                    "Write(./knowledge/**)",
                    "Read(./context/**)",
                    "Read(./work/**)",
                    "Edit(./work/**)",
                    "Write(./work/**)",
                    "Glob",
                    "Grep",
                    "--permission-mode",
                    "dontAsk",
                    "--setting-sources",
                    "",
                ]);
                if let Some(id) = resume {
                    c.args(["--resume", id]);
                }
                c
            }
            Program::Codex => {
                let space_str = space.to_str().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Space path must be valid UTF-8",
                    )
                })?;
                let home = space.join(".codex-owner");
                let owner = resolve_owner_codex_home(
                    std::env::var_os("CODEX_HOME"),
                    std::env::var_os("HOME"),
                )?;
                link_owner_auth(&home, &owner)?;
                let mut c = Command::new(binary);
                c.args([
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
                ]);
                c
            }
        };
        cmd.current_dir(space)
            .env_clear()
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in ["HOME", "PATH", "LANG", "TMPDIR", "USER", "LOGNAME"] {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        // Finder supplies only system directories. Keep explicit PATH entries first.
        #[cfg(target_os = "macos")]
        {
            let mut path = std::env::var_os("PATH")
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
            if let Some(home) = std::env::var_os("HOME")
                .filter(|h| Path::new(h).is_absolute() && !h.as_encoded_bytes().contains(&b':'))
            {
                path.push(":");
                path.push(PathBuf::from(home).join(".local/bin"));
            }
            path.push(":/opt/homebrew/bin:/usr/local/bin");
            cmd.env("PATH", path);
        }
        if matches!(self.program, Program::Codex) {
            cmd.env("CODEX_HOME", space.join(".codex-owner"))
                .env("HYPERIDLE_MCP_TOKEN", &self.bridge.token);
        }
        Ok(cmd)
    }
    pub async fn turn(
        &self,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
    ) -> io::Result<Turn> {
        let bin = match self.program {
            Program::Claude => "claude",
            Program::Codex => "codex",
        };
        self.turn_with_binary(Path::new(bin), prompt, resume, cancel)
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
        let space = std::path::absolute(self.space)?;
        let mut child = Group::new(self.command_with_binary(binary, &space, resume)?.spawn()?);
        let mut stream = Stream {
            input: child.0.stdin.take().unwrap(),
            output: BufReader::new(child.0.stdout.take().unwrap()).lines(),
            pending: VecDeque::new(),
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled")),
            value = async {
                match self.program {
                    Program::Claude => stream.claude(prompt).await,
                    Program::Codex => stream.codex(prompt, resume, &space).await,
                }
            } => value
        };
        drop(stream);
        child.stop().await;
        result
    }
}
struct Stream {
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    pending: VecDeque<Value>,
}
fn field(v: &Value) -> io::Result<&str> {
    v.as_str()
        .ok_or_else(|| io::Error::other("Missing program result field"))
}
impl Stream {
    async fn send(&mut self, v: Value) -> io::Result<()> {
        self.input.write_all(format!("{v}\n").as_bytes()).await
    }
    async fn read_line(&mut self) -> io::Result<Value> {
        loop {
            let line = self
                .output
                .next_line()
                .await?
                .ok_or_else(|| io::Error::other("Program ended before result"))?;
            if line.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&line)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            if !value.is_object() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Expected JSON object from program",
                ));
            }
            return Ok(value);
        }
    }
    async fn next_message(&mut self) -> io::Result<Value> {
        if let Some(v) = self.pending.pop_front() {
            return Ok(v);
        }
        self.read_line().await
    }
    async fn reject_server_request(&mut self, id: &Value) -> io::Result<()> {
        self.send(json!({
            "id": id,
            "error": {
                "code": -32601,
                "message": "Unsupported server request",
            }
        }))
        .await
    }
    async fn claude(&mut self, prompt: &str) -> io::Result<Turn> {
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
        loop {
            let v = self.read_line().await?;
            if v["type"] == "result" {
                let is_error = v["is_error"] == true
                    || v["subtype"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("error"));
                if is_error {
                    let message = v["result"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Claude turn failed");
                    return Err(io::Error::other(message));
                }
                return Ok(Turn {
                    id: valid_id(field(&v["session_id"])?)?.into(),
                    text: field(&v["result"])?.into(),
                    usage: usage(&v["usage"], false),
                });
            }
        }
    }
    async fn request(&mut self, id: i32, method: &str, params: Value) -> io::Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let v = self.read_line().await?;
            if v.get("method").is_some() {
                if let Some(req_id) = v.get("id").filter(|req_id| !req_id.is_null()) {
                    self.reject_server_request(req_id).await?;
                } else {
                    self.pending.push_back(v);
                }
                continue;
            }
            if v["id"] == id {
                if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                    let message = err["message"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|m| format!("{method} failed: {m}"))
                        .unwrap_or_else(|| format!("{method} failed"));
                    return Err(io::Error::other(message));
                }
                return v
                    .get("result")
                    .cloned()
                    .ok_or_else(|| io::Error::other(format!("{method} failed")));
            }
        }
    }
    async fn codex(&mut self, prompt: &str, resume: Option<&str>, cwd: &Path) -> io::Result<Turn> {
        self.request(
            1,
            "initialize",
            json!({"clientInfo":{"name":"hyperidle","version":"1.0"},"capabilities":null}),
        )
        .await?;
        self.send(json!({"method":"initialized"})).await?;
        let mut params = json!({"cwd":cwd,"approvalPolicy":"never","sandbox":"workspace-write"});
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
                json!({"threadId":id,"input":[{"type":"text","text":prompt}]}),
            )
            .await?;
        let turn = valid_id(field(&started["turn"]["id"])?)?.to_owned();
        let mut completed_text: Option<String> = None;
        let mut delta_text = String::new();
        let mut last_error: Option<String> = None;
        loop {
            let v = match self.next_message().await {
                Ok(v) => v,
                Err(err) => {
                    if let Some(msg) = last_error {
                        return Err(io::Error::other(msg));
                    }
                    return Err(err);
                }
            };
            if v.get("method").is_some()
                && let Some(req_id) = v.get("id").filter(|req_id| !req_id.is_null())
            {
                self.reject_server_request(req_id).await?;
                continue;
            }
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
                Some("error")
                    if (p["turnId"].is_null() || p["turnId"] == turn)
                        && p["willRetry"] == false =>
                {
                    let msg = p["error"]["message"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Codex turn failed");
                    last_error = Some(msg.to_owned());
                }
                Some("turn/completed") if p["turn"]["id"] == turn => {
                    if p["turn"]["status"] != "completed" {
                        let message = p["turn"]["error"]["message"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .or(last_error.as_deref())
                            .unwrap_or("Codex turn failed");
                        return Err(io::Error::other(message));
                    }
                    if let Some(err) = last_error {
                        return Err(io::Error::other(err));
                    }
                    return Ok(Turn {
                        id,
                        text: completed_text.unwrap_or(delta_text),
                        usage: codex_usage.tokens,
                    });
                }
                _ => {}
            }
        }
    }
}

mod server;
pub use server::Server;
pub mod retry;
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
