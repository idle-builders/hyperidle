//! Own a local profile independently of any open window.
use hyperidle_storage::{
    Store,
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
        mpsc::RecvTimeoutError,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(25);
const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(2);
const RESTART_WINDOW: Duration = Duration::from_secs(60);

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

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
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
    _lock: File,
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
        lock.try_lock().map_err(|_| "Profile already has a host")?;
        check_profile_contents(&path)?;

        let sock = path.join("host.sock");
        let stale_sock = probe_socket(&sock)?;

        let marker = path.join("workspace-id");
        let id = private_file(&marker, || Ok(Uuid::new_v4().to_string()))?;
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
                        getrandom::fill(&mut secret).map_err(|_| "Randomness unavailable")?;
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

struct Service {
    child: Child,
    parent: Option<UnixStream>,
    control: Option<UnixDatagram>,
    ready: bool,
    stopped: bool,
    shutdown_timeout: Duration,
}

impl Service {
    fn launch(c: Command) -> Result<(Self, String)> {
        Self::launch_with_timeouts(c, STARTUP_TIMEOUT, SHUTDOWN_TIMEOUT)
    }

    fn launch_with_timeouts(
        mut c: Command,
        startup_timeout: Duration,
        shutdown_timeout: Duration,
    ) -> Result<(Self, String)> {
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
        let mut service = Self {
            child: c.stdout(Stdio::piped()).process_group(0).spawn()?,
            parent: Some(host_end),
            control: None,
            ready: false,
            stopped: false,
            shutdown_timeout,
        };
        drop(child_fd);
        let pipe = service
            .child
            .stdout
            .take()
            .ok_or("Missing service stdout")?;
        let (tx, rx) = std::sync::mpsc::channel();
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
        let deadline = Instant::now() + startup_timeout;
        let line = loop {
            if stopping() {
                return Err("Shutdown requested during startup".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Timed out waiting for service startup".into());
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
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

    fn mark_ready(&mut self) {
        self.ready = true;
    }

    fn stop(mut self) -> Result<()> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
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
        if !self.ready {
            signal_pid(-pid, libc::SIGTERM)?;
        }
        let timeout = if self.ready {
            self.shutdown_timeout
        } else {
            self.shutdown_timeout.min(ROLLBACK_TIMEOUT)
        };
        let deadline = Instant::now() + timeout;
        loop {
            if !self.ready {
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

fn drain_control(channel: &UnixDatagram) -> io::Result<()> {
    channel.set_nonblocking(true)?;
    let mut discard = [0u8; 8192];
    let res = loop {
        match channel.recv(&mut discard) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => break Ok(()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => break Err(e),
        }
    };
    let restore = channel.set_nonblocking(false);
    res.and(restore)
}

fn control(client: &mut UnixStream, boot: &str, runner: &mut Service) -> io::Result<bool> {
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
        BufReader::new(client.take(8192)).read_until(b'\n', &mut line)?;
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
        let wire_id = Uuid::new_v4().to_string();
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
        if runner.stopped || runner.child.try_wait()?.is_some() {
            return Ok(false);
        }
        let channel = runner.control.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        drain_control(channel)?;
        channel.send(&payload)?;
        let until = Instant::now() + Duration::from_secs(12);
        let mut buf = vec![0; CONTROL_REPLY];
        while let Some(left) = until
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        {
            if stopping() || runner.stopped || runner.child.try_wait()?.is_some() {
                break;
            }
            let channel = runner.control.as_ref().ok_or(io::ErrorKind::NotConnected)?;
            channel.set_read_timeout(Some(left.min(Duration::from_millis(50))))?;
            let n = match channel.recv(&mut buf) {
                Ok(n) => n,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            let Ok(reply) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else {
                continue;
            };
            if reply["reqId"].as_str() != Some(wire_id.as_str()) {
                continue;
            }
            let out = match reply["type"].as_str() {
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
            };
            client.write_all(out.to_string().as_bytes())?;
            break;
        }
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

const CONTROL_REPLY: usize = 128 * 1024;
fn parse_version(raw: Option<&std::ffi::OsStr>) -> Result<String> {
    match raw {
        None => Ok("1.0".into()),
        Some(v) => {
            let s = v.to_str().ok_or("Invalid HYPERIDLE_VERSION")?;
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok("1.0".into())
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
        lock.try_lock()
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
        let login = Login::start(&server, &ver, |url| {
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
            Err(Error::Company) => {
                eprintln!("Enter your company name");
                let mut name = String::new();
                io::stdin()
                    .read_line(&mut name)
                    .map_err(|_| Error::Company)?;
                if name.trim().is_empty() {
                    return Err(Error::Company);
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
pub fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let path = PathBuf::from(args.next().ok_or("Expected profile path")?);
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
    if stopping() {
        return Ok(());
    }
    let mode = if let Some(remote) = &profile.remote {
        let ver = version()?;
        let checked = wait_for_login(async {
            Ok(hyperidle_connect::verify(
                &remote.address,
                &ver,
                &profile.key,
                &remote.person,
                &remote.team,
            )
            .await)
        })?;
        if checked == Err(hyperidle_connect::Error::Revoked) {
            retire_profile(profile)?;
            return Err("Signed out. Sign in again.".into());
        }
        checked.map_err(|e| match e {
            hyperidle_connect::Error::Outdated { .. } => {
                let message = e.to_string();
                let _ = writeln!(io::stdout(), "{message}");
                message
            }
            other => format!("Shared workspace sign-in failed ({other:?})"),
        })?;
        Mode::Joined
    } else {
        Mode::Local
    };
    let mut last_restart: Option<Instant> = None;
    loop {
        match serve(&profile, mode, &bin, &assets, &pg)? {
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

fn serve(profile: &Profile, mode: Mode, bin: &Path, assets: &Path, pg: &Path) -> Result<End> {
    let root = if profile.remote.is_some() {
        let root = profile.path.join("runner");
        ensure_private_dir(&root)?;
        root
    } else {
        profile.path.clone()
    };
    let mut cluster = Cluster::start(pg, &root, mode)?;
    let socket = cluster.socket_dir().to_owned();
    if stopping() {
        return cluster.stop().map(|()| End::Stopped);
    }
    if profile.remote.is_none() {
        migrate(
            &mut cluster.workspace()?,
            Store::LocalWorkspace,
            &assets.join("framework/db/drizzle"),
        )?;
    }
    if stopping() {
        return cluster.stop().map(|()| End::Stopped);
    }
    migrate(
        &mut cluster.runner()?,
        Store::Runner,
        &assets.join("framework/runner-db/drizzle"),
    )?;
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
        let (mut server, line) = Service::launch(api)?;
        let addr = validate_server_addr(&line)?;
        server.mark_ready();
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
        socket2::SockRef::from(&runner).set_send_buffer_size(CONTROL_REPLY)?;
        socket2::SockRef::from(&host).set_recv_buffer_size(CONTROL_REPLY + 4096)?;
        socket2::SockRef::from(&host).set_send_buffer_size(8192)?;
        socket2::SockRef::from(&runner).set_recv_buffer_size(16384)?;
        host.set_write_timeout(Some(Duration::from_millis(250)))?;
        cmd.stdin(Stdio::from(OwnedFd::from(runner)))
            .env("HYPERIDLE_CONTROL", "stdin");
        let (mut worker, line) = Service::launch(cmd)?;
        worker.control = Some(host);
        if line != "ready" {
            return Err("Worker did not start".into());
        }
        worker.mark_ready();
        Ok(worker)
    };
    let mut runner = spawn()?;
    let boot = Uuid::new_v4().to_string();
    if !stopping() {
        profile.publish(addr, &boot)?;
    }
    let mut revoked = false;
    let mut lost = false;
    let mut last_restart = None;
    let mut run_err: Option<Box<dyn std::error::Error>> = None;
    while !stopping() {
        // A shared workspace has no local server, so watch the database itself too.
        if cluster.exited()? {
            lost = true;
            break;
        }
        if let Some(server) = &mut server
            && server.child.try_wait()?.is_some()
        {
            server.stopped = true;
            lost = true;
            break;
        }
        if !runner.stopped
            && let Some(status) = runner.child.try_wait()?
        {
            runner.parent.take();
            runner.control.take();
            runner.stopped = true;
            // It said why. The workspace stays open without agents.
            if status.code() == Some(hyperidle_storage::OUTDATED_EXIT) {
                continue;
            }
            if profile.remote.is_some() && status.code() == Some(hyperidle_storage::REVOKED_EXIT) {
                revoked = true;
                break;
            }
            if last_restart.is_some_and(|t: Instant| t.elapsed() < Duration::from_secs(5)) {
                run_err = Some("Worker repeatedly stopped".into());
                break;
            }
            last_restart = Some(Instant::now());
            let mut next = None;
            let mut last_err = None;
            for attempt in 0..10 {
                if stopping() {
                    break;
                }
                if cluster.exited()? {
                    lost = true;
                    break;
                }
                if let Some(server) = &mut server
                    && server.child.try_wait()?.is_some()
                {
                    server.stopped = true;
                    lost = true;
                    break;
                }
                match spawn() {
                    Ok(worker) => {
                        next = Some(worker);
                        break;
                    }
                    Err(err) => {
                        last_err = Some(err);
                        if attempt < 9 {
                            thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
            if let Some(worker) = next {
                runner = worker;
            } else if lost {
                break;
            } else if !stopping() {
                run_err = Some(last_err.unwrap_or_else(|| "Worker did not restart".into()));
                break;
            }
        }
        while let Ok((mut client, _)) = profile.socket.accept() {
            if control(&mut client, &boot, &mut runner).unwrap_or(false) {
                STOP.store(true, Ordering::Release);
                break;
            }
            if stopping() || (!runner.stopped && runner.child.try_wait()?.is_some()) {
                break;
            }
        }
        if stopping() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    let withdraw_err = profile.withdraw_discovery().err();
    if lost
        && !runner.stopped
        && runner.child.try_wait()?.is_none()
        && let Ok(pid) = libc::pid_t::try_from(runner.child.id())
    {
        // Work that keeps bringing the services down must use up its tries. Say so first,
        // because a closed pipe means a deliberate stop.
        signal_pid(pid, libc::SIGUSR1)?;
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while runner.child.try_wait()?.is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
        // Closing the pipe on a stuck runner would turn this into a deliberate stop after all.
        if runner.child.try_wait()?.is_none() {
            signal_pid(-pid, libc::SIGKILL)?;
        }
    }
    let mut runner_err = runner.shutdown().err();
    if profile.remote.is_some()
        && runner.child.try_wait()?.and_then(|s| s.code()) == Some(hyperidle_storage::REVOKED_EXIT)
    {
        revoked = true;
        runner_err = None;
    }
    let server_err = server.map(Service::stop).transpose().err();
    let cluster_err = cluster.stop().err();
    if revoked {
        return Ok(End::Revoked);
    }
    let failure = run_err
        .or(withdraw_err)
        .or(runner_err)
        .or(server_err)
        .or(cluster_err);
    if lost && !stopping() {
        // The rest was cut off by the same crash, so their exit errors are expected.
        eprintln!("Workspace services stopped ({failure:?})");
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
    fn validates_uuid_matching_native_local() {
        assert!(is_uuid("5da661a5-412b-4ce3-b486-d8ca0bfba719"));
        assert!(is_uuid("5DA661A5-412B-4CE3-B486-D8CA0BFBA719"));
        assert!(!is_uuid("5da661a5412b4ce3b486d8ca0bfba719"));
        assert!(!is_uuid("{5da661a5-412b-4ce3-b486-d8ca0bfba719}"));
        assert!(!is_uuid("urn:uuid:5da661a5-412b-4ce3-b486-d8ca0bfba719"));
    }

    #[test]
    fn service_kills_hung_process_group_and_errors_on_dirty_stop() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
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
        let (mut client_a, mut server_a) = UnixStream::pair().unwrap();
        client_a
            .write_all(
                format!(
                    "call{wrong_boot}{{\"type\":\"take\",\"agentId\":\"bot\",\"reqId\":\"bad\"}}\n"
                )
                .as_bytes(),
            )
            .unwrap();
        assert!(!control(&mut server_a, boot, &mut svc).unwrap());
        drop(server_a);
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

        let (mut client_b, mut server_b) = UnixStream::pair().unwrap();
        let pad = " ".repeat(2200);
        let msg = format!(
            "call{boot}{{{pad}\"type\":\"state\",\"agentId\":\"bot\",\"reqId\":\"same-id\"}}\n"
        );
        client_b.write_all(msg.as_bytes()).unwrap();
        assert!(!control(&mut server_b, boot, &mut svc).unwrap());
        drop(server_b);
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
        let (mut client, mut server) = UnixStream::pair().unwrap();
        client
            .write_all(
                format!("call{boot}{{\"type\":\"state\",\"agentId\":\"bot\",\"reqId\":\"die\"}}\n")
                    .as_bytes(),
            )
            .unwrap();
        let start = Instant::now();
        let _ = control(&mut server, boot, &mut svc);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "control hung for {:?} after runner exited",
            start.elapsed()
        );
        let _ = svc.stop();
    }

    #[test]
    fn version_defaults_on_blank_and_rejects_non_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(parse_version(None).unwrap(), "1.0");
        assert_eq!(parse_version(Some(OsStr::new(""))).unwrap(), "1.0");
        assert_eq!(parse_version(Some(OsStr::new("   "))).unwrap(), "1.0");
        assert_eq!(parse_version(Some(OsStr::new(" 2.1.0 "))).unwrap(), "2.1.0");
        assert!(parse_version(Some(OsStr::from_bytes(b"\xff"))).is_err());
    }

    #[test]
    fn joined_profile_open_isolates_local_artifacts_and_checks_canonical_address() {
        let tmp = tempfile::tempdir_in("/tmp").unwrap();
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
