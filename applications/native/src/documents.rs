use super::*;
use crate::design::controls::{Css, accent, button, input};
use crate::local::{Connection, json};
use crate::reader::note;
use rune_http::Request as HttpRequest;
use std::time::Duration;

const CONFLICT: &str =
    "Version conflict. Your draft is here. Compare it with the latest revision before saving.";
const REFUSED: &str = "Save refused. Draft kept.";
const UNCERTAIN: &str = "Save outcome uncertain. Draft kept. Try again. It won’t be saved twice.";
const ALREADY: &str = "An earlier version of this draft was saved. Search to open it.";
const NOT_FOUND: &str = "Document unavailable. Draft kept.";
const ARCHIVED: &str = "Archived documents must be reopened before editing. Draft kept.";
const COMPARE_DENIED: &str = "Document unavailable. Your draft is here.";
const COMPARE_ACCESS: &str = "Workspace access denied. Your draft is here.";
const COMPARE_UNAVAILABLE: &str = "Couldn’t load the latest revision. Your draft is here.";
const COMPARE_ARCHIVED: &str =
    "Archived documents must be reopened before editing. Your draft is here.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompareReason {
    Conflict,
    Uncertain,
}

enum CompareOutcome {
    Opened(DocumentView),
    Denied(String),
    AccessDenied(String),
}

#[derive(Default)]
pub struct Editor {
    key: crate::transport::WriteKey,
    pub(super) active: bool,
    /// Something was typed since it was opened.
    pub(super) typed: bool,
    title: TextEdit,
    pub(super) body: TextEdit,
    target: Option<(String, u64)>,
    saving: Option<Pending<DocumentView>>,
    notice: Option<&'static str>,
    blocked: bool,
    comparing: Option<Pending<CompareOutcome>>,
    latest: Option<DocumentView>,
    compare: Option<CompareReason>,
}

impl Panel {
    pub(super) fn park_draft(&mut self) {
        let mut e = std::mem::take(&mut self.editor);
        if !e.active {
            return;
        }
        e.typed = false;
        e.latest = None;
        e.comparing = None;
        if e.saving.take().is_some() {
            e.notice = Some(UNCERTAIN);
            e.compare = Some(CompareReason::Uncertain);
            e.blocked = true;
        }
        if !e.blocked
            && self.opened.as_ref().is_some_and(|d| {
                e.target.as_ref().is_some_and(|(id, _)| id == &d.id)
                    && e.title.text == d.title
                    && e.body.text == d.body
            })
        {
            return;
        }
        if e.compare == Some(CompareReason::Conflict) {
            e.notice = Some(CONFLICT);
        }
        if let Some((id, _)) = &e.target {
            self.drafts.insert(id.clone(), e);
        }
    }
}

