use crate::{
    State, app,
    local::{Connection, json},
};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{
    collections::HashSet,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

const LIMIT: usize = 40;
const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const INVALID: &str = "Unexpected workspace response.";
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

fn redacted(row: &Value) -> bool {
    string(row, "redactedAt").is_some()
        || row
            .get("payload")
            .and_then(|p| p.get("redacted"))
            .and_then(Value::as_bool)
            == Some(true)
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

fn expandable(row: &Value) -> bool {
    !redacted(row) && row.get("truncated").and_then(Value::as_bool) == Some(true)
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
    let request = Request::post(format!("http://127.0.0.1:{}{}", link.port, path))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| Failure::Other)?;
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

#[derive(Debug, PartialEq)]
pub enum Output {
    Recent(Vec<crate::ordering::Item>),
    Found(Vec<crate::find::Hit>),
    Page(Page),
    Detail(String),
}

impl Query {
    pub fn load(&self, client: &Client, link: &Connection) -> Result<Output, Failure> {
        match self {
            Self::Find(query) => crate::find::load(client, link, query).map(Output::Found),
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
                if redacted(message) {
                    return Err(Failure::Denied);
                }
                let detail = if string(message, "type") == Some("questionnaire")
                    && let Some(payload) = message.get("payload")
                    && let (Some(title), Some(question)) = (
                        string(payload, "title").filter(|s| !s.is_empty()),
                        string(payload, "question").filter(|s| !s.is_empty()),
                    ) {
                    format!("{title} — {question}")
                } else {
                    display(message).into()
                };
                Ok(Output::Detail(detail))
            }
        }
    }
}

pub type Reply = Sender<Result<Output, Failure>>;

#[derive(Default)]
pub struct Reader {
    pub(crate) controls: crate::threads::Panel,
    scrolled_up: bool,
    matched: Option<String>,
    thread: Option<String>,
    pub(crate) recent: Vec<crate::ordering::Item>,
    pub(crate) ordering: crate::ordering::List,
    page: Option<Page>,
    detail: Option<(String, String)>,
    pub(crate) pending: Option<(Query, Receiver<Result<Output, Failure>>)>,
    queued: Option<Query>,
    next: Option<Instant>,
    failures: u32,
    notice: Option<&'static str>,
}

impl Reader {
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
            thread: self.reader.thread.take(),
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

    fn read(&mut self, query: Query) {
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
                    Some(INVALID | POSITION_UNCONFIRMED | "Workspace access unavailable.")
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
                (_, Ok(Output::Recent(recent))) => {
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
                    match &mode {
                        Window::Match(id) => {
                            reader.matched = Some(id.clone());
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
                    if let Some((id, _)) = &reader.detail {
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
                (Query::Detail(_, id), Ok(Output::Detail(body))) => {
                    let opening = reader.detail.is_none();
                    reader.detail = Some((id, body));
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
                return false;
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
        false
    }
}

pub fn button(key: impl Into<String>, label: &str) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .px(10.)
        .py(7.)
        .radius(6.)
        .fill(Color::srgb(0xe9e5dc))
        .child(text(label.to_owned()).color(Color::srgb(INK)).wrap())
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
                    .grow(1.)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(list),
            );
    };

    base = base.child(
        button("recent", "All conversations").on_press(|s: &mut State| {
            s.find = Default::default();
            s.navigate(Query::Recent);
        }),
    );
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
    for message in page.rows.iter().rev() {
        let id = string(message, "id").unwrap();
        let mut item = col()
            .key(format!("message-{id}"))
            .w_full()
            .gap(4.)
            .child(
                text(
                    string(message, "authorName")
                        .unwrap_or("Unknown author")
                        .to_owned(),
                )
                .font(TextStyle::new(13., 650.))
                .color(Color::srgb(MUTED))
                .wrap(),
            )
            .child(
                text(display(message).to_owned())
                    .key(format!("body-{id}"))
                    .selectable(true)
                    .w_full()
                    .wrap()
                    .color(Color::srgb(INK)),
            );
        if reader.matched.as_deref() == Some(id) {
            item = item.fill(Color::srgb(0xffedb4));
        }
        if expandable(message) {
            let query = Query::Detail(string(message, "threadId").unwrap().into(), id.into());
            item = item.child(
                button(format!("detail-{id}"), "Read full message")
                    .on_press(move |s: &mut State| s.read(query.clone())),
            );
        }
        list = list.child(crate::messages::controls(state, message, item));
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
    if let Some((id, body)) = &reader.detail {
        let focus = format!("detail-{id}");
        base = base
            .child(button("close-detail", "Close full message").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.reader.detail = None;
                    s.reader.queued = None;
                    if matches!(s.reader.pending, Some((Query::Detail(..), _))) {
                        s.reader.pending = None;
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
                            .selectable(true)
                            .wrap()
                            .color(Color::srgb(INK)),
                    ),
            );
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
            port: 1,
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
