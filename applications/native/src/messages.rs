use crate::{
    State,
    app::{Command, IDENTITY_CHANGED, Session, Status},
    local::json,
    reader::{button, object, string},
};
use rune::{Color, El, ScrollSpec, TextEdit, TextStyle, Tx, auto_grow, col, row, text, text_input};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::Duration,
};

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const UNCONFIRMED: &str = "Save unconfirmed. Check the conversation before saving again.";
const CHANGED: &str = "Message changed. Cancel and reopen the edit.";
const CONNECTION_CHANGED: &str = "Connection changed. Reopen the edit.";

#[derive(Clone, Debug, PartialEq, Eq)]
struct MentionRef {
    identity_id: String,
    display_name: String,
    source_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    thread: String,
    id: String,
    text: String,
    markdown_format: bool,
    refs: Vec<MentionRef>,
}

pub enum Request {
    Load { thread: String, id: String },
    Save { original: Snapshot, text: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Loaded(Snapshot),
    Saved,
    Uneditable,
    Changed,
    NotFound,
    ThreadDenied,
    AuthChanged,
    PreflightFailed,
    Refused(&'static str),
    Unknown,
}

pub type Reply = Sender<Outcome>;

#[derive(Default)]
pub struct Panel {
    generation: u64,
    active: Option<Active>,
}

struct Active {
    owner: (String, String),
    thread: String,
    id: String,
    stage: Stage,
    pending: Option<(u64, PendingKind, Receiver<Outcome>)>,
    notice: Option<&'static str>,
}

enum Stage {
    Loading,
    Editing { original: Snapshot, edit: TextEdit },
    Blocked { text: Option<String> },
    Uncertain { text: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Load,
    Save,
}

#[derive(Debug)]
enum ParseFailure {
    Uneditable,
    Unexpected,
}

impl Panel {
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.active = None;
    }

    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_saving(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| matches!(active.pending, Some((_, PendingKind::Save, _))))
    }

    fn is_uncertain(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| matches!(active.stage, Stage::Uncertain { .. }))
    }

    fn is_locked(&self) -> bool {
        self.is_saving() || self.is_uncertain()
    }

    pub fn preediting(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| match &active.stage {
                Stage::Editing { edit, .. } => edit.is_composing(),
                _ => false,
            })
    }
}

fn same_identity(owner: &(String, String), status: &Status) -> bool {
    match status {
        Ok(session) if !session.user.is_empty() => {
            (&session.link.workspace, &session.user) == (&owner.0, &owner.1)
        }
        Err(message) => *message != IDENTITY_CHANGED,
        _ => false,
    }
}

fn unique_field<'a>(fields: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    let mut found = None;
    for (name, value) in fields {
        if name == key {
            if found.is_some() {
                return None;
            }
            found = Some(value);
        }
    }
    found
}

fn unique_str<'a>(fields: &'a [(String, Value)], key: &str) -> Option<&'a str> {
    unique_field(fields, key)?.as_str()
}

fn optional_null_field(fields: &[(String, Value)], key: &str) -> Result<bool, ()> {
    let mut found = None;
    for (name, value) in fields {
        if name == key {
            if found.is_some() {
                return Err(());
            }
            found = Some(value);
        }
    }
    match found {
        None | Some(Value::Null) => Ok(true),
        Some(_) => Ok(false),
    }
}

fn parse_mention_refs(value: &Value) -> Option<Vec<MentionRef>> {
    value
        .as_array()?
        .iter()
        .map(|item| {
            let fields = item.as_object()?;
            if fields.len() != 4 || unique_str(fields, "kind") != Some("mention") {
                return None;
            }
            Some(MentionRef {
                identity_id: unique_str(fields, "identityId")
                    .filter(|s| !s.is_empty())?
                    .into(),
                display_name: unique_str(fields, "displayName")
                    .filter(|s| !s.is_empty())?
                    .into(),
                source_text: unique_str(fields, "sourceText")
                    .filter(|s| !s.is_empty())?
                    .into(),
            })
        })
        .collect()
}

