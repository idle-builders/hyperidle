#[cfg(target_os = "macos")]
mod huddle;
use crate::design::{
    content,
    controls::{Css, button},
    theme,
};
use crate::{
    State, app,
    local::{Connection, json},
};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, row, text};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

const LIMIT: usize = 40;
const RUN_MS: i64 = 5 * 60_000;
pub const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const INVALID: &str = "Unexpected workspace response.";
const ARCHIVE_UNCONFIRMED: &str = "Conversation change unconfirmed. Refresh to check.";
const POSITION_UNCONFIRMED: &str = "Position change unconfirmed. Refresh to inspect current order.";

pub(crate) fn string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field)?.as_str()
}

pub(crate) fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

fn request_label(row: &Value) -> Option<&'static str> {
    if redacted(row) || row.get("deletedAt").is_some_and(|v| !v.is_null()) {
        return None;
    }
    match string(row, "type") {
        Some("questionnaire") => Some("Open question"),
        Some("review") => Some("Open review"),
        _ => None,
    }
}

/// A message's text: formatted when it is a plain message's own words, as they are otherwise.
fn body(state: &State, row: &Value, id: &str) -> El {
    let raw = details(row);
    let t = theme();
    let ink = Color::srgb(INK);
    let key = format!("body-{id}");
    let payload = row.get("payload").filter(|p| {
        string(row, "type") == Some("plain")
            && !redacted(row)
            && matches!(string(p, "format"), None | Some("markdown"))
            && string(p, "text") == Some(raw.as_str())
    });
    let plain = |key: String| {
        text(raw.clone())
            .key(key)
            .font(t.t_lead)
            .color(ink)
            .w_full()
            .wrap()
            .select_text()
    };
    let Some(payload) = payload else {
        return plain(key);
    };
    let names: Vec<&str> = payload
        .get("refs")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|r| string(r, "kind") == Some("mention"))
        .filter_map(|r| string(r, "sourceText"))
        .filter(|n| n.starts_with('@'))
        .collect();
    let (Ok(session), Some(thread)) = (&state.status, string(row, "threadId")) else {
        return plain(key);
    };
    // The accent stands for light or dark.
    let version = (t.accent.r.to_bits(), &raw, &names, thread, session);
    rune::memo(key.clone(), version, || {
        let (session, thread, message) = (session.clone(), thread.to_owned(), id.to_owned());
        let shown = raw.clone();
        let follow = move |s: &mut State, href: &str, tx: &mut Tx| {
            if session.user.is_empty()
                || s.status.as_ref().ok() != Some(&session)
                || !s.navigation.is_home()
                || s.find.active
                || s.you.open
                || s.reader.controls.open
                || s.tasks.is_open()
                || s.conversation.open
                || s.messages.is_open()
                || !s.reader.message_row(&thread, &message).is_some_and(|r| {
                    !redacted(r) && string(r, "deletedAt").is_none() && details(r) == shown
                })
            {
                return;
            }
            if let Some(task) = task_link(href) {
                if s.open_source_work(task.into(), tx) {
                    s.navigation.work.from_message = true;
                }
            } else if href == "/people/me" {
                s.open_people(tx);
                s.edit_profile(Some(session.user.clone()), false);
            } else if web_link(href) {
                let _ = tx.open_url(href);
            }
        };
        content::prose(content::rich_text(
            &key, &raw, &names, t.t_lead, ink, follow,
        ))
        .key(key.clone())
    })
}

/// The task an in-app address names.
fn task_link(href: &str) -> Option<&str> {
    href.strip_prefix("/work/").filter(|id| {
        !id.is_empty()
            && *id != "."
            && *id != ".."
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._~-".contains(&c))
    })
}

/// A web address that may be opened: one with a sign-in part can disguise the real host.
fn web_link(href: &str) -> bool {
    let Some(rest) = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.contains('@')
}

fn redacted(row: &Value) -> bool {
    string(row, "redactedAt").is_some()
        || row
            .get("payload")
            .and_then(|p| p.get("redacted"))
            .and_then(Value::as_bool)
            == Some(true)
}

#[cfg(any(test, target_os = "macos"))]
fn element_link(row: &Value) -> Option<(&str, &str, &str, &str)> {
    if redacted(row)
        || string(row, "type")? != "plain"
        || row
            .get("deletedAt")
            .is_some_and(|v| !matches!(v, Value::Null))
    {
        return None;
    }
    let payload = row.get("payload")?;
    if !matches!(payload.get("format"), None | Some(Value::Null))
        && string(payload, "format") != Some("markdown")
    {
        return None;
    }
    let anchor = payload.get("anchor")?;
    let spot = anchor.get("spot")?;
    if string(spot, "kind")? != "element" {
        return None;
    }
    let field = |s: &str, max: usize| {
        !s.trim().is_empty() && s.encode_utf16().count() <= max && !s.chars().any(char::is_control)
    };
    Some((
        string(anchor, "review").filter(|s| field(s, 512))?,
        string(anchor, "part").filter(|s| field(s, 512))?,
        string(anchor, "label").filter(|s| field(s, 128))?,
        string(spot, "selector").filter(|s| field(s, 512))?,
    ))
}
pub fn display(row: &Value) -> &str {
    if redacted(row) {
        return "Message removed";
    }
    let Some(payload) = row.get("payload") else {
        return "Message unavailable";
    };
    let visible = match string(row, "type") {
        Some("plain") => None,
        Some("answer") => Some("option"),
        Some("questionnaire") => Some("question"),
        Some("review") => Some("title"),
        Some("verdict") => Some("note"),
        Some("huddle") => return "Huddle",
        _ => return "Unsupported message",
    };
    if let Some(field) = visible {
        let non_empty = |key| string(payload, key).filter(|value| !value.is_empty());
        return non_empty(field)
            .or_else(|| non_empty("text"))
            .or_else(|| (field == "question").then(|| non_empty("title")).flatten())
            .unwrap_or("Structured message");
    }
    match string(payload, "format") {
        Some("html") => "HTML message",
        None | Some("markdown") => string(payload, "text").unwrap_or("Message unavailable"),
        Some(_) => "Unsupported message",
    }
}

fn parse_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_iso_ms(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month: u8 = parse_digits(&bytes[5..7])?.try_into().ok()?;
    let day: u8 = parse_digits(&bytes[8..10])?.try_into().ok()?;
    let hour = parse_digits(&bytes[11..13])?;
    let minute = parse_digits(&bytes[14..16])?;
    let second = parse_digits(&bytes[17..19])?;
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let mut index = 19;
    let mut millis = 0i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let frac = &bytes[start..index];
        if frac.is_empty() {
            return None;
        }
        for i in 0..3 {
            let digit = frac.get(i).map_or(0, |b| i64::from(b - b'0'));
            millis = millis * 10 + digit;
        }
    }
    let offset_secs = match bytes.get(index)? {
        b'Z' | b'z' if index + 1 == bytes.len() => 0,
        sign @ (b'+' | b'-') if index + 6 == bytes.len() && bytes.get(index + 3) == Some(&b':') => {
            let off_h = parse_digits(&bytes[index + 1..index + 3])?;
            let off_m = parse_digits(&bytes[index + 4..index + 6])?;
            if !(0..=23).contains(&off_h) || !(0..=59).contains(&off_m) {
                return None;
            }
            let total = off_h * 3600 + off_m * 60;
            if *sign == b'+' { total } else { -total }
        }
        _ => return None,
    };
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_secs)?;
    secs.checked_mul(1_000)?.checked_add(millis)
}

fn format_duration(ms: i64) -> Option<String> {
    if ms < 0 {
        return None;
    }
    let minutes = ((ms + 30_000) / 60_000).max(1);
    if minutes < 60 {
        Some(format!("{minutes}m"))
    } else if minutes % 60 == 0 {
        Some(format!("{}h", minutes / 60))
    } else {
        Some(format!("{}h {}m", minutes / 60, minutes % 60))
    }
}

fn huddle_label(payload: &Value) -> String {
    let Some(started) = string(payload, "startedAt").filter(|s| !s.is_empty()) else {
        return "Huddle".into();
    };
    match payload.get("endedAt") {
        Some(Value::Null) => "Huddle · live".into(),
        Some(Value::String(ended)) if !ended.is_empty() => {
            match parse_iso_ms(started)
                .zip(parse_iso_ms(ended))
                .and_then(|(start, end)| format_duration(end - start))
            {
                Some(duration) => format!("Huddle · {duration}"),
                None => "Huddle · ended".into(),
            }
        }
        _ => "Huddle".into(),
    }
}

pub(crate) fn details(row: &Value) -> String {
    if redacted(row) {
        return "Message removed".into();
    }
    let Some(payload) = row.get("payload") else {
        return "Message unavailable".into();
    };
    let non_empty = |key| string(payload, key).filter(|value| !value.is_empty());
    match string(row, "type") {
        Some("plain") => {
            let message = display(row);
            let Some(change) = payload.get("change") else {
                return message.into();
            };
            if !matches!(string(payload, "format"), None | Some("markdown")) {
                return message.into();
            }
            let (Some(from), Some(to)) = (string(change, "from"), string(change, "to")) else {
                return message.into();
            };
            let status = match change.get("settled") {
                None | Some(Value::Null) => "Proposed change",
                Some(value) => match string(value, "state") {
                    Some("applied") => "Applied",
                    Some("dismissed") => "Dismissed",
                    _ => "Decision unavailable",
                },
            };
            let original = if from.is_empty() {
                "Insert new text".into()
            } else {
                format!("Original\n{from}")
            };
            let replacement = if to.is_empty() {
                "Delete this text".into()
            } else {
                format!("Replacement\n{to}")
            };
            format!("{message}\n\n{status}\n\n{original}\n\n{replacement}")
        }
        Some("huddle") => huddle_label(payload),
        Some("questionnaire") => {
            let mut text = match (non_empty("title"), non_empty("question")) {
                (Some(title), Some(question)) if title != question => {
                    format!("{title} — {question}")
                }
                (Some(title), _) => title.into(),
                (None, Some(question)) => question.into(),
                (None, None) => non_empty("text").unwrap_or("Structured message").into(),
            };
            if let Some(options) = payload.get("options").and_then(Value::as_array) {
                let items: Vec<&str> = options
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .collect();
                if !items.is_empty() {
                    text.push_str("\nOptions: ");
                    text.push_str(&items.join(", "));
                }
            }
            text
        }
        Some("review") => {
            let mut lines = vec![
                non_empty("title")
                    .or_else(|| non_empty("text"))
                    .unwrap_or("Structured message")
                    .to_owned(),
            ];
            if let Some(reasoning) = payload.get("reasoning").and_then(Value::as_array) {
                for line in reasoning
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    if !lines.iter().any(|existing| existing == line) {
                        lines.push(line.into());
                    }
                }
            }
            lines.join("\n")
        }
        Some("verdict") => {
            let note = non_empty("note")
                .or_else(|| non_empty("text").filter(|s| *s != "Structured message"));
            match (string(payload, "decision"), note) {
                (Some("approve"), Some(note)) => format!("Approved: {note}"),
                (Some("approve"), None) => "Approved".into(),
                (Some("reject"), Some(note)) => format!("Rejected: {note}"),
                (Some("reject"), None) => "Rejected".into(),
                (Some(_), _) => "Unsupported message".into(),
                (None, Some(note)) => note.into(),
                (None, None) => "Structured message".into(),
            }
        }
        Some("answer") => non_empty("option")
            .or_else(|| non_empty("text"))
            .unwrap_or("Structured message")
            .into(),
        _ => "Unsupported message".into(),
    }
}

