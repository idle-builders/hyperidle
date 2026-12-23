use super::*;
use crate::local::{Connection, json};
use rune_http::Request as HttpRequest;
use std::time::Duration;

const CONFLICT: &str =
    "Version conflict: the document changed on the server. Draft kept. Reopen before saving again.";
const REFUSED: &str = "Save refused. Draft kept.";
const UNCERTAIN: &str = "Save outcome uncertain. Draft kept. Refresh before trying again.";

#[derive(Default)]
pub struct Editor {
    pub(super) active: bool,
    title: TextEdit,
    body: TextEdit,
    target: Option<(String, u64)>,
    teams: Vec<crate::task_api::Team>,
    team: Option<String>,
    loading: Option<Pending<Vec<crate::task_api::Team>>>,
    saving: Option<Pending<DocumentView>>,
    notice: Option<&'static str>,
    blocked: bool,
}

pub struct Teams;
impl Request for Teams {
    type Output = Vec<crate::task_api::Team>;
    fn run(self, _: &Client, session: &Session) -> navigation::Result<Self::Output> {
        crate::task_api::teams(&session.link).map_err(|_| "Teams unavailable. Reopen the editor.")
    }
}

fn post_edit(client: &Client, link: &Connection, body: Value) -> navigation::Result<Value> {
    let request = HttpRequest::post(format!(
        "http://127.0.0.1:{}/api/actions/edit_document",
        link.port
    ))
    .header("X-API-Key", &link.key)
    .header("Content-Type", "application/json")
    .timeout(Duration::from_secs(5))
    .body(body.to_string().into_bytes());
    let response = client.send(&request).map_err(|_| UNCERTAIN)?;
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
            if problems.iter().any(|p| string(p, "code") == Some("stale")) {
                Err(CONFLICT)
            } else if problems
                .iter()
                .any(|p| string(p, "code") == Some("status_from_archived"))
            {
                Err("Archived documents must be reopened before editing. Draft kept.")
            } else if problems
                .iter()
                .any(|p| string(p, "code") == Some("not_found"))
            {
                Err("Document unavailable. Draft kept.")
            } else {
                Err(REFUSED)
            }
        }
        _ => Err(UNCERTAIN),
    }
}

