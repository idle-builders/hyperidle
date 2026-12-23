#[cfg(test)]
mod tests;
use crate::{context_text, task_prompt, transcript::clip_text};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
};

const MAX_CONVERSATION_UNITS: usize = 10_000;
const MAX_RESUME_UNITS: usize = 18_000;
const MAX_COMPONENT_BYTES: usize = 200;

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
    let trimmed = truncate_bytes(slug.trim_matches('_'), MAX_COMPONENT_BYTES).trim_matches('_');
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
        token = format!("{:x}", Sha256::digest(json!([id, attempt]).to_string()))[..8].to_owned();
        attempt += 1;
    }
    let title = doc["title"].as_str().unwrap_or_default();
    if let Some((base, ext)) = title.rsplit_once('.')
        && !ext.is_empty()
        && ext.len() <= 32
        && ext.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        let sanitized: String = base
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let name = truncate_bytes(&sanitized, MAX_COMPONENT_BYTES);
        format!("{name}_{token}.{ext}")
    } else {
        let ext = if doc["format"] == "html" {
            "html"
        } else {
            "md"
        };
        let s = slug(title);
        let name = truncate_bytes(&s, MAX_COMPONENT_BYTES);
        format!("{name}_{token}.{ext}")
    }
}

fn entry(doc: &Value, path: &str) -> Value {
    json!({"version":doc["version"],"source_path":path,"format":doc["format"].as_str().unwrap_or("markdown"),"scopeKind":doc["scopeKind"]})
}

fn docs(root: &Path, agent: &str, bundle: &Value) -> io::Result<(Value, Vec<String>)> {
    let mut items = json!({});
    let mut people = vec![];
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
                    let base = root.join(dir);
                    if base.is_symlink() {
                        fs::remove_file(&base)?;
                    }
                    let skills = base.join("skills");
                    if skills.is_symlink() {
                        fs::remove_file(&skills)?;
                    }
                    let path = skills.join(&name);
                    if path.is_symlink() {
                        fs::remove_file(&path)?;
                    }
                    fs::create_dir_all(&path)?;
                    write(&path.join("SKILL.md"), body)?;
                }
                items[id] = entry(doc, &format!(".claude/skills/{name}/SKILL.md"));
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
                items[id] = entry(doc, &path);
                if zone == "people" {
                    items[id]["preserveParent"] = json!(true);
                    people.push(format!("- `{path}`"))
                }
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
                    let dir = root.join(&path);
                    fs::create_dir_all(&dir)?;
                    let index = dir.join("index.md");
                    if !index.exists() {
                        write(&index, &format!("# {title}\n"))?
                    }
                    folders.insert(key, path.clone());
                    if items.get(key).is_none() {
                        items[key] = entry(ancestor, &path);
                    }
                }
                ordinary.push((doc, id, body, path));
            }
        }
    }
    for (doc, id, body, zone) in ordinary {
        if let Some(path) = folders.get(id) {
            write(&root.join(path).join("index.md"), body)?;
            items[id] = entry(doc, path);
        } else {
            let path = format!("{zone}/{}", filename(doc, &mut used));
            write(&root.join(&path), body)?;
            items[id] = entry(doc, &path);
        }
    }
    Ok((items, people))
}

