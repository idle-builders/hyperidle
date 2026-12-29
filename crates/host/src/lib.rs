//! Own a local profile independently of any open window.
mod log_file;

use hyperidle_domain::uuid::{self, is_uuid};
use hyperidle_domain::{log, startup::StartFailure};
use hyperidle_storage::{
    Refused, Store, backup,
    cluster::{Cluster, Mode},
    migrate,
};
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixDatagram, UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
/// The old app waited this long for its server, and for a remote one.
const SERVER_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(25);
const ROLLBACK_TIMEOUT: Duration = Duration::from_millis(500);
const RESTART_WINDOW: Duration = Duration::from_secs(60);
const RUNNER_STOP_TIMEOUT: Duration = Duration::from_secs(3);
const QUICK_FAILURE: Duration = Duration::from_secs(10);
const QUICK_FAILURES: u32 = 7;
const MAX_PENDING_CALLS: usize = 16;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and never fails.
    unsafe { libc::geteuid() }
}

fn normalize_profile_path(raw: PathBuf) -> Result<PathBuf> {
    if !raw.is_absolute() {
        return Err("Expected an absolute profile directory".into());
    }
    if raw.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Invalid profile directory".into());
    }
    let normalized: PathBuf = raw.components().collect();
    if normalized == Path::new("/") {
        return Err("Invalid profile directory".into());
    }
    Ok(normalized)
}

fn exists_lstat(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn reject_pglite(path: &Path) -> Result<()> {
    for rel in ["hyperidle-pg", "runner-pg", "runner/runner-pg"] {
        if exists_lstat(&path.join(rel))? {
            return Err("Import the existing workspace before starting the Rust host".into());
        }
    }
    Ok(())
}

fn check_profile_contents(path: &Path) -> Result<()> {
    reject_pglite(path)?;
    if !exists_lstat(&path.join("workspace-id"))? {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_name() != "host.lock" {
                return Err("Expected empty directory or known profile".into());
            }
        }
    }
    Ok(())
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != euid() {
                return Err("Invalid profile subdirectory".into());
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(path)?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn valid_field(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && !s.chars().any(char::is_control)
}

fn read_private_bounded(path: &Path, max_bytes: u64) -> Result<String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != euid() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err("Expected a private profile file".into());
    }
    let mut text = String::new();
    file.take(max_bytes + 1).read_to_string(&mut text)?;
    if text.len() as u64 > max_bytes {
        return Err("Invalid profile file".into());
    }
    Ok(text)
}

fn private_file(path: &Path, make: impl FnOnce() -> Result<String>) -> Result<String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = path.parent().ok_or("Missing profile directory")?;
            let content = make()?;
            let mut file = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o600))
                .tempfile_in(parent)?;
            file.write_all(content.as_bytes())?;
            file.as_file().sync_all()?;
            file.persist_noclobber(path)?;
        }
        Ok(_) => {}
        Err(e) => return Err(e.into()),
    }
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != euid() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err("Expected a private profile file".into());
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text.trim().into())
}

fn probe_socket(sock: &Path) -> Result<bool> {
    match fs::symlink_metadata(sock) {
        Ok(meta) if meta.file_type().is_socket() => match UnixStream::connect(sock) {
            Ok(_) => Err("Host socket already in use".into()),
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) => {
                Ok(true)
            }
            Err(_) => Err("Host socket unavailable".into()),
        },
        Ok(_) => Err("Host socket already in use".into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn remove_discovery_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Err("Invalid discovery file".into()),
        Ok(_) => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

struct Profile {
    path: PathBuf,
    _lock: hyperidle_profile::Lock,
    socket: UnixListener,
    id: String,
    key: String,
    remote: Option<hyperidle_profile::Identity>,
}

impl Profile {
    fn open(raw_path: PathBuf) -> Result<Self> {
        Self::open_with(raw_path, |path| {
            hyperidle_profile::load(path).map_err(Into::into)
        })
    }

    fn open_with(
        raw_path: PathBuf,
        load_joined: impl FnOnce(&Path) -> Result<Option<hyperidle_profile::Joined>>,
    ) -> Result<Self> {
        let path = normalize_profile_path(raw_path)?;
        let uid = euid();
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.is_dir() || meta.uid() != uid {
                    return Err("Invalid profile directory".into());
                }
                check_profile_contents(&path)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .recursive(true)
                    .create(&path)?;
                let meta = fs::symlink_metadata(&path)?;
                if !meta.is_dir() || meta.uid() != uid {
                    return Err("Invalid profile directory".into());
                }
            }
            Err(e) => return Err(e.into()),
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join("host.lock"))?;
        let lock_meta = lock.metadata()?;
        if !lock_meta.is_file()
            || lock_meta.uid() != uid
            || lock_meta.nlink() != 1
            || lock_meta.mode() & 0o077 != 0
        {
            return Err("Unsafe host lock".into());
        }
        let lock = hyperidle_profile::Lock(lock);
        lock.0.try_lock().map_err(|_| StartFailure::Locked)?;
        check_profile_contents(&path)?;

        let sock = path.join("host.sock");
        let stale_sock = probe_socket(&sock)?;

        let marker = path.join("workspace-id");
        let id = private_file(&marker, || Ok(uuid::v4()?))?;
        if !is_uuid(&id) {
            return Err("Invalid workspace-id".into());
        }

        let joined = load_joined(&path)?;
        let key_path = path.join("key");
        match fs::symlink_metadata(path.join("postgres")) {
            Ok(meta) => {
                if !meta.is_dir() || meta.uid() != uid {
                    return Err("Invalid postgres directory".into());
                }
                if joined.is_none() && !exists_lstat(&key_path)? {
                    return Err("Missing original profile key".into());
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let (remote, key) = match joined {
            Some(j) => {
                if j.id != id {
                    return Err("Invalid joined profile".into());
                }
                if hyperidle_connect::address(&j.identity.address)
                    .ok()
                    .as_deref()
                    != Some(j.identity.address.as_str())
                {
                    return Err("Invalid workspace URL".into());
                }
                match fs::symlink_metadata(path.join("runner/postgres")) {
                    Ok(meta) if !meta.is_dir() || meta.uid() != uid => {
                        return Err("Invalid postgres directory".into());
                    }
                    Ok(_) => {}
                    Err(e)
                        if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
                    Err(e) => return Err(e.into()),
                }
                (Some(j.identity), j.key)
            }
            None => {
                if exists_lstat(&path.join("runner"))? {
                    return Err("Invalid joined profile".into());
                }
                (
                    None,
                    private_file(&key_path, || {
                        let mut secret = [0u8; 32];
                        hyperidle_domain::random::fill(&mut secret)
                            .map_err(|_| "Randomness unavailable")?;
                        Ok(secret.iter().map(|b| format!("{b:02x}")).collect())
                    })?,
                )
            }
        };
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("Invalid profile key".into());
        }

        if remote.is_none() {
            ensure_private_dir(&path.join("installed-plugins"))?;
        }
        ensure_private_dir(&path.join("spaces"))?;

        remove_discovery_file(&path.join("connection.json"))?;
        if stale_sock {
            match fs::remove_file(&sock) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let socket = UnixListener::bind(&sock)?;
        fs::set_permissions(&sock, fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            path,
            _lock: lock,
            socket,
            id,
            key,
            remote,
        })
    }

    fn publish(&self, addr: Option<SocketAddr>, boot: &str) -> Result<()> {
        let mut out = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o600))
            .tempfile_in(&self.path)?;
        let mut data = serde_json::json!({"workspaceId":self.id,"bootId":boot,"protocol":1});
        if let Some(remote) = &self.remote {
            data["address"] = remote.address.clone().into();
        } else {
            data["port"] = addr.ok_or("Missing local server")?.port().into();
        }
        serde_json::to_writer(&mut out, &data)?;
        out.as_file().sync_all()?;
        out.persist(self.path.join("connection.json"))?;
        Ok(())
    }

    fn withdraw_discovery(&self) -> Result<()> {
        remove_discovery_file(&self.path.join("connection.json"))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        for f in ["connection.json", "host.sock"] {
            let _ = fs::remove_file(self.path.join(f));
        }
    }
}