fn post_edit(client: &Client, link: &Connection, body: Value) -> navigation::Result<Value> {
    let request = HttpRequest::post(format!("{}/api/actions/edit_document", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let response = crate::transport::send(client, &request).map_err(|_| UNCERTAIN)?;
    let status = response.status();
    if matches!(status, 400 | 401 | 403) {
        return Err(REFUSED);
    }
    if !matches!(status, 200 | 422) {
        return Err(UNCERTAIN);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| UNCERTAIN)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(UNCERTAIN)?;
    match (status, data.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => data.get("data").cloned().ok_or(UNCERTAIN),
        (422, Some(false)) => {
            let problems = data
                .get("problems")
                .and_then(Value::as_array)
                .filter(|p| !p.is_empty() && p.iter().all(|item| string(item, "code").is_some()))
                .ok_or(UNCERTAIN)?;
            if problems
                .iter()
                .any(|p| string(p, "code") == Some("write_key_reused"))
            {
                Err(ALREADY)
            } else if problems.iter().any(|p| string(p, "code") == Some("stale")) {
                Err(CONFLICT)
            } else if problems
                .iter()
                .any(|p| string(p, "code") == Some("status_from_archived"))
            {
                Err(ARCHIVED)
            } else if problems
                .iter()
                .any(|p| string(p, "code") == Some("not_found"))
            {
                Err(NOT_FOUND)
            } else {
                Err(REFUSED)
            }
        }
        _ => Err(UNCERTAIN),
    }
}

pub struct Save {
    key: crate::transport::WriteKey,
    target: (String, u64),
    title: String,
    body: String,
}
impl Save {
    fn ack(&self, data: &Value) -> navigation::Result<DocumentView> {
        let (id, old) = &self.target;
        let doc = DocumentView::parse(data, id)?;
        if doc.format != Format::Markdown || doc.version != old + 1 {
            return Err(UNEXPECTED);
        }
        Ok(doc)
    }

    fn payload(&self) -> navigation::Result<Value> {
        if self.title.trim().is_empty() {
            return Err("Enter a title.");
        }
        let (id, version) = &self.target;
        if id.trim().is_empty() || *version == 0 {
            return Err(REFUSED);
        }
        Ok(object([
            ("title", self.title.trim().into()),
            ("body", self.body.as_str().into()),
            ("id", id.as_str().into()),
            ("version", (*version).into()),
        ]))
    }
}
impl Request for Save {
    type Output = DocumentView;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<DocumentView> {
        let body = self.payload()?;
        let data = self.key.write(|| post_edit(client, &session.link, body))?;
        self.ack(&data).map_err(|_| UNCERTAIN)
    }
}

fn preserve_names(doc: &mut DocumentView, prev: Option<&DocumentView>) {
    let Some(prev) = prev else { return };
    if doc.author_name.is_none() && prev.updated_by == doc.updated_by {
        doc.author_name = prev.author_name.clone();
    }
    if doc.scope_name.is_none()
        && prev.scope_kind == doc.scope_kind
        && prev.scope_id == doc.scope_id
    {
        doc.scope_name = prev.scope_name.clone();
    }
}

struct Compare(String);
impl Request for Compare {
    type Output = CompareOutcome;
    fn run(self, client: &Client, session: &Session) -> navigation::Result<CompareOutcome> {
        let request = HttpRequest::post(format!(
            "{}/api/actions/open_document",
            session.link.endpoint
        ))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(
            object([("id", self.0.as_str().into())])
                .to_string()
                .into_bytes(),
        );
        let response = crate::transport::send(client, &request).map_err(|_| UNAVAILABLE)?;
        let status = response.status();
        if matches!(status, 401 | 403) {
            return Ok(CompareOutcome::AccessDenied(self.0));
        }
        if !matches!(status, 200 | 422) {
            return Err(UNAVAILABLE);
        }
        let bytes = response
            .read_to_end_limited(8 * 1024 * 1024)
            .map_err(|_| UNAVAILABLE)?;
        let data = std::str::from_utf8(&bytes)
            .ok()
            .and_then(json)
            .ok_or(UNEXPECTED)?;
        match (status, data.get("ok").and_then(Value::as_bool)) {
            (200, Some(true)) => {
                let body = data.get("data").ok_or(UNEXPECTED)?;
                DocumentView::parse(body, &self.0).map(CompareOutcome::Opened)
            }
            (422, Some(false)) => {
                let problems = data
                    .get("problems")
                    .and_then(Value::as_array)
                    .filter(|p| !p.is_empty())
                    .ok_or(UNEXPECTED)?;
                if problems
                    .iter()
                    .any(|p| string(p, "code") == Some("no_person"))
                {
                    Ok(CompareOutcome::AccessDenied(self.0))
                } else if problems
                    .iter()
                    .any(|p| string(p, "code") == Some("not_found"))
                {
                    Ok(CompareOutcome::Denied(self.0))
                } else {
                    Err(UNEXPECTED)
                }
            }
            _ => Err(UNEXPECTED),
        }
    }
}

impl Editor {
    fn comparable(&self) -> bool {
        self.active
            && self.blocked
            && self.target.is_some()
            && self.saving.is_none()
            && self.comparing.is_none()
            && self.compare.is_some()
    }

    pub(super) fn deny(&mut self, id: &str) {
        if self.target.as_ref().is_some_and(|(doc_id, _)| doc_id == id) {
            self.comparing = None;
            self.saving = None;
            self.latest = None;
            self.blocked = true;
            self.compare = None;
            self.notice = Some(COMPARE_DENIED);
        }
    }
}
impl State {
    fn compare_document(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        let e = &mut p.editor;
        if !e.comparable() {
            return;
        }
        let Some((id, _)) = &e.target else { return };
        if p.selected.as_deref() != Some(id.as_str()) {
            return;
        }
        e.latest = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            e.comparing = navigation::dispatch(commands, session, Compare(id.clone()));
        }
        if e.comparing.is_none() {
            e.notice = Some(COMPARE_UNAVAILABLE);
        }
    }
    fn apply_revision(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        let e = &mut p.editor;
        if !e.comparable() {
            return;
        }
        let Some((target_id, _)) = e.target.clone() else {
            return;
        };
        if p.selected.as_deref() != Some(target_id.as_str()) {
            return;
        }
        let Some(mut doc) = e.latest.take() else {
            return;
        };
        if doc.id != target_id {
            return;
        }
        e.target = Some((doc.id.clone(), doc.version));
        e.key = Default::default();
        e.blocked = false;
        e.compare = None;
        e.notice =
            Some("Review your draft before saving. It will replace the latest title and body.");
        preserve_names(&mut doc, p.opened.as_ref());
        p.sync_saved_document(&doc);
        p.sharing.opened(&doc);
        p.opened = Some(doc);
        tx.focus("document-edit-body", false);
    }

    pub fn edit_knowledge(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        if p.editor.active {
            return;
        }
        let Some(doc) = &p.opened else {
            return;
        };
        if doc.format != Format::Markdown {
            return;
        }
        if let Some(mut draft) = p.drafts.remove(&doc.id) {
            if draft.target.as_ref().is_some_and(|(_, v)| *v < doc.version) {
                draft.compare = Some(CompareReason::Conflict);
                draft.blocked = true;
                draft.notice = Some(CONFLICT);
            }
            p.editor = draft;
            tx.focus("document-edit-body", false);
            return;
        }
        let mut editor = Editor {
            active: true,
            target: Some((doc.id.clone(), doc.version)),
            ..Default::default()
        };
        editor.title.text = doc.title.clone();
        editor.body.text = doc.body.clone();
        p.editor = editor;
        tx.focus("document-edit-title", false);
    }
    pub fn save_knowledge(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        let e = &mut p.editor;
        if !e.active
            || e.blocked
            || e.saving.is_some()
            || e.title.preedit().is_some()
            || e.body.preedit().is_some()
        {
            return;
        }
        let Some(target) = e.target.clone() else {
            return;
        };
        let request = Save {
            key: e.key.clone(),
            target,
            title: e.title.text.clone(),
            body: e.body.text.clone(),
        };
        if let Err(message) = request.payload() {
            e.notice = Some(message);
            return;
        }
        e.notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            e.saving = navigation::dispatch(commands, session, request);
        }
        if e.saving.is_none() {
            e.notice = Some("Save unavailable. Draft kept.");
        }
    }
}

