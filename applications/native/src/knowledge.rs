//! THINK (Think.tsx): a document's page. Its header says what it is and how it stands, its text is
//! read formatted, and an app runs where the text would be.

#[path = "documents.rs"]
mod documents;
use crate::design::controls::Css;
use crate::design::{controls, doc, marks, page, surfaces, theme};
use crate::load::{Load, NO_REASON};
use crate::sidebar_lists::compare_words;
use crate::{
    State,
    app::Session,
    local::{Connection, json},
    navigation::{self, Destination, Pending, Request},
    reader::{object, string},
};
pub(crate) use documents::Editor as DocEditor;
use rune::{El, Tx, col, el, row, text};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};

const UNAVAILABLE: &str = "Knowledge unavailable. Try again.";
const UNEXPECTED: &str = "Unexpected knowledge response.";
/// Think.tsx `write`: what a change on an older version says.
const STALE: &str = "Someone else saved this document while you were writing. Your text is still \
                     here: copy it, then reload to see theirs.";
const NOT_SAVED: &str = "That did not save.";

/// A document as `open_document` answers it.
#[derive(Debug, PartialEq)]
pub struct DocumentView {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) body: String,
    /// The body is an app's page, not Markdown.
    pub(crate) app: bool,
    pub(crate) version: u64,
    discipline: Option<String>,
    pub(crate) status: Option<String>,
    icon: Option<String>,
    followers: u64,
    blocks: Arc<[doc::Block]>,
    /// New whenever `blocks` are.
    rev: u64,
}

impl DocumentView {
    pub(crate) fn parse(data: &Value, expected_id: &str) -> navigation::Result<Self> {
        let doc = data.get("document").ok_or(UNEXPECTED)?;
        let id = string(doc, "id")
            .filter(|id| *id == expected_id)
            .ok_or(UNEXPECTED)?;
        let body = string(doc, "body").ok_or(UNEXPECTED)?;
        let app = string(doc, "format") == Some("html");
        let version = doc
            .get("version")
            .and_then(Value::as_u64)
            .ok_or(UNEXPECTED)?;
        let word = |key| {
            string(doc, key)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Ok(Self {
            id: id.to_owned(),
            title: string(doc, "title").unwrap_or_default().to_owned(),
            body: body.to_owned(),
            app,
            version,
            discipline: word("discipline"),
            status: word("status"),
            icon: word("icon"),
            followers: data.get("followers").and_then(Value::as_u64).unwrap_or(0),
            blocks: if app {
                Arc::default()
            } else {
                doc::parse(body).into()
            },
            rev: crate::work::next_rev(),
        })
    }

    fn published(&self) -> bool {
        self.status.as_deref() == Some("active")
    }

    /// Think.tsx `state`.
    fn state_words(&self) -> String {
        let words = match self.status.as_deref() {
            Some("proposed") => "Draft",
            Some("active") => match self.followers {
                0 => "Published",
                1 => "Published · 1 follower told",
                n => return format!("Published · {n} followers told"),
            },
            Some("stale") => "Stale",
            Some("archived") => "Archived",
            _ => "",
        };
        words.to_owned()
    }
}

/// What a button of the header changes.
enum Change {
    /// The document, saved on this version.
    Document(u64),
    Follow,
}

/// The new version, or the reason there is none. `None` when the server did not answer: the old
/// page then stays as it is.
type Answer = Option<Result<u64, String>>;

struct Write(&'static str, Value);
impl Request for Write {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let url = format!("{}/api/actions/{}", session.link.endpoint, self.0);
        let request = HttpRequest::post(url)
            .header("X-API-Key", &session.link.key)
            .header("Content-Type", "application/json")
            .timeout(Duration::from_secs(5))
            .body(self.1.to_string().into_bytes());
        Ok(crate::transport::send(client, &request)
            .ok()
            .and_then(|reply| {
                let reason = reply.reason().to_owned();
                let bytes = reply.read_to_end_limited(8 * 1024 * 1024).ok()?;
                written(&reason, &bytes)
            }))
    }
}

fn written(reason: &str, bytes: &[u8]) -> Answer {
    Some(match crate::load::read(reason, bytes)? {
        Ok(data) => Ok(data
            .get("document")
            .and_then(|d| d.get("version")?.as_u64())
            .unwrap_or(0)),
        Err(why) => {
            let body = std::str::from_utf8(bytes).ok().and_then(json);
            let stale = body
                .as_ref()
                .and_then(|b| b.get("problems")?.as_array()?.first())
                .and_then(|p| string(p, "code"))
                == Some("stale");
            Err(if stale {
                STALE.into()
            } else {
                why.unwrap_or_else(|| NOT_SAVED.into())
            })
        }
    })
}

struct Sent {
    change: Change,
    pending: Option<Pending<Answer>>,
}

/// The open page. Each read is one of the old page's, and reloads on the same topics.
struct Open {
    id: String,
    view: Load,
    me: Load,
    users: Load,
    /// Every document, for the disciplines they are for.
    tree: Load,
    /// The list of who it is for is open.
    picking: bool,
    /// What the last change that was not made said.
    problem: Option<String>,
    tried: bool,
    /// The newest version a change from here made.
    base: u64,
    writes: Vec<Sent>,
    #[cfg(target_os = "macos")]
    frame: Option<crate::pane::Frame>,
}

impl Open {
    fn new(id: String, link: &Connection, wake: rune::Waker) -> Self {
        let read = |action, input: Value, topics: &[&str]| {
            Load::new(link, action, input.to_string(), topics, wake.clone())
        };
        let topic = format!("document:{id}");
        Self {
            view: read(
                "open_document",
                object([("id", id.as_str().into())]),
                &[&topic],
            ),
            me: read("open_user", object([]), &[]),
            users: read("search_users", object([("runs", true.into())]), &["users"]),
            tree: read(
                "search_documents",
                object([("inTree", true.into())]),
                &["documents"],
            ),
            picking: false,
            problem: None,
            tried: false,
            base: 0,
            writes: Vec::new(),
            #[cfg(target_os = "macos")]
            frame: None,
            id,
        }
    }

