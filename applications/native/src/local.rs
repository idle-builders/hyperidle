use hyperidle_domain::uuid::is_uuid;
use hyperidle_domain::valid_key;
use hyperidle_profile::{CONNECTION, JOINED, KEY, SIGNED_OUT, WORKSPACE_ID, read_private};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::ErrorKind,
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

pub const PROFILE: &str = "Use --profile with an absolute path to a started scratch workspace.";

pub fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// How the app writes `text`, for tests that name the bytes it sends.
#[cfg(test)]
pub(crate) fn sorted(text: &str) -> String {
    json(text).expect(text).to_string()
}

pub(crate) fn marker(profile: &Path) -> Option<String> {
    let id = fs::read_to_string(profile.join(WORKSPACE_ID)).ok()?;
    let id = id.trim();
    is_uuid(id).then(|| id.to_owned())
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Connection {
    pub workspace: String,
    pub(crate) boot: String,
    pub endpoint: Endpoint,
    pub key: String,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Endpoint {
    Local(u16),
    Joined { base: String, person: String },
}
impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(port) => write!(f, "http://127.0.0.1:{port}"),
            Self::Joined { base, .. } => f.write_str(base),
        }
    }
}

fn discovery(text: &str, workspace: &str) -> Option<(String, u16)> {
    let data = json(text)?;
    let boot = data.get("bootId")?.as_str()?;
    let port = u16::try_from(data.get("port")?.as_u64()?).ok()?;
    (data.get("protocol")?.as_u64()? == 1
        && data.get("workspaceId")?.as_str()? == workspace
        && data.get("address").is_none()
        && is_uuid(boot)
        && port != 0)
        .then(|| (boot.into(), port))
}

fn joined_discovery(
    data: &str,
    workspace: &str,
    joined: hyperidle_profile::Joined,
) -> Result<Connection, &'static str> {
    let data = json(data).ok_or(PROFILE)?;
    let boot = data
        .get("bootId")
        .and_then(Value::as_str)
        .filter(|s| is_uuid(s))
        .ok_or(PROFILE)?;
    let base = joined.identity.address;
    if joined.id != workspace
        || joined.identity.person.is_empty()
        || joined.key.is_empty()
        || data.get("workspaceId").and_then(Value::as_str) != Some(workspace)
        || data.get("protocol").and_then(Value::as_u64) != Some(1)
        || data.get("port").is_some()
        || data.get("address").and_then(Value::as_str) != Some(base.as_str())
        || data
            .get("person")
            .is_some_and(|v| v.as_str() != Some(joined.identity.person.as_str()))
        || data
            .get("team")
            .is_some_and(|v| v.as_str() != Some(joined.identity.team.as_str()))
        || hyperidle_connect::address(&base).as_ref() != Ok(&base)
        || crate::transport::address(&base).is_none()
    {
        return Err(PROFILE);
    }
    Ok(Connection {
        workspace: workspace.into(),
        boot: boot.into(),
        endpoint: Endpoint::Joined {
            base,
            person: joined.identity.person,
        },
        key: joined.key,
    })
}

pub fn connection(profile: &Path) -> Result<Connection, &'static str> {
    if profile.join(SIGNED_OUT).symlink_metadata().is_ok() && profile.join(JOINED).is_file() {
        return Err(crate::api::SIGNED_OUT);
    }
    let offline = crate::api::OFFLINE;
    hyperidle_profile::host_socket(profile).map_err(|_| offline)?;
    let read = |name: &str| read_private(&profile.join(name));
    let workspace = read(WORKSPACE_ID).map_err(|_| PROFILE)?;
    let workspace = Some(workspace.trim())
        .filter(|id| is_uuid(id))
        .ok_or(PROFILE)?
        .to_owned();
    let data = read(CONNECTION).map_err(|_| offline)?;
    if let Some(joined) = hyperidle_profile::load(profile)
        .map_err(|_| "Could not read the signed-in workspace. Sign in again.")?
    {
        return joined_discovery(&data, &workspace, joined);
    }
    let (boot, port) = discovery(&data, &workspace)
        .ok_or("Workspace connection details are invalid or unsupported.")?;
    let key = read(KEY).map_err(|_| offline)?;
    let key = key.trim();
    if !valid_key(key) {
        return Err("Workspace key is invalid.");
    }
    Ok(Connection {
        workspace,
        boot,
        endpoint: Endpoint::Local(port),
        key: key.into(),
    })
}

pub struct WindowLock {
    socket: PathBuf,
    _listener: UnixListener,
    _lock: File,
    closed: Arc<AtomicBool>,
}

/// A second opening of the workspace asked for this window.
static ASKED: AtomicBool = AtomicBool::new(false);
static WAKE: OnceLock<rune::Waker> = OnceLock::new();