fn preview_editable(row: &Value, user: &str) -> bool {
    if user.is_empty() {
        return false;
    }
    let Some(fields) = row.as_object() else {
        return false;
    };
    if unique_str(fields, "id").is_none_or(str::is_empty)
        || unique_str(fields, "threadId").is_none_or(str::is_empty)
        || unique_str(fields, "senderId") != Some(user)
        || unique_str(fields, "type") != Some("plain")
        || unique_field(fields, "redactedAt") != Some(&Value::Null)
        || optional_null_field(fields, "deletedAt") != Ok(true)
        || optional_null_field(fields, "resolvedAt") != Ok(true)
    {
        return false;
    }
    let Some(payload) = unique_field(fields, "payload").and_then(Value::as_object) else {
        return false;
    };
    plain_fields(payload, false).is_some()
}

fn plain_fields(
    fields: &[(String, Value)],
    allow_huddle: bool,
) -> Option<(&str, bool, Vec<MentionRef>)> {
    let mut body = None;
    let mut markdown = false;
    let mut refs = None;
    let mut huddle = false;
    for (name, value) in fields {
        match name.as_str() {
            "text" if body.is_none() => body = Some(value.as_str()?),
            "format" if !markdown && value.as_str() == Some("markdown") => markdown = true,
            "refs" if refs.is_none() => refs = Some(parse_mention_refs(value)?),
            "huddle" if allow_huddle && !huddle && !value.as_str()?.is_empty() => huddle = true,
            _ => return None,
        }
    }
    Some((body?, markdown, refs.unwrap_or_default()))
}

fn parse_editable_message(
    row: &Value,
    thread: &str,
    id: &str,
    user: &str,
) -> Result<Snapshot, ParseFailure> {
    if thread.is_empty() || id.is_empty() || user.is_empty() {
        return Err(ParseFailure::Unexpected);
    }
    let fields = row.as_object().ok_or(ParseFailure::Unexpected)?;
    if unique_str(fields, "id") != Some(id)
        || unique_str(fields, "threadId") != Some(thread)
        || unique_field(fields, "truncated") != Some(&Value::Bool(false))
    {
        return Err(ParseFailure::Unexpected);
    }
    let redacted_at = unique_field(fields, "redactedAt").ok_or(ParseFailure::Unexpected)?;
    let redacted_by_time = match redacted_at {
        Value::Null => false,
        Value::String(date) if !date.is_empty() => true,
        _ => return Err(ParseFailure::Unexpected),
    };
    let deleted_ok =
        optional_null_field(fields, "deletedAt").map_err(|_| ParseFailure::Unexpected)?;
    let resolved_ok =
        optional_null_field(fields, "resolvedAt").map_err(|_| ParseFailure::Unexpected)?;
    if redacted_by_time
        || !deleted_ok
        || !resolved_ok
        || unique_str(fields, "senderId") != Some(user)
        || unique_str(fields, "type") != Some("plain")
    {
        return Err(ParseFailure::Uneditable);
    }
    let payload = unique_field(fields, "payload")
        .and_then(Value::as_object)
        .ok_or(ParseFailure::Unexpected)?;
    let (text, markdown_format, refs) =
        plain_fields(payload, false).ok_or(ParseFailure::Uneditable)?;
    Ok(Snapshot {
        thread: thread.into(),
        id: id.into(),
        text: text.into(),
        markdown_format,
        refs,
    })
}

