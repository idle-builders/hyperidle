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

pub(crate) struct Opened {
    session: Session,
    kind: &'static str,
    id: String,
    _pending: navigation::Pending<()>,
}

impl crate::State {
    fn opened_source(&self) -> Option<(&'static str, &str)> {
        use navigation::Destination;
        let nav = &self.navigation;
        if !nav.is_home() && !nav.same_session(&self.status) {
            return None;
        }
        match nav.destination {
            Destination::Work => Some(("task", nav.work.opened_task()?)),
            Destination::Knowledge => Some(("document", nav.knowledge.opened_id()?)),
            Destination::Home
                if !self.find.active
                    && !self.you.open
                    && !self.conversation.open
                    && !self.tasks.is_open()
                    && !self.reader.controls.open
                    && !self.messages.is_open() =>
            {
                Some(("thread", self.reader.loaded_thread()?))
            }
            _ => None,
        }
    }

    pub(crate) fn sync_opened_notifications(&mut self, tx: &rune::Tx) {
        let Some((kind, id)) = self.opened_source() else {
            self.navigation.marked_open = None;
            return;
        };
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        // A thread stays open under overlays and other screens, so its reader owns the marker.
        let slot = if kind == "thread" {
            &self.reader.marked_open
        } else {
            &self.navigation.marked_open
        };
        if !tx.window_visible()
            || slot
                .as_ref()
                .is_some_and(|prev| prev.session == *session && prev.kind == kind && prev.id == id)
        {
            return;
        }
        let id = id.to_owned();
        let marked =
            navigation::dispatch(commands, session, Mark(kind, id.clone())).map(|pending| Opened {
                session: session.clone(),
                kind,
                id,
                _pending: pending,
            });
        if kind == "thread" {
            self.reader.marked_open = marked;
        } else {
            self.navigation.marked_open = marked;
        }
    }
}

