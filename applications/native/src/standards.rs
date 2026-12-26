use super::*;
use crate::design::controls::{button, input};

const STALE: &str = "Task changed elsewhere. Refresh before saving again.";
const REJECTED: &str = "Edit rejected. Refresh before trying again.";
const UNCONFIRMED: &str = "Save unconfirmed. Add it again. It won’t be added twice.";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Check,
    Review,
    Decision,
    Assumption,
    Note,
}

fn patch(task: &Value, kind: Kind, copy: &str) -> Option<Value> {
    let copy = non_empty(copy)?;
    let id = non_empty(string(task, "id")?)?;
    let ver = non_empty(string(task, "updatedAt")?)?;
    if matches!(kind, Kind::Note) {
        return Some(object([
            ("id", id.into()),
            ("version", ver.into()),
            ("appendNote", copy.into()),
        ]));
    }
    let crit = matches!(kind, Kind::Check | Kind::Review);
    let key = if crit { "doneWhen" } else { "reasons" };
    let mut items = task.get(key)?.as_array()?.to_vec();
    let ok = items.iter().all(|v| {
        if crit {
            Criterion::parse(v).is_some()
        } else {
            Reason::parse(v).is_some()
        }
    });
    if !ok {
        return None;
    }
    let nid = (items.len() + 1..)
        .map(|n| format!("native-{n}"))
        .find(|s| !items.iter().any(|v| string(v, "id") == Some(s)))?;
    let (k1, v1, st, k2) = match kind {
        Kind::Check => ("by", "check", "open", "how"),
        Kind::Review => ("by", "review", "open", "how"),
        Kind::Decision => ("kind", "decision", "made", "why"),
        Kind::Assumption => ("kind", "assumption", "open", "why"),
        Kind::Note => unreachable!(),
    };
    items.push(object([
        ("id", nid.into()),
        ("what", copy.into()),
        (k1, v1.into()),
        ("state", st.into()),
        (k2, Value::Null),
    ]));
    Some(object([
        ("id", id.into()),
        ("version", ver.into()),
        (key, Value::Array(items)),
    ]))
}

/// The addition being made. Adding the same words again after a lost reply is the same write.
pub(super) struct Adding {
    id: String,
    kind: Kind,
    copy: String,
    key: crate::transport::WriteKey,
}

struct Save {
    key: crate::transport::WriteKey,
    id: String,
    kind: Kind,
    copy: String,
}

impl Request for Save {
    type Output = Output;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Output> {
        let open = action(
            client,
            &session.link,
            "open_task",
            object([("id", self.id.clone().into())]),
        );
        let data = match open {
            Ok(data) => data,
            Err(ApiError::Access) => return Ok(Output::AccessDenied),
            Err(ApiError::Denied) => return Ok(Output::ItemDenied(self.id)),
            Err(_) => {
                return Ok(Output::SaveFailed(
                    "Task unavailable. Refresh before editing.",
                ));
            }
        };
        let task = data
            .get("task")
            .filter(|v| string(v, "id") == Some(self.id.as_str()));
        let Some(body) = task.and_then(|t| patch(t, self.kind, &self.copy)) else {
            return Ok(Output::SaveFailed("Task cannot be edited. Refresh first."));
        };
        let saved = self
            .key
            .write(|| action(client, &session.link, "edit_task", body));
        Ok(match saved {
            // The first attempt landed, and the task just read already shows it.
            Err(ApiError::Repeated) => TaskDetail::parse(&data, &self.id)
                .map(Output::Saved)
                .unwrap_or(Output::SaveFailed(UNCONFIRMED)),
            Ok(saved) => TaskDetail::parse(&saved, &self.id)
                .map(Output::Saved)
                .unwrap_or(Output::SaveFailed(UNCONFIRMED)),
            Err(ApiError::Access) => Output::AccessDenied,
            Err(ApiError::Denied) => Output::ItemDenied(self.id),
            Err(ApiError::Stale) => Output::SaveFailed(STALE),
            Err(ApiError::Refused) => Output::SaveFailed(REJECTED),
            Err(ApiError::Unavailable | ApiError::Invalid) => Output::SaveFailed(UNCONFIRMED),
        })
    }
}

