//! Local profile commands. The host owns all services independently of the window.
use hyperidle_domain::{startup::StartFailure, uuid::is_uuid};
use hyperidle_profile::{
    CONNECTION, HOST_LOCK, JOINED, KEY, SIGNED_OUT, WORKSPACE_ID, euid, exists, is_private,
    open_private, valid_field, valid_key,
};
use serde_json::Value;
use std::{
    env,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "Expected hyperidle start|open|stop|resume /absolute/profile or hyperidle join /absolute/profile address [company]";
const MAX_PROFILE_FILE_BYTES: u64 = 64 * 1024;
/// For one question to the workspace's server, the answer included.
const ANSWER_LIMIT: Duration = Duration::from_secs(2);
const MAX_HEAD: usize = 16 * 1024;
const MAX_ANSWER: usize = 4096;
const REFUSED: &str = "Workspace authentication failed";

fn normalize_profile(raw: &Path) -> Result<PathBuf> {
    hyperidle_profile::normalize_path(raw).map_err(|_| USAGE.into())
}

fn bundle_resources() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    let contents = dir.parent()?;
    (dir.ends_with("MacOS")
        && contents.ends_with("Contents")
        && contents.join("Info.plist").is_file())
    .then(|| contents.join("Resources"))
}

fn host_command() -> Result<Command> {
    let mut host = Command::new(binary("hyperidle-host")?);
    if let Some(resources) = bundle_resources() {
        host.env("HYPERIDLE_RESOURCES", resources)
            .env("HYPERIDLE_VERSION", env!("CARGO_PKG_VERSION"))
            .env_remove("HYPERIDLE_PG_BIN")
            .env_remove("HYPERIDLE_BIN_DIR");
    }
    Ok(host)
}

fn binary(name: &str) -> Result<PathBuf> {
    if let Some(resources) = bundle_resources() {
        return Ok(resources.with_file_name("MacOS").join(name));
    }
    let bin = match env::var_os("HYPERIDLE_BIN_DIR").filter(|s| !s.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => env::current_exe()?
            .parent()
            .ok_or("Missing executable directory")?
            .to_owned(),
    };
    Ok(bin.join(name))
}

fn read_profile_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    open_private(path)?
        .take(MAX_PROFILE_FILE_BYTES)
        .read_to_end(&mut data)?;
    Ok(data)
}

fn connect_host_socket(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    let stream = hyperidle_profile::host_socket(path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

enum DiscoveryError {
    Transient(io::Error),
    Mismatch(String),
}

impl From<DiscoveryError> for Box<dyn std::error::Error> {
    fn from(err: DiscoveryError) -> Self {
        match err {
            DiscoveryError::Transient(e) => e.into(),
            DiscoveryError::Mismatch(msg) => msg.into(),
        }
    }
}

fn verify_host(path: &Path) -> std::result::Result<(String, Option<u16>), DiscoveryError> {
    let mut stream = connect_host_socket(path, Duration::from_secs(2)).map_err(|e| {
        if e.kind() == ErrorKind::InvalidData {
            DiscoveryError::Mismatch(e.to_string())
        } else {
            DiscoveryError::Transient(e)
        }
    })?;
    stream
        .write_all(b"ping")
        .map_err(DiscoveryError::Transient)?;
    let mut boot = [0u8; 36];
    stream
        .read_exact(&mut boot)
        .map_err(DiscoveryError::Transient)?;
    let id = std::str::from_utf8(&boot)
        .ok()
        .filter(|s| is_uuid(s))
        .ok_or_else(|| DiscoveryError::Mismatch("Invalid host bootId".into()))?;

    let raw_conn = read_profile_file(&path.join(CONNECTION)).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            DiscoveryError::Transient(e)
        } else {
            DiscoveryError::Mismatch(e.to_string())
        }
    })?;
    let raw_workspace = read_profile_file(&path.join(WORKSPACE_ID)).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            DiscoveryError::Transient(e)
        } else {
            DiscoveryError::Mismatch(e.to_string())
        }
    })?;
    let workspace = std::str::from_utf8(&raw_workspace)
        .map(str::trim)
        .ok()
        .filter(|s| is_uuid(s))
        .ok_or_else(|| DiscoveryError::Mismatch("Invalid workspace-id".into()))?;
    let data: Value = serde_json::from_slice(&raw_conn)
        .map_err(|_| DiscoveryError::Mismatch("Invalid connection.json".into()))?;
    if data["bootId"] != id || data["protocol"] != 1 || data["workspaceId"] != workspace {
        return Err(DiscoveryError::Mismatch(
            "Profile discovery mismatch".into(),
        ));
    }
    let has_joined =
        exists(&path.join(JOINED)).map_err(|e| DiscoveryError::Mismatch(e.to_string()))?;
    if has_joined || data.get("address").is_some() {
        let Some(address) = data["address"].as_str().filter(|s| valid_field(s)) else {
            return Err(DiscoveryError::Mismatch("Account mismatch".into()));
        };
        let marker = read_profile_file(&path.join(JOINED))
            .map_err(|_| DiscoveryError::Mismatch("Missing account".into()))?;
        let binding: Value = serde_json::from_slice(&marker)
            .map_err(|_| DiscoveryError::Mismatch("Invalid account".into()))?;
        if exists(&path.join(KEY)).map_err(|e| DiscoveryError::Mismatch(e.to_string()))?
            || !hyperidle_profile::valid_binding(&binding, workspace)
            || binding["address"] != address
            || data.get("port").is_some()
        {
            return Err(DiscoveryError::Mismatch("Account mismatch".into()));
        }
        return Ok((id.to_owned(), None));
    }
    let port = data["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p != 0)
        .ok_or_else(|| DiscoveryError::Mismatch("Invalid port".into()))?;
    Ok((id.to_owned(), Some(port)))
}

