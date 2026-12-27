use crate::{
    State,
    app::Session,
    knowledge::DocumentView,
    navigation::{self, Pending, Request},
    reader::{Failure, object, post, string},
};
use rune::{Color, El, Tx, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::time::Duration;

fn call(c: &Client, s: &Session, n: &str, b: Value) -> Result<Value, Failure> {
    post(c, &s.link, &format!("/api/actions/{n}"), b)
}

pub fn resolution(m: &Value) -> Option<bool> {
    let red = m.get("payload").and_then(|p| p.get("redacted")) == Some(&Value::Bool(true));
    let live = matches!(m.get("deletedAt"), None | Some(Value::Null))
        && matches!(m.get("redactedAt"), None | Some(Value::Null));
    if string(m, "type") != Some("plain") || red || !live {
        return None;
    }
    match m.get("resolvedAt") {
        None | Some(Value::Null) => Some(false),
        Some(Value::String(at)) if !at.is_empty() => Some(true),
        _ => None,
    }
}

const TEXT_GONE: &str =
    "The text this change is for has changed since. Propose it again on the new text.";
const STALE_SAVE: &str = "Someone else saved this document while you were writing. Your text is still here: copy it, then reload to see theirs.";
const DID_NOT_SAVE: &str = "That did not save.";
const DID_NOT_WORK: &str = "That did not work.";
const MUTED: u32 = 0x655e53;

/// Calls `edit_document` or `adjust_thread` as the old app does: returns `Ok(Ok(data))`
/// on 200, `Ok(Err(words))` on 422 with the old app's refusal wording, and `Err` otherwise.
fn call_decide(
    c: &Client,
    s: &Session,
    action: &str,
    body: Value,
) -> navigation::Result<Result<Value, String>> {
    let request = HttpRequest::post(format!("{}/api/actions/{action}", s.link.endpoint));
    let request = request
        .header("X-API-Key", &s.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(c, &request).map_err(|_| DECISION_ERROR)?;
    let status = response.status();
    if !matches!(status, 200 | 422) {
        return Err(DECISION_ERROR);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| DECISION_ERROR)?;
    let envelope = std::str::from_utf8(&bytes)
        .ok()
        .and_then(crate::local::json)
        .ok_or(DECISION_ERROR)?;
    match (status, envelope.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => Ok(Ok(envelope.get("data").cloned().ok_or(DECISION_ERROR)?)),
        (422, Some(false)) => {
            let first = envelope
                .get("problems")
                .and_then(Value::as_array)
                .and_then(|list| list.first());
            let code = first.and_then(|p| string(p, "code"));
            let message = first
                .and_then(|p| string(p, "message"))
                .filter(|m| !m.is_empty());
            let words = if action == "edit_document" {
                if code == Some("stale") {
                    STALE_SAVE.to_owned()
                } else {
                    message.unwrap_or(DID_NOT_SAVE).to_owned()
                }
            } else {
                message.unwrap_or(DID_NOT_WORK).to_owned()
            };
            Ok(Err(words))
        }
        _ => Err(DECISION_ERROR),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    doc: String,
    label: String,
    // The pinned range, counted in UTF-16 units.
    start: usize,
    end: usize,
    from: String,
    to: String,
}
impl Proposal {
    pub fn read(data: &Value) -> Option<Self> {
        let doc = string(data, "documentId")?;
        let m = data.get("message")?;
        let payload = m.get("payload")?;
        let change = payload.get("change")?;
        let anchor = payload.get("anchor")?;
        if resolution(m).is_none()
            || change.get("settled").is_some_and(|v| !v.is_null())
            || anchor
                .get("review")
                .is_some_and(|v| !matches!(v, Value::Null))
            || string(anchor, "part") != Some(doc)
        {
            return None;
        }
        let label = string(anchor, "label")?;
        let number = |spot: &Value, key| Some(spot.get(key)?.as_u64()? as usize);
        let (start, end) = match anchor.get("spot") {
            Some(spot) if string(spot, "kind") == Some("range") => {
                (number(spot, "start")?, number(spot, "end")?)
            }
            _ => (0, label.encode_utf16().count()),
        };
        Some(Self {
            doc: doc.into(),
            label: label.into(),
            start,
            end,
            from: string(change, "from")?.into(),
            to: string(change, "to")?.into(),
        })
    }

    /// `body` with the change put in where its text is now: at the pinned
    /// range, or else at the nearest copy of what was pinned.
    fn applied(&self, body: &str) -> Option<String> {
        let at = crate::comments::find_pin(body, &self.label, (self.start, self.end))?;
        (body[at.clone()] == self.from)
            .then(|| format!("{}{}{}", &body[..at.start], self.to, &body[at.end..]))
    }

    /// Writes the change into the document as it is now.
    fn apply(&self, c: &Client, s: &Session) -> navigation::Result<Result<(), String>> {
        let open = object([("id", self.doc.as_str().into())]);
        let raw = call(c, s, "open_document", open).map_err(|_| DECISION_ERROR)?;
        let doc = DocumentView::parse(&raw, &self.doc)?;
        let body = self.applied(&doc.body).ok_or(TEXT_GONE)?;
        let edit = object([
            ("id", self.doc.as_str().into()),
            ("version", doc.version.into()),
            ("body", body.as_str().into()),
        ]);
        call_decide(c, s, "edit_document", edit).map(|r| r.map(|_| ()))
    }
}

const DECISION_ERROR: &str = "Change unconfirmed. Reopen the proposal to check.";
#[derive(Clone)]
pub enum Action {
    Decide(String, String, Proposal, bool),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Decided(String, String, bool),
    Refused(String, String, String),
}

impl Request for Action {
    type Output = Output;
    fn writes(&self) -> bool {
        true
    }

    fn run(self, c: &Client, s: &Session) -> navigation::Result<Output> {
        let Self::Decide(t, id, proposal, apply) = self;
        if s.user.is_empty() {
            return Err(DECISION_ERROR);
        }
        if apply && let Err(words) = proposal.apply(c, s)? {
            return Ok(Output::Refused(t, id, words));
        }
        let state = if apply { "applied" } else { "dismissed" };
        let m = object([("id", id.as_str().into()), ("change", state.into())]);
        let body = object([("id", t.as_str().into()), ("message", m)]);
        let d = match call_decide(c, s, "adjust_thread", body)? {
            Ok(d) => d,
            Err(words) => return Ok(Output::Refused(t, id, words)),
        };
        let th = d.get("thread").ok_or(DECISION_ERROR)?;
        if string(th, "id") != Some(&t) || !matches!(th.get("deletedAt"), Some(Value::Null)) {
            return Err(DECISION_ERROR);
        }
        Ok(Output::Decided(t, id, apply))
    }
}

#[derive(Default)]
pub struct CommentPanel {
    pending: Option<Pending<Output>>,
    // The message whose button gets the focus back.
    target: Option<String>,
    notice: Option<(String, String)>,
}

impl CommentPanel {
    pub fn idle(&self) -> bool {
        self.pending.is_none()
    }
    pub(crate) fn version(&self) -> (bool, Option<(&str, &str)>) {
        (
            self.pending.is_some(),
            self.notice
                .as_ref()
                .map(|(id, n)| (id.as_str(), n.as_str())),
        )
    }
    #[cfg(test)]
    pub fn notice(&self, id: &str) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(x, _)| x == id)
            .map(|n| n.1.as_str())
    }
}
impl State {
    fn dispatch_act(&self, act: Action) -> Option<Pending<Output>> {
        match (&self.status, &self.commands) {
            (Ok(s), Some(c)) => navigation::dispatch(c, s, act),
            _ => None,
        }
    }

    pub(crate) fn request_comment(&mut self, action: Action, t: String, id: String) {
        let ok = self.navigation.is_home()
            && !(self.you.open || self.conversation.open || self.find.active)
            && self.reader.is_thread(&t)
            && self.reader.comment.pending.is_none()
            && self
                .reader
                .message_row(&t, &id)
                .and_then(resolution)
                .is_some();
        if !ok {
            return;
        }
        let pending = self.dispatch_act(action);
        let c = &mut self.reader.comment;
        c.notice = pending
            .is_none()
            .then_some((id.clone(), DECISION_ERROR.into()));
        c.target = pending.is_some().then_some(id);
        c.pending = pending;
    }

    pub fn poll_comment_resolution(&mut self, tx: &mut Tx) -> bool {
        let Some(res) = Pending::poll(&mut self.reader.comment.pending, DECISION_ERROR) else {
            return false;
        };
        let target = self.reader.comment.target.take();
        let refocus = match res {
            Ok(Output::Decided(t, id, apply)) if self.reader.is_thread(&t) => {
                let done = ["Change dismissed.", "Change applied."][usize::from(apply)];
                self.reader.comment.notice = Some((id.clone(), done.into()));
                Some((t, id))
            }
            Ok(Output::Refused(t, id, words)) if self.reader.is_thread(&t) => {
                self.reader.comment.notice = Some((id.clone(), words));
                Some((t, id))
            }
            Err(e) => target.map(|id| {
                self.reader.comment.notice = Some((id.clone(), e.into()));
                (self.reader.thread_id().unwrap_or_default().into(), id)
            }),
            _ => return true,
        };
        let ok = |t: &str, id: &str| {
            self.reader
                .message_row(t, id)
                .and_then(resolution)
                .is_some()
        };
        if let Some((t, id)) = refocus
            && ok(&t, &id)
        {
            tx.focus(format!("apply-change-{id}"), false);
        }
        self.reader.refresh_now();
        tx.wake_after(Duration::ZERO);
        true
    }
}

/// Why the last decision on a message's proposed change did not go through, or that it did.
pub fn comment(state: &State, message: &Value, mut base: El) -> El {
    if let Some(id) = string(message, "id")
        && let Some((x, notice)) = &state.reader.comment.notice
        && x == id
    {
        let words = text(notice.clone())
            .key(format!("resolve-notice-{id}"))
            .color(Color::srgb(MUTED))
            .wrap();
        base = base.child(words);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Output::*, *};
    use crate::local::{Connection, json};
    use std::io::{Read, Write};
    use std::{net::TcpListener, thread};

    // The old app's cases for finding a comment's text again and applying its change.
    #[test]
    fn a_change_is_applied_where_its_text_is_now() {
        const BODY: &str = "Trials run 14 days.\n\n- Most cancellations happen on day 13.";
        const LINE: &str = "Most cancellations happen on day 13.";
        let start = BODY.find(LINE).unwrap();
        let read = |label: &str, from: &str| {
            let data = object([
                ("documentId", "doc".into()),
                (
                    "message",
                    object([
                        ("type", "plain".into()),
                        (
                            "payload",
                            object([
                                (
                                    "change",
                                    object([("from", from.into()), ("to", "Day 13.".into())]),
                                ),
                                (
                                    "anchor",
                                    object([
                                        ("part", "doc".into()),
                                        ("label", label.into()),
                                        (
                                            "spot",
                                            object([
                                                ("kind", "range".into()),
                                                ("start", (start as u64).into()),
                                                ("end", ((start + LINE.len()) as u64).into()),
                                            ]),
                                        ),
                                    ]),
                                ),
                            ]),
                        ),
                    ]),
                ),
            ]);
            Proposal::read(&data).unwrap()
        };
        let change = read(LINE, LINE);
        let done = Some("Trials run 14 days.\n\n- Day 13.".to_owned());
        assert_eq!(change.applied(BODY), done);
        assert_eq!(
            change.applied(&format!("A new first line. 😀\n\n{BODY}")),
            done.map(|done| format!("A new first line. 😀\n\n{done}"))
        );
        // Of two copies the one nearest to where it was.
        let twice = format!("x{LINE}\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n{LINE}");
        assert_eq!(
            change.applied(&twice),
            Some(twice.replacen(LINE, "Day 13.", 1))
        );
        assert_eq!(change.applied("Something else entirely."), None);
        assert_eq!(read(LINE, "Most people stay.").applied(BODY), None);
    }

    #[test]
    fn proposal_refusals_keep_the_old_apps_words() {
        let cfg = rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None);
        let c = Client::with_config(cfg);
        let doc = r#"{"ok":true,"data":{"document":{"id":"d","title":"Doc","body":"Hi there","format":"markdown","version":3,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}}"#;
        let ok_edit = r#"{"ok":true,"data":{"document":{"id":"d","version":4}}}"#;
        let run_case = |replies: Vec<(&'static str, &'static str)>, apply: bool| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let srv = thread::spawn(move || {
                let mut seen = Vec::new();
                for (st, body) in replies {
                    let mut stream = l.accept().unwrap().0;
                    let req = crate::knowledge::tests::read_http_request(&mut stream);
                    crate::knowledge::tests::write_http(&mut stream, st, body);
                    let head = req.split_once("\r\n\r\n").unwrap().0;
                    seen.push(head.split([' ', '/']).nth(4).unwrap().to_owned());
                }
                seen
            });
            let s = Session {
                user: "u".into(),
                link: Connection {
                    workspace: "w".into(),
                    boot: "b".into(),
                    endpoint: crate::local::Endpoint::Local(port),
                    key: "k".into(),
                },
            };
            let p = Proposal {
                doc: "d".into(),
                label: "Hi".into(),
                start: 0,
                end: 2,
                from: "Hi".into(),
                to: "Ho".into(),
            };
            let res = Decide("t".into(), "m".into(), p, apply).run(&c, &s);
            (res, srv.join().unwrap())
        };
        // Stale document save shows the old stale copy and skips adjust_thread.
        let (res, seen) = run_case(
            vec![
                ("200 OK", doc),
                (
                    "422 Refused",
                    r#"{"ok":false,"problems":[{"code":"stale","message":"server stale"}]}"#,
                ),
            ],
            true,
        );
        assert_eq!(res, Ok(Refused("t".into(), "m".into(), STALE_SAVE.into())));
        assert_eq!(seen, ["open_document", "edit_document"]);
        // Other refused document save shows the server's message.
        let (res, seen) = run_case(
            vec![
                ("200 OK", doc),
                (
                    "422 Refused",
                    r#"{"ok":false,"problems":[{"code":"status_from_archived","message":"Reopen the document first."}]}"#,
                ),
            ],
            true,
        );
        assert_eq!(
            res,
            Ok(Refused(
                "t".into(),
                "m".into(),
                "Reopen the document first.".into()
            ))
        );
        assert_eq!(seen, ["open_document", "edit_document"]);
        // Refused document save without a message falls back to "That did not save."
        let (res, _) = run_case(
            vec![
                ("200 OK", doc),
                ("422 Refused", r#"{"ok":false,"problems":[{"code":"x"}]}"#),
            ],
            true,
        );
        assert_eq!(
            res,
            Ok(Refused("t".into(), "m".into(), DID_NOT_SAVE.into()))
        );
        // First call succeeds, second call refused -> server's words (e.g. change_settled).
        let (res, seen) = run_case(
            vec![
                ("200 OK", doc),
                ("200 OK", ok_edit),
                (
                    "422 Refused",
                    r#"{"ok":false,"problems":[{"code":"change_settled","message":"This proposed change is already applied."}]}"#,
                ),
            ],
            true,
        );
        assert_eq!(
            res,
            Ok(Refused(
                "t".into(),
                "m".into(),
                "This proposed change is already applied.".into()
            ))
        );
        assert_eq!(seen, ["open_document", "edit_document", "adjust_thread"]);
        // First call succeeds, second call transport/500 failure -> DECISION_ERROR.
        let (res, seen) = run_case(
            vec![
                ("200 OK", doc),
                ("200 OK", ok_edit),
                ("500 Error", r#"{"error":"boom"}"#),
            ],
            true,
        );
        assert_eq!(res, Err(DECISION_ERROR));
        assert_eq!(seen, ["open_document", "edit_document", "adjust_thread"]);
    }

    #[test]
    fn removed_and_settled_proposals_offer_nothing() {
        let offered = |fields: &str, payload: &str| {
            let raw = format!(
                r#"{{"documentId":"d","message":{{"type":"plain"{fields},"payload":{{"anchor":{{"part":"d","label":"a"}}{payload}}}}}}}"#
            );
            Proposal::read(&json(&raw).unwrap()).is_some()
        };
        let change = r#","change":{"from":"a","to":"b"}"#;
        assert!(offered("", change));
        assert!(!offered(r#","deletedAt":"2026Z""#, change));
        assert!(!offered(r#","redactedAt":"2026Z""#, change));
        assert!(!offered("", &format!(r#"{change},"redacted":true"#)));
        assert!(!offered(
            "",
            r#","change":{"from":"a","to":"b","settled":{"state":"applied"}}"#
        ));
    }

    #[test]
    fn only_a_live_plain_message_has_a_resolution_and_a_decision_is_sent_as_the_old_app_does() {
        for (raw, exp) in [
            (r#"{"type":"plain","resolvedAt":null}"#, Some(false)),
            (r#"{"type":"plain","resolvedAt":"2026Z"}"#, Some(true)),
            (r#"{"type":"answer"}"#, None),
            (r#"{"type":"plain","deletedAt":"2026Z"}"#, None),
            (r#"{"type":"plain","payload":{"redacted":true}}"#, None),
            (r#"{"type":"plain","resolvedAt":""}"#, None),
        ] {
            assert_eq!(resolution(&json(raw).unwrap()), exp);
        }
        const META: &str = r#"{"thread":{"id":"t","deletedAt":null}}"#;
        const DV: &str = r#"{"document":{"id":"d","title":"Doc","body":"Hi","format":"markdown","version":1,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}"#;
        const NF: &str = r#"{"ok":false,"problems":[{"code":"not_found"}]}"#;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            for (path, body, data) in [
                ("open_document", r#"{"id":"d"}"#, DV),
                (
                    "edit_document",
                    r#"{"id":"d","version":1,"body":"Ho"}"#,
                    "{}",
                ),
                (
                    "adjust_thread",
                    r#"{"id":"t","message":{"id":"m","change":"applied"}}"#,
                    META,
                ),
                (
                    "adjust_thread",
                    r#"{"id":"t","message":{"id":"m","change":"dismissed"}}"#,
                    "422",
                ),
                ("open_document", r#"{"id":"d"}"#, DV),
            ] {
                let (mut s, mut b, mut buf) = (l.accept().unwrap().0, Vec::new(), [0; 4096]);
                while b
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .is_none_or(|e| b.len() < e + 4 + body.len())
                {
                    let n = s.read(&mut buf).unwrap();
                    assert_ne!(n, 0);
                    b.extend_from_slice(&buf[..n]);
                }
                let req = String::from_utf8(b).unwrap();
                assert!(req.starts_with(&format!("POST /api/actions/{path} ")));
                assert!(req.ends_with(body));
                let (st, d) = if data == "422" {
                    ("422", NF.into())
                } else {
                    ("200 OK", format!(r#"{{"ok":true,"data":{data}}}"#))
                };
                write!(s, "HTTP/1.1 {st}\r\nContent-Length: {}\r\n\r\n{d}", d.len()).unwrap();
            }
        });
        let s = Session {
            user: "u".into(),
            link: Connection {
                workspace: "w".into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(port),
                key: "k".into(),
            },
        };
        let cfg = rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None);
        let (c, o) = (Client::with_config(cfg), str::to_owned);
        let change = Proposal {
            doc: o("d"),
            label: o("i"),
            start: 1,
            end: 2,
            from: o("i"),
            to: o("o"),
        };
        let gone = Proposal {
            label: o("Bye"),
            from: o("Bye"),
            ..change.clone()
        };
        for (act, exp) in [
            (
                Decide(o("t"), o("m"), change.clone(), true),
                Ok(Decided(o("t"), o("m"), true)),
            ),
            (
                Decide(o("t"), o("m"), change, false),
                Ok(Refused(o("t"), o("m"), o(DID_NOT_WORK))),
            ),
            (Decide(o("t"), o("m"), gone, true), Err(TEXT_GONE)),
        ] {
            assert_eq!(act.run(&c, &s), exp);
        }
        srv.join().unwrap();
    }
}
