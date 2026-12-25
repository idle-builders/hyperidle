use crate::{
    app::Session,
    navigation::{self, Request},
    reader::{object, string},
    work::{ApiError, action},
};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const UNAVAILABLE: &str = "Following unavailable. Refresh and try again.";
const REFUSED: &str = "Follow update refused.";
const UNCERTAIN: &str = "Follow may not have changed. Refresh and try again.";
const UNEXPECTED: &str = "Unexpected follows response.";

#[derive(Debug, PartialEq, Eq)]
pub enum FollowResult {
    State(String, bool),
    AccessDenied,
}

fn parse_follows(
    d: &Value,
    expected: &str,
    task: &str,
) -> Result<Vec<(String, bool)>, &'static str> {
    let user = d.get("user").ok_or(UNEXPECTED)?;
    if string(user, "id") != Some(expected) {
        return Err(UNAVAILABLE);
    }
    let rows = d
        .get("follows")
        .and_then(Value::as_array)
        .ok_or(UNEXPECTED)?;
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for row in rows {
        let id = string(row, "id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(UNEXPECTED)?;
        let paused = row
            .get("paused")
            .and_then(Value::as_bool)
            .ok_or(UNEXPECTED)?;
        if !seen.insert(id) {
            return Err(UNEXPECTED);
        }
        let opt = |k| match row.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => Err(UNEXPECTED),
        };
        if opt("event")? == Some("task.changed") && opt("objectId")? == Some(task) {
            out.push((id.to_owned(), paused));
        }
    }
    Ok(out)
}

pub fn patch(
    d: &Value,
    expected: &str,
    task: &str,
    follow: bool,
) -> Result<Option<Value>, &'static str> {
    let user = d.get("user").ok_or(UNEXPECTED)?;
    if string(user, "id") != Some(expected) {
        return Err(UNAVAILABLE);
    }
    if string(user, "kind") != Some("human") {
        return Err(REFUSED);
    }
    let matching = parse_follows(d, expected, task)?;
    let changes = if follow {
        if matching.is_empty() {
            let row = object([
                ("event", "task.changed".into()),
                ("objectId", task.into()),
                ("paused", false.into()),
            ]);
            object([("add", Value::Array(vec![row]))])
        } else {
            let paused: Vec<Value> = matching
                .iter()
                .filter(|(_, p)| *p)
                .map(|(id, _)| object([("id", id.as_str().into()), ("paused", false.into())]))
                .collect();
            if paused.is_empty() {
                return Ok(None);
            }
            object([("change", Value::Array(paused))])
        }
    } else if matching.is_empty() {
        return Ok(None);
    } else {
        object([(
            "remove",
            Value::Array(matching.into_iter().map(|(id, _)| id.into()).collect()),
        )])
    };
    Ok(Some(object([
        ("id", expected.into()),
        ("follows", changes),
    ])))
}

pub struct Follow(pub String, pub Option<bool>);

impl Request for Follow {
    type Output = FollowResult;
    fn writes(&self) -> bool {
        self.1.is_some()
    }

    fn run(self, c: &Client, s: &Session) -> navigation::Result<FollowResult> {
        let task = self.0.trim();
        if task.is_empty() {
            return Err(UNAVAILABLE);
        }
        let d = match action(c, &s.link, "open_user", object([])) {
            Ok(d) => d,
            Err(ApiError::Access) => return Ok(FollowResult::AccessDenied),
            Err(ApiError::Invalid) => return Err(UNEXPECTED),
            Err(_) => return Err(UNAVAILABLE),
        };
        if matches!(d.get("user"), Some(Value::Null)) {
            return Ok(FollowResult::AccessDenied);
        }
        let Some(enabled) = self.1 else {
            let active = parse_follows(&d, &s.user, task)?.iter().any(|(_, p)| !p);
            return Ok(FollowResult::State(task.into(), active));
        };
        if let Some(body) = patch(&d, &s.user, task, enabled)? {
            let updated = match action(c, &s.link, "edit_user", body) {
                Ok(d) => d,
                Err(ApiError::Access) => return Ok(FollowResult::AccessDenied),
                Err(
                    ApiError::Stale | ApiError::Denied | ApiError::Repeated | ApiError::Refused,
                ) => return Err(REFUSED),
                Err(ApiError::Invalid) => return Err(UNEXPECTED),
                Err(ApiError::Unavailable) => return Err(UNCERTAIN),
            };
            if parse_follows(&updated, &s.user, task)?
                .iter()
                .any(|(_, p)| !p)
                != enabled
            {
                return Err(UNEXPECTED);
            }
        } else {
            crate::transport::settled();
        }
        Ok(FollowResult::State(task.into(), enabled))
    }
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

