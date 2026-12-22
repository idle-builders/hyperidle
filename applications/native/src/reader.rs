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
const RECENT: usize = 30;
const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const INVALID: &str = "Unexpected workspace response.";

fn string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field)?.as_str()
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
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
    if string(row, "type") != Some("plain") {
        return "Unsupported message";
    }
    let Some(payload) = row.get("payload") else {
        return "Message unavailable";
    };
    match string(payload, "format") {
        Some("html") => "HTML message",
        None | Some("markdown") => string(payload, "text").unwrap_or("Message unavailable"),
        Some(_) => "Unsupported message",
    }
}

fn expandable(row: &Value) -> bool {
    string(row, "type") == Some("plain")
        && !redacted(row)
        && row.get("truncated").and_then(Value::as_bool) == Some(true)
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

#[derive(Clone)]
pub enum Window {
    Latest,
    Before(Cursor),
    After(Cursor),
    Refresh {
        anchor: String,
        neighbor: Option<String>,
        ceiling: Cursor,
    },
}

#[derive(Clone)]
pub enum Query {
    Recent,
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

fn post(client: &Client, link: &Connection, path: &str, body: Value) -> Result<Value, Failure> {
    let request = Request::post(format!("http://127.0.0.1:{}{}", link.port, path))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| Failure::Other)?;
    let status = response.status();
    if matches!(status, 401 | 403 | 404) {
        return Err(Failure::Denied);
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
        Some("not_found" | "no_person") => Failure::Denied,
        Some("message_too_large") => Failure::TooLarge,
        _ => Failure::Other,
    })
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Recent(Vec<(String, String)>),
    Page(Page),
    Detail(String),
}

impl Query {
    pub fn load(&self, client: &Client, link: &Connection) -> Result<Output, Failure> {
        match self {
            Self::Recent => {
                let data = post(
                    client,
                    link,
                    "/api/actions/search_threads",
                    object([("mine", true.into()), ("limit", (RECENT as u64).into())]),
                )?;
                let threads = data
                    .as_array()
                    .ok_or(Failure::Other)?
                    .iter()
                    .take(RECENT)
                    .map(|thread| {
                        Some((
                            string(thread, "id")?.into(),
                            string(thread, "computedTitle")?.into(),
                        ))
                    })
                    .collect::<Option<_>>()
                    .ok_or(Failure::Other)?;
                Ok(Output::Recent(threads))
            }
            Self::Window(id, window) => {
                let mut fields = vec![
                    ("id".into(), id.as_str().into()),
                    ("limit".into(), (LIMIT as u64).into()),
                ];
                let selector = match window {
                    Window::Latest => None,
                    Window::Before(cursor) => Some(("before", cursor.json())),
                    Window::After(cursor) => Some(("after", cursor.json())),
                    Window::Refresh { anchor, .. } => Some(("around", anchor.as_str().into())),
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
                Ok(Output::Detail(display(message).into()))
            }
        }
    }
}

pub type Reply = Sender<Result<Output, Failure>>;

#[derive(Default)]
pub struct Reader {
    thread: Option<String>,
    recent: Vec<(String, String)>,
    page: Option<Page>,
    detail: Option<(String, String)>,
    pending: Option<(Query, Receiver<Result<Output, Failure>>)>,
    queued: Option<Query>,
    next: Option<Instant>,
    failures: u32,
    notice: Option<&'static str>,
}

impl State {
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

    fn navigate(&mut self, query: Query) {
        self.reader = Reader::default();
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
            let reader = &mut self.reader;
            reader.failures = if result.is_ok() {
                0
            } else {
                (reader.failures + 1).min(4)
            };
            reader.next =
                Some(Instant::now() + Duration::from_secs((2 << reader.failures).min(30)));
            if result.is_ok() && reader.notice == Some(INVALID) {
                reader.notice = None;
            }
            match (query, result) {
                (_, Ok(Output::Recent(recent))) => {
                    reader.recent = recent;
                }
                (Query::Window(_, mode), Ok(Output::Page(page))) => {
                    if !matches!(mode, Window::Refresh { .. }) {
                        tx.scroll_to_bottom("messages");
                    }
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
                (Query::Recent, Err(Failure::Denied)) => {
                    reader.recent.clear();
                    reader.notice = Some("Workspace access unavailable.");
                }
                (_, Err(Failure::Denied)) => {
                    self.reader = Reader {
                        notice: Some("Conversation unavailable."),
                        ..Reader::default()
                    };
                    self.read(Query::Recent);
                    return true;
                }
                (Query::Detail(_, _), Err(Failure::TooLarge)) => {
                    reader.detail = None;
                    reader.notice = Some("This message is too large to open.");
                }
                (_, _) => {
                    reader.page = None;
                    reader.detail = None;
                    reader.recent.clear();
                    reader.notice = Some(INVALID);
                }
            }
            if let Some(query) = self.reader.queued.take() {
                self.read(query);
            }
            return true;
        }
        if self.reader.pending.is_none()
            && self.reader.next.is_none_or(|next| Instant::now() >= next)
        {
            let query = match (&self.reader.thread, &self.reader.page) {
                (Some(id), page) => {
                    let mode = page
                        .as_ref()
                        .and_then(|p| {
                            let ceiling = Cursor::parse(p.rows.first()?)?;
                            let index = (LIMIT / 2 - 1).min(p.rows.len() - 1);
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

fn button(key: impl Into<String>, label: &str) -> El {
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
    let reader = &state.reader;
    let mut base = base;
    if let Some(notice) = reader.notice {
        base = base.child(text(notice).color(Color::srgb(MUTED)).wrap());
    }
    let Some(id) = reader.thread.as_ref() else {
        let mut list = col().gap(7.).w_full();
        for (id, title) in &reader.recent {
            let id = id.clone();
            list = list.child(button(format!("thread-{id}"), title).on_press(
                move |s: &mut State| s.navigate(Query::Window(id.clone(), Window::Latest)),
            ));
        }
        if reader.recent.is_empty() && reader.notice.is_none() {
            let label = if reader.next.is_none() {
                "Loading conversations…"
            } else {
                "No recent conversations"
            };
            list = list.child(text(label).color(Color::srgb(MUTED)));
        }
        return base
            .child(
                text("Recent conversations")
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
        button("recent", "All conversations").on_press(|s: &mut State| s.navigate(Query::Recent)),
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

    let mut controls = row().gap(8.);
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
        if expandable(message) {
            let query = Query::Detail(string(message, "threadId").unwrap().into(), id.into());
            item = item.child(
                button(format!("detail-{id}"), "Read full message")
                    .on_press(move |s: &mut State| s.read(query.clone())),
            );
        }
        list = list.child(item);
    }
    let timeline = col()
        .key("messages")
        .grow(1.)
        .shrink()
        .w_full()
        .scroll(ScrollSpec::stick_bottom())
        .scroll_anchor()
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
    base
}

#[cfg(test)]
#[test]
fn select_during_refresh() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
    let page = Page::parse(json(r#"{"thread":{"id":"t","computedTitle":"Thread"},"rows":[{"id":"m","threadId":"t","createdAt":"now","type":"plain","payload":{"text":"Read this sentence with care."}}]}"#).unwrap(),"t").unwrap();
    let state = State {
        profile: Default::default(),
        status: Err(""),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: None,
        updates: None,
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
