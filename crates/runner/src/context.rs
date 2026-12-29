#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod tests;
use crate::context_text;
use hyperidle_domain::sha::{Sha256, hex};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// The `_`, the eight-character token and the `.` around a document's name.
const AFFIX_BYTES: usize = 10;
/// The longest file name the file system takes; the old app failed on anything longer.
const MAX_NAME_BYTES: usize = 255;

fn make_writable_tree(dir: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if meta.is_symlink() || !meta.is_dir() {
        return Ok(());
    }
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700))?;
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let entry_meta = fs::symlink_metadata(&path)?;
        if entry_meta.is_dir() {
            make_writable_tree(&path)?;
        }
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => match fs::remove_dir_all(path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                make_writable_tree(path)?;
                fs::remove_dir_all(path)
            }
            res => res,
        },
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn write(path: &Path, body: &str) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_dir() => fs::remove_file(path)?,
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::File::create_new(path)?.write_all(body.as_bytes())
}

fn truncate_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        let ch = if c.is_ascii_alphanumeric() || ".-".contains(c) {
            c
        } else {
            '_'
        };
        if ch != '_' || !out.ends_with('_') {
            out.push(ch)
        }
    }
    out
}

fn directory(title: &str) -> String {
    let slug = slug(title);
    let trimmed = truncate_bytes(slug.trim_matches('_'), MAX_NAME_BYTES).trim_matches('_');
    match trimmed {
        "" | "." | ".." => "untitled".into(),
        s => s.into(),
    }
}