/// One read before `end`; nothing more once the other side has closed.
fn read_until(stream: &mut TcpStream, end: Instant, into: &mut Vec<u8>) -> Result<usize> {
    let left = end.saturating_duration_since(Instant::now());
    // A zero timeout is refused.
    stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
    let mut piece = [0; 1024];
    let n = stream.read(&mut piece).map_err(|e| match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => "the request took too long".into(),
        _ => format!("the connection broke: {e}"),
    })?;
    into.extend_from_slice(&piece[..n]);
    Ok(n)
}

/// Asks the workspace's own server on this computer who the key belongs to. The standard
/// library is enough for that: this program has no network library.
fn health(port: u16, key: &str) -> Result<()> {
    let end = Instant::now() + ANSWER_LIMIT;
    let asked = || -> Result<(TcpStream, u16, Option<usize>, Vec<u8>)> {
        let address = (Ipv4Addr::LOCALHOST, port).into();
        let mut stream = TcpStream::connect_timeout(&address, ANSWER_LIMIT)?;
        stream.set_write_timeout(Some(ANSWER_LIMIT))?;
        let request = format!(
            "GET /api/health/auth HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nx-api-key: {key}\r\nconnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes())?;
        let mut answer = Vec::new();
        let head = loop {
            if let Some(at) = answer.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            if answer.len() > MAX_HEAD || read_until(&mut stream, end, &mut answer)? == 0 {
                return Err(REFUSED.into());
            }
        };
        let body = answer.split_off(head + 4);
        let mut lines = std::str::from_utf8(&answer[..head])?.split("\r\n");
        let status = lines
            .next()
            .and_then(|line| {
                line.strip_prefix("HTTP/1.")?
                    .split(' ')
                    .nth(1)?
                    .parse()
                    .ok()
            })
            .ok_or(REFUSED)?;
        let length = lines
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse().ok());
        Ok((stream, status, length, body))
    };
    let (mut stream, status, length, mut body) = asked()
        .ok()
        .filter(|&(_, status, ..)| status < 400)
        .ok_or(REFUSED)?;
    // Without a length the end of the connection ends the answer.
    let wanted = length.unwrap_or(MAX_ANSWER + 1);
    while length.is_none_or(|length| length <= MAX_ANSWER) && body.len() < wanted {
        if read_until(&mut stream, end, &mut body)? == 0 {
            if length.is_some() {
                return Err("the connection broke: unexpected end of file".into());
            }
            break;
        }
    }
    body.truncate(wanted);
    if body.len() > MAX_ANSWER || length.is_some_and(|length| length > MAX_ANSWER) {
        return Err("the answer is too large".into());
    }
    let body: Value = serde_json::from_slice(&body)?;
    if status != 200 || !body["userId"].is_string() {
        return Err("Workspace unavailable".into());
    }
    Ok(())
}

/// Whether the profile's host is up and its server takes the profile's key.
fn probe(path: &Path) -> Result<()> {
    let (_, port) = verify_host(path)?;
    let Some(port) = port else { return Ok(()) };
    let raw_key = read_profile_file(&path.join(KEY))?;
    let key = std::str::from_utf8(&raw_key)?.trim();
    if !valid_key(key) {
        return Err("Invalid profile key".into());
    }
    health(port, key)
}