fn verify_saved_message(
    data: &Value,
    thread: &str,
    id: &str,
    user: &str,
    expected_text: &str,
) -> Outcome {
    let Some(root) = data.as_object() else {
        return Outcome::Unknown;
    };
    let Some(target_thread) = unique_field(root, "thread").and_then(Value::as_object) else {
        return Outcome::Unknown;
    };
    if unique_str(target_thread, "id") != Some(thread) {
        return Outcome::Unknown;
    }
    match unique_field(target_thread, "deletedAt") {
        Some(Value::Null) => {}
        Some(Value::String(date)) if !date.is_empty() => return Outcome::ThreadDenied,
        _ => return Outcome::Unknown,
    }
    let Some(message) = unique_field(root, "message").and_then(Value::as_object) else {
        return Outcome::Unknown;
    };
    if unique_str(message, "id") != Some(id)
        || unique_str(message, "threadId") != Some(thread)
        || unique_str(message, "senderId") != Some(user)
        || unique_str(message, "type") != Some("plain")
        || optional_null_field(message, "resolvedAt") != Ok(true)
    {
        return Outcome::Unknown;
    }
    match unique_field(message, "deletedAt") {
        Some(Value::Null) => {}
        Some(Value::String(date)) if !date.is_empty() => return Outcome::Changed,
        _ => return Outcome::Unknown,
    }
    match unique_field(message, "redactedAt") {
        Some(Value::Null) => {}
        Some(Value::String(date)) if !date.is_empty() => return Outcome::Changed,
        _ => return Outcome::Unknown,
    }
    let Some(payload) = unique_field(message, "payload").and_then(Value::as_object) else {
        return Outcome::Unknown;
    };
    if unique_field(payload, "redacted") == Some(&Value::Bool(true)) {
        return Outcome::Changed;
    }
    match plain_fields(payload, true) {
        Some((body, _, _)) if body == expected_text => Outcome::Saved,
        _ => Outcome::Unknown,
    }
}

fn exchange(
    client: &Client,
    session: &Session,
    path: &str,
    body: Value,
    write: bool,
) -> Result<Value, Outcome> {
    let fallback = if write {
        Outcome::Unknown
    } else {
        Outcome::PreflightFailed
    };
    let request = HttpRequest::post(format!("http://127.0.0.1:{}/api/{path}", session.link.port))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| fallback_outcome(write))?;
    let status = response.status();
    match status {
        401 | 403 => return Err(Outcome::AuthChanged),
        200 | 400 | 422 => {}
        _ => return Err(fallback),
    }
    let bytes = response
        .read_to_end_limited(MAX_RESPONSE_BYTES)
        .map_err(|_| fallback_outcome(write))?;
    let root = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or_else(|| fallback_outcome(write))?;
    let fields = root.as_object().ok_or_else(|| fallback_outcome(write))?;
    let ok = unique_field(fields, "ok").and_then(Value::as_bool);
    match (status, ok) {
        (200, Some(true)) => unique_field(fields, "data")
            .cloned()
            .ok_or_else(|| fallback_outcome(write)),
        (400, None) if write && unique_str(fields, "code") == Some("VALIDATION_ERROR") => {
            Err(Outcome::Refused("Check the message text."))
        }
        (422, Some(false)) => {
            let problems = unique_field(fields, "problems")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| fallback_outcome(write))?;
            let codes = problems
                .iter()
                .map(|problem| {
                    problem
                        .as_object()
                        .and_then(|fields| unique_str(fields, "code"))
                        .filter(|code| !code.trim().is_empty())
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| fallback_outcome(write))?;
            if codes.contains(&"no_person") {
                return Err(Outcome::AuthChanged);
            }
            if write {
                if codes
                    .iter()
                    .any(|code| matches!(*code, "not_a_member" | "thread_deleted"))
                {
                    Err(Outcome::ThreadDenied)
                } else if codes.contains(&"not_found") {
                    Err(Outcome::NotFound)
                } else if codes.iter().any(|code| {
                    matches!(
                        *code,
                        "message_changed" | "not_your_message" | "message_immutable"
                    )
                }) {
                    Err(Outcome::Changed)
                } else if codes.contains(&"text_too_long") {
                    Err(Outcome::Refused("Message is too long."))
                } else {
                    Err(Outcome::Refused("Server refused the edit."))
                }
            } else if codes.contains(&"not_found") {
                Err(Outcome::NotFound)
            } else if codes.contains(&"message_too_large") {
                Err(Outcome::Refused("This message is too large to edit."))
            } else {
                Err(Outcome::PreflightFailed)
            }
        }
        _ => Err(fallback),
    }
}