fn validate_server_addr(line: &str) -> Result<SocketAddr> {
    let addr: SocketAddr = line.parse()?;
    if addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) || addr.port() == 0 {
        return Err("Invalid server address".into());
    }
    Ok(addr)
}

fn check_exit(status: ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(format!("Service exited with {status}").into())
    }
}

fn signal_pid(pid: libc::pid_t, sig: libc::c_int) -> io::Result<()> {
    // SAFETY: Caller only passes positive PID or negative PGID of our unreaped child.
    if unsafe { libc::kill(pid, sig) } != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err);
        }
    }
    Ok(())
}

/// Whether and when a runner that ended starts again.
#[derive(Default)]
struct Restarts {
    quick: u32,
}

impl Restarts {
    /// The wait after a run of this length, or `None` to give up.
    fn after(&mut self, ran: Duration) -> Option<Duration> {
        self.quick = if ran < QUICK_FAILURE {
            self.quick + 1
        } else {
            0
        };
        (self.quick < QUICK_FAILURES)
            .then(|| Duration::from_secs((1 << self.quick.saturating_sub(1)).min(30)))
    }
}

type FirstLine = Receiver<Option<io::Result<String>>>;

struct Service {
    child: Child,
    launched: Instant,
    /// `Some` while starting; cleared once the program is ready.
    first: Option<FirstLine>,
    parent: Option<UnixStream>,
    control: Option<UnixDatagram>,
    shutdown_timeout: Duration,
}

