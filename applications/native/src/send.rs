use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::time::Duration;

/// Thread.tsx: a refusal that gives no reason.
const NOT_SENT: &str = "It did not send.";

#[derive(Debug, PartialEq)]
pub enum Receipt {
    Sent,
    Denied,
    /// In the server's words.
    Refused(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Point {
    Element { label: String, selector: String },
    Flag(crate::asks::Flag),
}
impl Point {
    pub fn label(&self) -> &str {
        match self {
            Self::Element { label, .. } => label,
            Self::Flag(f) => &f.label,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub key: String,
    pub review: String,
    pub part: String,
    pub point: Point,
    pub text: String,
}
impl Pin {
    fn anchor(&self) -> Value {
        let (id, spot) = match &self.point {
            Point::Element { selector, .. } => (
                &self.key,
                Some(Value::Object(vec![
                    ("kind".into(), "element".into()),
                    ("selector".into(), selector.as_str().into()),
                ])),
            ),
            Point::Flag(f) => (
                &f.id,
                f.spot
                    .as_deref()
                    .map(|v| json(v).expect("validated review spot")),
            ),
        };
        let mut fields = vec![
            ("id".into(), id.as_str().into()),
            ("review".into(), self.review.as_str().into()),
            ("part".into(), self.part.as_str().into()),
            ("label".into(), self.point.label().into()),
        ];
        if let Some(spot) = spot {
            fields.push(("spot".into(), spot));
        }
        Value::Object(fields)
    }
    fn matches(&self, v: &Value) -> bool {
        let expected = self.anchor();
        v.as_object().map(|o| o.len()) == expected.as_object().map(|o| o.len())
            && crate::asks::canonical(v) == crate::asks::canonical(&expected)
    }
    pub fn post(&self, client: &Client, session: &crate::app::Session, thread: &str) -> Receipt {
        exchange_message(
            client,
            &session.link,
            &session.user,
            thread,
            &self.key,
            &self.text,
            false,
            Some(self),
        )
    }
    pub fn lookup(&self, client: &Client, session: &crate::app::Session, thread: &str) -> Receipt {
        exchange_message(
            client,
            &session.link,
            &session.user,
            thread,
            &self.key,
            &self.text,
            true,
            Some(self),
        )
    }
}
pub fn deliver(
    client: &Client,
    link: &Connection,
    user: &str,
    thread: &str,
    key: &str,
    text: &str,
    lookup: bool,
) -> Receipt {
    exchange_message(client, link, user, thread, key, text, lookup, None)
}
fn exchange_message(
    client: &Client,
    link: &Connection,
    user: &str,
    thread: &str,
    key: &str,
    text: &str,
    lookup: bool,
    pin: Option<&Pin>,
) -> Receipt {
    let mut fields = vec![
        ("threadId".into(), thread.into()),
        ("clientKey".into(), key.into()),
    ];
    let path = if lookup {
        "reads/read_message"
    } else {
        fields.push(("text".into(), text.into()));
        if let Some(pin) = pin {
            fields.push(("anchor".into(), pin.anchor()));
        }
        "actions/send_message"
    };
    let request = Request::post(format!("{}/api/{path}", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(Value::Object(fields).to_string().into_bytes());
    let Ok(response) = crate::transport::send(client, &request) else {
        return Receipt::Unknown;
    };
    let status = response.status();
    let reason = response.reason().to_owned();
    if !matches!(status, 200 | 400 | 401 | 403 | 404 | 409 | 422) {
        return Receipt::Unknown;
    }
    let root = response
        .read_to_end_limited(8 * 1024 * 1024)
        .ok()
        .and_then(|bytes| json(std::str::from_utf8(&bytes).ok()?));
    let Some(root) = root else {
        return Receipt::Unknown;
    };
    match (status, root.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => {
            acknowledgement(&root, user, thread, key, text, lookup, pin).unwrap_or(Receipt::Unknown)
        }
        (422, Some(false)) => refusal(&root, lookup).unwrap_or(Receipt::Unknown),
        (400 | 401 | 403 | 404 | 409, Some(false)) if !lookup => {
            let reason = root
                .get("problems")
                .and_then(Value::as_array)
                .and_then(|problems| string(problems.first()?, "message"))
                .unwrap_or(NOT_SENT);
            Receipt::Refused(reason.into())
        }
        (400 | 401 | 403 | 404 | 409, None) if !lookup && root.is_object() => {
            let reason = string(&root, "error")
                .or_else(|| (!reason.is_empty()).then_some(reason.as_str()))
                .unwrap_or(NOT_SENT);
            Receipt::Refused(reason.into())
        }
        _ => Receipt::Unknown,
    }
}

fn string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field)?.as_str()
}

fn valid_mention_refs(value: &Value) -> bool {
    value.as_array().is_some_and(|refs| {
        !refs.is_empty()
            && refs.iter().all(|item| {
                item.as_object().is_some_and(|fields| fields.len() == 4)
                    && string(item, "kind") == Some("mention")
                    && string(item, "identityId").is_some_and(|s| !s.trim().is_empty())
                    && string(item, "displayName").is_some_and(|s| !s.trim().is_empty())
                    && string(item, "sourceText").is_some_and(|s| !s.trim().is_empty())
            })
    })
}

fn acknowledgement(
    root: &Value,
    user: &str,
    thread: &str,
    key: &str,
    text: &str,
    lookup: bool,
    pin: Option<&Pin>,
) -> Option<Receipt> {
    let data = root.get("data")?;
    let message = data.get("message")?;
    if string(message, "id")?.trim().is_empty()
        || string(message, "threadId")? != thread
        || string(message, "senderId")? != user
        || string(message, "clientKey")? != key
    {
        return None;
    }
    if !lookup {
        let target = data.get("thread")?;
        if string(target, "id")? != thread {
            return None;
        }
        if target
            .get("deletedAt")?
            .as_str()
            .is_some_and(|date| !date.is_empty())
        {
            return Some(Receipt::Denied);
        }
        if target.get("deletedAt")? != &Value::Null {
            return None;
        }
    }
    let redacted = message.get("redactedAt")?;
    let payload = message.get("payload")?;
    match message.get("deletedAt") {
        Some(Value::String(date)) if !date.is_empty() => return Some(Receipt::Denied),
        Some(Value::Null) => {}
        None if lookup => {}
        _ => return None,
    }
    if redacted.as_str().is_some_and(|date| !date.is_empty())
        || payload.get("redacted").and_then(Value::as_bool) == Some(true)
    {
        return Some(Receipt::Denied);
    }
    if redacted != &Value::Null
        || (lookup && message.get("truncated").and_then(Value::as_bool) != Some(false))
        || string(message, "type")? != "plain"
        || string(payload, "text")? != text
        || !match (pin, payload.get("anchor")) {
            (Some(pin), Some(v)) => pin.matches(v),
            (None, None) => true,
            _ => false,
        }
        || !payload.as_object()?.iter().all(|(field, value)| {
            field == "text"
                || field == "anchor"
                || (field == "format" && value.as_str() == Some("markdown"))
                || (field == "huddle" && value.as_str().is_some_and(|s| !s.is_empty()))
                || (field == "refs" && valid_mention_refs(value))
        })
    {
        return None;
    }
    Some(Receipt::Sent)
}

fn refusal(root: &Value, lookup: bool) -> Option<Receipt> {
    let mut first = None;
    let mut denied = false;
    for problem in root.get("problems")?.as_array()? {
        let code = string(problem, "code")?;
        if code.trim().is_empty() || code == "no_person" {
            return None;
        }
        first.get_or_insert(problem);
        denied |= matches!(code, "not_found" | "not_a_member" | "thread_deleted");
    }
    if lookup {
        return denied.then_some(Receipt::Denied);
    }
    let reason = string(first?, "message").unwrap_or(NOT_SENT);
    Some(Receipt::Refused(reason.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_http::{ClientConfig, ProxyConfig};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    const MESSAGE: &str = r#"{"id":"m","threadId":"t","senderId":"u","clientKey":"rune:123","type":"plain","redactedAt":null,"payload":{"text":"hello\nworld"}}"#;

    fn ack(lookup: bool, message: &str) -> String {
        let extra = if lookup {
            r#","truncated":false"#
        } else {
            r#","deletedAt":null"#
        };
        let message = if message == "null" {
            message.to_owned()
        } else {
            format!("{}{extra}}}", message.strip_suffix('}').unwrap())
        };
        let thread = if lookup {
            ""
        } else {
            r#","thread":{"id":"t","deletedAt":null}"#
        };
        format!(r#"{{"ok":true,"data":{{"message":{message}{thread}}}}}"#)
    }

    fn exchange(lookup: bool, status: u16, body: &str) -> Receipt {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = Connection {
            workspace: "workspace".into(),
            boot: "boot".into(),
            endpoint: crate::local::Endpoint::Local(listener.local_addr().unwrap().port()),
            key: "test-key".into(),
        };
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        thread::scope(|scope| {
            let server = scope.spawn(move || {
                listener.set_nonblocking(true).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(2);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("Expected one HTTP request: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = if lookup { "/api/reads/read_message" } else { "/api/actions/send_message" };
                assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
                let mut length = 0;
                let mut authenticated = false;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    authenticated |= line.eq_ignore_ascii_case("X-API-Key: test-key\r\n");
                }
                assert!(authenticated);
                let expected = if lookup {
                    br#"{"threadId":"t","clientKey":"rune:123"}"#.as_slice()
                } else {
                    br#"{"threadId":"t","clientKey":"rune:123","text":"hello\nworld"}"#.as_slice()
                };
                assert_eq!(length, expected.len());
                let mut request = vec![0; length];
                reader.read_exact(&mut request).unwrap();
                assert_eq!(request, expected);
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                listener
            });
            let receipt = deliver(&client, &link, "u", "t", "rune:123", "hello\nworld", lookup);
            let listener = server.join().unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            receipt
        })
    }

    #[test]
    fn pinned_receipt_requires_the_same_review_part_and_selector() {
        let pin = Pin {
            key: "rune:123".into(),
            review: "r".into(),
            part: "p".into(),
            point: crate::send::Point::Element {
                label: "Save".into(),
                selector: "#save".into(),
            },
            text: "hello\nworld".into(),
        };
        let anchor = r##""anchor":{"spot":{"selector":"#save","kind":"element"},"review":"r","part":"p","id":"rune:123","label":"Save"},"text""##;
        let message = MESSAGE.replace(r#""text""#, anchor);
        for lookup in [true, false] {
            let check = |s: &str| {
                acknowledgement(
                    &json(&ack(lookup, s)).unwrap(),
                    "u",
                    "t",
                    "rune:123",
                    "hello\nworld",
                    lookup,
                    Some(&pin),
                )
            };
            assert_eq!(check(&message), Some(Receipt::Sent));
            for wrong in [
                MESSAGE.to_string(),
                message.replace("#save", "#other"),
                message.replace(r#""p""#, r#""other""#),
                message.replace(r#""r""#, r#""other""#),
            ] {
                assert_eq!(check(&wrong), None);
            }
        }
    }

    #[test]
    fn send_requires_exact_acknowledgement() {
        let ok = ack(false, MESSAGE);
        assert_eq!(exchange(false, 200, &ok), Receipt::Sent);
        let with_mentions = MESSAGE.replace(
            r#""text":"hello\nworld""#,
            r#""text":"hello\nworld","format":"markdown","huddle":"h1","refs":[{"kind":"mention","identityId":"u2","displayName":"Ada","sourceText":"@Ada"},{"kind":"mention","identityId":"run-123","displayName":"Claude","sourceText":"@claude/sol"}]"#,
        );
        assert_eq!(
            exchange(false, 200, &ack(false, &with_mentions)),
            Receipt::Sent
        );
        assert_eq!(
            exchange(true, 200, &ack(true, &with_mentions)),
            Receipt::Sent
        );
        for (field, different) in [
            (r#""senderId":"u""#, r#""senderId":"other""#),
            (r#""threadId":"t""#, r#""threadId":"other""#),
            ("rune:123", "rune:other"),
            ("world", "other"),
            (r#""text":"#, r#""format":"html","text":"#),
            (r#""text":"#, r#""huddle":"","text":"#),
            (
                r#""text":"#,
                r#""refs":[{"kind":"document","id":"d1"}],"text":"#,
            ),
            (r#""text":"#, r#""refs":[],"text":"#),
            (
                r#""text":"#,
                r#""refs":[{"kind":"mention","identityId":" ","displayName":"Claude","sourceText":"@claude"}],"text":"#,
            ),
            (
                r#""text":"#,
                r#""refs":[{"kind":"mention","identityId":"run-1","displayName":"Claude","sourceText":"@claude","extra":"x"}],"text":"#,
            ),
            (r#""ok":true"#, r#""ok":false,"ok":true"#),
        ] {
            assert_eq!(
                exchange(false, 200, &ok.replace(field, different)),
                Receipt::Unknown
            );
        }
        let wrong_sender_deleted_thread = ok
            .replace(r#""senderId":"u""#, r#""senderId":"other""#)
            .replace(
                r#""thread":{"id":"t","deletedAt":null}"#,
                r#""thread":{"id":"t","deletedAt":"2026-01-01T00:00:00Z"}"#,
            );
        assert_eq!(
            exchange(false, 200, &wrong_sender_deleted_thread),
            Receipt::Unknown
        );
        for status in [302, 401, 403, 404, 429, 500] {
            assert_eq!(exchange(false, status, &ok), Receipt::Unknown);
            assert_eq!(exchange(true, status, &ok), Receipt::Unknown);
        }
        let invalid =
            r#"{"error":"Validation failed","code":"VALIDATION_ERROR","details":{"issues":[]}}"#;
        assert_eq!(
            exchange(false, 400, invalid),
            Receipt::Refused("Validation failed".into())
        );
        assert_eq!(exchange(true, 400, invalid), Receipt::Unknown);
        for (status, body, expected) in [
            (
                401,
                r#"{"error":"Missing or invalid API key","code":"UNAUTHORIZED"}"#,
                "Missing or invalid API key",
            ),
            (
                403,
                r#"{"ok":false,"problems":[{"code":"no_person","message":"Sign in first."}]}"#,
                "Sign in first.",
            ),
            (
                404,
                r#"{"error":"Not found","code":"NOT_FOUND"}"#,
                "Not found",
            ),
            (409, r#"{"error":"Conflict"}"#, "Conflict"),
            (404, "{}", "Test"),
        ] {
            assert_eq!(
                exchange(false, status, body),
                Receipt::Refused(expected.into()),
                "status={status}"
            );
            assert_eq!(exchange(true, status, body), Receipt::Unknown);
        }
        for code in ["not_found", "not_a_member", "thread_deleted"] {
            let body = format!(r#"{{"ok":false,"problems":[{{"code":"{code}","message":"x"}}]}}"#);
            assert_eq!(exchange(false, 422, &body), Receipt::Refused("x".into()));
            assert_eq!(exchange(true, 422, &body), Receipt::Denied);
        }
        assert_eq!(
            exchange(
                false,
                422,
                r#"{"ok":false,"problems":[{"code":"no_person","message":"unbound"}]}"#,
            ),
            Receipt::Unknown
        );
        let conflict = r#"{"ok":false,"problems":[{"code":"other","message":"x"},{"code":"idempotency_conflict","message":"private"}]}"#;
        // Thread.tsx shows the first problem's words.
        assert_eq!(exchange(false, 422, conflict), Receipt::Refused("x".into()));
        assert_eq!(
            exchange(false, 422, r#"{"ok":false,"problems":[{"code":" "}]}"#),
            Receipt::Unknown
        );
    }

    #[test]
    fn send_lookup_distinguishes_absence_and_redaction() {
        assert_eq!(exchange(true, 200, &ack(true, MESSAGE)), Receipt::Sent);
        assert_eq!(exchange(true, 200, &ack(true, "null")), Receipt::Unknown);
        assert_eq!(
            exchange(
                true,
                200,
                &ack(true, MESSAGE).replace(r#""truncated":false"#, r#""truncated":true"#),
            ),
            Receipt::Unknown
        );
        assert_eq!(
            exchange(
                true,
                200,
                &ack(true, MESSAGE).replace(
                    r#""truncated":false"#,
                    r#""deletedAt":"","truncated":false"#
                ),
            ),
            Receipt::Unknown
        );
        let denied = r#"{"ok":false,"problems":[{"code":"not_found","message":"private"}]}"#;
        assert_eq!(exchange(true, 422, denied), Receipt::Denied);
        assert_eq!(
            exchange(
                true,
                422,
                r#"{"ok":false,"problems":[{"code":"message_too_large","message":"big"}]}"#,
            ),
            Receipt::Unknown
        );
        for message in [
            MESSAGE.replace(
                r#""redactedAt":null"#,
                r#""redactedAt":"2026-01-01T00:00:00Z""#,
            ),
            MESSAGE.replace(r#""text":"hello\nworld""#, r#""redacted":true"#),
        ] {
            assert_eq!(exchange(true, 200, &ack(true, &message)), Receipt::Denied);
        }
    }
}
