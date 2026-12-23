use crate::{
    app::Session,
    navigation::{self, Request},
    reader::{object, post, string},
};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

pub const ERROR: &str = "Could not mark seen. Try again.";

pub fn poll<K>(
    slot: &mut Option<(K, navigation::Pending<()>)>,
    valid: impl FnOnce(&K) -> bool,
    notice: &mut Option<&'static str>,
) -> bool {
    let Some((key, pending)) = slot.take() else {
        return false;
    };
    let mut cell = Some(pending);
    let Some(result) = navigation::Pending::poll(&mut cell, ERROR) else {
        *slot = cell.map(|p| (key, p));
        return false;
    };
    if valid(&key) {
        *notice = Some(result.map_or_else(|e| e, |()| "Marked seen"));
    }
    true
}

pub struct Mark(pub &'static str, pub String);

impl Request for Mark {
    type Output = ();

    fn run(self, client: &Client, session: &Session) -> navigation::Result<()> {
        if !matches!(self.0, "document" | "thread") || self.1.trim().is_empty() {
            return Err(ERROR);
        }
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", session.user.clone().into())]),
        )
        .map_err(|_| ERROR)?;
        let ids = unread(&data, &session.user, self.0, &self.1)?;
        if !ids.is_empty() {
            let edited = post(
                client,
                &session.link,
                "/api/actions/edit_user",
                object([
                    ("id", session.user.clone().into()),
                    ("inbox", object([("read", Value::Array(ids))])),
                ]),
            )
            .map_err(|_| ERROR)?;
            if edited.get("user").and_then(|u| string(u, "id")) != Some(session.user.as_str())
                || edited.get("inbox").and_then(Value::as_array).is_none()
            {
                return Err(ERROR);
            }
        }
        Ok(())
    }
}