impl State {
    fn save_standard(&mut self, kind: Kind) {
        if !self.navigation.same_session(&self.status) {
            return;
        }
        let p = &mut self.navigation.work;
        if p.pending.is_some()
            || p.detail.is_none()
            || p.edit.preedit().is_some()
            || p.edit.text.trim().is_empty()
        {
            return;
        }
        let (Some(id), Ok(session), Some(tx)) = (&p.selected, &self.status, &self.commands) else {
            return;
        };
        p.notice = None;
        let copy = p.edit.text.clone();
        let key = match &p.adding {
            Some(a) if a.id == *id && a.kind == kind && a.copy == copy => a.key.clone(),
            _ => Default::default(),
        };
        p.adding = Some(Adding {
            id: id.clone(),
            kind,
            copy: copy.clone(),
            key: key.clone(),
        });
        let req = Save {
            key,
            id: id.clone(),
            kind,
            copy,
        };
        p.pending = navigation::dispatch(tx, session, req);
        p.saving = p.pending.is_some();
        if !p.saving {
            p.notice = Some(UNAVAILABLE);
        }
    }
}

pub(super) fn view(p: &Panel) -> El {
    let mut form = col().gap(6.).child(
        input(&p.edit, "work-edit", "Add criterion, reason or note")
            .on_edit(|s: &mut State| &mut s.navigation.work.edit),
    );
    if p.pending.is_none() && !p.edit.text.trim().is_empty() {
        let mut acts = row().gap(6.);
        for (k, lbl, kind) in [
            ("check", "Add check criterion", Kind::Check),
            ("review", "Add review criterion", Kind::Review),
            ("decision", "Add decision", Kind::Decision),
            ("assumption", "Add assumption", Kind::Assumption),
            ("note", "Append note", Kind::Note),
        ] {
            let b = button(format!("work-add-{k}"), lbl);
            acts = acts.child(b.on_press(move |s: &mut State, _: &mut Tx| s.save_standard(kind)));
        }
        form = form.child(el().w_full().scroll_x().child(acts));
    }
    form
}

#[cfg(test)]
mod tests {
    use super::super::tests::{read_http, state, write_http};
    use super::*;
    use crate::app::Command;
    use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use std::{net::TcpListener, thread};

    const VIEW: &str = r#"{"ok":true,"data":{"task":{"id":"t","teamId":"tm","title":"Ship","state":"in_progress","threadId":"th","updatedAt":"v2","doneWhen":[{"id":"old","what":"Old","by":"review","state":"met","how":"proof"}],"reasons":[{"id":"r1","kind":"assumption","what":"Keep","state":"held","why":"Evidence"}],"notes":"[now u] hello"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th","attachments":[]}}"#;

