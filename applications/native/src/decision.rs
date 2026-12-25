use crate::{
    app::Session,
    draft::{Record, Scope, new_key},
    local::json,
};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{
    fs::{DirBuilder, File},
    io::{self, ErrorKind},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Option(String),
    Text(String),
    Approve,
    Reject(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Current,
    Historical,
    Standalone,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent {
        message_id: String,
        effect: Option<Effect>,
    },
    Unknown,
    Authentication,
    Denied,
    Stale,
    Refused(String),
}

pub struct Target<'a> {
    session: &'a Session,
    profile: &'a Path,
    thread: &'a str,
    target: &'a str,
    scope: Scope,
}

impl<'a> Target<'a> {
    pub fn new(profile: &'a Path, session: &'a Session, thread: &'a str, target: &'a str) -> Self {
        let mut scope = session.scope(thread);
        // The byte length makes the thread and target tuple unambiguous.
        scope.thread = format!("{}:{thread}{target}", thread.len());
        Self {
            session,
            profile,
            thread,
            target,
            scope,
        }
    }

    fn directory(&self) -> PathBuf {
        self.profile.join("decisions")
    }

    pub fn load(&self) -> io::Result<Option<Record>> {
        self.scope.load(&self.directory())
    }

    fn store(&self, record: &Record) -> io::Result<()> {
        let directory = self.directory();
        match DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => File::open(self.profile)?.sync_all()?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        self.scope.save(&directory, record)
    }