    fn loads(&mut self) -> [&mut Load; 4] {
        [
            &mut self.view,
            &mut self.me,
            &mut self.users,
            &mut self.tree,
        ]
    }

    /// doc-page.ts `disciplinesOf`: everyone's and every document's, once each, in order.
    fn disciplines(&self) -> Vec<String> {
        let rows = |load: &Load| {
            load.data()
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(|row| string(row, "discipline"))
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let mut by_key: Vec<(String, String)> = Vec::new();
        for name in rows(&self.users).into_iter().chain(rows(&self.tree)) {
            let key = name.to_lowercase();
            if !by_key.iter().any(|(k, _)| *k == key) {
                by_key.push((key, name));
            }
        }
        by_key.sort_by(|a, b| compare_words(&a.0, &b.0));
        by_key.into_iter().map(|(_, name)| name).collect()
    }
}

#[derive(Default)]
pub struct Panel {
    editor: documents::Editor,
    /// Drafts set aside, by the document each edits.
    drafts: HashMap<String, documents::Editor>,
    pub(crate) discussion: crate::discussion::Panel,
    pub(crate) selected: Option<String>,
    pub(crate) opened: Option<DocumentView>,
    open: Option<Open>,
}

impl Panel {
    /// Whether a document is being written: in the editor, with something typed.
    pub(crate) fn writing(&self) -> bool {
        self.editor.active && self.editor.typed
    }

    /// The page of `id` is up, read or being read.
    pub(crate) fn showing(&self, id: &str) -> bool {
        self.selected.as_deref() == Some(id) && self.open.is_some()
    }

    pub(crate) fn opened_id(&self) -> Option<&str> {
        self.opened.as_ref().map(|doc| doc.id.as_str())
    }

    pub(crate) fn topics(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        [&open.view, &open.users, &open.tree]
            .iter()
            .flat_map(|load| load.topics().to_vec())
            .collect()
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.changed(topic);
        }
    }