fn author_label<'a>(row: &'a Value, current_user: Option<&str>) -> &'a str {
    if current_user.is_some_and(|me| !me.is_empty() && string(row, "senderId") == Some(me)) {
        "You"
    } else {
        string(row, "authorName")
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Unknown author")
    }
}

fn collect_review_titles(rows: &[Value]) -> HashMap<&str, &str> {
    let mut titles = HashMap::new();
    for row in rows {
        if redacted(row) || string(row, "type") != Some("review") {
            continue;
        }
        let Some(id) = string(row, "id") else {
            continue;
        };
        let Some(payload) = row.get("payload") else {
            continue;
        };
        let title = string(payload, "title")
            .filter(|s| !s.is_empty())
            .or_else(|| {
                string(payload, "text").filter(|s| !s.is_empty() && *s != "Structured message")
            });
        if let Some(title) = title {
            titles.insert(id, title);
        }
    }
    titles
}

pub(crate) fn event_text(
    row: &Value,
    current_user: Option<&str>,
    review_titles: &HashMap<&str, &str>,
) -> Option<String> {
    if redacted(row) {
        return None;
    }
    let payload = row.get("payload")?;
    let by = author_label(row, current_user);
    let non_empty = |key| string(payload, key).filter(|value| !value.is_empty());
    match string(row, "type") {
        Some("answer") => {
            if let Some(option) = non_empty("option") {
                Some(format!("{by} went with {option}"))
            } else if let Some(text) = non_empty("text") {
                if text == "Structured message"
                    && payload.get("option").is_none()
                    && payload.get("resolvesMessageId").is_none()
                {
                    Some(format!("{by} answered"))
                } else {
                    Some(format!("{by} answered: {text}"))
                }
            } else {
                Some(format!("{by} answered"))
            }
        }
        Some("verdict") => {
            let title = non_empty("resolvesMessageId")
                .and_then(|id| review_titles.get(id).copied())
                .unwrap_or("the review");
            match string(payload, "decision") {
                Some(decision @ ("approve" | "reject")) => {
                    let verb = if decision == "approve" {
                        "approved"
                    } else {
                        "rejected"
                    };
                    let mut line = format!("{by} {verb} {title}");
                    if let Some(note) = non_empty("note")
                        .or_else(|| non_empty("text").filter(|s| *s != "Structured message"))
                        .filter(|note| !note.trim().is_empty())
                    {
                        line.push_str(" — ");
                        line.push_str(note);
                    }
                    Some(line)
                }
                Some(_) => None,
                None => {
                    let note = non_empty("note")
                        .or_else(|| non_empty("text").filter(|s| *s != "Structured message"));
                    Some(match note {
                        Some(note) => format!("{by} left a verdict: {note}"),
                        None => format!("{by} left a verdict"),
                    })
                }
            }
        }
        _ => None,
    }
}

fn same_run(prev: &Value, cur: &Value) -> bool {
    if redacted(prev) || redacted(cur) {
        return false;
    }
    let Some(prev_sender) = string(prev, "senderId").filter(|s| !s.is_empty()) else {
        return false;
    };
    if string(cur, "senderId") != Some(prev_sender) {
        return false;
    }
    let (Some(prev_at), Some(cur_at)) = (
        string(prev, "createdAt").and_then(parse_iso_ms),
        string(cur, "createdAt").and_then(parse_iso_ms),
    ) else {
        return false;
    };
    (0..=RUN_MS).contains(&(cur_at - prev_at))
}

pub(crate) enum TimelineEntry<'a> {
    Message {
        row: &'a Value,
        grouped: bool,
    },
    Event {
        row: &'a Value,
        text: String,
    },
    Huddle {
        row: &'a Value,
        transcript: Vec<&'a Value>,
    },
}

pub(crate) fn build_timeline<'a>(
    rows: &'a [Value],
    current_user: Option<&str>,
) -> Vec<TimelineEntry<'a>> {
    let review_titles = collect_review_titles(rows);
    let mut entries = Vec::with_capacity(rows.len());
    let mut huddle_index = HashMap::new();
    let mut last_said: Option<&Value> = None;
    for row in rows.iter().rev() {
        if redacted(row) {
            entries.push(TimelineEntry::Message {
                row,
                grouped: false,
            });
            last_said = None;
            continue;
        }
        if string(row, "type") == Some("huddle") {
            if let Some(id) = string(row, "id") {
                huddle_index.insert(id, entries.len());
            }
            entries.push(TimelineEntry::Huddle {
                row,
                transcript: Vec::new(),
            });
            last_said = None;
            continue;
        }
        if string(row, "type") == Some("plain")
            && let Some(parent) = row
                .get("payload")
                .and_then(|p| string(p, "huddle"))
                .filter(|h| !h.is_empty())
            && let Some(&idx) = huddle_index.get(parent)
        {
            if let TimelineEntry::Huddle { transcript, .. } = &mut entries[idx] {
                transcript.push(row);
            }
            continue;
        }
        if let Some(text) = event_text(row, current_user, &review_titles) {
            entries.push(TimelineEntry::Event { row, text });
            last_said = None;
            continue;
        }
        let grouped = last_said.is_some_and(|prev| same_run(prev, row));
        entries.push(TimelineEntry::Message { row, grouped });
        last_said = Some(row);
    }
    entries
}

fn folded_parent_in_page<'a>(rows: &'a [Value], target_id: &str) -> Option<&'a str> {
    let mut huddles = HashSet::new();
    for row in rows.iter().rev() {
        if redacted(row) {
            continue;
        }
        let Some(id) = string(row, "id") else {
            continue;
        };
        if string(row, "type") == Some("huddle") {
            huddles.insert(id);
            continue;
        }
        if id == target_id && string(row, "type") == Some("plain") {
            let parent = row
                .get("payload")
                .and_then(|p| string(p, "huddle"))
                .filter(|h| !h.is_empty())?;
            return huddles.contains(parent).then_some(parent);
        }
    }
    None
}

fn app_message(row: &Value) -> bool {
    !redacted(row)
        && string(row, "deletedAt").is_none()
        && string(row, "type") == Some("plain")
        && row.get("payload").and_then(|p| string(p, "format")) == Some("html")
}

fn proposal(row: &Value) -> bool {
    string(row, "type") == Some("plain") && row.get("hasChange") == Some(&Value::Bool(true))
}

fn expandable(row: &Value) -> bool {
    !redacted(row)
        && string(row, "deletedAt").is_none()
        && (proposal(row)
            || app_message(row)
            || row.get("truncated").and_then(Value::as_bool) == Some(true))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    at: String,
    id: String,
}

impl Cursor {
    pub fn parse(row: &Value) -> Option<Self> {
        Some(Self {
            at: string(row, "createdAt")?.into(),
            id: string(row, "id")?.into(),
        })
    }

    fn json(&self) -> Value {
        object([
            ("createdAt", self.at.as_str().into()),
            ("id", self.id.as_str().into()),
        ])
    }
}

#[derive(Debug, PartialEq)]
pub struct Page {
    title: String,
    pub(crate) rows: Vec<Value>,
    older: Option<Cursor>,
    pub(crate) newer: Option<Cursor>,
    head: Option<String>,
}

impl Page {
    pub fn parse(data: Value, id: &str) -> Option<Self> {
        let thread = data.get("thread")?;
        let rows = data.get("rows")?.as_array()?;
        if string(thread, "id") != Some(id) || rows.len() > LIMIT {
            return None;
        }
        let mut ids = HashSet::new();
        for row in rows {
            if string(row, "threadId") != Some(id)
                || Cursor::parse(row).is_none()
                || !ids.insert(string(row, "id")?)
            {
                return None;
            }
        }
        Some(Self {
            title: string(thread, "computedTitle")?.into(),
            rows: rows.to_vec(),
            older: data.get("older").and_then(Cursor::parse),
            newer: data.get("newer").and_then(Cursor::parse),
            head: string(&data, "headMessageId").map(str::to_owned),
        })
    }

