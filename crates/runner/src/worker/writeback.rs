//! Saves what an agent writes under `knowledge/`, and its notes, while it runs and once after.
//! What the run was given is kept in memory: a program can change the manifest on disk.
use crate::CancellationToken;
use crate::actions::Actions;
use hyperidle_domain::merge;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::{CString, OsStr},
    fs::{self, File, Metadata},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

/// How long nothing may change before what did is saved.
const QUIET: Duration = Duration::from_millis(500);
/// How often the folder is looked at.
const LOOK: Duration = Duration::from_millis(250);
const NOTES: [&str; 2] = ["work/session-notes.md", "work/task-notes.md"];
/// How often a save refused as stale is merged and sent again.
const RETRIES: u32 = 5;

/// What tells one state of a file from another without reading it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    modified: (i64, i64),
    changed: (i64, i64),
    size: u64,
    inode: u64,
    folder: bool,
}

/// A document the working folder holds, as `.fabric/manifest.json` lists it.
#[derive(Clone)]
struct Tracked {
    id: String,
    version: i64,
    path: PathBuf,
    /// An About document stays with its person wherever its file goes.
    person: bool,
    html: bool,
    /// A repeated title the server removed from the start of the file.
    heading: String,
    /// The file as last saved, without that heading.
    file: String,
    /// The document's text as last known, which may hold what others wrote since.
    known: String,
}

/// When it was written, where, and its text.
type Change = ((i64, i64), PathBuf, Option<String>);

pub(super) struct Files {
    space: PathBuf,
    seen: BTreeMap<PathBuf, Stamp>,
    tracked: Vec<Tracked>,
    /// Where a new document that lies directly in `knowledge/` hangs.
    parent: Option<Value>,
}

/// No link is followed, and a pipe does not block.
const READ_FLAGS: libc::c_int = libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;