fn unread(data: &Value, user: &str, kind: &str, id: &str) -> navigation::Result<Vec<Value>> {
    if data.get("user").and_then(|u| string(u, "id")) != Some(user) {
        return Err(ERROR);
    }
    let ne = |v, k| string(v, k).filter(|s| !s.trim().is_empty()).ok_or(ERROR);
    let rows = data.get("inbox").and_then(Value::as_array).ok_or(ERROR)?;
    let (mut seen_ids, mut ids) = (HashSet::with_capacity(rows.len()), Vec::new());
    for row in rows {
        let row_id = ne(row, "id")?;
        if !seen_ids.insert(row_id) {
            return Err(ERROR);
        }
        let unread_row = match row.get("readAt") {
            Some(Value::Null) => true,
            Some(Value::String(s)) if !s.trim().is_empty() => false,
            _ => return Err(ERROR),
        };
        let change = match row.get("change") {
            Some(Value::Null) => None,
            Some(obj @ Value::Object(_)) => Some((ne(obj, "object")?, ne(obj, "objectId")?)),
            _ => return Err(ERROR),
        };
        if unread_row && change == Some((kind, id)) {
            ids.push(row_id.into());
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{Connection, json};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn read_req(s: &mut std::net::TcpStream) -> (String, String) {
        let (mut req, mut buf) = (Vec::new(), [0; 4096]);
        loop {
            let n = s.read(&mut buf).unwrap();
            req.extend_from_slice(&buf[..n]);
            let raw = String::from_utf8_lossy(&req);
            if let Some((h, b)) = raw.split_once("\r\n\r\n") {
                let mut sz = 0;
                for l in h.lines() {
                    if let Some((k, v)) = l.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        sz = v.trim().parse().unwrap();
                    }
                }
                if b.len() >= sz {
                    return (h.into(), b.into());
                }
            }
        }
    }

    #[test]
    fn wire_marks_only_selected_unread_document_or_thread_and_validates_shapes() {
        let rows = r#"[{"id":"d1","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T10:00:00Z","seenAt":null,"readAt":null,"change":{"id":"c1","object":"document","objectId":"d","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T10:00:00Z"}},{"id":"d2","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T10:01:00Z","seenAt":"2026-12-23T10:01:05Z","readAt":null,"change":{"id":"c2","object":"document","objectId":"d","kind":"created","actor":"a","before":null,"after":{},"at":"2026-12-23T10:01:00Z"}},{"id":"d-read","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T09:00:00Z","seenAt":"2026-12-23T09:05:00Z","readAt":"2026-12-23T09:05:00Z","change":{"id":"c3","object":"document","objectId":"d","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T09:00:00Z"}},{"id":"t1","reason":"follow","followId":"f2","objectId":"d","createdAt":"2026-12-23T10:02:00Z","seenAt":null,"readAt":null,"change":{"id":"c4","object":"thread","objectId":"d","kind":"message","actor":"a","before":null,"after":{},"at":"2026-12-23T10:02:00Z"}},{"id":"other","reason":"follow","followId":"f1","objectId":"x","createdAt":"2026-12-23T10:03:00Z","seenAt":null,"readAt":null,"change":{"id":"c5","object":"document","objectId":"x","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T10:03:00Z"}},{"id":"null-chg","reason":"message","followId":null,"objectId":"d","createdAt":"2026-12-23T10:04:00Z","seenAt":null,"readAt":null,"change":null}]"#;
        let view = |u: &str, r: &str| {
            format!(
                r#"{{"ok":true,"data":{{"user":{{"id":"{u}"}},"documentIds":[],"follows":[],"inbox":{r}}}}}"#
            )
        };
        let c = Client::new();
        let mut sess = Session {
            user: "u".into(),
            link: Connection {
                workspace: "w".into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(1),
                key: "k".into(),
            },
        };
        for &(kind, target, user, exp_read, edit_user, ok) in &[
            ("document", "d", "u", Some(&["d1", "d2"][..]), "u", true),
            ("thread", "d", "u", Some(&["t1"][..]), "u", true),
            ("document", "none", "u", None, "u", true),
            ("document", "d", "wrong", None, "u", false),
            ("document", "d", "u", Some(&["d1", "d2"][..]), "x", false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            sess.link.endpoint =
                crate::local::Endpoint::Local(listener.local_addr().unwrap().port());
            let (open_b, edit_b) = (view(user, rows), view(edit_user, "[]"));
            let exp: Option<Vec<Value>> =
                exp_read.map(|ids| ids.iter().map(|s| (*s).into()).collect());
            let server = thread::spawn(move || {
                for step in 0..if exp.is_some() { 2 } else { 1 } {
                    let (mut stream, _) = listener.accept().unwrap();
                    let (head, body) = read_req(&mut stream);
                    assert!(head.to_lowercase().contains("x-api-key: k"));
                    let want = if step == 0 {
                        assert!(head.starts_with("POST /api/actions/open_user "));
                        object([("id", "u".into())])
                    } else {
                        assert!(head.starts_with("POST /api/actions/edit_user "));
                        object([
                            ("id", "u".into()),
                            (
                                "inbox",
                                object([("read", Value::Array(exp.clone().unwrap()))]),
                            ),
                        ])
                    };
                    assert_eq!(json(&body).unwrap(), want);
                    let p = if step == 0 { &open_b } else { &edit_b };
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{p}",
                        p.len()
                    )
                    .unwrap();
                }
            });
            assert_eq!(Mark(kind, target.into()).run(&c, &sess).is_ok(), ok);
            server.join().unwrap();
        }
        for bad in [
            r#"{"user":{"id":"u"},"inbox":[{"id":"d1","readAt":123,"change":null}]}"#,
            r#"{"user":{"id":"u"},"inbox":[{"id":"d1","readAt":null,"change":"bad"}]}"#,
            r#"{"user":{"id":"u"},"inbox":[{"id":"d1","readAt":null,"change":null},{"id":"d1","readAt":null,"change":null}]}"#,
        ] {
            assert!(unread(&json(bad).unwrap(), "u", "document", "d").is_err());
        }
        for (k, id) in [("document", " "), ("task", "t1")] {
            assert!(Mark(k, id.into()).run(&c, &sess).is_err());
        }
    }
}
