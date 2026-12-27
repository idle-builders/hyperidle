//! Why a workspace did not start, in the old app's words. The host says it in one line on stdout;
//! the launcher hands it on, and the window shows it.
use serde_json::{Value, json};
use std::{fmt, path::PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum StartFailure {
    /// Another process holds the workspace.
    Locked,
    /// A newer HyperIdle used this database. Copies of it are made in `folder`.
    Newer {
        folder: PathBuf,
        backup: bool,
    },
    /// The database could not be opened or brought up to date.
    Migration {
        error: String,
        data: PathBuf,
    },
    ServerFailed(String),
    ServerSilent,
    /// The server of a shared workspace wants another version.
    Mismatch(String),
    RemoteSilent(String),
}

impl StartFailure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Locked => "Database is locked by another process.",
            Self::Newer { .. } => "This database was used with a newer version of HyperIdle.",
            Self::Migration { .. } => "Database migration failed.",
            Self::ServerFailed(_) => "Server failed to start.",
            Self::ServerSilent => "Server not responding.",
            Self::Mismatch(_) => "Version mismatch.",
            Self::RemoteSilent(_) => "Remote server not responding.",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Locked => "Close other instances of HyperIdle and try again.".into(),
            Self::Newer {
                folder,
                backup: true,
            } => format!(
                "Update HyperIdle, or restore a backup made before the upgrade.\n\nBackups folder: {}",
                folder.display()
            ),
            Self::Newer { .. } => {
                "Update HyperIdle to open this database. No local backups were found.".into()
            }
            Self::Migration { error, .. } => format!("{error}\n\nYour data is safe."),
            Self::ServerSilent => "The server did not start within 30 seconds.".into(),
            Self::ServerFailed(error) | Self::Mismatch(error) | Self::RemoteSilent(error) => {
                error.clone()
            }
        }
    }

    /// One line, however many the error has.
    pub fn line(&self) -> String {
        let (kind, text, path, backup) = match self {
            Self::Locked => ("locked", "", None, false),
            Self::Newer { folder, backup } => ("newer", "", Some(folder), *backup),
            Self::Migration { error, data } => ("migration", error.as_str(), Some(data), false),
            Self::ServerFailed(error) => ("server", error.as_str(), None, false),
            Self::ServerSilent => ("silent", "", None, false),
            Self::Mismatch(error) => ("mismatch", error.as_str(), None, false),
            Self::RemoteSilent(error) => ("remote", error.as_str(), None, false),
        };
        json!({"startFailure":kind,"error":text,"path":path,"backup":backup}).to_string()
    }

    /// The failure among what a process wrote.
    pub fn find(output: &[u8]) -> Option<Self> {
        String::from_utf8_lossy(output)
            .lines()
            .rev()
            .find_map(Self::read)
    }

    pub fn read(line: &str) -> Option<Self> {
        let data: Value = serde_json::from_str(line.trim()).ok()?;
        let text = || data["error"].as_str().map(str::to_owned);
        let path = || data["path"].as_str().map(PathBuf::from);
        Some(match data["startFailure"].as_str()? {
            "locked" => Self::Locked,
            "newer" => Self::Newer {
                folder: path()?,
                backup: data["backup"].as_bool()?,
            },
            "migration" => Self::Migration {
                error: text()?,
                data: path()?,
            },
            "server" => Self::ServerFailed(text()?),
            "silent" => Self::ServerSilent,
            "mismatch" => Self::Mismatch(text()?),
            "remote" => Self::RemoteSilent(text()?),
            _ => return None,
        })
    }
}

impl fmt::Display for StartFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.message(), self.detail())
    }
}

impl std::error::Error for StartFailure {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_arrives_as_it_left_in_one_line() {
        for failure in [
            StartFailure::Locked,
            StartFailure::Newer {
                folder: "/a b/Local".into(),
                backup: true,
            },
            StartFailure::Migration {
                error: "migration 0001 failed:\nbad".into(),
                data: "/p/postgres".into(),
            },
            StartFailure::ServerFailed("gone".into()),
            StartFailure::ServerSilent,
            StartFailure::Mismatch("update".into()),
            StartFailure::RemoteSilent("nothing".into()),
        ] {
            let line = failure.line();
            assert!(!line.contains('\n'));
            assert_eq!(StartFailure::read(&line), Some(failure));
        }
        assert_eq!(StartFailure::read("/Users/x/Local\n"), None);
        assert_eq!(StartFailure::read(""), None);
    }
}
