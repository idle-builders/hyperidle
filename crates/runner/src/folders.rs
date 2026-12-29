use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

pub(crate) fn execute_with(
    existing: Option<&Path>,
    request: &Value,
    reserve: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<Value> {
    match request["type"].as_str() {
        Some("folder_list") => match existing {
            Some(space) => list(space),
            None => Ok(json!([])),
        },
        Some("folder_add") => {
            let Some(source) = request["path"]
                .as_str()
                .map(Path::new)
                .filter(|p| p.is_absolute())
            else {
                return Ok(failure("SOURCE_NOT_FOUND"));
            };
            let name = match request.get("name") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                _ => return Ok(failure("INVALID_NAME")),
            };
            add_with(existing, source, name, reserve)
        }
        Some("folder_remove") => match existing {
            Some(space) => remove(space, request["name"].as_str().unwrap_or_default()),
            None => Ok(failure("NOT_FOUND")),
        },
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

#[cfg(test)]
pub(crate) fn execute(space: &Path, request: &Value) -> io::Result<Value> {
    execute_with(Some(space), request, || Ok(space.to_path_buf()))
}

pub(crate) fn is_reserved(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "conversations"
            | "tasks"
            | ".codex-owner"
            | ".git"
            | ".fabric"
            | "context"
            | "knowledge"
            | "work"
            | "agents.md"
            | "claude.md"
            | ".mcp.json"
            | ".claude"
            | ".agents"
            | ".codex"
    )
}

fn name_error(name: &str) -> Option<&'static str> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\', '\0']) {
        return Some("INVALID_NAME");
    }
    is_reserved(name).then_some("RESERVED_NAME")
}

fn failure(code: &str) -> Value {
    json!({"ok": false, "code": code})
}

pub(crate) fn list(space: &Path) -> io::Result<Value> {
    if !space.exists() {
        return Ok(json!([]));
    }
    let mut entries = fs::read_dir(space)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_cached_key(|entry| entry.file_name());
    let mut folders = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_reserved(&name) || !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        let path = entry.path();
        let Ok(target) = fs::read_link(&path) else {
            continue;
        };
        // Resolve lexically so dangling links and paths through symlinks retain their display path.
        let resolved = std::path::absolute(space.join(target))?.components().fold(
            std::path::PathBuf::new(),
            |mut result, part| {
                if part == Component::ParentDir {
                    result.pop();
                } else {
                    result.push(part);
                }
                result
            },
        );
        let missing = !path.exists();
        folders.push(json!({
            "name": name,
            "path": resolved.to_string_lossy(),
            "isGit": !missing && path.join(".git").exists(),
            "isMissing": missing,
        }));
    }
    Ok(Value::Array(folders))
}