pub(crate) fn materialize(
    root: &Path,
    session: &str,
    agent: &str,
    now: &str,
    bundle: &Value,
    toon: &str,
    resume: bool,
) -> io::Result<String> {
    fs::create_dir_all(root)?;
    let old = root.join(".fabric/manifest.json");
    if !root.join(".fabric").is_symlink()
        && !old.is_symlink()
        && old.is_file()
        && let Ok(bytes) = fs::read(&old)
        && let Ok(manifest) = serde_json::from_slice::<Value>(&bytes)
    {
        for entry in manifest["items"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
        {
            let Some(name) = entry["source_path"]
                .as_str()
                .and_then(|s| s.strip_prefix(".claude/skills/"))
                .and_then(|s| s.strip_suffix("/SKILL.md"))
            else {
                continue;
            };
            if directory(name) != name {
                continue;
            }
            for parent in [".claude", ".agents"] {
                let base = root.join(parent);
                let skills = base.join("skills");
                let folder = skills.join(name);
                if base.is_symlink() || skills.is_symlink() || folder.is_symlink() {
                    continue;
                }
                let file = folder.join("SKILL.md");
                if file.is_file() || file.is_symlink() {
                    fs::remove_file(file)?;
                }
                let _ = fs::remove_dir(folder);
            }
        }
    }
    for dir in ["context", "knowledge", ".fabric"] {
        remove(&root.join(dir))?
    }
    let work = root.join("work");
    if work.is_symlink() {
        fs::remove_file(&work)?
    }
    let notes = work.join("task-notes.md");
    if notes.is_symlink() {
        fs::remove_file(&notes)?
    }
    let artifacts = work.join("artifacts");
    if artifacts.is_symlink() {
        fs::remove_file(&artifacts)?
    }
    let keep = (resume || bundle["handoverNotes"].is_null()) && notes.is_file();
    if !resume && bundle["kind"] == "task" && work.is_dir() {
        for file in fs::read_dir(&work)? {
            let path = file?.path();
            if !keep || path != notes {
                remove(&path)?
            }
        }
    }
    for dir in [
        ".fabric",
        "context",
        "knowledge/rules",
        "knowledge/people",
        "work/artifacts",
    ] {
        fs::create_dir_all(root.join(dir))?
    }
    if !keep && bundle["kind"] == "task" {
        write(&notes, bundle["handoverNotes"].as_str().unwrap_or_default())?
    }
    let (items, people) = docs(root, agent, bundle)?;
    let file = root.join("context/session.toon");
    write(&file, toon)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o444))?;
    let manifest = json!({"session_id":session,"assembled_at":now,"items":items});
    write(
        &root.join(".fabric/manifest.json"),
        &serde_json::to_string_pretty(&manifest)?,
    )?;
    if people.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!(
            "## Working with people\n\nRead these About files first. They explain how to work with the people in this run.\n\n{}",
            people.join("\n")
        ))
    }
}

fn author_label(name: Option<&str>, id: &str, is_agent: Option<bool>) -> String {
    let kind = match is_agent {
        Some(true) => ", agent",
        Some(false) => ", person",
        None => "",
    };
    match (name, id.is_empty()) {
        (Some(name), false) => format!("{name} (@{id}{kind}):"),
        (Some(name), true) => format!("{name}:"),
        (None, false) => {
            if kind.is_empty() {
                format!("@{id}:")
            } else {
                format!("@{id} ({}):", &kind[2..])
            }
        }
        (None, true) => "Participant:".into(),
    }
}

