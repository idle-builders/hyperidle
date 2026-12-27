use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub created_at: String,
    pub message_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Questionnaire,
    Review,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    pub thread_id: String,
    pub cursor: Cursor,
    pub kind: Kind,
    pub sender_id: String,
    pub title: String,
    pub task_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<Cursor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub author_name: String,
    pub summary: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Detail {
    pub thread_id: String,
    pub message_id: String,
    pub sender_id: String,
    pub author_name: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
    pub resolution: Option<Resolution>,
    pub content: Content,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Content {
    Questionnaire {
        title: String,
        question: String,
        options: Vec<String>,
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    TooLarge,
    Unexpected,
}

fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

fn field(value: &Value, key: &str) -> Option<String> {
    Some(value.get(key)?.as_str()?.to_owned())
}

fn optional(value: &Value, key: &str) -> Option<Option<String>> {
    match value.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => Some(Some(value.as_str()?.to_owned())),
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|line| Some(line.as_str()?.to_owned()))
        .collect()
}

fn cursor(value: &Value) -> Option<Cursor> {
    Some(Cursor {
        created_at: field(value, "createdAt")?,
        message_id: field(value, "messageId")?,
    })
}

fn page(data: &Value, limit: u64) -> Option<Page> {
    let rows = data.get("items")?.as_array()?;
    if rows.len() as u64 > limit {
        return None;
    }
    let items = rows
        .iter()
        .map(|row| {
            Some(Item {
                thread_id: field(row, "threadId")?,
                cursor: cursor(row)?,
                kind: match row.get("kind")?.as_str()? {
                    "questionnaire" => Kind::Questionnaire,
                    "review" => Kind::Review,
                    _ => return None,
                },
                sender_id: field(row, "senderId")?,
                title: field(row, "title")?,
                task_id: optional(row, "taskId")?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let next = match data.get("next")? {
        Value::Null => None,
        value => Some(cursor(value)?),
    };
    if next.is_some() && next.as_ref() != items.last().map(|item| &item.cursor) {
        return None;
    }
    Some(Page { items, next })
}

fn detail(data: &Value, thread_id: &str, message_id: &str) -> Option<Detail> {
    let row = data.get("message")?;
    if row.get("threadId")?.as_str()? != thread_id || row.get("id")?.as_str()? != message_id {
        return None;
    }
    if row.get("truncated")?.as_bool() != Some(false) {
        return None;
    }
    let redacted = match row.get("redactedAt")? {
        Value::Null => false,
        Value::String(date) if !date.is_empty() => true,
        _ => return None,
    };
    let payload = row.get("payload")?;
    let content = if redacted || payload.get("redacted").and_then(Value::as_bool) == Some(true) {
        Content::Unavailable
    } else {
        match row.get("type")?.as_str()? {
            "questionnaire" => Content::Questionnaire {
                title: field(payload, "title")?,
                question: field(payload, "question")?,
                options: strings(payload.get("options")?)?,
            },
            _ => Content::Unavailable,
        }
    };
    let resolved_at = match row.get("resolvedAt")? {
        Value::Null => None,
        Value::String(date) if !date.is_empty() => Some(date.clone()),
        _ => return None,
    };
    let resolution = if matches!(content, Content::Unavailable) {
        None
    } else {
        resolved_at
            .as_ref()
            .and_then(|_| data.get("resolution"))
            .and_then(|r| {
                Some(Resolution {
                    author_name: field(r, "authorName").filter(|s| !s.trim().is_empty())?,
                    summary: field(r, "summary").filter(|s| !s.trim().is_empty())?,
                })
            })
    };
    Some(Detail {
        thread_id: thread_id.into(),
        message_id: message_id.into(),
        sender_id: field(row, "senderId")?,
        author_name: field(row, "authorName")?,
        created_at: field(row, "createdAt")?,
        resolution,
        resolved_at,
        content,
    })
}

fn post(link: &Connection, path: &str, body: Value) -> Result<Value, Failure> {
    post_with(&crate::transport::client(), link, path, body)
}

fn post_with(
    client: &Client,
    link: &Connection,
    path: &str,
    body: Value,
) -> Result<Value, Failure> {
    let request = Request::post(format!("{}{}", link.endpoint, path))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| Failure::Unexpected)?;
    let status = response.status();
    if !matches!(status, 200 | 422) {
        return Err(Failure::Unexpected);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Unexpected)?;
    let envelope = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Unexpected)?;
    match (status, envelope.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => envelope.get("data").cloned().ok_or(Failure::Unexpected),
        (422, Some(false)) => {
            let problems = envelope
                .get("problems")
                .and_then(Value::as_array)
                .filter(|problems| !problems.is_empty())
                .ok_or(Failure::Unexpected)?;
            let codes = problems
                .iter()
                .map(|problem| {
                    problem
                        .get("code")
                        .and_then(Value::as_str)
                        .filter(|code| !code.trim().is_empty())
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(Failure::Unexpected)?;
            Err(if codes.contains(&"no_person") {
                Failure::Unexpected
            } else if codes.contains(&"not_found") {
                Failure::Unavailable
            } else if codes.contains(&"message_too_large") {
                Failure::TooLarge
            } else {
                Failure::Unexpected
            })
        }
        _ => Err(Failure::Unexpected),
    }
}

pub fn list_requests(
    link: &Connection,
    limit: u64,
    before: Option<&Cursor>,
) -> Result<Page, Failure> {
    if !(1..=50).contains(&limit) {
        return Err(Failure::Unexpected);
    }
    let mut fields = vec![("limit", limit.into())];
    if let Some(before) = before {
        fields.push((
            "before",
            object([
                ("createdAt", before.created_at.as_str().into()),
                ("messageId", before.message_id.as_str().into()),
            ]),
        ));
    }
    let data = post(link, "/api/reads/list_requests", object(fields))?;
    page(&data, limit).ok_or(Failure::Unexpected)
}

pub fn read_message(
    link: &Connection,
    thread_id: &str,
    message_id: &str,
) -> Result<Detail, Failure> {
    if thread_id.is_empty() || message_id.is_empty() {
        return Err(Failure::Unexpected);
    }
    let data = post(
        link,
        "/api/reads/read_message",
        object([
            ("threadId", thread_id.into()),
            ("messageId", message_id.into()),
        ]),
    )?;
    detail(&data, thread_id, message_id).ok_or(Failure::Unexpected)
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
