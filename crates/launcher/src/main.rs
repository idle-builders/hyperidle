//! Local profile commands. The host owns all services independently of the window.
use hyperidle_domain::startup::StartFailure;
use hyperidle_http::{Blocking, ClientRequest, Config};
use serde_json::Value;
use std::{
    env,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "Expected hyperidle start|open|stop|resume /absolute/profile or hyperidle join /absolute/profile address [company]";
const MAX_PROFILE_FILE_BYTES: u64 = 64 * 1024;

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

fn valid_field(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && !s.chars().any(char::is_control)
}

fn normalize_profile(raw: &Path) -> Result<PathBuf> {
    if !raw.is_absolute() || raw.components().any(|c| c == Component::ParentDir) {
        return Err(USAGE.into());
    }
    let normalized: PathBuf = raw.components().collect();
    if normalized == Path::new("/") {
        return Err(USAGE.into());
    }
    Ok(normalized)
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

fn read_regular_file(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != euid() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Invalid profile file",
        ));
    }
    let mut data = Vec::new();
    file.take(MAX_PROFILE_FILE_BYTES).read_to_end(&mut data)?;
    Ok(data)
}

fn connect_host_socket(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    let sock = path.join("host.sock");
    let meta = fs::symlink_metadata(&sock)?;
    if !meta.file_type().is_socket() || meta.uid() != euid() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Invalid host socket",
        ));
    }
    let stream = UnixStream::connect(&sock)?;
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

    let raw_conn = read_regular_file(&path.join("connection.json")).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            DiscoveryError::Transient(e)
        } else {
            DiscoveryError::Mismatch(e.to_string())
        }
    })?;
    let raw_workspace = read_regular_file(&path.join("workspace-id")).map_err(|e| {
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
    let has_joined = match fs::symlink_metadata(path.join("joined.json")) {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(DiscoveryError::Mismatch(e.to_string())),
    };
    if has_joined || data.get("address").is_some() {
        let Some(address) = data["address"].as_str().filter(|s| valid_field(s)) else {
            return Err(DiscoveryError::Mismatch("Account mismatch".into()));
        };
        let marker = read_regular_file(&path.join("joined.json"))
            .map_err(|_| DiscoveryError::Mismatch("Missing account".into()))?;
        let binding: Value = serde_json::from_slice(&marker)
            .map_err(|_| DiscoveryError::Mismatch("Invalid account".into()))?;
        let has_key = match fs::symlink_metadata(path.join("key")) {
            Ok(_) => true,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(DiscoveryError::Mismatch(e.to_string())),
        };
        if has_key
            || binding.as_object().is_none_or(|o| o.len() != 4)
            || binding["address"].as_str() != Some(address)
            || binding["id"].as_str() != Some(workspace)
            || !binding["team"].as_str().is_some_and(valid_field)
            || !binding["person"].as_str().is_some_and(valid_field)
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

fn probe(path: &Path) -> Result<String> {
    let (id, port) = verify_host(path)?;
    let Some(port) = port else { return Ok(id) };
    let raw_key = read_regular_file(&path.join("key"))?;
    let key = std::str::from_utf8(&raw_key)?.trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid profile key".into());
    }
    let http = Blocking::new(Config {
        timeout: Some(Duration::from_secs(2)),
        ..Config::default()
    });
    let request = ClientRequest::get(format!("http://127.0.0.1:{port}/api/health/auth"))
        .header("X-API-Key", key);
    let res = http
        .open(&request)
        .ok()
        .filter(|res| res.status() < 400)
        .ok_or("Workspace authentication failed")?;
    let status = res.status();
    let body: Value = serde_json::from_slice(&res.read_to_end_limited(4096)?)?;
    if status != 200 || !body["userId"].is_string() {
        return Err("Workspace unavailable".into());
    }
    Ok(id)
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
            Ok(_) => return Ok(()),
            Err(error) if path.join("connection.json").exists() => {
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
        .open(path.join("host.lock"))
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let lock_meta = lock.metadata()?;
    if !lock_meta.is_file() || lock_meta.uid() != euid() {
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
        if fs::symlink_metadata(path.join("workspace-id")).is_ok() {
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
        && [&stopped, &path.join("signed-out")]
            .iter()
            .any(|mark| fs::symlink_metadata(mark).is_ok())
    {
        return Ok(());
    }
    if op == "join" {
        let joined_ok = match fs::symlink_metadata(path.join("joined.json")) {
            Ok(meta) => {
                if !meta.is_file() || meta.uid() != euid() {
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
