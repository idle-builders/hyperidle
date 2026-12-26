use crate::design::controls::{button, input};
use crate::{
    State,
    app::Session,
    knowledge::{DocumentView, Format},
    local::json,
    navigation::{self, Pending, Request},
    people::{Browse, Person, Team},
    reader::{object, string},
};
use rune::{El, TextEdit, Tx, col, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::time::Duration;

const UNCONFIRMED: &str = "Save unconfirmed. Reload document to check before saving again.";
const CONFLICT: &str = "Document changed elsewhere. Reload to review the latest version.";
const ACCESS: &str = "Workspace access denied. Reload document to check.";
const TEAMS_ERR: &str = "Teams unavailable. Try again.";
#[derive(Default)]
pub struct Panel {
    pub(crate) title: TextEdit,
    discipline: TextEdit,
    icon: TextEdit,
    pending: Option<Pending<SaveOutcome>>,
    teams_pending: Option<Pending<(Vec<Person>, Vec<Team>)>>,
    teams: Option<Vec<(String, String)>>,
    notice: Option<&'static str>,
    blocked: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Title(String),
    Icon(String),
    Discipline(String),
    Publish,
    Scope(&'static str, Option<String>),
    Move(Option<String>),
    Order(u64),
}
#[derive(Debug, PartialEq)]
enum SaveOutcome {
    Saved(DocumentView),
    Conflict,
    Denied,
    Access,
    Refused(&'static str),
    Unconfirmed,
}
struct Save(String, u64, Change);
impl Save {
    fn payload(&self) -> Value {
        use Change::*;
        let opt = |s: &str| {
            if s.trim().is_empty() {
                Value::Null
            } else {
                s.trim().into()
            }
        };
        let mut f = vec![
            ("id".into(), self.0.as_str().into()),
            ("version".into(), self.1.into()),
        ];
        match &self.2 {
            Icon(v) => f.push(("icon".into(), opt(v))),
            Title(v) => f.push(("title".into(), v.trim().into())),
            Discipline(v) => f.push(("discipline".into(), opt(v))),
            Publish => f.push(("status".into(), "active".into())),
            Scope(k, id) => {
                let v = id.as_deref().map_or(Value::Null, opt);
                f.extend([("scopeKind".into(), (*k).into()), ("scopeId".into(), v)]);
            }
            Move(p) => {
                let v = p.as_ref().map_or(Value::Null, |id| {
                    object([("kind", "document".into()), ("id", id.as_str().into())])
                });
                f.push(("parent".into(), v));
            }
            Order(pos) => f.push(("position".into(), (*pos).into())),
        }
        Value::Object(f)
    }
}
fn classify(env: &Value) -> Option<SaveOutcome> {
    use SaveOutcome::*;
    let probs = env.get("problems")?.as_array().filter(|p| !p.is_empty())?;
    let codes: Vec<&str> = probs
        .iter()
        .map(|p| string(p, "code").filter(|c| !c.trim().is_empty()))
        .collect::<Option<_>>()?;
    if codes.contains(&"no_person") {
        Some(Access)
    } else if codes.contains(&"not_found") {
        Some(Denied)
    } else if codes.contains(&"stale") {
        Some(Conflict)
    } else {
        let msg = codes.iter().find_map(|c| match *c {
            "scope_too_wide" => Some("Visibility cannot be wider than parent."),
            "cycle" | "depth_exceeded" | "forbidden_parent" | "parent_not_found" => {
                Some("Selected parent cannot be used.")
            }
            "status_from_archived" => Some("Publish this archived document first."),
            "scope_needs_id" => Some("Choose a team first."),
            "title_required" => Some("Title required."),
            _ => None,
        });
        Some(Refused(msg.unwrap_or("Edit refused by workspace.")))
    }
}
impl Request for Save {
    type Output = SaveOutcome;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<SaveOutcome> {
        use SaveOutcome::*;
        let go = || -> Option<SaveOutcome> {
            let base = &session.link.endpoint;
            let req = HttpRequest::post(format!("{base}/api/actions/edit_document"))
                .header("X-API-Key", &session.link.key)
                .header("Content-Type", "application/json")
                .timeout(Duration::from_secs(5))
                .body(self.payload().to_string().into_bytes());
            let resp = crate::transport::send(client, &req).ok()?;
            let st = resp.status();
            match st {
                401 | 403 => return Some(Access),
                400 => return Some(Refused("Edit refused by workspace.")),
                200 | 422 => {}
                _ => return None,
            }
            let bytes = resp.read_to_end_limited(8 * 1024 * 1024).ok()?;
            let env = json(std::str::from_utf8(&bytes).ok()?)?;
            match (st, env.get("ok").and_then(Value::as_bool)) {
                (200, Some(true)) => {
                    let doc = DocumentView::parse(env.get("data")?, &self.0).ok()?;
                    (doc.version > self.1).then_some(Saved(doc))
                }
                (422, Some(false)) => classify(&env),
                _ => None,
            }
        };
        Ok(go().unwrap_or(Unconfirmed))
    }
}
fn is_memory(d: &DocumentView) -> bool {
    d.scope_kind == "user" && d.parent_kind.is_none() && d.slot == "ordinary"
}
fn sibling_positions(doc: &DocumentView) -> (Option<u64>, Option<u64>) {
    let mut rows: Vec<(u64, String, &str, &str)> = doc
        .siblings
        .iter()
        .map(|(id, t, p)| (*p, t.to_lowercase(), t.as_str(), id.as_str()))
        .collect();
    rows.push((doc.position, doc.title.to_lowercase(), &doc.title, &doc.id));
    rows.sort();
    let i = rows.iter().position(|r| r.3 == doc.id).unwrap();
    let prev = i.checked_sub(1).map(|j| rows[j].0);
    let earlier = prev
        .filter(|&p| p > 0)
        .map(|p| p - 1)
        .or_else(|| (doc.position > 0).then(|| if prev.is_some() { 0 } else { doc.position - 1 }));
    (earlier, rows.get(i + 1).map(|n| n.0.saturating_add(1)))
}
impl Panel {
    pub fn opened(&mut self, doc: &DocumentView) {
        *self = Self::default();
        self.icon.text = doc.icon.clone().unwrap_or_default();
        self.title.text = doc.title.clone();
        self.discipline.text = doc.discipline.clone().unwrap_or_default();
    }
    /// Updates untouched inputs from a background re-read without disturbing typing or open menus.
    pub fn refresh(&mut self, old: &DocumentView, doc: &DocumentView) {
        let old_icon = old.icon.as_deref().unwrap_or_default();
        if self.icon.text == old_icon && self.icon.preedit().is_none() {
            self.icon.text = doc.icon.clone().unwrap_or_default();
        }
        if self.title.text == old.title && self.title.preedit().is_none() {
            self.title.text = doc.title.clone();
        }
        let old_disc = old.discipline.as_deref().unwrap_or_default();
        if self.discipline.text == old_disc && self.discipline.preedit().is_none() {
            self.discipline.text = doc.discipline.clone().unwrap_or_default();
        }
    }
    pub(crate) fn saving(&self) -> bool {
        self.pending.is_some()
    }
    pub fn preediting(&self) -> bool {
        self.icon.preedit().is_some()
            || self.title.preedit().is_some()
            || self.discipline.preedit().is_some()
    }
    pub fn close_picker(&mut self, tx: &mut Tx) -> bool {
        if self.teams.is_none() && self.teams_pending.is_none() {
            return false;
        }
        (self.teams, self.teams_pending) = (None, None);
        tx.focus("document-team-pick", false);
        true
    }
}
impl State {
    fn can_share(&self) -> bool {
        let p = &self.navigation.knowledge;
        let md = p
            .opened
            .as_ref()
            .is_some_and(|d| d.format == Format::Markdown);
        self.navigation.same_session(&self.status)
            && md
            && p.sharing.pending.is_none()
            && !p.sharing.blocked
    }
    pub fn load_sharing_teams(&mut self, tx: &mut Tx) {
        let k = &self.navigation.knowledge;
        if !self.can_share() || k.opened.as_ref().is_none_or(is_memory) {
            return;
        }
        let s = &mut self.navigation.knowledge.sharing;
        (s.teams, s.notice) = (Some(Vec::new()), None);
        if let (Ok(sess), Some(cmds)) = (&self.status, &self.commands) {
            s.teams_pending = navigation::dispatch(cmds, sess, Browse(String::new()));
        }
        if s.teams_pending.is_some() {
            tx.focus("knowledge-close-doc", false);
        } else {
            (s.teams, s.notice) = (None, Some(TEAMS_ERR));
        }
    }
    pub fn share_document(&mut self, change: Change, tx: &mut Tx) {
        use Change::*;
        if !self.can_share() {
            return;
        }
        let p = &mut self.navigation.knowledge;
        let pre = matches!(&change, Icon(_)) && p.sharing.icon.preedit().is_some()
            || matches!(&change, Title(_)) && p.sharing.title.preedit().is_some()
            || matches!(&change, Discipline(_)) && p.sharing.discipline.preedit().is_some();
        if pre {
            return;
        }
        if let Icon(v) = &change
            && v.trim().chars().count() > 16
        {
            p.sharing.notice = Some("Icon must be 16 characters or fewer.");
            return tx.focus("document-icon-edit", false);
        }
        if let Title(v) = &change
            && v.trim().is_empty()
        {
            p.sharing.notice = Some("Title required.");
            return tx.focus("document-title-edit", false);
        }
        if let Scope(k, id) = &change
            && *k != "factory"
            && id.as_deref().is_none_or(|v| v.trim().is_empty())
        {
            p.sharing.notice = Some(if *k == "team" {
                "Choose a team first."
            } else {
                ACCESS
            });
            return;
        }
        let doc = p.opened.as_ref().unwrap();
        let req = Save(doc.id.clone(), doc.version, change);
        (p.sharing.notice, p.sharing.teams, p.sharing.teams_pending) = (None, None, None);
        if let (Ok(sess), Some(cmds)) = (&self.status, &self.commands) {
            p.sharing.pending = navigation::dispatch(cmds, sess, req);
        }
        if p.sharing.pending.is_some() {
            tx.focus("knowledge-close-doc", false);
        } else {
            (p.sharing.notice, p.sharing.blocked) = (Some(UNCONFIRMED), true);
            tx.focus("document-reload", false);
        }
    }
    pub fn poll_sharing(&mut self, tx: &mut Tx) -> bool {
        use SaveOutcome::*;
        let p = &mut self.navigation.knowledge;
        let mut changed = false;
        if let Some(res) = Pending::poll(&mut p.sharing.teams_pending, TEAMS_ERR) {
            changed = true;
            let cur = p.opened.as_ref().and_then(|d| {
                (d.scope_kind == "team")
                    .then_some(d.scope_id.as_deref())
                    .flatten()
            });
            let err = res.is_err();
            let ts: Vec<_> = res
                .map(|(_, v)| {
                    v.into_iter()
                        .filter(|t| Some(t.id.as_str()) != cur)
                        .map(|t| (t.id, t.name))
                        .collect()
                })
                .unwrap_or_default();
            if let Some((first, _)) = ts.first() {
                tx.focus(format!("document-team-{first}"), false);
                p.sharing.teams = Some(ts);
            } else {
                let msg = if err {
                    TEAMS_ERR
                } else {
                    "No other teams available."
                };
                (p.sharing.teams, p.sharing.notice) = (None, Some(msg));
                tx.focus("document-team-pick", false);
            }
        }
        if let Some(res) = Pending::poll(&mut p.sharing.pending, UNCONFIRMED) {
            changed = true;
            match res {
                Ok(Saved(doc)) if p.selected.as_deref() == Some(doc.id.as_str()) => {
                    p.sync_saved_document(&doc);
                    p.sharing.opened(&doc);
                    p.opened = Some(doc);
                    tx.focus("knowledge-close-doc", false);
                }
                Ok(Saved(_)) => {}
                Ok(Denied) => {
                    if let Some(id) = p.selected.clone() {
                        p.drop_denied_document(&id, tx);
                    }
                }
                Ok(Refused(msg)) => {
                    p.sharing.notice = Some(msg);
                    tx.focus("knowledge-close-doc", false);
                }
                out => {
                    let msg = match out {
                        Ok(Conflict) => CONFLICT,
                        Ok(Access) => ACCESS,
                        _ => UNCONFIRMED,
                    };
                    (p.sharing.notice, p.sharing.blocked) = (Some(msg), true);
                    tx.focus("document-reload", false);
                }
            }
        }
        changed
    }
}
fn act(k: impl Into<String>, l: &str, ch: Change) -> El {
    button(k, l).on_press(move |s: &mut State, tx: &mut Tx| s.share_document(ch.clone(), tx))
}
pub fn view(panel: &crate::knowledge::Panel) -> El {
    use Change::*;
    let p = &panel.sharing;
    let Some(doc) = &panel.opened else {
        return col().key("document-sharing");
    };
    let mut u = col().key("document-sharing").gap(6.).w_full();
    if let Some(n) = p.notice {
        u = u.child(text(n).key("document-sharing-notice").wrap());
    }
    if p.pending.is_some() {
        return u.child(text("Saving…").key("document-saving"));
    }
    if p.blocked {
        let id = doc.id.clone();
        let on = move |s: &mut State, tx: &mut Tx| s.open_knowledge_document(id.clone(), tx);
        return u.child(button("document-reload", "Reload document").on_press(on));
    }
    if doc.status.as_deref() == Some("archived") {
        u = u.child(text("Archived — publish to edit metadata.").wrap());
        return u.child(act("document-publish", "Publish", Publish));
    }
    let st = |s: &mut State, tx: &mut Tx| {
        s.share_document(Title(s.navigation.knowledge.sharing.title.text.clone()), tx);
    };
    let sd = |s: &mut State, tx: &mut Tx| {
        s.share_document(
            Discipline(s.navigation.knowledge.sharing.discipline.text.clone()),
            tx,
        );
    };
    let si = |s: &mut State, tx: &mut Tx| {
        s.share_document(Icon(s.navigation.knowledge.sharing.icon.text.clone()), tx);
    };
    u = u
        .child(
            input(&p.icon, "document-icon-edit", "Icon (up to 16 characters)")
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.sharing.icon)
                .on_submit(si),
        )
        .child(button("document-save-icon", "Save icon").on_press(si));
    if doc.icon.is_some() {
        u = u.child(act(
            "document-clear-icon",
            "Clear icon",
            Icon(String::new()),
        ));
    }
    let tf = input(&p.title, "document-title-edit", "Title")
        .on_edit(|s: &mut State| &mut s.navigation.knowledge.sharing.title);
    let df = input(&p.discipline, "document-discipline", "Discipline")
        .on_edit(|s: &mut State| &mut s.navigation.knowledge.sharing.discipline);
    u = u
        .child(tf.on_submit(st))
        .child(button("document-save-title", "Save title").on_press(st))
        .child(df.on_submit(sd))
        .child(button("document-save-discipline", "Save discipline").on_press(sd));
    if doc.status.as_deref() != Some("active") {
        u = u.child(act("document-publish", "Publish", Publish));
    }
    let slotted = doc.slot != "ordinary";
    let art = matches!(doc.parent_kind.as_deref(), Some("task" | "thread"));
    if !is_memory(doc) {
        if doc.scope_kind != "factory" {
            let c = Scope("factory", None);
            u = u.child(act("document-factory", "Share with factory", c));
        }
        let pick = button("document-team-pick", "Share with team");
        u = u.child(pick.on_press(State::load_sharing_teams));
        if p.teams_pending.is_some() {
            u = u.child(text("Loading teams…"));
        } else if let Some(teams) = &p.teams {
            for (tid, name) in teams {
                let k = format!("document-team-{tid}");
                let c = Scope("team", Some(tid.clone()));
                u = u.child(act(k, &format!("Share with {name}"), c));
            }
            let on = |s: &mut State, tx: &mut Tx| {
                s.navigation.knowledge.sharing.close_picker(tx);
            };
            u = u.child(button("document-team-cancel", "Cancel").on_press(on));
        }
        if doc.scope_kind != "user" && !art && !(slotted && doc.parent_kind.is_none()) {
            let on = |s: &mut State, tx: &mut Tx| {
                let id = s.status.as_ref().ok().map(|x| x.user.clone());
                s.share_document(Scope("user", id), tx);
            };
            u = u.child(button("document-private", "Make private").on_press(on));
        }
    }
    if !slotted && !is_memory(doc) && !art {
        let (earlier, later) = sibling_positions(doc);
        if let Some(pos) = earlier {
            u = u.child(act("document-order-earlier", "Move earlier", Order(pos)));
        }
        if let Some(pos) = later {
            u = u.child(act("document-order-later", "Move later", Order(pos)));
        }
        if doc.parent_id.is_some() {
            u = u.child(act("document-move-root", "Move to top of tree", Move(None)));
        }
        for (id, label) in panel.move_targets() {
            let k = format!("document-parent-{id}");
            u = u.child(act(k, &format!("Move under {label}"), Move(Some(id))));
        }
    }
    u
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use crate::knowledge::{Document, tests::*};
    use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};
    use std::{net::TcpListener, path::PathBuf, sync::mpsc, thread};
    fn serve(resps: Vec<(&'static str, bool, String)>) -> (u16, thread::JoinHandle<()>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            for (path, ok, body) in resps {
                let (mut s, _) = l.accept().unwrap();
                let req = read_http_request(&mut s);
                assert!(req.starts_with(&format!("POST /api/actions/{path} ")));
                let st = ["422 Unprocessable Entity", "200 OK"][ok as usize];
                write_http(&mut s, st, &body);
            }
        });
        (port, h)
    }
    fn doc(t: &str, v: u64, sk: &str, sid: &str, pos: u64) -> String {
        format!(
            r#"{{"ok":true,"data":{{"document":{{"id":"child","title":"{t}","body":"hi","format":"markdown","status":"proposed","version":{v},"updatedBy":"u-1","scopeKind":"{sk}","scopeId":{sid},"slot":"ordinary","parentKind":"document","parentId":"root","position":{pos}}},"ancestors":[{{"id":"root","title":"Root"}}],"children":[],"siblings":[{{"id":"sib","title":"Sib","position":0}}],"scopeName":"S"}}}}"#
        )
    }
    fn err(c: &str) -> String {
        format!(r#"{{"ok":false,"problems":[{{"code":"{c}","message":"x"}}]}}"#)
    }
    #[test]
    fn rune_icon_loads_tree_detail_keyboard_ime_limits_clear_and_stale_reload() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let max_emoji = "🌱".repeat(16); // 16 code points — exact Zod max(16) boundary.
        let max_emoji_srv = max_emoji.clone();
        let doc_with_icon = |v: u64, icon: Option<&str>| {
            let encoded = json(&doc("Child", v, "factory", "null", 0))
                .unwrap()
                .to_string();
            let icon_json = icon.map_or(Value::Null, Value::from).to_string();
            encoded.replace(
                "\"body\":\"hi\"",
                &format!("\"body\":\"hi\",\"icon\":{icon_json}"),
            )
        };
        let search = r#"{"ok":true,"data":[{"id":"root","title":"Root","icon":null,"parentKind":null,"parentId":null,"position":0,"format":"markdown","status":"active"},{"id":"child","title":"Child","icon":"🌱","parentKind":"document","parentId":"root","position":0,"format":"markdown","status":"proposed"}]}"#;
        let server = thread::spawn(move || {
            // 1. search_documents
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/search_documents "));
            write_http(&mut stream, "200 OK", search);
            // 2. open_document (v1, icon "🌱")
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_document "));
            write_http(&mut stream, "200 OK", &doc_with_icon(1, Some("🌱")));
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/search_users "));
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
            // 3-6. edit_document: change to "📚" (v1->v2), clear to null (v2->v3), set 16 code points (v3->v4), stale (v4->422)
            for (version, icon) in [
                (1u64, Some("📚")),
                (2, None),
                (3, Some(max_emoji_srv.as_str())),
                (4, Some("x")),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                assert!(request.starts_with("POST /api/actions/edit_document "));
                let payload = json(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(
                    payload.get("version").and_then(Value::as_u64),
                    Some(version)
                );
                assert_eq!(
                    payload.get("icon"),
                    Some(&icon.map_or(Value::Null, Value::from))
                );
                assert!(payload.get("body").is_none() && payload.get("format").is_none());
                if version == 4 {
                    write_http(&mut stream, "422 Unprocessable Entity", &err("stale"));
                } else {
                    write_http(&mut stream, "200 OK", &doc_with_icon(version + 1, icon));
                }
            }
            // 7. open_document reload after stale conflict (v5, icon "🔥" changed elsewhere)
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_document "));
            write_http(&mut stream, "200 OK", &doc_with_icon(5, Some("🔥")));
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/search_users "));
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
        });
        let (sender, jobs) = mpsc::channel();
        let (client, session) = (no_proxy_client(), session("w", "u-1", port));
        let state = state_with(
            PathBuf::new(),
            Ok(session.clone()),
            sender,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
            else {
                panic!()
            };
            job(&client, &session, &|| true);
            rt.update(|st, tx| assert!(st.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        let key = |rt: &mut Runtime<State>, key: Key| {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(1. / 60.);
        };
        let label = |rt: &Runtime<State>, k: &str| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(k))
                .and_then(|e| e.label)
        };
        let text_of = |rt: &Runtime<State>, k: &str| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(k))
                .and_then(|e| e.text)
        };
        let has = |rt: &Runtime<State>, k: &str| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };

        // Load tree: icon from search_documents displays in tree label.
        rt.update(|st, tx| st.go_new(crate::route::Page::Knowledge.into(), tx));
        step(&mut rt);
        assert_eq!(
            label(&rt, "document-child").as_deref(),
            Some("🌱 Child · Draft")
        );
        assert_eq!(label(&rt, "document-root").as_deref(), Some("Root"));

        // Open document: icon from open_document displays in detail title, input, and Clear icon is shown.
        rt.update(|st, tx| st.open_knowledge_document("child".into(), tx));
        step(&mut rt);
        assert_eq!(
            text_of(&rt, "knowledge-doc-title").as_deref(),
            Some("🌱 Child")
        );
        assert_eq!(rt.state.navigation.knowledge.sharing.icon.text, "🌱");
        assert!(has(&rt, "document-clear-icon"));

        // Keyboard + IME in document-icon-edit: preedit blocks Escape and Enter; commit + Enter saves.
        rt.update(|st, tx| {
            st.navigation.knowledge.sharing.icon.text.clear();
            tx.focus("document-icon-edit", false);
        });
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("📚".into(), Some((0, 4)), Vec::new()));
        key(&mut rt, Key::Escape);
        assert!(rt.state.navigation.knowledge.opened.is_some());
        key(&mut rt, Key::Enter);
        assert!(jobs.try_recv().is_err());
        rt.ime(Ime::Commit("📚".into()));
        key(&mut rt, Key::Enter);
        step(&mut rt);
        assert_eq!(
            label(&rt, "document-child").as_deref(),
            Some("📚 Child · Draft")
        );
        assert_eq!(
            text_of(&rt, "knowledge-doc-title").as_deref(),
            Some("📚 Child")
        );
        assert_eq!(rt.state.navigation.knowledge.sharing.icon.text, "📚");
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-close-doc"));

        // Keyboard Space on Clear icon sends icon: null, clears tree & detail, and hides Clear icon.
        rt.update(|_, tx| tx.focus("document-clear-icon", false));
        rt.frame(1. / 60.);
        key(&mut rt, Key::Text(" ".into()));
        step(&mut rt);
        assert_eq!(
            label(&rt, "document-child").as_deref(),
            Some("Child · Draft")
        );
        assert_eq!(
            text_of(&rt, "knowledge-doc-title").as_deref(),
            Some("Child")
        );
        assert_eq!(rt.state.navigation.knowledge.sharing.icon.text, "");
        assert!(!has(&rt, "document-clear-icon"));

        // Overlong icons (>16 code points) are refused locally
        // without dispatching an invalid edit_document request, keeping focus on document-icon-edit.
        for overlong in ["🌱".repeat(17), "a".repeat(17)] {
            rt.update(|st, tx| {
                st.navigation.knowledge.sharing.icon.text = overlong;
                tx.focus("document-icon-edit", false);
            });
            rt.frame(1. / 60.);
            key(&mut rt, Key::Enter);
            assert!(jobs.try_recv().is_err());
            assert!(rt.state.navigation.knowledge.sharing.notice.is_some());
            assert_eq!(focused_key(&rt).as_deref(), Some("document-icon-edit"));
        }

        // Exact 16 code point boundary ("🌱".repeat(16)) is accepted and saved.
        rt.update(|st, tx| {
            st.navigation.knowledge.sharing.icon.text = max_emoji.clone();
            tx.focus("document-icon-edit", false);
        });
        rt.frame(1. / 60.);
        key(&mut rt, Key::Enter);
        step(&mut rt);
        assert_eq!(
            rt.state
                .navigation
                .knowledge
                .opened
                .as_ref()
                .unwrap()
                .icon
                .as_deref(),
            Some(max_emoji.as_str())
        );

        // Stale conflict blocks retry, focuses document-reload, and keyboard reload syncs BOTH detail and tree.
        rt.update(|st, tx| st.share_document(Change::Icon("x".into()), tx));
        step(&mut rt);
        assert!(rt.state.navigation.knowledge.sharing.blocked);
        assert_eq!(focused_key(&rt).as_deref(), Some("document-reload"));
        rt.update(|st, tx| st.share_document(Change::Icon("retry".into()), tx));
        assert!(jobs.try_recv().is_err());
        key(&mut rt, Key::Text(" ".into()));
        step(&mut rt);
        assert_eq!(
            text_of(&rt, "knowledge-doc-title").as_deref(),
            Some("🔥 Child")
        );
        assert_eq!(
            label(&rt, "document-child").as_deref(),
            Some("🔥 Child · Draft")
        );
        assert_eq!(rt.state.navigation.knowledge.sharing.icon.text, "🔥");
        assert!(!rt.state.navigation.knowledge.sharing.blocked);
        server.join().unwrap();
    }
    #[test]
    fn rune_icon_saves_confirmed_values_and_blocks_stale_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (version, icon) in [(1, Some("🌱")), (2, Some("📚")), (3, None), (4, Some("x"))]
            {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                assert!(request.starts_with("POST /api/actions/edit_document "));
                let payload = json(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(
                    payload.get("version").and_then(Value::as_u64),
                    Some(version)
                );
                assert_eq!(
                    payload.get("icon"),
                    Some(&icon.map_or(Value::Null, Value::from))
                );
                assert!(payload.get("body").is_none());
                if version == 4 {
                    write_http(&mut stream, "422 Unprocessable Entity", &err("stale"));
                } else {
                    let response = json(&doc("Child", version + 1, "factory", "null", 0)).unwrap();
                    // Fixtures use the same document envelope as the workspace API.
                    let encoded = response.to_string();
                    let icon_json = icon.map_or(Value::Null, Value::from).to_string();
                    let body = encoded.replace(
                        "\"body\":\"hi\"",
                        &format!("\"body\":\"hi\",\"icon\":{icon_json}"),
                    );
                    write_http(&mut stream, "200 OK", &body);
                }
            }
        });
        let (sender, jobs) = mpsc::channel();
        let (client, session) = (no_proxy_client(), session("w", "u-1", port));
        let state = state_with(
            PathBuf::new(),
            Ok(session.clone()),
            sender,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|st, tx| {
            st.open_destination(
                crate::navigation::Destination::Knowledge,
                "knowledge-query",
                tx,
            );
            let panel = &mut st.navigation.knowledge;
            panel.selected = Some("child".into());
            let value = json(&doc("Child", 1, "factory", "null", 0)).unwrap();
            let document = DocumentView::parse(value.get("data").unwrap(), "child").unwrap();
            panel.sharing.opened(&document);
            panel.opened = Some(document);
        });
        for icon in ["🌱", "📚", "", "x"] {
            rt.update(|st, tx| st.share_document(Change::Icon(icon.into()), tx));
            let Command::Screen(_, job) = jobs
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
            else {
                panic!()
            };
            job(&client, &session, &|| true);
            rt.update(|st, tx| assert!(st.poll_sharing(tx)));
            rt.frame(1. / 60.);
            let document = rt.state.navigation.knowledge.opened.as_ref().unwrap();
            assert_eq!(document.body, "hi");
            if icon != "x" {
                assert_eq!(document.icon.as_deref(), (!icon.is_empty()).then_some(icon));
                assert_eq!(rt.state.navigation.knowledge.sharing.icon.text, icon);
            }
        }
        assert!(rt.state.navigation.knowledge.sharing.blocked);
        rt.update(|st, tx| st.share_document(Change::Icon("retry".into()), tx));
        assert!(jobs.try_recv().is_err());
        server.join().unwrap();
    }
    #[test]
    fn icon_payload_preserves_body() {
        for (input, expected) in [(" 🌱 ", Value::from("🌱")), ("", Value::Null)] {
            let payload = Save("child".into(), 3, Change::Icon(input.into())).payload();
            assert_eq!(payload.get("icon"), Some(&expected));
            assert!(payload.get("body").is_none());
            assert_eq!(payload.get("version").and_then(Value::as_u64), Some(3));
        }
    }
    #[test]
    fn wire_contracts_parents_and_order() {
        use Change::*;
        use SaveOutcome::*;
        let pay = |ch| {
            let p = Save("d".into(), 7, ch).payload();
            assert_eq!(string(&p, "id"), Some("d"));
            assert_eq!(p.get("version").and_then(Value::as_u64), Some(7));
            assert!(p.get("body").is_none() && p.get("format").is_none());
            p
        };
        let pt = pay(Title(" New ".into()));
        let pd = pay(Discipline(" ".into()));
        let pf = pay(Scope("factory", None));
        assert_eq!(string(&pt, "title"), Some("New"));
        assert_eq!(pd.get("discipline"), Some(&Value::Null));
        assert_eq!(pf.get("scopeId"), Some(&Value::Null));
        let t = pay(Scope("team", Some("t-2".into())));
        let u = pay(Scope("user", Some("u-1".into())));
        assert_eq!(string(&t, "scopeId"), Some("t-2"));
        assert_eq!(string(&u, "scopeKind"), Some("user"));
        let (m, o) = (pay(Move(Some("p".into()))), pay(Order(4)));
        assert!(m.get("parent").is_some() && m.get("position").is_none());
        assert!(o.get("position").and_then(Value::as_u64) == Some(4) && o.get("parent").is_none());
        let ed = "edit_document";
        let (port, srv) = serve(vec![
            (ed, true, doc("T", 2, "factory", "null", 0)),
            (ed, false, err("stale")),
            (ed, false, err("not_found")),
            (ed, false, err("no_person")),
            (ed, false, err("scope_too_wide")),
        ]);
        let (c, s) = (no_proxy_client(), session("w", "u-1", port));
        let go = |ch| Save("child".into(), 2, ch).run(&c, &s);
        let got = [go(Publish), go(Publish), go(Publish), go(Publish)];
        assert_eq!(got, [Ok(Unconfirmed), Ok(Conflict), Ok(Denied), Ok(Access)]);
        assert!(matches!(go(Scope("factory", None)), Ok(Refused(_))));
        srv.join().unwrap();
        let row = |id: &str, t: &str, par: Option<&str>, pos| Document {
            icon: None,
            id: id.into(),
            title: t.into(),
            parent: par.map(Into::into),
            position: pos,
            format: Format::Markdown,
            status: None,
        };
        let mut p = crate::knowledge::Panel::default();
        p.rows = vec![
            row("g", "G", Some("c"), 0),
            row("b", "B", None, 1),
            row("c", "C", Some("a"), 0),
            row("a", "A", None, 0),
        ];
        p.selected = Some("a".into());
        assert_eq!(p.move_targets(), vec![("b".into(), "B".into())]);
        p.selected = Some("c".into());
        let raw = r#"{"document":{"id":"c","title":"C","body":"x","format":"markdown","version":1,"updatedBy":"u","scopeKind":"team","scopeId":"t","slot":"ordinary","parentKind":"document","parentId":"a","position":2},"ancestors":[],"children":[{"id":"g","title":"G"}],"siblings":[{"id":"s1","title":"A","position":0},{"id":"s2","title":"Z","position":5}]}"#;
        let dv = DocumentView::parse(&json(raw).unwrap(), "c").unwrap();
        assert_eq!(sibling_positions(&dv), (Some(0), Some(6)));
        p.opened = Some(dv);
        assert_eq!(p.move_targets(), vec![("b".into(), "B".into())]);
        let zr = r#"{"document":{"id":"z","title":"A","body":"","format":"markdown","version":1,"updatedBy":"u","scopeKind":"factory","scopeId":null,"position":0},"siblings":[{"id":"s","title":"S","position":0}]}"#;
        assert_eq!(
            sibling_positions(&DocumentView::parse(&json(zr).unwrap(), "z").unwrap()),
            (None, Some(1))
        );
    }
    #[test]
    fn rune_sharing_keyboard_ime_team_private_order_conflict_and_access() {
        use Change::*;
        let (ed, od) = ("edit_document", "open_document");
        let search = r#"{"ok":true,"data":[{"id":"root","title":"Root","parentKind":null,"parentId":null,"position":0,"format":"markdown","status":"active"},{"id":"child","title":"Child","parentKind":"document","parentId":"root","position":0,"format":"markdown","status":"proposed"},{"id":"other","title":"Other","parentKind":null,"parentId":null,"position":1,"format":"markdown","status":"active"}]}"#;
        let users = r#"{"ok":true,"data":[{"id":"u-1","name":"Ada","kind":"human","status":"active","teams":[{"id":"t-1","name":"Alpha"},{"id":"t-2","name":"Beta"}]}]}"#;
        let (port, srv) = serve(vec![
            ("search_documents", true, search.into()),
            (od, true, doc("Child", 1, "team", r#""t-1""#, 0)),
            ("search_users", true, users.into()),
            (ed, true, doc("Child!", 2, "team", r#""t-1""#, 0)),
            ("search_users", true, users.into()),
            (ed, true, doc("Child!", 3, "team", r#""t-2""#, 0)),
            (ed, true, doc("Child!", 4, "user", r#""u-1""#, 0)),
            (ed, true, doc("Child!", 5, "user", r#""u-1""#, 1)),
            (ed, false, err("stale")),
            (od, true, doc("Child!", 6, "user", r#""u-1""#, 1)),
            ("search_users", true, users.into()),
            (ed, false, err("not_found")),
        ]);
        let (tx_cmd, jobs) = mpsc::channel();
        let (c, s) = (no_proxy_client(), session("w", "u-1", port));
        let st = state_with(PathBuf::new(), Ok(s.clone()), tx_cmd, Default::default());
        let mut rt = Runtime::new(st, crate::view, (720., 580.), Env::new(false, 2.));
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
            else {
                panic!()
            };
            job(&c, &s, &|| true);
            rt.update(|st, tx| assert!(st.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        let key = |rt: &mut Runtime<State>, key: Key| {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(1. / 60.);
        };
        let has =
            |rt: &Runtime<State>, k| rt.elements().iter().any(|e| e.key.as_deref() == Some(k));
        rt.update(|st, tx| st.go_new(crate::route::Page::Knowledge.into(), tx));
        step(&mut rt);
        rt.update(|st, tx| st.open_knowledge_document("child".into(), tx));
        step(&mut rt);
        assert!(has(&rt, "document-parent-other") && !has(&rt, "document-parent-root"));
        assert!(has(&rt, "document-move-root"));
        rt.update(|_, tx| tx.focus("document-title-edit", false));
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("!".into(), Some((0, 1)), Vec::new()));
        key(&mut rt, Key::Escape);
        assert!(rt.state.navigation.knowledge.opened.is_some());
        key(&mut rt, Key::Enter);
        assert!(jobs.try_recv().is_err());
        rt.ime(Ime::Commit("!".into()));
        key(&mut rt, Key::Enter);
        step(&mut rt);
        let rows = &rt.state.navigation.knowledge.rows;
        assert!(rows.iter().any(|r| r.id == "child" && r.title == "Child!"));
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-close-doc"));
        rt.update(|st, tx| st.load_sharing_teams(tx));
        step(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("document-team-t-2"));
        key(&mut rt, Key::Escape);
        assert!(rt.state.navigation.knowledge.opened.is_some());
        assert_eq!(focused_key(&rt).as_deref(), Some("document-team-pick"));
        for ch in [
            Scope("team", Some("t-2".into())),
            Scope("user", Some("u-1".into())),
            Order(1),
        ] {
            rt.update(|st, tx| st.share_document(ch, tx));
            step(&mut rt);
        }
        let d = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!((d.scope_kind.as_str(), d.position), ("user", 1));
        rt.update(|st, tx| st.share_document(Publish, tx));
        step(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("document-reload"));
        key(&mut rt, Key::Text(" ".into()));
        step(&mut rt);
        let d = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!(d.version, 6);
        rt.update(|st, tx| st.share_document(Publish, tx));
        step(&mut rt);
        let k = &rt.state.navigation.knowledge;
        assert!(k.opened.is_none() && !k.rows.iter().any(|r| r.id == "child"));
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-query"));
        srv.join().unwrap();
    }
}