fn fallback_outcome(write: bool) -> Outcome {
    if write {
        Outcome::Unknown
    } else {
        Outcome::PreflightFailed
    }
}

impl Request {
    pub fn run(self, client: &Client, session: &Session, verified: impl Fn() -> bool) -> Outcome {
        if session.user.is_empty() {
            return Outcome::AuthChanged;
        }
        match self {
            Self::Load { thread, id } => {
                if thread.is_empty() || id.is_empty() {
                    return Outcome::PreflightFailed;
                }
                let data = match exchange(
                    client,
                    session,
                    "reads/read_message",
                    object([
                        ("threadId", thread.as_str().into()),
                        ("messageId", id.as_str().into()),
                    ]),
                    false,
                ) {
                    Ok(data) => data,
                    Err(outcome) => {
                        return if !verified() {
                            Outcome::AuthChanged
                        } else {
                            outcome
                        };
                    }
                };
                if !verified() {
                    return Outcome::AuthChanged;
                }
                let Some(message) = data
                    .as_object()
                    .and_then(|fields| unique_field(fields, "message"))
                else {
                    return Outcome::PreflightFailed;
                };
                match parse_editable_message(message, &thread, &id, &session.user) {
                    Ok(snapshot) => Outcome::Loaded(snapshot),
                    Err(ParseFailure::Uneditable) => Outcome::Uneditable,
                    Err(ParseFailure::Unexpected) => Outcome::PreflightFailed,
                }
            }
            Self::Save { original, text } => {
                if !crate::composer::valid_text(&text) {
                    return Outcome::Refused("Check the message text.");
                }
                let data = match exchange(
                    client,
                    session,
                    "reads/read_message",
                    object([
                        ("threadId", original.thread.as_str().into()),
                        ("messageId", original.id.as_str().into()),
                    ]),
                    false,
                ) {
                    Ok(data) => data,
                    Err(outcome) => {
                        return if !verified() {
                            Outcome::AuthChanged
                        } else {
                            outcome
                        };
                    }
                };
                let Some(message) = data
                    .as_object()
                    .and_then(|fields| unique_field(fields, "message"))
                else {
                    return if !verified() {
                        Outcome::AuthChanged
                    } else {
                        Outcome::PreflightFailed
                    };
                };
                match parse_editable_message(message, &original.thread, &original.id, &session.user)
                {
                    Ok(current) if current == original => {}
                    Ok(_) | Err(ParseFailure::Uneditable) => {
                        return if !verified() {
                            Outcome::AuthChanged
                        } else {
                            Outcome::Changed
                        };
                    }
                    Err(ParseFailure::Unexpected) => {
                        return if !verified() {
                            Outcome::AuthChanged
                        } else {
                            Outcome::PreflightFailed
                        };
                    }
                }
                if !verified() {
                    return Outcome::AuthChanged;
                }
                let outcome = match exchange(
                    client,
                    session,
                    "actions/send_message",
                    object([
                        ("threadId", original.thread.as_str().into()),
                        ("messageId", original.id.as_str().into()),
                        ("text", text.as_str().into()),
                    ]),
                    true,
                ) {
                    Ok(data) => verify_saved_message(
                        &data,
                        &original.thread,
                        &original.id,
                        &session.user,
                        &text,
                    ),
                    Err(outcome) => outcome,
                };
                if !verified() {
                    if outcome == Outcome::AuthChanged {
                        Outcome::AuthChanged
                    } else {
                        Outcome::Unknown
                    }
                } else {
                    outcome
                }
            }
        }
    }
}

impl State {
    pub fn suspend_message_edit(&mut self, next: &Status) {
        let Some(active) = &mut self.messages.active else {
            return;
        };
        if !same_identity(&active.owner, next) {
            self.messages.reset();
            return;
        }
        if next.is_err() && matches!(active.pending, Some((_, PendingKind::Load, _))) {
            self.messages.reset();
        }
    }

