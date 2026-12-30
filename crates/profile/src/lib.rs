//! A joined profile has one permanent workspace and person, independent of key rotation.
use hyperidle_domain::temp::TempFile;
use hyperidle_domain::uuid;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
};

#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pub address: String,
    pub team: String,
    pub person: String,
}
pub struct Joined {
    pub id: String,
    pub identity: Identity,
    pub key: String,
}
trait Vault {
    fn remove(&self, id: &str) -> io::Result<()>;
    fn put(&self, id: &str, bytes: &[u8]) -> io::Result<()>;
    fn get(&self, id: &str) -> io::Result<Vec<u8>>;
}
struct Keychain;
#[cfg(target_os = "macos")]
const SERVICE: &str = "com.hyperidle.workspace";
#[cfg(target_os = "macos")]
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
#[cfg(target_os = "macos")]
impl Vault for Keychain {
    fn remove(&self, id: &str) -> io::Result<()> {
        match security_framework::passwords::delete_generic_password(SERVICE, id) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(io::Error::other(
                "Could not remove workspace key from Keychain",
            )),
        }
    }
    fn put(&self, id: &str, bytes: &[u8]) -> io::Result<()> {
        security_framework::passwords::set_generic_password(SERVICE, id, bytes)
            .map_err(|_| io::Error::other("Could not save workspace key in Keychain"))
    }
    fn get(&self, id: &str) -> io::Result<Vec<u8>> {
        security_framework::passwords::get_generic_password(SERVICE, id).map_err(|err| {
            let kind = if err.code() == ERR_SEC_ITEM_NOT_FOUND {
                io::ErrorKind::NotFound
            } else {
                io::ErrorKind::Other
            };
            io::Error::new(kind, "Workspace key unavailable. Sign in again.")
        })
    }
}
#[cfg(not(target_os = "macos"))]
impl Vault for Keychain {
    fn remove(&self, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn put(&self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn get(&self, _: &str) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
/// Returns the previous credential for revocation after successful replacement.
pub fn save(path: &Path, identity: &Identity, key: &str) -> io::Result<Option<String>> {
    bind(path, identity, key, &Keychain)
}
pub fn load(path: &Path) -> io::Result<Option<Joined>> {
    read(path, &Keychain)
}
/// What the host writes into a profile's folder.
pub const CONNECTION: &str = "connection.json";
pub const KEY: &str = "key";
pub const HOST_SOCKET: &str = "host.sock";
pub const HOST_LOCK: &str = "host.lock";
pub const WORKSPACE_ID: &str = "workspace-id";
pub const JOINED: &str = "joined.json";
pub const SIGNED_OUT: &str = "signed-out";
/// The databases of the app before this one, which a profile must not hold.
pub const OLD_DATABASES: [&str; 3] = ["hyperidle-pg", "runner-pg", "runner/runner-pg"];
fn invalid() -> io::Error {
    io::Error::other("Invalid joined profile")
}
pub fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and never fails.
    unsafe { libc::geteuid() }
}
/// The one form a profile's folder is named in.
pub fn normalize_path(path: &Path) -> io::Result<PathBuf> {
    let normalized = path.components().collect::<PathBuf>();
    if !normalized.is_absolute()
        || normalized.parent().is_none()
        || normalized
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(invalid());
    }
    Ok(normalized)
}
pub fn valid_field(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && !s.chars().any(char::is_control)
}
pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())
}
/// Whether anything is there, a link that leads nowhere included.
pub fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}
/// A plain file of this person's, by no second name and closed to everyone else.
pub fn is_private(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0 && meta.uid() == euid()
}
/// Opens a private file, not following a link, and judges the file it got.
pub fn open_private(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !is_private(&file.metadata()?) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a private profile file",
        ));
    }
    Ok(file)
}
pub fn read_private(path: &Path) -> io::Result<String> {
    io::read_to_string(open_private(path)?)
}
/// The host of this profile, over a socket of this person's.
pub fn host_socket(profile: &Path) -> io::Result<UnixStream> {
    let path = profile.join(HOST_SOCKET);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.file_type().is_socket() || meta.uid() != euid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid host socket",
        ));
    }
    UnixStream::connect(path)
}
/// A locked file, unlocked when dropped. Closing it is not enough: a program another thread is
/// starting right now still has a copy of it, and the lock with it.
pub struct Lock(pub File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn private(path: &Path, create: bool) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .write(create)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !is_private(&file.metadata()?) {
        return Err(invalid());
    }
    Ok(file)
}
fn field<'a>(data: &'a Value, key: &str) -> io::Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| valid_field(s))
        .ok_or_else(invalid)
}
fn marker(path: &Path) -> io::Result<Option<Value>> {
    let file = match private(&path.join(JOINED), false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let mut text = String::new();
    file.take(16385).read_to_string(&mut text)?;
    if text.len() > 16384 {
        return Err(invalid());
    }
    let metadata: Value = serde_json::from_str(&text).map_err(|_| invalid())?;
    let mut id = String::new();
    private(&path.join(WORKSPACE_ID), false)?
        .take(64)
        .read_to_string(&mut id)?;
    if !valid_binding(&metadata, &id) {
        return Err(invalid());
    }
    reject_local_files(path)?;
    Ok(Some(metadata))
}
/// Whether this is what `joined.json` holds for the workspace `id`.
pub fn valid_binding(metadata: &Value, id: &str) -> bool {
    uuid::is_uuid(id)
        && metadata.as_object().is_some_and(|o| o.len() == 4)
        && metadata["id"] == id
        && ["address", "team", "person"]
            .iter()
            .all(|k| field(metadata, k).is_ok())
}
/// A joined profile holds nothing that a local one has.
pub fn reject_local_files(path: &Path) -> io::Result<()> {
    for rel in [KEY, "postgres"].into_iter().chain(OLD_DATABASES) {
        if exists(&path.join(rel))? {
            return Err(invalid());
        }
    }
    Ok(())
}
fn open_marker(path: &Path) -> io::Result<Option<Value>> {
    let normalized = normalize_path(path)?;
    let path = normalized.as_path();
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != euid() {
                return Err(invalid());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    marker(path)
}
/// Read only the public profile marker. Listing workspaces must never prompt for Keychain.
pub fn joined_identity(path: &Path) -> io::Result<Option<Identity>> {
    open_marker(path)?.as_ref().map(identity).transpose()
}
fn identity(data: &Value) -> io::Result<Identity> {
    Ok(Identity {
        address: field(data, "address")?.into(),
        person: field(data, "person")?.into(),
        team: field(data, "team")?.into(),
    })
}
fn write_new(path: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut f = TempFile::new_in(path)?;
    f.file.write_all(bytes)?;
    f.file.sync_all()?;
    f.persist_new(path.join(name))
}
fn bind(
    path: &Path,
    identity: &Identity,
    key: &str,
    vault: &impl Vault,
) -> io::Result<Option<String>> {
    let normalized = normalize_path(path)?;
    let path = normalized.as_path();
    if !valid_key(key)
        || !valid_field(&identity.address)
        || !valid_field(&identity.team)
        || !valid_field(&identity.person)
    {
        return Err(invalid());
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != euid() {
                return Err(invalid());
            }
            if !exists(&path.join(HOST_LOCK))?
                && marker(path)?.is_none()
                && fs::read_dir(path)?.next().is_some()
            {
                return Err(io::Error::other("Choose a new profile for this workspace"));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)?;
            let meta = fs::symlink_metadata(path)?;
            if !meta.is_dir() || meta.uid() != euid() {
                return Err(invalid());
            }
        }
        Err(e) => return Err(e),
    }
    let lock = Lock(private(&path.join(HOST_LOCK), true)?);
    lock.0
        .try_lock()
        .map_err(|_| io::Error::other("Stop this profile before signing in again"))?;
    let prior = marker(path)?;
    let id = match &prior {
        Some(record) => field(record, "id")?.to_owned(),
        None => {
            for entry in fs::read_dir(path)? {
                if entry?.file_name() != HOST_LOCK {
                    return Err(io::Error::other("Choose a new profile for this workspace"));
                }
            }
            uuid::v4()?
        }
    };
    let data =
        json!({"id":id,"address":identity.address,"team":identity.team,"person":identity.person});
    if prior.as_ref().is_some_and(|v| *v != data) {
        return Err(io::Error::other(
            "This profile belongs to a different workspace or person",
        ));
    }
    let mut previous = None;
    if prior.is_some() {
        match vault.get(&id) {
            Ok(bytes) => {
                let secret: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                if secret["profile"] != data {
                    return Err(io::Error::other(
                        "This profile belongs to a different workspace or person",
                    ));
                }
                previous = secret["key"]
                    .as_str()
                    .filter(|old| *old != key && valid_key(old))
                    .map(str::to_owned);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    match fs::symlink_metadata(path.join(SIGNED_OUT)) {
        Ok(meta) if !meta.is_file() => return Err(invalid()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    if prior.is_none() {
        write_new(path, JOINED, data.to_string().as_bytes())?;
        if let Err(e) = write_new(path, WORKSPACE_ID, id.as_bytes()) {
            let _ = fs::remove_file(path.join(JOINED));
            return Err(e);
        }
    }
    // A failed Keychain write leaves a joined profile that can be signed into again.
    vault.put(
        &id,
        json!({"profile":data,"key":key}).to_string().as_bytes(),
    )?;
    match fs::remove_file(path.join(SIGNED_OUT)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(previous),
    }
}

/// The host must be stopped. Keep the profile locked through revocation so a
/// concurrent sign-in cannot put a new credential in the slot we are deleting.
pub fn sign_out(
    path: &Path,
    id: &str,
    who: &Identity,
    confirm: impl FnOnce(&str) -> bool,
) -> io::Result<()> {
    revoke(path, id, who, &Keychain, confirm)
}
fn revoke(
    path: &Path,
    id: &str,
    who: &Identity,
    vault: &impl Vault,
    confirm: impl FnOnce(&str) -> bool,
) -> io::Result<()> {
    let normalized = normalize_path(path)?;
    let path = normalized.as_path();
    if open_marker(path)?
        .as_ref()
        .map(identity)
        .transpose()?
        .as_ref()
        != Some(who)
    {
        return Err(invalid());
    }
    let lock = Lock(private(&path.join(HOST_LOCK), true)?);
    lock.0
        .try_lock()
        .map_err(|_| io::Error::other("Workspace busy"))?;
    let Some(data) = open_marker(path)? else {
        return Err(invalid());
    };
    if field(&data, "id")? != id || &identity(&data)? != who {
        return Err(invalid());
    }
    if exists(&path.join(SIGNED_OUT))? {
        return Err(io::ErrorKind::NotFound.into());
    }
    match vault.get(id) {
        Ok(bytes) => {
            let secret: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            if secret["profile"] != data {
                return Err(invalid());
            }
            let key = field(&secret, "key")?;
            if !valid_key(key) || !confirm(key) {
                return Err(invalid());
            }
            vault.remove(id)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    write_new(path, SIGNED_OUT, b"")
}
fn read(path: &Path, vault: &impl Vault) -> io::Result<Option<Joined>> {
    let Some(data) = open_marker(path)? else {
        return Ok(None);
    };
    if exists(&path.join(SIGNED_OUT))? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let id = field(&data, "id")?.to_owned();
    let secret: Value = serde_json::from_slice(&vault.get(&id)?).map_err(|_| invalid())?;
    if secret["profile"] != data {
        return Err(invalid());
    }
    let key = field(&secret, "key")?;
    if !valid_key(key) {
        return Err(invalid());
    }
    let identity = identity(&data)?;
    Ok(Some(Joined {
        id,
        identity,
        key: key.to_owned(),
    }))
}
#[cfg(test)]
mod tests;