fn conversation_section(rows: Option<&Vec<Value>>, agent: &str) -> String {
    let Some(rows) = rows else {
        return String::new();
    };
    let mut lines = Vec::new();
    for row in rows {
        if row.get("type").is_some_and(|t| t != "plain") {
            continue;
        }
        if row.get("deletedAt").is_some_and(|v| !v.is_null())
            || row.get("redactedAt").is_some_and(|v| !v.is_null())
        {
            continue;
        }
        let Some(payload) = row["payload"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(Value::is_object)
        else {
            continue;
        };
        if payload.get("notice").is_some()
            || payload["redacted"].as_bool() == Some(true)
            || payload["format"].as_str() == Some("html")
        {
            continue;
        }
        let Some(text) = payload["text"].as_str() else {
            continue;
        };
        if task_prompt::trim_notes(text).is_empty() {
            continue;
        }
        let sender_id = row["senderId"].as_str().unwrap_or_default();
        if sender_id == agent {
            lines.push(format!("You: {text}"));
            continue;
        }
        let sender_name = row["senderName"].as_str().filter(|s| !s.is_empty());
        let already_labeled = !sender_id.is_empty()
            && (sender_name.is_some_and(|name| text.starts_with(&format!("{name} (@{sender_id}")))
                || text.starts_with(&format!("@{sender_id} ")));
        if already_labeled {
            lines.push(text.to_owned());
        } else {
            let label = author_label(sender_name, sender_id, row["senderIsAgent"].as_bool());
            lines.push(format!("{label} {text}"));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    let header = "## Conversation\nEach line from someone else starts with their name and the @handle that reaches them; to address someone, write their handle in your message.";
    clip_text(
        &format!("{header}\n{}", lines.join("\n")),
        MAX_CONVERSATION_UNITS,
    )
}

fn verdict_message(resume: &Value) -> String {
    let note = resume["note"]
        .as_str()
        .map(task_prompt::trim_notes)
        .filter(|s| !s.is_empty())
        .map(|s| clip_text(s, 4_000));
    match resume["decision"].as_str() {
        Some("approve") => {
            let added = note
                .as_deref()
                .map_or_else(String::new, |n| format!(" They added: \"{n}\""));
            format!(
                "A human read the review you submitted and approved it.{added} Go ahead with what you proposed, then carry on with your work and decide when you are done."
            )
        }
        Some("decline") => {
            let reason = note
                .as_deref()
                .map_or_else(String::new, |n| format!(" Their reason: \"{n}\""));
            format!(
                "A human read the review you submitted and declined it.{reason} What was declined is the approach you proposed, not the task itself — keep working toward the same goal another way, and submit another review if you want to make a different case."
            )
        }
        Some("answer") => {
            let answer = &resume["answer"];
            let said = if let Some(option) = answer["option"].as_str() {
                format!(" They picked \"{}\".", clip_text(option, 4_000))
            } else if let Some(text) = answer["text"].as_str() {
                format!(" They wrote: \"{}\"", clip_text(text, 4_000))
            } else {
                String::new()
            };
            format!(
                "A human answered the question you asked.{said} Carry on with your work using that answer, and decide when you are done."
            )
        }
        Some("message") => resume["answer"]["text"]
            .as_str()
            .map(|t| clip_text(t, 4_000))
            .unwrap_or_default(),
        _ => {
            let mut parts = Vec::new();
            for field in ["decision", "answer", "note"] {
                if let Some(v) = resume.get(field).filter(|v| !v.is_null()) {
                    parts.push(format!(
                        "Resume {field}: {}",
                        clip_text(&v.to_string(), 4_000)
                    ));
                }
            }
            parts.join("\n\n")
        }
    }
}

fn extra_sections(data: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(refs) = data["taskReferences"].as_array() {
        let items: Vec<_> = refs
            .iter()
            .take(20)
            .filter_map(Value::as_str)
            .map(|r| format!("- {}", clip_text(r, 200)))
            .collect();
        if !items.is_empty() {
            out.push(format!("## Explicit references\n\n{}", items.join("\n")));
        }
    }
    if let Some(notes) = data["taskNotes"]
        .as_str()
        .map(task_prompt::trim_notes)
        .filter(|s| !s.is_empty())
    {
        out.push(format!("## Task notes\n\n{}", clip_text(notes, 2_000)));
    }
    out
}

fn session_toon(session: &str, lease: &crate::queue::Lease, bundle: &Value) -> String {
    if bundle["kind"] == "task" && bundle["task"].is_object() {
        return context_text::toon(bundle);
    }
    let data = &lease.payload;
    let task_id = lease.task.as_deref().filter(|s| !s.is_empty());
    let thread_id = data["callingThreadId"].as_str().filter(|s| !s.is_empty());
    let (source_kind, source_id) = if let Some(id) = task_id {
        ("task", id)
    } else if let Some(id) = thread_id {
        ("conversation", id)
    } else {
        ("task-free", lease.stream.as_str())
    };
    let team_id = data["agentConfig"]["teamId"].as_str().unwrap_or_default();
    [
        format!("session_id: {session}"),
        format!("source_kind: {source_kind}"),
        format!("source_id: {source_id}"),
        format!("agent_id: {}", lease.agent),
        format!("team_id: {team_id}"),
    ]
    .join("\n")
}

pub(crate) fn prepare(
    root: &Path,
    session: &str,
    now: &str,
    lease: &crate::queue::Lease,
) -> io::Result<String> {
    let data = &lease.payload;
    let bundle = &data["contextBundle"];
    let resume = &data["resume"];
    let persona = data["agentConfig"]["persona"].as_str().unwrap_or_default();
    let is_task_bundle = bundle["kind"] == "task" && bundle["task"].is_object();
    let task_id = lease.task.as_deref().filter(|s| !s.is_empty());
    let thread_id = data["callingThreadId"].as_str().filter(|s| !s.is_empty());
    let toon = session_toon(session, lease, bundle);
    let people = materialize(
        root,
        session,
        &lease.agent,
        now,
        bundle,
        &toon,
        resume.is_object() || lease.attempt > 0,
    )?;

    let conversation = conversation_section(data["transcript"].as_array(), &lease.agent);
    let extras = extra_sections(data);
    let tools: Value = serde_json::from_str(include_str!("actions.json"))?;

    let mut instructions = if is_task_bundle {
        let mut assembled = context_text::assemble(persona, &task_prompt::bound(bundle), &tools);
        if !conversation.is_empty() {
            assembled.push('\n');
            assembled.push_str(&conversation);
            assembled.push('\n');
        }
        assembled
    } else {
        let mut body = Vec::new();
        let mut req_lines = vec!["## Session request".to_owned()];
        if let Some(id) = task_id {
            req_lines.push(format!("Task ID: {id}"));
        }
        if let Some(id) = thread_id {
            req_lines.push(format!("Conversation ID: {id}"));
        }
        if req_lines.len() == 1 {
            req_lines.push("Task-free session request".into());
        }
        body.push(req_lines.join("\n"));
        if !conversation.is_empty() {
            body.push(conversation.clone());
        }
        body.extend(extras.iter().cloned());
        context_text::assemble_request(persona, &bundle["team"], &tools, &body)
    };
    if !people.is_empty() {
        instructions = format!("{people}\n\n{instructions}");
    }
    if let Some(id) = task_id {
        instructions.push_str(&format!("\n\n## Returning work\nUse `mcp__hyperidle__edit_task` on {id:?} to mark finished work done or hand it over to another owner. If you need a decision first, use `mcp__hyperidle__send_message` with a review or questionnaire and wait for the answer.\n"));
    } else {
        instructions.push_str("\n\n## Returning work\nUse `mcp__hyperidle__send_message` to answer in the calling conversation.\n");
    }
    for file in ["AGENTS.md", "CLAUDE.md"] {
        write(&root.join(file), &instructions)?;
    }

    if resume.is_object() {
        let mut parts = Vec::new();
        let verdict = verdict_message(resume);
        if !verdict.is_empty() {
            parts.push(verdict);
        }
        if !conversation.is_empty() {
            parts.push(conversation);
        }
        if is_task_bundle {
            let section = task_prompt::section(bundle, data);
            if !section.is_empty() {
                parts.push(section);
            }
        } else {
            parts.extend(extras);
        }
        return Ok(clip_text(&parts.join("\n\n"), MAX_RESUME_UNITS));
    }

    let mut parts = vec!["You are the assigned HyperIdle agent. Use the hyperidle MCP tools for workspace actions. Return concise handover notes.".to_owned()];
    if !people.is_empty() {
        parts.push(people);
    }
    let clean_persona = context_text::strip_frontmatter(persona);
    if !clean_persona.is_empty() {
        parts.push(clip_text(clean_persona, 4_000));
    }
    if let Some(task) = task_id {
        parts.push(format!("Task ID: {task}"));
    }
    if let Some(thread) = thread_id {
        parts.push(format!("Conversation ID: {thread}"));
        if task_id.is_none() {
            parts.push("Answer in this conversation using the hyperidle send_message tool.".into());
        }
    }
    if !conversation.is_empty() {
        parts.push(conversation);
    }
    if is_task_bundle {
        let mut params = data.clone();
        params["taskId"] = json!(lease.task);
        if let Some(instruction) = task_prompt::instruction(&params) {
            parts.push(instruction);
        }
        let section = task_prompt::section(bundle, data);
        if !section.is_empty() {
            parts.push(section);
        }
    } else {
        parts.extend(extras);
    }
    Ok(parts.join("\n\n"))
}
