use crate::design::controls::{Css, button};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const ERROR: &str = "Inbox unavailable. Refresh to check current state.";

const EVENTS: &[(&str, &str)] = &[
    ("task.created", "A task is created"),
    ("task.changed", "A task changes"),
    ("thread.created", "A conversation starts"),
    ("thread.message", "A message is posted"),
    ("thread.changed", "A conversation changes"),
    ("document.created", "A document is created"),
    ("document.changed", "A document changes"),
    ("user.created", "Someone joins"),
    ("user.changed", "A profile changes"),
    ("review.raised_for_me", "Someone asks for my review"),
    ("mention.of_me", "Someone mentions me"),
    (
        "started.done_or_stuck",
        "Work I started finishes or gets stuck",
    ),
    ("followed.changed", "Something I follow changes"),
];
fn event_label(event: &str) -> &str {
    EVENTS
        .iter()
        .find_map(|(key, label)| (*key == event).then_some(*label))
        .unwrap_or(event)
}
impl InboxData {
    fn general(&self, event: &str) -> Option<&Follow> {
        self.follows
            .iter()
            .find(|f| f.object_id.is_none() && f.event.as_deref() == Some(event))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Thread {
        id: String,
        message_id: Option<String>,
    },
    Task(String),
    Document(String),
    Unsupported {
        object: String,
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    id: String,
    summary: String,
    created_at: String,
    read: bool,
    source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    id: String,
    event: Option<String>,
    object_id: Option<String>,
    paused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxData {
    notifications: Vec<Notification>,
    follows: Vec<Follow>,
}

fn non_empty<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    string(value, field)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn optional_non_empty(value: &Value, field: &str) -> navigation::Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Err(ERROR)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(_) => Err(ERROR),
    }
}

fn notification_summary(change: &Value, object_kind: &str, kind: &str) -> String {
    let after = change.get("after");
    match (object_kind, kind) {
        ("thread", _) if after.and_then(|v| string(v, "type")) == Some("review") => {
            "Review raised".into()
        }
        ("thread", _) if after.and_then(|v| string(v, "type")) == Some("questionnaire") => {
            "Question asked".into()
        }
        ("thread", "message") => "Conversation message".into(),
        ("thread", "created") => "New conversation".into(),
        ("thread", _) => "Conversation updated".into(),
        ("task", _) if after.and_then(|v| string(v, "state")) == Some("done") => "Task done".into(),
        ("task", _) if after.and_then(|v| string(v, "state")) == Some("blocked") => {
            "Task stuck".into()
        }
        ("task", "created") => "New task".into(),
        ("task", _) => "Task updated".into(),
        ("document", "created") => "New document".into(),
        ("document", _) => "Document updated".into(),
        ("user", _) => "Person updated".into(),
        _ => format!("{object_kind} · {kind}"),
    }
}

impl InboxData {
    // Returns the notifications whose titles could not be read.
    fn load_titles(&mut self, c: &Client, s: &Session) -> HashSet<String> {
        let mut unread = HashSet::new();
        for (path, key, missing) in [
            ("search_tasks", "title", "Task unavailable"),
            ("search_documents", "title", "Document unavailable"),
            (
                "search_threads",
                "computedTitle",
                "Conversation unavailable",
            ),
        ] {
            let mut grouped = std::collections::HashMap::<String, Vec<usize>>::new();
            let mut ids = Vec::new();
            for (i, row) in self.notifications.iter().enumerate() {
                let id = match (path, &row.source) {
                    ("search_tasks", Some(Source::Task(id)))
                    | ("search_documents", Some(Source::Document(id)))
                    | ("search_threads", Some(Source::Thread { id, .. })) => id,
                    _ => continue,
                };
                let group = grouped.entry(id.clone()).or_default();
                if group.is_empty() {
                    ids.push(Value::String(id.clone()));
                }
                group.push(i);
            }
            for chunk in ids.chunks(50) {
                let data = crate::reader::post_with_header(
                    c,
                    &s.link,
                    &format!("/api/actions/{path}"),
                    object([("ids", Value::Array(chunk.to_vec()))]),
                    (path == "search_documents").then_some(("X-HyperIdle-Document-View", "titles")),
                );
                let failed = matches!(data, Err(crate::reader::Failure::Other));
                let data = data.ok();
                for id in chunk {
                    let Some(id) = id.as_str() else { continue };
                    let title = data
                        .as_ref()
                        .and_then(Value::as_array)
                        .and_then(|rows| {
                            rows.iter().find(|row| {
                                string(row, "id") == Some(id)
                                    && matches!(row.get("deletedAt"), None | Some(Value::Null))
                            })
                        })
                        .and_then(|row| non_empty(row, key))
                        .unwrap_or(missing);
                    for &i in &grouped[id] {
                        let row = &mut self.notifications[i];
                        row.summary = format!("{title} · {}", row.summary);
                        if failed {
                            unread.insert(row.id.clone());
                        }
                    }
                }
            }
        }
        unread
    }
    fn parse(data: &Value, expected_user: &str) -> navigation::Result<Self> {
        if data.get("user").and_then(|u| string(u, "id")) != Some(expected_user) {
            return Err(ERROR);
        }
        let inbox_rows = data.get("inbox").and_then(Value::as_array).ok_or(ERROR)?;
        let follow_rows = data.get("follows").and_then(Value::as_array).ok_or(ERROR)?;

        let mut seen_notifications = HashSet::new();
        let mut notifications = Vec::with_capacity(inbox_rows.len());
        for row in inbox_rows {
            let id = non_empty(row, "id").ok_or(ERROR)?;
            if !seen_notifications.insert(id) {
                return Err(ERROR);
            }
            let read = optional_non_empty(row, "readAt")?.is_some();
            let created_at = string(row, "createdAt").unwrap_or("").trim().to_owned();
            let reason = non_empty(row, "reason").unwrap_or("Notification");
            let (summary, source) = match row.get("change") {
                None | Some(Value::Null) => (reason.to_owned(), None),
                Some(change @ Value::Object(_)) => {
                    let object_kind = non_empty(change, "object").ok_or(ERROR)?;
                    let object_id = non_empty(change, "objectId").ok_or(ERROR)?;
                    let kind = non_empty(change, "kind").unwrap_or(reason);
                    let summary = notification_summary(change, object_kind, kind);
                    let source = if object_kind == "thread" {
                        let message_id = change
                            .get("after")
                            .and_then(|after| non_empty(after, "messageId"))
                            .map(str::to_owned);
                        Source::Thread {
                            id: object_id.to_owned(),
                            message_id,
                        }
                    } else if object_kind == "task" {
                        Source::Task(object_id.to_owned())
                    } else if object_kind == "document" {
                        Source::Document(object_id.to_owned())
                    } else {
                        Source::Unsupported {
                            object: object_kind.to_owned(),
                            id: object_id.to_owned(),
                        }
                    };
                    (summary, Some(source))
                }
                Some(_) => return Err(ERROR),
            };
            notifications.push(Notification {
                id: id.to_owned(),
                summary,
                created_at,
                read,
                source,
            });
        }

        let mut seen_follows = HashSet::new();
        let mut follows = Vec::with_capacity(follow_rows.len());
        for row in follow_rows {
            let id = non_empty(row, "id").ok_or(ERROR)?;
            if !seen_follows.insert(id) {
                return Err(ERROR);
            }
            let paused = row.get("paused").and_then(Value::as_bool).ok_or(ERROR)?;
            let event = optional_non_empty(row, "event")?;
            let object_id = optional_non_empty(row, "objectId")?;
            follows.push(Follow {
                id: id.to_owned(),
                event,
                object_id,
                paused,
            });
        }

        Ok(Self {
            notifications,
            follows,
        })
    }
}

#[derive(Default)]
pub struct Panel {
    quiet: navigation::Quiet<(InboxData, HashSet<String>)>,
    pending: Option<Pending<InboxData>>,
    data: Option<InboxData>,
    notice: Option<&'static str>,
    restore_focus: Option<String>,
}

pub struct Load;

impl Request for Load {
    type Output = InboxData;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<InboxData> {
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", session.user.clone().into())]),
        )
        .map_err(|_| ERROR)?;
        InboxData::parse(&data, &session.user)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mutation {
    MarkRead(Vec<String>),
    AddFollow(&'static str),
    SetFollowPaused { id: String, paused: bool },
}

pub struct Update(pub Mutation);

impl Request for Update {
    type Output = InboxData;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<InboxData> {
        self.run_verified(client, session, &|| true)
    }

    fn run_verified(
        self,
        client: &Client,
        session: &Session,
        verified: &dyn Fn() -> bool,
    ) -> navigation::Result<InboxData> {
        let mut added = None;
        let body = match self.0 {
            Mutation::AddFollow(event) => {
                // The server accepts duplicates, and this follow may have been added elsewhere.
                let current = Load.run(client, session)?;
                if current.general(event).is_some() {
                    crate::transport::settled();
                    return Ok(current);
                }
                if !verified() {
                    return Err(ERROR);
                }
                added = Some(event);
                object([
                    ("id", session.user.clone().into()),
                    (
                        "follows",
                        object([("add", Value::Array(vec![object([("event", event.into())])]))]),
                    ),
                ])
            }
            Mutation::MarkRead(ids) => {
                if ids.is_empty() || ids.iter().any(|id| id.trim().is_empty()) {
                    return Err(ERROR);
                }
                object([
                    ("id", session.user.clone().into()),
                    (
                        "inbox",
                        object([(
                            "read",
                            Value::Array(ids.into_iter().map(Into::into).collect()),
                        )]),
                    ),
                ])
            }
            Mutation::SetFollowPaused { id, paused } => {
                if id.trim().is_empty() {
                    return Err(ERROR);
                }
                object([
                    ("id", session.user.clone().into()),
                    (
                        "follows",
                        object([(
                            "change",
                            Value::Array(vec![object([
                                ("id", id.into()),
                                ("paused", paused.into()),
                            ])]),
                        )]),
                    ),
                ])
            }
        };
        post(client, &session.link, "/api/actions/edit_user", body).map_err(|_| ERROR)?;
        let data = Load.run(client, session)?;
        if added.is_some_and(|event| data.general(event).is_none()) {
            return Err(ERROR);
        }
        Ok(data)
    }
}

struct DisplayInbox(Option<Mutation>);
impl Request for DisplayInbox {
    type Output = InboxData;
    fn writes(&self) -> bool {
        self.0.is_some()
    }
    fn run(self, c: &Client, s: &Session) -> navigation::Result<InboxData> {
        self.run_verified(c, s, &|| true)
    }
    fn run_verified(
        self,
        c: &Client,
        s: &Session,
        verified: &dyn Fn() -> bool,
    ) -> navigation::Result<InboxData> {
        let mut data = match self.0 {
            Some(m) => Update(m).run_verified(c, s, verified)?,
            None => Load.run(c, s)?,
        };
        data.load_titles(c, s);
        Ok(data)
    }
}

struct Refresh;
impl Request for Refresh {
    type Output = (InboxData, HashSet<String>);
    fn run(self, c: &Client, s: &Session) -> navigation::Result<Self::Output> {
        let mut data = Load.run(c, s)?;
        let unread = data.load_titles(c, s);
        Ok((data, unread))
    }
}

impl Panel {
    pub(crate) fn cancel_refresh(&mut self) {
        self.quiet = Default::default();
    }
}
impl State {
    pub(crate) fn refresh_visible_inbox(&mut self, tx: &mut Tx) -> bool {
        let p = &mut self.navigation.inbox;
        if p.pending.is_some() || p.data.is_none() {
            p.cancel_refresh();
            return false;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let Some(Ok((mut data, unread))) = p.quiet.poll(
            std::time::Instant::now(),
            commands,
            session,
            || Refresh,
            |d| tx.wake_after(d),
        ) else {
            return false;
        };
        // A title that could not be read keeps the one already shown.
        for row in data.notifications.iter_mut() {
            if unread.contains(&row.id)
                && let Some(old) = p.data.as_ref().and_then(|d| {
                    d.notifications
                        .iter()
                        .find(|o| o.id == row.id && o.source == row.source)
                })
            {
                row.summary.clone_from(&old.summary);
            }
        }
        if p.data.as_ref() == Some(&data) {
            return false;
        }
        if tx.focused().is_some_and(|key| {
            data.notifications
                .iter()
                .any(|row| row.read && key.strip_prefix("read-") == Some(row.id.as_str()))
        }) {
            tx.focus("inbox-back", false);
        }
        p.data = Some(data);
        true
    }
}

impl State {
    pub fn refresh_inbox(&mut self) {
        self.inbox_request(None, None, None);
    }

    pub(crate) fn refresh_inbox_focus(&mut self, key: String) {
        self.inbox_request(None, Some(key), None);
    }

    fn inbox_request(
        &mut self,
        update: Option<Mutation>,
        restore_focus: Option<String>,
        tx: Option<&mut Tx>,
    ) {
        if self.navigation.destination != Destination::Inbox {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            if let Some(tx) = tx {
                tx.clear_text_selection();
            }
            return;
        }
        let panel = &mut self.navigation.inbox;
        if panel.pending.is_some() {
            return;
        }
        panel.cancel_refresh();
        panel.data = None;
        panel.notice = None;
        panel.restore_focus = restore_focus;
        if let Some(tx) = tx {
            tx.focus("inbox-back", false);
        }
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            panel.pending = navigation::dispatch(commands, session, DisplayInbox(update));
        }
        if panel.pending.is_none() {
            panel.restore_focus = None;
            panel.notice = Some(ERROR);
        }
    }

    pub fn mark_all_inbox_read(&mut self, tx: &mut Tx) {
        let Some(data) = &self.navigation.inbox.data else {
            return;
        };
        let ids: Vec<String> = data
            .notifications
            .iter()
            .filter(|row| !row.read)
            .map(|row| row.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        self.inbox_request(Some(Mutation::MarkRead(ids)), None, Some(tx));
    }

    pub fn open_inbox_source(
        &mut self,
        thread_id: String,
        message_id: Option<String>,
        tx: &mut Tx,
    ) {
        if self.navigation.destination != Destination::Inbox {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if self.navigation.inbox.pending.is_some() {
            return;
        }
        self.navigation.reset();
        self.find.clear_return();
        tx.clear_text_selection();
        let window = match message_id {
            Some(id) => crate::reader::Window::Match(id),
            None => crate::reader::Window::Latest,
        };
        self.navigate(crate::reader::Query::Window(thread_id, window));
        tx.focus("recent", false);
    }

    fn open_inbox_object(&mut self, source: Source, key: String, tx: &mut Tx) {
        if self.navigation.destination != Destination::Inbox {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if self.navigation.inbox.pending.is_some() {
            return;
        }
        let opened = match source {
            Source::Task(id) => self.open_source_work(id, tx),
            Source::Document(id) => self.open_source_document(id, tx),
            _ => false,
        };
        if opened {
            self.navigation.inbox_return = Some(key);
        }
    }

    pub fn poll_inbox(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::Inbox {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let Some(result) = Pending::poll(&mut self.navigation.inbox.pending, ERROR) else {
            return false;
        };
        let restore = self.navigation.inbox.restore_focus.take();
        match result {
            Ok(data) => {
                let restore = restore.map(|key| {
                    key.strip_prefix("follow-add-")
                        .and_then(|event| data.general(event))
                        .map(|f| format!("follow-{}", f.id))
                        .unwrap_or(key)
                });
                let focus_target = restore.filter(|key| {
                    data.notifications.iter().any(|item| {
                        !matches!(item.source, None | Some(Source::Unsupported { .. }))
                            && key == &format!("source-{}", item.id)
                    }) || key == "inbox-refresh"
                        || data
                            .follows
                            .iter()
                            .any(|follow| key == &format!("follow-{}", follow.id))
                });
                self.navigation.inbox.data = Some(data);
                self.navigation.inbox.notice = None;
                if let Some(key) = focus_target {
                    tx.focus(key.clone(), false);
                    tx.scroll_into_view(key);
                }
            }
            Err(error) => {
                self.navigation.inbox.data = None;
                self.navigation.inbox.notice = Some(error);
                if restore.as_deref() == Some("inbox-refresh") {
                    tx.focus("inbox-refresh", false);
                }
            }
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.inbox;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let busy = panel.pending.is_some();
    let has_unread = panel
        .data
        .as_ref()
        .is_some_and(|data| data.notifications.iter().any(|row| !row.read));

    let mut controls = row()
        .gap(8.)
        .child(button("inbox-back", "Back").on_press(State::close_screen))
        .child(
            button("inbox-refresh", "Refresh")
                .off(busy)
                .focusable(!busy)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.inbox_request(None, Some("inbox-refresh".into()), Some(tx));
                }),
        );
    if has_unread {
        controls = controls.child(
            button("inbox-mark-all-read", "Mark all read")
                .off(busy)
                .focusable(!busy)
                .on_press(State::mark_all_inbox_read),
        );
    }

    let mut content = col().gap(8.).w_full();
    if let Some(message) = panel.notice {
        content = content.child(text(message).key("inbox-notice").color(muted).wrap());
    }
    if busy {
        content = content.child(text("Loading inbox…").color(muted));
    }
    if let Some(data) = &panel.data {
        if data.notifications.is_empty() {
            content = content.child(text("No notifications").color(muted));
        }
        for item in &data.notifications {
            let heading = if item.created_at.is_empty() {
                item.summary.clone()
            } else {
                format!("{} · {}", item.summary, item.created_at)
            };
            content = content.child(
                text(heading)
                    .key(format!("notification-{}", item.id))
                    .color(ink)
                    .wrap(),
            );
            match &item.source {
                Some(Source::Thread { id, message_id }) => {
                    let thread_id = id.clone();
                    let message_id = message_id.clone();
                    content = content.child(
                        button(format!("source-{}", item.id), "Open source")
                            .off(busy)
                            .focusable(!busy)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                s.open_inbox_source(thread_id.clone(), message_id.clone(), tx);
                            }),
                    );
                }
                Some(source @ (Source::Task(_) | Source::Document(_))) => {
                    let source = source.clone();
                    let key = format!("source-{}", item.id);
                    content = content.child(
                        button(key.clone(), "Open source")
                            .off(busy)
                            .focusable(!busy)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                s.open_inbox_object(source.clone(), key.clone(), tx);
                            }),
                    );
                }
                Some(Source::Unsupported { object, .. }) => {
                    content = content.child(
                        text(format!("Open source unavailable here for {object}."))
                            .key(format!("source-unsupported-{}", item.id))
                            .color(muted)
                            .wrap(),
                    );
                }
                None => {}
            }
            if !item.read {
                let id = item.id.clone();
                content = content.child(
                    button(format!("read-{}", item.id), "Mark read")
                        .off(busy)
                        .focusable(!busy)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.inbox_request(
                                Some(Mutation::MarkRead(vec![id.clone()])),
                                None,
                                Some(tx),
                            );
                        }),
                );
            } else {
                content = content.child(
                    text("Read")
                        .key(format!("read-done-{}", item.id))
                        .color(muted),
                );
            }
        }

        content = content.child(
            text("Follow preferences")
                .font(TextStyle::new(16., 600.))
                .color(ink),
        );
        if data.follows.is_empty() {
            content = content.child(text("No follow preferences").color(muted));
        }
        for follow in &data.follows {
            let paused = follow.paused;
            content = content.child(
                text(format!(
                    "{} · {} · {}",
                    follow.event.as_deref().map(event_label).unwrap_or("Follow"),
                    follow.object_id.as_deref().unwrap_or("All"),
                    if paused { "Paused" } else { "Active" }
                ))
                .key(format!("follow-row-{}", follow.id))
                .color(ink)
                .wrap(),
            );
            let id = follow.id.clone();
            let focus_key = format!("follow-{}", follow.id);
            content = content.child(
                button(focus_key.clone(), if paused { "Resume" } else { "Pause" })
                    .off(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.inbox_request(
                            Some(Mutation::SetFollowPaused {
                                id: id.clone(),
                                paused: !paused,
                            }),
                            Some(focus_key.clone()),
                            Some(tx),
                        );
                    }),
            );
        }
        for &(event, label) in EVENTS {
            if data.general(event).is_some() {
                continue;
            }
            let key = format!("follow-add-{event}");
            content = content.child(
                button(key.clone(), &format!("Notify me: {label}"))
                    .off(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.inbox_request(
                            Some(Mutation::AddFollow(event)),
                            Some(key.clone()),
                            Some(tx),
                        );
                    }),
            );
        }
    }

    base.on_key_preview(|s: &mut State, event, tx| {
        if event.key == Key::Escape && event.mods == Mods::default() {
            s.close_screen(tx);
            true
        } else {
            false
        }
    })
    .child(controls)
    .child(text("Inbox").font(TextStyle::new(19., 650.)).color(ink))
    .child(
        col()
            .key("inbox-scroll")
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(content),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, IDENTITY_CHANGED, Status, run},
        draft::{Record, new_key},
        local::Connection,
        reader::{Query, Window},
    };
    use rune::{Env, KeyEvent, Runtime};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        os::unix::{fs::DirBuilderExt, net::UnixListener},
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, Sender},
        },
        thread,
        time::Duration,
    };

    const OPEN_USER_PROOF: &str = r#"{
        "ok": true,
        "data": {
            "user": {
                "id": "20c0b9ec-457b-4965-93fc-ce57b78a2a22",
                "kind": "human",
                "name": "Ada",
                "role": "founder",
                "status": "active",
                "avatarUrl": null,
                "createdAt": "2026-12-23T10:21:36.245Z",
                "agentCategory": null,
                "ownerUserId": null,
                "health": null,
                "discipline": null,
                "what": null,
                "run": false,
                "program": null,
                "teams": [
                    {
                        "id": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
                        "name": "Harbor Studio",
                        "isGlobal": true,
                        "defaultRunnerId": "20c0b9ec-457b-4965-93fc-ce57b78a2a22"
                    }
                ],
                "edges": []
            },
            "documentIds": [],
            "follows": [
                {
                    "id": "1b7a6ff7-9d6e-4da9-b91f-abbc7a21342c",
                    "event": "review.raised_for_me",
                    "objectId": null,
                    "paused": false
                },
                {
                    "id": "6a75089d-0e18-4212-a1b7-5e35a03bf81b",
                    "event": "mention.of_me",
                    "objectId": null,
                    "paused": false
                },
                {
                    "id": "efbb681f-da9b-48ad-a51e-0ad4c862d860",
                    "event": "started.done_or_stuck",
                    "objectId": null,
                    "paused": false
                },
                {
                    "id": "2ed11823-8148-4b69-ae9e-b776474f485d",
                    "event": "followed.changed",
                    "objectId": null,
                    "paused": false
                },
                {
                    "id": "378abdd0-c976-4eaa-9161-6db66cabc1c6",
                    "event": "task.changed",
                    "objectId": "f2deda0d-c95d-40e2-8839-75597d55abc8",
                    "paused": false
                },
                {
                    "id": "b9734b00-4ff2-47cd-9afc-4ff051ee0806",
                    "event": "task.changed",
                    "objectId": "6fa87290-ed89-49fb-8fac-483a49ff4520",
                    "paused": false
                },
                {
                    "id": "52354766-2575-445c-883c-56ebd6195992",
                    "event": "task.changed",
                    "objectId": "94878ae9-5ad0-45e7-9817-e1f7cff450e2",
                    "paused": false
                }
            ],
            "inbox": []
        }
    }"#;

    fn session(workspace: &str, user: &str, port: u16) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(port),
                key: "secret".into(),
            },
            user: user.into(),
        }
    }

    fn state_with(
        profile: PathBuf,
        status: Status,
        commands: Sender<Command>,
        reader: crate::reader::Reader,
    ) -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            messages: Default::default(),
            profile,
            status,
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: Some(commands),
            reader,
            find: Default::default(),
            conversation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            delivery: None,
            updates: None,
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    pub(crate) fn read_http(socket: &mut std::net::TcpStream) -> String {
        let mut request = Vec::new();
        loop {
            let mut bytes = [0; 4096];
            let n = socket.read(&mut bytes).unwrap();
            assert!(n > 0);
            request.extend_from_slice(&bytes[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(request).unwrap()
    }

    fn write_http(socket: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn client() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }

    #[test]
    fn current_titles_are_batched_and_scoped_by_kind() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("ws", "me", listener.local_addr().unwrap().port());
        let srv = thread::spawn(move || {
            for (path, ids, data) in [
                (
                    "search_tasks",
                    r#"["a","b","gone"]"#,
                    r#"[{"id":"b","title":"Second"},{"id":"a","title":"First"}]"#,
                ),
                ("search_documents", r#"["a"]"#, "[]"),
                (
                    "search_threads",
                    r#"["a"]"#,
                    r#"[{"id":"a","computedTitle":"Chat"}]"#,
                ),
            ] {
                let mut socket = listener.accept().unwrap().0;
                let req = read_http(&mut socket);
                assert_eq!(
                    req.contains("X-HyperIdle-Document-View: titles\r\n"),
                    path == "search_documents"
                );
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} "))
                        && req.ends_with(&format!(r#"{{"ids":{ids}}}"#)),
                    "{req}"
                );
                write_http(
                    &mut socket,
                    "200 OK",
                    &format!(r#"{{"ok":true,"data":{data}}}"#),
                );
            }
        });
        let sources = [
            Source::Task("a".into()),
            Source::Task("b".into()),
            Source::Task("a".into()),
            Source::Task("gone".into()),
            Source::Document("a".into()),
            Source::Thread {
                id: "a".into(),
                message_id: None,
            },
        ];
        let mut data = InboxData {
            notifications: sources
                .into_iter()
                .enumerate()
                .map(|(n, source)| Notification {
                    id: n.to_string(),
                    summary: "Changed".into(),
                    created_at: String::new(),
                    read: false,
                    source: Some(source),
                })
                .collect(),
            follows: vec![],
        };
        data.load_titles(&client(), &session);
        srv.join().unwrap();
        for (row, title) in data.notifications.iter().zip([
            "First",
            "Second",
            "First",
            "Task unavailable",
            "Document unavailable",
            "Chat",
        ]) {
            assert_eq!(row.summary, format!("{title} · Changed"));
        }
    }

    #[test]
    fn rendered_titles_keep_reason_time_and_actions_and_never_outlive_a_reload() {
        const TASKS: &str = "search_tasks";
        const DOCS: &str = "search_documents";
        const THREADS: &str = "search_threads";
        let row = |id: &str, object: &str, source: &str, kind: &str, after: &str| {
            format!(
                r#"{{"id":"{id}","reason":"follow","change":{{"object":"{object}","objectId":"{source}","kind":"{kind}","after":{after}}},"createdAt":"time-{id}","readAt":null}}"#
            )
        };
        let inbox = format!(
            r#"{{"user":{{"id":"me"}},"inbox":[{}],"follows":[]}}"#,
            [
                row("n1", "task", "a", "changed", r#"{"state":"done"}"#),
                row("n2", "task", "b", "changed", r#"{"state":"blocked"}"#),
                row("n3", "document", "a", "changed", "{}"),
                row("n4", "thread", "a", "message", "{}"),
            ]
            .join(",")
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("ws", "me", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let ok = "200 OK";
            let down = "500 Internal Server Error";
            for titles in [
                [
                    (
                        TASKS,
                        ok,
                        r#"[{"id":"b","title":"Fix login"},{"id":"a","title":"Ship app"}]"#,
                    ),
                    (DOCS, ok, r#"[{"id":"a","title":"Launch plan"}]"#),
                    (THREADS, ok, r#"[{"id":"a","computedTitle":"Team chat"}]"#),
                ],
                // Task a was deleted, document titles fail, and the conversation was renamed.
                [
                    (TASKS, ok, r#"[{"id":"b","title":"Fix login"}]"#),
                    (DOCS, down, "null"),
                    (
                        THREADS,
                        ok,
                        r#"[{"id":"a","computedTitle":"Renamed chat"}]"#,
                    ),
                ],
                // The account changes while these titles load.
                [
                    (TASKS, ok, r#"[{"id":"a","title":"Private title"}]"#),
                    (DOCS, ok, "[]"),
                    (THREADS, ok, "[]"),
                ],
            ] {
                for (path, status, data) in [("open_user", ok, inbox.as_str())]
                    .into_iter()
                    .chain(titles)
                {
                    let mut socket = listener.accept().unwrap().0;
                    let request = read_http(&mut socket);
                    assert!(
                        request.starts_with(&format!("POST /api/actions/{path} ")),
                        "{request}"
                    );
                    assert!(request.to_lowercase().contains("x-api-key: secret"));
                    let ok = status == ok;
                    write_http(
                        &mut socket,
                        status,
                        &format!(r#"{{"ok":{ok},"data":{data}}}"#),
                    );
                }
            }
        });

        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            PathBuf::new(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 900.), Env::new(false, 2.));
        let load = |rt: &mut Runtime<State>, verified: &dyn Fn() -> bool| {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client(), &session, verified);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1.);
        };
        let rows = |rt: &Runtime<State>| -> Vec<String> {
            rt.elements()
                .into_iter()
                .filter(|e| {
                    !e.exiting
                        && e.key
                            .as_deref()
                            .is_some_and(|k| k.starts_with("notification-"))
                })
                .map(|e| {
                    assert!(e.rect[2] > 0. && e.rect[3] > 0., "{:?}", e.rect);
                    e.text.unwrap()
                })
                .collect()
        };

        rt.update(|s, tx| s.open_inbox(tx));
        load(&mut rt, &|| true);
        assert_eq!(
            rows(&rt),
            [
                "Ship app · Task done · time-n1",
                "Fix login · Task stuck · time-n2",
                "Launch plan · Document updated · time-n3",
                "Team chat · Conversation message · time-n4",
            ]
        );

        rt.update(|s, _| s.refresh_inbox());
        rt.frame(1.);
        assert!(rows(&rt).is_empty());
        load(&mut rt, &|| true);
        assert_eq!(
            rows(&rt),
            [
                "Task unavailable · Task done · time-n1",
                "Fix login · Task stuck · time-n2",
                "Document unavailable · Document updated · time-n3",
                "Renamed chat · Conversation message · time-n4",
            ]
        );
        for key in ["source-n1", "read-n1", "source-n3", "read-n3"] {
            assert!(rt.find(key).is_some(), "{key}");
        }

        rt.update(|s, _| s.refresh_inbox());
        let checks = AtomicUsize::new(0);
        load(&mut rt, &|| checks.fetch_add(1, Ordering::SeqCst) == 0);
        server.join().unwrap();
        assert!(rows(&rt).is_empty());
        assert!(rt.state.navigation.inbox.data.is_none());
        assert!(rt.find("inbox-notice").is_some());
    }

    #[test]
    fn visible_inbox_refreshes_quietly_and_keeps_focus_and_known_titles() {
        let mut live = navigation::refresh_tests::Live::new();
        let row = |id: &str, read: &str| {
            format!(
                r#"{{"id":"{id}","reason":"follow","change":{{"object":"task","objectId":"task-{id}","kind":"changed","after":{{}}}},"createdAt":"{id}","readAt":{read}}}"#
            )
        };
        let inbox = |rows: &[String]| {
            format!(
                r#"{{"user":{{"id":"u"}},"inbox":[{}],"follows":[]}}"#,
                rows.join(",")
            )
        };
        let due = |live: &mut navigation::refresh_tests::Live| {
            live.rt.update(|s, _| s.navigation.inbox.quiet.make_due());
        };
        live.answer("open_user", &inbox(&[row("n1", "null")]));
        live.answer("search_tasks", r#"[{"id":"task-n1","title":"Ship"}]"#);
        live.rt.update(|s, tx| s.open_inbox(tx));
        live.settle();
        assert!(live.shows("Ship · Task updated · n1"));
        live.focus("source-n1");
        live.asked();

        // A new item arrives and an old one is renamed. One request, however many frames.
        live.answer(
            "open_user",
            &inbox(&[row("n2", "null"), row("n1", r#""read""#)]),
        );
        live.answer(
            "search_tasks",
            r#"[{"id":"task-n1","title":"Ship it"},{"id":"task-n2","title":"New"}]"#,
        );
        live.poll();
        assert_eq!(live.work(), 0, "too early");
        due(&mut live);
        live.poll();
        live.poll();
        assert!(!live.shows("Loading inbox…") && live.shows("Ship · Task updated · n1"));
        assert_eq!(live.work(), 1);
        assert!(live.poll());
        assert_eq!(live.asked(), ["open_user", "search_tasks"]);
        let rows: Vec<_> = live
            .shown()
            .into_iter()
            .filter(|t| t.contains("Task updated"))
            .collect();
        assert_eq!(
            rows,
            ["New · Task updated · n2", "Ship it · Task updated · n1"]
        );
        assert!(live.rt.find("read-n1").is_none() && live.rt.find("read-n2").is_some());
        assert_eq!(live.focused().as_deref(), Some("source-n1"));

        // Titles that fail to load do not replace the ones already shown.
        live.fail("search_tasks");
        due(&mut live);
        live.poll();
        live.work();
        assert!(!live.poll());
        assert!(live.shows("New · Task updated · n2"), "{:?}", live.shown());

        // Read elsewhere: focus must not slide onto a neighbouring action.
        live.focus("read-n2");
        live.answer(
            "open_user",
            &inbox(&[row("n2", r#""read""#), row("n1", r#""read""#)]),
        );
        due(&mut live);
        live.poll();
        live.work();
        live.poll();
        assert_eq!(live.focused().as_deref(), Some("inbox-back"));
        live.answer(
            "open_user",
            &inbox(&[row("n2", "null"), row("n1", r#""read""#)]),
        );
        due(&mut live);
        live.poll();
        live.work();
        live.poll();

        // A failed refresh keeps the screen.
        live.fail("open_user");
        due(&mut live);
        live.poll();
        assert_eq!(live.work(), 1);
        assert!(!live.poll());
        assert!(live.shows("New · Task updated · n2") && !live.shows(ERROR));

        // Hiding drops a refresh before it is sent, and none starts while hidden.
        live.asked();
        due(&mut live);
        live.poll();
        live.rt.update(|s, _| s.visibility(false));
        due(&mut live);
        live.poll_hidden();
        live.work();
        assert!(live.asked().is_empty());

        // A write drops a refresh read before it.
        due(&mut live);
        live.poll();
        live.click("read-n2");
        live.answer(
            "open_user",
            &inbox(&[row("n2", r#""read""#), row("n1", r#""read""#)]),
        );
        live.answer("edit_user", "{}");
        live.work();
        live.poll();
        assert_eq!(live.asked()[..2], ["edit_user", "open_user"]);
        assert!(live.rt.find("read-n2").is_none() && live.rt.find("read-done-n2").is_some());
    }

    #[test]
    fn rune_source_escape_denial_search_clear_and_identity() {
        let row = |o, id| {
            format!(
                r#"{{"ok":true,"data":{{"user":{{"id":"u"}},"inbox":[{{"id":"n","reason":"follow","change":{{"id":"c","object":"{o}","objectId":"{id}","kind":"changed","actor":"a","before":null,"after":{{"id":"wrong"}},"at":"t"}},"createdAt":"t","readAt":null}}],"follows":[]}}}}"#
            )
        };
        let src = |k| {
            let v = crate::local::json(&row(k, "x")).unwrap();
            let mut d = InboxData::parse(v.get("data").unwrap(), "u").unwrap();
            d.notifications.remove(0).source
        };
        assert_eq!(src("task"), Some(Source::Task("x".into())));
        assert_eq!(src("document"), Some(Source::Document("x".into())));
        let u_src = src("user");
        assert!(
            matches!(u_src, Some(Source::Unsupported { object, id }) if object == "user" && id == "x")
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (d, e) = (
                r#"{"ok":false,"problems":[{"code":"not_found","message":"no"}]}"#,
                "422 Unprocessable Entity",
            );
            for (p, exp, st, body) in [
                (
                    "open_user",
                    r#"{"id":"u"}"#,
                    "200 OK",
                    row("document", "d1"),
                ),
                ("search_documents", r#"{"ids":["d1"]}"#, e, d.into()),
                ("open_document", r#"{"id":"d1"}"#, e, d.into()),
                ("open_user", r#"{"id":"u"}"#, "200 OK", row("task", "t1")),
                ("search_tasks", r#"{"ids":["t1"]}"#, e, d.into()),
                ("open_task", r#"{"id":"t1"}"#, e, d.into()),
                ("open_user", r#"{"id":"u"}"#, "200 OK", row("user", "u2")),
            ] {
                let (mut s, _) = listener.accept().unwrap();
                let req = read_http(&mut s);
                assert!(req.starts_with(&format!("POST /api/actions/{p} ")) && req.ends_with(exp));
                write_http(&mut s, st, &body);
            }
        });
        let (tx_cmd, jobs) = mpsc::channel();
        let s0 = Ok(session("ws", "u", port));
        let st = state_with(PathBuf::new(), s0, tx_cmd, Default::default());
        let mut rt = Runtime::new(st, crate::view, (720., 580.), Env::new(false, 2.));
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client(), &sess, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        let key = |k| KeyEvent {
            key: k,
            mods: Mods::default(),
        };
        let esc = |rt: &mut Runtime<State>| {
            rt.key(key(Key::Escape));
            rt.frame(1. / 60.);
        };
        let doc = || Source::Document("d1".into());
        let task = || Source::Task("t1".into());

        // Denied Document -> knowledge-back focused (no empty notice), Escape reloads & restores source-n.
        rt.update(|s, tx| s.open_inbox(tx));
        step(&mut rt);
        rt.update(|s, tx| s.open_inbox_object(doc(), "source-n".into(), tx));
        assert!(!rt.state.find.can_go_back());
        step(&mut rt);
        let els = rt.elements();
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-back"));
        assert!(
            !els.iter()
                .any(|e| e.key.as_deref() == Some("knowledge-empty"))
        );
        esc(&mut rt);
        assert_eq!(rt.state.navigation.destination, Destination::Inbox);
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-back"));
        step(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("source-n"));

        // Denied Task -> Escape reloads; unsupported row keeps focus on inbox-back.
        rt.update(|s, tx| s.open_inbox_object(task(), "source-n".into(), tx));
        step(&mut rt);
        esc(&mut rt);
        step(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-back"));
        srv.join().unwrap();

        // Knowledge/Work search clears inbox_return; changed identity suspends on Escape or open without dispatching.
        rt.update(|s, tx| {
            s.open_inbox_object(doc(), "source-n".into(), tx);
            s.search_knowledge(tx);
        });
        assert!(rt.state.navigation.inbox_return.is_none());
        let prep = |rt: &mut Runtime<State>, open_task: bool| {
            rt.state.status = Ok(session("ws", "u", port));
            rt.update(|s, tx| {
                s.open_inbox(tx);
                s.navigation.inbox.pending = None;
                if open_task {
                    s.open_inbox_object(task(), "source-n".into(), tx);
                }
            });
            rt.frame(1. / 60.);
        };
        prep(&mut rt, true);
        rt.update(|_, tx| tx.focus("work-search", false));
        rt.frame(1. / 60.);
        let sp = key(Key::Text(" ".into()));
        rt.key(sp.clone());
        rt.key_up(sp);
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.inbox_return.is_none());

        for on_open in [false, true] {
            prep(&mut rt, !on_open);
            let _ = jobs.try_iter().count();
            rt.state.status = Ok(session("ws", "other", port));
            if on_open {
                rt.update(|s, tx| s.open_inbox_object(doc(), "source-n".into(), tx));
            } else {
                esc(&mut rt);
            }
            assert_eq!(rt.state.navigation.destination, Destination::Home);
            assert!(rt.state.navigation.inbox_return.is_none() && jobs.try_recv().is_err());
        }
    }

    #[test]
    fn load_decodes_open_user_proof_and_rejects_wrong_identity_or_malformed_rows() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (status, response) in [
                ("200 OK", OPEN_USER_PROOF),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"someone-else"},"inbox":[],"follows":[]}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22"},"inbox":null,"follows":[]}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22"},"inbox":[],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null}]}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22"},"inbox":[{"id":"   ","reason":"follow","createdAt":"2026-12-23T10:00:00.000Z","readAt":null}],"follows":[]}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22"},"inbox":[{"id":"n-1","reason":"follow","createdAt":"now","readAt":null},{"id":"n-1","reason":"follow","createdAt":"now","readAt":null}],"follows":[]}}"#,
                ),
                ("401 Unauthorized", ""),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let req = read_http(&mut socket);
                assert!(req.starts_with("POST /api/actions/open_user "));
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                assert!(
                    req.ends_with(r#"{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22"}"#),
                    "{req}"
                );
                write_http(&mut socket, status, response);
            }
        });
        let client = client();
        let s = session("w", "20c0b9ec-457b-4965-93fc-ce57b78a2a22", port);

        let loaded = Load.run(&client, &s).unwrap();
        assert!(loaded.notifications.is_empty());
        assert_eq!(loaded.follows.len(), 7);
        assert_eq!(
            loaded.follows[0],
            Follow {
                id: "1b7a6ff7-9d6e-4da9-b91f-abbc7a21342c".into(),
                event: Some("review.raised_for_me".into()),
                object_id: None,
                paused: false,
            }
        );
        assert_eq!(
            loaded.follows[4],
            Follow {
                id: "378abdd0-c976-4eaa-9161-6db66cabc1c6".into(),
                event: Some("task.changed".into()),
                object_id: Some("f2deda0d-c95d-40e2-8839-75597d55abc8".into()),
                paused: false,
            }
        );

        for _ in 0..6 {
            assert_eq!(Load.run(&client, &s), Err(ERROR));
        }
        server.join().unwrap();
    }

    #[test]
    fn update_uses_own_identity_for_mark_read_follow_toggle_and_fails_without_replaying() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = session("w", "me", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (path, expected, status, response) in [
                (
                    "edit_user",
                    r#"{"id":"me","inbox":{"read":["n-1"]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#,
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[{"id":"n-1","reason":"follow","createdAt":"2026-12-23T10:00:00.000Z","readAt":"2026-12-23T10:05:00.000Z"},{"id":"n-2","reason":"follow","createdAt":"2026-12-23T10:01:00.000Z","readAt":null}],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":false}]}}"#,
                ),
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"change":[{"id":"f-1","paused":true}]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#,
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":true}]}}"#,
                ),
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"change":[{"id":"f-1","paused":false}]}}"#,
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"unknown_follow","message":"No follow"}]}"#,
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":true}]}}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_http(&mut socket);
                assert!(request.starts_with(&format!("POST /api/actions/{path} ")));
                assert!(request.to_lowercase().contains("x-api-key: secret"));
                assert!(request.ends_with(expected), "{request}");
                write_http(&mut socket, status, response);
            }
        });
        let client = client();

        // Mark one notification read keeps the other unread after reload.
        let after_read = Update(Mutation::MarkRead(vec!["n-1".into()]))
            .run(&client, &s)
            .unwrap();
        assert_eq!(after_read.notifications.len(), 2);
        assert!(after_read.notifications[0].read);
        assert!(!after_read.notifications[1].read);

        // Pause follow persists and reloads paused=true.
        let after_pause = Update(Mutation::SetFollowPaused {
            id: "f-1".into(),
            paused: true,
        })
        .run(&client, &s)
        .unwrap();
        assert!(after_pause.follows[0].paused);

        // Failed edit_user returns ERROR without calling open_user; Load checks server truth without replaying write.
        assert_eq!(
            Update(Mutation::SetFollowPaused {
                id: "f-1".into(),
                paused: false,
            })
            .run(&client, &s),
            Err(ERROR)
        );
        let reloaded = Load.run(&client, &s).unwrap();
        assert!(reloaded.follows[0].paused);

        // Empty read list or blank follow id is refused before hitting network.
        assert_eq!(
            Update(Mutation::MarkRead(vec![])).run(&client, &s),
            Err(ERROR)
        );
        assert_eq!(
            Update(Mutation::SetFollowPaused {
                id: "   ".into(),
                paused: true,
            })
            .run(&client, &s),
            Err(ERROR)
        );

        server.join().unwrap();
    }

    #[test]
    fn add_general_preference_once_even_with_scoped_follow() {
        let (commands, jobs) = mpsc::channel();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("ws", "me", listener.local_addr().unwrap().port());
        let state = state_with(
            PathBuf::new(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (850., 1300.), Env::new(false, 2.));
        let server = thread::spawn(move || {
            for (path, expected, response) in [
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[],"follows":[{"id":"scoped","event":"document.created","objectId":"d","paused":false}]}}"#,
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[],"follows":[{"id":"scoped","event":"document.created","objectId":"d","paused":false}]}}"#,
                ),
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"add":[{"event":"document.created"}]}}"#,
                    r#"{"ok":true,"data":{}}"#,
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    r#"{"ok":true,"data":{"user":{"id":"me"},"inbox":[],"follows":[{"id":"scoped","event":"document.created","objectId":"d","paused":false},{"id":"all","event":"document.created","objectId":null,"paused":true}]}}"#,
                ),
            ] {
                let (mut sock, _) = listener.accept().unwrap();
                let req = read_http(&mut sock);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} "))
                        && req.ends_with(expected),
                    "{req}"
                );
                write_http(&mut sock, "200 OK", response);
            }
        });
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client(), &session, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1.);
        };
        rt.update(|s, tx| s.open_inbox(tx));
        step(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Notify me: A document is created"))
        );
        let (x, y) = rt.find("follow-add-document.created").unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
        }
        step(&mut rt);
        server.join().unwrap();
        assert!(jobs.try_recv().is_err());
        assert!(rt.find("follow-add-document.created").is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("follow-all"));
        for row in [
            "A document is created · All · Paused",
            "A document is created · d · Active",
        ] {
            assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(row)));
        }

        // Pressing an add button after the account changed closes Inbox without a request.
        rt.update(|_, tx| tx.focus("follow-add-document.changed", false));
        rt.frame(1. / 60.);
        rt.state.status = Ok(self::session("ws", "other", 1));
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(1. / 60.);
        assert!(jobs.try_recv().is_err());
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.inbox.data.is_none());
    }

    #[test]
    fn add_follow_rechecks_follows_and_identity_and_requires_confirmation() {
        let follows = |rows: &str| {
            format!(
                r#"{{"ok":true,"data":{{"user":{{"id":"me"}},"inbox":[],"follows":[{rows}]}}}}"#
            )
        };
        let general = r#"{"id":"all","event":"document.created","objectId":null,"paused":true}"#;
        let open = r#"{"id":"me"}"#;
        let add = r#"{"id":"me","follows":{"add":[{"event":"document.created"}]}}"#;
        let request = |verified: &dyn Fn() -> bool, replies: Vec<(&'static str, String)>| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let session = session("ws", "me", listener.local_addr().unwrap().port());
            let server = thread::spawn(move || {
                for (expected, response) in replies {
                    let (mut socket, _) = listener.accept().unwrap();
                    let request = read_http(&mut socket);
                    assert!(request.ends_with(expected), "{request}");
                    write_http(&mut socket, "200 OK", &response);
                }
            });
            let result = Update(Mutation::AddFollow("document.created")).run_verified(
                &client(),
                &session,
                verified,
            );
            server.join().unwrap();
            result
        };

        // Added elsewhere since this Inbox loaded: show it, never write a second one.
        let existing = request(&|| true, vec![(open, follows(general))]).unwrap();
        assert!(existing.general("document.created").unwrap().paused);

        // Account changed during the check: nothing is written.
        assert_eq!(request(&|| false, vec![(open, follows(""))]), Err(ERROR));

        // Accepted write that the reload does not show is not reported as added.
        assert_eq!(
            request(
                &|| true,
                vec![
                    (open, follows("")),
                    (add, r#"{"ok":true,"data":{}}"#.into()),
                    (open, follows("")),
                ],
            ),
            Err(ERROR)
        );
    }

    #[test]
    fn runtime_keyboard_mark_read_open_source_follow_toggle_and_failure_recovery() {
        let (commands, jobs) = mpsc::channel();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let initial_payload = r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[{"id":"n-1","reason":"follow","change":{"id":"c-1","object":"thread","objectId":"t-1","kind":"message","actor":"u-mira","before":null,"after":{"messageId":"m-42","type":"plain","payload":{"text":"Hi"}},"at":"2026-12-23T10:30:00.000Z"},"followId":"f-1","objectId":"t-1","createdAt":"2026-12-23T10:30:00.000Z","seenAt":null,"readAt":null},{"id":"n-2","reason":"follow","change":{"id":"c-2","object":"task","objectId":"task-1","kind":"changed","actor":"u-mira","before":{"state":"running"},"after":{"state":"done"},"at":"2026-12-23T10:31:00.000Z"},"followId":"f-2","objectId":"task-1","createdAt":"2026-12-23T10:31:00.000Z","seenAt":null,"readAt":null}],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":false},{"id":"f-2","event":"task.changed","objectId":"task-1","paused":true}]}}"#;
        let after_read_one = r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[{"id":"n-1","reason":"follow","change":{"id":"c-1","object":"thread","objectId":"t-1","kind":"message","actor":"u-mira","before":null,"after":{"messageId":"m-42","type":"plain","payload":{"text":"Hi"}},"at":"2026-12-23T10:30:00.000Z"},"followId":"f-1","objectId":"t-1","createdAt":"2026-12-23T10:30:00.000Z","seenAt":"2026-12-23T10:32:00.000Z","readAt":"2026-12-23T10:32:00.000Z"},{"id":"n-2","reason":"follow","change":{"id":"c-2","object":"task","objectId":"task-1","kind":"changed","actor":"u-mira","before":{"state":"running"},"after":{"state":"done"},"at":"2026-12-23T10:31:00.000Z"},"followId":"f-2","objectId":"task-1","createdAt":"2026-12-23T10:31:00.000Z","seenAt":null,"readAt":null}],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":false},{"id":"f-2","event":"task.changed","objectId":"task-1","paused":true}]}}"#;
        let after_read_all = r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[{"id":"n-1","reason":"follow","change":{"id":"c-1","object":"thread","objectId":"t-1","kind":"message","actor":"u-mira","before":null,"after":{"messageId":"m-42","type":"plain","payload":{"text":"Hi"}},"at":"2026-12-23T10:30:00.000Z"},"followId":"f-1","objectId":"t-1","createdAt":"2026-12-23T10:30:00.000Z","seenAt":"2026-12-23T10:32:00.000Z","readAt":"2026-12-23T10:32:00.000Z"},{"id":"n-2","reason":"follow","change":{"id":"c-2","object":"task","objectId":"task-1","kind":"changed","actor":"u-mira","before":{"state":"running"},"after":{"state":"done"},"at":"2026-12-23T10:31:00.000Z"},"followId":"f-2","objectId":"task-1","createdAt":"2026-12-23T10:31:00.000Z","seenAt":"2026-12-23T10:33:00.000Z","readAt":"2026-12-23T10:33:00.000Z"}],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":false},{"id":"f-2","event":"task.changed","objectId":"task-1","paused":true}]}}"#;
        let after_pause = r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[{"id":"n-1","reason":"follow","change":{"id":"c-1","object":"thread","objectId":"t-1","kind":"message","actor":"u-mira","before":null,"after":{"messageId":"m-42","type":"plain","payload":{"text":"Hi"}},"at":"2026-12-23T10:30:00.000Z"},"followId":"f-1","objectId":"t-1","createdAt":"2026-12-23T10:30:00.000Z","seenAt":"2026-12-23T10:32:00.000Z","readAt":"2026-12-23T10:32:00.000Z"},{"id":"n-2","reason":"follow","change":{"id":"c-2","object":"task","objectId":"task-1","kind":"changed","actor":"u-mira","before":{"state":"running"},"after":{"state":"done"},"at":"2026-12-23T10:31:00.000Z"},"followId":"f-2","objectId":"task-1","createdAt":"2026-12-23T10:31:00.000Z","seenAt":"2026-12-23T10:33:00.000Z","readAt":"2026-12-23T10:33:00.000Z"}],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":true},{"id":"f-2","event":"task.changed","objectId":"task-1","paused":true}]}}"#;

        let server = thread::spawn(move || {
            for (path, expected, status, response) in [
                ("open_user", r#"{"id":"u-ada"}"#, "200 OK", initial_payload),
                (
                    "edit_user",
                    r#"{"id":"u-ada","inbox":{"read":["n-1"]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#,
                ),
                ("open_user", r#"{"id":"u-ada"}"#, "200 OK", after_read_one),
                (
                    "edit_user",
                    r#"{"id":"u-ada","inbox":{"read":["n-2"]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#,
                ),
                ("open_user", r#"{"id":"u-ada"}"#, "200 OK", after_read_all),
                (
                    "edit_user",
                    r#"{"id":"u-ada","follows":{"change":[{"id":"f-1","paused":true}]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#,
                ),
                ("open_user", r#"{"id":"u-ada"}"#, "200 OK", after_pause),
                (
                    "edit_user",
                    r#"{"id":"u-ada","follows":{"change":[{"id":"f-1","paused":false}]}}"#,
                    "500 Internal Server Error",
                    r#"{"ok":false}"#,
                ),
                ("open_user", r#"{"id":"u-ada"}"#, "200 OK", after_pause),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let req = read_http(&mut socket);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} ")),
                    "{req}"
                );
                assert!(req.ends_with(expected), "{req}");
                write_http(&mut socket, status, response);
                if path == "open_user" {
                    for (action, id) in [("search_tasks", "task-1"), ("search_threads", "t-1")] {
                        let mut sock = listener.accept().unwrap().0;
                        let req = read_http(&mut sock);
                        assert!(
                            req.starts_with(&format!("POST /api/actions/{action} "))
                                && req.ends_with(&format!(r#"{{"ids":["{id}"]}}"#))
                        );
                        write_http(&mut sock, "200 OK", r#"{"ok":true,"data":[]}"#);
                    }
                }
            }
        });

        let s1 = session("ws-1", "u-ada", port);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        // Open Inbox from Home.
        rt.update(|s, tx| s.open_inbox(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-back"));

        // While loading, Refresh is disabled and Tab does not focus it.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_ne!(focused_key(&rt).as_deref(), Some("inbox-refresh"));

        let Command::Screen(_, initial_job) = jobs.try_recv().unwrap() else {
            panic!()
        };

        // While Inbox is active, main::poll does NOT dispatch background reader queries.
        rt.update(|s, tx| {
            crate::poll(s, 1. / 60., tx);
        });
        assert!(jobs.try_recv().is_err());

        let client = client();
        let run_next = |jobs: &mpsc::Receiver<Command>, rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!("expected screen job")
            };
            job(&client, &s1, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        initial_job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);

        // Layout check: header buttons and scroll container fit inside (720, 580).
        let elements = rt.elements();
        let rect = |key| {
            elements
                .iter()
                .find(|el| !el.exiting && el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let scroll_rect = rect("inbox-scroll");
        let mark_all_rect = rect("inbox-mark-all-read");
        assert!(
            scroll_rect[2] >= 600. && mark_all_rect[0] + mark_all_rect[2] <= 720.,
            "inbox layout broken: scroll={scroll_rect:?} mark_all={mark_all_rect:?}"
        );
        // Task notifications expose a keyboard-focusable source control.
        assert!(
            elements
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("source-n-2"))
        );

        let press_space = |rt: &mut Runtime<State>| {
            let space = KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            };
            rt.key(space.clone());
            rt.key_up(space);
            rt.frame(1. / 60.);
        };

        // 1. Mark single notification read via keyboard; focus stays valid while loading, n-2 stays unread.
        rt.update(|_, tx| tx.focus("read-n-1", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-back"));
        run_next(&jobs, &mut rt);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("read-n-1"))
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("read-n-2"))
        );

        // 2. Mark all read via keyboard marks remaining unread (n-2) and hides Mark all read.
        rt.update(|_, tx| tx.focus("inbox-mark-all-read", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        run_next(&jobs, &mut rt);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("inbox-mark-all-read"))
        );

        // 3. Pause follow via keyboard restores focus to follow-f-1 and changes label to Resume.
        rt.update(|_, tx| tx.focus("follow-f-1", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-back"));
        run_next(&jobs, &mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("follow-f-1"));
        assert!(rt.state.navigation.inbox.data.as_ref().unwrap().follows[0].paused);

        // 4. Failed resume shows error notice, clears stale data, and Refresh queries open_user without replaying write.
        press_space(&mut rt);
        run_next(&jobs, &mut rt);
        assert_eq!(rt.state.navigation.inbox.notice, Some(ERROR));
        assert!(rt.state.navigation.inbox.data.is_none());
        rt.update(|_, tx| tx.focus("inbox-refresh", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        run_next(&jobs, &mut rt);
        assert!(rt.state.navigation.inbox.notice.is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("inbox-refresh"));
        assert!(rt.state.navigation.inbox.data.as_ref().unwrap().follows[0].paused);

        // 5. Open exact thread message source navigates to Window::Match("m-42") and focuses "recent".
        rt.update(|_, tx| tx.focus("source-n-1", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert_eq!(focused_key(&rt).as_deref(), Some("recent"));
        let Command::Read(_, query, _) = jobs.try_recv().unwrap() else {
            panic!("expected reader query")
        };
        assert_eq!(
            query,
            Query::Window("t-1".into(), Window::Match("m-42".into()))
        );

        // 6. Modified Escape does not close Inbox; bare Escape closes and restores focus to home-inbox.
        rt.state.reader = Default::default();
        rt.update(|s, tx| s.open_inbox(tx));
        rt.frame(1. / 60.);
        let _ = jobs.try_recv().unwrap();
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Inbox);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.inbox.pending.is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("home-inbox"));

        server.join().unwrap();
    }

    #[test]
    fn identity_isolation_stale_reply_worker_block_and_draft_preservation() {
        // 1. Draft preservation across Inbox open + Escape.
        let profile = std::env::temp_dir().join(format!("hi-inbox-draft-{}", new_key().unwrap()));
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-ada", 1);
        let s2 = session("ws-1", "u-other", 1);
        let scope = s1.scope("thread");
        let saved = Record {
            text: "Saved draft".into(),
            key: None,
        };
        scope.save(&profile, &saved).unwrap();

        let (commands, jobs) = mpsc::channel();
        let mut state = state_with(
            profile.clone(),
            Ok(s1.clone()),
            commands,
            crate::reader::Reader::test_thread(),
        );
        state.open_composer("thread");

        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("message-draft", false));
        rt.frame(1. / 60.);
        rt.paste(" + unsaved");
        rt.frame(1. / 60.);
        let expected_draft = rt.state.composer.draft_text().to_owned();

        rt.update(|s, tx| s.open_inbox(tx));
        rt.frame(1. / 60.);
        let Command::Screen(_, old_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.reader.is_thread("thread"));
        assert_eq!(rt.state.composer.draft_text(), expected_draft);
        assert_eq!(
            scope.load(&profile).unwrap(),
            Some(Record {
                text: expected_draft,
                key: None,
            })
        );
        // Late dropped job does not execute or touch Inbox.
        old_job(&client(), &s1, &|| true);
        assert!(rt.state.navigation.inbox.data.is_none());

        // 2. Direct poll_inbox and open_inbox_source refuse changed identity and wipe state.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = read_http(&mut socket);
            write_http(
                &mut socket,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[],"follows":[]}}"#,
            );
        });
        let s1_http = session("ws-1", "u-ada", port);
        rt.state.status = Ok(s1_http.clone());
        rt.update(|s, tx| s.open_inbox(tx));
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client(), &s1_http, &|| true);
        server.join().unwrap();
        rt.state.status = Ok(s2.clone());
        rt.update(|s, tx| assert!(s.poll_inbox(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.inbox.data.is_none());

        // open_inbox_source under changed identity suspends instead of dispatching Command::Read.
        rt.state.status = Ok(s1.clone());
        rt.update(|s, tx| s.open_inbox(tx));
        let _ = jobs.try_recv().unwrap();
        rt.state.status = Ok(s2);
        rt.update(|s, tx| s.open_inbox_source("t-1".into(), Some("m-1".into()), tx));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());

        // 3. main::poll IDENTITY_CHANGED transition suspends Inbox and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|s, tx| s.open_inbox(tx));
        let _ = jobs.try_recv().unwrap();
        upd_tx.send((Err(IDENTITY_CHANGED), None, false)).unwrap();
        rt.update(|s, tx| assert!(crate::poll(s, 1. / 60., tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.inbox.pending.is_none());
        assert!(rt.state.navigation.inbox.data.is_none());
        assert!(rt.state.navigation.inbox.notice.is_none());

        let _ = fs::remove_dir_all(profile);

        // 4. Real worker executes Inbox Load, wakes UI, and blocks after server identity changes.
        const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let worker_profile = PathBuf::from(format!("/tmp/hi-inbox-worker-{}", std::process::id()));
        let _ = fs::remove_dir_all(&worker_profile);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&worker_profile)
            .unwrap();
        fs::write(worker_profile.join("workspace-id"), ID).unwrap();
        fs::write(worker_profile.join("key"), "worker-key").unwrap();
        let _host = UnixListener::bind(worker_profile.join("host.sock")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(
            worker_profile.join("connection.json"),
            format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":{port}}}"#),
        )
        .unwrap();

        let user = Arc::new(Mutex::new("u-ada".to_owned()));
        let open_hits = Arc::new(AtomicUsize::new(0));
        let (u_srv, hits_srv) = (user.clone(), open_hits.clone());
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let req = read_http(&mut stream);
                if req.starts_with("GET /api/health/auth") {
                    let body =
                        format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap());
                    write_http(&mut stream, "200 OK", &body);
                } else if req.starts_with("POST /api/actions/open_user") {
                    assert!(req.to_lowercase().contains("x-api-key: worker-key"));
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    write_http(
                        &mut stream,
                        "200 OK",
                        r#"{"ok":true,"data":{"user":{"id":"u-ada"},"inbox":[],"follows":[{"id":"f-1","event":"mention.of_me","objectId":null,"paused":false}]}}"#,
                    );
                }
            }
        });

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (upd_tx, upd_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::channel();
        let worker = {
            let p = worker_profile.clone();
            thread::spawn(move || {
                run(p, cmd_rx, upd_tx, move || {
                    let _ = wake_tx.send(());
                })
            })
        };

        let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let connected = status.expect("connected session");
        while wake_rx.try_recv().is_ok() {}
        let pending = navigation::dispatch(&cmd_tx, &connected, Load).unwrap();
        let loaded = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(loaded.follows.len(), 1);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(open_hits.load(Ordering::SeqCst), 1);

        // After server identity flips, Screen refuses to hit open_user and reports IDENTITY_CHANGED.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &connected, Load).unwrap();
        assert!(
            pending
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
        assert_eq!(open_hits.load(Ordering::SeqCst), 1);
        loop {
            let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if status.is_err() {
                assert_eq!(status.err(), Some(IDENTITY_CHANGED));
                break;
            }
        }

        drop(cmd_tx);
        drop(upd_rx);
        worker.join().unwrap();
        let _ = fs::remove_dir_all(worker_profile);
    }
}
