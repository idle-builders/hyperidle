use crate::{
    State,
    app::{Command, Session},
    local::{Connection, json},
    reader::{Failure, button, object, string},
};
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const TITLE_LIMIT: usize = 512;
const LOAD_ERROR: &str = "Could not load conversation details. Refresh to try again.";
const MUTATION_ERROR: &str = "Request could not be confirmed. Refresh to inspect current state.";
const UNAVAILABLE_ERROR: &str = "Workspace unavailable. Refresh to try again.";

#[derive(Debug, PartialEq, Eq)]
pub struct Detail {
    title: Option<String>,
    computed: String,
    members: Vec<String>,
    is_member: bool,
    shared_host: bool,
    pinned: bool,
    resolved: bool,
    has_open_asks: bool,
}

impl Detail {
    fn parse(value: &Value, id: &str, user_id: &str) -> Result<Self, Failure> {
        let thread = value.get("thread").ok_or(Failure::Other)?;
        if string(thread, "id") != Some(id) {
            return Err(Failure::Other);
        }
        match thread.get("deletedAt") {
            Some(Value::Null) => {}
            Some(Value::String(at)) if !at.is_empty() => return Err(Failure::Denied),
            _ => return Err(Failure::Other),
        }
        let host_kind = string(thread, "hostKind").ok_or(Failure::Other)?;
        let shared_host = match host_kind {
            "user" | "agent" => false,
            "team" | "document" | "factory" => true,
            _ => return Err(Failure::Other),
        };
        let title = match thread.get("title").ok_or(Failure::Other)? {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            _ => return Err(Failure::Other),
        };
        let computed = string(thread, "computedTitle")
            .filter(|s| !s.is_empty())
            .ok_or(Failure::Other)?
            .to_owned();
        let pinned = thread
            .get("pinned")
            .and_then(Value::as_bool)
            .ok_or(Failure::Other)?;
        let resolved = match thread.get("resolvedAt").ok_or(Failure::Other)? {
            Value::Null => false,
            Value::String(at) if !at.is_empty() => true,
            _ => return Err(Failure::Other),
        };
        let has_open_asks = match value.get("headMessageId").ok_or(Failure::Other)? {
            Value::Null => false,
            Value::String(mid) if !mid.is_empty() => true,
            _ => return Err(Failure::Other),
        };

        let raw_member_ids = thread
            .get("members")
            .and_then(Value::as_array)
            .ok_or(Failure::Other)?;
        let mut seen = HashSet::new();
        let mut member_ids = Vec::with_capacity(raw_member_ids.len());
        for entry in raw_member_ids {
            let member_id = entry
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(Failure::Other)?;
            if seen.insert(member_id) {
                member_ids.push(member_id);
            }
        }
        let is_member = member_ids.contains(&user_id);
        if !shared_host && !is_member {
            return Err(Failure::Other);
        }

        let identity_rows = value
            .get("members")
            .and_then(Value::as_array)
            .ok_or(Failure::Other)?;
        let mut identities = HashMap::with_capacity(identity_rows.len());
        for entry in identity_rows {
            let entry_id = string(entry, "id")
                .filter(|s| !s.trim().is_empty())
                .ok_or(Failure::Other)?;
            let name = string(entry, "name").ok_or(Failure::Other)?;
            let is_agent = entry
                .get("isAgent")
                .and_then(Value::as_bool)
                .ok_or(Failure::Other)?;
            identities.insert(entry_id, (name.trim(), is_agent));
        }

        let members = member_ids
            .into_iter()
            .map(|member_id| match identities.get(member_id) {
                Some(&(name, is_agent)) => {
                    let display = if name.is_empty() {
                        "Unknown participant"
                    } else {
                        name
                    };
                    if member_id == user_id {
                        format!("{display} (You)")
                    } else if is_agent {
                        format!("{display} (Agent)")
                    } else {
                        display.to_owned()
                    }
                }
                None if member_id == user_id => "You".to_owned(),
                None => "Unknown participant".to_owned(),
            })
            .collect();

        Ok(Self {
            title,
            computed,
            members,
            is_member,
            shared_host,
            pinned,
            resolved,
            has_open_asks,
        })
    }

    fn has_custom_title(&self) -> bool {
        self.title.as_deref().is_some_and(|t| !t.trim().is_empty())
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Follows {
    active: Vec<String>,
    paused: Vec<String>,
    hears_follows: bool,
    can_follow: bool,
}

impl Follows {
    fn parse(value: &Value, user_id: &str, thread_id: &str) -> Result<Self, Failure> {
        let user = value.get("user").ok_or(Failure::Other)?;
        if string(user, "id") != Some(user_id) {
            return Err(Failure::Other);
        }
        let can_follow = match string(user, "kind") {
            Some("human") => true,
            Some("ai") => false,
            _ => return Err(Failure::Other),
        };
        let rows = value
            .get("follows")
            .and_then(Value::as_array)
            .ok_or(Failure::Other)?;
        let mut active = Vec::new();
        let mut paused = Vec::new();
        let mut hears_follows = false;
        for row in rows {
            let row_id = string(row, "id")
                .filter(|s| !s.is_empty())
                .ok_or(Failure::Other)?;
            let is_paused = row
                .get("paused")
                .and_then(Value::as_bool)
                .ok_or(Failure::Other)?;
            let event = match row.get("event") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                _ => return Err(Failure::Other),
            };
            let object_id = match row.get("objectId") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                _ => return Err(Failure::Other),
            };
            if event == Some("followed.changed") && object_id.is_none() && !is_paused {
                hears_follows = true;
            }
            if object_id == Some(thread_id) && event == Some("thread.message") {
                if is_paused {
                    paused.push(row_id.to_owned());
                } else {
                    active.push(row_id.to_owned());
                }
            }
        }
        Ok(Self {
            active,
            paused,
            hears_follows,
            can_follow,
        })
    }

