#[cfg(target_os = "macos")]
mod huddle;
use crate::design::{
    compose, content,
    controls::{Css, button},
    marks, page, surfaces, theme,
};
use crate::{
    State,
    load::{Load, NO_REASON},
    local::{Connection, json},
    navigation::{self, Pending, UNSENT},
    route::{AppRef, Route},
    sidebar_lists::short_name,
    timeline::{self, Entry},
};
use rune::{Color, El, ScrollSpec, Tx, col, row, text};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub const INK: u32 = 0x282622;
/// Thread.tsx: a refused pin or archive that gives no reason.
const NOT_UPDATED: &str = "Could not update the thread.";
/// domain-model `SYSTEM_ACTOR_ID` and `SYSTEM_ACTOR_NAME`.
const SYSTEM: (&str, &str) = ("system:propagation", "HyperIdle");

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

pub(crate) fn redacted(row: &Value) -> bool {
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

pub(crate) fn parse_iso_ms(raw: &str) -> Option<i64> {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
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
    let request = Request::post(format!("{}{}", link.endpoint, path))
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
        Some("not_found") if status == 422 => Failure::Denied,
        Some("message_too_large") => Failure::TooLarge,
        _ => Failure::Other,
    })
}

/// Pins or archives the conversation. Answers with why the server refused.
struct Adjust(Value);

