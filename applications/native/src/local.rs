use rune_json::{ParseOptions, Value};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::ErrorKind,
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

pub const PROFILE: &str = "Use --profile with an absolute path to a started scratch workspace.";

pub fn json(text: &str) -> Option<Value> {
    rune_json::parse_owned_with(text, ParseOptions::default().reject_duplicate_keys(true)).ok()
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn marker(profile: &Path) -> Option<String> {
    let id = fs::read_to_string(profile.join("workspace-id")).ok()?;
    let id = id.trim();
    uuid(id).then(|| id.to_owned())
}

#[derive(Clone, PartialEq, Eq)]
pub struct Connection {
    pub workspace: String,
    pub(crate) boot: String,
    pub port: u16,
    pub key: String,
}

fn discovery(text: &str, workspace: &str) -> Option<(String, u16)> {
    let data = json(text)?;
    let boot = data.get("bootId")?.as_str()?;
    let port = u16::try_from(data.get("port")?.as_u64()?).ok()?;
    (data.get("protocol")?.as_u64()? == 1
        && data.get("workspaceId")?.as_str()? == workspace
        && uuid(boot)
        && port != 0)
        .then(|| (boot.into(), port))
}

pub fn connection(profile: &Path) -> Result<Connection, &'static str> {
    let offline = crate::api::OFFLINE;
    UnixStream::connect(profile.join("host.sock")).map_err(|_| offline)?;
    let workspace = marker(profile).ok_or(PROFILE)?;
    let data = fs::read_to_string(profile.join("connection.json")).map_err(|_| offline)?;
    let (boot, port) = discovery(&data, &workspace)
        .ok_or("Workspace connection details are invalid or unsupported.")?;
    let key = fs::read_to_string(profile.join("key")).map_err(|_| offline)?;
    let key = key.trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Workspace key is invalid.");
    }
    Ok(Connection {
        workspace,
        boot,
        port,
        key: key.into(),
    })
}

pub struct WindowLock {
    socket: PathBuf,
    _listener: UnixListener,
    _lock: File,
}

impl WindowLock {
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
        })
    }
}

impl Drop for WindowLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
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
    }
    #[test]
    fn window_lock_and_host_restart() {
        use std::os::unix::fs::DirBuilderExt;
        let profile = std::env::temp_dir().join(format!("hi-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        let marker = profile.join("workspace-id");
        fs::write(marker, ID).unwrap();
        fs::write(profile.join("key"), " test-key\n").unwrap();
        let window = WindowLock::acquire(&profile).unwrap();
        assert!(WindowLock::acquire(&profile).is_err());
        drop(window);
        drop(UnixListener::bind(profile.join("window.sock")).unwrap());
        drop(WindowLock::acquire(&profile).unwrap());
        let socket = profile.join("host.sock");
        let ready = profile.join("connection.json");
        let first = format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":321}}"#);
        fs::write(&ready, &first).unwrap();
        let host = UnixListener::bind(&socket).unwrap();
        let old = connection(&profile).unwrap();
        assert_eq!(old.key, "test-key");
        drop(host);
        assert!(connection(&profile).is_err());
        fs::remove_file(&socket).unwrap();
        let _host = UnixListener::bind(&socket).unwrap();
        let new_boot = ID.replace("5da6", "6ea7");
        fs::write(
            &ready,
            first.replace(
                &format!(r#""bootId":"{ID}""#),
                &format!(r#""bootId":"{new_boot}""#),
            ),
        )
        .unwrap();
        let new = connection(&profile).unwrap();
        assert!(old != new && old.workspace == new.workspace);
        fs::remove_dir_all(profile).unwrap();
    }
}