    fn following(&self) -> bool {
        !self.active.is_empty()
    }
}

pub enum Request {
    Load,
    Title(String),
    Pin(bool),
    Resolve(bool),
    Follow(bool),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    detail: Detail,
    follows: Follows,
}

pub type Reply = Sender<Result<Output, Failure>>;

fn call_action(
    client: &Client,
    link: &Connection,
    action: &str,
    body: Value,
    thread_denial: bool,
) -> Result<Value, Failure> {
    let request = HttpRequest::post(format!(
        "http://127.0.0.1:{}/api/actions/{action}",
        link.port
    ))
    .header("X-API-Key", &link.key)
    .header("Content-Type", "application/json")
    .timeout(Duration::from_secs(5))
    .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| Failure::Other)?;
    let status = response.status();
    if !matches!(status, 200 | 422) {
        return Err(Failure::Other);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Other)?;
    let envelope = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Other)?;
    match (status, envelope.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => envelope.get("data").cloned().ok_or(Failure::Other),
        (422, Some(false)) => {
            let problems = envelope
                .get("problems")
                .and_then(Value::as_array)
                .filter(|problems| !problems.is_empty())
                .ok_or(Failure::Other)?;
            let codes = problems
                .iter()
                .map(|problem| string(problem, "code").filter(|code| !code.trim().is_empty()))
                .collect::<Option<Vec<_>>>()
                .ok_or(Failure::Other)?;
            if codes.contains(&"no_person") {
                Err(Failure::Other)
            } else if thread_denial
                && codes
                    .iter()
                    .any(|code| matches!(*code, "not_found" | "not_a_member" | "thread_deleted"))
            {
                Err(Failure::Denied)
            } else {
                Err(Failure::Other)
            }
        }
        _ => Err(Failure::Other),
    }
}

fn load_follows(client: &Client, session: &Session, id: &str) -> Result<Follows, Failure> {
    let data = call_action(client, &session.link, "open_user", object([]), false)?;
    Follows::parse(&data, &session.user, id)
}

impl Request {
    pub fn run(
        self,
        client: &Client,
        session: &Session,
        id: &str,
        verified: impl Fn() -> bool,
    ) -> Result<Output, Failure> {
        if session.user.is_empty() || id.is_empty() {
            return Err(Failure::Other);
        }
        let link = &session.link;
        if let Self::Follow(enabled) = self {
            // Confirm thread readability before touching user follows.
            let thread_data = call_action(
                client,
                link,
                "open_thread",
                object([("id", id.into())]),
                true,
            )?;
            let detail = Detail::parse(&thread_data, id, &session.user)?;
            let current = load_follows(client, session, id)?;
            if !current.can_follow {
                return Err(Failure::Other);
            }
            let patch = if enabled && current.active.is_empty() {
                let mut fields = vec![(
                    "add".into(),
                    Value::Array(vec![object([
                        ("event", "thread.message".into()),
                        ("objectId", id.into()),
                    ])]),
                )];
                if !current.paused.is_empty() {
                    fields.push((
                        "remove".into(),
                        Value::Array(current.paused.iter().map(|s| s.as_str().into()).collect()),
                    ));
                }
                Some(Value::Object(fields))
            } else if !enabled && (!current.active.is_empty() || !current.paused.is_empty()) {
                let remove = current
                    .active
                    .iter()
                    .chain(current.paused.iter())
                    .map(|s| s.as_str().into())
                    .collect();
                Some(object([("remove", Value::Array(remove))]))
            } else {
                None
            };
            let follows = if let Some(patch) = patch {
                if !verified() {
                    return Err(Failure::Other);
                }
                let updated = call_action(
                    client,
                    link,
                    "edit_user",
                    object([("id", session.user.as_str().into()), ("follows", patch)]),
                    false,
                )?;
                let follows = Follows::parse(&updated, &session.user, id)?;
                if enabled && !follows.following() {
                    return Err(Failure::Other);
                }
                if !enabled && (follows.following() || !follows.paused.is_empty()) {
                    return Err(Failure::Other);
                }
                follows
            } else {
                current
            };
            return Ok(Output { detail, follows });
        }

        let data = match self {
            Self::Load => call_action(
                client,
                link,
                "open_thread",
                object([("id", id.into())]),
                true,
            )?,
            Self::Title(title) => {
                let trimmed = title.trim();
                if trimmed.encode_utf16().count() > TITLE_LIMIT {
                    return Err(Failure::Other);
                }
                let value = if trimmed.is_empty() {
                    Value::Null
                } else {
                    trimmed.into()
                };
                call_action(
                    client,
                    link,
                    "adjust_thread",
                    object([("id", id.into()), ("title", value)]),
                    true,
                )?
            }
            Self::Pin(pinned) => call_action(
                client,
                link,
                "adjust_thread",
                object([("id", id.into()), ("pinned", pinned.into())]),
                true,
            )?,
            Self::Resolve(resolved) => call_action(
                client,
                link,
                "adjust_thread",
                object([("id", id.into()), ("resolved", resolved.into())]),
                true,
            )?,
            Self::Follow(_) => unreachable!(),
        };
        let detail = Detail::parse(&data, id, &session.user)?;
        let follows = load_follows(client, session, id)?;
        Ok(Output { detail, follows })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Load,
    Title,
    Mutation,
}

struct Pending {
    session: Session,
    thread_id: String,
    kind: RequestKind,
    reply: Receiver<Result<Output, Failure>>,
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pending: Option<Pending>,
    detail: Option<Detail>,
    follows: Follows,
    title: TextEdit,
    editing: bool,
    last_focus: Option<&'static str>,
    notice: Option<&'static str>,
}

impl Panel {
    pub fn preediting(&self) -> bool {
        self.title.preedit().is_some()
    }