pub struct Mark(pub &'static str, pub String);

impl Request for Mark {
    type Output = ();

    fn run(self, client: &Client, session: &Session) -> navigation::Result<()> {
        self.run_verified(client, session, &|| true)
    }
    fn run_verified(
        self,
        client: &Client,
        session: &Session,
        verified: &dyn Fn() -> bool,
    ) -> navigation::Result<()> {
        if !matches!(self.0, "document" | "thread" | "task") || self.1.trim().is_empty() {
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
            if !verified() {
                return Err(ERROR);
            }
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

    fn marks(
        state: &mut crate::State,
        jobs: &std::sync::mpsc::Receiver<crate::app::Command>,
    ) -> usize {
        state.sync_opened_notifications(&rune::Tx::default());
        jobs.try_iter()
            .filter(|job| matches!(job, crate::app::Command::Screen(..)))
            .count()
    }

    #[test]
    fn only_confirmed_opens_schedule_one_read() {
        let (mut state, jobs) = crate::work::tests::state();
        assert_eq!(marks(&mut state, &jobs), 0);
        state.reader = crate::reader::Reader::test_thread();
        assert_eq!(marks(&mut state, &jobs), 1);
        assert_eq!(marks(&mut state, &jobs), 0);
        state.status = Err("offline");
        assert_eq!(marks(&mut state, &jobs), 0);
    }

    #[test]
    fn covering_or_leaving_an_open_thread_does_not_mark_it_again() {
        let mut tx = rune::Tx::default();
        let (mut state, jobs) = crate::work::tests::state();
        state.reader = crate::reader::Reader::test_thread();
        state.reader.controls.open = true;
        assert_eq!(marks(&mut state, &jobs), 0);
        state.reader.controls.open = false;
        assert_eq!(marks(&mut state, &jobs), 1);

        state.reader.controls.open = true;
        assert_eq!(marks(&mut state, &jobs), 0);
        state.reader.controls.open = false;
        assert_eq!(marks(&mut state, &jobs), 0);

        state.open_people(&mut tx);
        assert_eq!(jobs.try_iter().count(), 1);
        assert_eq!(marks(&mut state, &jobs), 0);
        state.close_screen(&mut tx);
        assert_eq!(marks(&mut state, &jobs), 0);
    }

    #[test]
    fn hidden_window_waits_until_the_open_item_is_visible() {
        let (mut state, jobs) = crate::work::tests::state();
        state.reader = crate::reader::Reader::test_thread();
        let mut rt =
            rune::Runtime::new(state, crate::view, (720., 580.), rune::Env::new(false, 2.));
        for (visible, expected) in [(false, 0), (true, 1), (false, 0), (true, 0)] {
            rt.set_live_visible(visible);
            rt.update(|s, tx| s.sync_opened_notifications(tx));
            assert_eq!(jobs.try_iter().count(), expected);
        }
    }

    #[test]
    fn reopening_marks_again_even_when_the_reply_lands_before_the_next_poll() {
        let mut tx = rune::Tx::default();
        let document = || {
            crate::knowledge::DocumentView::parse(
                &json(r#"{"document":{"id":"d","title":"D","body":"","format":"markdown","status":"active","version":1,"updatedBy":"a","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[],"siblings":[],"scopeName":"Factory"}"#).unwrap(),
                "d",
            )
            .unwrap()
        };
        let (mut state, jobs) = crate::work::tests::state();
        state.go(crate::route::Route::document("d"), &mut tx);
        jobs.try_iter().count();
        assert_eq!(marks(&mut state, &jobs), 0);
        for _ in 0..2 {
            state.open_knowledge_document("d".into(), &mut tx);
            jobs.try_iter().count();
            state.navigation.knowledge.opened = Some(document());
            assert_eq!(marks(&mut state, &jobs), 1);
            assert_eq!(marks(&mut state, &jobs), 0);
        }
        state.deny_knowledge_document("d", &mut tx);
        assert_eq!(marks(&mut state, &jobs), 0);
        assert!(state.navigation.marked_open.is_none());
    }

    #[test]
    fn wire_marks_only_selected_unread_document_or_thread_and_validates_shapes() {
        let rows = r#"[{"id":"task-d","readAt":null,"change":{"object":"task","objectId":"d"}},{"id":"d1","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T10:00:00Z","seenAt":null,"readAt":null,"change":{"id":"c1","object":"document","objectId":"d","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T10:00:00Z"}},{"id":"d2","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T10:01:00Z","seenAt":"2026-12-23T10:01:05Z","readAt":null,"change":{"id":"c2","object":"document","objectId":"d","kind":"created","actor":"a","before":null,"after":{},"at":"2026-12-23T10:01:00Z"}},{"id":"d-read","reason":"follow","followId":"f1","objectId":"d","createdAt":"2026-12-23T09:00:00Z","seenAt":"2026-12-23T09:05:00Z","readAt":"2026-12-23T09:05:00Z","change":{"id":"c3","object":"document","objectId":"d","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T09:00:00Z"}},{"id":"t1","reason":"follow","followId":"f2","objectId":"d","createdAt":"2026-12-23T10:02:00Z","seenAt":null,"readAt":null,"change":{"id":"c4","object":"thread","objectId":"d","kind":"message","actor":"a","before":null,"after":{},"at":"2026-12-23T10:02:00Z"}},{"id":"other","reason":"follow","followId":"f1","objectId":"x","createdAt":"2026-12-23T10:03:00Z","seenAt":null,"readAt":null,"change":{"id":"c5","object":"document","objectId":"x","kind":"changed","actor":"a","before":null,"after":{},"at":"2026-12-23T10:03:00Z"}},{"id":"null-chg","reason":"message","followId":null,"objectId":"d","createdAt":"2026-12-23T10:04:00Z","seenAt":null,"readAt":null,"change":null}]"#;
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
            ("task", "d", "u", Some(&["task-d"][..]), "u", true),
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
        for (k, id) in [("document", " "), ("unknown", "t1")] {
            assert!(Mark(k, id.into()).run(&c, &sess).is_err());
        }
    }
}
