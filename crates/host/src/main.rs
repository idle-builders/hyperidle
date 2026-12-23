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
}

impl Profile {
    fn open(raw_path: PathBuf) -> Result<Self> {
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

        let key_path = path.join("key");
        match fs::symlink_metadata(path.join("postgres")) {
            Ok(meta) => {
                if !meta.is_dir() || meta.uid() != uid {
                    return Err("Invalid postgres directory".into());
                }
                if !exists_lstat(&key_path)? {
                    return Err("Missing original profile key".into());
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let key = private_file(&key_path, || {
            let mut secret = [0u8; 32];
            getrandom::fill(&mut secret).map_err(|_| "Randomness unavailable")?;
            Ok(secret.iter().map(|b| format!("{b:02x}")).collect())
        })?;
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("Invalid profile key".into());
        }

        ensure_private_dir(&path.join("installed-plugins"))?;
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
        })
    }

    fn publish(&self, addr: SocketAddr, boot: &str) -> Result<()> {
        let mut out = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o600))
            .tempfile_in(&self.path)?;
        serde_json::to_writer(
            &mut out,
            &serde_json::json!({
                "workspaceId": self.id,
                "bootId": boot,
                "port": addr.port(),
                "protocol": 1
            }),
        )?;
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
            if let Some(status) = self.child.try_wait()? {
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
        if runner.child.try_wait()?.is_some() {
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
            if stopping() || runner.child.try_wait()?.is_some() {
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
fn main() -> Result<()> {
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as _);
        libc::signal(libc::SIGINT, stop as *const () as _);
    }
    let mut args = env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("Expected profile path")?);
    if args.next().is_some() {
        return Err("Expected one profile path".into());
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
    let cluster = Cluster::start(&pg, &profile.path, Mode::Local)?;
    if stopping() {
        return cluster.stop();
    }
    migrate(
        &mut cluster.workspace()?,
        Store::LocalWorkspace,
        &assets.join("framework/db/drizzle"),
    )?;
    if stopping() {
        return cluster.stop();
    }
    migrate(
        &mut cluster.runner()?,
        Store::Runner,
        &assets.join("framework/runner-db/drizzle"),
    )?;
    if stopping() {
        return cluster.stop();
    }
    let service = |name: &str, db: &str| {
        let mut c = Command::new(bin.join(name));
        c.env_remove("HYPERIDLE_SIGN_IN_ISSUER")
            .env_remove("HYPERIDLE_SIGN_IN_CLIENT_ID");
        c.env(
            "DATABASE_URL",
            format!(
                "host={} port=5432 user=hyperidle dbname={db}",
                cluster.socket_dir().display()
            ),
        )
        .env("HYPERIDLE_API_KEY", &profile.key);
        c
    };
    let mut api = service("hyperidle-server", "workspace");
    api.stdin(Stdio::null()).env_remove("HYPERIDLE_CONTROL");
    api.env("PORT", "0")
        .env("HYPERIDLE_BUNDLED_PLUGINS_DIR", assets.join("plugins"))
        .env(
            "HYPERIDLE_INSTALLED_PLUGINS_DIR",
            profile.path.join("installed-plugins"),
        );
    let (mut server, line) = Service::launch(api)?;
    let addr = validate_server_addr(&line)?;
    server.mark_ready();
    if stopping() {
        let server_err = server.stop().err();
        let cluster_err = cluster.stop().err();
        if let Some(err) = server_err.or(cluster_err) {
            return Err(err);
        }
        return Ok(());
    }
    let spawn = || -> Result<Service> {
        let mut cmd = service("hyperidle-runner", "runner");
        cmd.env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
            .env("HYPERIDLE_SPACES_DIR", profile.path.join("spaces"));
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
    if stopping() {
        let runner_err = runner.stop().err();
        let server_err = server.stop().err();
        let cluster_err = cluster.stop().err();
        if let Some(err) = runner_err.or(server_err).or(cluster_err) {
            return Err(err);
        }
        return Ok(());
    }
    let boot = Uuid::new_v4().to_string();
    profile.publish(addr, &boot)?;

    let mut last_restart = None;
    let mut run_err: Option<Box<dyn std::error::Error>> = None;
    while !stopping() {
        if server.child.try_wait()?.is_some() {
            server.stopped = true;
            run_err = Some("Workspace server stopped".into());
            break;
        }
        if runner.child.try_wait()?.is_some() {
            runner.parent.take();
            runner.control.take();
            runner.stopped = true;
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
                if server.child.try_wait()?.is_some() {
                    server.stopped = true;
                    last_err = Some("Workspace server stopped".into());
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
            if stopping() || runner.child.try_wait()?.is_some() {
                break;
            }
        }
        if stopping() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    let withdraw_err = profile.withdraw_discovery().err();
    let runner_err = runner.stop().err();
    let server_err = server.stop().err();
    let cluster_err = cluster.stop().err();
    drop(profile);

    if let Some(err) = run_err
        .or(withdraw_err)
        .or(runner_err)
        .or(server_err)
        .or(cluster_err)
    {
        return Err(err);
    }
    Ok(())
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
}