pub fn poll(state: &mut State, tx: &mut Tx) -> bool {
    let p = &mut state.navigation.knowledge;
    let mut changed = false;
    if let Some(result) = Pending::poll(&mut p.editor.comparing, UNAVAILABLE) {
        changed = true;
        if p.editor.active
            && p.editor.blocked
            && let Some((target_id, target_version)) = p.editor.target.clone()
        {
            match result {
                Ok(CompareOutcome::Opened(mut doc))
                    if doc.id == target_id && p.selected.as_deref() == Some(target_id.as_str()) =>
                {
                    let version_ok = match p.editor.compare {
                        Some(CompareReason::Conflict) => doc.version > target_version,
                        Some(CompareReason::Uncertain) => doc.version >= target_version,
                        None => false,
                    };
                    if doc.status.as_deref() == Some("archived") {
                        preserve_names(&mut doc, p.opened.as_ref());
                        p.sync_saved_document(&doc);
                        p.sharing.opened(&doc);
                        p.opened = Some(doc);
                        p.editor.compare = None;
                        p.editor.notice = Some(COMPARE_ARCHIVED);
                        tx.focus("document-discard", false);
                    } else if doc.format == Format::Markdown && version_ok {
                        p.editor.latest = Some(doc);
                        p.editor.notice = Some(
                            "Compare the latest revision below with your draft. You can edit your draft here.",
                        );
                        tx.focus("document-apply-revision", false);
                    } else {
                        p.editor.notice = Some("Can’t compare this revision. Your draft is here.");
                    }
                }
                Ok(CompareOutcome::Denied(id)) if id == target_id => {
                    if p.selected.as_deref() == Some(id.as_str()) {
                        p.drop_denied_document(&id, tx);
                    } else {
                        p.rows.retain(|row| row.id != id);
                        p.editor.deny(&id);
                    }
                }
                Ok(CompareOutcome::AccessDenied(id)) if id == target_id => {
                    if p.selected.as_deref() == Some(id.as_str()) {
                        p.drop_denied_document(&id, tx);
                    } else {
                        p.rows.retain(|row| row.id != id);
                        p.editor.deny(&id);
                    }
                    p.editor.notice = Some(COMPARE_ACCESS);
                }
                Err(UNAVAILABLE) => {
                    p.editor.notice = Some(COMPARE_UNAVAILABLE);
                }
                _ => {
                    p.editor.notice = Some("Can’t compare this revision. Your draft is here.");
                }
            }
        }
    }
    if let Some(result) = Pending::poll(&mut p.editor.saving, UNCERTAIN) {
        match result {
            Ok(mut doc) => {
                preserve_names(&mut doc, p.opened.as_ref());
                p.sync_saved_document(&doc);
                if p.selected.as_deref() == Some(doc.id.as_str()) {
                    p.sharing.opened(&doc);
                    p.opened = Some(doc);
                }
                p.editor = Editor {
                    notice: Some("Saved."),
                    ..Default::default()
                };
            }
            Err(message) => {
                p.editor.notice = Some(message);
                p.editor.blocked = message != navigation::UNSENT;
                p.editor.latest = None;
                p.editor.compare = match message {
                    CONFLICT => Some(CompareReason::Conflict),
                    UNCERTAIN => Some(CompareReason::Uncertain),
                    _ => None,
                };
                if message == NOT_FOUND
                    && let Some((id, _)) = p.editor.target.clone()
                {
                    if p.selected.as_deref() == Some(id.as_str()) {
                        p.drop_denied_document(&id, tx);
                    } else {
                        p.rows.retain(|row| row.id != id);
                        p.editor.deny(&id);
                    }
                    p.editor.notice = Some(NOT_FOUND);
                } else if p.editor.comparable() {
                    tx.focus("document-compare", false);
                }
            }
        }
        changed = true;
    }
    changed
}

