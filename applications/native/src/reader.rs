pub(crate) mod banners;
mod cards;
#[cfg(target_os = "macos")]
mod huddle;
mod thumbs;
use crate::design::{
    compose, content,
    controls::{self, button, button_in_words},
    marks, page, surfaces, theme,
};
use crate::{
    State,
    load::{Load, NO_REASON},
    local::{Connection, json},
    navigation::{self, Pending, UNSENT},
    route::Route,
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
/// Thread.tsx: a refused answer that gives no reason.
const NOT_SENT: &str = "It did not send.";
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

fn format_duration(ms: i64) -> String {
    let minutes = ((ms.max(0) + 30_000) / 60_000).max(1);
    if minutes < 60 {
        format!("{minutes}m")
    } else if minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

/// thread-timeline.ts `huddleLabel`: who was in, each once, and for how long.
fn huddle_label(payload: &Value, who: &dyn Fn(&str) -> String) -> String {
    let Some(started) = string(payload, "startedAt").and_then(parse_iso_ms) else {
        return "Huddle".into();
    };
    let mut seen = BTreeSet::new();
    let names: Vec<String> = payload
        .get("people")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| string(p, "id"))
        .filter(|id| seen.insert(*id))
        .map(who)
        .collect();
    let lasted = string(payload, "endedAt")
        .and_then(parse_iso_ms)
        .map(|ended| format_duration(ended - started));
    format!(
        "Huddle · {} · {}",
        names.join(", "),
        lasted.as_deref().unwrap_or("live")
    )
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

/// What a write that worked does to the open conversation.
#[derive(Clone, Copy)]
enum After {
    /// Pinned or archived: the conversation and the list are read again.
    Adjusted,
    /// Sent: the line that said why something failed goes too.
    Sent,
    /// Stopped: the runs are read again.
    Stopped,
}

/// Pins or archives the conversation, answers a question in it or stops a run. Answers with why
/// the server refused.
pub(crate) struct Write {
    action: &'static str,
    body: Value,
    /// Said when a refusal gives no reason.
    refused: &'static str,
}

impl Write {
    fn answer(thread: &str, question: &str, option: &str) -> Self {
        let answer = object([
            ("resolvesMessageId", question.into()),
            ("option", option.into()),
        ]);
        Self {
            action: "send_message",
            body: object([("threadId", thread.into()), ("answer", answer)]),
            refused: NOT_SENT,
        }
    }
}

impl navigation::Request for Write {
    type Output = Option<String>;
    fn writes(&self) -> bool {
        true
    }
    fn run(
        self,
        client: &Client,
        session: &crate::app::Session,
    ) -> navigation::Result<Self::Output> {
        let answered = ask(
            client,
            &session.link,
            &format!("actions/{}", self.action),
            &self.body,
        )?;
        Ok(answered
            .err()
            .map(|words| words.unwrap_or_else(|| self.refused.into())))
    }
}

/// What the old page's `call` makes of an action: its data, or what a refusal says. Nothing at
/// all when no answer can be read.
pub(crate) fn ask(
    client: &Client,
    link: &Connection,
    path: &str,
    body: &Value,
) -> navigation::Result<std::result::Result<Value, Option<String>>> {
    let request = Request::post(format!("{}/api/{path}", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| UNSENT)?;
    let reason = response.reason().to_owned();
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| UNSENT)?;
    let mut body = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(UNSENT)?;
    if !body.is_object() {
        return Err(UNSENT);
    }
    Ok(match body.get("ok").map(|ok| ok.as_bool() == Some(true)) {
        Some(true) => Ok(body.remove("data").unwrap_or(Value::Null)),
        Some(false) => Err(body
            .get("problems")
            .and_then(Value::as_array)
            .and_then(|p| string(p.first()?, "message"))
            .map(str::to_owned)),
        None => Err(string(&body, "error")
            .or_else(|| (!reason.is_empty()).then_some(reason.as_str()))
            .map(str::to_owned)),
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
            number: ANSWERS.fetch_add(1, Ordering::Relaxed),
        })
    }
}

#[derive(Default)]
pub struct Reader {
    #[cfg(target_os = "macos")]
    pub(crate) wake: Option<rune::Waker>,
    /// What went wrong with a call, said under the header until another conversation is opened.
    pub(crate) call_problem: Option<String>,
    /// The live huddle you are in, once its fold has been opened for you.
    in_live: Option<String>,
    pub(crate) document_discussion: bool,
    pub(crate) comment: crate::discussion::CommentPanel,
    folds: BTreeSet<String>,
    pub(crate) thread: Option<String>,
    load: Option<Load>,
    page: Option<Page>,
    /// What else the page holds: the tasks started here, what was made here and the runs that
    /// say who is on a task. One that is refused leaves the page as it is.
    tasks: Option<Load>,
    made: Option<Load>,
    sessions: Option<Load>,
    /// A new number whenever one of those three arrives, so the list is drawn again.
    cards: u64,
    /// How many entries the messages, tasks and documents make.
    entries: usize,
    pub(crate) thumbs: std::rc::Rc<thumbs::Thumbs>,
    /// How many entries and people are on screen: the list goes to the newest when it changes.
    filled: usize,
    /// The line above the composer: why the last thing asked of the server did not happen.
    pub(crate) problem: Option<String>,
    /// Counts the conversations opened, so an answer to an earlier visit is told from this one's.
    visit: u64,
    /// Writes under way, each with its visit.
    writes: Vec<(u64, After, Option<Pending<Option<String>>>)>,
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
        self.recount();
    }

    /// Which opening of a conversation this is.
    pub(crate) fn visit(&self) -> u64 {
        self.visit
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

    /// Everything the open page reads.
    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        [
            &mut self.load,
            &mut self.tasks,
            &mut self.made,
            &mut self.sessions,
        ]
        .into_iter()
        .flatten()
    }

    /// The tasks started here that the page shows.
    fn roots(&self) -> Vec<&Value> {
        timeline::roots(rows_of(&self.tasks))
    }

    /// The topics that change the open page (Thread.tsx's `useAction`s).
    pub(crate) fn topics(&self) -> Vec<String> {
        let Some(thread) = &self.thread else {
            return Vec::new();
        };
        let tasks = self.roots().into_iter().filter_map(|t| string(t, "id"));
        std::iter::once(format!("thread:{thread}"))
            .chain(["documents".into()])
            .chain(tasks.map(|id| format!("task:{id}")))
            .collect()
    }

    /// Something under `topic` changed: what reads it asks again.
    pub(crate) fn changed(&mut self, topic: &str) {
        let task = topic.strip_prefix("task:");
        if task.is_some_and(|id| self.roots().iter().any(|t| string(t, "id") == Some(id)))
            && let Some(tasks) = &mut self.tasks
        {
            tasks.reload();
        }
        for load in self.loads() {
            load.changed(topic);
        }
    }

    /// The connection dropped and is back: everything is read again.
    pub(crate) fn reread(&mut self) {
        for load in self.loads() {
            load.reload();
        }
    }

    /// Counts the entries the page now has.
    fn recount(&mut self) {
        let Some(page) = &self.page else {
            self.entries = 0;
            return;
        };
        let tasks = self.roots();
        let made = rows_of(&self.made);
        self.entries = timeline::timeline(&page.rows, &tasks, made, |_| String::new()).len();
    }

    #[cfg(test)]
    pub(crate) fn reading(&self) -> bool {
        self.load.as_ref().is_some_and(Load::pending)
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
            visit: self.visit.wrapping_add(1),
            writes: std::mem::take(&mut self.writes),
            ..Self::default()
        }
    }
}