    pub(crate) fn reread(&mut self) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.reload();
        }
    }

    /// The server says the document is gone: the draft stays, and the page reads again.
    pub(crate) fn drop_denied_document(&mut self, id: &str) {
        self.discussion = Default::default();
        self.opened = None;
        self.editor.deny(id);
        if let Some(open) = self.open.as_mut().filter(|o| o.id == id) {
            open.view.reload();
        }
        self.sync_frame();
    }

    /// Runs the app the open document holds, unless it is being written. The same page keeps
    /// running; a changed one starts over.
    fn sync_frame(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(open) = &mut self.open {
            let page = self
                .opened
                .as_ref()
                .filter(|doc| doc.app && doc.id == open.id && !self.editor.active)
                .map(|doc| doc.body.as_str());
            if open.frame.as_ref().map(|f| f.html.as_str()) != page {
                // The old web view goes before the new one comes.
                open.frame = None;
                open.frame = page.map(|html| crate::pane::Frame::new(html.to_owned()));
            }
        }
    }

    /// Takes in what the page has read and what its changes were answered.
    fn poll_open(&mut self, link: &Connection) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        let mut changed = false;
        let (mut saved, mut followed) = (false, false);
        let editor = &mut self.editor;
        open.writes.retain_mut(|sent| {
            let Some(answer) = Pending::poll(&mut sent.pending, navigation::UNSENT) else {
                return true;
            };
            changed = true;
            let Change::Document(on) = sent.change else {
                followed |= matches!(answer, Ok(Some(_)));
                return false;
            };
            match answer {
                Ok(Some(Ok(version))) => {
                    saved = true;
                    open.problem = None;
                    open.base = open.base.max(version);
                    editor.follow(&open.id, on, version);
                }
                Ok(Some(Err(why))) => open.problem = Some(why),
                Ok(None) => {}
                Err(unsent) => open.problem = Some(unsent.into()),
            }
            false
        });
        if saved {
            open.view.reload();
        }
        if followed {
            open.me.reload();
        }
        for load in open.loads() {
            load.reconnect(link);
        }
        changed |= open.me.poll() | open.users.poll() | open.tree.poll();
        if open.view.poll() {
            changed = true;
            if open.view.problem().is_some() {
                self.opened = None;
            } else if let Some(data) = open.view.data()
                && let Ok(mut doc) = DocumentView::parse(data, &open.id)
            {
                open.tried = false;
                let older = self
                    .opened
                    .as_ref()
                    .is_some_and(|had| had.id == doc.id && had.version > doc.version);
                if !older {
                    if let Some(had) = &self.opened
                        && had.id == doc.id
                        && !doc.app
                        && !had.app
                        && had.body == doc.body
                    {
                        doc.blocks = Arc::clone(&had.blocks);
                        doc.rev = had.rev;
                    }
                    self.opened = Some(doc);
                }
            }
        }
        self.sync_frame();
        changed
    }

    pub(crate) fn stash_drafts(&mut self) -> HashMap<String, DocEditor> {
        self.park_draft();
        std::mem::take(&mut self.drafts)
    }

    pub(crate) fn restore_drafts(&mut self, drafts: HashMap<String, DocEditor>) {
        self.drafts.extend(drafts);
    }

    #[cfg(test)]
    pub(crate) fn set_test_opened(&mut self, id: &str) {
        self.selected = Some(id.into());
        if self.open.as_ref().is_some_and(|o| o.id != id) {
            self.open = None;
        }
        self.opened = Some(DocumentView {
            id: id.into(),
            title: "Doc".into(),
            body: "Body".into(),
            app: false,
            version: 1,
            discipline: None,
            status: Some("active".into()),
            icon: None,
            followers: 0,
            blocks: doc::parse("Body").into(),
            rev: crate::work::next_rev(),
        });
    }

    #[cfg(test)]
    pub(crate) fn loading(&mut self) -> bool {
        self.open
            .iter_mut()
            .flat_map(Open::loads)
            .any(|load| load.pending())
    }

    /// The page an app document is running.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn app_page(&self) -> Option<&str> {
        Some(&self.open.as_ref()?.frame.as_ref()?.html)
    }

    #[cfg(test)]
    pub(crate) fn edit_body_for_test(&mut self, text: &str) {
        self.editor.body.text = text.into();
    }

    #[cfg(test)]
    pub(crate) fn edit_body_text_for_test(&self) -> &str {
        &self.editor.body.text
    }
}

