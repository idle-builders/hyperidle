use crate::{
    local::Connection,
    task_api::{Failure, Program, Task, call, field, object, task},
};
use rune_json::Value;
use std::collections::HashSet;

pub const LIMIT: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub state: String,
    pub outcome: Option<String>,
    pub failure_reason: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    Task(&'a str),
    Thread(&'a str),
}

fn optional_str(row: &Value, key: &str) -> Option<Option<String>> {
    match row.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(value)) => Some(Some(value.clone())),
        _ => None,
    }
}

pub(crate) fn decode(row: &Value, scope: Scope<'_>) -> Option<Entry> {
    let id = field(row, "id").filter(|value| !value.trim().is_empty())?;
    let state = field(row, "state")?;
    if !matches!(state, "queued" | "running" | "ended") {
        return None;
    }
    match scope {
        Scope::Task(task_id) if field(row, "taskId")? != task_id => return None,
        Scope::Thread(thread_id) if field(row, "threadId")? != thread_id => return None,
        _ => {}
    }
    let task_id = optional_str(row, "taskId")?;
    if task_id.as_deref().is_some_and(|v| v.trim().is_empty()) {
        return None;
    }
    let outcome = optional_str(row, "outcome")?;
    if let Some(value) = outcome.as_deref()
        && !matches!(value, "completed" | "failed" | "stopped" | "paused")
    {
        return None;
    }
    let failure_reason = optional_str(row, "failureReason")?.filter(|v| !v.trim().is_empty());
    Some(Entry {
        id: id.into(),
        state: state.into(),
        outcome,
        failure_reason,
        task_id,
    })
}

fn load_scope(link: &Connection, scope: Scope<'_>) -> Result<Vec<Entry>, Failure> {
    let (key, id) = match scope {
        Scope::Task(id) => ("taskId", id),
        Scope::Thread(id) => ("threadId", id),
    };
    if id.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let data = call(
        link,
        "search_sessions",
        object([(key, id.into()), ("limit", (LIMIT as u64).into())]),
    )?;
    let entries: Vec<Entry> = data
        .as_array()
        .filter(|rows| rows.len() <= LIMIT)
        .and_then(|rows| rows.iter().map(|row| decode(row, scope)).collect())
        .ok_or(Failure::InvalidResponse)?;
    let mut ids = HashSet::with_capacity(entries.len());
    if entries.iter().any(|entry| !ids.insert(entry.id.as_str())) {
        return Err(Failure::InvalidResponse);
    }
    Ok(entries)
}

pub fn load(link: &Connection, task_id: &str) -> Result<Vec<Entry>, Failure> {
    load_scope(link, Scope::Task(task_id))
}

pub fn load_thread(link: &Connection, thread_id: &str) -> Result<Vec<Entry>, Failure> {
    load_scope(link, Scope::Thread(thread_id))
}

pub fn stop(link: &Connection, id: &str) -> Result<(), Failure> {
    if id.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let data = call(link, "stop_session", object([("id", id.into())]))?;
    if data == Value::Null {
        Ok(())
    } else {
        Err(Failure::Unknown)
    }
}

pub fn start(
    link: &Connection,
    thread_id: &str,
    task_id: &str,
    accept: bool,
    program: Program,
) -> Result<Task, Failure> {
    if thread_id.trim().is_empty() || task_id.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let mut fields = vec![
        ("id".into(), task_id.into()),
        ("program".into(), program.key().into()),
        ("startRun".into(), true.into()),
    ];
    if accept {
        fields.push(("state".into(), "accepted".into()));
    }
    let data = call(link, "edit_task", Value::Object(fields))?;
    data.get("task")
        .and_then(|value| task(value, thread_id))
        .filter(|updated| {
            updated.id == task_id
                && updated
                    .owner_id
                    .as_deref()
                    .is_some_and(|owner| !owner.trim().is_empty())
        })
        .ok_or(Failure::Unknown)
}