fn add_with(
    existing: Option<&Path>,
    source: &Path,
    name: Option<&str>,
    reserve: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<Value> {
    let source_text = source.as_os_str().to_string_lossy();
    let name = name.unwrap_or_else(|| {
        source_text
            .trim_end_matches(std::path::is_separator)
            .rsplit(std::path::is_separator)
            .next()
            .unwrap_or_default()
    });
    if let Some(code) = name_error(name) {
        return Ok(failure(code));
    }
    if let Some(space) = existing
        && fs::symlink_metadata(space.join(name)).is_ok()
    {
        return Ok(failure("CONFLICT"));
    }
    let Ok(metadata) = fs::metadata(source) else {
        return Ok(failure("SOURCE_NOT_FOUND"));
    };
    if !metadata.is_dir() {
        return Ok(failure("SOURCE_NOT_DIRECTORY"));
    }
    let space = match existing {
        Some(space) => {
            fs::create_dir_all(space)?;
            space.to_path_buf()
        }
        None => reserve()?,
    };
    let destination = space.join(name);
    if fs::symlink_metadata(&destination).is_ok() {
        return Ok(failure("CONFLICT"));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, destination)?;
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(source, destination)?;
    Ok(json!({"ok": true}))
}

#[cfg(test)]
pub(crate) fn add(space: &Path, source: &Path, name: Option<&str>) -> io::Result<Value> {
    add_with(Some(space), source, name, || Ok(space.to_path_buf()))
}

pub(crate) fn remove(space: &Path, name: &str) -> io::Result<Value> {
    if name_error(name).is_some() {
        return Ok(failure("NOT_FOUND"));
    }
    let entry = space.join(name);
    let Ok(metadata) = fs::symlink_metadata(&entry) else {
        return Ok(failure("NOT_FOUND"));
    };
    if !metadata.is_symlink() {
        return Ok(failure("NOT_A_SYMLINK"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if metadata.file_type().is_symlink_dir() {
            fs::remove_dir(entry)?;
            return Ok(json!({"ok": true}));
        }
    }
    fs::remove_file(entry)?;
    Ok(json!({"ok": true}))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use hyperidle_domain::temp::TempDir;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn lists_links_in_name_order_and_reports_git_and_missing_targets() -> io::Result<()> {
        let fixture = TempDir::new()?;
        let space = fixture.path().join("space");
        assert_eq!(list(&space)?, json!([]));
        let repo = fixture.path().join("repo");
        fs::create_dir(&repo)?;
        fs::write(repo.join(".git"), "gitdir: elsewhere")?;
        assert_eq!(add(&space, &repo, None)?, json!({"ok": true}));
        symlink("../other/../missing", space.join("broken"))?;
        symlink(&repo, space.join("CoNtExT"))?;
        fs::create_dir(space.join("plain"))?;
        assert_eq!(
            list(&space)?,
            json!([
                {"name": "broken", "path": fixture.path().join("missing"), "isGit": false, "isMissing": true},
                {"name": "repo", "path": repo, "isGit": true, "isMissing": false},
            ])
        );
        assert_eq!(remove(&space, "broken")?, json!({"ok": true}));
        assert_eq!(remove(&space, "repo")?, json!({"ok": true}));
        assert!(repo.join(".git").is_file());
        Ok(())
    }

    #[test]
    fn rejects_reserved_and_invalid_names() -> io::Result<()> {
        let fixture = TempDir::new()?;
        let space = fixture.path().join("space");
        for name in ["", ".", "..", "a/b", "a\\b", "../outside", "bad\0name"] {
            assert_eq!(
                add(&space, fixture.path(), Some(name))?,
                json!({"ok": false, "code": "INVALID_NAME"})
            );
            assert_eq!(
                remove(&space, name)?,
                json!({"ok": false, "code": "NOT_FOUND"})
            );
        }
        for name in [
            "Conversations",
            "TASKS",
            ".CODEX-OWNER",
            ".GIT",
            ".FABRIC",
            "CONTEXT",
            "KNOWLEDGE",
            "WORK",
            "AGENTS.MD",
            "CLAUDE.MD",
            ".MCP.JSON",
            ".CLAUDE",
            ".AGENTS",
            ".CODEX",
        ] {
            assert_eq!(
                add(&space, fixture.path(), Some(name))?,
                json!({"ok": false, "code": "RESERVED_NAME"})
            );
            assert_eq!(
                remove(&space, name)?,
                json!({"ok": false, "code": "NOT_FOUND"})
            );
        }
        assert!(!space.exists());
        fs::create_dir(&space)?;
        let target = fixture.path().join("project");
        fs::create_dir(&target)?;
        symlink(&target, fixture.path().join("outside"))?;
        for name in [
            "TaSkS",
            "AGENTS.md",
            ".Codex",
            "Work",
            "Context",
            "Knowledge",
            ".git",
        ] {
            let entry = space.join(name);
            symlink(&target, &entry)?;
            assert_eq!(remove(&space, name)?, failure("NOT_FOUND"));
            assert_eq!(fs::read_link(entry)?, target);
        }
        assert_eq!(list(&space)?, json!([]));
        assert_eq!(remove(&space, "../outside")?, failure("NOT_FOUND"));
        assert_eq!(fs::read_link(fixture.path().join("outside"))?, target);
        Ok(())
    }

    #[test]
    fn protects_existing_entries_and_checks_source_type() -> io::Result<()> {
        let fixture = TempDir::new()?;
        let space = fixture.path().join("space");
        fs::create_dir(&space)?;
        let file = space.join("file");
        fs::write(&file, "keep")?;
        fs::create_dir(space.join("dir"))?;
        let missing = fixture.path().join("missing");
        symlink(&missing, space.join("broken"))?;
        for name in ["file", "dir", "broken"] {
            assert_eq!(
                add(&space, &missing, Some(name))?,
                json!({"ok": false, "code": "CONFLICT"})
            );
        }
        for name in ["file", "dir"] {
            assert_eq!(
                remove(&space, name)?,
                json!({"ok": false, "code": "NOT_A_SYMLINK"})
            );
        }
        assert_eq!(
            remove(&space, "absent")?,
            json!({"ok": false, "code": "NOT_FOUND"})
        );
        assert_eq!(
            add(&space, &file, Some("new"))?,
            json!({"ok": false, "code": "SOURCE_NOT_DIRECTORY"})
        );
        assert_eq!(
            add(&space, &missing, None)?,
            json!({"ok": false, "code": "SOURCE_NOT_FOUND"})
        );
        assert_eq!(remove(&space, "broken")?, json!({"ok": true}));
        assert!(fs::symlink_metadata(space.join("broken")).is_err());
        assert_eq!(fs::read_to_string(file)?, "keep");
        Ok(())
    }

    #[test]
    fn execute_accepts_null_name_and_rejects_bad_inputs() -> io::Result<()> {
        let fixture = TempDir::new()?;
        let space = fixture.path().join("space");
        let repo = fixture.path().join("repo");
        fs::create_dir(&repo)?;
        assert_eq!(
            execute(
                &space,
                &json!({"type": "folder_add", "path": "relative/repo"})
            )?,
            json!({"ok": false, "code": "SOURCE_NOT_FOUND"})
        );
        assert_eq!(
            execute(
                &space,
                &json!({"type": "folder_add", "path": repo, "name": 123})
            )?,
            json!({"ok": false, "code": "INVALID_NAME"})
        );
        assert_eq!(
            execute(
                &space,
                &json!({"type": "folder_add", "path": repo, "name": null})
            )?,
            json!({"ok": true})
        );
        assert_eq!(
            execute(&space, &json!({"type": "folder_list"}))?,
            json!([{"name": "repo", "path": repo, "isGit": false, "isMissing": false}])
        );
        Ok(())
    }

    #[test]
    fn picked_link_keeps_its_name_and_target_when_unlinked() -> io::Result<()> {
        let temp = hyperidle_domain::temp::TempDir::new()?;
        let space = temp.path().join("space");
        let target = temp.path().join("original");
        fs::create_dir(&target)?;
        let picked = temp.path().join("Ä 漢字 🪴");
        symlink(&target, &picked)?;
        assert_eq!(add(&space, &picked, None)?, json!({"ok":true}));
        assert_eq!(fs::read_link(space.join("Ä 漢字 🪴"))?, picked);
        assert_eq!(remove(&space, "Ä 漢字 🪴")?, json!({"ok":true}));
        assert!(picked.is_symlink() && target.is_dir());
        Ok(())
    }
}