    pub(crate) fn retain_through(&mut self, ceiling: &Cursor) {
        self.rows.retain(|row| {
            Cursor::parse(row)
                .is_some_and(|cursor| (&cursor.at, &cursor.id) <= (&ceiling.at, &ceiling.id))
        });
        self.newer = self
            .rows
            .first()
            .and_then(Cursor::parse)
            .filter(|first| self.head.as_deref() != Some(first.id.as_str()));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Window {
    Follow,
    Match(String),
    Latest,
    Before(Cursor),
    After(Cursor),
    Refresh {
        anchor: String,
        neighbor: Option<String>,
        ceiling: Cursor,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    Recent,
    Archive(String, bool),
    Position(Vec<(String, u32)>),
    Find(String),
    Window(String, Window),
    Detail(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Anchor,
    Denied,
    TooLarge,
    Other,
}

pub(crate) fn post(
    client: &Client,
    link: &Connection,
    path: &str,
    body: Value,
) -> Result<Value, Failure> {
    post_with_header(client, link, path, body, None)
}

pub(crate) fn post_with_header(
    client: &Client,
    link: &Connection,
    path: &str,
    body: Value,
    header: Option<(&str, &str)>,
) -> Result<Value, Failure> {
    let mut request = Request::post(format!("{}{}", link.endpoint, path));
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    let request = request
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| Failure::Other)?;
    let status = response.status();
    if matches!(status, 401 | 403 | 404) {
        return Err(Failure::Other);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Other)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Other)?;
    if status == 200 && data.get("ok").and_then(Value::as_bool) == Some(true) {
        return data.get("data").cloned().ok_or(Failure::Other);
    }
    let problem = data
        .get("problems")
        .and_then(Value::as_array)
        .and_then(|p| p.first());
    Err(match problem.and_then(|p| string(p, "code")) {
        Some("anchor_missing") => Failure::Anchor,
        Some("not_found") if status == 422 => Failure::Denied,
        Some("message_too_large") => Failure::TooLarge,
        _ => Failure::Other,
    })
}

pub(crate) fn resolve_user_names(
    client: &Client,
    link: &Connection,
    raw: &[&str],
) -> HashMap<String, String> {
    let (mut ids, mut seen) = (Vec::new(), HashSet::new());
    for id in raw.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if ids.len() < 16 && seen.insert(id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return HashMap::new();
    }
    let arr = Value::Array(ids.iter().map(|&i| i.into()).collect());
    let body = object([("ids", arr), ("limit", (ids.len() as u64).into())]);
    let Ok(Value::Array(ref rows)) = post(client, link, "/api/actions/search_users", body) else {
        return HashMap::new();
    };
    let name = |r: &Value| {
        let (id, n) = (string(r, "id")?.trim(), string(r, "name")?.trim());
        (seen.contains(id) && !n.is_empty()).then(|| (id.into(), n.into()))
    };
    rows.iter().filter_map(name).collect()
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Recent(Vec<crate::ordering::Item>),
    Found(Vec<crate::find::Hit>),
    Page(Page),
    Detail(String, Option<crate::discussion::Proposal>),
    App(String),
}

impl Query {
    pub fn load(&self, client: &Client, link: &Connection) -> Result<Output, Failure> {
        match self {
            Self::Find(query) => crate::find::load(client, link, query).map(Output::Found),
            Self::Archive(id, resolved) => {
                let body = object([("id", id.as_str().into()), ("resolved", (*resolved).into())]);
                let data = crate::threads::call_action(client, link, "adjust_thread", body, true)?;
                let thread = data.get("thread").ok_or(Failure::Other)?;
                if string(thread, "id") != Some(id.as_str())
                    || !match thread.get("resolvedAt") {
                        Some(Value::Null) => !resolved,
                        Some(Value::String(at)) => *resolved && !at.is_empty(),
                        _ => false,
                    }
                {
                    return Err(Failure::Other);
                }
                Self::Recent.load(client, link)
            }
            Self::Position(changes) => {
                crate::ordering::apply_positions(client, link, changes)?;
                Self::Recent.load(client, link)
            }
            Self::Recent => {
                let data = post(
                    client,
                    link,
                    "/api/actions/search_threads",
                    object([("mine", true.into())]),
                )?;
                crate::ordering::parse(data).map(Output::Recent)
            }
            Self::Window(id, window) => {
                let mut fields = vec![
                    ("id".into(), id.as_str().into()),
                    ("limit".into(), (LIMIT as u64).into()),
                ];
                let selector = match window {
                    Window::Latest | Window::Follow => None,
                    Window::Before(cursor) => Some(("before", cursor.json())),
                    Window::After(cursor) => Some(("after", cursor.json())),
                    Window::Match(anchor) | Window::Refresh { anchor, .. } => {
                        Some(("around", anchor.as_str().into()))
                    }
                };
                fields.extend(selector.map(|(key, value)| (key.into(), value)));
                let data = post(
                    client,
                    link,
                    "/api/reads/read_thread_window",
                    Value::Object(fields),
                )?;
                let mut page = Page::parse(data, id).ok_or(Failure::Other)?;
                if let Window::Refresh { ceiling, .. } = window {
                    page.retain_through(ceiling);
                }
                if let Window::Match(anchor) = window
                    && !page
                        .rows
                        .iter()
                        .any(|row| string(row, "id") == Some(anchor) && !redacted(row))
                {
                    return Err(Failure::Anchor);
                }
                Ok(Output::Page(page))
            }
            Self::Detail(thread, id) => {
                let data = post(
                    client,
                    link,
                    "/api/reads/read_message",
                    object([
                        ("threadId", thread.as_str().into()),
                        ("messageId", id.as_str().into()),
                    ]),
                )?;
                let message = data.get("message").ok_or(Failure::Other)?;
                if string(message, "threadId") != Some(thread) || string(message, "id") != Some(id)
                {
                    return Err(Failure::Other);
                }
                if redacted(message) || string(message, "deletedAt").is_some() {
                    return Err(Failure::Denied);
                }
                if app_message(message) {
                    let html = message
                        .get("payload")
                        .and_then(|p| string(p, "text"))
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(Failure::Other)?;
                    return Ok(Output::App(html.into()));
                }
                Ok(Output::Detail(
                    details(message),
                    crate::discussion::Proposal::read(&data),
                ))
            }
        }
    }
}

pub type Reply = Sender<Result<Output, Failure>>;

#[derive(Default)]
pub struct Reader {
    pub(crate) marked_open: Option<crate::seen::Opened>,
    pub(crate) return_work: Option<crate::work::ConversationReturn>,
    #[cfg(target_os = "macos")]
    pub(crate) wake: Option<rune::Waker>,
    #[cfg(target_os = "macos")]
    huddle: huddle::Panel,
    pub(crate) document_discussion: bool,
    pub(crate) controls: crate::threads::Panel,
    pub(crate) comment: crate::discussion::CommentPanel,
    scrolled_up: bool,
    folds: HashSet<String>,
    matched: Option<String>,
    pub(crate) thread: Option<String>,
    pub(crate) recent: Vec<crate::ordering::Item>,
    pub(crate) ordering: crate::ordering::List,
    page: Option<Page>,
    detail: Option<(String, String, Option<crate::discussion::Proposal>)>,
    detail_session: Option<app::Session>,
    #[cfg(target_os = "macos")]
    app: Option<MessageApp>,
    pub(crate) pending: Option<(Query, Receiver<Result<Output, Failure>>)>,
    queued: Option<Query>,
    next: Option<Instant>,
    failures: u32,
    notice: Option<&'static str>,
}

#[cfg(target_os = "macos")]
struct MessageApp {
    session: app::Session,
    thread: String,
    id: String,
    open: Option<(String, hyperidle_viewer::Window)>,
}

#[cfg(target_os = "macos")]
impl State {
    fn can_view_app(&self, session: &app::Session, thread: &str, id: &str) -> bool {
        self.status.as_ref() == Ok(session)
            && !session.user.is_empty()
            && self.navigation.is_home()
            && !self.you.open
            && !self.conversation.open
            && !self.find.active
            && !self.reader.controls.open
            && !self.tasks.is_open()
            && !self.messages.is_open()
            && self.reader.message_row(thread, id).is_some_and(app_message)
    }

    pub(crate) fn reconcile_message_app(&mut self) -> bool {
        if let Some(app) = &self.reader.app
            && (!self.can_view_app(&app.session, &app.thread, &app.id)
                || app.open.as_ref().is_some_and(|(_, window)| window.closed()))
        {
            self.reader.app = None;
            self.reader.detail = None;
            return true;
        }
        false
    }
}

impl Reader {
    pub(crate) fn close_proposal(&mut self) {
        self.detail = None;
        if matches!(self.pending, Some((Query::Detail(..), _))) {
            self.pending = None
        }
        if matches!(self.queued, Some(Query::Detail(..))) {
            self.queued = None
        }
    }
    fn begin_detail(&mut self, session: &app::Session) {
        self.detail_session = Some(session.clone());
        self.close_proposal();
    }

    pub(crate) fn loaded_thread(&self) -> Option<&str> {
        self.page.as_ref()?;
        self.thread_id()
    }

    pub fn thread_id(&self) -> Option<&str> {
        self.thread.as_deref()
    }
    pub fn set_title(&mut self, title: String) {
        if let Some(page) = &mut self.page {
            page.title = title;
        }
    }
    #[cfg(test)]
    pub fn test_thread() -> Self {
        Self::test_thread_with(
            Page::parse(
                json(r#"{"thread":{"id":"thread","computedTitle":"Thread"},"rows":[]}"#).unwrap(),
                "thread",
            )
            .unwrap(),
        )
    }

    #[cfg(test)]
    pub fn test_thread_with(page: Page) -> Self {
        Self {
            thread: Some("thread".into()),
            page: Some(page),
            ..Self::default()
        }
    }

    fn following(&self, tx: &Tx) -> bool {
        !self.controls.open
            && self.matched.is_none()
            && !self.scrolled_up
            && self.detail.is_none()
            && tx.text_selection().is_none()
            && self.page.as_ref().is_some_and(|page| page.newer.is_none())
    }

    pub fn can_compose(&self) -> bool {
        self.page.is_some() && self.detail.is_none()
    }

    pub fn is_thread(&self, thread: &str) -> bool {
        self.thread.as_deref() == Some(thread)
    }

    pub fn message_row(&self, thread: &str, id: &str) -> Option<&Value> {
        if !self.is_thread(thread) {
            return None;
        }
        self.page
            .as_ref()?
            .rows
            .iter()
            .find(|row| string(row, "id") == Some(id))
    }

    pub fn refresh_now(&mut self) {
        self.next = None;
    }

    pub(crate) fn loading(&self) -> bool {
        self.next.is_none()
    }

    pub(crate) fn has_notice(&self) -> bool {
        self.notice.is_some()
    }
}

impl State {
    pub fn suspend_reader(&mut self) {
        self.tasks = Default::default();
        self.find.purge();
        self.reader = Reader {
            #[cfg(target_os = "macos")]
            wake: self.reader.wake.take(),
            thread: self.reader.thread.take(),
            document_discussion: self.reader.document_discussion,
            return_work: self.reader.return_work.take(),
            ..Reader::default()
        };
    }

    pub fn thread_denied(&mut self, cleared: bool) {
        self.find.ask = None;
        self.find.purge();
        self.find.clear_return();
        let attempt_removed = self
            .status
            .as_ref()
            .ok()
            .zip(self.reader.thread.as_deref())
            .is_none_or(|(session, thread)| {
                session
                    .scope(&format!("task-creation:{thread}"))
                    .clear(&self.profile)
                    .is_ok()
            });
        let cleared = cleared && attempt_removed;
        self.tasks = Default::default();
        self.messages.reset();
        self.reader = Reader {
            #[cfg(target_os = "macos")]
            wake: self.reader.wake.take(),
            return_work: self
                .reader
                .return_work
                .take()
                .filter(|ret| ret.owned_by(&self.status)),
            notice: Some(if cleared {
                "Conversation unavailable."
            } else {
                "Conversation unavailable. Could not clear its local draft."
            }),
            ..Reader::default()
        };
        self.read(Query::Recent);
    }

    pub fn refresh_after_send(&mut self, thread: &str, foreground: bool, tx: &Tx) {
        if self.reader.is_thread(thread) {
            if foreground
                && !self.reader.controls.open
                && !self.tasks.is_open()
                && tx.text_selection().is_none()
                && self.reader.can_compose()
                && self.reader.queued.is_none()
            {
                self.read(Query::Window(thread.to_owned(), Window::Latest));
            } else {
                self.reader.next = None;
            }
        }
    }

    pub(crate) fn read_order_position(&mut self, changes: Vec<(String, u32)>) {
        if !changes.is_empty() && self.reader.pending.is_none() {
            if self.reader.notice == Some(POSITION_UNCONFIRMED) {
                self.reader.notice = None;
            }
            self.read(Query::Position(changes));
        }
    }

    pub(crate) fn read_archive(&mut self, id: String, resolved: bool) {
        // A list refresh is replaceable; the archive reply brings a newer list.
        if matches!(self.reader.pending, Some((Query::Recent, _))) && self.reader.queued.is_none() {
            self.reader.pending = None;
        }
        if self.reader.pending.is_none() {
            self.read(Query::Archive(id, resolved));
        }
    }

    fn read(&mut self, query: Query) {
        #[cfg(target_os = "macos")]
        if let Query::Detail(thread, id) = &query
            && self
                .reader
                .app
                .as_ref()
                .is_some_and(|a| a.thread != *thread || a.id != *id)
        {
            self.reader.app = None;
        }
        if self.reader.pending.is_some() {
            self.reader.queued = Some(query);
            return;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        let (reply, response) = mpsc::channel();
        if commands
            .send(app::Command::Read(session.clone(), query.clone(), reply))
            .is_ok()
        {
            self.reader.pending = Some((query, response));
        }
    }

    pub fn navigate(&mut self, query: Query) {
        self.save_edit();
        self.find.ask = None;
        self.tasks = Default::default();
        let ordering = std::mem::take(&mut self.reader.ordering);
        self.reader = Reader {
            #[cfg(target_os = "macos")]
            wake: self.reader.wake.take(),
            ordering,
            ..Reader::default()
        };
        self.composer = Default::default();
        self.messages.reset();
        if let Query::Window(id, _) = &query {
            self.reader.thread = Some(id.clone());
        }
        self.read(query);
    }

    pub fn poll_reader(&mut self, tx: &mut Tx) -> bool {
        if self
            .reader
            .return_work
            .as_ref()
            .is_some_and(|ret| !ret.owned_by(&self.status))
        {
            self.reader.return_work = None;
        }
        if self
            .reader
            .detail_session
            .as_ref()
            .is_some_and(|s| self.status.as_ref().ok() != Some(s))
        {
            self.reader = Reader {
                #[cfg(target_os = "macos")]
                wake: self.reader.wake.take(),
                ..Reader::default()
            };
            tx.clear_text_selection();
            return true;
        }
        let changed = self.poll_comment_resolution(tx);
        let result =
            self.reader
                .pending
                .as_ref()
                .and_then(|(_, response)| match response.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(Failure::Other)),
                    Err(mpsc::TryRecvError::Empty) => None,
                });
        if let Some(result) = result {
            let (query, _) = self.reader.pending.take().unwrap();
            if matches!(result, Err(Failure::Denied | Failure::Anchor)) {
                tx.clear_text_selection();
            }
            #[cfg(target_os = "macos")]
            if result.is_err() || matches!(result, Ok(Output::Detail(..))) {
                self.reader.app = None;
            }
            let reader = &mut self.reader;
            reader.failures = if result.is_ok() {
                0
            } else {
                (reader.failures + 1).min(4)
            };
            let delay = Duration::from_secs((2 << reader.failures).min(30));
            reader.next = Some(Instant::now() + delay);
            tx.wake_after(delay);
            if result.is_ok()
                && matches!(
                    reader.notice,
                    Some(
                        INVALID
                            | ARCHIVE_UNCONFIRMED
                            | POSITION_UNCONFIRMED
                            | "Workspace access unavailable."
                    )
                )
            {
                reader.notice = None;
            }
            match (query, result) {
                (Query::Find(query), result) => self.find.finish(
                    query,
                    result.and_then(|output| match output {
                        Output::Found(hits) => Ok(hits),
                        _ => Err(Failure::Other),
                    }),
                    tx,
                ),
                (Query::Archive(..), Err(_)) => reader.notice = Some(ARCHIVE_UNCONFIRMED),
                (query, Ok(Output::Recent(recent))) => {
                    if let Query::Archive(id, _) = query
                        && tx
                            .focused()
                            .is_none_or(|key| key == format!("archive-{id}"))
                    {
                        tx.focus(
                            if reader.ordering.archived {
                                "order-archived"
                            } else {
                                "order-inbox"
                            },
                            true,
                        );
                    }
                    reader.recent = recent;
                }
                (Query::Window(_, mode), Ok(Output::Page(page))) => {
                    if matches!(mode, Window::Follow) && !reader.following(tx) {
                        reader.next = None;
                        if let Some(query) = reader.queued.take() {
                            self.read(query);
                        }
                        return true;
                    }
                    reader.folds.retain(|huddle_id| {
                        page.rows.iter().any(|row| {
                            string(row, "id") == Some(huddle_id.as_str())
                                && string(row, "type") == Some("huddle")
                                && !redacted(row)
                        })
                    });
                    match &mode {
                        Window::Match(id) => {
                            reader.matched = Some(id.clone());
                            if let Some(parent) = folded_parent_in_page(&page.rows, id) {
                                reader.folds.insert(parent.to_owned());
                            }
                            tx.release_stick_bottom("messages");
                            tx.scroll_center_in_instant("messages", format!("message-{id}"));
                        }
                        Window::Refresh { .. } => {
                            if reader.matched.as_ref().is_some_and(|id| {
                                !page
                                    .rows
                                    .iter()
                                    .any(|row| string(row, "id") == Some(id) && !redacted(row))
                            }) {
                                reader.matched = None;
                                reader.notice = Some("The matching message is unavailable.");
                            }
                        }
                        _ => {
                            reader.matched = None;
                            tx.scroll_to_bottom("messages");
                        }
                    }
                    let thread = reader.thread.clone().unwrap();
                    reader.page = Some(page);
                    if let Some((id, _, _)) = &reader.detail {
                        let still_visible = reader
                            .page
                            .as_ref()
                            .unwrap()
                            .rows
                            .iter()
                            .any(|row| string(row, "id") == Some(id) && expandable(row));
                        if still_visible {
                            reader.queued.get_or_insert_with(|| {
                                Query::Detail(reader.thread.clone().unwrap(), id.clone())
                            });
                        } else {
                            reader.detail = None;
                        }
                    }
                    self.open_composer(&thread);
                    self.finish_ask(&thread);
                }
                (Query::Detail(thread, id), Ok(Output::App(html))) => {
                    #[cfg(target_os = "macos")]
                    let mut status = "App message";
                    #[cfg(target_os = "macos")]
                    if let Some(app) = reader
                        .app
                        .as_mut()
                        .filter(|a| a.thread == thread && a.id == id)
                    {
                        match &app.open {
                            Some((previous, _)) if previous != &html => {
                                reader.app = None;
                                status =
                                    "This app changed. Open it again to see the latest version.";
                            }
                            None => {
                                if let Some(window) = hyperidle_viewer::Window::open(&html) {
                                    app.open = Some((html, window));
                                } else {
                                    reader.app = None;
                                    status = "Couldn’t open the app preview.";
                                }
                            }
                            _ => {}
                        }
                        reader.detail = Some((id, status.into(), None));
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        let _ = (thread, html);
                        reader.detail = Some((id, "App previews require macOS.".into(), None));
                    }
                }
                (Query::Detail(_, id), Ok(Output::Detail(body, decision))) => {
                    let opening = reader.detail.is_none();
                    reader.detail = Some((id, body, decision));
                    if opening {
                        tx.focus("close-detail", false);
                    }
                }
                (
                    Query::Window(
                        id,
                        Window::Refresh {
                            neighbor, ceiling, ..
                        },
                    ),
                    Err(Failure::Anchor),
                ) => {
                    reader.page = None;
                    reader.detail = None;
                    reader.matched = None;
                    reader.notice =
                        Some("A message was removed. Your reading position may have changed.");
                    let fallback = match neighbor {
                        Some(anchor) => Window::Refresh {
                            anchor,
                            neighbor: None,
                            ceiling,
                        },
                        None => Window::Latest,
                    };
                    reader.queued.get_or_insert(Query::Window(id, fallback));
                }
                (Query::Window(id, Window::Match(_)), Err(Failure::Anchor)) => {
                    reader.notice =
                        Some("The matching message is unavailable. Showing latest messages.");
                    reader.queued = Some(Query::Window(id, Window::Latest));
                }
                (Query::Recent, Err(Failure::Denied)) => {
                    reader.recent.clear();
                    reader.notice = Some("Workspace access unavailable.");
                }
                (Query::Detail(thread, _), Err(Failure::Denied)) => {
                    // A disappearing message says nothing about access to the thread.
                    reader.page = None;
                    reader.detail = None;
                    reader.notice = Some("Message unavailable.");
                    reader.queued = Some(Query::Window(thread, Window::Latest));
                }
                (Query::Position(..), Err(_)) => {
                    reader.notice = Some(POSITION_UNCONFIRMED);
                }
                (_, Err(Failure::Denied)) => {
                    let cleared = self
                        .status
                        .as_ref()
                        .ok()
                        .zip(self.reader.thread.as_deref())
                        .is_none_or(|(session, thread)| {
                            session.scope(thread).clear(&self.profile).is_ok()
                        });
                    self.composer = Default::default();
                    self.thread_denied(cleared);
                    return true;
                }
                (Query::Detail(_, _), Err(Failure::TooLarge)) => {
                    reader.detail = None;
                    reader.notice = Some("This message is too large to open.");
                }
                (_, _) => {
                    reader.page = None;
                    reader.detail = None;
                    reader.matched = None;
                    reader.recent.clear();
                    reader.notice = Some(INVALID);
                }
            }
            if let Some(query) = self.reader.queued.take() {
                self.read(query);
            }
            return true;
        }
        if self.navigation.is_home()
            && !self.you.open
            && !self.conversation.open
            && !self.reader.controls.open
            && tx.window_visible()
            && self.reader.pending.is_none()
            && self.reader.next.is_none_or(|next| Instant::now() >= next)
        {
            if self.find.active {
                if let Some(query) = self.find.active_query().map(str::to_owned) {
                    self.read(Query::Find(query));
                }
                return changed;
            }
            let query = match (&self.reader.thread, &self.reader.page) {
                (Some(id), _) if self.reader.following(tx) => {
                    Query::Window(id.clone(), Window::Follow)
                }
                (Some(id), page) => {
                    let mode = page
                        .as_ref()
                        .and_then(|p| {
                            let ceiling = Cursor::parse(p.rows.first()?)?;
                            let index = self
                                .reader
                                .matched
                                .as_ref()
                                .and_then(|id| {
                                    p.rows.iter().position(|row| string(row, "id") == Some(id))
                                })
                                .unwrap_or_else(|| (LIMIT / 2 - 1).min(p.rows.len() - 1));
                            let anchor = string(&p.rows[index], "id")?.into();
                            let neighbor = p
                                .rows
                                .get(index + 1)
                                .or_else(|| index.checked_sub(1).and_then(|i| p.rows.get(i)))
                                .and_then(|r| string(r, "id"))
                                .map(str::to_owned);
                            Some(Window::Refresh {
                                anchor,
                                neighbor,
                                ceiling,
                            })
                        })
                        .unwrap_or(Window::Latest);
                    Query::Window(id.clone(), mode)
                }
                _ => Query::Recent,
            };
            self.read(query);
        }
        changed
    }
}

/// Plain words on the page. Without a colour Rune draws them white.
pub fn note(words: impl Into<String>) -> El {
    text(words.into()).color(Color::srgb(INK)).wrap()
}

pub fn view(state: &State, base: El) -> El {
    if state.conversation.open {
        return crate::conversation::view(state, base);
    }
    if state.find.active {
        return crate::find::view(state, base);
    }
    let reader = &state.reader;
    let mut base = base;
    if let Some(ret) = &reader.return_work
        && ret.owned_by(&state.status)
    {
        let task = ret.task_id.clone();
        base = base.child(
            button("thread-back-task", "Back to task")
                .on_press(move |s: &mut State, tx: &mut Tx| s.return_to_task(&task, tx)),
        );
    }
    if state.find.can_go_back() {
        base = base.child(button("back-to-find", "Back to search").on_press(State::show_find));
    }
    if let Some(notice) = reader.notice {
        base = base.child(text(notice).color(Color::srgb(MUTED)).wrap());
    }
    let Some(id) = reader.thread.as_ref() else {
        let list = crate::ordering::view(state, &reader.recent);
        return crate::navigation::home(base)
            .child(button("open-you", "You").on_press(|s: &mut State| s.open_you()))
            .child(button("open-find", "Find").on_press(State::show_find))
            .child(
                button("new-conversation", "New conversation").on_press(State::open_conversation),
            )
            .child(
                text("Conversations")
                    .font(TextStyle::new(19., 650.))
                    .color(Color::srgb(INK)),
            )
            .child(
                col()
                    .key("conversation-list")
                    .grow(1.)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(list),
            );
    };

    let top =
        row().gap(8.).child(
            button("recent", "All conversations").on_press(|s: &mut State| {
                s.find = Default::default();
                s.navigate(Query::Recent);
            }),
        );
    #[cfg(target_os = "macos")]
    let top = if reader.controls.open || state.tasks.is_open() {
        top
    } else {
        huddle::controls(state, top)
    };
    base = base.child(top);
    let Some(page) = &reader.page else {
        return base.child(text("Loading conversation…").color(Color::srgb(MUTED)));
    };
    base = base.child(
        text(page.title.clone())
            .font(TextStyle::new(20., 650.))
            .color(Color::srgb(INK))
            .wrap(),
    );

    if state.reader.controls.open {
        return crate::threads::view(state, base);
    }
    if state.tasks.is_open() {
        return crate::task::view(state, base);
    }
    let task_thread = id.clone();
    let mut controls = row()
        .gap(8.)
        .child(
            button("thread-controls", "Conversation details").on_press(State::open_thread_controls),
        )
        .child(button("thread-tasks", "Tasks & documents").on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.open_tasks(task_thread.clone(), tx);
            },
        ));
    if let Some(cursor) = page.older.clone() {
        let id = id.clone();
        controls = controls.child(button("earlier", "Earlier").on_press(move |s: &mut State| {
            s.reader.notice = None;
            s.read(Query::Window(id.clone(), Window::Before(cursor.clone())));
        }));
    }
    if let Some(cursor) = page.newer.clone() {
        let id = id.clone();
        controls = controls.child(button("newer", "Newer").on_press(move |s: &mut State| {
            s.reader.notice = None;
            s.read(Query::Window(id.clone(), Window::After(cursor.clone())));
        }));
    }
    let latest = if page.newer.is_some() {
        "Jump to latest •"
    } else {
        "Jump to latest"
    };
    let thread = id.clone();
    controls = controls.child(button("latest", latest).on_press(move |s: &mut State| {
        s.reader.notice = None;
        s.read(Query::Window(thread.clone(), Window::Latest));
    }));
    let mut list = col()
        .w_full()
        .gap(12.)
        .selection_group(true)
        .caret_browsing(true)
        .padding(12.)
        .fill(Color::srgb(0xffffff));
    if page.rows.is_empty() {
        list = list.child(text("No messages yet").color(Color::srgb(MUTED)));
    }
    let current_user = state
        .status
        .as_ref()
        .ok()
        .map(|session| session.user.as_str())
        .filter(|user| !user.is_empty());
    let render_message = |message: &Value, show_author: bool| {
        let id = string(message, "id").unwrap();
        let mut item = col().key(format!("message-{id}")).w_full().gap(4.);
        if show_author {
            item = item.child(
                text(author_label(message, current_user).to_owned())
                    .font(TextStyle::new(13., 650.))
                    .color(Color::srgb(MUTED))
                    .wrap(),
            );
        }
        item = item.child(body(state, message, id));
        if reader.matched.as_deref() == Some(id) {
            item = item.fill(Color::srgb(0xffedb4));
        }
        if let Some(label) = request_label(message)
            && let Ok(session) = &state.status
            && !session.user.is_empty()
            && let Some(thread) = string(message, "threadId")
        {
            let session = session.clone();
            let address = (thread.to_owned(), id.to_owned());
            item = item.child(button(format!("open-request-{id}"), label).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    if s.navigation.is_home()
                        && !s.you.open
                        && !s.conversation.open
                        && !s.find.active
                        && !s.reader.controls.open
                        && !s.tasks.is_open()
                        && s.status.as_ref().ok() == Some(&session)
                        && s.reader
                            .message_row(&address.0, &address.1)
                            .and_then(request_label)
                            == Some(label)
                    {
                        s.open_card(address.clone(), tx);
                    }
                },
            ));
        }
        #[cfg(target_os = "macos")]
        if let Some((review, part, label, selector)) = element_link(message)
            && let Ok(session) = &state.status
            && !session.user.is_empty()
            && let Some(thread) = string(message, "threadId")
        {
            let fields = (
                review.to_owned(),
                part.to_owned(),
                label.to_owned(),
                selector.to_owned(),
            );
            let (thread, id) = (thread.to_owned(), id.to_owned());
            let user = session.user.clone();
            let workspace = session.link.workspace.clone();
            item = item.child(
                button(
                    format!("jump-pin-{id}"),
                    &format!("Show {label} in preview"),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if s.navigation.is_home()
                        && !s.you.open
                        && !s.conversation.open
                        && !s.find.active
                        && !s.reader.controls.open
                        && !s.tasks.is_open()
                        && s.status.as_ref().is_ok_and(|now| {
                            !now.user.is_empty()
                                && now.user == user
                                && now.link.workspace == workspace
                        })
                        && s.reader.message_row(&thread, &id).and_then(element_link)
                            == Some((&fields.0, &fields.1, &fields.2, &fields.3))
                    {
                        s.follow_element(
                            (thread.clone(), fields.0.clone()),
                            fields.1.clone(),
                            fields.3.clone(),
                            tx,
                        );
                    }
                }),
            );
        }
        #[cfg(target_os = "macos")]
        if app_message(message)
            && let Ok(session) = &state.status
            && !session.user.is_empty()
        {
            let (session, thread, id) = (
                session.clone(),
                string(message, "threadId").unwrap().to_owned(),
                id.to_owned(),
            );
            return item.child(button(format!("detail-{id}"), "Open app").on_press(
                move |s: &mut State| {
                    if s.can_view_app(&session, &thread, &id) {
                        s.reader.begin_detail(&session);
                        s.reader.app = Some(MessageApp {
                            session: session.clone(),
                            thread: thread.clone(),
                            id: id.clone(),
                            open: None,
                        });
                        s.read(Query::Detail(thread.clone(), id.clone()));
                    }
                },
            ));
        }
        if expandable(message)
            && !app_message(message)
            && let Ok(session) = &state.status
            && !session.user.is_empty()
        {
            let query = Query::Detail(string(message, "threadId").unwrap().into(), id.into());
            let label = if proposal(message) {
                "Read proposed change"
            } else {
                "Read full message"
            };
            let session = session.clone();
            item = item.child(button(format!("detail-{id}"), label).on_press(
                move |s: &mut State| {
                    if s.status.as_ref().ok() == Some(&session)
                        && let Query::Detail(thread, id) = &query
                        && s.reader.message_row(thread, id).is_some_and(expandable)
                    {
                        s.reader.begin_detail(&session);
                        s.read(query.clone())
                    }
                },
            ));
        }
        crate::discussion::comment(
            state,
            message,
            crate::messages::controls(state, message, item),
        )
    };
    for entry in build_timeline(&page.rows, current_user) {
        match entry {
            TimelineEntry::Message { row, grouped } => {
                list = list.child(render_message(row, !grouped));
            }
            TimelineEntry::Event { row, text: wording } => {
                let id = string(row, "id").unwrap();
                let mut item = col().key(format!("message-{id}")).w_full().gap(4.).child(
                    text(wording)
                        .key(format!("body-{id}"))
                        .select_text()
                        .w_full()
                        .wrap()
                        .color(Color::srgb(MUTED)),
                );
                if reader.matched.as_deref() == Some(id) {
                    item = item.fill(Color::srgb(0xffedb4));
                }
                if expandable(row) {
                    let query = Query::Detail(string(row, "threadId").unwrap().into(), id.into());
                    item = item.child(
                        button(format!("detail-{id}"), "Read full message")
                            .on_press(move |s: &mut State| s.read(query.clone())),
                    );
                }
                list = list.child(item);
            }
            TimelineEntry::Huddle { row, transcript } => {
                let id = string(row, "id").unwrap();
                let mut item = render_message(row, true);
                if !transcript.is_empty() {
                    let fold = id.to_owned();
                    let expanded = reader.folds.contains(id);
                    let label = if expanded {
                        "Hide transcript".to_owned()
                    } else {
                        format!("Show transcript in this window ({})", transcript.len())
                    };
                    item = item.child(button(format!("fold-{id}"), &label).on_press(
                        move |s: &mut State| {
                            if !s.reader.folds.remove(&fold) {
                                s.reader.folds.insert(fold.clone());
                            }
                        },
                    ));
                    if expanded {
                        let mut nested = col()
                            .key(format!("transcript-{id}"))
                            .w_full()
                            .gap(8.)
                            .px(12.);
                        for message in transcript {
                            nested = nested.child(render_message(message, true));
                        }
                        item = item.child(nested);
                    }
                }
                list = list.child(item);
            }
        }
    }
    let timeline = col()
        .key("messages")
        .grow(1.)
        .shrink()
        .w_full()
        .scroll(ScrollSpec::stick_bottom())
        .scroll_anchor()
        .on_scroll_offset_state(|s: &mut State, pos, tx| {
            s.reader.scrolled_up = pos.max[1] - pos.offset[1] > 1.5;
            tx.live_only();
        })
        .child(list);
    base = base.child(controls).child(timeline);
    if let Some((id, body, decision)) = &reader.detail {
        let focus = format!("detail-{id}");
        base = base
            .child(button("close-detail", "Close full message").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.reader.close_proposal();
                    #[cfg(target_os = "macos")]
                    {
                        s.reader.app = None;
                    }
                    tx.focus(focus.clone(), false);
                },
            ))
            .child(
                col()
                    .key(format!("full-{id}"))
                    .h(145.)
                    .shrink()
                    .w_full()
                    .scroll(ScrollSpec::default())
                    .child(
                        text(body.clone())
                            .select_text()
                            .wrap()
                            .color(Color::srgb(INK)),
                    ),
            );
        if let (Some(change), Some(thread), Some(session)) =
            (decision, reader.thread_id(), reader.detail_session.as_ref())
            && !session.user.is_empty()
            && state.status.as_ref().ok() == Some(session)
        {
            for (key, label, apply) in [
                ("apply-change", "Apply change", true),
                ("dismiss-change", "Dismiss change", false),
            ] {
                let (t, m, expected, owner) = (
                    thread.to_owned(),
                    id.clone(),
                    change.clone(),
                    session.clone(),
                );
                let enabled = reader.comment.idle();
                base = base.child(
                    button(key, label)
                        .off(!enabled)
                        .focusable(enabled)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if s.status.as_ref().ok() == Some(&owner)
                                && s.reader.detail_session.as_ref() == Some(&owner)
                                && s.reader.detail.as_ref().is_some_and(|(id, _, d)| {
                                    id == &m && d.as_ref() == Some(&expected)
                                })
                                && s.reader
                                    .message_row(&t, &m)
                                    .is_some_and(|r| proposal(r) && expandable(r))
                            {
                                s.request_comment(
                                    crate::discussion::Action::Decide(
                                        t.clone(),
                                        m.clone(),
                                        expected.clone(),
                                        apply,
                                    ),
                                    t.clone(),
                                    m.clone(),
                                    tx,
                                );
                            }
                        }),
                );
            }
        }
    }
    if reader.can_compose() {
        if let Some(edit) = crate::messages::view(state) {
            base.child(edit)
        } else {
            base.child(crate::composer::view(state))
        }
    } else {
        base
    }
}

