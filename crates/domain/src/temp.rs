//! Private files and folders for a short while: a new name nobody can guess, open to this user
//! only, removed when dropped unless kept or moved into place.
use std::{
    ffi::CString,
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// `prefix` and six random letters or digits, in `parent`.
fn new_path(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0; 6];
    crate::random::fill(&mut bytes)?;
    let mut name = String::from(prefix);
    name.extend(bytes.map(|byte| LETTERS[usize::from(byte) % LETTERS.len()] as char));
    std::path::absolute(parent.join(name))
}

pub struct TempDir(PathBuf);

impl TempDir {
    /// In the system's folder for short-lived files.
    pub fn new() -> io::Result<Self> {
        Self::new_in(std::env::temp_dir())
    }

    pub fn new_in(parent: impl AsRef<Path>) -> io::Result<Self> {
        Self::with_prefix(parent, ".tmp")
    }

    pub fn with_prefix(parent: impl AsRef<Path>, prefix: &str) -> io::Result<Self> {
        let path = new_path(parent.as_ref(), prefix)?;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Leaves the folder where it is.
    pub fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A kept folder has left an empty path, which removes nothing.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Written through `file`, then moved to its name on the same volume. Sync before the move.
pub struct TempFile {
    pub file: fs::File,
    path: PathBuf,
}

impl TempFile {
    pub fn new_in(parent: impl AsRef<Path>) -> io::Result<Self> {
        let path = new_path(parent.as_ref(), ".tmp")?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(Self { file, path })
    }

    /// Takes the place of what is at `to`.
    pub fn persist(self, to: impl AsRef<Path>) -> io::Result<()> {
        fs::rename(&self.path, to)
    }

    /// Refuses, with `AlreadyExists`, when something is at `to`.
    pub fn persist_new(self, to: impl AsRef<Path>) -> io::Result<()> {
        let c = |path: &Path| CString::new(path.as_os_str().as_bytes());
        let (from, to) = (c(&self.path)?, c(to.as_ref())?);
        // SAFETY: both are NUL-terminated strings that live through the call.
        #[cfg(target_os = "macos")]
        let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
        // SAFETY: both are NUL-terminated strings that live through the call.
        #[cfg(target_os = "linux")]
        let status = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if status != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // After a move nothing is left under this name.
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::PermissionsExt};

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn name_of(path: &Path) -> &str {
        path.file_name().unwrap().to_str().unwrap()
    }

    #[test]
    fn a_folder_is_private_newly_named_and_goes_when_dropped() {
        let base = TempDir::new().unwrap();
        assert!(base.path().starts_with(std::env::temp_dir()));
        assert!(name_of(base.path()).starts_with(".tmp"));
        let (a, b) = (
            TempDir::with_prefix(base.path(), "hi-").unwrap(),
            TempDir::with_prefix(base.path(), "hi-").unwrap(),
        );
        for dir in [&a, &b] {
            let rest = name_of(dir.path()).strip_prefix("hi-").unwrap();
            assert!(rest.len() == 6 && rest.bytes().all(|c| c.is_ascii_alphanumeric()));
            assert_eq!(mode(dir.path()), 0o700);
        }
        assert_ne!(a.path(), b.path());
        fs::create_dir(a.path().join("inner")).unwrap();
        fs::write(a.path().join("inner/file"), "x").unwrap();
        let gone = a.path().to_owned();
        drop(a);
        assert!(!gone.exists());
        let kept = b.path().to_owned();
        assert_eq!(b.keep(), kept);
        assert!(kept.is_dir());
        assert!(TempDir::new_in(base.path().join("missing")).is_err());
    }

    #[test]
    fn a_file_is_private_and_moves_into_place() {
        let base = TempDir::new().unwrap();
        let entries = || fs::read_dir(base.path()).unwrap().count();
        let new = |text: &str| {
            let mut file = TempFile::new_in(base.path()).unwrap();
            file.file.write_all(text.as_bytes()).unwrap();
            file
        };
        drop(new("never placed"));
        assert_eq!(entries(), 0);

        let to = base.path().join("key");
        new("first").persist_new(&to).unwrap();
        assert_eq!((mode(&to), entries()), (0o600, 1));
        let refused = new("second").persist_new(&to).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&to).unwrap(), "first");
        assert_eq!(entries(), 1);

        new("third").persist(&to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "third");
        assert_eq!((mode(&to), entries()), (0o600, 1));
    }
}