impl State {
    pub fn open_knowledge_document(&mut self, id: String, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let wake = self.wake.clone();
        let wake = wake.unwrap_or_else(|| Arc::new(|| {}));
        let link = self.status.as_ref().ok().map(|s| s.link.clone());
        let p = &mut self.navigation.knowledge;
        p.park_draft();
        p.discussion.leave();
        p.opened = None;
        p.selected = Some(id.clone());
        // The old web view goes before the new one comes.
        p.open = None;
        p.open = link.map(|link| Open::new(id, &link, wake));
        tx.clear_text_selection();
        tx.focus(page::SCROLL, false);
    }

    /// Leaves the document, on the same screen.
    pub(crate) fn close_knowledge_panel(&mut self, tx: &mut Tx) {
        let p = &mut self.navigation.knowledge;
        if p.selected.is_none() {
            return;
        }
        p.selected = None;
        p.park_draft();
        p.discussion.leave();
        p.opened = None;
        p.open = None;
        tx.clear_text_selection();
    }

    pub(crate) fn deny_knowledge_document(&mut self, id: &str) {
        let p = &mut self.navigation.knowledge;
        if p.selected.as_deref() == Some(id) || p.opened_id() == Some(id) {
            p.drop_denied_document(id);
        }
    }

    pub fn poll_knowledge(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::Knowledge {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let changed = self.poll_discussion(tx) | documents::poll(self, tx);
        let Ok(session) = &self.status else {
            return changed;
        };
        changed | self.navigation.knowledge.poll_open(&session.link)
    }

    /// Sends a change to the open document, on the version the page is built on.
    fn write_document(&mut self, field: &'static str, value: Value) {
        let p = &self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&p.open, &p.opened) else {
            return;
        };
        let on = open.base.max(doc.version);
        let body = object([
            ("id", doc.id.as_str().into()),
            ("version", on.into()),
            (field, value),
        ]);
        self.write(Change::Document(on), "edit_document", body);
    }

    fn write(&mut self, change: Change, action: &'static str, body: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let pending = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Write(action, body))
            });
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        match pending {
            Some(pending) => open.writes.push(Sent {
                change,
                pending: Some(pending),
            }),
            None => open.problem = Some(navigation::UNSENT.into()),
        }
    }
}