    #[test]
    fn standards_contract_wire_errors_and_ui_preserve_edits() {
        let task = json(r#"{"id":"t","updatedAt":"v1","doneWhen":[{"id":"native-2","what":"Old","by":"review","state":"met","how":"proof","extra":42}],"reasons":[{"id":"r1","kind":"assumption","what":"Keep","state":"held","why":"Evidence"}]}"#).unwrap();
        let chk = patch(&task, Kind::Check, " Tests ").unwrap();
        let rows = chk.get("doneWhen").unwrap().as_array().unwrap();
        assert_eq!(string(&chk, "version"), Some("v1"));
        assert!(
            chk.get("state").is_none()
                && rows[0] == task.get("doneWhen").unwrap().as_array().unwrap()[0]
        );
        assert_eq!(
            (string(&rows[1], "id"), string(&rows[1], "by")),
            (Some("native-3"), Some("check"))
        );
        assert_eq!(
            string(
                &patch(&task, Kind::Review, "R")
                    .unwrap()
                    .get("doneWhen")
                    .unwrap()
                    .as_array()
                    .unwrap()[1],
                "by"
            ),
            Some("review")
        );
        assert_eq!(
            string(
                &patch(&task, Kind::Decision, "D")
                    .unwrap()
                    .get("reasons")
                    .unwrap()
                    .as_array()
                    .unwrap()[1],
                "state"
            ),
            Some("made")
        );
        assert_eq!(
            string(
                &patch(&task, Kind::Assumption, "A")
                    .unwrap()
                    .get("reasons")
                    .unwrap()
                    .as_array()
                    .unwrap()[1],
                "state"
            ),
            Some("open")
        );
        let note = patch(&task, Kind::Note, "hi").unwrap();
        assert_eq!(
            (string(&note, "appendNote"), note.get("notes")),
            (Some("hi"), None)
        );
        assert!(patch(&task, Kind::Note, " ").is_none());
        let bad = json(r#"{"id":"t","updatedAt":"v1","doneWhen":[{"id":"x","what":"B","by":"bot","state":"open","how":null}]}"#).unwrap();
        assert!(patch(&bad, Kind::Review, "N").is_none());

        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let serve = |st: &'static str, body: &'static str| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let h = thread::spawn(move || {
                let (mut s1, _) = l.accept().unwrap();
                let r1 = read_http(&mut s1);
                assert!(
                    r1.starts_with("POST /api/actions/open_task ")
                        && r1.to_lowercase().contains("x-api-key: secret")
                );
                write_http(&mut s1, "200 OK", VIEW);
                let (mut s2, _) = l.accept().unwrap();
                let r2 = read_http(&mut s2);
                let req = json(r2.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert!(
                    r2.starts_with("POST /api/actions/edit_task ")
                        && string(&req, "version") == Some("v2")
                        && string(&req, "appendNote") == Some("Keep me")
                );
                write_http(&mut s2, st, body);
            });
            (port, h)
        };
        let cases = [
            ("200 OK", VIEW),
            (
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
            ),
            (
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"not_found"}]}"#,
            ),
            ("401 Unauthorized", ""),
            ("500 Internal Server Error", ""),
            // The attempt whose reply was lost had landed.
            (
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"write_key_reused"}]}"#,
            ),
        ];
        for (i, (st, body)) in cases.into_iter().enumerate() {
            let (port, h) = serve(st, body);
            let mut sess = state().0.status.unwrap();
            sess.link.endpoint = crate::local::Endpoint::Local(port);
            let out = Save {
                key: Default::default(),
                id: "t".into(),
                kind: Kind::Note,
                copy: "Keep me".into(),
            }
            .run(&client, &sess)
            .unwrap();
            h.join().unwrap();
            assert!(match (i, out) {
                (0 | 5, Output::Saved(d)) => d.notes.as_deref() == Some("[now u] hello"),
                (1, Output::SaveFailed(m)) => m == STALE,
                (2, Output::ItemDenied(id)) => id == "t",
                (3, Output::AccessDenied) => true,
                (4, Output::SaveFailed(m)) => m == UNCONFIRMED,
                _ => false,
            });
        }
        let (s, jobs) = state();
        let detail = TaskDetail::parse(json(VIEW).unwrap().get("data").unwrap(), "t").unwrap();
        let mut rt = Runtime::new(
            s,
            |s, _| crate::work::view(s, col().w_full().h_full()),
            (900., 600.),
            Env::new(false, 2.),
        );
        rt.update(|s, tx| {
            s.go_new(crate::route::Page::Work.into(), tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some("t".into());
            s.navigation.work.detail = Some(detail);
        });
        rt.frame(1. / 60.);
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("work-add-note"))
        );
        rt.update(|s, tx| {
            s.navigation.work.edit.text = "Keep me".into();
            tx.focus("work-edit", false);
        });
        rt.frame(1. / 60.);
        for k in [
            "work-add-check",
            "work-add-review",
            "work-add-decision",
            "work-add-assumption",
            "work-add-note",
        ] {
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some(k) && e.rect[2] > 0. && e.rect[3] > 0.)
            );
        }
        rt.ime(Ime::Preedit("a".into(), Some((0, 1)), Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.work.selected.is_some());
        rt.ime(Ime::Commit(String::new()));
        rt.frame(1. / 60.);
        rt.update(|s, _| s.save_standard(Kind::Note));
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.work.saving && rt.state.navigation.work.pending.is_some());
        let Command::Screen(mut sess, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let (port, h) = serve(
            "422 Unprocessable Entity",
            r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
        );
        sess.link.endpoint = crate::local::Endpoint::Local(port);
        job(&client, &sess, &|| true);
        h.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_work(tx)));
        let w = &rt.state.navigation.work;
        assert_eq!(
            (w.notice, w.detail.is_some(), w.edit.text.as_str()),
            (Some(STALE), true, "Keep me")
        );
        // The same words again are the same addition, but only on the same task.
        let key = |s: &State| s.navigation.work.adding.as_ref().unwrap().key.clone();
        let (mut again, mut other) = (None, None);
        let first = key(&rt.state);
        rt.update(|s, _| {
            s.save_standard(Kind::Note);
            again = Some(key(s));
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some("other".into());
            s.save_standard(Kind::Note);
            other = Some(key(s));
        });
        assert_eq!(again.as_ref(), Some(&first));
        assert_ne!(other, again);
    }
}