fn open_in(dir: &File, name: &OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: `name` ends in zero and `dir` is open for the whole call.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | READ_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` just opened `fd` and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) }.into())
}

fn read(root: &Path, path: &Path) -> io::Result<String> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(READ_FLAGS | libc::O_DIRECTORY)
        .open(root)?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        file = open_in(&file, name)?;
    }
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut body = vec![];
    file.read_to_end(&mut body)?;
    Ok(String::from_utf8(body)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

fn stamp(meta: &Metadata) -> Stamp {
    Stamp {
        modified: (meta.mtime(), meta.mtime_nsec()),
        changed: (meta.ctime(), meta.ctime_nsec()),
        size: if meta.is_dir() { 0 } else { meta.len() },
        inode: meta.ino(),
        folder: meta.is_dir(),
    }
}

/// Links are never followed.
fn walk(space: &Path, dir: &Path, found: &mut BTreeMap<PathBuf, Stamp>) {
    let Ok(entries) = fs::read_dir(space.join(dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let path = dir.join(entry.file_name());
        if meta.is_dir() {
            walk(space, &path, found);
        } else if !meta.is_file() {
            continue;
        }
        found.insert(path, stamp(&meta));
    }
}

/// Everything that is watched.
fn look(space: &Path) -> BTreeMap<PathBuf, Stamp> {
    let real = |dir: &str| fs::symlink_metadata(space.join(dir)).is_ok_and(|m| m.is_dir());
    let mut found = BTreeMap::new();
    if real("knowledge") {
        walk(space, Path::new("knowledge"), &mut found);
    }
    if real("work") {
        for name in NOTES {
            if let Ok(meta) = fs::symlink_metadata(space.join(name))
                && meta.is_file()
            {
                found.insert(name.into(), stamp(&meta));
            }
        }
    }
    found
}

/// True only when the path is genuinely missing; never follows a link along the way.
fn absent(root: &Path, path: &Path) -> bool {
    let mut cur = root.to_path_buf();
    for part in path.components() {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_symlink() => return false,
            Ok(_) => {}
            Err(e) => {
                return matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                );
            }
        }
    }
    false
}

/// Where `path` stood before an enclosing folder was renamed, if one was.
fn carried_from(path: &Path, renamed: &HashMap<PathBuf, PathBuf>) -> Option<PathBuf> {
    for dir in path.ancestors().skip(1) {
        if let Some(old) = renamed.get(dir) {
            return path.strip_prefix(dir).ok().map(|tail| old.join(tail));
        }
    }
    None
}

/// The eight characters a document's file name ends in, which a move keeps.
fn suffix(path: &Path) -> Option<&str> {
    let (_, token) = path.file_stem()?.to_str()?.rsplit_once('_')?;
    (token.len() == 8 && token.bytes().all(|c| c.is_ascii_alphanumeric())).then_some(token)
}

fn failed(problem: impl Into<String>) -> Value {
    json!({ "error": problem.into() })
}

async fn found(actions: &Actions, id: &str) -> Result<Value, Value> {
    let mut rows = actions
        .call("search_documents", json!({"ids":[id]}))
        .await?;
    Ok(rows.get_mut(0).map(Value::take).unwrap_or_default())
}

/// Compare the same lines on both sides when the server strips a repeated title.
fn without_heading<'a>(file: &'a str, sent: &str, saved: &str) -> &'a str {
    sent.strip_suffix(saved)
        .and_then(|heading| file.strip_prefix(heading))
        .unwrap_or(file)
}

/// A Markdown document takes the agent's changes line by line, beside what others wrote. A save
/// of an app page over someone else's change is dropped; the next one goes over theirs.
async fn update(actions: &Actions, doc: &mut Tracked, body: &str) -> Result<(), Value> {
    let mut file = body.strip_prefix(&doc.heading).unwrap_or(body);
    let (mut version, mut known) = (doc.version, doc.known.clone());
    for tried in 0.. {
        let text = if doc.html {
            body.into()
        } else {
            // @lore merged even when nothing was refused: the file lacks what others wrote before
            let merged = merge::lines(&doc.file, file, &known);
            if merged == known {
                break;
            }
            merged
        };
        let edit = json!({"id":doc.id,"version":version,"body":text});
        match actions.call("edit_document", edit).await {
            Ok(reply) => {
                version = reply["document"]["version"].as_i64().unwrap_or(version);
                known = reply["document"]["body"].as_str().unwrap_or(&text).into();
                file = without_heading(file, &text, &known);
                break;
            }
            Err(refusal) if refusal["code"] == "stale" && doc.html => {
                hyperidle_domain::log::warn(
                    "run-orchestration.writeback",
                    "writeback: stale edit discarded, manifest advanced to the durable version",
                    json!({"documentId": doc.id}),
                );
                let row = found(actions, &doc.id).await.unwrap_or_default();
                version = row["version"].as_i64().unwrap_or(version);
                break;
            }
            Err(refusal) if refusal["code"] == "stale" && tried < RETRIES => {
                let row = found(actions, &doc.id).await?;
                let (Some(now), Some(text)) = (row["version"].as_i64(), row["body"].as_str())
                else {
                    return Err(refusal);
                };
                (version, known) = (now, text.into());
            }
            Err(refusal) => return Err(refusal),
        }
    }
    doc.heading = body[..body.len() - file.len()].into();
    (doc.version, doc.file, doc.known) = (version, file.into(), known);
    Ok(())
}

/// A new document, placed under its folder's with that folder's scope.
fn document(title: &str, format: &str, body: &str, above: Option<&Value>) -> Value {
    let mut new = json!({
        "title":title,"body":body,"format":format,"status":"proposed","as":"document",
    });
    if let Some(doc) = above {
        new["scopeKind"] = doc["scopeKind"].clone();
        new["scopeId"] = doc["scopeId"].clone();
        new["parent"] = json!({"kind":"document","id":doc["id"]});
    }
    new
}

async fn create(
    actions: &Actions,
    tracked: &mut Vec<Tracked>,
    path: PathBuf,
    new: Value,
) -> Result<Value, Value> {
    let html = new["format"] == "html";
    let file = new["body"].as_str().unwrap_or_default().to_owned();
    let mut reply = actions.call("edit_document", new).await?;
    let doc = reply
        .get_mut("document")
        .map(Value::take)
        .unwrap_or_default();
    let (Some(id), Some(version)) = (doc["id"].as_str(), doc["version"].as_i64()) else {
        return Err(failed("No document came back"));
    };
    let known = doc["body"].as_str().unwrap_or(&file);
    let rest = without_heading(&file, &file, known);
    tracked.push(Tracked {
        id: id.into(),
        version,
        path,
        person: false,
        html,
        heading: file[..file.len() - rest.len()].into(),
        known: known.into(),
        file: rest.into(),
    });
    Ok(doc)
}

impl Files {
    /// Takes the working folder as the run finds it: only what changes from here on is saved.
    pub(super) fn open(space: &Path, parent: Option<Value>) -> io::Result<Self> {
        let manifest: Value =
            serde_json::from_str(&read(space, Path::new(".fabric/manifest.json"))?)?;
        let tracked = manifest["items"]
            .as_object()
            .ok_or(io::ErrorKind::InvalidData)?
            .iter()
            .filter_map(|(id, item)| {
                let path: PathBuf = item["source_path"].as_str()?.into();
                // The run's files hold their documents' text as it is; a folder has none.
                let file = read(space, &path).unwrap_or_default();
                Some(Tracked {
                    id: id.clone(),
                    version: item["version"].as_i64()?,
                    path,
                    person: item["preserveParent"] == true,
                    html: item["format"] == "html",
                    heading: String::new(),
                    known: file.clone(),
                    file,
                })
            })
            .collect();
        Ok(Self {
            space: space.into(),
            seen: look(space),
            tracked,
            parent,
        })
    }

    /// Saves whenever the writing stops for a moment, and once more when the run has ended.
    pub(super) async fn follow(
        &mut self,
        actions: &Actions,
        local: &hyperidle_pg::Client,
        session: &str,
        ended: &CancellationToken,
    ) {
        let mut last = self.seen.clone();
        let mut still = Instant::now();
        let mut dirty = false;
        loop {
            tokio::select! {
                _ = ended.cancelled() => break,
                _ = tokio::time::sleep(LOOK) => {}
            }
            let now = look(&self.space);
            if now != last {
                (last, still, dirty) = (now, Instant::now(), true);
            } else if dirty && still.elapsed() >= QUIET {
                dirty = false;
                last = self.save(actions, local, session).await;
                still = Instant::now();
            }
        }
        self.save(actions, local, session).await;
    }

    /// Saves what changed since the last time. A refused or unanswered save drops the rest of
    /// the batch and what it learned, as the old app did. Returns the folder as it looked.
    pub(super) async fn save(
        &mut self,
        actions: &Actions,
        local: &hyperidle_pg::Client,
        session: &str,
    ) -> BTreeMap<PathBuf, Stamp> {
        let now = look(&self.space);
        let mut gone = HashSet::new();
        let mut gone_dirs = HashMap::new();
        let mut kept = BTreeMap::new();
        for (path, &stamp) in &self.seen {
            if now.contains_key(path) {
                continue;
            }
            if absent(&self.space, path) {
                if stamp.folder {
                    gone_dirs.insert(stamp.inode, path.clone());
                }
                gone.insert(path.clone());
            } else {
                kept.insert(path.clone(), stamp);
            }
        }
        let mut renamed_dirs = HashMap::new();
        let mut changed = vec![];
        let mut notes = None;
        for (path, &stamp) in &now {
            let before = self.seen.get(path).copied();
            if before == Some(stamp) {
                kept.insert(path.clone(), stamp);
                continue;
            }
            // Carried along by a renamed folder: neither removed there nor written here.
            if before.is_none()
                && let Some(old) = carried_from(path, &renamed_dirs)
                && self.seen.get(&old) == Some(&stamp)
            {
                gone.remove(&old);
                kept.insert(path.clone(), stamp);
                continue;
            }
            if before.is_none()
                && stamp.folder
                && let Some(old_dir) = gone_dirs.get(&stamp.inode)
            {
                renamed_dirs.insert(path.clone(), old_dir.clone());
            }
            kept.insert(path.clone(), stamp);
            let note = NOTES.iter().any(|name| path == Path::new(name));
            let body = (!stamp.folder)
                .then(|| read(&self.space, path).ok())
                .flatten();
            if note {
                if let Some(body) = body
                    && notes.as_ref().is_none_or(|(at, _)| stamp.modified >= *at)
                {
                    notes = Some((stamp.modified, body));
                }
            } else if (stamp.folder && before.is_none()) || body.is_some() {
                changed.push((stamp.changed, path.clone(), body));
            }
        }
        self.seen = kept;
        changed.sort();
        if let Some((_, body)) = notes
            && local
                .execute(
                    "UPDATE sessions SET notes=$2 WHERE id=$1",
                    &[&session, &body],
                )
                .await
                .is_err()
        {
            hyperidle_domain::log::error(
                "run-orchestration.writeback",
                "writeback: batch failed",
                Value::Null,
            );
        }
        if !changed.is_empty() || !gone.is_empty() {
            let mut tracked = self.tracked.clone();
            match self.send(actions, &mut tracked, changed).await {
                Ok(()) => {
                    tracked.retain(|doc| !gone.contains(&doc.path));
                    self.tracked = tracked;
                }
                Err(refusal) => hyperidle_domain::log::error(
                    "run-orchestration.writeback",
                    "writeback: batch failed",
                    json!({"error": refusal["error"]}),
                ),
            }
        }
        now
    }

    /// In the order of writing. A folder has no text.
    async fn send(
        &self,
        actions: &Actions,
        tracked: &mut Vec<Tracked>,
        changed: Vec<Change>,
    ) -> Result<(), Value> {
        for (_, path, body) in changed {
            let at = tracked.iter().position(|doc| doc.path == path);
            let Some(body) = body else {
                if at.is_none() {
                    self.folder(actions, tracked, &path).await?;
                }
                continue;
            };
            if let Some(at) = at {
                update(actions, &mut tracked[at], &body).await?;
                continue;
            }
            let parent = path.parent().unwrap_or(Path::new("knowledge"));
            // The same name elsewhere with the old place empty is that document, moved.
            let moved = suffix(&path).and_then(|token| {
                tracked.iter().position(|doc| {
                    suffix(&doc.path) == Some(token) && absent(&self.space, &doc.path)
                })
            });
            if let Some(at) = moved {
                if tracked[at].person {
                    tracked[at].path = path;
                    update(actions, &mut tracked[at], &body).await?;
                    continue;
                }
                // Only the place moves; changed text goes with the next write, as before.
                let parent = self.folder(actions, tracked, parent).await?;
                let parent = parent.map(|doc| json!({"kind":"document","id":doc["id"]}));
                let edit = json!({"id":tracked[at].id,"parent":parent});
                let reply = actions.call("edit_document", edit).await?;
                let doc = &mut tracked[at];
                doc.version = reply["document"]["version"].as_i64().unwrap_or(doc.version);
                // The new version may be someone else's text too.
                if let Some(known) = reply["document"]["body"].as_str() {
                    doc.known = known.into();
                }
                doc.path = path;
                continue;
            }
            let title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .replace(['-', '_'], " ");
            let format = if path.extension().is_some_and(|ext| ext == "html") {
                "html"
            } else {
                "markdown"
            };
            let above = self.folder(actions, tracked, parent).await?;
            let mut new = document(&title, format, &body, above.as_ref());
            if above.is_none()
                && let Some(parent) = &self.parent
            {
                new["parent"] = parent.clone();
            }
            create(actions, tracked, path, new).await?;
        }
        Ok(())
    }

    /// The document of a folder, making those that have none yet; `knowledge/` has none.
    async fn folder(
        &self,
        actions: &Actions,
        tracked: &mut Vec<Tracked>,
        dir: &Path,
    ) -> Result<Option<Value>, Value> {
        let mut missing = vec![];
        let mut above = None;
        for dir in dir
            .ancestors()
            .take_while(|d| *d != Path::new("knowledge") && !d.as_os_str().is_empty())
        {
            let Some(known) = tracked.iter().find(|doc| doc.path == dir) else {
                missing.push(dir);
                continue;
            };
            let row = found(actions, &known.id).await?;
            if !row["scopeKind"].is_string() {
                return Err(failed("The folder's document is gone"));
            }
            above = Some(row);
            break;
        }
        for dir in missing.into_iter().rev() {
            let title = dir.file_name().unwrap_or_default().to_string_lossy();
            let new = document(&title, "markdown", "", above.as_ref());
            above = Some(create(actions, tracked, dir.into(), new).await?);
        }
        Ok(above)
    }
}

#[cfg(test)]
mod read_tests {
    use super::read;
    use std::{ffi::CString, fs, os::unix::fs::symlink, path::Path};

    #[test]
    fn only_a_plain_file_reached_without_a_link_is_read() {
        let temp = hyperidle_domain::temp::TempDir::new().unwrap();
        let root = temp.path().join("root");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/file"), "text").unwrap();
        fs::write(root.join("bytes"), [b'a', 0xff]).unwrap();
        assert_eq!(read(&root, Path::new("a/b/file")).unwrap(), "text");
        assert_eq!(read(&root, Path::new("bytes")).unwrap(), "a\u{fffd}");

        symlink("a", root.join("linked")).unwrap();
        symlink("b/file", root.join("a/leaf")).unwrap();
        symlink(&root, temp.path().join("linked-root")).unwrap();
        fs::write(root.join("twice"), "").unwrap();
        fs::hard_link(root.join("twice"), root.join("again")).unwrap();
        let pipe = CString::new(root.join("pipe").into_os_string().into_encoded_bytes()).unwrap();
        // SAFETY: `pipe` is a string that ends in zero.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        for path in [
            "linked/b/file",
            "a/leaf",
            "twice",
            "pipe",
            "a/b",
            "missing",
            "a/b/file/below",
            "../root/bytes",
            "/bytes",
            "./bytes",
            "nul\0",
        ] {
            assert!(read(&root, Path::new(path)).is_err(), "{path:?}");
        }
        for root in [temp.path().join("linked-root"), root.join("bytes")] {
            assert!(read(&root, Path::new("a/b/file")).is_err(), "{root:?}");
        }
    }
}
