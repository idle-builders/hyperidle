use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{io::Read, os::unix::net::UnixStream, path::Path, time::Duration};

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    InvalidResponse,
    InvalidInput,
    Rejected,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Team {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Codex,
    Claude,
}

impl Program {
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
}

pub fn local_programs(profile: &Path) -> (Vec<Program>, Option<&'static str>) {
    let snapshot = || {
        let socket = UnixStream::connect(profile.join("runner/runner.sock")).ok()?;
        // On macOS, SO_RCVTIMEO returns EINVAL if the peer already wrote and closed the socket,
        // even though the buffered bytes are still ready to read without blocking.
        if let Err(err) = socket.set_read_timeout(Some(Duration::from_secs(5)))
            && err.kind() != std::io::ErrorKind::InvalidInput
        {
            return None;
        }
        let mut data = String::new();
        socket.take(512).read_to_string(&mut data).ok()?;
        json(&data).filter(|value| value.as_object().is_some())
    };
    let Some(data) = snapshot() else {
        return (
            vec![],
            Some("Runner unavailable. Check the host and refresh."),
        );
    };
    let ready: Vec<_> = [Program::Codex, Program::Claude]
        .into_iter()
        .filter(|p| field(&data, p.key()) == Some("ready"))
        .collect();
    let notice = match (field(&data, "codex"), field(&data, "claude")) {
        (Some("unauthenticated"), Some("unauthenticated")) => {
            Some("Run codex login or claude auth login, then restart the runner.")
        }
        (Some("unauthenticated"), _) => Some("Run codex login, then restart the runner."),
        (_, Some("unauthenticated")) => Some("Run claude auth login, then restart the runner."),
        (Some("missing"), Some("missing")) => {
            Some("Install Codex or Claude and restart the runner.")
        }
        _ if ready.is_empty() => Some("Runner is not ready. Refresh to check again."),
        _ => None,
    };
    (ready, notice)
}

pub struct NewTask<'a> {
    pub thread_id: &'a str,
    pub team_id: &'a str,
    pub program: Program,
    pub title: &'a str,
    pub brief: &'a str,
    pub criterion: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub owner_id: Option<String>,
    pub state: String,
    pub paused: Option<String>,
    pub need: Option<String>,
    pub review_message_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Session {
    pub state: String,
    pub outcome: Option<String>,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub failure_reason: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub active_run_owner: bool,
    pub task: Task,
    // Historical evidence for this owner. The read has no current dispatch ID.
    pub latest_session: Result<Option<Session>, Failure>,
}

pub(crate) fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn nullable(value: &Value, key: &str) -> Option<Option<String>> {
    match value.get(key)? {
        Value::Null => Some(None),
        text => Some(Some(text.as_str()?.into())),
    }
}

pub(crate) fn call(link: &Connection, action: &str, body: Value) -> Result<Value, Failure> {
    call_with(&crate::transport::client(), link, action, body)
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
    let writing = matches!(action, "edit_task" | "stop_session");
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
        (200, Some(true)) => {
            let Value::Object(ref mut fields) = envelope else {
                return Err(invalid());
            };
            let index = fields
                .iter()
                .position(|(key, _)| key == "data")
                .ok_or_else(invalid)?;
            Ok(fields.swap_remove(index).1)
        }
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

fn rows<T>(
    data: &Value,
    limit: usize,
    decode: impl Fn(&Value) -> Option<T>,
) -> Result<Vec<T>, Failure> {
    data.as_array()
        .filter(|rows| rows.len() <= limit)
        .and_then(|rows| rows.iter().map(decode).collect())
        .ok_or(Failure::InvalidResponse)
}

pub fn teams(link: &Connection) -> Result<Vec<Team>, Failure> {
    let data = call(link, "open_user", object([]))?;
    let teams = data
        .get("user")
        .and_then(|user| user.get("teams"))
        .ok_or(Failure::InvalidResponse)?;
    rows(teams, usize::MAX, |team| {
        Some(Team {
            id: field(team, "id")?.into(),
            name: field(team, "name")?.into(),
        })
    })
}

pub(crate) fn task(data: &Value, thread_id: &str) -> Option<Task> {
    if field(data, "threadId")? != thread_id {
        return None;
    }
    let id = field(data, "id").filter(|value| !value.trim().is_empty())?;
    let state = field(data, "state")?;
    if !matches!(
        state,
        "proposed" | "accepted" | "hold" | "in_progress" | "blocked" | "review" | "done" | "killed"
    ) {
        return None;
    }
    let paused = match data.get("paused") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if matches!(value.as_str(), "hold" | "stopped") => {
            Some(value.clone())
        }
        _ => return None,
    };
    Some(Task {
        id: id.into(),
        title: field(data, "title")?.into(),
        owner_id: nullable(data, "ownerAgentId")?,
        state: state.into(),
        paused,
        need: nullable(data, "need")?,
        review_message_id: (state == "review")
            .then_some(nullable(data, "reviewMessageId")?)
            .flatten(),
    })
}

pub fn create(link: &Connection, input: NewTask<'_>) -> Result<Task, Failure> {
    if [
        input.thread_id,
        input.team_id,
        input.title,
        input.brief,
        input.criterion,
    ]
    .iter()
    .any(|value| value.trim().is_empty())
    {
        return Err(Failure::InvalidInput);
    }
    let criterion = object([
        ("id", "d1".into()),
        ("what", input.criterion.into()),
        ("by", "check".into()),
        ("state", "open".into()),
        ("how", Value::Null),
    ]);
    let data = call(
        link,
        "edit_task",
        object([
            ("threadId", input.thread_id.into()),
            ("teamId", input.team_id.into()),
            ("program", input.program.key().into()),
            ("title", input.title.into()),
            ("description", input.brief.into()),
            ("state", "accepted".into()),
            ("startRun", true.into()),
            ("doneWhen", Value::Array(vec![criterion])),
        ]),
    )?;
    data.get("task")
        .and_then(|data| task(data, input.thread_id))
        .ok_or(Failure::Unknown)
}

