use super::*;
use crate::design::controls::{Css, button};
use crate::knowledge::{DocumentView, Format};
use rune::{TextEdit, TextStyle};
use std::ops::Range;

const STALE: &str = "Document changed. Reopen it and select the text again.";
const RESELECT: &str = "Document changed. Select the text again to use this draft.";
const RESELECT_SENT: &str = "Document changed. Your comment may already be in the discussion. Cancel the draft to check there, or select the text again to send it as a new comment.";
const INVALID: &str =
    "Enter a comment and check the proposed replacement. Long text must be shortened.";
const TEXT_MAX: usize = 16384;
const UNCERTAIN: &str = "Comment unconfirmed. Retry with the same message ID, or cancel the draft to open the discussion.";

#[derive(Clone)]
pub struct Note {
    pub doc: String,
    pub version: u64,
    pub range: Range<usize>,
    pub quote: String,
    pub key: String,
    pub words: String,
    pub replacement: Option<String>,
}
impl Note {
    fn input(&self, body: &str, version: u64, thread: &str) -> Option<Value> {
        if self.version != version
            || body.get(self.range.clone())? != self.quote
            || self.quote.is_empty()
            || self.words.trim().is_empty()
            || self.words.encode_utf16().count() > TEXT_MAX
        {
            return None;
        }
        let start = body.get(..self.range.start)?.encode_utf16().count() as u64;
        let end = start + self.quote.encode_utf16().count() as u64;
        let mut label = String::new();
        let mut units = 0;
        for ch in self.quote.chars() {
            units += ch.len_utf16();
            if units > 128 {
                break;
            }
            label.push(ch);
        }
        let spot = object([
            ("kind", "range".into()),
            ("start", start.into()),
            ("end", end.into()),
        ]);
        let anchor = object([
            ("id", self.key.as_str().into()),
            ("part", self.doc.as_str().into()),
            ("label", label.as_str().into()),
            ("spot", spot),
        ]);
        let mut fields = vec![
            ("clientKey".into(), self.key.as_str().into()),
            ("threadId".into(), thread.into()),
            ("text".into(), self.words.as_str().into()),
            ("anchor".into(), anchor),
        ];
        if let Some(to) = &self.replacement {
            if to == &self.quote
                || end - start > TEXT_MAX as u64
                || to.encode_utf16().count() > TEXT_MAX
            {
                return None;
            }
            fields.push((
                "change".into(),
                object([
                    ("from", self.quote.as_str().into()),
                    ("to", to.as_str().into()),
                ]),
            ));
        }
        Some(Value::Object(fields))
    }
    pub(super) fn post(
        self,
        c: &Client,
        s: &Session,
        verified: &dyn Fn() -> bool,
    ) -> navigation::Result<Output> {
        let raw = call(
            c,
            s,
            "open_document",
            object([("id", self.doc.as_str().into())]),
        )
        .map_err(|_| ERROR)?;
        let doc = DocumentView::parse(&raw, &self.doc)?;
        if doc.format != Format::Markdown
            || doc.status.as_deref() == Some("archived")
            || self.input(&doc.body, doc.version, "").is_none()
        {
            return Err(STALE);
        }
        if !verified() {
            return Err(ERROR);
        }
        let Output::Thread(_, thread) = Action::Discuss(self.doc.clone()).run(c, s)? else {
            return Ok(Output::DocDenied(self.doc));
        };
        // Opening the discussion may have been saved. The comment is not yet.
        crate::transport::begin_write();
        let input = self.input(&doc.body, doc.version, &thread).ok_or(STALE)?;
        if !verified() {
            return Err(ERROR);
        }
        let response = call(c, s, "send_message", input.clone()).map_err(|_| UNCERTAIN)?;
        let m = response.get("message").ok_or(UNCERTAIN)?;
        let p = m.get("payload").ok_or(UNCERTAIN)?;
        if string(m, "senderId") != Some(&s.user)
            || string(m, "threadId") != Some(&thread)
            || string(m, "clientKey") != Some(&self.key)
            || string(p, "text") != Some(&self.words)
            || ["anchor", "change"].iter().any(|k| {
                p.get(k).map(crate::asks::canonical) != input.get(k).map(crate::asks::canonical)
            })
        {
            return Err(UNCERTAIN);
        }
        crate::transport::settled();
        Ok(Output::Thread(self.doc, thread))
    }
}