    fn title_valid(&self) -> bool {
        self.title.preedit().is_none()
            && self.title.text.trim().encode_utf16().count() <= TITLE_LIMIT
    }
}

impl State {
    pub fn open_thread_controls(&mut self, tx: &mut Tx) {
        if self.tasks.is_open()
            || self.reader.thread_id().is_none()
            || !self.status.as_ref().is_ok_and(|s| !s.user.is_empty())
        {
            return;
        }
        self.save_edit();
        tx.clear_text_selection();
        self.reader.controls.open = true;
        self.reader.controls.last_focus = None;
        self.thread_request(Request::Load, None);
        tx.focus("thread-controls-close", false);
    }

    pub fn close_thread_controls(&mut self, tx: &mut Tx) {
        self.reader.controls.open = false;
        self.reader.controls.last_focus = None;
        tx.clear_text_selection();
        self.reader.refresh_now();
        tx.focus("thread-controls", false);
    }

    fn save_thread_title(&mut self) {
        if self.reader.controls.pending.is_some() || !self.reader.controls.title_valid() {
            return;
        }
        let title = self.reader.controls.title.text.clone();
        self.thread_request(Request::Title(title), Some("thread-title-save"));
    }

    fn thread_request(&mut self, request: Request, focus: Option<&'static str>) {
        if self.reader.controls.pending.is_some() {
            return;
        }
        let (Ok(session), Some(commands), Some(id)) =
            (&self.status, &self.commands, self.reader.thread_id())
        else {
            self.reader.controls.notice = Some(UNAVAILABLE_ERROR);
            return;
        };
        if session.user.is_empty() {
            self.reader.controls.notice = Some(UNAVAILABLE_ERROR);
            return;
        }
        let kind = match &request {
            Request::Load => RequestKind::Load,
            Request::Title(_) => RequestKind::Title,
            Request::Pin(_) | Request::Resolve(_) | Request::Follow(_) => RequestKind::Mutation,
        };
        let thread_id = id.to_owned();
        let (reply, rx) = mpsc::channel();
        if commands
            .send(Command::Threads(
                session.clone(),
                thread_id.clone(),
                request,
                reply,
            ))
            .is_ok()
        {
            self.reader.controls.last_focus = focus;
            self.reader.controls.pending = Some(Pending {
                session: session.clone(),
                thread_id,
                kind,
                reply: rx,
            });
            self.reader.controls.notice = None;
        } else {
            self.reader.controls.notice = Some(UNAVAILABLE_ERROR);
        }
    }