pub fn wake_with(wake: rune::Waker) {
    let _ = WAKE.set(wake);
}

/// Has the window draw again, from any thread.
pub fn wake() {
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

pub fn asked() -> bool {
    ASKED.swap(false, Ordering::SeqCst)
}

/// Brings forward the window that has this workspace open, if one does.
pub fn raise(profile: &Path) -> bool {
    let Ok(stream) = UnixStream::connect(profile.join("window.sock")) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    hyperidle_menu::activate_peer(&stream);
    true
}

impl WindowLock {
    /// For the window that keeps the workspace open.
    pub fn listen(&self) {
        self.on_opened_again(|| {
            ASKED.store(true, Ordering::SeqCst);
            wake();
        });
    }

    fn on_opened_again(&self, then: impl Fn() + Send + 'static) {
        let Ok(listener) = self._listener.try_clone() else {
            return;
        };
        let closed = self.closed.clone();
        thread::spawn(move || {
            while listener.accept().is_ok() && !closed.load(Ordering::SeqCst) {
                then();
            }
        });
    }

    pub fn acquire(profile: &Path) -> Result<Self, &'static str> {
        if !profile.is_absolute()
            || marker(profile).is_none()
            || !fs::symlink_metadata(profile)
                .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o077 == 0)
        {
            return Err(PROFILE);
        }
        let unavailable = "Unable to open a window for this workspace.";
        let duplicate = "This workspace is already open. Switch to its HyperIdle window.";
        // Serialize stale-socket cleanup even when two windows launch after a crash.
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(profile.join("window.lock"))
            .map_err(|_| unavailable)?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => duplicate,
            TryLockError::Error(_) => unavailable,
        })?;
        let socket = profile.join("window.sock");
        match fs::symlink_metadata(&socket) {
            Ok(meta) if meta.file_type().is_socket() => match UnixStream::connect(&socket) {
                Ok(_) => return Err(duplicate),
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                    fs::remove_file(&socket).map_err(|_| unavailable)?;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => return Err(unavailable),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return Err(unavailable),
        }
        let listener = UnixListener::bind(&socket).map_err(|_| unavailable)?;
        Ok(Self {
            socket,
            _listener: listener,
            _lock: lock,
            closed: Arc::default(),
        })
    }
}