pub fn view(panel: &Panel) -> El {
    let e = &panel.editor;
    let mut page = col().key("document-editor").gap(8.).w_full();
    if let Some(message) = e.notice {
        page = page.child(note(message));
    }
    if !e.active {
        return page;
    }
    if e.saving.is_some() {
        return page.child(note("Saving… Draft kept until confirmed."));
    }
    page = page
        .child(
            input(&e.title, "document-edit-title", "Title")
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.editor.title)
                .on_input_change(|s: &mut State, _| s.navigation.knowledge.editor.typed = true),
        )
        .child(
            rune::text_input(&e.body, TextStyle::new(15., 400.))
                .highlight()
                .key("document-edit-body")
                .color(rune::Color::srgb(crate::reader::INK))
                .label("Markdown body")
                .w_full()
                .h(160.)
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.editor.body)
                .on_input_change(|s: &mut State, _| s.navigation.knowledge.editor.typed = true),
        );
    if e.comparing.is_some() {
        page = page.child(note("Loading latest revision…"));
    }
    if e.comparable() {
        if let Some(doc) = &e.latest {
            let latest_body = if doc.body.is_empty() {
                "Empty document".to_owned()
            } else {
                doc.body.clone()
            };
            page = page
                .child(
                    note(format!("Latest revision {} · {}", doc.version, doc.title))
                        .key("document-latest-title")
                        .select_text()
                        .wrap(),
                )
                .child(
                    note(latest_body)
                        .key("document-latest-body")
                        .select_text()
                        .wrap(),
                )
                .child(
                    button(
                        "document-apply-revision",
                        "Continue editing my draft against this revision",
                    )
                    .on_press(State::apply_revision),
                );
        }
        page = page.child(
            button("document-compare", "Compare with latest revision")
                .on_press(State::compare_document),
        );
    }
    if e.blocked && e.notice == Some(UNCERTAIN) && e.latest.is_none() {
        page = page.child(button("document-retry", "Try again").on_press(
            |s: &mut State, tx: &mut Tx| {
                let e = &mut s.navigation.knowledge.editor;
                if e.saving.is_none() && e.comparing.is_none() && e.notice == Some(UNCERTAIN) {
                    e.blocked = false;
                    s.save_knowledge(tx);
                }
            },
        ));
    }
    if !e.blocked {
        page = page.child(accent("document-save", "Save Markdown").on_press(State::save_knowledge));
    }
    page.child(
        button("document-discard", "Discard draft / close").on_press(
            |s: &mut State, tx: &mut Tx| {
                if !s.navigation.same_session(&s.status) {
                    s.suspend_screens();
                    tx.clear_text_selection();
                    return;
                }
                let p = &mut s.navigation.knowledge;
                p.editor = Editor::default();
                let focus = if p.selected.is_some() || p.opened.is_some() {
                    "knowledge-close-doc"
                } else {
                    "knowledge-back"
                };
                tx.focus(focus, false);
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_payload_and_ack_require_the_opened_version() {
        let save = Save {
            key: Default::default(),
            target: ("d".into(), 4),
            title: "Title".into(),
            body: "# Draft".into(),
        };
        let payload = save.payload().unwrap();
        assert_eq!(payload.get("version").and_then(Value::as_u64), Some(4));
        assert_eq!(string(&payload, "body"), Some("# Draft"));
        let doc_view = |id: &str, format: &str, version: u64| {
            object([(
                "document",
                object([
                    ("id", id.into()),
                    ("title", "Title".into()),
                    ("body", "# Draft".into()),
                    ("format", format.into()),
                    ("version", version.into()),
                    ("updatedBy", "u".into()),
                    ("scopeKind", "team".into()),
                ]),
            )])
        };
        for (id, version, ok) in [("other", 5u64, false), ("d", 4, false), ("d", 5, true)] {
            assert_eq!(save.ack(&doc_view(id, "markdown", version)).is_ok(), ok);
        }
        assert!(
            save.ack(&object([("id", "d".into()), ("version", 5u64.into())]))
                .is_err()
        );
        // Edit must never send format so an HTML doc cannot be overwritten as markdown.
        assert!(payload.get("format").is_none());
        // Ack must reject HTML document responses.
        assert!(save.ack(&doc_view("d", "html", 5)).is_err());
    }
}

#[cfg(test)]
mod behavior {
    use super::super::tests::{
        no_proxy_client, read_http_request, session, state_with, write_http,
    };
    use super::*;
    use crate::app::Command;
    use rune::{Env, KeyEvent, Runtime};
    use std::{net::TcpListener, sync::mpsc, thread};

    fn doc_view(id: &str, title: &str, body: &str, format: &str, version: u64) -> String {
        format!(
            r#"{{"ok":true,"data":{{"document":{{"id":"{id}","scopeKind":"team","scopeId":"team-1","title":"{title}","body":"{body}","format":"{format}","status":"proposed","version":{version},"slot":"ordinary","parentKind":null,"parentId":null,"position":0,"updatedBy":"u","discipline":null,"as":"document"}},"ancestors":[],"children":[],"siblings":[],"scopeName":"Studio","followers":0}}}}"#
        )
    }

    fn run_job(jobs: &mpsc::Receiver<Command>, session: &Session) {
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&no_proxy_client(), session, &|| true);
    }

    #[test]
    fn rune_conflict_keeps_markdown_and_blocks_second_write() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_document "));
            assert!(req.contains("\"version\":4") && req.contains("# My draft"));
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "500 Internal Server Error", "boom");
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 800.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.update(|s, _| {
            let e = &mut s.navigation.knowledge.editor;
            e.active = true;
            e.target = Some(("doc".into(), 4));
            e.title.text = "Title".into();
            e.body.text = "# My draft".into();
        });
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("document-edit-body"))
        );
        // Pressing Escape while editing keeps the screen open and retains the draft.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Knowledge);
        assert!(rt.state.navigation.knowledge.editor.active);
        assert_eq!(rt.state.navigation.knowledge.editor.body.text, "# My draft");

        rt.update(State::save_knowledge);
        run_job(&jobs, &session);
        rt.update(|s, tx| assert!(poll(s, tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.knowledge.editor.body.text, "# My draft");
        assert!(rt.state.navigation.knowledge.editor.blocked);
        let conflict = rt.state.navigation.knowledge.editor.notice.unwrap();
        assert!(conflict.to_lowercase().contains("conflict"), "{conflict}");
        rt.update(State::save_knowledge);
        assert!(jobs.try_recv().is_err());

        let uncertain = Save {
            key: Default::default(),
            target: ("doc".into(), 4),
            title: "Title".into(),
            body: "# My draft".into(),
        }
        .run(&no_proxy_client(), &session)
        .unwrap_err();
        assert!(
            uncertain.to_lowercase().contains("uncertain"),
            "{uncertain}"
        );
        assert_ne!(conflict, uncertain);
        server.join().unwrap();
    }

    #[test]
    fn compare_draft_requires_explicit_revision_and_another_save() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            // Initial stale save against v4 -> 422 stale.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(
                req.starts_with("POST /api/actions/edit_document ")
                    && req.contains("\"version\":4")
                    && req.contains("Draft")
            );
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
            );

            // First compare returns a transient 500 -> user can retry compare.
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/open_document "));
            write_http(&mut stream, "500 Internal Server Error", "boom");

            // Stale read returning the same v4 after a conflict is rejected.
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/open_document "));
            write_http(
                &mut stream,
                "200 OK",
                &doc_view("doc", "Old title", "Old body", "markdown", 4),
            );

            // Round 1 (v6 -> second conflict) and Round 2 (v7 -> succeeds at v8).
            for (v, srv_title, srv_body) in [
                (6u64, "Server v6", "Their draft v6"),
                (7, "Server v7", "Their draft v7"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                assert!(
                    read_http_request(&mut stream).starts_with("POST /api/actions/open_document ")
                );
                write_http(
                    &mut stream,
                    "200 OK",
                    &doc_view("doc", srv_title, srv_body, "markdown", v),
                );
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.starts_with("POST /api/actions/edit_document ")
                        && req.contains(&format!("\"version\":{v}"))
                        && req.contains("Combined")
                );
                if v == 6 {
                    write_http(
                        &mut stream,
                        "422 Unprocessable Entity",
                        r#"{"ok":false,"problems":[{"code":"stale"}]}"#,
                    );
                } else {
                    write_http(
                        &mut stream,
                        "200 OK",
                        &doc_view("doc", "Mine", "Combined", "markdown", 8),
                    );
                }
            }
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 800.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            let mut opened = DocumentView::parse(
                json(&doc_view("doc", "Old title", "Old body", "markdown", 4))
                    .unwrap()
                    .get("data")
                    .unwrap(),
                "doc",
            )
            .unwrap();
            opened.author_name = Some("Ada".into());
            p.rows.push(Document {
                id: "doc".into(),
                title: "Old title".into(),
                parent: None,
                position: 0,
            });
            p.selected = Some("doc".into());
            p.opened = Some(opened);
            let e = &mut p.editor;
            e.target = Some(("doc".into(), 4));
            e.active = true;
            e.title.text = "Mine".into();
            e.body.text = "Draft".into();
        });

        // Initial stale save blocks blind retry and offers Compare.
        rt.update(State::save_knowledge);
        run_job(&jobs, &session);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.knowledge.editor.blocked);
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("document-save"))
        );
        rt.update(State::save_knowledge);
        assert!(jobs.try_recv().is_err());

        // Transient compare failure keeps compare retryable and draft intact.
        rt.update(State::compare_document);
        run_job(&jobs, &session);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert!(rt.state.navigation.knowledge.editor.latest.is_none());
        assert!(rt.state.navigation.knowledge.editor.comparable());

        // Stale v4 response after a v4 conflict is rejected.
        rt.update(State::compare_document);
        run_job(&jobs, &session);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert!(rt.state.navigation.knowledge.editor.latest.is_none());
        assert!(rt.state.navigation.knowledge.editor.blocked);

        for (v, srv_title, srv_body) in [
            (6u64, "Server v6", "Their draft v6"),
            (7, "Server v7", "Their draft v7"),
        ] {
            rt.frame(1. / 60.);
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| !e.exiting && e.key.as_deref() == Some("document-compare"))
            );
            rt.update(State::compare_document);
            run_job(&jobs, &session);
            rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
            rt.frame(1. / 60.);
            let latest_title = rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("document-latest-title"))
                .and_then(|e| e.text)
                .unwrap();
            let latest_body = rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("document-latest-body"))
                .and_then(|e| e.text)
                .unwrap();
            assert!(latest_title.contains(srv_title), "{latest_title}");
            assert_eq!(latest_body, srv_body);
            let e = &rt.state.navigation.knowledge.editor;
            assert_eq!(e.title.text, "Mine");
            assert_eq!(e.body.text, if v == 6 { "Draft" } else { "Combined" });
            assert_eq!(e.latest.as_ref().unwrap().body, srv_body);
            // Save stays blocked until explicit rebase.
            rt.update(State::save_knowledge);
            assert!(jobs.try_recv().is_err());
            // Explicit rebase updates target version, opened doc, and tree row without sending a save.
            rt.update(State::apply_revision);
            assert!(jobs.try_recv().is_err());
            let p = &rt.state.navigation.knowledge;
            assert_eq!(p.opened.as_ref().unwrap().version, v);
            assert_eq!(
                p.opened.as_ref().unwrap().author_name.as_deref(),
                Some("Ada")
            );
            assert_eq!(p.rows[0].title, srv_title);
            // User edits draft and manually saves against the rebased version.
            rt.update(|s, _| s.navigation.knowledge.editor.body.text = "Combined".into());
            rt.update(State::save_knowledge);
            run_job(&jobs, &session);
            rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        }
        let opened = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!(
            (opened.version, opened.title.as_str(), opened.body.as_str()),
            (8, "Mine", "Combined")
        );
        assert_eq!(opened.author_name.as_deref(), Some("Ada"));
        assert_eq!(rt.state.navigation.knowledge.rows[0].title, "Mine");
        server.join().unwrap();
    }

    #[test]
    fn comparison_drops_inaccessible_revision_and_ignores_other_accounts() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let current = session("w", "u", port);
        let server = thread::spawn(move || {
            // 1. Compare returns 422 not_found (document access loss).
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/open_document "));
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"not_found","message":"Gone"}]}"#,
            );
            // 2. Compare returns 403 (workspace access loss).
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/open_document "));
            write_http(&mut stream, "403 Forbidden", "");
            // 3. Save returns 422 not_found (document deleted/access revoked before save).
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/edit_document "));
            write_http(
                &mut stream,
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"not_found","message":"Gone"}]}"#,
            );
            // 4. Compare returns archived revision -> blocked, draft kept.
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/open_document "));
            write_http(
                &mut stream,
                "200 OK",
                &doc_view("doc", "Archived", "Body", "markdown", 6)
                    .replace(r#""status":"proposed""#, r#""status":"archived""#),
            );
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(current.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 800.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        let seed_conflict = |rt: &mut Runtime<State>, id: &str| {
            rt.update(|s, _| {
                let p = &mut s.navigation.knowledge;
                p.rows.push(Document {
                    id: id.into(),
                    title: "Doc".into(),
                    parent: None,
                    position: 0,
                });
                p.selected = Some(id.into());
                let e = &mut p.editor;
                e.target = Some((id.into(), 4));
                e.active = true;
                e.blocked = true;
                e.compare = Some(CompareReason::Conflict);
                e.latest = None;
                e.title.text = "Mine".into();
                e.body.text = "Draft".into();
            });
        };

        // 1. 422 not_found on Compare drops doc/rows, disables compare/apply/save, keeps draft.
        seed_conflict(&mut rt, "doc");
        rt.update(State::compare_document);
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        let p = &rt.state.navigation.knowledge;
        assert!(p.selected.is_none() && p.rows.is_empty() && p.editor.latest.is_none());
        assert!(p.editor.blocked && !p.editor.comparable());
        assert_eq!(p.editor.body.text, "Draft");
        rt.update(State::apply_revision);
        rt.update(State::save_knowledge);
        rt.update(State::compare_document);
        assert!(jobs.try_recv().is_err());

        // 2. 403 on Compare drops doc/rows, disables compare/apply/save, keeps draft.
        seed_conflict(&mut rt, "doc");
        rt.update(State::compare_document);
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        let p = &rt.state.navigation.knowledge;
        assert!(p.selected.is_none() && p.rows.is_empty() && p.editor.latest.is_none());
        assert!(p.editor.blocked && !p.editor.comparable());
        assert_eq!(p.editor.body.text, "Draft");
        assert_eq!(p.editor.notice, Some(COMPARE_ACCESS));

        // 3. 422 not_found on Save drops doc/rows, blocks further writes, keeps draft.
        seed_conflict(&mut rt, "doc");
        rt.update(|s, _| {
            s.navigation.knowledge.editor.blocked = false;
            s.navigation.knowledge.editor.compare = None;
        });
        rt.update(State::save_knowledge);
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        let p = &rt.state.navigation.knowledge;
        assert!(p.selected.is_none() && p.rows.is_empty() && p.editor.blocked);
        assert!(!p.editor.comparable());
        assert_eq!(p.editor.body.text, "Draft");

        // 4. Archived latest revision blocks rebase/save and keeps draft.
        seed_conflict(&mut rt, "doc");
        rt.update(State::compare_document);
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        let p = &rt.state.navigation.knowledge;
        assert!(p.editor.latest.is_none() && p.editor.blocked && !p.editor.comparable());
        assert_eq!(
            p.opened.as_ref().unwrap().status.as_deref(),
            Some("archived")
        );
        assert_eq!(p.editor.body.text, "Draft");
        server.join().unwrap();

        // 5. Account switch while Compare is in-flight drops draft and cancels the late job.
        seed_conflict(&mut rt, "doc");
        rt.update(State::compare_document);
        let Command::Screen(_, stale_account_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|s, tx| {
            s.status = Ok(session("w", "other", port));
            assert!(s.poll_knowledge(tx));
        });
        assert!(!rt.state.navigation.knowledge.editor.active);
        assert!(rt.state.navigation.knowledge.editor.body.text.is_empty());
        // Late job from previous account must not hit the network or touch state.
        stale_account_job(&no_proxy_client(), &current, &|| {
            panic!("cancelled account job must not run")
        });
        rt.update(|s, tx| assert!(!s.poll_knowledge(tx)));

        // 6. Direct action after workspace switch suspends immediately without dispatching.
        rt.update(|s, tx| {
            s.status = Ok(current.clone());
            s.go_new(crate::route::Page::Knowledge.into(), tx);
        });
        let _ = jobs.recv().unwrap();
        seed_conflict(&mut rt, "doc");
        rt.update(|s, tx| {
            s.status = Ok(session("other-ws", "u", port));
            s.compare_document(tx);
        });
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(!rt.state.navigation.knowledge.editor.active);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn document_switches_and_discard_cancel_late_compare_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let current = session("w", "u", port);
        let server = thread::spawn(move || {
            // Only the active Compare for doc-b and an Uncertain Compare for doc-c should reach the server.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_document ") && req.contains("doc-b"));
            write_http(
                &mut stream,
                "200 OK",
                &doc_view("doc-b", "Doc B", "Body B", "markdown", 2),
            );
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_http_request(&mut stream).starts_with("POST /api/actions/search_users "));
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/open_document ") && req.contains("doc-c"));
            write_http(
                &mut stream,
                "200 OK",
                &doc_view("doc-c", "Doc C", "Server C", "markdown", 4),
            );
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(current.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 800.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();

        // Start comparing doc-a, then switch to doc-b before doc-a's Compare finishes.
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            p.selected = Some("doc-a".into());
            let e = &mut p.editor;
            e.target = Some(("doc-a".into(), 4));
            e.active = true;
            e.blocked = true;
            e.compare = Some(CompareReason::Conflict);
            e.title.text = "Draft A".into();
            e.body.text = "Body A".into();
        });
        rt.update(State::compare_document);
        let Command::Screen(_, stale_compare_a) = jobs.try_recv().unwrap() else {
            panic!()
        };

        // Switching to doc-b resets doc-a's editor and cancels its in-flight Compare.
        rt.update(|s, tx| s.open_knowledge_document("doc-b".into(), tx));
        assert!(!rt.state.navigation.knowledge.editor.active);
        assert!(rt.state.navigation.knowledge.editor.latest.is_none());
        stale_compare_a(&no_proxy_client(), &current, &|| {
            panic!("cancelled doc-a compare must not hit server")
        });
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert_eq!(
            rt.state.navigation.knowledge.opened.as_ref().unwrap().id,
            "doc-b"
        );
        assert!(!rt.state.navigation.knowledge.editor.active);

        // Closing the document while a comparison is loaded clears editor & comparison.
        rt.update(|s, _| {
            let e = &mut s.navigation.knowledge.editor;
            e.target = Some(("doc-b".into(), 2));
            e.active = true;
            e.blocked = true;
            e.compare = Some(CompareReason::Conflict);
            e.latest = Some(
                DocumentView::parse(
                    json(&doc_view("doc-b", "Latest B", "New B", "markdown", 3))
                        .unwrap()
                        .get("data")
                        .unwrap(),
                    "doc-b",
                )
                .unwrap(),
            );
        });
        rt.update(|s, tx| s.close_knowledge_document(tx));
        assert!(!rt.state.navigation.knowledge.editor.active);
        assert!(rt.state.navigation.knowledge.editor.latest.is_none());

        rt.update(|s, tx| {
            let p = &mut s.navigation.knowledge;
            p.selected = Some("doc-a".into());
            p.opened = Some(
                DocumentView::parse(
                    json(&doc_view("doc-a", "Updated", "Newer", "markdown", 6))
                        .unwrap()
                        .get("data")
                        .unwrap(),
                    "doc-a",
                )
                .unwrap(),
            );
            s.edit_knowledge(tx);
        });
        let e = &rt.state.navigation.knowledge.editor;
        assert_eq!(e.body.text, "Body A");
        assert_eq!(e.title.text, "Draft A");
        assert!(e.blocked && e.comparing.is_none() && e.latest.is_none());
        rt.update(|s, tx| s.close_knowledge_document(tx));

        // After an uncertain save at v4, comparing may accept the same server v4.
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            p.selected = Some("doc-c".into());
            let e = &mut p.editor;
            e.target = Some(("doc-c".into(), 4));
            e.active = true;
            e.blocked = true;
            e.compare = Some(CompareReason::Uncertain);
            e.title.text = "Draft C".into();
            e.body.text = "Body C".into();
        });
        rt.update(State::compare_document);
        run_job(&jobs, &current);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert_eq!(
            rt.state
                .navigation
                .knowledge
                .editor
                .latest
                .as_ref()
                .unwrap()
                .version,
            4
        );
        // Discarding a draft while Compare is in-flight cancels the late Compare job.
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            p.selected = Some("doc-c".into());
            let e = &mut p.editor;
            e.target = Some(("doc-c".into(), 4));
            e.active = true;
            e.blocked = true;
            e.compare = Some(CompareReason::Conflict);
            e.title.text = "Draft C".into();
            e.body.text = "Body C".into();
        });
        rt.update(State::compare_document);
        let Command::Screen(_, discarded_compare) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("document-discard", false));
        rt.frame(1. / 60.);
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(1. / 60.);
        assert!(!rt.state.navigation.knowledge.editor.active);
        discarded_compare(&no_proxy_client(), &current, &|| {
            panic!("discarded compare job must not run")
        });
        rt.update(|s, tx| assert!(!s.poll_knowledge(tx)));
        server.join().unwrap();
    }

    #[test]
    fn real_edit_contract_updates_opened_version_and_protects_html() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(req.starts_with("POST /api/actions/edit_document "), "{req}");
            assert!(req.to_lowercase().contains("x-api-key: secret"));
            assert!(req.contains(r#""id":"new-1""#) && req.contains(r#""version":1"#));
            assert!(!req.contains(r#""format""#), "{req}");
            write_http(
                &mut stream,
                "200 OK",
                &doc_view("new-1", "Runbook", "Step 2", "markdown", 2),
            );
        });
        let (mut rt, jobs) = knowledge(&session);
        // An HTML document has no Edit Markdown and refuses the editor.
        select(
            &mut rt,
            parsed(&doc_view("h1", "App", "<h1>Hi</h1>", "html", 3), "h1"),
        );
        assert!(!shown(&rt, "document-edit"));
        rt.update(|s, tx| s.edit_knowledge(tx));
        assert!(!rt.state.navigation.knowledge.editor.active);

        // Edit advances opened version to 2 without sending format.
        select(
            &mut rt,
            parsed(
                &doc_view("new-1", "Runbook", "Step 1", "markdown", 1),
                "new-1",
            ),
        );
        click(&mut rt, "document-edit");
        rt.update(|s, _| s.navigation.knowledge.editor.body.text = "Step 2".into());
        click(&mut rt, "document-save");
        finish(&mut rt, &jobs, &session);
        let opened = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!((opened.version, opened.body.as_str()), (2, "Step 2"));
        server.join().unwrap();
    }

    fn parsed(raw: &str, id: &str) -> DocumentView {
        DocumentView::parse(json(raw).unwrap().get("data").unwrap(), id).unwrap()
    }

    fn select(rt: &mut Runtime<State>, doc: DocumentView) {
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            p.park_draft();
            p.selected = Some(doc.id.clone());
            p.opened = Some(doc);
        });
        rt.frame(1.);
    }

    fn shown(rt: &Runtime<State>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        rt.frame(1.);
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is not on screen"))
            .rect;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        rt.frame(1.);
    }

    fn type_in(rt: &mut Runtime<State>, key: &str, words: &str) {
        click(rt, key);
        let event = KeyEvent {
            key: Key::Text(words.into()),
            mods: Mods::default(),
        };
        rt.key(event.clone());
        rt.key_up(event);
        rt.frame(1.);
    }

    fn knowledge(session: &Session) -> (Runtime<State>, mpsc::Receiver<Command>) {
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            Default::default(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (900., 1800.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.state.navigation.knowledge.pending = None;
        (rt, jobs)
    }

    fn finish(rt: &mut Runtime<State>, jobs: &mpsc::Receiver<Command>, session: &Session) {
        run_job(jobs, session);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        rt.frame(1.);
    }

    #[test]
    fn drafts_stay_separate_and_a_workspace_switch_never_sends_one() {
        let session = session("w", "u", 1);
        let (mut rt, jobs) = knowledge(&session);
        let doc = |id: &str| parsed(&doc_view(id, "Plan", "Body", "markdown", 1), id);
        for id in ["a", "b"] {
            select(&mut rt, doc(id));
            click(&mut rt, "document-edit");
            type_in(&mut rt, "document-edit-title", &format!("of {id}"));
        }
        for id in ["a", "b"] {
            select(&mut rt, doc(id));
            click(&mut rt, "document-edit");
            let e = &rt.state.navigation.knowledge.editor;
            assert!(
                e.title.text.contains(&format!("of {id}")),
                "{}",
                e.title.text
            );
            assert_eq!(e.target.as_ref().unwrap().0, id);
        }

        // A workspace switch leaves the screen without sending the draft.
        rt.update(|s, tx| {
            s.status = Ok(super::super::tests::session("other", "u", 1));
            s.save_knowledge(tx);
        });
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());
    }
}