impl Service {
    fn launch_with_timeouts(
        c: Command,
        startup_timeout: Duration,
        shutdown_timeout: Duration,
    ) -> Result<(Self, String)> {
        let service = Self::spawn(c, shutdown_timeout)?;
        let first = service.first.as_ref().expect("spawned service has stdout");
        let deadline = Instant::now() + startup_timeout;
        let line = loop {
            if stopping() {
                return Err("Shutdown requested during startup".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(StartFailure::ServerSilent.into());
            }
            match first.recv_timeout(remaining.min(Duration::from_millis(25))) {
                Ok(Some(Ok(line))) => break line,
                Ok(Some(Err(e))) => return Err(e.into()),
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    return Err("Service exited during startup".into());
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        Ok((service, line))
    }

    fn spawn(mut c: Command, shutdown_timeout: Duration) -> Result<Self> {
        let (host_end, child_end) = UnixStream::pair()?;
        let raw = child_end.as_raw_fd();
        let child_fd: OwnedFd = if raw < 3 {
            let duped = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 4) };
            if duped < 0 {
                return Err(io::Error::last_os_error().into());
            }
            unsafe { OwnedFd::from_raw_fd(duped) }
        } else {
            child_end.into()
        };
        let fd = child_fd.as_raw_fd();
        c.env("HYPERIDLE_PARENT_FD", "3");
        unsafe {
            c.pre_exec(move || {
                if fd != 3 && libc::dup2(fd, 3) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let launched = Instant::now();
        let mut service = Self {
            child: c.stdout(Stdio::piped()).process_group(0).spawn()?,
            launched,
            first: Some(rx),
            parent: Some(host_end),
            control: None,
            shutdown_timeout,
        };
        drop(child_fd);
        let pipe = service
            .child
            .stdout
            .take()
            .ok_or("Missing service stdout")?;
        thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            let first = match reader.read_line(&mut line) {
                Ok(0) => None,
                Ok(_) => {
                    while line.ends_with(['\n', '\r']) {
                        line.pop();
                    }
                    Some(Ok(line))
                }
                Err(e) => Some(Err(e)),
            };
            let _ = tx.send(first);
            // Keep draining stdout until EOF so late writes never SIGPIPE the child.
            let _ = io::copy(&mut reader, &mut io::sink());
        });
        Ok(service)
    }

    fn ready(&self) -> bool {
        self.first.is_none()
    }

    /// For the runner: notes that it said it is up, or says that this start has failed.
    fn start_failed(&mut self) -> bool {
        let Some(first) = &self.first else {
            return false;
        };
        match first.try_recv() {
            Ok(Some(Ok(line))) if line == "ready" => {
                self.first = None;
                false
            }
            Ok(Some(_)) => true,
            _ => self.launched.elapsed() >= STARTUP_TIMEOUT,
        }
    }

    fn mark_ready(&mut self) {
        self.first = None;
    }

    fn stop(mut self) -> Result<()> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            self.parent.take();
            self.control.take();
            return check_exit(status);
        }
        let pid = libc::pid_t::try_from(self.child.id())
            .ok()
            .filter(|&p| p > 0)
            .ok_or("Invalid child PID")?;
        self.parent.take();
        self.control.take();
        let ready = self.ready();
        if !ready {
            signal_pid(-pid, libc::SIGTERM)?;
        }
        let timeout = if ready {
            self.shutdown_timeout
        } else {
            self.shutdown_timeout.min(ROLLBACK_TIMEOUT)
        };
        let deadline = Instant::now() + timeout;
        loop {
            if !ready {
                // Observe exit before reaping. A helper forked during TERM can
                // retain the pipes. Keep the group ID reserved until it is gone.
                let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
                let result = unsafe {
                    libc::waitid(
                        libc::P_PID,
                        self.child.id(),
                        &mut info,
                        libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
                    )
                };
                if result == 0 && info.si_signo == libc::SIGCHLD {
                    break;
                }
                if result != 0 && io::Error::last_os_error().kind() != ErrorKind::Interrupted {
                    break;
                }
            } else if let Some(status) = self.child.try_wait()? {
                return check_exit(status);
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = signal_pid(-pid, libc::SIGKILL);
        let _ = self.child.wait();
        Err("Service did not stop cleanly in time".into())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Something asked of the runner that it has not answered yet.
struct PendingCall {
    client: UnixStream,
    id: String,
    wire_id: String,
    kind: String,
    until: Instant,
}

fn drain_control(channel: &UnixDatagram) -> io::Result<()> {
    channel.set_nonblocking(true)?;
    let mut discard = [0u8; 8192];
    loop {
        match channel.recv(&mut discard) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn format_control_reply(kind: &str, id: &str, reply: &serde_json::Value) -> serde_json::Value {
    match reply["type"].as_str() {
        Some("folders") if kind.starts_with("folder_") => {
            let data = &reply["data"];
            let fields: &[&str] = &["name", "path", "isGit", "isMissing"];
            let safe = if kind == "folder_list" {
                data.as_array().map(|rows| {
                    serde_json::Value::Array(
                        rows.iter()
                            .map(|row| {
                                let mut item = serde_json::Map::new();
                                for &key in fields {
                                    item.insert(key.to_owned(), row[key].clone());
                                }
                                item.into()
                            })
                            .collect(),
                    )
                })
            } else {
                data["ok"].as_bool().map(|ok| {
                    let mut result = serde_json::json!({"ok":ok});
                    if let Some(code) = data["code"].as_str() {
                        result["code"] = code.into();
                    }
                    result
                })
            };
            serde_json::json!({"type":"folders","reqId":id,"data":safe})
        }
        Some("state") if matches!(kind, "state" | "take") => {
            match (reply["held"].as_bool(), reply["movedAway"].as_bool()) {
                (Some(held), Some(moved_away)) => serde_json::json!({
                    "type": "state",
                    "reqId": id,
                    "held": held,
                    "movedAway": moved_away,
                }),
                _ => serde_json::json!({"type": "error", "reqId": id}),
            }
        }
        _ => serde_json::json!({"type": "error", "reqId": id}),
    }
}

fn accept_control(
    mut client: UnixStream,
    boot: &str,
    runner: Option<&mut Service>,
    pending: &mut Vec<PendingCall>,
) -> io::Result<bool> {
    client.set_nonblocking(false)?;
    client.set_read_timeout(Some(Duration::from_millis(250)))?;
    client.set_write_timeout(Some(Duration::from_millis(250)))?;
    let mut op = [0; 4];
    client.read_exact(&mut op)?;
    if &op == b"ping" {
        client.write_all(boot.as_bytes())?;
    } else if &op == b"call" {
        let mut requested = [0; 36];
        client.read_exact(&mut requested)?;
        if requested != boot.as_bytes() {
            return Ok(false);
        }
        let mut line = Vec::new();
        BufReader::new((&client).take(8192)).read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(false);
        }
        let request: serde_json::Value = serde_json::from_slice(&line)?;
        let Some(id) = request["reqId"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 128)
        else {
            return Ok(false);
        };
        let Some(kind) = request["type"].as_str().filter(|v| {
            matches!(
                *v,
                "state" | "take" | "folder_list" | "folder_add" | "folder_remove"
            )
        }) else {
            let err = serde_json::json!({"type": "error", "reqId": id});
            client.write_all(err.to_string().as_bytes())?;
            return Ok(false);
        };
        let Some(agent_id) = request["agentId"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 512)
        else {
            let err = serde_json::json!({"type": "error", "reqId": id});
            client.write_all(err.to_string().as_bytes())?;
            return Ok(false);
        };
        let wire_id = uuid::v4()?;
        let mut forward = serde_json::json!({
            "type": kind,
            "agentId": agent_id,
            "reqId": wire_id,
        });
        if kind == "folder_add" {
            forward["path"] = request["path"].clone();
        }
        if matches!(kind, "folder_add" | "folder_remove") {
            if let Some(name) = request.get("name") {
                forward["name"] = name.clone();
            }
        }
        let payload = serde_json::to_vec(&forward)?;
        if payload.len() > 8192 {
            let err = serde_json::json!({"type": "error", "reqId": id});
            client.write_all(err.to_string().as_bytes())?;
            return Ok(false);
        }
        let Some(runner) = runner else {
            return Ok(false);
        };
        if pending.len() >= MAX_PENDING_CALLS || runner.child.try_wait()?.is_some() {
            return Ok(false);
        }
        let channel = runner.control.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        if pending.is_empty() {
            drain_control(channel)?;
        }
        channel.send(&payload)?;
        pending.push(PendingCall {
            client,
            id: id.to_owned(),
            wire_id,
            kind: kind.to_owned(),
            until: Instant::now() + Duration::from_secs(12),
        });
    } else if &op == b"stop" {
        let mut requested = [0; 36];
        client.read_exact(&mut requested)?;
        if requested == boot.as_bytes() {
            client.write_all(b"ok")?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn poll_calls(pending: &mut Vec<PendingCall>, runner: &mut Service) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    if runner.child.try_wait()?.is_some() {
        pending.clear();
        return Ok(());
    }
    let Some(channel) = runner.control.as_ref() else {
        pending.clear();
        return Ok(());
    };
    channel.set_nonblocking(true)?;
    let mut buf = vec![0; CONTROL_REPLY];
    while !pending.is_empty() {
        let n = match channel.recv(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let Ok(reply) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else {
            continue;
        };
        let Some(wire_id) = reply["reqId"].as_str() else {
            continue;
        };
        if let Some(pos) = pending.iter().position(|c| c.wire_id == wire_id) {
            let mut call = pending.swap_remove(pos);
            let out = format_control_reply(&call.kind, &call.id, &reply);
            let _ = call.client.write_all(out.to_string().as_bytes());
        }
    }
    let now = Instant::now();
    pending.retain(|c| now < c.until);
    Ok(())
}

const CONTROL_REPLY: usize = 128 * 1024;

/// Sets `SO_SNDBUF` or `SO_RCVBUF`.
fn set_buffer(socket: &UnixDatagram, option: libc::c_int, bytes: usize) -> io::Result<()> {
    let value = bytes as libc::c_int;
    let length = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `value` outlives the call and `length` is its size.
    let done = unsafe {
        let value = (&raw const value).cast();
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, option, value, length)
    };
    if done != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn parse_version(raw: Option<&std::ffi::OsStr>) -> Result<String> {
    match raw {
        None => Ok(env!("CARGO_PKG_VERSION").into()),
        Some(v) => {
            let s = v.to_str().ok_or("Invalid HYPERIDLE_VERSION")?;
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(env!("CARGO_PKG_VERSION").into())
            } else {
                Ok(trimmed.to_owned())
            }
        }
    }
}
fn version() -> Result<String> {
    parse_version(env::var_os("HYPERIDLE_VERSION").as_deref())
}
fn retire_profile(profile: Profile) -> Result<()> {
    if let Some(who) = profile.remote.clone() {
        let (path, id, old) = (
            profile.path.clone(),
            profile.id.clone(),
            profile.key.clone(),
        );
        drop(profile);
        // sign_out reacquires host.lock. Never erase a newer login in between.
        hyperidle_profile::sign_out(&path, &id, &who, |current| current == old)?;
    } else {
        drop(profile);
    }

    Ok(())
}
fn wait_for_login<T>(
    future: impl Future<Output = std::result::Result<T, hyperidle_connect::Error>>,
) -> Result<T> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        tokio::select! {
            result=future=>result.map_err(|e| match e {
                hyperidle_connect::Error::Outdated { .. } => e.to_string().into(),
                other => format!("Shared workspace sign-in failed ({other:?})").into(),
            }),
            _=async {while !stopping(){tokio::time::sleep(Duration::from_millis(100)).await;}}=> Err("Sign-in cancelled".into()),
        }
    })
}
/// Asks again while the server is silent, as the old app's health check did for 30 seconds.
async fn patiently<F: Future<Output = std::result::Result<(), hyperidle_connect::Error>>>(
    patience: Duration,
    mut check: impl FnMut() -> F,
) -> std::result::Result<(), hyperidle_connect::Error> {
    use hyperidle_connect::Error;
    let end = tokio::time::Instant::now() + patience;
    loop {
        let answer = tokio::time::timeout_at(end, check())
            .await
            .unwrap_or(Err(Error::Unavailable));
        let pause = Duration::from_millis(100);
        if !matches!(answer, Err(Error::Unavailable | Error::Unanswered(_)))
            || tokio::time::Instant::now() + pause >= end
        {
            return answer;
        }
        tokio::time::sleep(pause).await;
    }
}

fn remote_failure(error: hyperidle_connect::Error, address: &str) -> Box<dyn std::error::Error> {
    use hyperidle_connect::Error;
    match error {
        Error::Outdated { .. } => StartFailure::Mismatch(error.to_string()).into(),
        Error::Unavailable | Error::Unanswered(_) => StartFailure::RemoteSilent(format!(
            "Remote health check failed: server at {address}/api/health did not respond within {}ms",
            SERVER_TIMEOUT.as_millis()
        ))
        .into(),
        other => format!("Shared workspace sign-in failed ({other:?})").into(),
    }
}

/// The database did not open or come up to date. `root` holds its data and the copies of it.
fn database_failure(error: Box<dyn std::error::Error>, root: &Path) -> Box<dyn std::error::Error> {
    let data = root.join("postgres");
    match error.downcast_ref::<Refused>() {
        Some(Refused::Held) => StartFailure::Locked,
        Some(Refused::Newer) => StartFailure::Newer {
            folder: root.to_owned(),
            backup: backup::latest(&data).is_some(),
        },
        None => StartFailure::Migration {
            error: error.to_string(),
            data,
        },
    }
    .into()
}

fn validate_join_target(path: &Path, server: &str) -> Result<()> {
    let uid = euid();
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Ok(meta) if !meta.is_dir() || meta.uid() != uid => {
            return Err("Invalid profile directory".into());
        }
        Ok(_) => {}
        Err(e) => return Err(e.into()),
    }
    if exists_lstat(&path.join("host.lock"))? {
        let lock = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join("host.lock"))?;
        let meta = lock.metadata()?;
        if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err("Unsafe host lock".into());
        }
        let lock = hyperidle_profile::Lock(lock);
        lock.0
            .try_lock()
            .map_err(|_| "Stop this profile before signing in again")?;
    }
    if exists_lstat(&path.join("joined.json"))? {
        for rel in [
            "key",
            "postgres",
            "hyperidle-pg",
            "runner-pg",
            "runner/runner-pg",
        ] {
            if exists_lstat(&path.join(rel))? {
                return Err("Invalid joined profile".into());
            }
        }
        let raw = read_private_bounded(&path.join("joined.json"), 16384)?;
        let meta: serde_json::Value =
            serde_json::from_str(&raw).map_err(|_| "Invalid joined profile")?;
        let id = read_private_bounded(&path.join("workspace-id"), 64)?;
        if id.len() != 36
            || !is_uuid(&id)
            || meta.as_object().is_none_or(|o| o.len() != 4)
            || meta["id"] != id
        {
            return Err("Invalid joined profile".into());
        }
        for key in ["address", "team", "person"] {
            if !meta[key].as_str().is_some_and(valid_field) {
                return Err("Invalid joined profile".into());
            }
        }
        if meta["address"] != server {
            return Err("Choose a new profile for another workspace".into());
        }
    } else if fs::read_dir(path)?.next().is_some() {
        return Err("Choose a new profile to join a workspace".into());
    }
    Ok(())
}
fn commit_sign_in(
    path: &Path,
    server: &str,
    account: hyperidle_connect::Account,
    save: impl FnOnce(&Path, &hyperidle_profile::Identity, &str) -> io::Result<Option<String>>,
    revoke: impl FnOnce(&str, &str) -> Result<()>,
) -> Result<()> {
    let saved = save(
        path,
        &hyperidle_profile::Identity {
            address: account.address,
            person: account.person,
            team: account.team,
        },
        &account.key,
    );
    let unused = match &saved {
        Ok(previous) => previous.as_deref(),
        Err(_) => Some(account.key.as_str()),
    };
    if let Some(key) = unused
        && revoke(server, key).is_err()
    {
        eprintln!("Could not revoke the unused sign-in.");
    }
    saved?;
    Ok(())
}
fn sign_in(path: PathBuf, server: &str, company: Option<&str>) -> Result<()> {
    use hyperidle_connect::{Error, Login};
    let path = normalize_profile_path(path)?;
    let server = hyperidle_connect::address(server).map_err(|_| "Invalid workspace URL")?;
    let ver = version()?;
    validate_join_target(&path, &server)?;
    let account = wait_for_login(async {
        let login = Login::start(&server, |url| {
            if Command::new("/usr/bin/open")
                .arg(url.as_str())
                .status()
                .is_ok_and(|s| s.success())
            {
                Ok(())
            } else {
                Err(Error::Unavailable)
            }
        })
        .await?;
        match login.join(company).await {
            Err(Error::Company(words)) => {
                eprintln!("Enter your company name");
                let mut name = String::new();
                io::stdin()
                    .read_line(&mut name)
                    .map_err(|_| Error::Company(words.clone()))?;
                if name.trim().is_empty() {
                    return Err(Error::Company(words));
                }
                login.join(Some(&name)).await
            }
            result => result,
        }
    })?;
    commit_sign_in(
        &path,
        &server,
        account,
        hyperidle_profile::save,
        |server, key| wait_for_login(hyperidle_connect::sign_out(server, &ver, key)),
    )
}
/// A start the old app had a message for is said on stdout, for whoever started this host.
pub fn run(args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    run_args(args).inspect_err(|error| {
        if let Some(failure) = error.downcast_ref::<StartFailure>() {
            log::desktop(
                "startup failed",
                serde_json::json!({"message": failure.message(), "detail": failure.detail()}),
            );
            // Not println!, which panics when nobody reads.
            let _ = writeln!(io::stdout(), "{}", failure.line());
        }
    })
}

fn run_args(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let path = PathBuf::from(args.next().ok_or("Expected profile path")?);
    // Not a profile path, which is absolute.
    if path == Path::new("--log") {
        log_file::run(args.next().ok_or("Missing log folder")?.into());
        return Ok(());
    }
    if let Some(op) = args.next() {
        if op != "--join" {
            return Err("Unexpected arguments".into());
        }
        let server = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or("Missing address")?;
        let company = args
            .next()
            .map(|s| s.into_string().map_err(|_| "Invalid company"))
            .transpose()?;
        if args.next().is_some() {
            return Err("Unexpected arguments".into());
        }
        return sign_in(path, &server, company.as_deref());
    }
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as _);
        libc::signal(libc::SIGINT, stop as *const () as _);
    }

    let bin = match env_path("HYPERIDLE_BIN_DIR") {
        Some(dir) => dir,
        None => env::current_exe()?
            .parent()
            .ok_or("Missing executable directory")?
            .to_owned(),
    };
    let assets = match env_path("HYPERIDLE_RESOURCES") {
        Some(dir) => dir,
        None => env::current_dir()?,
    };
    let pg = env_path("HYPERIDLE_PG_BIN").unwrap_or_else(|| assets.join("postgres/bin"));

    let profile = Profile::open(path)?;
    let logs = profile.path.join("logs");
    log_file::take_stderr(&logs);
    log::desktop(
        "startApp",
        serde_json::json!({
            "logDir": logs,
            "logFile": logs.join("server.log"),
            "platform": env::consts::OS,
            "arch": env::consts::ARCH,
        }),
    );
    if stopping() {
        return Ok(());
    }
    let mode = if let Some(remote) = &profile.remote {
        let ver = version()?;
        let checked = wait_for_login(async {
            Ok(patiently(SERVER_TIMEOUT, || {
                hyperidle_connect::verify(
                    &remote.address,
                    &ver,
                    &profile.key,
                    &remote.person,
                    &remote.team,
                )
            })
            .await)
        })?;
        if checked == Err(hyperidle_connect::Error::Revoked) {
            retire_profile(profile)?;
            return Err("Signed out. Sign in again.".into());
        }
        checked.map_err(|e| remote_failure(e, &remote.address))?;
        Mode::Joined
    } else {
        Mode::Local
    };
    keep(profile, mode, &bin, &assets, &pg, Restarts::default())
}

