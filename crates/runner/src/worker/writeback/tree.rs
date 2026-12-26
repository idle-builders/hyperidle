//! Walk parents before children. Never turn a missing or inaccessible parent into a root write.
use super::{Found, preserve, read};
use crate::actions::Actions;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

fn suffix(path: &Path) -> Option<&str> {
    let (_, token) = path.file_stem()?.to_str()?.rsplit_once('_')?;
    (token.len() == 8 && token.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(token)
}

fn scan(space: &Path, dir: &Path, entries: fs::ReadDir, paths: &mut Vec<(PathBuf, bool)>) {
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.')
            || (dir == Path::new("knowledge") && matches!(name.as_str(), "rules" | "people"))
        {
            continue;
        }
        let path = dir.join(&name);
        if kind.is_dir() {
            if let Ok(children) = fs::read_dir(space.join(&path)) {
                paths.push((path.clone(), true));
                scan(space, &path, children, paths);
            }
        } else if kind.is_file()
            && (name.ends_with(".md") || name.ends_with(".html"))
            && (name != "index.md" || dir == Path::new("knowledge"))
        {
            paths.push((path, false));
        }
    }
}

/// Everything under `knowledge/` that may be a document, parents before children.
pub(super) fn entries(space: &Path) -> Vec<(PathBuf, bool)> {
    let top = Path::new("knowledge");
    if !space.join(top).symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let Ok(entries) = fs::read_dir(space.join(top)) else {
        return vec![];
    };
    let mut paths = vec![];
    scan(space, top, entries, &mut paths);
    paths.sort();
    paths
}

/// The digest of a file, or of a folder's own text.
pub(super) fn digest(space: &Path, path: &Path, folder: bool) -> Option<[u8; 32]> {
    let body = if folder {
        read(space, &path.join("index.md")).unwrap_or_default()
    } else {
        read(space, path).ok()?
    };
    Some(Sha256::digest(body).into())
}

/// Drops what stands as the run found it, keeping the folders above anything that does not.
/// Each tuple is `(path, is_folder, unchanged_ancestor)`.
fn changed(space: &Path, found: &Found, paths: Vec<(PathBuf, bool)>) -> Vec<(PathBuf, bool, bool)> {
    let mut kept: Vec<(PathBuf, bool, bool)> = vec![];
    for (path, folder) in paths.into_iter().rev() {
        let unchanged = found
            .standing
            .get(&path)
            .is_some_and(|was| digest(space, &path, folder).as_ref() == Some(was));
        if !unchanged || kept.iter().any(|(below, _, _)| below.starts_with(&path)) {
            kept.push((path, folder, unchanged));
        }
    }
    kept.reverse();
    kept
}

pub(super) async fn additions(
    found: &Found,
    space: &Path,
    root: &Path,
    actions: &Actions,
    cancel: &CancellationToken,
    context: &Value,
) -> io::Result<()> {
    let files = &found.tracked;
    let top = Path::new("knowledge");
    let paths = changed(space, found, entries(space));
    let known: HashMap<_, _> = files.iter().map(|f| (f.path.as_path(), f)).collect();
    let mut missing: HashMap<_, _> = files
        .iter()
        .filter(|f| {
            space.join(&f.path).symlink_metadata().is_err_and(|e| {
                matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                )
            })
        })
        .filter_map(|f| Some((suffix(&f.path)?, f)))
        .collect();
    let mut directories = HashMap::<PathBuf, Value>::new();
    let mut blocked = HashSet::new();
    let mut first_error = None;
    for (path, folder, unchanged) in paths {
        let source = if folder {
            path.join("index.md")
        } else {
            path.clone()
        };
        if let Some(f) = known.get(source.as_path()) {
            if folder {
                directories.insert(path, json!({"id":f.id}));
            }
            continue;
        }
        let body = if folder && unchanged {
            String::new()
        } else {
            match read(space, &source) {
                Ok(body) => body,
                Err(e) if folder && e.kind() == io::ErrorKind::NotFound => String::new(),
                Err(_) => continue,
            }
        };
        let parent = path.parent().unwrap();
        let prior = if folder {
            None
        } else {
            suffix(&path).and_then(|t| missing.remove(t))
        };
        let mut edit = if let Some(f) = prior {
            json!({"id":f.id,"version":f.version,"body":body})
        } else {
            let title = if folder {
                path.file_name().unwrap().to_string_lossy().into_owned()
            } else {
                path.file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .replace(['-', '_'], " ")
            };
            let format = if !folder && path.extension().is_some_and(|ext| ext == "html") {
                "html"
            } else {
                "markdown"
            };
            json!({"title":title,"format":format,"as":"document","status":"proposed","body":body})
        };
        let keep = prior.is_some_and(|f| f.path.starts_with("knowledge/people"));
        if !keep && parent != top {
            if let Some(doc) = directories.get_mut(parent) {
                if doc.get("scopeKind").is_none()
                    && !cancel.is_cancelled()
                    && !blocked.contains(parent)
                {
                    match super::call(
                        actions,
                        cancel,
                        "search_documents",
                        json!({"ids":[doc["id"]]}),
                    )
                    .await
                    {
                        Some(data)
                            if data[0]["id"] == doc["id"] && data[0]["scopeKind"].is_string() =>
                        {
                            *doc = data[0].clone()
                        }
                        _ => {
                            blocked.insert(parent.to_owned());
                        }
                    }
                }
                edit["parent"] = json!({"kind":"document","id":doc["id"]});
                if prior.is_none() && doc["scopeKind"].is_string() {
                    edit["scopeKind"] = doc["scopeKind"].clone();
                    edit["scopeId"] = doc["scopeId"].clone();
                }
            } else {
                blocked.insert(parent.to_owned());
            }
        } else if !keep && prior.is_some() {
            edit["parent"] = Value::Null;
        } else if !folder && prior.is_none() {
            for (kind, key) in [("task", "taskId"), ("thread", "threadId")] {
                if let Some(id) = context[key].as_str().filter(|s| !s.is_empty()) {
                    edit["parent"] = json!({"kind":kind,"id":id});
                    break;
                }
            }
        }
        if !cancel.is_cancelled()
            && (keep || !blocked.contains(parent))
            && let Some(reply) = super::call(actions, cancel, "edit_document", edit.clone()).await
            && reply["document"]["id"].is_string()
        {
            if folder {
                directories.insert(path, reply["document"].clone());
            }
            continue;
        }
        edit["source_path"] = json!(source);
        if let Err(e) = preserve(root, &edit) {
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}
