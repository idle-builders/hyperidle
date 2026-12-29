use serde_json::Value;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub workspace: String,
    pub user: String,
    pub thread: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    pub text: String,
    pub key: Option<String>,
}

impl Scope {
    fn path(&self, profile: &Path) -> PathBuf {
        let mut path = profile.join("thread-drafts");
        for id in [&self.workspace, &self.user, &self.thread] {
            // Fixed-size chunks keep directory names within filesystem limits.
            for chunk in id.as_bytes().chunks(120) {
                path.push(hex(chunk));
            }
            path.push("_");
        }
        path.join("record.json")
    }

    pub fn load(&self, profile: &Path) -> io::Result<Option<Record>> {
        let path = self.path(profile);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some(record) = decode(&bytes) {
            return Ok(Some(record));
        }

        let parent = File::open(path.parent().unwrap())?;
        let quarantine = path.with_file_name(format!("corrupt-{}.json", new_key()?));
        fs::rename(&path, &quarantine)?;
        // Once moved aside, always report InvalidData even if directory sync fails.
        let _ = parent.sync_all();
        Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("Unreadable draft preserved at {}", quarantine.display()),
        ))
    }

    pub fn save(&self, profile: &Path, record: &Record) -> io::Result<()> {
        if record.key.as_deref().is_some_and(|key| !valid_key(key)) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid client key",
            ));
        }
        let profile = fs::canonicalize(profile)?;
        let path = self.path(&profile);
        let parent = path.parent().unwrap();
        // Existing drafts only replace a file. Sync the directory chain on first save.
        if !path.try_exists()? {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            for dir in parent.ancestors().skip(1) {
                File::open(dir)?.sync_all()?;
                if dir == profile {
                    break;
                }
            }
        }
        let parent_dir = File::open(parent)?;
        let data = format!(
            r#"{{"version":1,"text":{},"clientKey":{}}}"#,
            Value::from(record.text.as_str()),
            record.key.as_deref().map_or(Value::Null, Value::from),
        );
        let temporary = path.with_file_name(format!("pending-{}.tmp", new_key()?));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        let result = (|| {
            file.write_all(data.as_bytes())?;
            // Every key saves the draft. Only what is about to be sent must outlive a power cut.
            if record.key.is_some() {
                file.sync_all()?;
            }
            drop(file);
            fs::rename(&temporary, &path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
        if record.key.is_some() {
            parent_dir.sync_all()?;
        }
        Ok(())
    }

    pub fn clear(&self, profile: &Path) -> io::Result<()> {
        let path = self.path(profile);
        let dir = match File::open(path.parent().unwrap()) {
            Ok(dir) => dir,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        match fs::remove_file(&path) {
            Ok(()) => dir.sync_all(),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn valid_key(key: &str) -> bool {
    (8..=128).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.'))
}

fn decode(bytes: &[u8]) -> Option<Record> {
    let text = std::str::from_utf8(bytes).ok()?;
    let data = crate::local::json(text)?;
    if data.as_object()?.len() != 3 || data.get("version")?.as_u64()? != 1 {
        return None;
    }
    let key = match data.get("clientKey")? {
        Value::Null => None,
        value => {
            let key = value.as_str()?;
            if !valid_key(key) {
                return None;
            }
            Some(key.into())
        }
    };
    Some(Record {
        text: data.get("text")?.as_str()?.into(),
        key,
    })
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 15) as usize] as char);
    }
    output
}

pub fn new_key() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let key = hex(&bytes);
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &key[..8],
        &key[8..12],
        &key[12..16],
        &key[16..20],
        &key[20..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn draft_storage() -> io::Result<()> {
        let profile = std::env::temp_dir().join(new_key()?);
        fs::create_dir(&profile)?;
        let result = exercise_storage(&profile);
        fs::remove_dir_all(profile)?;
        result
    }

    fn exercise_storage(profile: &Path) -> io::Result<()> {
        let scope = Scope {
            workspace: "../workspace".into(),
            user: "a/b".into(),
            thread: "x".repeat(300),
        };
        let mut record = Record {
            text: "\nhello 🦀\0\t\"\\\n".into(),
            key: None,
        };
        assert_eq!(scope.load(profile)?, None);
        scope.save(profile, &record)?;
        assert_eq!(scope.load(profile)?, Some(record.clone()));
        let key = new_key()?;
        assert_eq!(key.len(), 36);
        assert_eq!(&key[14..15], "4");
        assert!(b"89ab".contains(&key.as_bytes()[19]));
        assert_ne!(key, new_key()?);
        record.key = Some(key);
        scope.save(profile, &record)?;
        assert_eq!(scope.load(profile)?, Some(record.clone()));
        for other in [
            Scope {
                workspace: "other".into(),
                ..scope.clone()
            },
            Scope {
                user: "a%2Fb".into(),
                ..scope.clone()
            },
            Scope {
                thread: "other".into(),
                ..scope.clone()
            },
        ] {
            assert_eq!(other.load(profile)?, None);
        }

        let path = scope.path(profile);
        assert!(path.starts_with(profile));
        let parent = path.parent().unwrap();
        for private in [&path, parent] {
            assert_eq!(fs::metadata(private)?.permissions().mode() & 0o077, 0);
        }
        fs::write(&path, b"broken")?;
        assert_eq!(
            scope.load(profile).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        let quarantine = fs::read_dir(parent)?.next().unwrap()?.path();
        assert_ne!(quarantine, path);
        assert_eq!(fs::read(quarantine)?, b"broken");
        scope.save(profile, &record)?;
        scope.clear(profile)?;
        scope.clear(profile)?;
        assert_eq!(scope.load(profile)?, None);

        let blocked = profile.join("file");
        fs::write(&blocked, b"file")?;
        assert!(scope.save(&blocked, &record).is_err());
        assert!(scope.load(&blocked).is_err());
        assert!(scope.clear(&blocked).is_err());
        fs::create_dir(&path)?;
        assert!(scope.save(profile, &record).is_err());
        assert_eq!(fs::read_dir(parent)?.count(), 2);
        Ok(())
    }

    #[test]
    fn corrupt_records_are_quarantined_and_invalid_keys_rejected() -> io::Result<()> {
        let profile = std::env::temp_dir().join(new_key()?);
        fs::create_dir(&profile)?;
        let result = (|| -> io::Result<()> {
            let scope = Scope {
                workspace: "ws".into(),
                user: "u".into(),
                thread: "t".into(),
            };
            let valid = Record {
                text: "keep me".into(),
                key: Some(new_key()?),
            };
            scope.save(&profile, &valid)?;
            for bad_key in ["", "short", "bad/key123", &"a".repeat(129)] {
                let err = scope
                    .save(
                        &profile,
                        &Record {
                            text: "overwrite".into(),
                            key: Some(bad_key.into()),
                        },
                    )
                    .unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidInput);
            }
            assert_eq!(scope.load(&profile)?, Some(valid));

            let path = scope.path(&profile);
            let parent = path.parent().unwrap();
            let long_key = format!(
                r#"{{"version":1,"text":"hi","clientKey":"{}"}}"#,
                "a".repeat(129)
            );
            let corrupt_cases: [&[u8]; 9] = [
                b"\xff\xfe",
                br#"{"version":1,"text":"a","text":"b","clientKey":null}"#,
                br#"{"version":1,"text":"a","clientKey":null,"extra":1}"#,
                br#"{"version":2,"text":"a","clientKey":null}"#,
                br#"{"version":1.0,"text":"a","clientKey":null}"#,
                br#"{"version":1,"text":"a","clientKey":""}"#,
                br#"{"version":1,"text":"a","clientKey":"short"}"#,
                br#"{"version":1,"text":"a","clientKey":"bad/key123"}"#,
                long_key.as_bytes(),
            ];
            for (index, payload) in corrupt_cases.into_iter().enumerate() {
                fs::write(&path, payload)?;
                assert_eq!(
                    scope.load(&profile).unwrap_err().kind(),
                    ErrorKind::InvalidData
                );
                assert!(!path.exists());
                assert_eq!(fs::read_dir(parent)?.count(), index + 1);
            }
            Ok(())
        })();
        fs::remove_dir_all(profile)?;
        result
    }

    #[test]
    fn drafts_on_disk_keep_their_shape() -> io::Result<()> {
        let profile = std::env::temp_dir().join(new_key()?);
        fs::create_dir(&profile)?;
        let result = (|| -> io::Result<()> {
            let scope = Scope {
                workspace: "ws".into(),
                user: "u".into(),
                thread: "t".into(),
            };
            for (record, written) in [
                (
                    Record {
                        text: "a \"b\"\n\u{1}é🦀/".into(),
                        key: None,
                    },
                    "{\"version\":1,\"text\":\"a \\\"b\\\"\\n\\u0001é🦀/\",\"clientKey\":null}",
                ),
                (
                    Record {
                        text: String::new(),
                        key: Some("key-1234".into()),
                    },
                    r#"{"version":1,"text":"","clientKey":"key-1234"}"#,
                ),
            ] {
                scope.save(&profile, &record)?;
                assert_eq!(fs::read_to_string(scope.path(&profile))?, written);
                assert_eq!(scope.load(&profile)?, Some(record));
            }
            // Any order, spacing and escapes read the same.
            fs::write(
                scope.path(&profile),
                "{ \"clientKey\": null,\n \"text\": \"\\u00e9\\/\", \"version\": 1 }\n",
            )?;
            assert_eq!(
                scope.load(&profile)?,
                Some(Record {
                    text: "é/".into(),
                    key: None,
                })
            );
            Ok(())
        })();
        fs::remove_dir_all(profile)?;
        result
    }

    #[test]
    fn unreadable_directory_fails_before_mutating_record() -> io::Result<()> {
        let profile = std::env::temp_dir().join(new_key()?);
        fs::create_dir(&profile)?;
        let scope = Scope {
            workspace: "ws".into(),
            user: "u".into(),
            thread: "t".into(),
        };
        let original = Record {
            text: "original".into(),
            key: None,
        };
        scope.save(&profile, &original)?;
        let path = scope.path(&profile);
        let parent = path.parent().unwrap();

        let result = (|| -> io::Result<()> {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o300))?;
            // Skip if running as root where mode 0o300 still permits File::open.
            if File::open(parent).is_ok() {
                return Ok(());
            }
            assert_eq!(
                scope
                    .save(
                        &profile,
                        &Record {
                            text: "updated".into(),
                            key: Some(new_key()?),
                        },
                    )
                    .unwrap_err()
                    .kind(),
                ErrorKind::PermissionDenied
            );
            assert_eq!(
                scope.clear(&profile).unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            assert_eq!(scope.load(&profile)?, Some(original));
            assert_eq!(fs::read_dir(parent)?.count(), 1);

            fs::write(&path, b"corrupt")?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o300))?;
            assert_eq!(
                scope.load(&profile).unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            assert_eq!(
                scope.load(&profile).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            Ok(())
        })();
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        fs::remove_dir_all(profile)?;
        result
    }
}