/// Serves the profile until a stop, bringing lost services back once.
fn keep(
    profile: Profile,
    mode: Mode,
    bin: &Path,
    assets: &Path,
    pg: &Path,
    mut restarts: Restarts,
) -> Result<()> {
    let mut last_restart: Option<Instant> = None;
    // When the runner is next due. It lasts across restarts of the services.
    let mut next = Some(Instant::now());
    loop {
        match serve(&profile, mode, bin, assets, pg, &mut restarts, &mut next)? {
            End::Stopped => return Ok(()),
            End::Revoked => return retire_profile(profile),
            End::Lost if last_restart.is_some_and(|t| t.elapsed() < RESTART_WINDOW) => {
                return Err("Workspace services repeatedly stopped".into());
            }
            // Nobody may be there to reopen the workspace, so bring it back here.
            End::Lost => {
                last_restart = Some(Instant::now());
                // A dead database's helpers notice and exit by themselves. PostgreSQL
                // refuses to start on the same data until they have.
                thread::sleep(Duration::from_secs(1));
                if stopping() {
                    return Ok(());
                }
            }
        }
    }
}

enum End {
    Stopped,
    Revoked,
    Lost,
}

fn notify(title: &str, text: &str) {
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::AtomicU64;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = format!(
            "hyperidle-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let note = rune_notify::Notification::new(id, title)
            .body(text)
            .sound(true);
        rune_notify::post(&note);
    }
    let _ = title;
    log::write(text.to_owned());
}