    pub fn poll_thread_controls(&mut self, tx: &mut Tx) -> bool {
        let result = match self
            .reader
            .controls
            .pending
            .as_ref()
            .map(|p| p.reply.try_recv())
        {
            Some(Ok(result)) => result,
            Some(Err(mpsc::TryRecvError::Disconnected)) => Err(Failure::Other),
            _ => return false,
        };
        let pending = self.reader.controls.pending.take().unwrap();
        if self.status.as_ref() != Ok(&pending.session)
            || self.reader.thread_id() != Some(pending.thread_id.as_str())
        {
            return true;
        }
        match result {
            Ok(output) => {
                let server_title = output.detail.title.clone().unwrap_or_default();
                let panel = &mut self.reader.controls;
                if pending.kind == RequestKind::Title || panel.title.text == server_title {
                    panel.editing = false;
                }
                if !panel.editing {
                    panel.title = TextEdit::new(server_title);
                }
                self.reader.set_title(output.detail.computed.clone());
                let panel = &mut self.reader.controls;
                let restore = panel.open.then(|| panel.last_focus.take()).flatten();
                panel.detail = Some(output.detail);
                panel.follows = output.follows;
                panel.notice = None;
                if let Some(key) = restore {
                    let target = match key {
                        "thread-follow" if !panel.follows.can_follow => "thread-controls-close",
                        "thread-title-save" if !panel.title_valid() => "thread-title",
                        key => key,
                    };
                    tx.focus(target, false);
                }
            }
            Err(Failure::Denied) => {
                let cleared = pending
                    .session
                    .scope(&pending.thread_id)
                    .clear(&self.profile)
                    .is_ok();
                self.composer = Default::default();
                tx.clear_text_selection();
                self.thread_denied(cleared);
            }
            Err(_) => {
                let panel = &mut self.reader.controls;
                panel.detail = None;
                panel.last_focus = None;
                panel.notice = Some(if pending.kind == RequestKind::Load {
                    LOAD_ERROR
                } else {
                    MUTATION_ERROR
                });
                if panel.open {
                    tx.focus("thread-controls-refresh", false);
                }
            }
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.reader.controls;
    let busy = panel.pending.is_some();
    let controls = row()
        .gap(8.)
        .child(
            button("thread-controls-close", "Close details").on_press(State::close_thread_controls),
        )
        .child(
            button("thread-controls-refresh", "Refresh details")
                .focusable(!busy)
                .disabled(busy)
                .on_press(|s: &mut State| {
                    s.thread_request(Request::Load, Some("thread-controls-refresh"));
                }),
        );

    let mut body = col().gap(8.).w_full();
    if let Some(notice) = panel.notice {
        body = body.child(text(notice).color(Color::srgb(MUTED)).wrap());
    }
    if busy {
        body = body.child(text("Working…").color(Color::srgb(MUTED)).wrap());
    }
    if let Some(detail) = &panel.detail {
        let pinned = detail.pinned;
        let resolved = detail.resolved;
        let following = panel.follows.following();
        let follow_state = if !panel.follows.can_follow {
            "Follow unavailable"
        } else if following {
            "Following"
        } else {
            "Not following"
        };
        let status_line = format!(
            "Status: {} · {} · {}",
            if resolved { "Resolved" } else { "Open" },
            if pinned { "Pinned" } else { "Not pinned" },
            follow_state,
        );
        body = body.child(text(status_line).color(Color::srgb(INK)).wrap());
        if detail.has_open_asks {
            body = body.child(
                text("Open questions or reviews remain in this conversation.")
                    .color(Color::srgb(MUTED))
                    .wrap(),
            );
        }
        if following && !panel.follows.hears_follows {
            body = body.child(
                text("Notifications for followed conversations are muted in your settings.")
                    .color(Color::srgb(MUTED))
                    .wrap(),
            );
        }

        let participants = if detail.members.is_empty() {
            "Participants: None".to_owned()
        } else {
            format!("Participants: {}", detail.members.join(", "))
        };
        body = body.child(text(participants).color(Color::srgb(INK)).wrap());
        let membership = if detail.is_member {
            "Membership: You are a participant."
        } else if detail.shared_host {
            "Membership: Viewing a shared conversation (you join when you send a message)."
        } else {
            "Membership: Not listed as a participant."
        };
        body = body.child(text(membership).color(Color::srgb(MUTED)).wrap());

        let title_note =
            if panel.editing && panel.title.text.trim() != detail.title.as_deref().unwrap_or("") {
                "Title: Unsaved changes"
            } else if detail.has_custom_title() {
                "Title: Custom title"
            } else {
                "Title: Automatic"
            };
        body = body
            .child(text(title_note).color(Color::srgb(MUTED)).wrap())
            .child(
                crate::field(&panel.title, "thread-title", "Conversation title")
                    .on_edit_opt(|s: &mut State| {
                        s.reader
                            .controls
                            .pending
                            .is_none()
                            .then_some(&mut s.reader.controls.title)
                    })
                    .on_input_change(|s: &mut State, _| {
                        s.reader.controls.editing = true;
                    })
                    .on_submit(|s: &mut State, _| s.save_thread_title()),
            );
        if panel.title.text.trim().encode_utf16().count() > TITLE_LIMIT {
            body = body.child(
                text("Use 512 characters or fewer for the title.")
                    .color(Color::srgb(MUTED))
                    .wrap(),
            );
        }
        let save_ready = !busy && panel.title_valid();
        let clear_ready = !busy;
        body = body.child(
            row()
                .gap(8.)
                .child(
                    button("thread-title-save", "Save title")
                        .focusable(save_ready)
                        .disabled(!save_ready)
                        .on_press(|s: &mut State| s.save_thread_title()),
                )
                .child(
                    button("thread-title-clear", "Clear title")
                        .focusable(clear_ready)
                        .disabled(!clear_ready)
                        .on_press(|s: &mut State| {
                            s.thread_request(
                                Request::Title(String::new()),
                                Some("thread-title-clear"),
                            );
                        }),
                ),
        );

        let follow_ready = !busy && panel.follows.can_follow;
        body = body.child(
            row()
                .gap(8.)
                .child(
                    button("thread-pin", if pinned { "Unpin" } else { "Pin" })
                        .focusable(!busy)
                        .disabled(busy)
                        .on_press(move |s: &mut State| {
                            s.thread_request(Request::Pin(!pinned), Some("thread-pin"));
                        }),
                )
                .child(
                    button(
                        "thread-resolve",
                        if resolved { "Reopen" } else { "Resolve" },
                    )
                    .focusable(!busy)
                    .disabled(busy)
                    .on_press(move |s: &mut State| {
                        s.thread_request(Request::Resolve(!resolved), Some("thread-resolve"));
                    }),
                )
                .child(
                    button(
                        "thread-follow",
                        if following { "Unfollow" } else { "Follow" },
                    )
                    .focusable(follow_ready)
                    .disabled(!follow_ready)
                    .on_press(move |s: &mut State| {
                        s.thread_request(Request::Follow(!following), Some("thread-follow"));
                    }),
                ),
        );
    }

    base.child(controls).child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(body),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> Value {
        crate::local::json(
            r#"{
                "thread":{
                    "id":"t",
                    "hostKind":"user",
                    "members":["u","a","missing"],
                    "title":null,
                    "computedTitle":"Ada",
                    "pinned":true,
                    "resolvedAt":null,
                    "deletedAt":null
                },
                "members":[
                    {"id":"u","name":"Ada","isAgent":false},
                    {"id":"a","name":"Rowan","isAgent":true}
                ],
                "headMessageId":null
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn details_parse_membership_host_deleted_and_resolved_strictly() {
        let value = sample_view();
        let detail = Detail::parse(&value, "t", "u").unwrap();
        assert_eq!(
            detail.members,
            vec!["Ada (You)", "Rowan (Agent)", "Unknown participant"]
        );
        assert!(detail.is_member);
        assert!(!detail.shared_host);
        assert_eq!(detail.title, None);
        assert!(detail.pinned);
        assert!(!detail.resolved);
        assert!(!detail.has_open_asks);
        assert_eq!(Detail::parse(&value, "other", "u"), Err(Failure::Other));

        // Empty resolvedAt is malformed, not resolved.
        let bad_resolved = crate::local::json(
            &value
                .to_string()
                .replace(r#""resolvedAt":null"#, r#""resolvedAt":"""#),
        )
        .unwrap();
        assert_eq!(Detail::parse(&bad_resolved, "t", "u"), Err(Failure::Other));

        // Non-null deletedAt is a confirmed denial.
        let deleted = crate::local::json(&value.to_string().replace(
            r#""deletedAt":null"#,
            r#""deletedAt":"2026-01-01T00:00:00Z""#,
        ))
        .unwrap();
        assert_eq!(Detail::parse(&deleted, "t", "u"), Err(Failure::Denied));

        // Shared host allows non-member viewer with empty participants.
        let shared = crate::local::json(
            r#"{
                "thread":{
                    "id":"t",
                    "hostKind":"team",
                    "members":[],
                    "title":"Team sync",
                    "computedTitle":"Team sync",
                    "pinned":false,
                    "resolvedAt":"2026-01-01T00:00:00Z",
                    "deletedAt":null
                },
                "members":[],
                "headMessageId":"m1"
            }"#,
        )
        .unwrap();
        let shared_detail = Detail::parse(&shared, "t", "u").unwrap();
        assert!(shared_detail.shared_host);
        assert!(!shared_detail.is_member);
        assert!(shared_detail.members.is_empty());
        assert!(shared_detail.resolved);
        assert!(shared_detail.has_open_asks);
    }

    #[test]
    fn follows_parse_distinguishes_active_paused_global_gate_and_identity() {
        let data = crate::local::json(
            r#"{
                "user":{"id":"u","kind":"human"},
                "follows":[
                    {"id":"f-paused","event":"thread.message","objectId":"t","paused":true},
                    {"id":"f-other","event":"thread.message","objectId":"other","paused":false},
                    {"id":"f-broad","event":"thread.message","objectId":null,"paused":false},
                    {"id":"f-gate","event":"followed.changed","objectId":null,"paused":false}
                ]
            }"#,
        )
        .unwrap();
        let parsed = Follows::parse(&data, "u", "t").unwrap();
        assert!(!parsed.following());
        assert_eq!(parsed.paused, vec!["f-paused"]);
        assert!(parsed.hears_follows);
        assert!(parsed.can_follow);

        // Wrong user or null user is refused.
        assert_eq!(
            Follows::parse(&data, "someone-else", "t"),
            Err(Failure::Other)
        );
        let unbound = crate::local::json(r#"{"user":null,"follows":[]}"#).unwrap();
        assert_eq!(Follows::parse(&unbound, "u", "t"), Err(Failure::Other));
    }
}

#[cfg(test)]
mod behavior {
    use super::*;
    use crate::draft::{Record, new_key};
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn detail() -> Value {
        crate::local::json(
            r#"{
                "thread":{
                    "id":"thread",
                    "hostKind":"user",
                    "members":["u"],
                    "title":null,
                    "computedTitle":"Ada",
                    "pinned":true,
                    "resolvedAt":null,
                    "deletedAt":null
                },
                "members":[{"id":"u","name":"Ada","isAgent":false}],
                "headMessageId":null
            }"#,
        )
        .unwrap()
    }

    fn user_view(follows: Vec<Value>) -> Value {
        object([
            (
                "user",
                object([("id", "u".into()), ("kind", "human".into())]),
            ),
            ("follows", Value::Array(follows)),
        ])
    }

    fn read_http(socket: &mut std::net::TcpStream) -> (String, Value) {
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut headers = String::new();
        let mut byte = [0];
        while !headers.ends_with("\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            headers.push(char::from(byte[0]));
        }
        assert!(headers.contains("X-API-Key: test-key\r\n"));
        let size: usize = headers
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("Content-Length")
                    .then(|| v.trim().parse().unwrap())
            })
            .unwrap();
        let mut body = vec![0; size];
        socket.read_exact(&mut body).unwrap();
        let json_body = crate::local::json(std::str::from_utf8(&body).unwrap()).unwrap();
        (headers, json_body)
    }

    fn write_http(socket: &mut std::net::TcpStream, status: &str, body: &str) {
        write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }

    fn test_state(
        profile: std::path::PathBuf,
        session: Session,
        commands: Sender<Command>,
    ) -> State {
        State {
            navigation: Default::default(),
            messages: Default::default(),
            profile,
            status: Ok(session),
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: Some(commands),
            updates: None,
            reader: crate::reader::Reader::test_thread(),
            find: Default::default(),
            conversation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            delivery: None,
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    #[test]
    fn mutations_use_authenticated_current_actions_once() {
        for (request, field, expected) in [
            (
                Request::Title("  New  ".into()),
                "title",
                Value::from("New"),
            ),
            (Request::Title("   ".into()), "title", Value::Null),
            (Request::Pin(true), "pinned", true.into()),
            (Request::Resolve(false), "resolved", false.into()),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let server = thread::spawn(move || {
                for (action, result) in [
                    ("adjust_thread", detail()),
                    ("open_user", user_view(vec![])),
                ] {
                    let (mut socket, _) = listener.accept().unwrap();
                    let (headers, body) = read_http(&mut socket);
                    assert!(headers.starts_with(&format!("POST /api/actions/{action} ")));
                    if action == "adjust_thread" {
                        assert_eq!(string(&body, "id"), Some("thread"));
                        assert_eq!(body.get(field), Some(&expected));
                    }
                    let resp = object([("ok", true.into()), ("data", result)]).to_string();
                    write_http(&mut socket, "200 OK", &resp);
                }
            });
            let session = Session {
                link,
                user: "u".into(),
            };
            let client = Client::with_config(
                rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None),
            );
            let output = request.run(&client, &session, "thread", || true).unwrap();
            assert_eq!(output.detail.members, vec!["Ada (You)"]);
            server.join().unwrap();
        }
    }

    #[test]
    fn adjust_thread_denial_codes_map_to_denied_while_auth_and_user_errors_do_not() {
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        for code in ["not_found", "not_a_member", "thread_deleted"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let code_owned = code.to_owned();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let (headers, _) = read_http(&mut socket);
                assert!(headers.starts_with("POST /api/actions/adjust_thread "));
                let body = format!(
                    r#"{{"ok":false,"problems":[{{"code":"{code_owned}","message":"denied"}}]}}"#
                );
                write_http(&mut socket, "422 Unprocessable Entity", &body);
            });
            let result = Request::Pin(true).run(
                &client,
                &Session {
                    link,
                    user: "u".into(),
                },
                "thread",
                || true,
            );
            assert_eq!(result, Err(Failure::Denied), "expected Denied for {code}");
            server.join().unwrap();
        }

        // `no_person`, 401/403, and user-action 422 `not_found` must never be misclassified as thread Denied.
        for (status, body) in [
            (
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"no_person","message":"unbound"}]}"#,
            ),
            ("401 Unauthorized", r#"{"error":"unauthorized"}"#),
            ("403 Forbidden", r#"{"error":"forbidden"}"#),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let status_s = status.to_owned();
            let body_s = body.to_owned();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let _ = read_http(&mut socket);
                write_http(&mut socket, &status_s, &body_s);
            });
            let result = Request::Pin(true).run(
                &client,
                &Session {
                    link,
                    user: "u".into(),
                },
                "thread",
                || true,
            );
            assert_eq!(result, Err(Failure::Other));
            server.join().unwrap();
        }

        // An `edit_user` 422 `not_found` must map to `Other`, never thread `Denied`.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let server = thread::spawn(move || {
                for (action, status, body) in [
                    (
                        "open_thread",
                        "200 OK",
                        object([("ok", true.into()), ("data", detail())]).to_string(),
                    ),
                    (
                        "open_user",
                        "200 OK",
                        object([("ok", true.into()), ("data", user_view(vec![]))]).to_string(),
                    ),
                    (
                        "edit_user",
                        "422 Unprocessable Entity",
                        r#"{"ok":false,"problems":[{"code":"not_found","message":"missing user"}]}"#
                            .to_owned(),
                    ),
                ] {
                    let (mut socket, _) = listener.accept().unwrap();
                    let (headers, _) = read_http(&mut socket);
                    assert!(headers.starts_with(&format!("POST /api/actions/{action} ")));
                    write_http(&mut socket, status, &body);
                }
            });
            let result = Request::Follow(true).run(
                &client,
                &Session {
                    link,
                    user: "u".into(),
                },
                "thread",
                || true,
            );
            assert_eq!(result, Err(Failure::Other));
            server.join().unwrap();
        }
    }

    #[test]
    fn follow_checks_access_before_edit_and_replaces_paused_follows() {
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        // 1. Denied thread must fail BEFORE open_user / edit_user are called.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let (headers, _) = read_http(&mut socket);
                assert!(headers.starts_with("POST /api/actions/open_thread "));
                write_http(
                    &mut socket,
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"not_found","message":"gone"}]}"#,
                );
            });
            let result = Request::Follow(true).run(
                &client,
                &Session {
                    link,
                    user: "u".into(),
                },
                "thread",
                || true,
            );
            assert_eq!(result, Err(Failure::Denied));
            server.join().unwrap();
        }

        // Mid-flight session invalidation aborts Follow BEFORE calling edit_user.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let server = thread::spawn(move || {
                for (action, data) in [("open_thread", detail()), ("open_user", user_view(vec![]))]
                {
                    let (mut socket, _) = listener.accept().unwrap();
                    let (headers, _) = read_http(&mut socket);
                    assert!(headers.starts_with(&format!("POST /api/actions/{action} ")));
                    let resp = object([("ok", true.into()), ("data", data)]).to_string();
                    write_http(&mut socket, "200 OK", &resp);
                }
            });
            let result = Request::Follow(true).run(
                &client,
                &Session {
                    link,
                    user: "u".into(),
                },
                "thread",
                || false,
            );
            assert_eq!(result, Err(Failure::Other));
            server.join().unwrap();
        }

        // 2. Enabling follow with a paused row replaces it in one edit_user and reads its UserView.
        // 3. Disabling follow removes both active and paused rows.
        for enabled in [true, false] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let link = Connection {
                workspace: "w".into(),
                boot: "b".into(),
                port: listener.local_addr().unwrap().port(),
                key: "test-key".into(),
            };
            let server = thread::spawn(move || {
                let active = object([
                    ("id", "f-active".into()),
                    ("objectId", "thread".into()),
                    ("event", "thread.message".into()),
                    ("paused", false.into()),
                ]);
                let paused = object([
                    ("id", "f-paused".into()),
                    ("objectId", "thread".into()),
                    ("event", "thread.message".into()),
                    ("paused", true.into()),
                ]);
                let gate = object([
                    ("id", "f-gate".into()),
                    ("objectId", Value::Null),
                    ("event", "followed.changed".into()),
                    ("paused", false.into()),
                ]);
                let before = if enabled {
                    vec![paused.clone(), gate.clone()]
                } else {
                    vec![active.clone(), paused.clone(), gate.clone()]
                };
                let after = if enabled {
                    vec![active, gate]
                } else {
                    vec![gate]
                };
                for (action, data) in [
                    ("open_thread", detail()),
                    ("open_user", user_view(before)),
                    ("edit_user", user_view(after)),
                ] {
                    let (mut socket, _) = listener.accept().unwrap();
                    let (headers, body) = read_http(&mut socket);
                    assert!(headers.starts_with(&format!("POST /api/actions/{action} ")));
                    if action == "edit_user" {
                        assert_eq!(string(&body, "id"), Some("u"));
                        let expected = if enabled {
                            object([
                                (
                                    "add",
                                    Value::Array(vec![object([
                                        ("event", "thread.message".into()),
                                        ("objectId", "thread".into()),
                                    ])]),
                                ),
                                ("remove", Value::Array(vec!["f-paused".into()])),
                            ])
                        } else {
                            object([(
                                "remove",
                                Value::Array(vec!["f-active".into(), "f-paused".into()]),
                            )])
                        };
                        assert_eq!(body.get("follows"), Some(&expected));
                    }
                    let resp = object([("ok", true.into()), ("data", data)]).to_string();
                    write_http(&mut socket, "200 OK", &resp);
                }
            });
            let result = Request::Follow(enabled)
                .run(
                    &client,
                    &Session {
                        link,
                        user: "u".into(),
                    },
                    "thread",
                    || true,
                )
                .unwrap();
            assert_eq!(result.follows.following(), enabled);
            assert!(result.follows.paused.is_empty());
            assert!(result.follows.hears_follows);
            server.join().unwrap();
        }
    }

    #[test]
    fn rune_controls_preserve_drafts_focus_escape_title_validation_and_ignore_stale_session() {
        let profile = std::env::temp_dir().join(new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let s1 = Session {
            link: Connection {
                workspace: "w".into(),
                boot: "b1".into(),
                port: 1,
                key: "k".into(),
            },
            user: "u".into(),
        };
        let scope = s1.scope("thread");
        let draft = Record {
            text: "Keep composer draft".into(),
            key: None,
        };
        scope.save(&profile, &draft).unwrap();

        let (commands, rx) = mpsc::channel();
        let mut state = test_state(profile.clone(), s1.clone(), commands);
        state.open_composer("thread");
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        // Open details via button; focus lands on Close details and Load runs.
        rt.update(|s, tx| s.open_thread_controls(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("thread-controls-close"));
        let Command::Threads(_, id, Request::Load, load_reply) = rx.try_recv().unwrap() else {
            panic!("expected load");
        };
        assert_eq!(id, "thread");
        load_reply
            .send(Ok(Output {
                detail: Detail::parse(&detail(), "thread", "u").unwrap(),
                follows: Follows {
                    active: vec![],
                    paused: vec![],
                    hears_follows: true,
                    can_follow: true,
                },
            }))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        rt.frame(1. / 60.);

        // Focusing title without editing does NOT mark editing = true.
        rt.update(|_, tx| tx.focus("thread-title", false));
        rt.frame(1. / 60.);
        assert!(!rt.state.reader.controls.editing);

        // Overlong title (>512 UTF-16) disables Save title, keeps Clear title enabled.
        rt.paste(&"a".repeat(513));
        rt.frame(1. / 60.);
        assert!(rt.state.reader.controls.editing);
        let save_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thread-title-save"))
            .unwrap();
        let clear_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thread-title-clear"))
            .unwrap();
        assert!(save_el.disabled && !save_el.focusable);
        assert!(!clear_el.disabled && clear_el.focusable);

        // Clear title works even while input is >512 chars and clears editing on success.
        let (cx, cy) = rt.find("thread-title-clear").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1. / 60.);
        let Command::Threads(_, _, Request::Title(cleared_title), clear_reply) =
            rx.try_recv().unwrap()
        else {
            panic!("expected title clear");
        };
        assert!(cleared_title.is_empty());
        clear_reply
            .send(Ok(Output {
                detail: Detail::parse(&detail(), "thread", "u").unwrap(),
                follows: Follows {
                    active: vec![],
                    paused: vec![],
                    hears_follows: true,
                    can_follow: true,
                },
            }))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        rt.frame(1. / 60.);
        assert!(!rt.state.reader.controls.editing);
        assert_eq!(rt.state.reader.controls.title.text, "");
        assert_eq!(focused_key(&rt).as_deref(), Some("thread-title-clear"));

        // Enter in title input saves a valid title.
        rt.update(|_, tx| tx.focus("thread-title", false));
        rt.frame(1. / 60.);
        rt.paste("Roadmap");
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1. / 60.);
        let Command::Threads(_, _, Request::Title(saved_title), save_reply) =
            rx.try_recv().unwrap()
        else {
            panic!("expected title save on Enter");
        };
        assert_eq!(saved_title, "Roadmap");
        let mut renamed = detail();
        let renamed_str = renamed
            .to_string()
            .replace(r#""title":null"#, r#""title":"Roadmap""#)
            .replace(r#""computedTitle":"Ada""#, r#""computedTitle":"Roadmap""#);
        renamed = crate::local::json(&renamed_str).unwrap();
        save_reply
            .send(Ok(Output {
                detail: Detail::parse(&renamed, "thread", "u").unwrap(),
                follows: Follows {
                    active: vec![],
                    paused: vec![],
                    hears_follows: true,
                    can_follow: true,
                },
            }))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.reader.controls.title.text, "Roadmap");

        // Unconfirmed error clears detail, focuses Refresh, and preserves composer draft.
        let (px, py) = rt.find("thread-pin").unwrap();
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(1. / 60.);
        let Command::Threads(_, _, Request::Pin(false), pin_reply) = rx.try_recv().unwrap() else {
            panic!("expected unpin");
        };
        pin_reply.send(Err(Failure::Other)).unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.reader.controls.detail.is_none());
        assert_eq!(rt.state.reader.controls.notice, Some(MUTATION_ERROR));
        assert_eq!(focused_key(&rt).as_deref(), Some("thread-controls-refresh"));
        assert_eq!(scope.load(&profile).unwrap(), Some(draft.clone()));

        // Stale session reply (even Denied) is ignored and must not clear the draft.
        let (stale_tx, stale_rx) = mpsc::channel();
        rt.state.reader.controls.pending = Some(Pending {
            session: Session {
                link: Connection {
                    workspace: "w".into(),
                    boot: "old-boot".into(),
                    port: 1,
                    key: "k".into(),
                },
                user: "u".into(),
            },
            thread_id: "thread".into(),
            kind: RequestKind::Mutation,
            reply: stale_rx,
        });
        stale_tx.send(Err(Failure::Denied)).unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        assert!(rt.state.reader.is_thread("thread"));
        assert_eq!(scope.load(&profile).unwrap(), Some(draft.clone()));

        // Escape closes details without leaving conversation and focuses Conversation details.
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(esc.clone());
        rt.key_up(esc);
        rt.frame(1. / 60.);
        assert!(!rt.state.reader.controls.open);
        assert!(rt.state.reader.is_thread("thread"));
        assert!(rt.state.reader.can_compose());
        assert_eq!(focused_key(&rt).as_deref(), Some("thread-controls"));
        assert_eq!(scope.load(&profile).unwrap(), Some(draft));

        // Thread controls and Tasks buttons fit in the 720px row, and Tasks hides thread-controls.
        let controls_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thread-controls"))
            .unwrap();
        let tasks_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("thread-tasks"))
            .unwrap();
        assert!(controls_el.rect[0] + controls_el.rect[2] <= 720.);
        assert!(tasks_el.rect[0] + tasks_el.rect[2] <= 720.);
        rt.update(|s, tx| s.open_tasks("thread".into(), tx));
        rt.frame(1. / 60.);
        assert!(rt.find("thread-controls").is_none());

        fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn confirmed_denial_clears_draft_and_leaves_conversation() {
        let profile = std::env::temp_dir().join(new_key().unwrap());
        fs::create_dir(&profile).unwrap();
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
        scope
            .save(
                &profile,
                &Record {
                    text: "Secret draft".into(),
                    key: None,
                },
            )
            .unwrap();

        let (commands, rx) = mpsc::channel();
        let mut state = test_state(profile.clone(), session, commands);
        state.open_composer("thread");
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_thread_controls(tx));
        let Command::Threads(_, _, Request::Load, reply) = rx.try_recv().unwrap() else {
            panic!("expected load");
        };
        reply.send(Err(Failure::Denied)).unwrap();
        rt.update(|s, tx| assert!(s.poll_thread_controls(tx)));
        assert!(rt.state.reader.thread_id().is_none());
        assert_eq!(scope.load(&profile).unwrap(), None);
        fs::remove_dir_all(profile).unwrap();
    }
}