#[cfg(test)]
#[test]
fn select_during_refresh() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
    let page = Page::parse(json(r#"{"thread":{"id":"t","computedTitle":"Thread"},"rows":[{"id":"m","threadId":"t","createdAt":"now","type":"plain","payload":{"text":"Read this sentence with care."}}]}"#).unwrap(),"t").unwrap();
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        profile: Default::default(),
        status: Err(""),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: None,
        updates: None,
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader {
            thread: Some("t".into()),
            page: Some(page),
            ..Default::default()
        },
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 580.),
        Env::new(false, 2.),
    );
    for _ in 0..10 {
        rt.frame(1. / 60.);
    }
    let (_, y) = rt.find("body-m").unwrap();
    rt.pointer_down(33., y);
    rt.pointer_up(33., y);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Default::default()
        },
    });
    rt.frame(1. / 60.);
    let before = rt.selected_text().expect("keyboard selection");
    assert!(!before.is_empty());
    rt.state.reader.page.as_mut().unwrap().head = Some("new".into());
    rt.frame(1. / 60.);
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    rt.frame(0.);
    assert_eq!(rt.take_copy_request().as_deref(), Some(before.as_str()));
}

#[cfg(test)]
#[test]
fn a_missing_detail_does_not_delete_the_conversation_draft() {
    use crate::{
        app::Session,
        draft::{Record, new_key},
        local::Connection,
    };
    let profile = std::env::temp_dir().join(new_key().unwrap());
    std::fs::create_dir(&profile).unwrap();
    let session = Session {
        link: Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(1),
            key: "k".into(),
        },
        user: "u".into(),
    };
    let scope = session.scope("thread");
    let record = Record {
        text: "Independent draft".into(),
        key: None,
    };
    scope.save(&profile, &record).unwrap();
    let (commands, _) = mpsc::channel();
    let mut state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        profile: profile.clone(),
        status: Ok(session),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: Some(commands),
        updates: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader::test_thread(),
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
    };
    state.open_composer("thread");
    let (reply, rx) = mpsc::channel();
    state.reader.pending = Some((Query::Detail("thread".into(), "m".into()), rx));
    reply.send(Err(Failure::Denied)).unwrap();
    let mut rt = rune::Runtime::new(state, crate::view, (720., 580.), rune::Env::new(false, 2.));
    rt.update(|s, tx| {
        s.poll_reader(tx);
    });
    assert!(rt.state.reader.page.is_none());
    let remaining = scope.load(&profile).unwrap();
    std::fs::remove_dir_all(profile).unwrap();
    assert_eq!(remaining, Some(record));
}