impl Drop for WindowLock {
    fn drop(&mut self) {
        // A connection of our own wakes the listening thread, so that it ends.
        self.closed.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        let _ = fs::remove_file(&self.socket);
        let _ = self._lock.unlock();
    }
}
#[cfg(test)]
pub(crate) fn write_private(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(&path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
    #[test]
    fn discovery_matches_marker_and_protocol() {
        let ready = format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":321}}"#);
        assert_eq!(discovery(&ready, ID), Some((ID.into(), 321)));
        assert_eq!(discovery(&ready, "other"), None);
        assert_eq!(
            discovery(&ready.replace("protocol\":1", "protocol\":2"), ID),
            None
        );
        assert_eq!(
            discovery(&ready.replace("port\":321", "port\":0"), ID),
            None
        );
        assert_eq!(
            discovery(
                &format!(
                    r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":321,"address":"https://studio.example"}}"#
                ),
                ID
            ),
            None
        );
    }

    #[test]
    fn a_second_opening_tells_the_window_that_has_the_workspace() {
        use std::os::unix::fs::DirBuilderExt;
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let profile = dir.path().join("Local");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&profile)
            .unwrap();
        crate::local::write_private(profile.join("workspace-id"), ID);
        assert!(!raise(&profile));
        let window = WindowLock::acquire(&profile).unwrap();
        let (tx, told) = std::sync::mpsc::channel();
        window.on_opened_again(move || {
            let _ = tx.send(());
        });
        assert!(raise(&profile));
        told.recv_timeout(std::time::Duration::from_secs(20))
            .unwrap();
        drop(window);
        // The listening thread ends with its window: only then is its sender gone.
        assert_eq!(
            told.recv_timeout(std::time::Duration::from_secs(20)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(!raise(&profile));
        // A stale socket or a held window.lock without a socket (as during Stop) is not a window.
        drop(UnixListener::bind(profile.join("window.sock")).unwrap());
        assert!(!raise(&profile));
        let stop_lock = File::create(profile.join("window.lock")).unwrap();
        stop_lock.lock().unwrap();
        assert!(!raise(&profile));
        drop(stop_lock);
    }

    #[test]
    fn raise_never_blocks_window_lock_acquire() {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::Arc;
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let profile = dir.path().join("Local");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&profile)
            .unwrap();
        crate::local::write_private(profile.join("workspace-id"), ID);
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        let p = profile.clone();
        let reader = thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                let _ = raise(&p);
            }
        });
        for i in 0..1_000 {
            let lock = WindowLock::acquire(&profile)
                .unwrap_or_else(|e| panic!("acquire failed on iteration {i}: {e}"));
            drop(lock);
        }
        done.store(true, Ordering::Relaxed);
        reader.join().unwrap();
    }

    #[test]
    fn joined_discovery_rejects_mismatches_and_corrupt_profiles() {
        use std::os::unix::fs::DirBuilderExt;
        let sample = |address: &str| hyperidle_profile::Joined {
            id: ID.into(),
            identity: hyperidle_profile::Identity {
                address: address.into(),
                team: "global".into(),
                person: "ada".into(),
            },
            key: "person-key".into(),
        };
        let valid_addr = "https://studio.example/team";
        let ready = format!(
            r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}"}}"#
        );
        let conn = joined_discovery(&ready, ID, sample(valid_addr)).unwrap();
        assert!(
            conn.endpoint
                == Endpoint::Joined {
                    base: valid_addr.into(),
                    person: "ada".into(),
                }
        );
        assert_eq!(conn.key, "person-key");

        // Matching optional person/team fields are accepted; mismatched ones are rejected.
        let with_identity = format!(
            r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}","person":"ada","team":"global"}}"#
        );
        assert!(joined_discovery(&with_identity, ID, sample(valid_addr)).is_ok());

        for bad_json in [
            ready.replace(ID, "6ea761a5-412b-4ce3-b486-d8ca0bfba719"),
            ready.replace("protocol\":1", "protocol\":2"),
            ready.replace(
                "bootId\":\"5da661a5-412b-4ce3-b486-d8ca0bfba719\"",
                "bootId\":\"bad\"",
            ),
            ready.replace(valid_addr, "https://studio.example/other"),
            format!(
                r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}","port":3001}}"#
            ),
            format!(
                r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}","port":null}}"#
            ),
            format!(
                r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}","person":"bob"}}"#
            ),
            format!(
                r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{valid_addr}","team":"other"}}"#
            ),
        ] {
            assert!(
                joined_discovery(&bad_json, ID, sample(valid_addr)).is_err(),
                "expected rejection for {bad_json}"
            );
        }
        assert!(joined_discovery(&ready, "other", sample(valid_addr)).is_err());

        for bad_addr in [
            "ftp://studio.example/team",
            "https://studio.example/team/",
            "https://studio.example:0/team",
            "https://user@studio.example/team",
            "https://studio.example/team?q=1",
            "https://studio.example/team#frag",
        ] {
            let body = format!(
                r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"address":"{bad_addr}"}}"#
            );
            assert!(
                joined_discovery(&body, ID, sample(bad_addr)).is_err(),
                "expected address rejection for {bad_addr}"
            );
        }

        // Corrupt or mixed joined.json must fail before Keychain and never fall back to local key.
        let profile = std::env::temp_dir().join(format!("hi-joined-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        crate::local::write_private(profile.join("workspace-id"), ID);
        crate::local::write_private(profile.join("key"), "local-key");
        let _host = UnixListener::bind(profile.join("host.sock")).unwrap();
        crate::local::write_private(
            profile.join("connection.json"),
            format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":321}}"#),
        );
        fs::write(profile.join("joined.json"), "{}").unwrap();
        fs::set_permissions(
            profile.join("joined.json"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert!(connection(&profile).is_err());
        fs::remove_dir_all(&profile).unwrap();
    }
    #[test]
    fn window_lock_and_host_restart() {
        use std::os::unix::fs::DirBuilderExt;
        let profile = std::env::temp_dir().join(format!("hi-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        let marker = profile.join("workspace-id");
        crate::local::write_private(marker, ID);
        crate::local::write_private(profile.join("key"), " test-key\n");
        let window = WindowLock::acquire(&profile).unwrap();
        assert!(WindowLock::acquire(&profile).is_err());
        drop(window);
        drop(UnixListener::bind(profile.join("window.sock")).unwrap());
        drop(WindowLock::acquire(&profile).unwrap());
        let socket = profile.join("host.sock");
        let ready = profile.join("connection.json");
        let first = format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":321}}"#);
        crate::local::write_private(&ready, &first);
        let host = UnixListener::bind(&socket).unwrap();
        let old = connection(&profile).unwrap();
        assert_eq!(old.key, "test-key");
        drop(host);
        assert!(connection(&profile).is_err());
        fs::remove_file(&socket).unwrap();
        let _host = UnixListener::bind(&socket).unwrap();
        let new_boot = ID.replace("5da6", "6ea7");
        crate::local::write_private(
            &ready,
            first.replace(
                &format!(r#""bootId":"{ID}""#),
                &format!(r#""bootId":"{new_boot}""#),
            ),
        );
        let new = connection(&profile).unwrap();
        assert!(old != new && old.workspace == new.workspace);
        fs::remove_dir_all(profile).unwrap();
    }
}
