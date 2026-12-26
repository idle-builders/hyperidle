//! A task's sessions: the list on the Work screen, and stopping one.
use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{collections::HashSet, time::Duration};

pub const LIMIT: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    InvalidResponse,
    InvalidInput,
    Rejected,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub state: String,
    pub outcome: Option<String>,
    pub failure_reason: Option<String>,
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn call_with(
    client: &Client,
    link: &Connection,
    action: &str,
    body: Value,
) -> Result<Value, Failure> {
    let request = Request::post(format!("{}/api/actions/{action}", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let writing = action == "stop_session";
    let unavailable = || {
        if writing {
            Failure::Unknown
        } else {
            Failure::Unavailable
        }
    };
    let invalid = || {
        if writing {
            Failure::Unknown
        } else {
            Failure::InvalidResponse
        }
    };
    let response = crate::transport::send(client, &request).map_err(|_| unavailable())?;
    match response.status() {
        200 | 422 => {}
        400 => return Err(Failure::Rejected),
        401 | 403 => return Err(Failure::Unavailable),
        _ => return Err(unavailable()),
    }
    let status = response.status();
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| invalid())?;
    let mut envelope =
        json(std::str::from_utf8(&bytes).map_err(|_| invalid())?).ok_or_else(invalid)?;
    match (status, envelope.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => envelope.remove("data").ok_or_else(invalid),
        (422, Some(false)) => {
            let Some(problems) = envelope.get("problems").and_then(Value::as_array) else {
                return Err(invalid());
            };
            if problems.is_empty() || !problems.iter().all(|p| field(p, "code").is_some()) {
                return Err(invalid());
            }
            if problems
                .iter()
                .any(|p| field(p, "code") == Some("no_person"))
            {
                Err(Failure::Unavailable)
            } else {
                Err(Failure::Rejected)
            }
        }
        _ => Err(invalid()),
    }
}

fn decode(row: &Value, task_id: &str) -> Option<Entry> {
    let optional = |key| match row.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(value)) => Some(Some(value.clone())),
        _ => None,
    };
    let id = field(row, "id").filter(|value| !value.trim().is_empty())?;
    let state = field(row, "state")?;
    if !matches!(state, "queued" | "running" | "ended") || field(row, "taskId")? != task_id {
        return None;
    }
    let outcome: Option<String> = optional("outcome")?;
    if let Some(value) = outcome.as_deref()
        && !matches!(value, "completed" | "failed" | "stopped" | "paused")
    {
        return None;
    }
    Some(Entry {
        id: id.into(),
        state: state.into(),
        outcome,
        failure_reason: optional("failureReason")?.filter(|v| !v.trim().is_empty()),
    })
}

pub fn load(link: &Connection, task_id: &str) -> Result<Vec<Entry>, Failure> {
    load_with(&crate::transport::client(), link, task_id)
}

fn load_with(client: &Client, link: &Connection, task_id: &str) -> Result<Vec<Entry>, Failure> {
    if task_id.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let body = Value::Object(vec![
        ("taskId".into(), task_id.into()),
        ("limit".into(), (LIMIT as u64).into()),
    ]);
    let data = call_with(client, link, "search_sessions", body)?;
    let entries: Vec<Entry> = data
        .as_array()
        .filter(|rows| rows.len() <= LIMIT)
        .and_then(|rows| rows.iter().map(|row| decode(row, task_id)).collect())
        .ok_or(Failure::InvalidResponse)?;
    let mut ids = HashSet::with_capacity(entries.len());
    if entries.iter().any(|entry| !ids.insert(entry.id.as_str())) {
        return Err(Failure::InvalidResponse);
    }
    Ok(entries)
}

pub fn stop(link: &Connection, id: &str) -> Result<(), Failure> {
    if id.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let body = Value::Object(vec![("id".into(), id.into())]);
    let data = call_with(&crate::transport::client(), link, "stop_session", body)?;
    if data == Value::Null {
        Ok(())
    } else {
        Err(Failure::Unknown)
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