    pub fn save_draft(&self, decision: &Decision) -> io::Result<()> {
        if self.load()?.is_some_and(|record| record.key.is_some()) {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "Decision is pending",
            ));
        }
        let (kind, fields) = match decision {
            Decision::Option(option) => ("answer", vec![("option", option.as_str())]),
            Decision::Text(text) => ("answer", vec![("text", text.as_str())]),
            Decision::Approve => ("verdict", vec![("decision", "approve")]),
            Decision::Reject(note) => (
                "verdict",
                vec![("decision", "reject"), ("note", note.as_str())],
            ),
        };
        let mut payload = vec![("resolvesMessageId".into(), self.target.into())];
        payload.extend(
            fields
                .into_iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
        self.store(&Record {
            text: Value::Object(vec![
                ("threadId".into(), self.thread.into()),
                (kind.into(), Value::Object(payload)),
            ])
            .to_string(),
            key: None,
        })
    }

    pub fn discard(&self) -> io::Result<()> {
        self.scope.clear(&self.directory())
    }

    pub fn send(&self, client: &Client) -> io::Result<Outcome> {
        if self.session.user.is_empty() {
            return Ok(Outcome::Authentication);
        }
        let mut record = self.require_record(false)?;
        let mut fields = self.body(&record)?.as_object().unwrap().to_vec();
        let key = new_key()?;
        fields.push(("clientKey".into(), key.as_str().into()));
        record.text = Value::Object(fields).to_string();
        record.key = Some(key);
        self.store(&record)?;
        self.exchange(client, record, false)
    }

    pub fn reconcile(&self, client: &Client) -> io::Result<Outcome> {
        if self.session.user.is_empty() {
            return Ok(Outcome::Authentication);
        }
        self.exchange(client, self.require_record(true)?, true)
    }

    pub fn retry(&self, client: &Client) -> io::Result<Outcome> {
        if self.session.user.is_empty() {
            return Ok(Outcome::Authentication);
        }
        self.exchange(client, self.require_record(true)?, false)
    }

    fn require_record(&self, pending: bool) -> io::Result<Record> {
        self.load()?
            .filter(|record| record.key.is_some() == pending)
            .ok_or_else(|| {
                io::Error::new(ErrorKind::NotFound, "No decision in the requested state")
            })
    }

    fn body(&self, record: &Record) -> io::Result<Value> {
        json(&record.text)
            .filter(|body| {
                let Some(fields) = body.as_object() else {
                    return false;
                };
                let Some((kind, payload)) = fields.get(1) else {
                    return false;
                };
                if fields.len() != 2 + usize::from(record.key.is_some())
                    || string(body, "threadId") != Some(self.thread)
                    || string(body, "clientKey") != record.key.as_deref()
                    || string(payload, "resolvesMessageId") != Some(self.target)
                    || self.thread.is_empty()
                    || self.target.is_empty()
                {
                    return false;
                }
                let Some(payload_fields) = payload.as_object() else {
                    return false;
                };
                match (kind.as_str(), payload_fields.len()) {
                    ("answer", 2) => {
                        string(payload, "option").is_some_and(|s| !s.is_empty())
                            || string(payload, "text").is_some_and(valid_text)
                    }
                    ("verdict", 2) => string(payload, "decision") == Some("approve"),
                    ("verdict", 3) => {
                        string(payload, "decision") == Some("reject")
                            && string(payload, "note").is_some_and(valid_text)
                    }
                    _ => false,
                }
            })
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "Invalid saved decision"))
    }

    fn exchange(&self, client: &Client, record: Record, lookup: bool) -> io::Result<Outcome> {
        if self.session.user.is_empty() {
            return Ok(Outcome::Authentication);
        }
        let key = record.key.as_deref().unwrap();
        let body = self.body(&record)?;
        let (kind, expected) = &body.as_object().unwrap()[1];
        let lookup_body = Value::Object(vec![
            ("threadId".into(), self.thread.into()),
            ("clientKey".into(), key.into()),
        ]);
        let read = || {
            post(
                client,
                self.session,
                "reads/read_message",
                &lookup_body.to_string(),
            )
        };
        let outcome = match if lookup {
            read()
        } else {
            post(client, self.session, "actions/send_message", &record.text)
        } {
            Ok(data) => self
                .ack(&data, key, kind, expected, lookup)
                .unwrap_or(Outcome::Unknown),
            Err(Outcome::Refused(code)) if code == "not_found" && !lookup => match read() {
                Ok(data) if data.get("message") == Some(&Value::Null) => {
                    if self.load()?.as_ref() == Some(&record) {
                        self.discard()?;
                    }
                    return Ok(Outcome::Stale);
                }
                Ok(data) => self
                    .ack(&data, key, kind, expected, true)
                    .unwrap_or(Outcome::Unknown),
                Err(Outcome::Refused(code)) if code == "not_found" => Outcome::Denied,
                Err(Outcome::Refused(_) | Outcome::Stale) => Outcome::Unknown,
                Err(other) => other,
            },
            Err(Outcome::Refused(code)) if code == "not_found" => Outcome::Denied,
            Err(Outcome::Refused(_) | Outcome::Stale) if lookup => Outcome::Unknown,
            Err(other) => other,
        };
        match &outcome {
            Outcome::Sent { .. } | Outcome::Denied => {
                if self.load()?.as_ref() == Some(&record) {
                    self.discard()?;
                }
            }
            Outcome::Stale | Outcome::Refused(_) => {
                if self.load()?.as_ref() == Some(&record) {
                    let mut draft = body.as_object().unwrap().to_vec();
                    draft.retain(|(name, _)| name != "clientKey");
                    self.store(&Record {
                        text: Value::Object(draft).to_string(),
                        key: None,
                    })?;
                }
            }
            Outcome::Authentication | Outcome::Unknown => {}
        }
        Ok(outcome)
    }

    fn ack(
        &self,
        data: &Value,
        key: &str,
        kind: &str,
        expected: &Value,
        lookup: bool,
    ) -> Option<Outcome> {
        let message = data.get("message")?;
        let id = string(message, "id").filter(|id| !id.trim().is_empty())?;
        if string(message, "threadId")? != self.thread
            || string(message, "senderId")? != self.session.user
            || string(message, "clientKey")? != key
        {
            return None;
        }
        let payload = message.get("payload")?;
        if !lookup {
            let thread = data.get("thread")?;
            if string(thread, "id")? != self.thread {
                return None;
            }
            if string(thread, "deletedAt").is_some_and(|date| !date.is_empty()) {
                return Some(Outcome::Denied);
            }
            if thread.get("deletedAt")? != &Value::Null {
                return None;
            }
        }
        if string(message, "type")? != kind
            || (lookup && message.get("truncated")?.as_bool() != Some(false))
        {
            return None;
        }
        match message.get("deletedAt") {
            Some(Value::String(date)) if !date.is_empty() => return Some(Outcome::Denied),
            Some(Value::Null) => {}
            None if lookup => {}
            _ => return None,
        }
        if string(message, "redactedAt").is_some_and(|date| !date.is_empty())
            || payload.get("redacted").and_then(Value::as_bool) == Some(true)
        {
            return Some(Outcome::Denied);
        }
        if message.get("redactedAt")? != &Value::Null {
            return None;
        }
        let effect = if kind == "verdict" {
            let source = if lookup { payload } else { data };
            let effect = string(source, "verdictEffect")?;
            if !lookup
                && payload.get("verdictEffect").is_some()
                && string(payload, "verdictEffect") != Some(effect)
            {
                return None;
            }
            Some(match effect {
                "current" => Effect::Current,
                "historical" => Effect::Historical,
                "standalone" => Effect::Standalone,
                _ => return None,
            })
        } else {
            None
        };
        let mut actual = payload.as_object()?.to_vec();
        if effect.is_some() {
            actual.retain(|(name, _)| name != "verdictEffect");
        }
        let expected = expected.as_object()?;
        if actual.len() != expected.len()
            || !expected
                .iter()
                .all(|(name, value)| payload.get(name) == Some(value))
        {
            return None;
        }
        Some(Outcome::Sent {
            message_id: id.into(),
            effect,
        })
    }
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.encode_utf16().count() <= 2048
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn post(client: &Client, session: &Session, path: &str, body: &str) -> Result<Value, Outcome> {
    let link = &session.link;
    let request = Request::post(format!("{}/api/{path}", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.as_bytes().to_vec());
    let response = crate::transport::send(client, &request).map_err(|_| Outcome::Unknown)?;
    let status = response.status();
    match status {
        401 | 403 => return Err(Outcome::Authentication),
        200 | 400 | 422 => {}
        _ => return Err(Outcome::Unknown),
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Outcome::Unknown)?;
    let root = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Outcome::Unknown)?;
    match (status, root.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => root.get("data").cloned().ok_or(Outcome::Unknown),
        (400, None) if string(&root, "code") == Some("VALIDATION_ERROR") => {
            Err(Outcome::Refused("VALIDATION_ERROR".into()))
        }
        (422, Some(false)) => {
            let problems = root
                .get("problems")
                .and_then(Value::as_array)
                .ok_or(Outcome::Unknown)?;
            let codes = problems
                .iter()
                .map(|p| string(p, "code").filter(|s| !s.trim().is_empty()))
                .collect::<Option<Vec<_>>>()
                .ok_or(Outcome::Unknown)?;
            let first = codes.first().ok_or(Outcome::Unknown)?;
            Err(if codes.contains(&"no_person") {
                Outcome::Authentication
            } else if codes
                .iter()
                .any(|code| matches!(*code, "not_a_member" | "thread_deleted"))
            {
                Outcome::Denied
            } else if codes.contains(&"not_found") {
                Outcome::Refused("not_found".into())
            } else if codes.iter().any(|code| {
                matches!(
                    *code,
                    "verdict_race"
                        | "message_changed"
                        | "idempotency_conflict"
                        | "verdict_foreign_review"
                        | "verdict_not_review"
                        | "answer_not_questionnaire"
                        | "answer_unknown_option"
                )
            }) {
                Outcome::Stale
            } else {
                Outcome::Refused((*first).into())
            })
        }
        _ => Err(Outcome::Unknown),
    }
}

#[cfg(test)]
#[path = "decision_tests.rs"]
mod tests;