impl navigation::Request for Adjust {
    type Output = Option<String>;
    fn writes(&self) -> bool {
        true
    }
    fn run(
        self,
        client: &Client,
        session: &crate::app::Session,
    ) -> navigation::Result<Self::Output> {
        let request = Request::post(format!(
            "{}/api/actions/adjust_thread",
            session.link.endpoint
        ))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(self.0.to_string().into_bytes());
        // As the old page: with no answer to read, nothing happens.
        let response = crate::transport::send(client, &request).map_err(|_| UNSENT)?;
        let reason = response.reason().to_owned();
        let bytes = response
            .read_to_end_limited(8 * 1024 * 1024)
            .map_err(|_| UNSENT)?;
        let body = std::str::from_utf8(&bytes)
            .ok()
            .and_then(json)
            .ok_or(UNSENT)?;
        if !body.is_object() {
            return Err(UNSENT);
        }
        match body.get("ok").map(|ok| ok.as_bool() == Some(true)) {
            Some(true) => Ok(None),
            Some(false) => {
                let message = body
                    .get("problems")
                    .and_then(Value::as_array)
                    .and_then(|p| string(p.first()?, "message"));
                Ok(Some(message.unwrap_or(NOT_UPDATED).into()))
            }
            None => {
                let message = string(&body, "error")
                    .or_else(|| (!reason.is_empty()).then_some(reason.as_str()));
                Ok(Some(message.unwrap_or(NOT_UPDATED).into()))
            }
        }
    }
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

/// The words of a question or a review until package 6.3 draws their cards.
fn card_words(row: &Value) -> String {
    let Some(payload) = row.get("payload") else {
        return "Message unavailable".into();
    };
    let non_empty = |key| string(payload, key).filter(|value| !value.is_empty());
    let strings = |key| {
        payload
            .get(key)
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    if string(row, "type") == Some("questionnaire") {
        let mut words = match (non_empty("title"), non_empty("question")) {
            (Some(title), Some(question)) if title != question => format!("{title} — {question}"),
            (Some(title), _) => title.into(),
            (None, Some(question)) => question.into(),
            (None, None) => non_empty("text").unwrap_or("Structured message").into(),
        };
        let options: Vec<&str> = strings("options").collect();
        if !options.is_empty() {
            words.push_str("\nOptions: ");
            words.push_str(&options.join(", "));
        }
        return words;
    }
    let mut lines = vec![
        non_empty("title")
            .or_else(|| non_empty("text"))
            .unwrap_or("Structured message"),
    ];
    for line in strings("reasoning") {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// A message that proposes a change to a document, with the change spelled out.
fn change_words(payload: &Value) -> Option<String> {
    let change = payload.get("change")?;
    let (from, to) = (string(change, "from")?, string(change, "to")?);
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
    let message = string(payload, "text").unwrap_or_default();
    Some(format!(
        "{message}\n\n{status}\n\n{original}\n\n{replacement}"
    ))
}

/// What `open_thread` says of one conversation.
#[derive(Debug, PartialEq)]
pub struct Page {
    title: String,
    pinned: bool,
    archived: bool,
    /// Something here still waits for an answer.
    asking: bool,
    /// The people in it, agents aside.
    people: Vec<String>,
    /// The document this conversation is about.
    document: Option<String>,
    /// Oldest first, without deleted messages.
    pub(crate) rows: Vec<Value>,
    /// How many entries the rows make.
    entries: usize,
    /// No two answers have the same number: the list is drawn again only for a new one.
    number: u64,
}

static ANSWERS: AtomicU64 = AtomicU64::new(0);

impl Page {
    pub fn parse(data: &Value, id: &str) -> Option<Self> {
        let thread = data.get("thread")?;
        if string(thread, "id") != Some(id) {
            return None;
        }
        let rows = timeline::messages(data.get("messages")?.as_array()?);
        let entries = timeline::timeline(&rows, |_| String::new()).len();
        Some(Self {
            title: string(thread, "computedTitle")?.into(),
            pinned: thread.get("pinned").and_then(Value::as_bool) == Some(true),
            archived: string(thread, "resolvedAt").is_some(),
            asking: string(data, "headMessageId").is_some(),
            people: data
                .get("members")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter(|m| m.get("isAgent").and_then(Value::as_bool) == Some(false))
                .filter_map(|m| string(m, "id").map(str::to_owned))
                .collect(),
            document: string(thread, "hostId")
                .filter(|_| string(thread, "hostKind") == Some("document"))
                .map(str::to_owned),
            rows,
            entries,
            number: ANSWERS.fetch_add(1, Ordering::Relaxed),
        })
    }
}

#[derive(Default)]
pub struct Reader {
    #[cfg(target_os = "macos")]
    pub(crate) wake: Option<rune::Waker>,
    #[cfg(target_os = "macos")]
    huddle: huddle::Panel,
    pub(crate) document_discussion: bool,
    pub(crate) comment: crate::discussion::CommentPanel,
    folds: BTreeSet<String>,
    pub(crate) thread: Option<String>,
    load: Option<Load>,
    page: Option<Page>,
    /// How many entries and people are on screen: the list goes to the newest when it changes.
    filled: usize,
    /// The line above the composer: why the last thing asked of the server did not happen.
    pub(crate) problem: Option<String>,
    /// Pins and archives under way, each with its conversation.
    adjust: Vec<(String, Option<Pending<Option<String>>>)>,
    /// Try again was pressed, and the conversation has not loaded since.
    tried: bool,
}

impl Reader {
    pub fn thread_id(&self) -> Option<&str> {
        self.thread.as_deref()
    }
    #[cfg(test)]
    pub fn test_thread() -> Self {
        let mut reader = Self {
            thread: Some("thread".into()),
            ..Self::default()
        };
        reader.test_show(r#"{"thread":{"id":"thread","computedTitle":"Thread"},"messages":[]}"#);
        reader
    }

    /// Shows what `open_thread` would answer, as if it had arrived.
    #[cfg(test)]
    pub fn test_show(&mut self, data: &str) {
        let id = self.thread.clone().expect("a conversation is open");
        self.page = Some(Page::parse(&json(data).unwrap(), &id).expect("a conversation"));
    }

    pub fn can_compose(&self) -> bool {
        self.page.is_some() && self.failure().is_none()
    }

    /// Why the last read was refused. The page then says so in place of the conversation.
    fn failure(&self) -> Option<&str> {
        self.load.as_ref()?.problem()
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

    /// Reads the open conversation again, keeping what is shown until the answer is here.
    pub fn refresh_now(&mut self) {
        if let Some(load) = &mut self.load {
            load.reload();
        }
    }

    fn closed(&mut self) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            wake: self.wake.take(),
            adjust: std::mem::take(&mut self.adjust),
            ..Self::default()
        }
    }
}

impl State {
    pub fn suspend_reader(&mut self) {
        self.find = Default::default();
        self.reader = self.reader.closed();
        self.reader.adjust.clear();
    }

    pub fn refresh_after_send(&mut self, thread: &str) {
        if self.reader.is_thread(thread) {
            self.reader.refresh_now();
        }
    }

    /// Closes the conversation that is open.
    pub(crate) fn clear_reader(&mut self) {
        self.save_edit();
        self.find.ask = None;
        self.reader = self.reader.closed();
        self.composer = Default::default();
    }

    /// Opens a conversation and reads it.
    pub fn read_conversation(&mut self, id: String) {
        self.clear_reader();
        if let Ok(session) = &self.status {
            let input = object([("id", id.as_str().into())]).to_string();
            let thread = format!("thread:{id}");
            let wake = self
                .wake
                .clone()
                .unwrap_or_else(|| std::sync::Arc::new(|| {}));
            self.reader.load = Some(Load::new(
                &session.link,
                "open_thread",
                input,
                &[&thread, "tasks", "users"],
                wake,
            ));
        }
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.data.reload_users();
        }
        self.open_composer(&id);
        self.reader.thread = Some(id);
    }

    /// Pins or archives the open conversation.
    fn adjust_open_thread(&mut self, thread: &str, field: &'static str, on: bool) {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        if !self.reader.is_thread(thread) {
            return;
        }
        let body = object([("id", thread.into()), (field, on.into())]);
        let pending = navigation::dispatch(commands, session, Adjust(body));
        self.reader.adjust.push((thread.to_owned(), pending));
    }

    pub fn poll_reader(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.poll_find() | self.poll_comment_resolution(tx);
        for (thread, mut pending) in std::mem::take(&mut self.reader.adjust) {
            let shown = self.reader.is_thread(&thread);
            match Pending::poll(&mut pending, UNSENT) {
                Some(Ok(None)) => {
                    if shown {
                        self.reader.refresh_now();
                    }
                    if let Some(sidebar) = &mut self.sidebar {
                        sidebar.data.changed("conversations");
                    }
                }
                Some(Ok(problem)) if shown => self.reader.problem = problem,
                Some(_) => {}
                None if pending.is_some() => {
                    self.reader.adjust.push((thread, pending));
                    continue;
                }
                None => continue,
            }
            changed = true;
        }
        let (Ok(session), Some(load), Some(thread)) = (
            &self.status,
            &mut self.reader.load,
            self.reader.thread.clone(),
        ) else {
            return changed;
        };
        load.reconnect(&session.link);
        if !load.poll() {
            return changed;
        }
        if load.problem().is_some() {
            tx.clear_text_selection();
        } else if let Some(page) = load.data().and_then(|data| Page::parse(data, &thread)) {
            self.show_conversation(&thread, page);
        }
        true
    }

    /// Takes in what `open_thread` answered.
    fn show_conversation(&mut self, thread: &str, page: Page) {
        let reader = &mut self.reader;
        reader.folds.retain(|huddle| {
            page.rows.iter().any(|row| {
                string(row, "id") == Some(huddle) && string(row, "type") == Some("huddle")
            })
        });
        reader.page = Some(page);
        reader.tried = false;
        self.open_composer(thread);
        self.finish_ask(thread);
    }

    /// The open conversation's answer, as if it had just arrived.
    #[cfg(test)]
    pub fn arrive(&mut self, data: &str) {
        let thread = self.reader.thread.clone().expect("a conversation is open");
        let page = Page::parse(&json(data).unwrap(), &thread).expect("a conversation");
        self.show_conversation(&thread, page);
    }

    /// Thread.tsx: goes to the newest message when entries or people arrive.
    pub(crate) fn follow_newest(&mut self, tx: &mut Tx) -> bool {
        let listed = self.navigation.is_home()
            && !self.you.open
            && !(self.conversation.open && !self.conversation.asking());
        let filled = match &self.reader.page {
            Some(page) if listed => {
                // The system is one of the people.
                let users = self.sidebar.iter().flat_map(|s| s.data.users());
                page.entries + 1 + users.count()
            }
            _ => 0,
        };
        let changed = filled != self.reader.filled;
        self.reader.filled = filled;
        if filled == 0 {
            return false;
        }
        if changed {
            tx.scroll_to_bottom_instant("messages");
        }
        changed
    }
}

/// Everyone who can be in a conversation, by id (thread-page.ts `peopleOf`).
fn people(state: &State) -> HashMap<&str, marks::Sender<'_>> {
    let system = marks::Sender {
        name: SYSTEM.1,
        ..Default::default()
    };
    let users = state.sidebar.iter().flat_map(|s| s.data.users());
    std::iter::once((SYSTEM.0, system))
        .chain(users.filter_map(|u| {
            let person = marks::Sender {
                name: string(u, "name")?,
                human: string(u, "kind") == Some("human"),
                run: u.get("run").and_then(Value::as_bool) == Some(true),
                status: string(u, "status"),
                program: string(u, "program"),
                discipline: string(u, "discipline"),
            };
            Some((string(u, "id")?, person))
        }))
        .collect()
}

/// Plain words on the page. Without a colour Rune draws them white.
pub fn note(words: impl Into<String>) -> El {
    text(words.into()).color(Color::srgb(INK)).wrap()
}

/// Thread.tsx `ThreadPage`, filling `base`.
pub fn view(state: &State, base: El) -> El {
    if state.conversation.open && !state.conversation.asking() {
        return crate::conversation::view(state, base);
    }
    let reader = &state.reader;
    if reader.thread.is_none() {
        return base;
    }
    let t = theme();
    if let Some(why) = reader.failure() {
        // A refusal that gives no reason says what `Load` says for it.
        let why = if why.is_empty() { NO_REASON } else { why };
        let failed = surfaces::failed(
            "failed",
            "This thread",
            why,
            reader.tried,
            |s: &mut State, _| {
                s.reader.tried = true;
                s.reader.refresh_now();
            },
        );
        return base.child(head(state, None)).child(
            col()
                .grow(1.)
                .min_h(0.)
                .w_full()
                .padding(t.sp_6)
                .scroll(ScrollSpec::default())
                .child(failed),
        );
    }
    let page = reader.page.as_ref();
    let mut base = base.child(head(state, page));
    #[cfg(target_os = "macos")]
    {
        base = base.children(huddle::strip(state));
    }
    let base = match page {
        Some(page) => base.child(log(state, page)),
        None => base.child(col().grow(1.).min_h(0.)),
    };
    base.children(
        reader
            .problem
            .as_deref()
            .map(|said| compose::problem(said).key("thread-problem")),
    )
    .child(crate::composer::view(state))
}

/// app.css `.thread-head`: the chip, the title, and what you can do with the conversation.
fn head(state: &State, page: Option<&Page>) -> El {
    let t = theme();
    let chip = marks::chip(marks::Chip::Quiet, "Thread").self_center();
    let (Some(page), Some(thread)) = (page, state.reader.thread.as_deref()) else {
        return page::detail_head([chip]);
    };
    let (pinned, archived) = (page.pinned, page.archived);
    let pin_id = thread.to_owned();
    let pin = button("pin-thread", if pinned { "Pinned" } else { "Pin" })
        .checked(pinned)
        .on_press(move |s: &mut State| s.adjust_open_thread(&pin_id, "pinned", !pinned));
    let mut acts = row()
        .grow(1.)
        .justify_end()
        .items_center()
        .gap(t.sp_2)
        .child(pin);
    if archived || !page.asking {
        let label = if archived { "Unarchive" } else { "Archive" };
        let archive_id = thread.to_owned();
        acts = acts.child(button("archive-thread", label).checked(archived).on_press(
            move |s: &mut State| s.adjust_open_thread(&archive_id, "resolved", !archived),
        ));
    }
    #[cfg(target_os = "macos")]
    {
        acts = acts.children(huddle::start_button(state));
    }
    let title = page::head_title(&page.title)
        .key("thread-title")
        .min_w(0.)
        .help(page.title.clone());
    page::detail_head([chip, title, acts])
}

/// Thread.tsx `.thread-scroll`: the messages, oldest first.
fn log(state: &State, page: &Page) -> El {
    let t = theme();
    let clock = state.clock();
    let local_day =
        (clock.now_ms + (clock.utc_offset_secs)(clock.now_ms) * 1000).div_euclid(86_400_000);
    let session = state.status.as_ref().ok();
    let version = (
        // The accent stands for light or dark.
        t.accent.r.to_bits(),
        session,
        state.reader.document_discussion,
        state.reader.comment.version(),
        page.number,
        &state.reader.folds,
        state.sidebar.as_ref().map(|s| s.data.revision()),
        local_day,
    );
    let list = rune::memo("messages-list", version, || {
        let people = people(state);
        let you = session.map_or("", |s| s.user.as_str());
        let first_name = |id: &str| {
            if id == you {
                "You".into()
            } else {
                people.get(id).map_or_else(
                    || "Someone".into(),
                    |p| short_name(p.name, p.run).to_owned(),
                )
            }
        };
        let senders: Vec<&str> = page
            .rows
            .iter()
            .filter_map(|m| string(m, "senderId"))
            .collect();
        let look = marks::sender_looks(&senders, &people, you);
        // One sender's block: the name once, then what they said.
        let said = |sender: &str, at: &str, rows: &[&Value]| {
            let look = look(sender);
            let spot = rows
                .first()
                .and_then(|m| string(m.get("payload")?.get("anchor")?, "label"))
                .filter(|label| !label.is_empty());
            let mut at = timeline::clock(at, clock.now_ms, clock.utc_offset_secs);
            if let Some(spot) = spot {
                at = format!("{at} · on {spot}");
            }
            let open =
                (sender != SYSTEM.0 && people.get(sender).is_some_and(|p| !p.human)).then(|| {
                    let person = Route::person(sender);
                    move |s: &mut State, tx: &mut Tx| {
                        s.go(person.clone(), tx);
                    }
                });
            let first = rows.first().and_then(|m| string(m, "id")).unwrap_or("");
            content::msg(
                &format!("said-{first}"),
                content::Msg {
                    face: look.face,
                    who: &look.who,
                    name: &look.name,
                    about: &look.about,
                    at: &at,
                },
                open,
                [content::prose(rows.iter().map(|m| message(state, page, m)))],
            )
        };
        let block = |row: &Value| {
            let field = |key| string(row, key).unwrap_or_default();
            said(field("senderId"), field("createdAt"), &[row])
        };
        let mut list = col()
            .w_full()
            .gap(t.sp_6)
            .padding(t.sp_6)
            .selection_group(true)
            .caret_browsing(true)
            .role("log")
            .label("Messages");
        for entry in timeline::timeline(&page.rows, first_name) {
            let row = match entry {
                Entry::Said { sender, at, rows } => said(sender, at, &rows),
                Entry::Event { id, words } => content::event(&words).key(format!("message-{id}")),
                Entry::Huddle { row, rows } => {
                    let id = string(row, "id").unwrap_or_default();
                    let mut item = col()
                        .key(format!("huddle-{id}"))
                        .w_full()
                        .gap(t.sp_3)
                        .child(block(row));
                    if !rows.is_empty() {
                        let fold = id.to_owned();
                        let expanded = state.reader.folds.contains(id);
                        let label = if expanded {
                            "Hide transcript".to_owned()
                        } else {
                            format!("Show transcript in this window ({})", rows.len())
                        };
                        item = item.child(button(format!("fold-{id}"), &label).on_press(
                            move |s: &mut State| {
                                if !s.reader.folds.remove(&fold) {
                                    s.reader.folds.insert(fold.clone());
                                }
                            },
                        ));
                        if expanded {
                            item = item.child(
                                col()
                                    .key(format!("transcript-{id}"))
                                    .w_full()
                                    .gap(t.sp_3)
                                    .px(t.sp_3)
                                    .children(rows.iter().map(|m| block(m))),
                            );
                        }
                    }
                    item
                }
            };
            list = list.child(row);
        }
        list
    });
    col()
        .key("messages")
        .grow(1.)
        .shrink()
        .w_full()
        .scroll(ScrollSpec::default())
        .scroll_anchor()
        .child(list)
}

/// One message inside its sender's block.
fn message(state: &State, page: &Page, row: &Value) -> El {
    let t = theme();
    let id = string(row, "id").unwrap_or_default();
    let mut item = col().key(format!("message-{id}")).w_full().gap(t.sp_2);
    let words = |words: String| {
        text(words)
            .key(format!("body-{id}"))
            .font(t.t_lead)
            .color(t.ink_2)
            .w_full()
            .wrap()
            .select_text()
    };
    let session = state.status.as_ref().ok().filter(|s| !s.user.is_empty());
    let thread = string(row, "threadId").unwrap_or_default();
    if redacted(row) {
        item = item.child(content::msg_gone());
    } else if let Some(payload) = row.get("payload") {
        match string(row, "type") {
            Some("huddle") => item = item.child(words(huddle_label(payload))),
            Some("questionnaire" | "review") => item = item.child(words(card_words(row))),
            _ if string(payload, "format") == Some("html") => {
                item = item.child(words("HTML message".into()));
                if let Some(session) = session.cloned() {
                    let app = AppRef::Message {
                        thread: thread.to_owned(),
                        id: id.to_owned(),
                    };
                    item = item.child(button(format!("detail-{id}"), "Open app").on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            if s.status.as_ref().ok() == Some(&session) {
                                s.open_app(app.clone(), tx);
                            }
                        },
                    ));
                }
            }
            _ => match change_words(payload) {
                Some(change) => item = item.child(words(change)),
                None => item = item.child(rich(payload, id)),
            },
        }
    }
    if let Some(label) = request_label(row)
        && let Some(session) = session.cloned()
    {
        let address = (thread.to_owned(), id.to_owned());
        item = item.child(button(format!("open-request-{id}"), label).on_press(
            move |s: &mut State, tx: &mut Tx| {
                if s.status.as_ref().ok() == Some(&session)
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
    // A proposed change to the document this conversation is about is decided here.
    if let Some(document) = &page.document
        && let Some(session) = session
        && row
            .get("payload")
            .is_some_and(|p| p.get("change").is_some())
        && let Some(change) = crate::discussion::Proposal::read(&object([
            ("documentId", document.as_str().into()),
            ("message", row.clone()),
        ]))
    {
        for (key, label, apply) in [
            ("apply-change", "Apply change", true),
            ("dismiss-change", "Dismiss change", false),
        ] {
            let (thread, id) = (thread.to_owned(), id.to_owned());
            let (change, owner) = (change.clone(), session.clone());
            let enabled = state.reader.comment.idle();
            item = item.child(
                button(format!("{key}-{id}"), label)
                    .off(!enabled)
                    .focusable(enabled)
                    .on_press(move |s: &mut State| {
                        if s.status.as_ref().ok() == Some(&owner) {
                            s.request_comment(
                                crate::discussion::Action::Decide(
                                    thread.clone(),
                                    id.clone(),
                                    change.clone(),
                                    apply,
                                ),
                                thread.clone(),
                                id.clone(),
                            );
                        }
                    }),
            );
        }
    }
    #[cfg(target_os = "macos")]
    if let Some((review, part, label, selector)) = element_link(row)
        && let Some(session) = session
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
                    && s.status
                        .as_ref()
                        .is_ok_and(|now| now.user == user && now.link.workspace == workspace)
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
    crate::discussion::comment(state, row, item)
}

/// A plain message's own words, formatted (RichText.tsx).
fn rich(payload: &Value, id: &str) -> El {
    let t = theme();
    let key = format!("body-{id}");
    let words = string(payload, "text").unwrap_or_default();
    let mentions: Vec<&str> = payload
        .get("refs")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|r| string(r, "kind") == Some("mention"))
        .filter_map(|r| string(r, "sourceText"))
        .collect();
    // The accent stands for light or dark.
    let version = (t.accent.r.to_bits(), words, &mentions);
    rune::memo(key.clone(), version, || {
        // The text's own parser makes links of in-app paths and web addresses only.
        let follow = |s: &mut State, href: &str, tx: &mut Tx| {
            if href.starts_with('/') {
                s.follow(href, tx);
            } else {
                let _ = tx.open_url(href);
            }
        };
        content::prose(content::rich_text(
            &key, words, &mentions, t.t_lead, t.ink_2, follow,
        ))
        .key(key.clone())
    })
}

#[cfg(test)]
mod tests;
