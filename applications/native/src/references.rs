use crate::design::controls::{Css, button};
use crate::{
    State,
    app::Session,
    knowledge::{DocumentView, Format, Open, OpenOutcome},
    navigation::{self, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, TextStyle, Tx, col, text};
use rune_http::Client;
use rune_json::Value;

const UNAVAILABLE: &str = "Document unavailable. Try again.";
const DENIED: &str = "Document unavailable. Access may have changed.";

pub fn ids(attachments: &[String], source: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let rest = attachments.iter().map(String::as_str);
    for raw in source.into_iter().chain(rest) {
        let id = raw.trim();
        if !id.is_empty() && !out.iter().any(|x| x == id) {
            out.push(id.into());
        }
    }
    out
}

enum Req {
    List(Vec<String>),
    Doc(String),
}
enum Out {
    List(Vec<(String, String)>),
    Doc(OpenOutcome),
}
impl Request for Req {
    type Output = Out;
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Out> {
        let Self::List(ids) = self else {
            let Self::Doc(id) = self else { unreachable!() };
            return Open(id).run(client, session).map(Out::Doc);
        };
        let arr = ids.iter().map(|s| s.as_str().into()).collect();
        let data = post(
            client,
            &session.link,
            "/api/actions/search_documents",
            object([("ids", Value::Array(arr))]),
        )
        .map_err(|_| UNAVAILABLE)?;
        let mut out = Vec::new();
        for r in data.as_array().ok_or(UNAVAILABLE)? {
            if let Some(id) = string(r, "id").map(str::trim) {
                let t = string(r, "title").map(str::trim).unwrap_or("");
                out.push((id.into(), if t.is_empty() { "Untitled" } else { t }.into()));
            }
        }
        Ok(Out::List(out))
    }
}

#[derive(Default)]
pub struct Panel {
    entries: Vec<(String, Option<String>)>,
    pub(crate) selected: Option<String>,
    opened: Option<DocumentView>,
    pending: Option<Pending<Out>>,
    notice: Option<&'static str>,
}

impl State {
    fn start_ref(&mut self, req: Req) {
        let ok = self.status.as_ref().ok().zip(self.commands.as_ref());
        let p = &mut self.navigation.work.references;
        p.pending = ok.and_then(|(s, c)| navigation::dispatch(c, s, req));
        p.notice = p.pending.is_none().then_some(UNAVAILABLE);
    }
    pub(crate) fn load_references(&mut self, ids: Vec<String>) {
        self.navigation.work.references = Default::default();
        self.navigation.work.references.entries = ids.iter().map(|i| (i.clone(), None)).collect();
        if !ids.is_empty() {
            self.start_ref(Req::List(ids));
        }
    }
    fn open_reference(&mut self, id: String, tx: &mut Tx) {
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return tx.clear_text_selection();
        }
        tx.clear_text_selection();
        let p = &mut self.navigation.work.references;
        (p.selected, p.opened) = (Some(id.clone()), None);
        self.start_ref(Req::Doc(id));
        tx.focus("reference-back", false);
    }
    pub(crate) fn poll_references(&mut self) -> bool {
        use OpenOutcome::*;
        let p = &mut self.navigation.work.references;
        let Some(res) = Pending::poll(&mut p.pending, UNAVAILABLE) else {
            return false;
        };
        match res {
            Ok(Out::List(f)) => {
                p.notice = None;
                for (id, slot) in &mut p.entries {
                    *slot = f.iter().find(|(k, _)| k == id).map(|(_, t)| t.clone());
                }
            }
            Ok(Out::Doc(Opened(d))) if p.selected.as_deref() == Some(&d.id) => {
                (p.opened, p.notice) = (Some(d), None);
            }
            Ok(Out::Doc(Denied(id))) if p.selected.as_deref() == Some(&id) => {
                (p.opened, p.notice) = (None, Some(DENIED));
                if let Some(e) = p.entries.iter_mut().find(|(k, _)| k == &id) {
                    e.1 = None;
                }
            }
            Err(msg) => (p.opened, p.notice) = (None, Some(msg)),
            _ => {}
        }
        true
    }
    pub(crate) fn close_reference(&mut self, tx: &mut Tx) {
        let p = &mut self.navigation.work.references;
        let ret = p.selected.take();
        (p.pending, p.opened, p.notice) = (None, None, None);
        tx.clear_text_selection();
        if let Some(id) = ret
            && p.entries.iter().any(|(k, t)| k == &id && t.is_some())
        {
            let key = format!("reference-{id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        } else {
            tx.focus("work-list", false);
        }
    }
}

pub fn view(p: &Panel) -> Option<El> {
    if p.entries.is_empty() {
        return None;
    }
    let (ink, muted) = (Color::srgb(0x282622), Color::srgb(0x655e53));
    let say = |s: &str, c| text(s.to_owned()).color(c).wrap();
    let head = text("Documents").font(TextStyle::new(15., 650.)).color(ink);
    let mut body = col().gap(8.).w_full().child(head);
    if p.selected.is_some() {
        let back = button("reference-back", "Return to task").on_press(State::close_reference);
        body = body.child(back);
    }
    if p.pending.is_some() {
        return Some(body.child(say("Loading documents…", muted)));
    }
    if let Some(m) = p.notice {
        return Some(body.child(say(m, muted).key("reference-notice")));
    }
    if let Some(d) = &p.opened {
        let doc = if d.format == Format::Markdown {
            say(&d.body, ink).key("reference-markdown").select_text()
        } else {
            say("HTML or unsupported document. Metadata only.", muted).key("reference-refusal")
        };
        return Some(body.child(say(&d.title, ink)).child(doc));
    }
    for (id, title) in &p.entries {
        let el = match title {
            Some(t) => {
                let target = id.clone();
                let open = move |s: &mut State, tx: &mut Tx| s.open_reference(target.clone(), tx);
                button(format!("reference-{id}"), t).on_press(open)
            }
            None => say(DENIED, muted).key(format!("reference-denied-{id}")),
        };
        body = body.child(el);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::Command, work::tests::*};
    use rune::{Env, Key, KeyEvent, Runtime};
    use std::{net::TcpListener, thread};

    #[test]
    fn references_resolve_open_and_focus() {
        assert_eq!(ids(&["a".into(), " b ".into()], Some(" a ")), ["a", "b"]);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (ok, err) = ("200 OK", "422 Unprocessable Entity");
            let t = r#"{"ok":true,"data":{"task":{"id":"t1","teamId":"tm","ownerAgentId":null,"title":"T","description":null,"descriptionFormat":"markdown","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"sourceDocumentId":"d1"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th","attachments":["d1","d2","d3"]}}"#;
            let ls = r#"{"ok":true,"data":[{"id":"d1","title":"D"},{"id":"d2","title":"A"}]}"#;
            let md = r#"{"ok":true,"data":{"document":{"id":"d1","title":"D","body":"  # Exact\n\n[source](doc:x)  ","format":"markdown","version":1,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}}"#;
            let ht = r#"{"ok":true,"data":{"document":{"id":"d2","title":"A","body":"<script>x</script>","format":"html","version":1,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}}"#;
            let no = r#"{"ok":false,"problems":[{"code":"not_found"}]}"#;
            let me = r#"{"ok":true,"data":{"user":{"id":"u","teams":[{"id":"team-1","name":"Studio"}]}}}"#;
            for (p, exp, st, out) in [
                ("open_task", r#"{"id":"t1"}"#, ok, t),
                ("open_user", "{}", ok, me),
                ("search_documents", r#"{"ids":["d1","d2","d3"]}"#, ok, ls),
                ("open_document", r#"{"id":"d1"}"#, ok, md),
                (
                    "search_users",
                    r#"{"ids":["u"],"limit":1}"#,
                    ok,
                    r#"{"ok":true,"data":[{"id":"u","name":"Ada"}]}"#,
                ),
                ("open_document", r#"{"id":"d2"}"#, ok, ht),
                (
                    "search_users",
                    r#"{"ids":["u"],"limit":1}"#,
                    ok,
                    r#"{"ok":true,"data":[{"id":"u","name":"Ada"}]}"#,
                ),
                ("open_document", r#"{"id":"d1"}"#, err, no),
            ] {
                let (mut s, _) = l.accept().unwrap();
                let r = read_http(&mut s);
                assert!(r.starts_with(&format!("POST /api/actions/{p} ")) && r.ends_with(exp));
                assert!(r.to_lowercase().contains("x-api-key: secret"));
                write_http(&mut s, st, out);
            }
        });
        let (mut s, jobs) = state();
        s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        let go = |rt: &mut Runtime<State>, open: Option<&str>| {
            if let Some(id) = open {
                rt.update(|s, tx| s.open_reference(id.into(), tx));
            }
            if let Ok(Command::Screen(sess, job)) = jobs.try_recv() {
                job(&client, &sess, &|| true);
            }
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        let has = |r: &Runtime<State>, k| {
            r.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };
        let esc = |r: &mut Runtime<State>| {
            r.key(KeyEvent {
                key: Key::Escape,
                mods: Default::default(),
            });
            r.frame(1. / 60.);
        };
        rt.update(|s, tx| s.go_new(crate::route::Page::Work.into(), tx));
        let _ = jobs.try_recv();
        rt.update(|s, tx| s.open_work_task("t1".into(), false, tx));
        go(&mut rt, None);
        // Task details also queue a follow lookup before document titles.
        assert!(matches!(jobs.try_recv(), Ok(Command::Screen(..))));
        go(&mut rt, None);
        assert!(has(&rt, "reference-d1") && has(&rt, "reference-denied-d3"));
        go(&mut rt, Some("d1"));
        assert_eq!(focused_key(&rt).as_deref(), Some("reference-back"));
        assert!(has(&rt, "reference-markdown"));
        assert_eq!(
            rt.state
                .navigation
                .work
                .references
                .opened
                .as_ref()
                .unwrap()
                .body,
            "  # Exact\n\n[source](doc:x)  "
        );
        esc(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("reference-d1"));
        go(&mut rt, Some("d2"));
        assert!(has(&rt, "reference-refusal") && !has(&rt, "reference-markdown"));
        go(&mut rt, Some("d1"));
        assert!(
            rt.state.navigation.work.references.opened.is_none() && has(&rt, "reference-notice")
        );
        esc(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("work-list"));
        srv.join().unwrap();
    }
}