pub fn list(link: &Connection, thread_id: &str) -> Result<Vec<Task>, Failure> {
    const LIMIT: usize = 40;
    let data = call(
        link,
        "search_tasks",
        object([
            ("threadId", thread_id.into()),
            ("limit", (LIMIT as u64).into()),
        ]),
    )?;
    rows(&data, LIMIT, |data| task(data, thread_id))
}

/// A run that is still going.
pub(crate) fn runs(user: &Value) -> bool {
    user.get("run").and_then(Value::as_bool) == Some(true)
        && field(user, "status") != Some("retired")
}

pub fn status(link: &Connection, thread_id: &str, id: &str) -> Result<Status, Failure> {
    let data = call(link, "open_task", object([("id", id.into())]))?;
    let task = data
        .get("task")
        .and_then(|data| task(data, thread_id))
        .filter(|task| task.id == id)
        .ok_or(Failure::InvalidResponse)?;
    // The owner's row says whether it is a run that is still going; without it, one can be started.
    let active_run_owner = task.owner_id.as_deref().is_some_and(|id| {
        let body = object([("ids", Value::Array(vec![id.into()]))]);
        call(link, "search_users", body).is_ok_and(|users| {
            users
                .as_array()
                .is_some_and(|users| users.iter().any(|u| field(u, "id") == Some(id) && runs(u)))
        })
    });
    let latest_session = match &task.owner_id {
        Some(owner) => latest_session(link, id, owner),
        None => Ok(None),
    };
    Ok(Status {
        active_run_owner,
        task,
        latest_session,
    })
}

fn latest_session(link: &Connection, id: &str, owner: &str) -> Result<Option<Session>, Failure> {
    let data = call(
        link,
        "search_sessions",
        object([
            ("taskId", id.into()),
            ("agentId", owner.into()),
            ("limit", 10u64.into()),
        ]),
    )?;
    let sessions = rows(&data, 10, |data| {
        let state = field(data, "state")?;
        if field(data, "taskId")? != id
            || field(data, "agentId")? != owner
            || !matches!(state, "queued" | "running" | "ended")
        {
            return None;
        }
        Some(Session {
            state: state.into(),
            outcome: nullable(data, "outcome")?,
            queued_at: nullable(data, "queuedAt")?,
            started_at: nullable(data, "startedAt")?,
            ended_at: nullable(data, "endedAt")?,
            failure_reason: nullable(data, "failureReason")?,
        })
    })?;
    Ok(sessions.into_iter().next())
}

pub const DOCUMENT_LIMIT: usize = 20;
pub const MAX_DOCUMENT_BODY_CHARS: usize = 16_384;

#[derive(Debug, PartialEq, Eq)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub format: String,
    pub status: String,
    pub body: Option<String>,
    pub truncated: bool,
}

fn bound_body(raw: &str) -> (String, bool) {
    match raw.char_indices().nth(MAX_DOCUMENT_BODY_CHARS) {
        Some((cutoff, _)) => (raw[..cutoff].into(), true),
        None => (raw.into(), false),
    }
}

fn document(data: &Value, thread: &str, inspect: bool) -> Option<Document> {
    if field(data, "parentKind")? != "thread" || field(data, "parentId")? != thread {
        return None;
    }
    if data
        .get("as")
        .is_some_and(|value| value.as_str() != Some("artifact"))
    {
        return None;
    }
    let id = field(data, "id")?;
    let title = field(data, "title")?;
    let format = field(data, "format")?;
    let status = field(data, "status")?;
    let raw_body = field(data, "body")?;
    if id.is_empty()
        || title.trim().is_empty()
        || format.is_empty()
        || format.chars().any(char::is_control)
        || !matches!(status, "proposed" | "active" | "stale" | "archived")
    {
        return None;
    }
    let (body, truncated) = if inspect && format == "markdown" {
        let (bounded, truncated) = bound_body(raw_body);
        (Some(bounded), truncated)
    } else {
        (None, false)
    };
    Some(Document {
        id: id.into(),
        title: title.into(),
        format: format.into(),
        status: status.into(),
        body,
        truncated,
    })
}

pub fn documents(
    link: &Connection,
    thread: &str,
    selected: Option<&str>,
) -> Result<Vec<Document>, Failure> {
    if thread.trim().is_empty() {
        return Err(Failure::InvalidInput);
    }
    let data = call(
        link,
        "search_documents",
        object([
            (
                "parent",
                object([("kind", "thread".into()), ("id", thread.into())]),
            ),
            ("limit", (DOCUMENT_LIMIT as u64).into()),
        ]),
    )?;
    let selected = selected.filter(|id| !id.is_empty());
    let docs = rows(&data, DOCUMENT_LIMIT, |data| {
        document(
            data,
            thread,
            selected.is_some() && selected == field(data, "id"),
        )
    })?;
    let mut ids = std::collections::HashSet::with_capacity(docs.len());
    if docs.iter().any(|doc| !ids.insert(doc.id.as_str())) {
        return Err(Failure::InvalidResponse);
    }
    Ok(docs)
}

#[cfg(test)]
#[path = "task_api_tests.rs"]
mod tests;