#[derive(Default)]
pub(super) struct Draft {
    doc: String,
    range: Option<Range<usize>>,
    version: u64,
    words: TextEdit,
    replacement: TextEdit,
    propose: bool,
    sent: Option<Note>,
}
impl Draft {
    pub(super) fn attempted(&self, doc: &str) -> bool {
        self.is_for(doc) && self.sent.is_some()
    }
    pub(super) fn is_for(&self, doc: &str) -> bool {
        self.range.is_some() && self.doc == doc
    }
}

pub(crate) fn annotate(body: El, doc: &DocumentView, p: &Panel) -> El {
    let id = doc.id.clone();
    let revision = doc.version;
    let body = body.on_selection_change(move |s: &mut State, change, _| {
        if change.dragging() || !s.navigation.same_session(&s.status) {
            return;
        }
        let Some(sel) = change.selection().filter(|v| !v.truncated()) else {
            return;
        };
        let [part] = sel.texts() else {
            return;
        };
        let k = &mut s.navigation.knowledge;
        let Some(current) = k
            .opened
            .as_ref()
            .filter(|v| v.id == id && v.version == revision)
        else {
            return;
        };
        if k.discussion.pending.is_some() {
            return;
        }
        let draft = &mut k.discussion.draft;
        // Unfinished words stay on their text until that text's document has changed.
        let same = draft.is_for(&id) && draft.version == revision;
        if (!same || (draft.sent.is_none() && draft.words.text.is_empty() && !draft.propose))
            && part.is_selected()
            && current.body.get(part.range()) == Some(part.text())
        {
            if draft.doc != id {
                *draft = Draft::default();
                draft.doc = id.clone();
            }
            draft.sent = None;
            draft.range = Some(part.range());
            draft.version = revision;
            k.discussion.notice = None;
        }
    });
    let draft = &p.draft;
    let Some(range) = draft.range.clone().filter(|_| draft.is_for(&doc.id)) else {
        return body;
    };
    let current = draft.version == revision;
    let quote = match doc.body.get(range.clone()) {
        Some(quote) if current => format!("Selected text · {quote}"),
        _ if draft.sent.is_some() => RESELECT_SENT.into(),
        _ => RESELECT.into(),
    };
    let locked = draft.sent.is_some();
    let busy = p.pending.is_some();
    let mut form = col()
        .gap(6.)
        .w_full()
        .child(body)
        .child(text(quote).key("range-quote").wrap());
    let field = |edit: &TextEdit, key: &str, label: &str| {
        rune::text_input(edit, TextStyle::new(15., 400.))
            .highlight()
            .key(key.to_owned())
            .label(label.to_owned())
            .w_full()
            .h(65.)
    };
    if locked {
        form = form.child(text(draft.words.text.clone()).wrap());
        if draft.propose {
            form = form.child(text(format!("Replacement · {}", draft.replacement.text)).wrap());
        }
    } else {
        form = form.child(text("Comment")).child(
            field(&draft.words, "range-note", "Comment")
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.discussion.draft.words),
        );
        if draft.propose {
            form = form
                .child(text("Replacement text (leave empty to delete)"))
                .child(
                    field(&draft.replacement, "range-replacement", "Replacement text").on_edit(
                        |s: &mut State| &mut s.navigation.knowledge.discussion.draft.replacement,
                    ),
                );
        }
        form = form.child(
            button(
                "range-toggle",
                if draft.propose {
                    "Comment only"
                } else {
                    "Suggest a change"
                },
            )
            .on_press(|s: &mut State| {
                let d = &mut s.navigation.knowledge.discussion.draft;
                d.propose = !d.propose;
            }),
        );
    }
    if let Some(notice) = p.notice {
        form = form.child(muted("document-discussion-notice", notice));
    }
    let id = doc.id.clone();
    let send = current.then(|| {
        button(
            "range-send",
            if locked {
                "Retry comment"
            } else if draft.propose {
                "Send proposal"
            } else {
                "Send comment"
            },
        )
        .off(busy)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if !s.navigation.same_session(&s.status)
                || s.navigation.destination != Destination::Knowledge
            {
                return;
            }
            let k = &mut s.navigation.knowledge;
            let Some(current) = k
                .opened
                .as_ref()
                .filter(|v| v.id == id && v.version == revision)
            else {
                return;
            };
            let panel = &mut k.discussion;
            let d = &mut panel.draft;
            if panel.pending.is_some() || d.range.as_ref() != Some(&range) {
                return;
            }
            let note = if let Some(n) = &d.sent {
                n.clone()
            } else {
                let Ok(key) = crate::draft::new_key() else {
                    panel.notice = Some(ERROR);
                    return;
                };
                let n = Note {
                    doc: id.clone(),
                    version: revision,
                    range: range.clone(),
                    quote: current.body[range.clone()].into(),
                    key,
                    words: d.words.text.trim().into(),
                    replacement: d.propose.then(|| d.replacement.text.clone()),
                };
                if n.input(&current.body, revision, "").is_none() {
                    panel.notice = Some(INVALID);
                    return;
                }
                d.sent = Some(n.clone());
                n
            };
            s.request_discussion(Action::Post(note), tx);
        })
    });
    if let Some(send) = send {
        form = form.child(send);
    }
    form.child(button("range-cancel", "Cancel comment").off(busy).on_press(
        |s: &mut State, tx: &mut Tx| {
            let p = &mut s.navigation.knowledge.discussion;
            if p.pending.is_none() {
                p.draft = Default::default();
                p.notice = None;
                tx.clear_text_selection();
            }
        },
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::Command,
        knowledge::tests::{
            focused_key, no_proxy_client, read_http_request, session, state_with, write_http,
        },
    };
    use rune::{Env, Ime, Runtime};
    use std::{net::TcpListener, sync::mpsc, thread};

    fn document(version: u64, body: &str) -> String {
        format!(
            r#"{{"document":{{"id":"d","title":"Doc","body":"{body}","format":"markdown","version":{version},"updatedBy":"u","scopeKind":"factory","scopeId":null}},"ancestors":[],"children":[]}}"#
        )
    }
    fn parsed(version: u64, body: &str) -> DocumentView {
        let raw = crate::local::json(&document(version, body)).unwrap();
        DocumentView::parse(&raw, "d").unwrap()
    }
    // Long enough for moving buttons to settle under the pointer.
    fn frame(rt: &mut Runtime<State>) {
        for _ in 0..60 {
            rt.frame(1. / 60.);
        }
    }
    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    }
    fn write(rt: &mut Runtime<State>, key: &str, words: &str) {
        click(rt, key);
        frame(rt);
        rt.ime(Ime::Commit(words.into()));
        frame(rt);
    }
    // Drags from inside the text to past its end, moving the start until `quote` is selected.
    fn drag(rt: &mut Runtime<State>, quote: &str, from: usize) -> usize {
        let at = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("document-body-d"))
            .unwrap()
            .rect;
        let y = at[1] + at[3] / 2.;
        for step in from..100 {
            rt.update(|_, tx| tx.clear_text_selection());
            frame(rt);
            rt.pointer_down(at[0] + step as f32 * 2., y);
            rt.pointer_move(at[0] + at[2] - 1., y);
            frame(rt);
            rt.pointer_up(at[0] + at[2] - 1., y);
            frame(rt);
            let draft = &rt.state.navigation.knowledge.discussion.draft;
            let opened = rt.state.navigation.knowledge.opened.as_ref().unwrap();
            if draft.version == opened.version
                && draft.range.clone().and_then(|r| opened.body.get(r)) == Some(quote)
            {
                assert!(shown(rt, &format!("Selected text · {quote}")));
                return step;
            }
        }
        panic!("could not select {quote}");
    }
    fn shown(rt: &Runtime<State>, words: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref() == Some(words))
    }
    fn reader(port: u16) -> (Runtime<State>, mpsc::Receiver<Command>) {
        let (tx, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(session("w", "u", port)),
            tx,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (900., 1600.), Env::new(false, 2.));
        rt.update(|s, tx| {
            s.go_new(crate::route::Page::Knowledge.into(), tx);
            let k = &mut s.navigation.knowledge;
            k.selected = Some("d".into());
            k.opened = Some(parsed(2, "😀 old"));
        });
        frame(&mut rt);
        while jobs.try_recv().is_ok() {}
        (rt, jobs)
    }
    fn finish(rt: &mut Runtime<State>, jobs: &mpsc::Receiver<Command>, s: &Session) {
        let Ok(Command::Screen(_, job)) = jobs.try_recv() else {
            panic!("expected a send");
        };
        assert!(jobs.try_recv().is_err(), "sent twice");
        job(&no_proxy_client(), s, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        frame(rt);
    }

    #[test]
    fn clicked_proposal_sends_once_and_failed_retry_repeats_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let link = session("w", "u", port);
        let server = thread::spawn(move || {
            const THREAD: &str =
                r#"[{"id":"t","hostKind":"document","hostId":"d","deletedAt":null}]"#;
            let mut sent = Vec::new();
            for attempt in 0..2 {
                for path in ["open_document", "search_threads", "send_message"] {
                    let mut stream = listener.accept().unwrap().0;
                    let request = read_http_request(&mut stream);
                    assert!(request.starts_with(&format!("POST /api/actions/{path} ")));
                    let input = request.split_once("\r\n\r\n").unwrap().1.to_owned();
                    let data = match path {
                        "open_document" => document(2, "😀 old"),
                        "search_threads" => {
                            assert_eq!(input, r#"{"host":{"kind":"document","id":"d"}}"#);
                            THREAD.into()
                        }
                        _ => {
                            let v = crate::local::json(&input).unwrap();
                            let ack = object([(
                                "message",
                                object([
                                    ("id", "m".into()),
                                    ("senderId", "u".into()),
                                    ("threadId", "t".into()),
                                    ("clientKey", v.get("clientKey").unwrap().clone()),
                                    (
                                        "payload",
                                        object([
                                            ("text", v.get("text").unwrap().clone()),
                                            ("anchor", v.get("anchor").unwrap().clone()),
                                            ("change", v.get("change").unwrap().clone()),
                                        ]),
                                    ),
                                ]),
                            )]);
                            sent.push(v);
                            ack.to_string()
                        }
                    };
                    if path == "send_message" && attempt == 0 {
                        write_http(&mut stream, "500 Error", "lost");
                    } else {
                        let reply = format!(r#"{{"ok":true,"data":{data}}}"#);
                        write_http(&mut stream, "200 OK", &reply);
                    }
                }
            }
            sent
        });
        let (mut rt, jobs) = reader(port);
        drag(&mut rt, "old", 0);
        write(&mut rt, "range-note", "Update");
        click(&mut rt, "range-toggle");
        frame(&mut rt);
        write(&mut rt, "range-replacement", "new");
        click(&mut rt, "range-send");
        click(&mut rt, "range-send");
        frame(&mut rt);
        finish(&mut rt, &jobs, &link);
        assert!(shown(&rt, UNCERTAIN) && shown(&rt, "Update"));
        assert!(shown(&rt, "Replacement · new"));
        assert_eq!(focused_key(&rt).as_deref(), Some("range-send"));
        click(&mut rt, "document-discuss");
        frame(&mut rt);
        assert!(
            jobs.try_recv().is_err(),
            "checking discussion discarded a pending comment"
        );
        click(&mut rt, "range-send");
        frame(&mut rt);
        finish(&mut rt, &jobs, &link);
        assert_eq!(rt.state.reader.thread_id(), Some("t"));

        let sent = server.join().unwrap();
        assert_eq!(sent[0].to_string(), sent[1].to_string());
        let key = string(&sent[0], "clientKey").unwrap();
        let want = format!(
            r#"{{"clientKey":"{key}","threadId":"t","text":"Update","anchor":{{"id":"{key}","part":"d","label":"old","spot":{{"kind":"range","start":3,"end":6}}}},"change":{{"from":"old","to":"new"}}}}"#
        );
        assert_eq!(sent[0].to_string(), want);
    }

    #[test]
    fn stale_clicks_send_nothing_and_reopening_keeps_the_words() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let link = session("w", "u", port);
        let server = thread::spawn(move || {
            for data in [document(3, "😀 old!"), "[]".into()] {
                let mut stream = listener.accept().unwrap().0;
                read_http_request(&mut stream);
                let reply = format!(r#"{{"ok":true,"data":{data}}}"#);
                write_http(&mut stream, "200 OK", &reply);
            }
        });
        let (mut rt, jobs) = reader(port);
        let step = drag(&mut rt, "old", 0);
        write(&mut rt, "range-note", "Update");
        // The click lands on the page drawn before the document or person changed.
        rt.state.navigation.knowledge.opened = Some(parsed(3, "😀 old!"));
        click(&mut rt, "range-send");
        assert!(jobs.try_recv().is_err());
        frame(&mut rt);
        assert!(rt.find("range-send").is_none() && shown(&rt, "Update"));
        rt.update(|s, tx| s.open_knowledge_document("d".into(), tx));
        finish(&mut rt, &jobs, &link);
        server.join().unwrap();
        drag(&mut rt, "old!", step);
        let draft = &rt.state.navigation.knowledge.discussion.draft;
        assert_eq!((draft.version, draft.words.text.as_str()), (3, "Update"));
        rt.state.status = Ok(session("w", "other", port));
        click(&mut rt, "range-send");
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn exact_range_comment_and_change() {
        let mut note = Note {
            doc: "d".into(),
            version: 2,
            range: 5..8,
            quote: "old".into(),
            key: "key".into(),
            words: "Update".into(),
            replacement: None,
        };
        let input = note.input("😀 old", 2, "t").unwrap();
        assert_eq!(
            input
                .get("anchor")
                .unwrap()
                .get("spot")
                .unwrap()
                .get("start")
                .unwrap()
                .as_u64(),
            Some(3)
        );
        assert_eq!(
            input
                .get("anchor")
                .unwrap()
                .get("spot")
                .unwrap()
                .get("end")
                .unwrap()
                .as_u64(),
            Some(6)
        );
        assert!(input.get("change").is_none());
        note.replacement = Some("Friday".into());
        let body = note.input("😀 old", 2, "t").unwrap();
        assert_eq!(string(&body, "clientKey"), Some("key"));
        assert_eq!(string(body.get("change").unwrap(), "from"), Some("old"));
        assert_eq!(string(body.get("change").unwrap(), "to"), Some("Friday"));
        assert!(note.input("😀 old", 3, "t").is_none());
        assert!(note.input("😀 new", 2, "t").is_none());
        note.words = "é".repeat(TEXT_MAX);
        assert!(note.input("😀 old", 2, "t").is_some());
        note.words.push('x');
        assert!(note.input("😀 old", 2, "t").is_none());
        note.words = "Update".into();
        note.range = 1..4;
        assert!(note.input("😀 old", 2, "t").is_none());
    }
}