pub struct Save {
    target: Option<(String, u64)>,
    title: String,
    body: String,
    team: Option<String>,
}
impl Save {
    fn ack(&self, data: &Value) -> navigation::Result<DocumentView> {
        let raw = data.get("document").ok_or(UNEXPECTED)?;
        let id = string(raw, "id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(UNEXPECTED)?;
        if let Some((expected, _)) = &self.target
            && id != expected
        {
            return Err(UNEXPECTED);
        }
        let doc = DocumentView::parse(data, id)?;
        if doc.format != Format::Markdown {
            return Err(UNEXPECTED);
        }
        if let Some((_, old)) = &self.target {
            if doc.version != old + 1 {
                return Err(UNEXPECTED);
            }
        } else if doc.version != 1 {
            return Err(UNEXPECTED);
        }
        Ok(doc)
    }

    fn payload(&self) -> navigation::Result<Value> {
        if self.title.trim().is_empty() {
            return Err("Enter a title.");
        }
        let mut fields = vec![
            ("title".into(), self.title.trim().into()),
            ("body".into(), self.body.as_str().into()),
        ];
        if let Some((id, version)) = &self.target {
            if id.trim().is_empty() || *version == 0 {
                return Err(REFUSED);
            }
            fields.push(("id".into(), id.as_str().into()));
            fields.push(("version".into(), (*version).into()));
        } else {
            let team = self.team.as_deref().ok_or("Choose a team.")?;
            fields.push(("format".into(), "markdown".into()));
            fields.push(("scopeKind".into(), "team".into()));
            fields.push(("scopeId".into(), team.into()));
        }
        Ok(Value::Object(fields.into_iter().collect()))
    }
}
impl Request for Save {
    type Output = DocumentView;
    fn run(self, client: &Client, session: &Session) -> navigation::Result<DocumentView> {
        let data = post_edit(client, &session.link, self.payload()?)?;
        self.ack(&data).map_err(|_| UNCERTAIN)
    }
}

impl State {
    pub fn edit_knowledge(&mut self, create: bool, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge
            || !self.navigation.same_session(&self.status)
        {
            return;
        }
        let p = &mut self.navigation.knowledge;
        if p.editor.active {
            return;
        }
        let mut editor = Editor {
            active: true,
            ..Default::default()
        };
        if !create {
            let Some(doc) = &p.opened else {
                return;
            };
            if doc.format != Format::Markdown {
                return;
            }
            editor.title.text = doc.title.clone();
            editor.body.text = doc.body.clone();
            editor.target = Some((doc.id.clone(), doc.version));
        } else if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            editor.loading = navigation::dispatch(commands, session, Teams);
        }
        p.editor = editor;
        tx.focus("document-edit-title", false);
    }
    pub fn save_knowledge(&mut self, _: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge
            || !self.navigation.same_session(&self.status)
        {
            return;
        }
        let e = &mut self.navigation.knowledge.editor;
        if !e.active
            || e.blocked
            || e.saving.is_some()
            || e.title.preedit().is_some()
            || e.body.preedit().is_some()
        {
            return;
        }
        let request = Save {
            target: e.target.clone(),
            title: e.title.text.clone(),
            body: e.body.text.clone(),
            team: e.team.clone(),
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

pub fn poll(state: &mut State) -> bool {
    let p = &mut state.navigation.knowledge;
    let mut changed = false;
    if let Some(result) = Pending::poll(&mut p.editor.loading, UNAVAILABLE) {
        match result {
            Ok(teams) => p.editor.teams = teams,
            Err(message) => p.editor.notice = Some(message),
        }
        changed = true;
    }
    if let Some(result) = Pending::poll(&mut p.editor.saving, UNCERTAIN) {
        match result {
            Ok(mut doc) => {
                if doc.author_name.is_none()
                    && let Some(prev) = &p.opened
                    && prev.updated_by == doc.updated_by
                {
                    doc.author_name = prev.author_name.clone();
                }
                if let Some(row) = p.rows.iter_mut().find(|r| r.id == doc.id) {
                    row.title = doc.title.clone();
                    row.status = doc.status.clone();
                }
                let created = p.editor.target.is_none();
                if created || p.selected.as_deref() == Some(doc.id.as_str()) {
                    p.selected = Some(doc.id.clone());
                    p.sharing.opened(&doc);
                    p.opened = Some(doc);
                }
                p.editor = Editor {
                    notice: Some("Saved. Search to refresh documents."),
                    ..Default::default()
                };
            }
            Err(message) => {
                p.editor.notice = Some(message);
                p.editor.blocked = true;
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
        page = page.child(text(message).wrap());
    }
    if !e.active {
        return page;
    }
    if e.saving.is_some() {
        return page.child(text("Saving… Draft kept until confirmed."));
    }
    page = page
        .child(
            field(&e.title, "document-edit-title", "Title")
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.editor.title),
        )
        .child(
            rune::text_input(&e.body, TextStyle::new(15., 400.))
                .key("document-edit-body")
                .label("Markdown body")
                .w_full()
                .h(160.)
                .on_edit(|s: &mut State| &mut s.navigation.knowledge.editor.body),
        );
    if e.target.is_none() {
        page = page.child(text("Team"));
        if e.loading.is_some() {
            page = page.child(text("Loading teams…"));
        }
        for team in &e.teams {
            let id = team.id.clone();
            let label = if e.team.as_deref() == Some(&team.id) {
                format!("✓ {}", team.name)
            } else {
                team.name.clone()
            };
            page = page.child(
                button(format!("document-team-{}", team.id), &label).on_press(
                    move |s: &mut State, _: &mut Tx| {
                        let e = &mut s.navigation.knowledge.editor;
                        if e.saving.is_none() && !e.blocked {
                            e.team = Some(id.clone());
                        }
                    },
                ),
            );
        }
    }
    if !e.blocked {
        page = page.child(button("document-save", "Save Markdown").on_press(State::save_knowledge));
    }
    page.child(
        button("document-discard", "Discard draft / close").on_press(
            |s: &mut State, _: &mut Tx| {
                s.navigation.knowledge.editor = Editor::default();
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
            target: Some(("d".into(), 4)),
            title: "Title".into(),
            body: "# Draft".into(),
            team: None,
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
        let create = Save {
            target: None,
            title: "New".into(),
            body: "body".into(),
            team: Some("team".into()),
        };
        assert_eq!(string(&create.payload().unwrap(), "scopeId"), Some("team"));
        // Edit must never send format so an HTML doc cannot be overwritten as markdown.
        assert!(payload.get("format").is_none());
        assert_eq!(
            string(&create.payload().unwrap(), "format"),
            Some("markdown")
        );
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
        rt.update(|s, tx| s.open_knowledge(tx));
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
        rt.update(|s, _| assert!(poll(s)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.knowledge.editor.body.text, "# My draft");
        assert!(rt.state.navigation.knowledge.editor.blocked);
        let conflict = rt.state.navigation.knowledge.editor.notice.unwrap();
        assert!(conflict.to_lowercase().contains("conflict"), "{conflict}");
        rt.update(State::save_knowledge);
        assert!(jobs.try_recv().is_err());

        let uncertain = Save {
            target: Some(("doc".into(), 4)),
            title: "Title".into(),
            body: "# My draft".into(),
            team: None,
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
    fn real_create_and_edit_contract_updates_opened_version_and_protects_html() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (path, must_have, must_omit, body) in [
                (
                    "open_user",
                    vec![],
                    vec![],
                    r#"{"ok":true,"data":{"user":{"id":"u","teams":[{"id":"team-1","name":"Studio"}]}}}"#.into(),
                ),
                (
                    "edit_document",
                    vec![r#""format":"markdown""#, r#""scopeKind":"team""#, r#""scopeId":"team-1""#],
                    vec![r#""id":"#],
                    doc_view("new-1", "Runbook", "Step 1", "markdown", 1),
                ),
                (
                    "edit_document",
                    vec![r#""id":"new-1""#, r#""version":1"#],
                    vec![r#""format""#],
                    doc_view("new-1", "Runbook", "Step 2", "markdown", 2),
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.starts_with(&format!("POST /api/actions/{path} ")), "{req}");
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                for pat in must_have {
                    assert!(req.contains(pat), "{pat} missing in {req}");
                }
                for pat in must_omit {
                    assert!(!req.contains(pat), "{pat} unexpected in {req}");
                }
                write_http(&mut stream, "200 OK", &body);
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
        rt.update(|s, tx| s.open_knowledge(tx));
        let _ = jobs.recv().unwrap();

        // Opened HTML doc hides Edit Markdown and refuses edit_knowledge(false).
        let html = DocumentView::parse(
            json(&doc_view("h1", "App", "<h1>Hi</h1>", "html", 3))
                .unwrap()
                .get("data")
                .unwrap(),
            "h1",
        )
        .unwrap();
        rt.update(|s, _| {
            s.navigation.knowledge.selected = Some("h1".into());
            s.navigation.knowledge.opened = Some(html);
        });
        rt.frame(1. / 60.);
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("document-edit"))
        );
        rt.update(|s, tx| s.edit_knowledge(false, tx));
        assert!(!rt.state.navigation.knowledge.editor.active);

        // Creating Markdown while HTML is open omits id and opens the new v1 doc.
        rt.update(|s, tx| s.edit_knowledge(true, tx));
        run_job(&jobs, &session);
        rt.update(|s, _| assert!(poll(s)));
        rt.update(|s, _| {
            let e = &mut s.navigation.knowledge.editor;
            e.title.text = "Runbook".into();
            e.body.text = "Step 1".into();
            e.team = Some("team-1".into());
        });
        rt.update(State::save_knowledge);
        run_job(&jobs, &session);
        rt.update(|s, _| assert!(poll(s)));
        let opened = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!((opened.id.as_str(), opened.version), ("new-1", 1));
        assert_eq!(
            rt.state.navigation.knowledge.sharing.title.text,
            opened.title
        );

        // Edit advances opened version to 2 without sending format.
        rt.update(|s, tx| s.edit_knowledge(false, tx));
        rt.update(|s, _| s.navigation.knowledge.editor.body.text = "Step 2".into());
        rt.update(State::save_knowledge);
        run_job(&jobs, &session);
        rt.update(|s, _| assert!(poll(s)));
        let opened = rt.state.navigation.knowledge.opened.as_ref().unwrap();
        assert_eq!((opened.version, opened.body.as_str()), (2, "Step 2"));
        server.join().unwrap();
    }
}