impl State {
    pub fn suspend_reader(&mut self) {
        self.find = Default::default();
        self.reader = self.reader.closed();
        self.reader.writes.clear();
    }

    pub fn refresh_after_send(&mut self, thread: &str) {
        if self.reader.is_thread(thread) {
            self.reader.refresh_now();
        }
        self.navigation.work.reread_thread(thread);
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
            let load = |action, input: Value, topics: &[&str]| {
                let input = input.to_string();
                Some(Load::new(
                    &session.link,
                    action,
                    input,
                    topics,
                    wake.clone(),
                ))
            };
            let of_thread = object([("threadId", id.as_str().into())]);
            let parent = object([("kind", "thread".into()), ("id", id.as_str().into())]);
            self.reader.load = Some(Load::new(
                &session.link,
                "open_thread",
                input,
                &[&thread, "tasks", "users"],
                wake.clone(),
            ));
            self.reader.tasks = load("search_tasks", of_thread.clone(), &["tasks"]);
            let made = object([("parent", parent)]);
            self.reader.made = load("search_documents", made, &[&thread, "documents"]);
            self.reader.sessions = load("search_sessions", of_thread, &[&thread]);
        }
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.data.reload_users();
        }
        // The first start's box waits for the conversation to have loaded.
        if !self.first_start(&id) {
            self.open_composer(&id);
        }
        self.reader.thread = Some(id);
    }

    /// Sends a write of the open conversation and keeps it to hear the answer.
    fn write_in_thread(&mut self, thread: &str, after: After, write: Write) {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        if !self.reader.is_thread(thread) {
            return;
        }
        let pending = navigation::dispatch(commands, session, write);
        self.reader.writes.push((self.reader.visit, after, pending));
    }

    /// Pins or archives the open conversation.
    fn adjust_open_thread(&mut self, thread: &str, field: &'static str, on: bool) {
        let write = Write {
            action: "adjust_thread",
            body: object([("id", thread.into()), (field, on.into())]),
            refused: NOT_UPDATED,
        };
        self.write_in_thread(thread, After::Adjusted, write);
    }

    /// Picks an option of a question (Thread.tsx `send`). Each click sends.
    fn answer_question(&mut self, thread: &str, question: &str, option: &str) {
        let write = Write::answer(thread, question, option);
        match self.navigation.destination {
            crate::navigation::Destination::Home => {
                self.write_in_thread(thread, After::Sent, write);
            }
            crate::navigation::Destination::Work => self.answer_on_task(thread, write),
            _ => {}
        }
    }

    pub fn poll_reader(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.poll_find() | self.poll_comment_resolution(tx);
        for (visit, after, mut pending) in std::mem::take(&mut self.reader.writes) {
            let shown = visit == self.reader.visit;
            match Pending::poll(&mut pending, UNSENT) {
                Some(Ok(None)) if matches!(after, After::Stopped) => {
                    if shown && let Some(sessions) = &mut self.reader.sessions {
                        sessions.reload();
                    }
                }
                Some(Ok(None)) => {
                    if shown {
                        if matches!(after, After::Sent) {
                            self.reader.problem = None;
                        }
                        self.reader.refresh_now();
                    }
                    if let Some(sidebar) = &mut self.sidebar {
                        sidebar.data.changed("conversations");
                    }
                }
                Some(Ok(Some(problem))) if shown => self.reader.problem = Some(problem),
                Some(_) => {}
                None if pending.is_some() => {
                    self.reader.writes.push((visit, after, pending));
                    continue;
                }
                None => continue,
            }
            changed = true;
        }
        if let Ok(session) = &self.status {
            let mut arrived = false;
            let reader = &mut self.reader;
            for load in [&mut reader.tasks, &mut reader.made, &mut reader.sessions]
                .into_iter()
                .flatten()
            {
                load.reconnect(&session.link);
                arrived |= load.poll();
            }
            if arrived {
                reader.cards += 1;
                reader.recount();
                changed = true;
            }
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
        } else if let Some(page) = load.data().and_then(|data| Page::parse(data, &thread))
            && self.show_conversation(&thread, page)
        {
            tx.focus_when_shown(crate::composer::FIELD, false);
        }
        true
    }

    fn first_start(&self, thread: &str) -> bool {
        matches!(
            &self.navigation.places.history.current().page,
            crate::route::Page::Conversation { id, first: true, .. } if id == thread
        )
    }

    /// Takes in what `open_thread` answered. Returns whether a first start offered an agent.
    fn show_conversation(&mut self, thread: &str, page: Page) -> bool {
        let reader = &mut self.reader;
        reader.folds.retain(|huddle| {
            page.rows.iter().any(|row| {
                string(row, "id") == Some(huddle) && string(row, "type") == Some("huddle")
            })
        });
        // Thread.tsx: the live huddle opens itself when you are in it.
        #[cfg(target_os = "macos")]
        {
            let you = self.status.as_ref().map_or("", |s| s.user.as_str());
            let mine = huddle::mine(&page, you).map(str::to_owned);
            if reader.in_live != mine {
                reader.folds.extend(mine.clone());
                reader.in_live = mine;
            }
        }
        let empty = page.rows.is_empty();
        reader.page = Some(page);
        reader.recount();
        reader.tried = false;
        let on_conversation = self.navigation.is_home()
            && !self.you.open
            && !self.on_new_page()
            && self.reader.is_thread(thread);
        let greeted = if on_conversation {
            let fresh = self.composer.text().is_empty() && self.first_start(thread);
            let unopened = !self.composer.is_open();
            self.open_composer(thread);
            fresh
                && unopened
                && empty
                && !self.find.active
                && !self.conversation.open
                && self.greet()
        } else {
            false
        };
        self.finish_ask(thread);
        greeted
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
        let listed = self.navigation.is_home() && !self.you.open;
        let filled = match &self.reader.page {
            Some(_) if listed && self.reader.failure().is_none() => {
                // The system is one of the people.
                let users = self.sidebar.iter().flat_map(|s| s.data.users());
                self.reader.entries + 1 + users.count()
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

/// The rows a read answered, none before it has.
fn rows_of(load: &Option<Load>) -> &[Value] {
    load.as_ref()
        .and_then(Load::data)
        .and_then(Value::as_array)
        .unwrap_or_default()
}

/// Everyone who can be in a conversation, by id (thread-page.ts `peopleOf`).
fn people(state: &State) -> HashMap<&str, marks::Sender<'_>> {
    people_of(state.sidebar.iter().flat_map(|s| s.data.users()))
}

pub(crate) fn people_of<'a>(
    users: impl IntoIterator<Item = &'a Value>,
) -> HashMap<&'a str, marks::Sender<'a>> {
    let system = marks::Sender {
        name: SYSTEM.1,
        ..Default::default()
    };
    std::iter::once((SYSTEM.0, system))
        .chain(users.into_iter().filter_map(|u| {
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

/// What a person is called in a conversation (Thread.tsx `firstName`).
fn first_name(people: &HashMap<&str, marks::Sender<'_>>, you: &str, id: &str) -> String {
    if id == you {
        "You".into()
    } else {
        people.get(id).map_or_else(
            || "Someone".into(),
            |p| short_name(p.name, p.run).to_owned(),
        )
    }
}

/// Plain words on the page. Without a colour Rune draws them white.
pub fn note(words: impl Into<String>) -> El {
    text(words.into()).color(Color::srgb(INK)).wrap()
}

/// Thread.tsx `ThreadPage`, filling `base`.
pub fn view(state: &State, base: El) -> El {
    if state.on_new_page() {
        return crate::conversation::new::view(state, base);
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
    base = base.children(banners::view(state, page));
    let base = match page {
        Some(page) => base.child(log(state, page)),
        None => base.child(col().grow(1.).min_h(0.)),
    };
    base.children(
        reader
            .problem
            .as_deref()
            .filter(|said| !said.is_empty())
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
        state.reader.cards,
    );
    let list = rune::memo("messages-list", version, || {
        let people = people(state);
        let you = session.map_or("", |s| s.user.as_str());
        let first_name = |id: &str| first_name(&people, you, id);
        let senders: Vec<&str> = page
            .rows
            .iter()
            .filter_map(|m| string(m, "senderId"))
            .collect();
        let look = marks::sender_looks(&senders, &people, you);
        let cards = cards::Cards::new(
            state,
            &page.rows,
            cards::Place::Thread {
                document: page.document.as_deref(),
            },
            &people,
            you,
        );
        // One sender's block: the name once, then what they said.
        let said = |sender: &str, at: &str, rows: &[&Value]| {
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
            block_of(&cards, &look(sender), &at, rows, open)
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
        let tasks = state.reader.roots();
        let made = rows_of(&state.reader.made);
        for entry in timeline::timeline(&page.rows, &tasks, made, first_name) {
            let row = match entry {
                Entry::Said { sender, at, rows } => said(sender, at, &rows),
                Entry::Event { id, words } => content::event(&words).key(format!("message-{id}")),
                Entry::Task(task) => cards.task(task, rows_of(&state.reader.sessions), &first_name),
                Entry::Made(doc) => cards.made(doc),
                Entry::Huddle { row, rows } => {
                    let id = string(row, "id").unwrap_or_default();
                    let label = row
                        .get("payload")
                        .filter(|_| !redacted(row))
                        .map_or_else(|| "Huddle".into(), |p| huddle_label(p, &first_name));
                    let fold = id.to_owned();
                    let open = state.reader.folds.contains(id);
                    let line = controls::fold(format!("fold-{id}"), &label).on_press(
                        move |s: &mut State| {
                            if !s.reader.folds.remove(&fold) {
                                s.reader.folds.insert(fold.clone());
                            }
                        },
                    );
                    let said = open.then(|| rows.iter().map(|m| block(m)));
                    col()
                        .key(format!("huddle-{id}"))
                        .w_full()
                        .child(line)
                        .children(said.into_iter().flatten())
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

/// One sender's block: the name once, then what they said.
fn block_of(
    cards: &cards::Cards,
    look: &marks::SenderLook,
    at: &str,
    rows: &[&Value],
    open: Option<impl Fn(&mut State, &mut Tx) + Clone + 'static>,
) -> El {
    let first = rows.first().and_then(|m| string(m, "id")).unwrap_or("");
    content::msg(
        &format!("said-{first}"),
        content::Msg {
            face: look.face,
            who: &look.who,
            name: &look.name,
            about: &look.about,
            at,
        },
        open,
        [cards.body(rows)],
    )
}

/// Shift.tsx `Conversation`: what the task page shows of a thread, oldest first. It gets no
/// tasks or documents and shows what was said and what happened; huddles are left out. Also
/// says whether there was any entry at all. `rows` are [`timeline::messages`].
pub(crate) fn task_log(
    state: &State,
    task_id: &str,
    rev: u64,
    rows: &[Value],
    people: &HashMap<&str, marks::Sender<'_>>,
    you: &str,
) -> (bool, Option<El>) {
    if rows.is_empty() {
        return (true, None);
    }
    let has_shown = rows.iter().any(|row| {
        let kind = string(row, "type").unwrap_or_default();
        kind != "huddle"
            && !(kind == "plain"
                && row
                    .get("payload")
                    .and_then(|p| string(p, "huddle"))
                    .is_some_and(|hid| {
                        rows.iter().any(|h| {
                            string(h, "type") == Some("huddle") && string(h, "id") == Some(hid)
                        })
                    }))
    });
    if !has_shown {
        return (false, None);
    }
    let t = theme();
    let clock = state.clock();
    let offset = (clock.utc_offset_secs)(clock.now_ms);
    let local_day = (clock.now_ms + offset * 1000).div_euclid(86_400_000);
    let session = state.status.as_ref().ok();
    let version = (
        t.accent.r.to_bits(),
        session,
        task_id,
        rev,
        you,
        local_day,
        offset,
        state.reader.thumbs.generation(),
    );
    let list = rune::memo("task-log", version, || {
        let first_name = |id: &str| {
            if id == you {
                "You".into()
            } else {
                let name = people.get(id).map(|p| p.name);
                name.map_or("Someone", |n| n.split(' ').next().unwrap_or_default())
                    .to_owned()
            }
        };
        let senders: Vec<&str> = rows.iter().filter_map(|m| string(m, "senderId")).collect();
        let look = marks::sender_looks(&senders, people, you);
        let cards = cards::Cards::new(state, rows, cards::Place::Task, people, you);
        let entries = timeline::timeline(rows, &[], &[], first_name);
        let shown = entries.into_iter().filter_map(|entry| match entry {
            Entry::Said { sender, at, rows } => {
                let at = timeline::clock(at, clock.now_ms, clock.utc_offset_secs);
                let open = None::<fn(&mut State, &mut Tx)>;
                // app.css `.tk-part > *` comes after `.msg`, so it sets the width.
                Some(block_of(&cards, &look(sender), &at, &rows, open).max_w(page::MEASURE))
            }
            Entry::Event { id, words } => Some(
                content::event(&words)
                    .key(format!("message-{id}"))
                    .max_w(page::MEASURE),
            ),
            _ => None,
        });
        col()
            .key("task-log")
            .w_full()
            .gap(t.sp_3)
            .selection_group(true)
            .children(shown)
    });
    (false, Some(list))
}

/// Where a link in formatted words goes. The text's own parser makes links of in-app paths
/// and web addresses only.
pub(crate) fn follow(s: &mut State, href: &str, tx: &mut Tx) {
    if href.starts_with('/') {
        s.follow(href, tx);
    } else {
        let _ = tx.open_url(href);
    }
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
        content::prose(content::rich_text(
            &key, words, &mentions, t.t_lead, t.ink_2, follow,
        ))
        .key(key.clone())
    })
}

#[cfg(test)]
mod tests;