#[cfg(test)]
#[test]
fn anchored_answer_scrolls_into_the_headless_viewport() {
    let rows = (0..40)
        .map(|index| {
            format!(
                r#"{{"id":"m{index}","threadId":"t","createdAt":"now","type":"answer","payload":{{"text":"Day {index}"}}}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let page = Page::parse(
        json(&format!(
            r#"{{"thread":{{"id":"t","computedTitle":"Trial"}},"rows":[{rows}]}}"#
        ))
        .unwrap(),
        "t",
    )
    .unwrap();
    let (reply, response) = mpsc::channel();
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        profile: Default::default(),
        status: Err(""),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: None,
        updates: None,
        tasks: Default::default(),
        you: Default::default(),
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader {
            thread: Some("t".into()),
            pending: Some((
                Query::Window("t".into(), Window::Match("m17".into())),
                response,
            )),
            ..Default::default()
        },
    };
    reply.send(Ok(Output::Page(page))).unwrap();
    let height = 580.;
    let mut rt = rune::Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., height),
        rune::Env::new(false, 2.),
    );
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    let elements = rt.elements();
    let rect = |key| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let (vp, card) = (rect("messages"), rect("message-m17"));
    assert!(
        card[1] >= vp[1] && card[1] + card[3] <= vp[1] + vp[3],
        "{card:?} outside {vp:?}"
    );
    assert_eq!(rt.state.reader.matched.as_deref(), Some("m17"));
}