    fn restore_message_focus(&self, thread: &str, id: &str, tx: &mut Tx) {
        let can_focus_edit = self
            .status
            .as_ref()
            .ok()
            .filter(|session| !session.user.is_empty())
            .is_some_and(|session| {
                self.reader
                    .message_row(thread, id)
                    .is_some_and(|row| preview_editable(row, &session.user))
            });
        if can_focus_edit {
            tx.focus(format!("edit-{id}"), false);
        } else {
            tx.focus_when_shown("message-draft", false);
        }
    }

    fn open_message_edit(&mut self, thread: String, id: String, tx: &mut Tx) {
        if self.messages.is_locked() || thread.is_empty() || id.is_empty() {
            return;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        if session.user.is_empty() || !self.reader.is_thread(&thread) {
            return;
        }
        if let Some(active) = &self.messages.active
            && active.thread == thread
            && active.id == id
            && matches!(active.stage, Stage::Editing { .. })
            && active.pending.is_none()
        {
            tx.focus("message-edit", false);
            return;
        }
        let owner = (session.link.workspace.clone(), session.user.clone());
        self.messages.generation = self.messages.generation.wrapping_add(1);
        let generation = self.messages.generation;
        let (reply, response) = mpsc::channel();
        if commands
            .send(Command::Message(
                session.clone(),
                Request::Load {
                    thread: thread.clone(),
                    id: id.clone(),
                },
                reply,
            ))
            .is_err()
        {
            return;
        }
        tx.clear_text_selection();
        self.messages.active = Some(Active {
            owner,
            thread,
            id,
            stage: Stage::Loading,
            pending: Some((generation, PendingKind::Load, response)),
            notice: None,
        });
        tx.focus("cancel-message-edit", false);
    }

    pub fn cancel_message_edit(&mut self, tx: &mut Tx) {
        if self.messages.is_saving() {
            return;
        }
        let target = self
            .messages
            .active
            .as_ref()
            .map(|active| (active.thread.clone(), active.id.clone()));
        self.messages.reset();
        if let Some((thread, id)) = target {
            self.restore_message_focus(&thread, &id, tx);
        }
    }

    fn can_save_message_edit(&self) -> bool {
        if !self.reader.can_compose() {
            return false;
        }
        let Ok(session) = &self.status else {
            return false;
        };
        if session.user.is_empty() {
            return false;
        }
        let Some(active) = &self.messages.active else {
            return false;
        };
        if (&session.link.workspace, &session.user) != (&active.owner.0, &active.owner.1)
            || !self.reader.is_thread(&active.thread)
            || active.pending.is_some()
        {
            return false;
        }
        match &active.stage {
            Stage::Editing { edit, .. } => {
                !edit.is_composing() && crate::composer::valid_text(&edit.text)
            }
            _ => false,
        }
    }

    fn save_message_edit(&mut self) {
        if !self.can_save_message_edit() {
            return;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        let Some(active) = &mut self.messages.active else {
            return;
        };
        let Stage::Editing { original, edit } = &active.stage else {
            return;
        };
        let generation = self.messages.generation.wrapping_add(1);
        let (reply, response) = mpsc::channel();
        if commands
            .send(Command::Message(
                session.clone(),
                Request::Save {
                    original: original.clone(),
                    text: edit.text.clone(),
                },
                reply,
            ))
            .is_ok()
        {
            self.messages.generation = generation;
            active.pending = Some((generation, PendingKind::Save, response));
            active.notice = None;
        }
    }

    pub fn poll_message_edit(&mut self, tx: &mut Tx) -> bool {
        let Some(active) = &mut self.messages.active else {
            return false;
        };
        let Some((generation, kind, receiver)) = &active.pending else {
            return false;
        };
        let generation = *generation;
        let kind = *kind;
        let outcome = match receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => fallback_outcome(kind == PendingKind::Save),
        };
        active.pending = None;
        if generation != self.messages.generation {
            return true;
        }
        if !same_identity(&active.owner, &self.status) || !self.reader.is_thread(&active.thread) {
            self.messages.reset();
            return true;
        }
        let thread = active.thread.clone();
        let id = active.id.clone();
        match (kind, outcome) {
            (PendingKind::Load, Outcome::Loaded(snapshot))
                if snapshot.thread == thread && snapshot.id == id =>
            {
                let edit = TextEdit::new(&snapshot.text);
                active.stage = Stage::Editing {
                    original: snapshot,
                    edit,
                };
                active.notice = None;
                tx.focus("message-edit", false);
            }
            (PendingKind::Load, Outcome::Uneditable) => {
                active.stage = Stage::Blocked { text: None };
                active.notice = Some("This message cannot be edited.");
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Load, Outcome::NotFound) => {
                active.stage = Stage::Blocked { text: None };
                active.notice = Some("Message unavailable.");
                self.refresh_after_send(&thread, false, tx);
                tx.wake_after(Duration::ZERO);
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Load, Outcome::AuthChanged) => {
                active.stage = Stage::Blocked { text: None };
                active.notice = Some(CONNECTION_CHANGED);
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Load, Outcome::Refused(notice)) => {
                active.stage = Stage::Blocked { text: None };
                active.notice = Some(notice);
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Load, _) => {
                active.stage = Stage::Blocked { text: None };
                active.notice = Some("Could not load message. Try again.");
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Save, Outcome::Saved) => {
                self.messages.reset();
                self.refresh_after_send(&thread, false, tx);
                tx.wake_after(Duration::ZERO);
                self.restore_message_focus(&thread, &id, tx);
            }
            (PendingKind::Save, Outcome::ThreadDenied) => {
                let scope = crate::draft::Scope {
                    workspace: active.owner.0.clone(),
                    user: active.owner.1.clone(),
                    thread,
                };
                let cleared = scope.clear(&self.profile).is_ok();
                self.composer = Default::default();
                self.thread_denied(cleared);
            }
            (PendingKind::Save, Outcome::NotFound) => {
                let saved = match &active.stage {
                    Stage::Editing { edit, .. } => Some(edit.text.clone()),
                    _ => None,
                };
                active.stage = Stage::Blocked { text: saved };
                active.notice = Some("Message unavailable.");
                self.refresh_after_send(&thread, false, tx);
                tx.wake_after(Duration::ZERO);
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Save, Outcome::Changed | Outcome::Uneditable) => {
                let saved = match &active.stage {
                    Stage::Editing { edit, .. } => Some(edit.text.clone()),
                    _ => None,
                };
                active.stage = Stage::Blocked { text: saved };
                active.notice = Some(CHANGED);
                self.refresh_after_send(&thread, false, tx);
                tx.wake_after(Duration::ZERO);
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Save, Outcome::Refused(notice)) => {
                active.notice = Some(notice);
                tx.focus("message-edit", false);
            }
            (PendingKind::Save, Outcome::PreflightFailed) => {
                active.notice = Some("Could not verify message. Try again.");
                tx.focus("save-message-edit", false);
            }
            (PendingKind::Save, Outcome::AuthChanged) => {
                active.notice = Some("Connection changed. Try saving again.");
                tx.focus("cancel-message-edit", false);
            }
            (PendingKind::Save, Outcome::Unknown | Outcome::Loaded(_)) => {
                let saved = match &active.stage {
                    Stage::Editing { edit, .. } => edit.text.clone(),
                    _ => String::new(),
                };
                active.stage = Stage::Uncertain { text: saved };
                active.notice = Some(UNCONFIRMED);
                self.refresh_after_send(&thread, false, tx);
                tx.wake_after(Duration::ZERO);
                tx.focus("cancel-message-edit", false);
            }
        }
        true
    }
}

pub fn controls(state: &State, row: &Value, item: El) -> El {
    let Ok(session) = &state.status else {
        return item;
    };
    if !preview_editable(row, &session.user) {
        return item;
    }
    let Some(thread) = string(row, "threadId").filter(|s| !s.is_empty()) else {
        return item;
    };
    let Some(id) = string(row, "id").filter(|s| !s.is_empty()) else {
        return item;
    };
    let enabled = !state.messages.is_locked();
    let thread = thread.to_owned();
    let id_owned = id.to_owned();
    item.child(
        button(format!("edit-{id}"), "Edit")
            .focusable(enabled)
            .disabled(!enabled)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.open_message_edit(thread.clone(), id_owned.clone(), tx);
            }),
    )
}

