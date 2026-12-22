use crate::local::{Connection, json};
use rune_http::{Client, ClientConfig, ProxyConfig, Request};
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
    Review(Review),
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Review {
    pub title: String,
    pub reasoning: Vec<String>,
    pub changed: Vec<String>,
    pub previous_review_id: Option<String>,
    pub reviewer: Option<String>,
    pub task_id: Option<String>,
    pub task_round: TaskRound,
    pub material: ReviewMaterial,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TaskRound {
    Standalone,
    Linked { review_message_id: Option<String> },
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReviewMaterial {
    Text(Vec<TextPart>),
    Unsupported,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextPart {
    pub id: String,
    pub label: String,
    pub title: String,
    pub subject: Option<String>,
    pub to: Option<String>,
    pub body: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    TooLarge,
    Unexpected,
}

impl Detail {
    /// Local display prerequisite. The server still decides who may submit a verdict.
    pub fn has_current_review_material(&self) -> bool {
        let Content::Review(review) = &self.content else {
            return false;
        };
        self.resolved_at.is_none()
            && matches!(&review.material, ReviewMaterial::Text(parts) if !parts.is_empty())
            && match &review.task_round {
                TaskRound::Standalone => review.task_id.is_none(),
                TaskRound::Linked { review_message_id } => {
                    review.task_id.is_some()
                        && review_message_id.as_deref() == Some(self.message_id.as_str())
                }
                TaskRound::Unavailable => false,
            }
    }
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

fn review_material(payload: &Value) -> Option<ReviewMaterial> {
    if payload
        .get("producedItemId")
        .is_some_and(|value| !matches!(value, Value::Null))
    {
        return Some(ReviewMaterial::Unsupported);
    }
    let Some(parts) = payload
        .get("parts")
        .filter(|value| !matches!(value, Value::Null))
    else {
        return Some(ReviewMaterial::Unsupported);
    };
    let parts = parts.as_array()?;
    if parts.is_empty() {
        return Some(ReviewMaterial::Unsupported);
    }
    for part in parts {
        let fields = part.as_object()?;
        if field(part, "kind").as_deref() != Some("text")
            || fields.iter().any(|(key, value)| {
                !matches!(
                    key.as_str(),
                    "kind" | "id" | "label" | "title" | "subject" | "to" | "body"
                ) && !matches!(value, Value::Null)
            })
        {
            return Some(ReviewMaterial::Unsupported);
        }
    }
    let parts = parts
        .iter()
        .map(|part| {
            let id = field(part, "id").filter(|s| !s.is_empty())?;
            let label = field(part, "label").filter(|s| !s.is_empty())?;
            let title = field(part, "title").filter(|s| !s.is_empty())?;
            let body = field(part, "body").filter(|s| !s.is_empty())?;
            Some(TextPart {
                id,
                label,
                title,
                subject: optional(part, "subject")?,
                to: optional(part, "to")?,
                body,
            })
        })
        .collect::<Option<_>>()?;
    Some(ReviewMaterial::Text(parts))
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
            "review" => {
                let task_id = optional(payload, "taskId")?;
                let previous_review_id = optional(payload, "previousReviewId")?;
                if previous_review_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id == message_id)
                {
                    return None;
                }
                Content::Review(Review {
                    title: field(payload, "title")?,
                    reasoning: strings(payload.get("reasoning")?)?,
                    changed: match payload.get("changed") {
                        None | Some(Value::Null) => Vec::new(),
                        Some(value) => strings(value)?,
                    },
                    previous_review_id,
                    reviewer: optional(payload, "reviewer")?,
                    task_round: if task_id.is_some() {
                        TaskRound::Unavailable
                    } else {
                        TaskRound::Standalone
                    },
                    task_id,
                    material: review_material(payload)?,
                })
            }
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
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let request = Request::post(format!("http://127.0.0.1:{}{}", link.port, path))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| Failure::Unexpected)?;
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

fn task_round(data: &Value, id: &str) -> Option<TaskRound> {
    let task = data.get("task")?;
    if task.get("id")?.as_str()? != id {
        return None;
    }
    let state = field(task, "state")?;
    if !matches!(
        state.as_str(),
        "proposed" | "accepted" | "hold" | "in_progress" | "blocked" | "review" | "done" | "killed"
    ) {
        return None;
    }
    let review_message_id = match task.get("reviewMessageId")? {
        Value::Null => None,
        Value::String(message_id) if !message_id.is_empty() => Some(message_id.clone()),
        _ => return None,
    };
    Some(TaskRound::Linked {
        review_message_id: (state == "review").then_some(review_message_id).flatten(),
    })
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
    let mut detail = detail(&data, thread_id, message_id).ok_or(Failure::Unexpected)?;
    if let Content::Review(review) = &mut detail.content {
        if let Some(id) = &review.task_id {
            review.task_round = post(
                link,
                "/api/actions/open_task",
                object([("id", id.as_str().into())]),
            )
            .ok()
            .and_then(|data| task_round(&data, id))
            .unwrap_or(TaskRound::Unavailable);
        }
    }
    Ok(detail)
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