#[cfg(test)]
#[test]
fn transcript_fold_toggles_grouped_messages_and_renders_events_in_headless_rune() {
    use crate::{app::Session, local::Connection};
    use rune::{Env, Runtime};

    // Page.rows are newest-first, matching read_thread_window.
    let rows = [
        r#"{"id":"v3","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:14:00.000Z","type":"verdict","payload":{"decision":"reject","resolvesMessageId":"r1","text":"Needs billing day"}}"#,
        r#"{"id":"v2","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:13:00.000Z","type":"verdict","payload":{"decision":"approve","resolvesMessageId":"r-red"}}"#,
        r#"{"id":"v1","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:12:00.000Z","type":"verdict","payload":{"decision":"approve","resolvesMessageId":"r1"}}"#,
        r#"{"id":"r-red","threadId":"t","senderId":"builder","authorName":"Builder","createdAt":"2026-10-20T10:11:00.000Z","type":"review","payload":{"redacted":true,"title":"Secret title"}}"#,
        r#"{"id":"r1","threadId":"t","senderId":"builder","authorName":"Builder","createdAt":"2026-10-20T10:10:00.000Z","type":"review","payload":{"text":"Trial-end explainer"}}"#,
        r#"{"id":"a1","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:09:00.000Z","type":"answer","payload":{"resolvesMessageId":"q1","option":"Day 7","huddle":"h1"}}"#,
        r#"{"id":"p-red","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:08:00.000Z","type":"plain","redactedAt":"2026-10-20T10:09:00.000Z","payload":{"text":"Hidden","huddle":"h1"}}"#,
        r#"{"id":"p2","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:07:00.000Z","type":"plain","payload":{"text":"Second huddle line","huddle":"h1"}}"#,
        r#"{"id":"outside","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:06:00.000Z","type":"plain","payload":{"text":"Outside the huddle"}}"#,
        r#"{"id":"p1","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:05:00.000Z","type":"plain","payload":{"text":"First huddle line","huddle":"h1"}}"#,
        r#"{"id":"h1","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:00:00.000Z","type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T10:12:00.000Z","people":[]}}"#,
        r#"{"id":"h-red","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T09:55:00.000Z","type":"huddle","payload":{"redacted":true,"startedAt":"2026-10-20T09:55:00.000Z","endedAt":null,"people":[]}}"#,
        r#"{"id":"h-preview","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T09:50:00.000Z","type":"huddle","payload":{"text":"Structured message"}}"#,
    ]
    .join(",");
    let page = Page::parse(
        json(&format!(
            r#"{{"thread":{{"id":"t","computedTitle":"Timeline"}},"rows":[{rows}]}}"#
        ))
        .unwrap(),
        "t",
    )
    .unwrap();
    let session = Session {
        link: Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(1),
            key: "k".into(),
        },
        user: "me".into(),
    };
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        messages: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        profile: Default::default(),
        status: Ok(session),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: None,
        updates: None,
        composer: Default::default(),
        delivery: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader {
            thread: Some("t".into()),
            page: Some(page),
            ..Default::default()
        },
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    for _ in 0..10 {
        rt.frame(1. / 60.);
    }
    let text_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
            .and_then(|el| el.text)
    };
    let label_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
            .and_then(|el| el.label)
    };
    let rect_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
            .map(|el| el.rect)
    };

    // Initial state: h1 is folded; h-preview and h-red have no fold buttons; events use timeline wording.
    assert_eq!(text_of(&rt, "body-h-preview").as_deref(), Some("Huddle"));
    assert!(rect_of(&rt, "fold-h-preview").is_none());
    assert_eq!(
        text_of(&rt, "body-h-red").as_deref(),
        Some("Message removed")
    );
    assert!(rect_of(&rt, "fold-h-red").is_none());
    assert_eq!(text_of(&rt, "body-h1").as_deref(), Some("Huddle · 12m"));
    assert_eq!(
        label_of(&rt, "fold-h1").as_deref(),
        Some("Show transcript in this window (2)")
    );
    assert!(rect_of(&rt, "message-p1").is_none());
    assert!(rect_of(&rt, "message-p2").is_none());
    assert!(rect_of(&rt, "message-outside").is_some());
    assert_eq!(
        text_of(&rt, "body-p-red").as_deref(),
        Some("Message removed")
    );
    assert_eq!(
        text_of(&rt, "body-a1").as_deref(),
        Some("You went with Day 7")
    );
    assert_eq!(
        text_of(&rt, "body-v1").as_deref(),
        Some("Maya approved Trial-end explainer")
    );
    assert_eq!(
        text_of(&rt, "body-v2").as_deref(),
        Some("You approved the review")
    );
    assert_eq!(
        text_of(&rt, "body-v3").as_deref(),
        Some("Maya rejected Trial-end explainer — Needs billing day")
    );

    // Click fold-h1 to expand transcript.
    let (x, y) = rt.find("fold-h1").expect("fold button laid out");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    assert_eq!(label_of(&rt, "fold-h1").as_deref(), Some("Hide transcript"));
    assert_eq!(
        text_of(&rt, "body-p1-0").as_deref(),
        Some("First huddle line")
    );
    assert_eq!(
        text_of(&rt, "body-p2-0").as_deref(),
        Some("Second huddle line")
    );
    let p1_rect = rect_of(&rt, "message-p1").unwrap();
    let p2_rect = rect_of(&rt, "message-p2").unwrap();
    let outside_rect = rect_of(&rt, "message-outside").unwrap();
    assert!(
        p1_rect[1] + p1_rect[3] <= p2_rect[1] && p2_rect[1] + p2_rect[3] <= outside_rect[1],
        "transcript must stay grouped inside huddle before outside message: p1={p1_rect:?} p2={p2_rect:?} outside={outside_rect:?}"
    );

    // Click fold-h1 again to collapse transcript.
    let (x, y) = rt.find("fold-h1").expect("fold button still laid out");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    assert_eq!(
        label_of(&rt, "fold-h1").as_deref(),
        Some("Show transcript in this window (2)")
    );
    assert!(rect_of(&rt, "message-p1").is_none());
    assert!(rect_of(&rt, "message-p2").is_none());
    assert!(rect_of(&rt, "message-outside").is_some());
}

#[cfg(test)]
#[test]
fn matched_transcript_message_auto_expands_and_refresh_prunes_folds() {
    let page = Page::parse(
        json(
            r#"{"thread":{"id":"t","computedTitle":"Timeline"},"rows":[
                {"id":"p1","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:01:00.000Z","type":"plain","payload":{"text":"Found inside huddle","huddle":"h1"}},
                {"id":"h1","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:00:00.000Z","type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[]}}
            ]}"#,
        )
        .unwrap(),
        "t",
    )
    .unwrap();
    let (reply, response) = mpsc::channel();
    let mut folds = HashSet::new();
    folds.insert("stale-huddle".to_owned());
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        messages: Default::default(),
        profile: Default::default(),
        status: Err(""),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: None,
        updates: None,
        tasks: Default::default(),
        you: Default::default(),
        composer: Default::default(),
        delivery: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader {
            thread: Some("t".into()),
            folds,
            pending: Some((
                Query::Window("t".into(), Window::Match("p1".into())),
                response,
            )),
            ..Default::default()
        },
    };
    reply.send(Ok(Output::Page(page))).unwrap();
    let mut rt = rune::Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 580.),
        rune::Env::new(false, 2.),
    );
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    for _ in 0..10 {
        rt.frame(1. / 60.);
    }
    assert!(!rt.state.reader.folds.contains("stale-huddle"));
    assert!(rt.state.reader.folds.contains("h1"));
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("message-p1") && !el.exiting)
    );

    // Refresh where h1 is redacted prunes h1 from folds and keeps p1 visible outside any fold.
    let ceiling = Cursor::parse(&rt.state.reader.page.as_ref().unwrap().rows[0]).unwrap();
    let refreshed = Page::parse(
        json(
            r#"{"thread":{"id":"t","computedTitle":"Timeline"},"rows":[
                {"id":"p1","threadId":"t","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:01:00.000Z","type":"plain","payload":{"text":"Found inside huddle","huddle":"h1"}},
                {"id":"h1","threadId":"t","senderId":"me","authorName":"Ada","createdAt":"2026-10-20T10:00:00.000Z","type":"huddle","payload":{"redacted":true}}
            ]}"#,
        )
        .unwrap(),
        "t",
    )
    .unwrap();
    let (reply, response) = mpsc::channel();
    rt.state.reader.pending = Some((
        Query::Window(
            "t".into(),
            Window::Refresh {
                anchor: "p1".into(),
                neighbor: None,
                ceiling,
            },
        ),
        response,
    ));
    reply.send(Ok(Output::Page(refreshed))).unwrap();
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    for _ in 0..4 {
        rt.frame(1. / 60.);
    }
    assert!(rt.state.reader.folds.is_empty());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("message-p1") && !el.exiting)
    );
    assert!(
        !rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("fold-h1") && !el.exiting)
    );
}