fn readonly_copy(body: &str) -> El {
    col().h(60.).w_full().scroll(ScrollSpec::default()).child(
        text(body.to_owned())
            .key("message-edit-readonly")
            .color(Color::srgb(INK))
            .wrap()
            .selectable(true),
    )
}

pub fn view(state: &State) -> Option<El> {
    let active = state.messages.active.as_ref()?;
    let Ok(session) = &state.status else {
        return None;
    };
    if session.user.is_empty()
        || (&session.link.workspace, &session.user) != (&active.owner.0, &active.owner.1)
        || !state.reader.is_thread(&active.thread)
    {
        return None;
    }
    let muted = Color::srgb(MUTED);
    let mut panel = col().w_full().gap(6.).child(
        text("Edit message")
            .font(TextStyle::new(14., 650.))
            .color(Color::srgb(INK)),
    );
    match &active.stage {
        Stage::Loading => {
            panel = panel.child(text("Loading message…").color(muted)).child(
                button("cancel-message-edit", "Cancel edit").on_press(State::cancel_message_edit),
            );
        }
        Stage::Editing { edit, .. }
            if matches!(active.pending, Some((_, PendingKind::Save, _))) =>
        {
            panel = panel
                .child(readonly_copy(&edit.text))
                .child(text("Saving edit…").color(muted));
        }
        Stage::Editing { edit, .. } => {
            let enabled = state.can_save_message_edit();
            panel = panel
                .child(
                    auto_grow(
                        text_input(edit, TextStyle::new(15., 400.))
                            .key("message-edit")
                            .label("Edit message")
                            .return_inserts_newline(true)
                            .indent_with_tab(false)
                            .on_edit_opt(|s: &mut State| {
                                let active = s.messages.active.as_mut()?;
                                if active.pending.is_some() {
                                    return None;
                                }
                                match &mut active.stage {
                                    Stage::Editing { edit, .. } => Some(edit),
                                    _ => None,
                                }
                            })
                            .on_submit(|s: &mut State, _| s.save_message_edit())
                            .color(Color::srgb(INK))
                            .w_full(),
                        2,
                        5,
                    )
                    .key("message-edit-scroll"),
                )
                .child(
                    row()
                        .gap(8.)
                        .child(
                            button("save-message-edit", "Save edit")
                                .focusable(enabled)
                                .disabled(!enabled)
                                .on_press(|s: &mut State| s.save_message_edit()),
                        )
                        .child(
                            button("cancel-message-edit", "Cancel edit")
                                .on_press(State::cancel_message_edit),
                        ),
                );
            if edit.text.encode_utf16().count() > 16_384 {
                panel = panel.child(text("Message is too long.").color(muted));
            }
        }
        Stage::Blocked { text: saved } => {
            if let Some(body) = saved.as_deref().filter(|s| !s.is_empty()) {
                panel = panel.child(readonly_copy(body));
            }
            panel = panel.child(
                button("cancel-message-edit", "Cancel edit").on_press(State::cancel_message_edit),
            );
        }
        Stage::Uncertain { text: saved } => {
            if !saved.is_empty() {
                panel = panel.child(readonly_copy(saved));
            }
            panel = panel.child(
                button("cancel-message-edit", "Cancel edit").on_press(State::cancel_message_edit),
            );
        }
    }
    if let Some(notice) = active.notice {
        panel = panel.child(text(notice).key("message-edit-notice").color(muted).wrap());
    }
    Some(panel)
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