/// Whether a link leaves for the browser: web addresses do, but not the workspace's own
/// (window-guard.ts); anything else does nothing.
fn leaves(workspace: &str, href: &str) -> bool {
    let web = ["http://", "https://"].into_iter().any(|scheme| {
        href.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    let origin = |url| {
        let url = rune_http::Url::parse(url).ok()?;
        Some((url.scheme(), url.host().to_owned(), url.port()))
    };
    web && origin(href).is_none_or(|to| origin(workspace) != Some(to))
}

fn open_link(state: &mut State, href: &str, tx: &mut Tx) {
    let own = state.status.as_ref().ok();
    let own = own.map_or(String::new(), |s| s.link.endpoint.to_string());
    if leaves(&own, href) {
        let _ = tx.open_url(href);
    }
}

/// app.css `.detail-head .chip`.
fn chip(kind: marks::Chip, words: &str) -> El {
    marks::chip(kind, words).self_center()
}

/// Think.tsx `ForPick`: who the document is for, and the list to change it.
fn for_pick(open: &Open, doc: &DocumentView) -> El {
    let t = theme();
    let value = doc.discipline.as_deref();
    let label = format!("For {}", value.unwrap_or("everyone"));
    let button =
        controls::for_pick("document-for", &label, open.picking).on_press(|s: &mut State| {
            if let Some(open) = &mut s.navigation.knowledge.open {
                open.picking = !open.picking;
            }
        });
    let holder = el().child(button);
    if !open.picking {
        return holder;
    }
    let choices = std::iter::once(None).chain(open.disciplines().into_iter().map(Some));
    let mut rows: Vec<El> = choices
        .map(|choice| {
            let current = value.map(str::to_lowercase) == choice.as_deref().map(str::to_lowercase);
            let (key, name, note) = match &choice {
                Some(name) => (
                    format!("for-{name}"),
                    name.clone(),
                    format!("agents marked {name}"),
                ),
                None => (
                    "for-everyone".into(),
                    "Everyone".into(),
                    "all agents get it".into(),
                ),
            };
            surfaces::menu_row(key, current, &name, &note).on_press(move |s: &mut State| {
                if let Some(open) = &mut s.navigation.knowledge.open {
                    open.picking = false;
                }
                let discipline = choice.as_deref().map_or(Value::Null, Value::from);
                s.write_document("discipline", discipline);
            })
        })
        .collect();
    rows.push(
        col()
            .px(t.sp_3)
            .py(t.sp_2)
            .border_sides([t.line_w, 0., 0., 0.], t.line)
            .border_layout()
            .child(
                text(
                    "Which agents get it as they work. People can read every document either way.",
                )
                .font(t.t_meta)
                .color(t.ink_3)
                .wrap(),
            ),
    );
    holder.child(surfaces::menu(
        "Who this document is for",
        Some(340.), // app.css .for-menu
        rows,
    ))
}

/// app.css `.doc-act`: what can be done with the document, at the end of the header.
fn actions(panel: &Panel, me: Option<&Value>, doc: &DocumentView) -> El {
    let t = theme();
    let mut actions = row().grow(1.).justify_end().items_center().gap(t.sp_3);
    if panel.editor.active {
        return actions;
    }
    if !doc.app
        && doc.published()
        && let Some(me) = me
    {
        let follow = me
            .get("follows")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .find(|f| {
                string(f, "objectId") == Some(&doc.id)
                    && string(f, "event") == Some("document.changed")
            });
        let change = match follow {
            Some(f) => object([(
                "remove",
                Value::Array(vec![string(f, "id").unwrap_or_default().into()]),
            )]),
            None => object([(
                "add",
                Value::Array(vec![object([
                    ("event", "document.changed".into()),
                    ("objectId", doc.id.as_str().into()),
                ])]),
            )]),
        };
        let you = me.get("user").and_then(|u| string(u, "id"));
        let body = object([("id", you.unwrap_or_default().into()), ("follows", change)]);
        let label = if follow.is_some() {
            "Following"
        } else {
            "Follow"
        };
        actions = actions.child(
            controls::button("document-follow", label)
                .checked(follow.is_some())
                .on_press(move |s: &mut State| s.write(Change::Follow, "edit_user", body.clone())),
        );
    }
    let edit = if doc.app {
        "✎ Edit the page"
    } else {
        "✎ Edit"
    };
    actions = actions.child(
        controls::button("document-edit", edit)
            .on_press(|s: &mut State, tx: &mut Tx| s.edit_knowledge(tx)),
    );
    if !doc.published() {
        actions = actions.child(
            controls::accent("document-publish", "Publish")
                .on_press(|s: &mut State| s.write_document("status", "active".into())),
        );
    }
    actions
}

/// app.css `.doc-problem`.
fn problem(said: &str) -> El {
    let t = theme();
    el().key("document-problem").pt(t.sp_2).px(t.sp_6).child(
        text(said.to_owned())
            .font(t.t_meta)
            .color(t.ink_2)
            .wrap()
            .select_text(),
    )
}

/// The page of the document `id`.
fn detail(panel: &Panel, id: &str) -> El {
    let t = theme();
    let editing = panel.editor.active;
    let open = panel.open.as_ref().filter(|o| o.id == id);
    if let Some(open) = open
        && let Some(why) = open.view.problem()
    {
        let why = if why.is_empty() { NO_REASON } else { why };
        let failed = surfaces::failed(
            "failed",
            "This document",
            why,
            open.tried,
            |s: &mut State, _| {
                if let Some(open) = &mut s.navigation.knowledge.open {
                    open.tried = true;
                    open.view.reload();
                }
            },
        );
        let head = page::detail_head([chip(marks::Chip::Quiet, "Document")]);
        let draft = editing.then(|| documents::view(panel));
        return page::detail(Some(head), std::iter::once(failed).chain(draft));
    }
    let Some(doc) = panel.opened.as_ref().filter(|d| d.id == id) else {
        // What the old page shows while it reads: the chip, no title and an empty text.
        let head = page::detail_head([chip(marks::Chip::Quiet, "Document")]);
        let waiting = if editing {
            page::doc_page([documents::view(panel)])
        } else {
            page::doc_page([
                el().mb(t.sp_3),
                doc::body("document-loading", 0, &doc::parse(""), open_link),
            ])
        };
        return page::detail(Some(head), [waiting]);
    };
    let problem = open
        .and_then(|o| o.problem.as_deref())
        .filter(|why| !why.is_empty())
        .map(problem);
    let mut head = vec![if doc.app {
        chip(marks::Chip::App, "App")
    } else {
        chip(marks::Chip::Quiet, "Document")
    }];
    if doc.app {
        head.push(page::head_title(&doc.title).key("knowledge-doc-title"));
    }
    head.push(page::doc_state(&doc.state_words()));
    if let Some(open) = open {
        if !doc.app {
            head.push(for_pick(open, doc));
        }
    }
    head.push(actions(panel, open.and_then(|o| o.me.data()), doc));
    let head = page::detail_head(head);
    if doc.app {
        let app = if editing {
            documents::view(panel)
        } else {
            #[cfg(target_os = "macos")]
            {
                open.and_then(|o| o.frame.as_ref())
                    .map_or_else(el, |frame| {
                        crate::pane::running(
                            frame,
                            open.is_some_and(|o| o.tried),
                            |s: &mut State, _| {
                                if let Some(open) = &mut s.navigation.knowledge.open {
                                    open.tried = true;
                                    open.frame = None;
                                }
                                s.navigation.knowledge.sync_frame();
                            },
                        )
                    })
            }
            #[cfg(not(target_os = "macos"))]
            {
                crate::design::content::app_pane_none("App previews require macOS.")
            }
        };
        return col()
            .key("detail")
            .w_full()
            .h_full()
            .min_h(0.)
            .child(head)
            .children(problem)
            .child(app);
    }
    let mut parts = if editing {
        vec![documents::view(panel)]
    } else {
        let title = match &doc.icon {
            Some(icon) => format!("{icon} {}", doc.title),
            None => doc.title.clone(),
        };
        vec![
            page::page_title(&title).key("knowledge-doc-title"),
            doc::body(
                &format!("document-body-{}", doc.id),
                doc.rev,
                &doc.blocks,
                open_link,
            ),
        ]
    };
    if !editing {
        parts.extend(documents::notice(panel));
    }
    parts.push(crate::discussion::document(&panel.discussion, &doc.id));
    let page = page::detail(None, [page::doc_page(parts).selection_group(true)]);
    col()
        .w_full()
        .h_full()
        .min_h(0.)
        .child(head)
        .children(problem)
        .child(
            el().key("document-page")
                .w_full()
                .grow(1.)
                .shrink()
                .min_h(0.)
                .child(page),
        )
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.knowledge;
    let Some(id) = panel.selected.as_deref() else {
        return base;
    };
    // Another document starts at its top.
    base.child(
        col()
            .key(format!("doc-{id}"))
            .w_full()
            .h_full()
            .min_h(0.)
            .child(detail(panel, id)),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, Status},
        local::Connection,
    };
    use std::{
        io::{Read, Write},
        path::PathBuf,
        sync::mpsc::Sender,
    };

    pub(crate) fn session(workspace: &str, user: &str, port: u16) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(port),
                key: "secret".into(),
            },
            user: user.into(),
        }
    }

    pub(crate) fn state_with(
        profile: PathBuf,
        status: Status,
        commands: Sender<Command>,
        reader: crate::reader::Reader,
    ) -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            profile,
            status,
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: Some(commands),
            reader,
            find: Default::default(),
            conversation: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            deliveries: Vec::new(),
            updates: None,
            live: None,
            sidebar: None,
            wake: None,
            huddle: Default::default(),
            pane: None,
            moment: None,
        }
    }

    pub(crate) fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    pub(crate) fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    pub(crate) fn no_proxy_client() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }
}

#[cfg(test)]
#[path = "knowledge_tests.rs"]
mod page_tests;
