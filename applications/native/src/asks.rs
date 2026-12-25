use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{collections::HashSet, time::Duration};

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
    // Two parts can render identically while pointing at different lines, items or regions.
    pub evidence: String,
    pub title: String,
    pub stage: Option<String>,
    pub reasoning: Vec<String>,
    pub changed: Vec<String>,
    pub flags: Vec<Flag>,
    pub previous_review_id: Option<String>,
    pub reviewer: Option<String>,
    pub task_id: Option<String>,
    pub task_round: TaskRound,
    pub context: TaskContext,
    pub material: ReviewMaterial,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TaskContext {
    None,
    Loaded(Vec<String>),
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TaskRound {
    Standalone,
    Linked { review_message_id: Option<String> },
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReviewMaterial {
    Parts(Vec<TextPart>),
    Unsupported,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextPart {
    pub interactive: bool,
    pub page: Option<String>,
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
            && matches!(&review.material, ReviewMaterial::Parts(parts) if !parts.is_empty())
            && match (&review.task_round, &review.context) {
                (TaskRound::Standalone, TaskContext::None) => review.task_id.is_none(),
                (TaskRound::Linked { review_message_id }, TaskContext::Loaded(_)) => {
                    review.task_id.is_some()
                        && review_message_id.as_deref() == Some(self.message_id.as_str())
                }
                _ => false,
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

fn non_empty(value: &Value, key: &str) -> Option<String> {
    field(value, key).filter(|s| !s.is_empty())
}

fn only_keys(value: &Value, allowed: &[&str]) -> bool {
    value.as_object().is_some_and(|fields| {
        fields
            .iter()
            .all(|(k, v)| allowed.contains(&k.as_str()) || matches!(v, Value::Null))
    })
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

pub(crate) fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(fields) => {
            let mut sorted: Vec<(String, Value)> = fields
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Null))
                .map(|(k, v)| (k.clone(), canonical(v)))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}

#[cfg(test)]
fn review_material(payload: &Value) -> Option<ReviewMaterial> {
    Some(review_content(payload)?.0)
}

fn review_content(payload: &Value) -> Option<(ReviewMaterial, Vec<Flag>)> {
    if !only_keys(
        payload,
        &[
            "title",
            "reasoning",
            "stage",
            "parts",
            "flags",
            "previousReviewId",
            "changed",
            "producedItemId",
            "reviewer",
            "taskId",
        ],
    ) {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    }
    if payload
        .get("producedItemId")
        .is_some_and(|value| !matches!(value, Value::Null))
    {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    }
    if let Some(stage) = payload
        .get("stage")
        .filter(|value| !matches!(value, Value::Null))
        && stage.as_str().is_none_or(str::is_empty)
    {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    }
    let Some(parts) = payload
        .get("parts")
        .filter(|value| !matches!(value, Value::Null))
    else {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    };
    let parts = parts.as_array()?;
    if parts.is_empty() || parts.len() > 12 {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    }
    let mut part_ids = HashSet::with_capacity(parts.len());
    let mut all_text = true;
    for part in parts {
        let Some(kind) = field(part, "kind") else {
            return Some((ReviewMaterial::Unsupported, Vec::new()));
        };
        if kind != "text" {
            all_text = false;
        }
        let Some(id) = non_empty(part, "id") else {
            return if parts
                .iter()
                .all(|p| field(p, "kind").as_deref() == Some("text"))
            {
                None
            } else {
                Some((ReviewMaterial::Unsupported, Vec::new()))
            };
        };
        if !part_ids.insert(id) {
            return Some((ReviewMaterial::Unsupported, Vec::new()));
        }
    }
    if all_text && parts.iter().any(|p| non_empty(p, "body").is_none()) {
        return None;
    }
    let Some(display_parts) = parts.iter().map(display_part).collect::<Option<Vec<_>>>() else {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    };
    let Some(flags) = parse_flags(payload, parts) else {
        return Some((ReviewMaterial::Unsupported, Vec::new()));
    };
    Some((ReviewMaterial::Parts(display_parts), flags))
}

fn valid_spot(spot: &Value, part: &Value) -> bool {
    let Some(part_kind) = field(part, "kind") else {
        return false;
    };
    let Some(kind) = field(spot, "kind") else {
        return false;
    };
    match (part_kind.as_str(), kind.as_str()) {
        ("preview", "element") => {
            only_keys(spot, &["kind", "selector"])
                && non_empty(spot, "selector")
                    .is_some_and(|selector| selector.encode_utf16().count() <= 512)
        }
        ("code", "line") => {
            if !only_keys(spot, &["kind", "file", "line", "removed"]) {
                return false;
            }
            let Some(file) = non_empty(spot, "file") else {
                return false;
            };
            let Some(line) = spot.get("line").and_then(Value::as_u64).filter(|n| *n > 0) else {
                return false;
            };
            let removed = match spot.get("removed") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(removed)) => *removed,
                _ => return false,
            };
            part.get("files")
                .and_then(Value::as_array)
                .is_some_and(|files| {
                    files.iter().any(|f| {
                        field(f, "path").as_deref() == Some(file.as_str())
                            && f.get("hunks")
                                .and_then(Value::as_array)
                                .is_some_and(|hunks| {
                                    hunks.iter().any(|h| {
                                        h.get("lines").and_then(Value::as_array).is_some_and(
                                            |lines| {
                                                lines.iter().any(|l| {
                                                    l.get("n").and_then(Value::as_u64) == Some(line)
                                                        && (field(l, "op").as_deref()
                                                            == Some("del"))
                                                            == removed
                                                })
                                            },
                                        )
                                    })
                                })
                    })
                })
        }
        ("image", "region") => {
            let unit = |key| {
                spot.get(key)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
            };
            only_keys(spot, &["kind", "x", "y", "w", "h"])
                && match (unit("x"), unit("y"), unit("w"), unit("h")) {
                    (Some(x), Some(y), Some(w), Some(h)) => {
                        w > 0.0 && h > 0.0 && x + w <= 1.0 && y + h <= 1.0
                    }
                    _ => false,
                }
        }
        ("numbers", "figure") => {
            only_keys(spot, &["kind", "label"])
                && non_empty(spot, "label").is_some_and(|label| {
                    part.get("figures")
                        .and_then(Value::as_array)
                        .is_some_and(|figures| {
                            figures
                                .iter()
                                .any(|f| field(f, "label").as_deref() == Some(label.as_str()))
                        })
                })
        }
        ("text", "range") => {
            only_keys(spot, &["kind", "start", "end"])
                && non_empty(part, "body").is_some_and(|body| {
                    let len = body.encode_utf16().count() as u64;
                    match (
                        spot.get("start").and_then(Value::as_u64),
                        spot.get("end").and_then(Value::as_u64),
                    ) {
                        (Some(start), Some(end)) => start < end && end <= len,
                        _ => false,
                    }
                })
        }
        ("items", "item") => {
            only_keys(spot, &["kind", "item"])
                && non_empty(spot, "item").is_some_and(|item| {
                    part.get("items")
                        .and_then(Value::as_array)
                        .is_some_and(|items| {
                            items
                                .iter()
                                .any(|i| field(i, "id").as_deref() == Some(item.as_str()))
                        })
                })
        }
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    pub id: String,
    pub part: String,
    pub label: String,
    pub says: String,
    pub spot: Option<String>,
}

fn parse_flags(payload: &Value, parts: &[Value]) -> Option<Vec<Flag>> {
    let Some(raw) = payload.get("flags").filter(|v| !matches!(v, Value::Null)) else {
        return Some(Vec::new());
    };
    let rows = raw.as_array()?;
    if rows.len() > 26 {
        return None;
    }
    let mut seen_ids = HashSet::with_capacity(rows.len());
    let mut lines = Vec::with_capacity(rows.len());
    for flag in rows {
        if !only_keys(flag, &["id", "part", "label", "spot", "says"]) {
            return None;
        }
        let id = non_empty(flag, "id")?;
        if !seen_ids.insert(id.clone()) {
            return None;
        }
        let part_id = non_empty(flag, "part")?;
        let part = parts
            .iter()
            .find(|p| field(p, "id").as_deref() == Some(part_id.as_str()))?;
        let label = non_empty(flag, "label")?;
        let says = non_empty(flag, "says")?;
        if let Some(spot) = flag.get("spot").filter(|v| !matches!(v, Value::Null))
            && !valid_spot(spot, part)
        {
            return None;
        }
        lines.push(Flag {
            id,
            part: part_id,
            label,
            says,
            spot: flag
                .get("spot")
                .filter(|v| !matches!(v, Value::Null))
                .map(|v| canonical(v).to_string()),
        });
    }
    Some(lines)
}

fn rows<'a>(value: &'a Value, key: &str, max: usize) -> Option<&'a [Value]> {
    let rows = value.get(key)?.as_array()?;
    (!rows.is_empty() && rows.len() <= max).then_some(rows)
}

fn display_part(part: &Value) -> Option<TextPart> {
    let kind = field(part, "kind")?;
    let allowed: &[&str] = match kind.as_str() {
        "preview" => &["id", "kind", "label", "title", "url"],
        "image" => &["id", "kind", "label", "title", "url", "alt"],
        "text" => &["id", "kind", "label", "title", "body", "subject", "to"],
        "code" => &["id", "kind", "label", "title", "files"],
        "numbers" => &["id", "kind", "label", "title", "figures"],
        "items" => &["id", "kind", "label", "title", "items"],
        _ => return None,
    };
    if !only_keys(part, allowed) {
        return None;
    }
    let id = non_empty(part, "id")?;
    let label = non_empty(part, "label")?;
    let title = non_empty(part, "title")?;
    let mut lines = Vec::new();
    let mut page = None;
    match kind.as_str() {
        "preview" | "image" => {
            let url = non_empty(part, "url")?;
            let max = if kind == "image" { 2_000_000 } else { 200_000 };
            if url.encode_utf16().count() > max {
                return None;
            }
            page = Some(crate::inline_page::page(&kind, &url)?);
            if let Some(alt) = optional(part, "alt")? {
                if alt.encode_utf16().count() > 512 {
                    return None;
                }
                lines.push(alt);
            }
        }
        "text" => lines.push(non_empty(part, "body")?),
        "items" => {
            let mut item_ids = HashSet::new();
            for item in rows(part, "items", 50)? {
                if !only_keys(item, &["id", "title", "body"]) {
                    return None;
                }
                let item_id = non_empty(item, "id")?;
                if !item_ids.insert(item_id) {
                    return None;
                }
                let item_title = non_empty(item, "title")?;
                let item_body = field(item, "body")?;
                if item_body.is_empty() {
                    lines.push(item_title);
                } else {
                    lines.push(format!("{item_title}\n{item_body}"));
                }
            }
        }
        "numbers" => {
            let mut labels = HashSet::new();
            for figure in rows(part, "figures", 24)? {
                if !only_keys(figure, &["label", "value", "change", "good"]) {
                    return None;
                }
                let fig_label = non_empty(figure, "label")?;
                if !labels.insert(fig_label.clone()) {
                    return None;
                }
                let value = non_empty(figure, "value")?;
                let change = optional(figure, "change")?.filter(|s| !s.is_empty());
                let good = match figure.get("good") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(true)) => Some("(good)"),
                    Some(Value::Bool(false)) => Some("(bad)"),
                    _ => return None,
                };
                let mut line = format!("{fig_label}: {value}");
                if let Some(change) = change {
                    line.push(' ');
                    line.push_str(&change);
                }
                if let Some(good) = good {
                    line.push(' ');
                    line.push_str(good);
                }
                lines.push(line);
            }
        }
        "code" => {
            let mut paths = HashSet::new();
            for file in rows(part, "files", 50)? {
                if !only_keys(file, &["path", "hunks"]) {
                    return None;
                }
                let path = non_empty(file, "path")?;
                if !paths.insert(path.clone()) {
                    return None;
                }
                lines.push(path);
                for hunk in rows(file, "hunks", 50)? {
                    if !only_keys(hunk, &["lines"]) {
                        return None;
                    }
                    lines.push("--- hunk ---".into());
                    for line in rows(hunk, "lines", 400)? {
                        if !only_keys(line, &["op", "n", "text"]) {
                            return None;
                        }
                        let op = match field(line, "op")?.as_str() {
                            "add" => "+",
                            "del" => "-",
                            "same" => " ",
                            _ => return None,
                        };
                        let n = line.get("n")?.as_u64().filter(|n| *n > 0)?;
                        lines.push(format!("{n} {op} {}", field(line, "text")?));
                    }
                }
            }
        }
        _ => return None,
    }
    let (subject, to) = if kind == "text" {
        (optional(part, "subject")?, optional(part, "to")?)
    } else {
        (None, None)
    };
    Some(TextPart {
        interactive: kind == "preview",
        page,
        id,
        label,
        title,
        subject,
        to,
        body: lines.join("\n"),
    })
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
                let task_id = optional(payload, "taskId")?.filter(|id| !id.trim().is_empty());
                let previous_review_id = optional(payload, "previousReviewId")?;
                if previous_review_id
                    .as_deref()
                    .is_some_and(|id| id.is_empty() || id == message_id)
                {
                    return None;
                }
                let reviewer = optional(payload, "reviewer")?;
                if reviewer.as_deref().is_some_and(str::is_empty) {
                    return None;
                }
                let stage = match payload.get("stage") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                };
                let (material, flags) = review_content(payload)?;
                let (task_round, context) = if task_id.is_some() {
                    (TaskRound::Unavailable, TaskContext::Unavailable)
                } else {
                    (TaskRound::Standalone, TaskContext::None)
                };
                Content::Review(Review {
                    evidence: canonical(payload).to_string(),
                    title: non_empty(payload, "title")?,
                    stage,
                    reasoning: strings(payload.get("reasoning")?)?,
                    changed: match payload.get("changed") {
                        None | Some(Value::Null) => Vec::new(),
                        Some(value) => strings(value)?,
                    },
                    flags,
                    previous_review_id,
                    reviewer,
                    task_round,
                    context,
                    task_id,
                    material,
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

fn task_context(data: &Value, id: &str) -> Option<Vec<String>> {
    let task = data.get("task")?;
    if task.get("id")?.as_str()? != id {
        return None;
    }
    let mut lines = vec![non_empty(task, "title")?];
    let done_when = task.get("doneWhen")?.as_array()?;
    if done_when.len() > 200 {
        return None;
    }
    if !done_when.is_empty() {
        lines.push("Done when".into());
        for entry in done_when {
            let _ = field(entry, "id")?;
            let what = non_empty(entry, "what")?;
            let by = field(entry, "by")?;
            if !matches!(by.as_str(), "check" | "review") {
                return None;
            }
            let state = field(entry, "state")?;
            if !matches!(state.as_str(), "open" | "met" | "failed") {
                return None;
            }
            let how = match entry.get("how")? {
                Value::Null => None,
                Value::String(s) => (!s.trim().is_empty()).then(|| s.clone()),
                _ => return None,
            };
            let mut parts = vec![what, by, state];
            if let Some(how) = how {
                parts.push(how);
            }
            lines.push(parts.join(" · "));
        }
    }
    let reasons = task.get("reasons")?.as_array()?;
    if reasons.len() > 200 {
        return None;
    }
    if !reasons.is_empty() {
        lines.push("Decisions and assumptions".into());
        for entry in reasons {
            let _ = field(entry, "id")?;
            let what = non_empty(entry, "what")?;
            let kind = field(entry, "kind")?;
            let state = field(entry, "state")?;
            let valid_state = match kind.as_str() {
                "decision" => matches!(state.as_str(), "made" | "waiting"),
                "assumption" => matches!(state.as_str(), "held" | "open" | "broke"),
                _ => false,
            };
            if !valid_state {
                return None;
            }
            let why = match entry.get("why")? {
                Value::Null => None,
                Value::String(s) => (!s.trim().is_empty()).then(|| s.clone()),
                _ => return None,
            };
            let mut parts = vec![what, kind, state];
            if let Some(why) = why {
                parts.push(why);
            }
            lines.push(parts.join(" · "));
        }
    }
    Some(lines)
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
            let task_data = post(
                link,
                "/api/actions/open_task",
                object([("id", id.as_str().into())]),
            )
            .ok();
            review.task_round = task_data
                .as_ref()
                .and_then(|data| task_round(data, id))
                .unwrap_or(TaskRound::Unavailable);
            review.context = task_data
                .as_ref()
                .and_then(|data| task_context(data, id))
                .map(TaskContext::Loaded)
                .unwrap_or(TaskContext::Unavailable);
        }
    }
    Ok(detail)
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