#[test]
fn element_link_requires_visible_review_comment() {
    let row = r##"{"type":"plain","payload":{"anchor":{"review":"r","part":"p","label":"Save","spot":{"kind":"element","selector":"#save"}}}}"##;
    assert_eq!(
        element_link(&json(row).unwrap()),
        Some(("r", "p", "Save", "#save"))
    );
    let md = row.replace(r#""anchor""#, r#""format":"markdown","anchor""#);
    assert_eq!(
        element_link(&json(&md).unwrap()),
        Some(("r", "p", "Save", "#save"))
    );
    for wrong in [
        row.replace("\"anchor\"", "\"redacted\":true,\"anchor\""),
        row.replace("\"anchor\"", "\"format\":\"html\",\"anchor\""),
        row.replace(
            "\"type\"",
            "\"deletedAt\":\"2026-01-01T00:00:00Z\",\"type\"",
        ),
        row.replace("plain", "review"),
        row.replace("#save", &"😀".repeat(257)),
        row.replace("element", "line"),
    ] {
        assert!(
            element_link(&json(&wrong).unwrap()).is_none(),
            "expected reject for {wrong}"
        )
    }
}

#[cfg(target_os = "macos")]
#[test]
fn jump_pin_requires_visible_thread_and_blocks_stale_callbacks() {
    use crate::app::{Command, Session};
    use crate::local::{Connection, Endpoint};
    use rune::{Env, Runtime};

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let session = |ws: &str, user: &str| Session {
        link: Connection {
            workspace: ws.into(),
            boot: "boot".into(),
            endpoint: Endpoint::Local(1),
            key: "k".into(),
        },
        user: user.into(),
    };
    let page = Page::parse(
        json(r##"{"thread":{"id":"t","computedTitle":"Thread"},"rows":[{"id":"m1","threadId":"t","createdAt":"now","type":"plain","payload":{"text":"Fix it","anchor":{"id":"a1","review":"r1","part":"p2","label":"Save","spot":{"kind":"element","selector":"#save"}}}}]}"##).unwrap(),
        "t",
    )
    .unwrap();
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        profile: Default::default(),
        status: Ok(session("ws", "")),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: Some(cmd_tx),
        reader: Reader {
            thread: Some("t".into()),
            page: Some(page),
            ..Reader::default()
        },
        find: Default::default(),
        conversation: Default::default(),
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
        updates: None,
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 600.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    // Unbound session must not render jump-pin button.
    assert!(rt.find("jump-pin-m1").is_none());

    // Bound session renders button in visible thread.
    rt.update(|s, _| s.status = Ok(session("ws", "person")));
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");

    // Stale click after navigating away from Home must be ignored.
    rt.state.navigation.destination = crate::navigation::Destination::Work;
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(!rt.state.you.open);
    assert!(cmd_rx.try_recv().is_err());

    // Restore visible thread and re-render button; stale click while Find is active must be ignored.
    rt.update(|s, _| s.navigation.destination = crate::navigation::Destination::Home);
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");
    rt.state.find.active = true;
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(!rt.state.you.open);
    assert!(cmd_rx.try_recv().is_err());

    // Restore visible thread; real click opens the exact review card ("t", "r1").
    rt.update(|s, _| s.find.active = false);
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(rt.state.you.open);
    let Command::You(_, crate::you::Request::Card(addr, crate::you::Action::Open), _) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected card open");
    };
    assert_eq!(addr, ("t".into(), "r1".into()));
}

#[test]
fn app_cards_need_a_visible_html_message() {
    let app = json(
        r#"{"type":"plain","payload":{"text":"HTML message","format":"html"},"truncated":false}"#,
    )
    .unwrap();
    assert!(expandable(&app));
    for data in [
        r#"{"type":"plain","payload":{"text":"HTML message"}}"#,
        r#"{"type":"plain","redactedAt":"now","payload":{"format":"html"}}"#,
        r#"{"type":"plain","deletedAt":"now","payload":{"format":"html"}}"#,
        r#"{"type":"review","payload":{"format":"html"}}"#,
    ] {
        assert!(!expandable(&json(data).unwrap()));
    }
}

#[cfg(test)]
fn detail_fixture(
    row: &str,
) -> (
    rune::Runtime<State>,
    Receiver<app::Command>,
    impl Fn(&str, &str) -> app::Session,
) {
    use crate::app::Session;
    use crate::local::{Connection, Endpoint};
    use rune::{Env, Runtime};

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let session = |ws: &str, user: &str| Session {
        link: Connection {
            workspace: ws.into(),
            boot: "boot".into(),
            endpoint: Endpoint::Local(1),
            key: "k".into(),
        },
        user: user.into(),
    };
    let page = Page::parse(
        json(&format!(
            r#"{{"thread":{{"id":"t","computedTitle":"Thread"}},"rows":[{row}]}}"#
        ))
        .unwrap(),
        "t",
    )
    .unwrap();
    let state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        profile: Default::default(),
        status: Ok(session("ws", "")),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: Some(cmd_tx),
        reader: Reader {
            thread: Some("t".into()),
            page: Some(page),
            ..Reader::default()
        },
        find: Default::default(),
        conversation: Default::default(),
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
        updates: None,
    };
    let mut rt = Runtime::new(
        state,
        |s, env| {
            if s.navigation.is_home() {
                view(s, col().w_full().h_full())
            } else {
                crate::view(s, env)
            }
        },
        (720., 600.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    (rt, cmd_rx, session)
}

#[test]
fn proposal_click_requires_fresh_visible_read() {
    use crate::app::Command;
    let (mut rt, cmd_rx, session) = detail_fixture(
        r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","hasChange":true,"payload":{"text":"Shorter"}}"#,
    );
    assert!(rt.find("detail-m1").is_none());
    rt.update(|s, _| s.status = Ok(session("ws", "person")));
    rt.frame(1. / 60.);
    let click = |rt: &mut rune::Runtime<State>| {
        let (x, y) = rt.find("detail-m1").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        let Command::Read(_, Query::Detail(t, id), reply) = cmd_rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!((t, id), ("t".into(), "m1".into()));
        reply
    };
    let stale = click(&mut rt);
    let current = click(&mut rt);
    assert!(stale.send(Ok(Output::Detail("old".into(), None))).is_err());
    current
        .send(Ok(Output::Detail("new".into(), None)))
        .unwrap();
    rt.update(|s, tx| {
        s.poll_reader(tx);
    });
    rt.frame(1. / 60.);
    assert_eq!(rt.state.reader.detail.as_ref().unwrap().1, "new");
    let delayed = click(&mut rt);
    delayed
        .send(Ok(Output::Detail("secret".into(), None)))
        .unwrap();
    rt.update(|s, tx| {
        #[cfg(target_os = "macos")]
        {
            s.reader.wake = Some(std::sync::Arc::new(|| {}));
        }
        s.status = Ok(session("other", "person"));
        s.poll_reader(tx);
        #[cfg(target_os = "macos")]
        assert!(s.reader.wake.is_some());
    });
    assert!(rt.state.reader.detail.is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn app_click_reads_fresh_and_cannot_cross_sessions() {
    use crate::app::Command;
    let (mut rt, cmd_rx, session) = detail_fixture(
        r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","payload":{"text":"HTML message","format":"html"}}"#,
    );
    assert!(rt.find("detail-m1").is_none());
    rt.update(|s, _| s.status = Ok(session("ws", "person")));
    rt.frame(1. / 60.);
    // An older detail read must not satisfy the new click or discard it.
    let (previous, response) = mpsc::channel();
    rt.update(|s, _| {
        s.reader.pending = Some((Query::Detail("t".into(), "m1".into()), response));
    });
    let (x, y) = rt.find("detail-m1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1. / 60.);
    assert!(previous.send(Ok(Output::App("stale".into()))).is_err());
    let Command::Read(_, Query::Detail(thread, id), reply) = cmd_rx.try_recv().unwrap() else {
        panic!("expected fresh read")
    };
    assert_eq!((thread, id), ("t".into(), "m1".into()));
    assert!(rt.state.reader.app.is_some());
    rt.update(|s, _| {
        s.reader.detail = Some(("m1".into(), "App message".into(), None));
        s.status = Ok(session("other", "person"));
        s.reconcile_message_app();
        assert!(s.reader.can_compose());
    });
    assert!(rt.state.reader.app.is_none());
    reply
        .send(Ok(Output::App("<script>secret()</script>".into())))
        .unwrap();
    rt.update(|s, tx| {
        s.poll_reader(tx);
    });
    assert!(rt.state.reader.detail.is_none());
}

#[test]
fn proposal_reads_preserve_text_and_decisions() {
    let card = json(r#"{"type":"plain","hasChange":true,"payload":{"text":"Shorter"}} "#).unwrap();
    assert!(expandable(&card));
    let full=json(r#"{"type":"plain","payload":{"text":"Shorter","change":{"from":"Old 😀\ntext","to":"New"}}}"#).unwrap();
    assert_eq!(
        details(&full),
        "Shorter\n\nProposed change\n\nOriginal\nOld 😀\ntext\n\nReplacement\nNew"
    );
    for (state, label) in [("applied", "Applied"), ("dismissed", "Dismissed")] {
        let row=json(&format!(r#"{{"type":"plain","payload":{{"text":"Remove","change":{{"from":"Old","to":"","settled":{{"state":"{state}","by":"a","at":"now"}}}}}}}}"#)).unwrap();
        assert_eq!(
            details(&row),
            format!("Remove\n\n{label}\n\nOriginal\nOld\n\nDelete this text")
        );
    }
    let hidden=json(r#"{"type":"plain","hasChange":true,"redactedAt":"now","payload":{"text":"hidden","change":{"from":"x","to":"y"}}}"#).unwrap();
    assert!(!expandable(&hidden));
    assert_eq!(details(&hidden), "Message removed");
}

#[test]
fn timeline_question_opens_exact_card_only_for_current_session() {
    for kind in ["questionnaire", "review"] {
        let row = format!(
            r#"{{"id":"m1","threadId":"t","createdAt":"now","type":"{kind}","payload":{{"text":"Ready?"}}}}"#
        );
        let (mut rt, rx, session) = detail_fixture(&row);
        assert!(rt.find("open-request-m1").is_none());
        rt.update(|s, _| s.status = Ok(session("ws", "me")));
        rt.frame(1.);
        let (x, y) = rt.find("open-request-m1").unwrap();
        rt.pointer_down(x, y);
        rt.state.status = Ok(session("other", "me"));
        rt.pointer_up(x, y);
        rt.frame(1.);
        assert!(rx.try_recv().is_err());
        rt.update(|s, _| s.status = Ok(session("ws", "me")));
        rt.frame(1.);
        let (x, y) = rt.find("open-request-m1").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.);
        let app::Command::You(_, crate::you::Request::Card(address, crate::you::Action::Open), _) =
            rx.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(address, ("t".into(), "m1".into()));
        for hidden in [
            row.replace(r#""text":"Ready?""#, r#""redacted":true"#),
            row.replace(r#""createdAt""#, r#""deletedAt":"now","createdAt""#),
        ] {
            let (mut rt, _, session) = detail_fixture(&hidden);
            rt.update(|s, _| s.status = Ok(session("ws", "me")));
            rt.frame(1.);
            assert!(rt.find("open-request-m1").is_none());

            // The row was hidden after the button was drawn.
            let (mut rt, rx, session) = detail_fixture(&row);
            rt.update(|s, _| s.status = Ok(session("ws", "me")));
            rt.frame(1.);
            let (x, y) = rt.find("open-request-m1").unwrap();
            rt.pointer_down(x, y);
            rt.state.reader.page.as_mut().unwrap().rows = vec![json(&hidden).unwrap()];
            rt.pointer_up(x, y);
            rt.frame(1.);
            assert!(rx.try_recv().is_err());
            assert!(!rt.state.you.open);
        }
        let stale: [(&str, fn(&mut State)); 9] = [
            ("row gone", |s| s.reader.page.as_mut().unwrap().rows.clear()),
            ("other thread", |s| s.reader.thread = Some("t2".into())),
            ("other user", |s| {
                s.status.as_mut().unwrap().user = "you".into()
            }),
            ("signed out", |s| s.status = Err("Reconnecting…")),
            ("other screen", |s| {
                s.navigation.destination = crate::navigation::Destination::Work
            }),
            ("requests", |s| s.you.open = true),
            ("new conversation", |s| s.conversation.open = true),
            ("find", |s| s.find.active = true),
            ("details", |s| s.reader.controls.open = true),
        ];
        for (name, change) in stale {
            let (mut rt, rx, session) = detail_fixture(&row);
            rt.update(|s, _| s.status = Ok(session("ws", "me")));
            rt.frame(1.);
            let (x, y) = rt.find("open-request-m1").unwrap();
            rt.pointer_down(x, y);
            change(&mut rt.state);
            rt.pointer_up(x, y);
            rt.frame(1.);
            assert!(rx.try_recv().is_err(), "{name}");
        }
    }
}

#[test]
fn proposal_actions_require_current_full_read() {
    let (mut rt, rx, session) = detail_fixture(
        r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","hasChange":true,"payload":{"text":"Shorter"}}"#,
    );
    rt.update(|s, _| {
        s.status = Ok(session("ws", "me"));
        s.reader.document_discussion = true;
    });
    rt.frame(0.02);
    assert!(rt.find("apply-change").is_none());
    let (x, y) = rt.find("detail-m1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let app::Command::Read(_, Query::Detail(..), send) = rx.try_recv().unwrap() else {
        panic!()
    };
    send.send(Ok(Output::Detail("Proposed change".into(),crate::discussion::Proposal::read(&json(r#"{"documentId":"d","message":{"type":"plain","payload":{"change":{"from":"old","to":"new"},"anchor":{"part":"d","label":"old","spot":{"kind":"range","start":3,"end":6}}}}}"#).unwrap())))).unwrap();
    rt.update(|s, tx| {
        s.poll_reader(tx);
    });
    rt.frame(0.02);
    assert!(rt.find("apply-change").is_some());
    assert!(rt.find("dismiss-change").is_some());
}

/// Serves one reply per request and returns each request's action and input.
#[cfg(test)]
fn answer_decision(
    replies: Vec<(&'static str, &'static str)>,
) -> (u16, std::thread::JoinHandle<Vec<(String, String)>>) {
    use crate::knowledge::tests::{read_http_request, write_http};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = std::thread::spawn(move || {
        replies
            .into_iter()
            .map(|(status, body)| {
                let mut stream = listener.accept().unwrap().0;
                let request = read_http_request(&mut stream);
                write_http(&mut stream, status, body);
                let (head, input) = request.split_once("\r\n\r\n").unwrap();
                let action = head.split([' ', '/']).nth(4).unwrap();
                (action.into(), input.into())
            })
            .collect()
    });
    (port, served)
}

#[test]
fn proposal_click_decides_once_and_late_sessions_see_nothing() {
    use rune_http::{Client, ClientConfig, ProxyConfig};
    const DOC: &str = r#"{"ok":true,"data":{"document":{"id":"d","title":"Doc","body":"😀 old","format":"markdown","version":7,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}}"#;
    const DONE: &str = r#"{"ok":true,"data":{"thread":{"id":"t","deletedAt":null}}}"#;
    const REFUSED: &str = r#"{"ok":false,"problems":[{"code":"stale","message":"old"}]}"#;
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let click = |rt: &mut rune::Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    };
    const OPEN: (&str, &str) = ("open_document", r#"{"id":"d"}"#);
    const EDIT: (&str, &str) = ("edit_document", r#"{"id":"d","version":7,"body":"😀 new"}"#);
    const APPLIED: (&str, &str) = (
        "adjust_thread",
        r#"{"id":"t","message":{"id":"m1","change":"applied"}}"#,
    );
    const DISMISSED: (&str, &str) = (
        "adjust_thread",
        r#"{"id":"t","message":{"id":"m1","change":"dismissed"}}"#,
    );
    for (key, asked, replies, notice) in [
        (
            "apply-change",
            vec![OPEN, EDIT, APPLIED],
            vec![("200 OK", DOC), ("200 OK", DONE), ("200 OK", DONE)],
            "Change applied.",
        ),
        (
            "dismiss-change",
            vec![DISMISSED],
            vec![("200 OK", DONE)],
            "Change dismissed.",
        ),
        (
            "apply-change",
            vec![OPEN, EDIT],
            vec![("200 OK", DOC), ("422 Refused", REFUSED)],
            "Someone else saved this document while you were writing. Your text is still here: copy it, then reload to see theirs.",
        ),
    ] {
        for late in [false, true] {
            let (mut rt, rx, session) = detail_fixture(
                r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","hasChange":true,"payload":{"text":"Shorter"}}"#,
            );
            rt.update(|s, _| s.status = Ok(session("ws", "me")));
            rt.frame(0.02);
            click(&mut rt, "detail-m1");
            rt.frame(0.02);
            let app::Command::Read(_, Query::Detail(..), send) = rx.try_recv().unwrap() else {
                panic!()
            };
            let change = crate::discussion::Proposal::read(&json(r#"{"documentId":"d","message":{"type":"plain","payload":{"change":{"from":"old","to":"new"},"anchor":{"part":"d","label":"old","spot":{"kind":"range","start":3,"end":6}}}}}"#).unwrap());
            send.send(Ok(Output::Detail("Proposed change".into(), change)))
                .unwrap();
            rt.update(|s, tx| {
                s.poll_reader(tx);
            });
            rt.frame(0.02);
            // The second click lands before the next frame, on the same painted button.
            click(&mut rt, key);
            click(&mut rt, key);
            rt.frame(0.02);
            assert!(rt.find(key).is_none());
            let app::Command::Screen(_, job) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert!(rx.try_recv().is_err());
            let (port, served) = answer_decision(replies.clone());
            let mut link = session("ws", "me");
            link.link.endpoint = crate::local::Endpoint::Local(port);
            job(&client, &link, &|| true);
            let served = served.join().unwrap();
            assert_eq!(served.len(), asked.len());
            for ((action, input), (want, body)) in served.iter().zip(&asked) {
                assert_eq!((action.as_str(), json(input)), (*want, json(body)));
            }
            rt.update(|s, tx| {
                if late {
                    s.status = Ok(session("other", "me"));
                }
                s.poll_reader(tx);
            });
            rt.frame(0.02);
            let shown = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("resolve-notice-m1"));
            if late {
                assert!(shown.is_none() && rt.state.reader.page.is_none());
            } else {
                assert_eq!(rt.state.reader.comment.notice("m1"), Some(notice));
                assert!(shown.is_some());
                let focused = rt.elements().into_iter().find(|e| e.focused);
                assert_eq!(focused.and_then(|e| e.key).as_deref(), Some("detail-m1"));
                assert!(
                    rx.try_iter()
                        .all(|command| !matches!(command, app::Command::Screen(..)))
                );
            }
        }
    }

    // A button painted for one session does nothing once the session changes.
    let (mut rt, rx, session) = detail_fixture(
        r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","hasChange":true,"payload":{"text":"Shorter"}}"#,
    );
    rt.update(|s, _| {
        let me = session("ws", "me");
        s.status = Ok(me.clone());
        s.reader.begin_detail(&me);
        let change = crate::discussion::Proposal::read(&json(r#"{"documentId":"d","message":{"type":"plain","payload":{"change":{"from":"old","to":"new"},"anchor":{"part":"d","label":"old","spot":{"kind":"range","start":3,"end":6}}}}}"#).unwrap());
        s.reader.detail = Some(("m1".into(), "Proposed change".into(), change));
    });
    rt.frame(0.02);
    rt.state.status = Ok(session("other", "me"));
    click(&mut rt, "apply-change");
    assert!(rx.try_recv().is_err());
}

#[test]
fn rich_message_opens_task_and_preserves_reading_position() {
    for exit in 0..3 {
        let (mut rt, rx, session) = detail_fixture(
            r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","payload":{"text":"[Ship](/work/task-1) **today**"}}"#,
        );
        rt.update(|s, _| s.status = Ok(session("ws", "me")));
        for _ in 0..3 {
            rt.frame(0.02);
        }
        let body = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("body-m1-0"))
            .unwrap();
        assert_eq!(body.text.as_deref(), Some("Ship today"));
        let (x, y) = rt.find("body-m1-0").unwrap();
        let x = x - body.rect[2] / 2. + 10.;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(
            rt.state.navigation.destination,
            crate::navigation::Destination::Work
        );
        assert!(matches!(rx.try_recv(), Ok(app::Command::Screen(..))));
        match exit {
            0 => rt.update(|s, tx| s.close_screen(tx)),
            1 => {
                rt.key(rune::KeyEvent {
                    key: rune::Key::Escape,
                    mods: Default::default(),
                });
            }
            _ => {
                let (x, y) = rt.find("work-list").unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
            }
        }
        rt.frame(0.02);
        assert!(rt.state.navigation.is_home(), "exit {exit}");
        assert_eq!(rt.state.reader.thread_id(), Some("t"));
        assert!(rt.state.reader.message_row("t", "m1").is_some());
    }
}

#[test]
fn rich_message_links_follow_only_the_message_and_session_they_were_drawn_for() {
    use crate::navigation::Destination;
    type Change = fn(&mut State);
    let row = |text: &str, extra: &str| {
        format!(
            r#"{{"id":"m1","threadId":"t","createdAt":"now","type":"plain"{extra},"payload":{{"text":"{text}"}}}}"#
        )
    };
    let click = |href: &str, change: Change| {
        let message = row(&format!("[Open]({href})"), "");
        let (mut rt, _rx, session) = detail_fixture(&message);
        rt.update(|s, _| s.status = Ok(session("ws", "me")));
        for _ in 0..3 {
            rt.frame(0.02);
        }
        let body = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("body-m1"))
            .unwrap();
        let (x, y) = rt.find("body-m1").unwrap();
        let x = x - body.rect[2] / 2. + 10.;
        // The change lands after the last drawn frame, as a poll between frames does.
        rt.pointer_down(x, y);
        change(&mut rt.state);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let urls = rt.take_url_requests();
        (rt.state.navigation.destination, urls)
    };
    let same: Change = |_| {};
    assert_eq!(
        click("https://x.co/p", same),
        (Destination::Home, vec!["https://x.co/p".to_owned()])
    );
    assert_eq!(click("/people/me", same), (Destination::People, vec![]));
    assert_eq!(click("/settings", same), (Destination::Home, vec![]));
    let changes: [Change; 4] = [
        |s| s.status.as_mut().unwrap().user = "other".into(),
        |s| s.status.as_mut().unwrap().link.workspace = "other".into(),
        |s| s.reader.page.as_mut().unwrap().rows.clear(),
        |s| {
            s.reader.page.as_mut().unwrap().rows[0] = json(
                r#"{"id":"m1","threadId":"t","createdAt":"now","type":"plain","redactedAt":"now","payload":{"text":"[Open](/work/a)"}}"#,
            )
            .unwrap()
        },
    ];
    for change in changes {
        for href in ["/work/a", "/people/me", "https://x.co/p"] {
            assert_eq!(click(href, change), (Destination::Home, vec![]), "{href}");
        }
    }
    let removed = row("**secret** [Open](/work/a)", r#","redactedAt":"now""#);
    let (mut rt, _rx, session) = detail_fixture(&removed);
    rt.update(|s, _| s.status = Ok(session("ws", "me")));
    rt.frame(0.02);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Message removed"))
    );
    assert!(rt.elements().iter().all(|e| {
        e.text
            .as_deref()
            .is_none_or(|t| !t.contains("secret") && !t.contains("Open"))
    }));
}