fn ensure(path: &Path) -> Result<()> {
    if probe(path).is_ok() {
        return Ok(());
    }
    let mut command = host_command()?;
    command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    own_session(&mut command);
    let mut child = command.spawn()?;
    // A migration may take as long as it needs: the host limits every other step itself. Only a
    // host that says it is ready and still does not answer is given up on.
    let mut published: Option<Instant> = None;
    loop {
        if child.try_wait()?.is_some() {
            if probe(path).is_ok() {
                return Ok(());
            }
            if let Some(stdout) = child.stdout.take() {
                let mut said = Vec::new();
                let _ = stdout.take(64 * 1024).read_to_end(&mut said);
                if let Some(failure) = StartFailure::find(&said) {
                    return Err(failure.into());
                }
            }
            return Err("Host failed to start or profile already in use".into());
        }
        match probe(path) {
            Ok(()) => return Ok(()),
            Err(error) if path.join(CONNECTION).exists() => {
                if published.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(5) {
                    return Err(error);
                }
            }
            Err(_) => published = None,
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn stop(path: &Path) -> Result<()> {
    let lock = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join(HOST_LOCK))
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let lock_meta = lock.metadata()?;
    if !is_private(&lock_meta) {
        return Err("Invalid host lock".into());
    }
    let deadline = Instant::now() + Duration::from_secs(75);
    let mut stop_sent = false;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        if !stop_sent {
            match verify_host(path) {
                Ok((boot, _)) => match connect_host_socket(path, Duration::from_secs(3)) {
                    Ok(mut stream) => {
                        if stream.write_all(format!("stop{boot}").as_bytes()).is_ok() {
                            let mut ack = [0u8; 2];
                            if stream.read_exact(&mut ack).is_ok() {
                                if &ack != b"ok" {
                                    return Err("Stop refused".into());
                                }
                                stop_sent = true;
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::InvalidData => return Err(e.into()),
                    Err(_) => {}
                },
                Err(DiscoveryError::Mismatch(msg)) => return Err(msg.into()),
                Err(DiscoveryError::Transient(_)) => {}
            }
        }
        if Instant::now() >= deadline {
            return Err("Host did not stop".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The released app's name, from the file the release script takes it from.
fn release_name() -> &'static str {
    const SHARED: &str = include_str!("../../../tools/app-mac/common.sh");
    SHARED
        .split_once("\nname='")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(name, _)| name)
        .expect("name in tools/app-mac/common.sh")
}

/// Where this build keeps its workspaces.
fn support_folder() -> Option<PathBuf> {
    Some(env::home_dir()?.join("Library/Application Support").join(
        if cfg!(feature = "distribution") {
            release_name()
        } else {
            "HyperIdle Development"
        },
    ))
}

/// The menu bar icon, a small app inside this one. It shows itself once per Mac and leaves
/// with the last host, so every start may call it. A workspace works without it.
fn show_menu_bar_icon() {
    let (Some(resources), Some(support)) = (bundle_resources(), support_folder()) else {
        return;
    };
    let mut icon = Command::new(
        resources
            .with_file_name("Helpers")
            .join("HyperIdle Menu.app/Contents/MacOS/hyperidle-menu"),
    );
    icon.arg(support)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    own_session(&mut icon);
    let _ = icon.spawn();
}

/// Outlives this program and whatever ends its terminal.
fn own_session(command: &mut Command) {
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let login = args == ["login"];
    if (args.is_empty() || login) && bundle_resources().is_some() {
        let profile = support_folder().ok_or("Missing home folder")?;
        return Err(Command::new(binary("hyperidle-native")?)
            .arg(if login { "--login" } else { "--welcome" })
            .arg(profile)
            .exec()
            .into());
    }
    let [op, dir, extra @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let Some(op) = op.to_str().filter(|op| match *op {
        "join" => matches!(extra.len(), 1 | 2),
        "start" | "open" | "stop" | "resume" => extra.is_empty(),
        _ => false,
    }) else {
        return Err(USAGE.into());
    };
    let path = normalize_profile(Path::new(dir))?;
    let window = if op == "open" {
        let bin = binary("hyperidle-native")?;
        if !fs::metadata(&bin).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
            return Err("Native window is missing".into());
        }
        Some(bin)
    } else {
        None
    };
    let mut created = Vec::new();
    if matches!(op, "stop" | "resume") {
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Ok(meta) if !meta.is_dir() || meta.uid() != euid() => {
                return Err("Expected a profile directory".into());
            }
            Ok(_) => {}
            Err(e) => return Err(e.into()),
        }
    } else {
        if op == "join" {
            let mut cur = path.as_path();
            while fs::symlink_metadata(cur).is_err() {
                created.push(cur.to_path_buf());
                let Some(parent) = cur.parent() else {
                    break;
                };
                cur = parent;
            }
        }
        match fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&path)
        {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    let control = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .map_err(|_| "Expected a profile directory")?;
    let meta = control.metadata()?;
    if !meta.is_dir() || meta.uid() != euid() {
        return Err("Expected a profile directory".into());
    }
    control.lock()?;
    let stopped = path.join("stopped");
    if op == "stop" {
        stop(&path)?;
        if fs::symlink_metadata(path.join(WORKSPACE_ID)).is_ok() {
            File::options()
                .create(true)
                .append(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&stopped)?;
        }
        return Ok(());
    }
    // Login resumes only what the person left running. Decide under the lock, so a stop
    // that is still finishing counts.
    if op == "resume"
        && [&stopped, &path.join(SIGNED_OUT)]
            .iter()
            .any(|mark| fs::symlink_metadata(mark).is_ok())
    {
        return Ok(());
    }
    if op == "join" {
        let joined_ok = match fs::symlink_metadata(path.join(JOINED)) {
            Ok(meta) => {
                if !is_private(&meta) {
                    return Err("Invalid account".into());
                }
                true
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        if !joined_ok && fs::read_dir(&path)?.next().is_some() {
            return Err("Choose a new profile to join a workspace".into());
        }
        let status = host_command()?
            .arg(&path)
            .arg("--join")
            .args(extra)
            .status();
        let ok = matches!(&status, Ok(s) if s.success());
        if !ok {
            for dir in &created {
                if fs::remove_dir(dir).is_err() {
                    break;
                }
            }
            status?;
            return Err("Could not join workspace".into());
        }
    }
    if let Err(error) = ensure(&path) {
        // For the window that asked, and shown by one here when there is none.
        if let Some(failure) = error.downcast_ref::<StartFailure>() {
            if op == "open" && bundle_resources().is_some() {
                drop(control);
                return Err(Command::new(window.ok_or("Native window is missing")?)
                    .arg("--failed")
                    .arg(&path)
                    .arg(failure.line())
                    .arg("open")
                    .exec()
                    .into());
            }
            // On stderr so scripts reading stdout only ever see a workspace path on success.
            let _ = writeln!(io::stderr(), "{}", failure.line());
        }
        return Err(error);
    }
    show_menu_bar_icon();
    if let Err(e) = fs::remove_file(&stopped)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(e.into());
    }
    drop(control);
    if let Some(window) = window {
        return Err(Command::new(window)
            .arg("--profile")
            .arg(&path)
            .exec()
            .into());
    }
    println!("{}", path.display());
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// What `health` says to a server that answers with exactly this.
    fn told(answer: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                asked.push(byte[0]);
            }
            assert!(
                String::from_utf8(asked)
                    .unwrap()
                    .contains("\r\nx-api-key: k\r\n")
            );
            stream.write_all(answer.as_bytes()).unwrap();
        });
        let told = health(port, "k").map_or_else(|e| e.to_string(), |()| "ok".into());
        server.join().unwrap();
        told
    }

    #[test]
    fn the_workspace_server_answer_decides() {
        for (answer, expected) in [
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\n{\"userId\":\"a\"}",
                "ok",
            ),
            ("HTTP/1.1 200 OK\r\n\r\n{\"userId\":\"a\"}", "ok"),
            (
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}",
                "Workspace unavailable",
            ),
            (
                "HTTP/1.1 302 Found\r\ncontent-length: 2\r\n\r\n{}",
                "Workspace unavailable",
            ),
            (
                "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n",
                REFUSED,
            ),
            ("nonsense\r\n\r\n", REFUSED),
            ("HTTP/1.1 200 OK\r\n", REFUSED),
            (
                "HTTP/1.1 200 OK\r\ncontent-length: 5000\r\n\r\n",
                "the answer is too large",
            ),
            (
                "HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n{}",
                "the connection broke: unexpected end of file",
            ),
        ] {
            assert_eq!(told(answer), expected, "{answer:?}");
        }
    }
}