/// When a runner that ran this long starts again. Says so when it never will.
fn again(restarts: &mut Restarts, ran: Duration, logs: &Path) -> Option<Instant> {
    let wait = restarts.after(ran);
    let quick = restarts.quick;
    match wait {
        Some(wait) => log::desktop(
            "runner crashed, will restart",
            serde_json::json!({"quickFailures": quick, "delay": wait.as_millis() as u64}),
        ),
        None => {
            log::desktop(
                "runner gave up restarting after repeated crashes",
                serde_json::json!({"quickFailures": quick}),
            );
            notify(
                "Agent runner stopped",
                &format!(
                    "The agent runner stopped unexpectedly and could not restart. Check logs at {}.",
                    logs.display()
                ),
            );
        }
    }
    wait.map(|wait| Instant::now() + wait)
}

fn serve(
    profile: &Profile,
    mode: Mode,
    bin: &Path,
    assets: &Path,
    pg: &Path,
    restarts: &mut Restarts,
    next: &mut Option<Instant>,
) -> Result<End> {
    let root = if profile.remote.is_some() {
        let root = profile.path.join("runner");
        ensure_private_dir(&root)?;
        root
    } else {
        profile.path.clone()
    };
    let mut cluster = match Cluster::start(pg, &root, mode) {
        Ok(cluster) => cluster,
        Err(_) if stopping() => return Ok(End::Stopped),
        Err(e) => return Err(database_failure(e, &root)),
    };
    let socket = cluster.socket_dir().to_owned();
    if stopping() {
        return cluster.stop().map(|()| End::Stopped);
    }
    if profile.remote.is_none() {
        if let Err(e) = cluster.workspace().and_then(|mut db| {
            migrate(
                &mut db,
                Store::LocalWorkspace,
                &assets.join("framework/db/drizzle"),
            )
        }) {
            return if stopping() {
                cluster.stop().map(|()| End::Stopped)
            } else {
                Err(database_failure(e, &root))
            };
        }
        log::desktop("boot:local migrations complete", serde_json::Value::Null);
    }
    if stopping() {
        return cluster.stop().map(|()| End::Stopped);
    }
    if let Err(e) = cluster.runner().and_then(|mut db| {
        migrate(
            &mut db,
            Store::Runner,
            &assets.join("framework/runner-db/drizzle"),
        )
    }) {
        return if stopping() {
            cluster.stop().map(|()| End::Stopped)
        } else {
            Err(database_failure(e, &root))
        };
    }
    if stopping() {
        return cluster.stop().map(|()| End::Stopped);
    }
    let service = |name: &str, db: &str| {
        let mut c = Command::new(bin.join(name));
        c.env_remove("HYPERIDLE_SIGN_IN_ISSUER")
            .env_remove("HYPERIDLE_SIGN_IN_CLIENT_ID");
        c.env(
            "DATABASE_URL",
            format!(
                "host={} port=5432 user=hyperidle dbname={db}",
                socket.display()
            ),
        )
        .env("HYPERIDLE_API_KEY", &profile.key);
        c
    };
    let (mut server, addr, base) = if let Some(remote) = &profile.remote {
        (None, None, remote.address.clone())
    } else {
        let mut api = service("hyperidle-server", "workspace");
        // Only this computer's runner and window talk to it.
        api.arg("--loopback")
            .stdin(Stdio::null())
            .env_remove("HYPERIDLE_CONTROL");
        api.env("PORT", "0")
            .env("HYPERIDLE_BUNDLED_PLUGINS_DIR", assets.join("plugins"))
            .env(
                "HYPERIDLE_INSTALLED_PLUGINS_DIR",
                profile.path.join("installed-plugins"),
            );
        let started = Service::launch_with_timeouts(api, SERVER_TIMEOUT, SHUTDOWN_TIMEOUT)
            .and_then(|(server, line)| Ok((server, validate_server_addr(&line)?)));
        let (mut server, addr) = started.map_err(|e| {
            if stopping() || e.is::<StartFailure>() {
                e
            } else {
                StartFailure::ServerFailed(e.to_string()).into()
            }
        })?;
        server.mark_ready();
        log::desktop(
            "boot:local server listening",
            serde_json::json!({"port": addr.port()}),
        );
        (Some(server), Some(addr), format!("http://{addr}"))
    };
    if stopping() {
        let server_err = server.map(Service::stop).transpose().err();
        let cluster_err = cluster.stop().err();
        if let Some(err) = server_err.or(cluster_err) {
            return Err(err);
        }
        return Ok(End::Stopped);
    }
    if let Some(remote) = &profile.remote {
        log::desktop(
            "boot:shared complete",
            serde_json::json!({"serverUrl": remote.address}),
        );
    }
    let backups = cluster.backups(|error| {
        log::write(format!("[desktop] Database backup failed: {error}"));
    });
    let logs = profile.path.join("logs");
    let spawn = || -> Result<Service> {
        let mut cmd = service("hyperidle-runner", "runner");
        cmd.env("HYPERIDLE_SERVER_URL", &base)
            .env("HYPERIDLE_SPACES_DIR", profile.path.join("spaces"));
        if profile.remote.is_some() {
            cmd.env("HYPERIDLE_VERSION", version()?);
        } else {
            cmd.env_remove("HYPERIDLE_VERSION");
        }
        let (host, runner) = UnixDatagram::pair()?;
        // macOS defaults to 2 KiB per datagram. A folder listing can carry many paths.
        set_buffer(&runner, libc::SO_SNDBUF, CONTROL_REPLY)?;
        set_buffer(&host, libc::SO_RCVBUF, CONTROL_REPLY + 4096)?;
        set_buffer(&host, libc::SO_SNDBUF, 8192)?;
        set_buffer(&runner, libc::SO_RCVBUF, 16384)?;
        host.set_write_timeout(Some(Duration::from_millis(250)))?;
        host.set_nonblocking(true)?;
        cmd.stdin(Stdio::from(OwnedFd::from(runner)))
            .env("HYPERIDLE_CONTROL", "stdin");
        let mut worker = Service::spawn(cmd, RUNNER_STOP_TIMEOUT)?;
        worker.control = Some(host);
        Ok(worker)
    };
    // The workspace does not wait for it. What is asked meanwhile waits in its socket.
    let mut runner: Option<Service> = None;
    let mut pending: Vec<PendingCall> = Vec::new();
    let boot = uuid::v4()?;
    if !stopping() {
        profile.publish(addr, &boot)?;
    }
    let mut revoked = false;
    let mut lost = false;
    while !stopping() {
        // A shared workspace has no local server, so watch the database itself too.
        if cluster.exited()? {
            lost = true;
            break;
        }
        if let Some(server) = &mut server
            && server.child.try_wait()?.is_some()
        {
            lost = true;
            break;
        }
        if next.is_some_and(|at| Instant::now() >= at) {
            *next = None;
            match spawn() {
                Ok(worker) => runner = Some(worker),
                Err(err) if !stopping() => {
                    log::desktop(
                        "runner fork failed",
                        serde_json::json!({"error": err.to_string()}),
                    );
                    *next = again(restarts, Duration::ZERO, &logs);
                }
                Err(_) => break,
            }
        }
        if let Some(worker) = &mut runner {
            let failed = worker.start_failed();
            let status = worker.child.try_wait()?;
            if failed || status.is_some() {
                pending.clear();
                // A start that failed is a quick failure however long it took.
                let ran = if worker.ready() {
                    worker.launched.elapsed()
                } else {
                    Duration::ZERO
                };
                runner = None;
                match status.and_then(|s| s.code()) {
                    // It said why. The workspace stays open without agents.
                    Some(hyperidle_storage::OUTDATED_EXIT) => {}
                    Some(hyperidle_storage::REVOKED_EXIT) if profile.remote.is_some() => {
                        revoked = true;
                        break;
                    }
                    code if !stopping() => {
                        log::desktop("runner process exited", serde_json::json!({"code": code}));
                        *next = again(restarts, ran, &logs);
                    }
                    _ => break,
                }
            }
        }
        if let Some(worker) = &mut runner {
            let _ = poll_calls(&mut pending, worker);
        } else {
            pending.clear();
        }
        while let Ok((client, _)) = profile.socket.accept() {
            if accept_control(client, &boot, runner.as_mut(), &mut pending).unwrap_or(false) {
                STOP.store(true, Ordering::Release);
                break;
            }
            if stopping()
                || runner
                    .as_mut()
                    .is_some_and(|r| !matches!(r.child.try_wait(), Ok(None)))
            {
                break;
            }
        }
        if let Some(worker) = &mut runner {
            let _ = poll_calls(&mut pending, worker);
        }
        if stopping() {
            break;
        }
        thread::sleep(Duration::from_millis(if pending.is_empty() {
            50
        } else {
            10
        }));
    }

    drop(pending);
    let withdraw_err = profile.withdraw_discovery().err();
    let mut runner_err = None;
    let mut outdated = false;
    let had_runner = runner.is_some();
    if let Some(mut worker) = runner {
        worker.start_failed();
        if lost
            && worker.child.try_wait()?.is_none()
            && let Ok(pid) = libc::pid_t::try_from(worker.child.id())
        {
            // Work that keeps bringing the services down must use up its tries. Say so first,
            // because a closed pipe means a deliberate stop.
            signal_pid(pid, libc::SIGUSR1)?;
            let limit = if worker.ready() {
                SHUTDOWN_TIMEOUT
            } else {
                ROLLBACK_TIMEOUT
            };
            let deadline = Instant::now() + limit;
            while worker.child.try_wait()?.is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
            // Closing the pipe on a stuck runner would turn this into a deliberate stop after all.
            if worker.child.try_wait()?.is_none() {
                signal_pid(-pid, libc::SIGKILL)?;
            }
        }
        worker.start_failed();
        // One that never got up had nothing to save.
        let ready = worker.ready();
        runner_err = worker
            .shutdown()
            .err()
            .inspect(|err| {
                log::desktop(
                    "runner shutdown failed",
                    serde_json::json!({"error": err.to_string()}),
                )
            })
            .filter(|_| ready);
        match worker.child.try_wait()?.and_then(|s| s.code()) {
            Some(hyperidle_storage::OUTDATED_EXIT) => {
                outdated = true;
                runner_err = None;
            }
            Some(hyperidle_storage::REVOKED_EXIT) if profile.remote.is_some() => {
                revoked = true;
                runner_err = None;
            }
            _ => {}
        }
    }
    // Services that come back start the runner at once, unless it has stopped for good.
    if lost && !outdated && (had_runner || next.is_some()) {
        *next = Some(Instant::now());
    }
    let server_err = server.map(Service::stop).transpose().err();
    drop(backups);
    let cluster_err = cluster.stop().err();
    if revoked {
        return Ok(End::Revoked);
    }
    let failure = withdraw_err.or(runner_err).or(server_err).or(cluster_err);
    if lost && !stopping() {
        // The rest was cut off by the same crash, so their exit errors are expected.
        log::write(format!("Workspace services stopped ({failure:?})"));
        return Ok(End::Lost);
    }
    match failure {
        Some(err) => Err(err),
        None => Ok(End::Stopped),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_socket_buffer_gets_the_size_asked_for() {
        let size = |socket: &UnixDatagram, option| {
            let mut bytes: libc::c_int = 0;
            let mut length = size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: both pointers are to live values of the lengths given.
            let done = unsafe {
                let value = (&raw mut bytes).cast();
                libc::getsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    value,
                    &mut length,
                )
            };
            assert_eq!(done, 0);
            bytes as usize
        };
        let (socket, _other) = UnixDatagram::pair().unwrap();
        set_buffer(&socket, libc::SO_SNDBUF, CONTROL_REPLY).unwrap();
        set_buffer(&socket, libc::SO_RCVBUF, 16384).unwrap();
        assert_eq!(size(&socket, libc::SO_SNDBUF), CONTROL_REPLY);
        assert_eq!(size(&socket, libc::SO_RCVBUF), 16384);
    }

    fn process_is_gone(pid: libc::pid_t) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if unsafe { libc::kill(pid, 0) } != 0
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn validates_server_addresses_for_native_client() {
        assert_eq!(validate_server_addr("127.0.0.1:4321").unwrap().port(), 4321);
        assert!(validate_server_addr("127.0.0.1:0").is_err());
        assert!(validate_server_addr("0.0.0.0:4321").is_err());
        assert!(validate_server_addr("[::1]:4321").is_err());
        assert!(validate_server_addr("127.0.0.2:4321").is_err());
        assert!(validate_server_addr("not-an-addr").is_err());
    }

    #[test]
    fn service_kills_hung_process_group_and_errors_on_dirty_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("pids");
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            &format!(
                "trap '' TERM; sleep 60 & sub=$!; printf '%s\\n%s\\n' \"$$\" \"$sub\" > \"{}\"; echo ready; wait",
                state.display()
            ),
        ]);
        let (mut svc, line) =
            Service::launch_with_timeouts(cmd, Duration::from_secs(5), Duration::from_millis(150))
                .unwrap();
        assert_eq!(line, "ready");
        svc.mark_ready();
        assert!(svc.stop().is_err());

        let recorded = fs::read_to_string(&state).unwrap();
        let mut lines = recorded.lines();
        let pid: libc::pid_t = lines.next().unwrap().parse().unwrap();
        let sub: libc::pid_t = lines.next().unwrap().parse().unwrap();
        assert!(process_is_gone(pid), "parent {pid} leaked");
        assert!(process_is_gone(sub), "grandchild {sub} leaked");
    }

    #[test]
    fn service_drains_extra_stdout_without_sigpipe() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "echo ready; sleep 0.05; i=0; while [ $i -lt 50 ]; do echo log-$i; i=$((i+1)); done; cat <&3 >/dev/null 2>&1; exit 0",
        ]);
        let (mut svc, line) =
            Service::launch_with_timeouts(cmd, Duration::from_secs(5), Duration::from_secs(5))
                .unwrap();
        assert_eq!(line, "ready");
        svc.mark_ready();
        thread::sleep(Duration::from_millis(200));
        assert!(svc.child.try_wait().unwrap().is_none());
        svc.stop().unwrap();
    }

    fn run_control(
        client: UnixStream,
        boot: &str,
        mut runner: Option<&mut Service>,
    ) -> io::Result<bool> {
        let mut pending = Vec::new();
        let stop = accept_control(client, boot, runner.as_deref_mut(), &mut pending)?;
        if let Some(worker) = runner {
            while !pending.is_empty() && !stopping() {
                poll_calls(&mut pending, worker)?;
                if !pending.is_empty() {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        Ok(stop)
    }

    #[test]
    fn control_correlates_boot_rejects_stale_same_req_id_strips_keys_and_handles_padded_request() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo ready; cat <&3 >/dev/null 2>&1; exit 0"]);
        let (mut svc, line) =
            Service::launch_with_timeouts(cmd, Duration::from_secs(5), Duration::from_secs(5))
                .unwrap();
        assert_eq!(line, "ready");
        svc.mark_ready();
        let (host_end, runner_end) = UnixDatagram::pair().unwrap();
        host_end
            .set_write_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        runner_end
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        svc.control = Some(host_end);

        let boot = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let wrong_boot = "00000000-0000-0000-0000-000000000000";

        // 1. Wrong bootId must be rejected and never forwarded to runner.
        let (mut client_a, server_a) = UnixStream::pair().unwrap();
        client_a
            .write_all(
                format!(
                    "call{wrong_boot}{{\"type\":\"take\",\"agentId\":\"bot\",\"reqId\":\"bad\"}}\n"
                )
                .as_bytes(),
            )
            .unwrap();
        assert!(!run_control(server_a, boot, Some(&mut svc)).unwrap());
        let mut empty = Vec::new();
        client_a.read_to_end(&mut empty).unwrap();
        assert!(empty.is_empty());

        // 2. Pre-seed a stale reply with the SAME client reqId in the host's receive buffer.
        runner_end
            .send(
                serde_json::json!({
                    "type": "state",
                    "reqId": "same-id",
                    "held": false,
                    "movedAway": true,
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();

        // 3. Send a whitespace-padded valid request (> 2048 bytes, < 8192 bytes) with reqId "same-id".
        let responder = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let n = runner_end.recv(&mut buf).unwrap();
            let req: serde_json::Value = serde_json::from_slice(&buf[..n]).unwrap();
            let wire_id = req["reqId"].as_str().unwrap().to_owned();
            // First emit a late stale reply with the client's reqId (simulating an in-flight earlier call).
            runner_end
                .send(
                    serde_json::json!({
                        "type": "state",
                        "reqId": "same-id",
                        "held": false,
                        "movedAway": true,
                    })
                    .to_string()
                    .as_bytes(),
                )
                .unwrap();
            // Then emit the fresh reply with an extra secret key field that host must strip.
            runner_end
                .send(
                    serde_json::json!({
                        "type": "state",
                        "reqId": wire_id,
                        "held": true,
                        "movedAway": false,
                        "key": "never-leak-this",
                    })
                    .to_string()
                    .as_bytes(),
                )
                .unwrap();
        });

        let (mut client_b, server_b) = UnixStream::pair().unwrap();
        let pad = " ".repeat(2200);
        let msg = format!(
            "call{boot}{{{pad}\"type\":\"state\",\"agentId\":\"bot\",\"reqId\":\"same-id\"}}\n"
        );
        client_b.write_all(msg.as_bytes()).unwrap();
        assert!(!run_control(server_b, boot, Some(&mut svc)).unwrap());
        let mut reply = String::new();
        client_b.read_to_string(&mut reply).unwrap();
        responder.join().unwrap();
        assert!(!reply.contains("never-leak-this"));
        let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "type": "state",
                "reqId": "same-id",
                "held": true,
                "movedAway": false,
            })
        );
        svc.stop().unwrap();
    }

    #[test]
    fn control_returns_promptly_when_runner_dies_mid_call() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo ready; sleep 0.1; exit 1"]);
        let (mut svc, line) =
            Service::launch_with_timeouts(cmd, Duration::from_secs(5), Duration::from_secs(5))
                .unwrap();
        assert_eq!(line, "ready");
        svc.mark_ready();
        let (host_end, _runner_end) = UnixDatagram::pair().unwrap();
        host_end
            .set_write_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        svc.control = Some(host_end);

        let boot = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let (mut client, server) = UnixStream::pair().unwrap();
        client
            .write_all(
                format!("call{boot}{{\"type\":\"state\",\"agentId\":\"bot\",\"reqId\":\"die\"}}\n")
                    .as_bytes(),
            )
            .unwrap();
        let start = Instant::now();
        let _ = run_control(server, boot, Some(&mut svc));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "control hung for {:?} after runner exited",
            start.elapsed()
        );
        let _ = svc.stop();
    }

    /// A server that answers every health check with this version.
    fn health_server(version: &str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let body = serde_json::json!({"status":"ok","version":version}).to_string();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        address
    }

    fn checked(address: &str, patience: Duration) -> String {
        let answer = wait_for_login(async {
            Ok(patiently(patience, || {
                hyperidle_connect::verify(address, "1.0.0", "key", "ada", "global")
            })
            .await)
        })
        .unwrap();
        remote_failure(answer.unwrap_err(), address).to_string()
    }

    #[test]
    fn a_server_of_another_version_is_told_at_once_and_a_silent_one_after_waiting() {
        let asked = Instant::now();
        assert_eq!(
            checked(&health_server("2.0.0"), Duration::from_secs(20)),
            "Version mismatch. Please update HyperIdle to work with this server. (desktop: 1.0.0, server: 2.0.0)"
        );
        assert!(asked.elapsed() < Duration::from_secs(10));

        let gone = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", listener.local_addr().unwrap())
        };
        let asked = Instant::now();
        assert_eq!(
            checked(&gone, Duration::from_millis(600)),
            format!(
                "Remote server not responding. Remote health check failed: server at {gone}/api/health did not respond within 30000ms"
            )
        );
        assert!(asked.elapsed() >= Duration::from_millis(400));
    }

    #[test]
    fn restarts_wait_longer_then_give_up() {
        let mut restarts = Restarts::default();
        let quick = QUICK_FAILURE - Duration::from_millis(1);
        for seconds in [1, 2, 4, 8, 16, 30] {
            assert_eq!(restarts.after(quick), Some(Duration::from_secs(seconds)));
        }
        assert_eq!(restarts.after(Duration::ZERO), None);
    }

    #[test]
    fn a_long_run_starts_the_count_again() {
        let mut restarts = Restarts::default();
        for _ in 0..4 {
            restarts.after(Duration::ZERO);
        }
        assert_eq!(restarts.after(QUICK_FAILURE), Some(Duration::from_secs(1)));
        for seconds in [1, 2, 4, 8, 16, 30] {
            assert_eq!(
                restarts.after(Duration::ZERO),
                Some(Duration::from_secs(seconds))
            );
        }
        assert_eq!(restarts.after(Duration::ZERO), None);
    }

    /// A folder whose runner is this script.
    fn fake_bin(temp: &Path, script: &str) -> PathBuf {
        let bin = temp.join("bin");
        fs::create_dir(&bin).unwrap();
        let real = env_path("HYPERIDLE_BIN_DIR").expect("HYPERIDLE_BIN_DIR");
        std::os::unix::fs::symlink(real.join("hyperidle-server"), bin.join("hyperidle-server"))
            .unwrap();
        fs::write(bin.join("hyperidle-runner"), format!("#!/bin/sh\n{script}")).unwrap();
        fs::set_permissions(
            bin.join("hyperidle-runner"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        bin
    }

    /// The repository, where the migrations are.
    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    #[ignore = "child process of gives_up_on_a_runner_that_keeps_ending"]
    fn keeper_child() {
        let Some(path) = env_path("HI_KEEP") else {
            return;
        };
        unsafe { libc::signal(libc::SIGTERM, stop as *const () as _) };
        // One quick failure short of giving up, so the test need not wait out the ladder.
        let restarts = Restarts {
            quick: QUICK_FAILURES - 1,
        };
        let bin = env_path("HI_KEEP_BIN").unwrap();
        let pg = env_path("HYPERIDLE_PG_BIN").unwrap();
        let profile = Profile::open(path).unwrap();
        keep(profile, Mode::Local, &bin, &assets(), &pg, restarts).unwrap();
    }

    #[test]
    #[ignore = "packaged PostgreSQL and Rust binaries"]
    fn gives_up_on_a_runner_that_keeps_ending() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let starts = temp.path().join("starts");
        let bin = fake_bin(
            temp.path(),
            &format!("echo x >> \"{}\"\nexit 1\n", starts.display()),
        );
        let said = temp.path().join("said");
        let mut host = Command::new(env::current_exe().unwrap())
            .args(["--exact", "tests::keeper_child", "--ignored", "--nocapture"])
            .env("HI_KEEP", &profile)
            .env("HI_KEEP_BIN", &bin)
            .stdout(Stdio::null())
            .stderr(File::create(&said).unwrap())
            .spawn()
            .unwrap();
        let notice = format!(
            "The agent runner stopped unexpectedly and could not restart. Check logs at {}.",
            profile.join("logs").display()
        );
        let told = || fs::read_to_string(&said).unwrap().matches(&notice).count();
        let boot = || fs::read_to_string(profile.join("connection.json")).unwrap_or_default();
        let mut until = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(40);
            while !done() {
                if let Some(status) = host.try_wait().unwrap() {
                    panic!(
                        "keeper_child exited early ({status}): {}",
                        fs::read_to_string(&said).unwrap_or_default()
                    );
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(25));
            }
        };
        until(&|| told() == 1);
        let first = boot();
        // Stays stopped, also when the services are lost and come back.
        let data = fs::read_to_string(profile.join("postgres/postmaster.pid")).unwrap();
        let database = data.lines().next().unwrap().parse().unwrap();
        signal_pid(database, libc::SIGKILL).unwrap();
        until(&|| !boot().is_empty() && boot() != first);
        thread::sleep(Duration::from_secs(2));
        assert_eq!(fs::read_to_string(&starts).unwrap(), "x\n");
        assert_eq!(told(), 1);
        assert!(host.try_wait().unwrap().is_none());
        signal_pid(host.id() as _, libc::SIGTERM).unwrap();
        assert!(host.wait().unwrap().success());
    }

    #[test]
    fn a_dropped_profile_can_be_opened_again_even_with_a_copy_of_its_lock_open() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("profile");
        let profile = Profile::open_with(path.clone(), |_| Ok(None)).unwrap();
        // A program another thread is starting has every open file until it runs.
        let _copy = profile._lock.0.try_clone().unwrap();
        drop(profile);
        Profile::open_with(path, |_| Ok(None)).unwrap();
    }

    #[test]
    #[ignore = "packaged PostgreSQL and Rust binaries"]
    fn a_first_start_that_ends_signed_out_retires_the_sign_in() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("joined");
        let id = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join("workspace-id"), id).unwrap();
        fs::set_permissions(path.join("workspace-id"), fs::Permissions::from_mode(0o600)).unwrap();
        let profile = Profile::open_with(path, |_| {
            Ok(Some(hyperidle_profile::Joined {
                id: id.into(),
                identity: hyperidle_profile::Identity {
                    address: "https://team.example".into(),
                    person: "ada".into(),
                    team: "global".into(),
                },
                key: "secret-key".into(),
            }))
        })
        .unwrap();
        // It ends before it ever says it is up.
        let bin = fake_bin(
            temp.path(),
            &format!("exit {}\n", hyperidle_storage::REVOKED_EXIT),
        );
        let end = serve(
            &profile,
            Mode::Joined,
            &bin,
            &assets(),
            &env_path("HYPERIDLE_PG_BIN").expect("HYPERIDLE_PG_BIN"),
            &mut Restarts::default(),
            &mut Some(Instant::now()),
        )
        .unwrap();
        assert!(matches!(end, End::Revoked));
    }

    #[test]
    fn version_defaults_on_blank_and_rejects_non_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(parse_version(None).unwrap(), env!("CARGO_PKG_VERSION"));
        assert_eq!(
            parse_version(Some(OsStr::new(""))).unwrap(),
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(
            parse_version(Some(OsStr::new("   "))).unwrap(),
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(parse_version(Some(OsStr::new(" 2.1.0 "))).unwrap(), "2.1.0");
        assert!(parse_version(Some(OsStr::from_bytes(b"\xff"))).is_err());
    }

    #[test]
    fn joined_profile_open_isolates_local_artifacts_and_checks_canonical_address() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let write_private = |p: &Path, text: &str| {
            fs::write(p, text).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };

        // 1. Valid joined profile opens cleanly, publishes address (no port/key),
        //    and does NOT create key, postgres, or installed-plugins.
        let p = tmp.path().join("joined-ok");
        fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        write_private(&p.join("workspace-id"), id);
        let joined = hyperidle_profile::Joined {
            id: id.into(),
            identity: hyperidle_profile::Identity {
                address: "https://team.example".into(),
                person: "ada".into(),
                team: "global".into(),
            },
            key: "secret-joined-key".into(),
        };
        let profile = Profile::open_with(p.clone(), |_| Ok(Some(joined))).unwrap();
        assert!(!p.join("key").exists());
        assert!(!p.join("postgres").exists());
        assert!(!p.join("installed-plugins").exists());
        assert!(p.join("spaces").is_dir());
        assert!(p.join("host.sock").exists());
        let boot = "6ea772b6-412b-4ce3-b486-d8ca0bfba719";
        profile.publish(None, boot).unwrap();
        let conn: serde_json::Value =
            serde_json::from_slice(&fs::read(p.join("connection.json")).unwrap()).unwrap();
        assert_eq!(conn["workspaceId"], id);
        assert_eq!(conn["bootId"], boot);
        assert_eq!(conn["protocol"], 1);
        assert_eq!(conn["address"], "https://team.example");
        assert!(conn.get("port").is_none());
        assert!(!conn.to_string().contains("secret-joined-key"));
        drop(profile);
        assert!(!p.join("connection.json").exists());
        assert!(!p.join("host.sock").exists());

        // 2. Non-canonical or unsafe remote address is rejected before binding host.sock.
        for bad_addr in ["example.com", "https://team.example/", "ftp://team.example"] {
            let bad = tmp
                .path()
                .join(format!("bad-{}", bad_addr.replace(['/', ':'], "_")));
            fs::DirBuilder::new().mode(0o700).create(&bad).unwrap();
            write_private(&bad.join("workspace-id"), id);
            let res = Profile::open_with(bad.clone(), |_| {
                Ok(Some(hyperidle_profile::Joined {
                    id: id.into(),
                    identity: hyperidle_profile::Identity {
                        address: bad_addr.into(),
                        person: "ada".into(),
                        team: "global".into(),
                    },
                    key: "secret-key".into(),
                }))
            });
            assert!(res.is_err(), "expected error for {bad_addr}");
            assert!(!bad.join("host.sock").exists());
            assert!(!bad.join("spaces").exists());
        }

        // 3. validate_join_target accepts valid rejoin for matching canonical address.
        let rejoin = tmp.path().join("rejoin-ok");
        fs::DirBuilder::new().mode(0o700).create(&rejoin).unwrap();
        write_private(&rejoin.join("workspace-id"), id);
        write_private(
            &rejoin.join("joined.json"),
            &serde_json::json!({
                "id": id,
                "address": "https://team.example",
                "team": "global",
                "person": "ada"
            })
            .to_string(),
        );
        validate_join_target(&rejoin, "https://team.example").unwrap();
        assert!(validate_join_target(&rejoin, "https://other.example").is_err());

        // Signed-out profile is still a valid rejoin target for the same canonical address.
        write_private(&rejoin.join("signed-out"), "");
        validate_join_target(&rejoin, "https://team.example").unwrap();
    }

    #[test]
    fn commit_sign_in_revokes_replaced_or_unused_key_and_propagates_save_error() {
        let account = |key: &str| hyperidle_connect::Account {
            address: "https://team.example".into(),
            team: "global".into(),
            person: "ada".into(),
            key: key.into(),
        };
        let path = Path::new("/tmp/unused-profile");

        // 1. Replacement revokes the previous key and still succeeds if revocation fails.
        let mut revoked = Vec::new();
        commit_sign_in(
            path,
            "https://team.example",
            account("new-key"),
            |_, _, _| Ok(Some("old-key".into())),
            |server, key| {
                revoked.push((server.to_owned(), key.to_owned()));
                Err("network blip".into())
            },
        )
        .unwrap();
        assert_eq!(
            revoked,
            vec![("https://team.example".into(), "old-key".into())]
        );

        // 2. Fresh join or rejoin after sign-out (no previous key) does not revoke.
        commit_sign_in(
            path,
            "https://team.example",
            account("fresh-key"),
            |_, _, _| Ok(None),
            |_, _| panic!("no key to revoke"),
        )
        .unwrap();

        // 3. Failed save revokes the newly-minted unused key and still returns the save error.
        let mut failed_revoked = Vec::new();
        let err = commit_sign_in(
            path,
            "https://team.example",
            account("orphan-key"),
            |_, _, _| Err(io::Error::other("locked")),
            |server, key| {
                failed_revoked.push((server.to_owned(), key.to_owned()));
                Ok(())
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains("locked"));
        assert_eq!(
            failed_revoked,
            vec![("https://team.example".into(), "orphan-key".into())]
        );
    }
}