fn filename(doc: &Value, used: &mut HashSet<String>) -> String {
    let id = doc["id"].as_str().unwrap_or_default();
    let mut rest = id;
    while let Some((p, next)) = rest.split_once('_') {
        if p.is_empty() || !p.bytes().all(|c| c.is_ascii_lowercase()) {
            break;
        }
        rest = next
    }
    let mut token: String = rest.chars().take(8).collect();
    let mut attempt = 0;
    while token.len() != 8
        || !token.bytes().all(|c| c.is_ascii_alphanumeric())
        || !used.insert(token.to_ascii_lowercase())
    {
        token = hex(Sha256::digest(json!([id, attempt]).to_string()))[..8].to_owned();
        attempt += 1;
    }
    let title = doc["title"].as_str().unwrap_or_default();
    if let Some((base, ext)) = title.rsplit_once('.')
        && !ext.is_empty()
        && ext.len() <= MAX_NAME_BYTES - AFFIX_BYTES
        && ext.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        let sanitized: String = base
            .chars()
            .map(|c| {
                if matches!(
                    c,
                    '\0' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                ) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let name = truncate_bytes(&sanitized, MAX_NAME_BYTES - AFFIX_BYTES - ext.len());
        format!("{name}_{token}.{ext}")
    } else {
        let ext = if doc["format"] == "html" {
            "html"
        } else {
            "md"
        };
        let s = slug(title);
        let name = truncate_bytes(&s, MAX_NAME_BYTES - AFFIX_BYTES - ext.len());
        format!("{name}_{token}.{ext}")
    }
}

/// One line of `.fabric/manifest.json`, by document id.
struct Item {
    id: String,
    version: Value,
    path: String,
    format: String,
    scope: Value,
    person: bool,
}

/// The manifest's lines in the order they were first written.
#[derive(Default)]
struct Items(Vec<Item>);

impl Items {
    fn has(&self, id: &str) -> bool {
        self.0.iter().any(|item| item.id == id)
    }

    fn put(&mut self, doc: &Value, id: &str, path: &str, format: Option<&str>, person: bool) {
        let item = Item {
            id: id.to_owned(),
            version: doc["version"].clone(),
            path: path.to_owned(),
            format: format
                .or(doc["format"].as_str())
                .unwrap_or("markdown")
                .to_owned(),
            scope: doc["scopeKind"].clone(),
            person,
        };
        match self.0.iter_mut().find(|item| item.id == id) {
            Some(slot) => *slot = item,
            None => self.0.push(item),
        }
    }

    fn manifest(&self, session: &str, now: &str) -> String {
        let text = |value: &str| Value::from(value).to_string();
        let items: Vec<_> = self
            .0
            .iter()
            .map(|item| {
                format!(
                    "\n    {}: {{\n      \"version\": {},\n      \"source_path\": {},\n      \"format\": {},\n      \"scopeKind\": {}{}\n    }}",
                    text(&item.id),
                    item.version,
                    text(&item.path),
                    text(&item.format),
                    item.scope,
                    if item.person {
                        ",\n      \"preserveParent\": true"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        let items = if items.is_empty() {
            "{}".to_owned()
        } else {
            format!("{{{}\n  }}", items.join(","))
        };
        format!(
            "{{\n  \"session_id\": {},\n  \"assembled_at\": {},\n  \"items\": {items}\n}}",
            text(session),
            text(now)
        )
    }
}

/// Creates `relative` under `root`, replacing any link on the way: a program may have left one that
/// leads out of its working folder.
fn folder(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let mut path = root.to_owned();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        path.push(part);
        if path.is_symlink() {
            fs::remove_file(&path)?;
        }
    }
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn docs(root: &Path, agent: &str, bundle: &Value) -> io::Result<Items> {
    let mut items = Items::default();
    let mut used = HashSet::new();
    let mut ordinary = vec![];
    let mut folders = HashMap::new();
    for doc in bundle["documents"].as_array().into_iter().flatten() {
        if doc["slot"].as_str() == Some("prompt") {
            continue;
        }
        let id = doc["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(io::ErrorKind::InvalidData)?;
        let body = doc["body"].as_str().ok_or(io::ErrorKind::InvalidData)?;
        match doc["slot"].as_str() {
            Some("skill") => {
                let name = directory(doc["title"].as_str().unwrap_or_default());
                for dir in [".claude", ".agents"] {
                    let path = folder(root, &format!("{dir}/skills/{name}"))?;
                    write(&path.join("SKILL.md"), body)?;
                }
                let path = format!(".claude/skills/{name}/SKILL.md");
                items.put(doc, id, &path, None, false);
            }
            Some(role @ ("rule" | "agent_file")) => {
                let zone = if role == "rule" {
                    "rules"
                } else if doc["agentBindingId"]
                    .as_str()
                    .is_some_and(|a| !a.is_empty() && a != agent)
                {
                    "people"
                } else {
                    continue;
                };
                let path = format!("knowledge/{zone}/{}", filename(doc, &mut used));
                write(&root.join(&path), body)?;
                items.put(doc, id, &path, None, zone == "people");
            }
            _ => {
                let mut path = "knowledge".to_string();
                for ancestor in doc["parentChain"].as_array().into_iter().flatten() {
                    let key = ancestor["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or(io::ErrorKind::InvalidData)?;
                    let title = ancestor["title"].as_str().unwrap_or_default();
                    path.push('/');
                    path.push_str(&directory(title));
                    let index = folder(root, &path)?.join("index.md");
                    if !fs::symlink_metadata(&index).is_ok_and(|m| m.is_file()) {
                        write(&index, &format!("# {title}\n"))?
                    }
                    folders.insert(key, path.clone());
                    if !items.has(key) {
                        items.put(ancestor, key, &path, Some("markdown"), false);
                    }
                }
                ordinary.push((doc, id, body, path));
            }
        }
    }
    for (doc, id, body, zone) in ordinary {
        if let Some(path) = folders.get(id) {
            write(&root.join(path).join("index.md"), body)?;
            items.put(doc, id, path, None, false);
        } else {
            let path = format!("{zone}/{}", filename(doc, &mut used));
            write(&root.join(&path), body)?;
            items.put(doc, id, &path, None, false);
        }
    }
    Ok(items)
}

/// A task run starts from a clean folder; any other run adds to what is there.
fn clean(root: &Path, bundle: &Value) -> io::Result<()> {
    for dir in ["context", "knowledge", ".fabric"] {
        remove(&root.join(dir))?
    }
    let work = root.join("work");
    let notes = work.join("task-notes.md");
    let keep = bundle["handoverNotes"].is_null()
        && !work.is_symlink()
        && fs::symlink_metadata(&notes).is_ok_and(|m| m.is_file());
    if !keep {
        return remove(&work);
    }
    for entry in fs::read_dir(&work)? {
        let path = entry?.path();
        if path != notes {
            remove(&path)?
        }
    }
    Ok(())
}

/// Writes the run's working folder and returns what to put above the instructions.
fn materialize(
    root: &Path,
    session: &str,
    now: &str,
    lease: &crate::queue::Lease,
) -> io::Result<String> {
    fs::create_dir_all(root)?;
    let bundle = &lease.payload["contextBundle"];
    let task_run = bundle["kind"] == "task" && bundle["task"].is_object();
    if task_run {
        clean(root, bundle)?;
    }
    for dir in [
        ".fabric",
        "context",
        "knowledge/rules",
        "knowledge/people",
        "work/artifacts",
    ] {
        folder(root, dir)?;
    }
    if task_run {
        let notes = root.join("work/task-notes.md");
        let handover = bundle["handoverNotes"].as_str();
        if handover.is_some() || !fs::symlink_metadata(&notes).is_ok_and(|m| m.is_file()) {
            write(&notes, handover.unwrap_or_default())?
        }
    }
    let items = docs(root, &lease.agent, bundle)?;
    let toon = root.join("context/session.toon");
    if task_run {
        write(&toon, &context_text::toon(bundle))?;
        fs::set_permissions(toon, fs::Permissions::from_mode(0o444))?;
    } else {
        write(
            &toon,
            &format!(
                "session_id: {session}\nsource_kind: {}\nsource_id: {}\nagent_id: {}\nteam_id: {}\ncorrelation_json: {}",
                lease.source_kind,
                lease.source_id,
                lease.agent,
                lease.team.as_deref().unwrap_or("task-free"),
                context_text::correlation(&lease.correlation)
            ),
        )?;
    }
    write(
        &root.join(".fabric/manifest.json"),
        &items.manifest(session, now),
    )?;
    let people: Vec<_> = bundle["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|doc| doc["slot"] == "agent_file")
        .filter_map(|doc| items.0.iter().find(|item| doc["id"] == item.id.as_str()))
        .map(|item| format!("- `{}`", item.path))
        .collect();
    Ok(if people.is_empty() {
        String::new()
    } else {
        format!(
            "## Working with people\n\nRead these About files first. They explain how to work with the people in this run.\n\n{}\n\n",
            people.join("\n")
        )
    })
}

/// Writes what the agent reads and returns what its program is sent.
pub(crate) fn prepare(
    root: &Path,
    session: &str,
    now: &str,
    lease: &crate::queue::Lease,
) -> io::Result<String> {
    let people = materialize(root, session, now, lease)?;
    let mut tools: Vec<Value> = serde_json::from_str(include_str!("actions.json"))?;
    // Every run has this one, and what the agent reads never listed it.
    tools.retain(|tool| tool["name"] != "return_status");
    let tools = Value::Array(tools);
    let instructions = people + &context_text::instructions(lease, &tools);
    for file in ["AGENTS.md", "CLAUDE.md"] {
        write(&root.join(file), &instructions)?;
    }
    let resume = &lease.payload["resume"];
    if resume.is_object() {
        return Ok(context_text::verdict_message(resume));
    }
    let bundle = &lease.payload["contextBundle"];
    let instruction = if bundle["kind"] == "task" {
        context_text::task_instruction(bundle)
    } else {
        String::new()
    };
    Ok(match context_text::trim(&instruction) {
        "" => "proceed".into(),
        said => said.to_owned(),
    })
}