    #[test]
    fn patch_and_follow_wire_contract() {
        let v = json(r#"{"user":{"id":"me","kind":"human"},"follows":[{"id":"other","event":"task.changed","objectId":"other","paused":false},{"id":"mine","event":"task.changed","objectId":"task","paused":true}]}"#).unwrap();
        let rm = r#"{"id":"me","follows":{"remove":["mine"]}}"#;
        let up = r#"{"id":"me","follows":{"change":[{"id":"mine","paused":false}]}}"#;
        let ad = r#"{"id":"me","follows":{"add":[{"event":"task.changed","objectId":"new","paused":false}]}}"#;
        assert_eq!(patch(&v, "me", "task", false), Ok(json(rm)));
        assert_eq!(patch(&v, "me", "task", true), Ok(json(up)));
        assert_eq!(patch(&v, "me", "new", true), Ok(json(ad)));
        assert_eq!(patch(&v, "me", "new", false), Ok(None));
        assert_eq!(patch(&v, "me", "other", true), Ok(None));
        let bad = json(r#"{"user":{"id":"me","kind":"human","follows":[]}}"#).unwrap();
        assert_eq!(patch(&bad, "me", "task", true), Err(UNEXPECTED));
        assert_eq!(patch(&v, "other", "task", true), Err(UNAVAILABLE));

        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let f1 = r#"{"ok":true,"data":{"user":{"id":"u","kind":"human"},"follows":[{"id":"f1","event":"task.changed","objectId":"t1","paused":false}]}}"#;
            let empty = r#"{"ok":true,"data":{"user":{"id":"u","kind":"human"},"follows":[]}}"#;
            let f2 = r#"{"ok":true,"data":{"user":{"id":"u","kind":"human"},"follows":[{"id":"f2","event":"task.changed","objectId":"t1","paused":false}]}}"#;
            let add = r#"{"id":"u","follows":{"add":[{"event":"task.changed","objectId":"t1","paused":false}]}}"#;
            let rem = r#"{"id":"u","follows":{"remove":["f2"]}}"#;
            let gone = r#"{"ok":false,"problems":[{"code":"unknown_follow","message":"Gone"}]}"#;
            let nul = r#"{"ok":true,"data":{"user":null,"follows":[]}}"#;
            let cases = [
                ("open_user", "{}", "200 OK", f1),
                ("open_user", "{}", "200 OK", empty),
                ("edit_user", add, "200 OK", f2),
                ("open_user", "{}", "200 OK", f2),
                ("edit_user", rem, "422 Unprocessable Entity", gone),
                ("open_user", "{}", "403 Forbidden", ""),
                ("open_user", "{}", "200 OK", nul),
            ];
            for (path, want, st, body) in cases {
                let (mut s, mut buf, mut tmp) = (ln.accept().unwrap().0, Vec::new(), [0; 4096]);
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") || !buf.ends_with(want.as_bytes()) {
                    let n = s.read(&mut tmp).unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                }
                let r = String::from_utf8_lossy(&buf);
                assert!(
                    r.starts_with(&format!("POST /api/actions/{path} "))
                        && r.to_lowercase().contains("x-api-key: secret"),
                    "{r}"
                );
                let resp = format!(
                    "HTTP/1.1 {st}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).unwrap();
            }
        });
        let link = Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "secret".into(),
        };
        let session = Session {
            link,
            user: "u".into(),
        };
        let c =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let run = |e| Follow("t1".into(), e).run(&c, &session);
        assert_eq!(run(None), Ok(FollowResult::State("t1".into(), true)));
        assert_eq!(run(Some(true)), Ok(FollowResult::State("t1".into(), true)));
        assert_eq!(run(Some(false)), Err(REFUSED));
        assert_eq!(run(None), Ok(FollowResult::AccessDenied));
        assert_eq!(run(None), Ok(FollowResult::AccessDenied));
        srv.join().unwrap();
    }
}
