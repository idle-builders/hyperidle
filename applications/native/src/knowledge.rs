//! THINK (Think.tsx): a document's page. Its header says what it is and how it stands, its text is
//! read formatted, and an app runs where the text would be.

#[path = "cursors.rs"]
mod cursors;
#[path = "margin.rs"]
mod margin;
#[path = "typing.rs"]
mod typing;
#[path = "writing.rs"]
mod writing;
use crate::design::controls::Css;
use crate::design::{controls, doc, marks, page, surfaces, theme};
use crate::load::Load;
use crate::transport::{Client, Request as HttpRequest};
use crate::{
    State,
    app::Session,
    local::{Connection, json},
    navigation::{self, Destination, Pending, Request},
    reader::{object, string},
};
use hyperidle_editor::Editor;
use rune::{El, Tx, col, el, row, text};
use serde_json::Value;
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use typing::{Leave, Type};
pub(crate) use writing::{UNTITLED, beside_text, window_blur};

const UNEXPECTED: &str = "Unexpected knowledge response.";
/// Think.tsx `write`: what a change on an older version says.
const STALE: &str = "Someone else saved this document while you were writing. Your text is still \
                     here: copy it, then reload to see theirs.";
const NOT_SAVED: &str = "That did not save.";
/// How long an unanswered write of typing waits before it is sent again, in seconds.
const AGAIN_AFTER: f64 = 1.;
/// How often text held back by an input method or a held drag is looked at again.
const HELD: Duration = Duration::from_millis(100);

/// A document as `open_document` answers it.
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
    /// Kept while the Markdown stays the same.
    text: Rc<Text>,
}

/// A body as the editor reads it; empty for an app's page.
struct Text {
    editor: Editor,
    blocks: Rc<[Rc<doc::Block>]>,
    /// New whenever `blocks` are.
    rev: u64,
}

impl Text {
    fn read(body: &str, app: bool) -> Rc<Self> {
        let editor = Editor::load(if app { "" } else { body });
        let blocks = if app {
            Rc::default()
        } else {
            editor.blocks().into()
        };
        Rc::new(Self {
            editor,
            blocks,
            rev: crate::work::next_rev(),
        })
    }
}

impl DocumentView {
    /// `None` when `had` is a newer version of the same document.
    pub(crate) fn parse(
        data: &Value,
        expected_id: &str,
        had: Option<&Self>,
    ) -> navigation::Result<Option<Self>> {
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
        let had = had.filter(|had| had.id == id);
        if had.is_some_and(|had| had.version > version) {
            return Ok(None);
        }
        let text = match had {
            Some(had) if !app && !had.app && had.body == body => Rc::clone(&had.text),
            _ => Text::read(body, app),
        };
        let word = |key| {
            string(doc, key)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Ok(Some(Self {
            id: id.to_owned(),
            title: string(doc, "title").unwrap_or_default().to_owned(),
            body: body.to_owned(),
            app,
            version,
            discipline: string(doc, "discipline").map(str::to_owned),
            status: word("status"),
            icon: word("icon"),
            followers: data.get("followers").and_then(Value::as_u64).unwrap_or(0),
            text,
        }))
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

/// The new version, or the reason there is none. `None` when the server did not answer: the old
/// page then stays as it is.
type Answer = Option<Result<u64, Refusal>>;

pub(crate) struct Refusal {
    why: String,
    /// It was written on an older version.
    stale: bool,
    /// The document as it is now, which a refused `type_document` tells.
    theirs: Option<Theirs>,
}

struct Theirs {
    version: u64,
    title: String,
    body: String,
}

struct Write(&'static str, Value);
impl Request for Write {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let link = &session.link;
        let path = format!("actions/{}", self.0);
        let request = HttpRequest::action(&link.endpoint, &path, &link.key, self.1)
            .timeout(Duration::from_secs(5));
        Ok(crate::transport::send(client, &request)
            .ok()
            .and_then(|reply| written(&reply.reason, &reply.body)))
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
            let problem = body
                .as_ref()
                .and_then(|b| b.get("problems")?.as_array()?.first());
            let stale = problem.and_then(|p| string(p, "code")) == Some("stale");
            let theirs = problem
                .and_then(|p| p.get("document"))
                .filter(|_| stale)
                .and_then(|d| {
                    Some(Theirs {
                        version: d.get("version")?.as_u64()?,
                        title: string(d, "title")?.to_owned(),
                        body: string(d, "body")?.to_owned(),
                    })
                });
            Err(Refusal {
                why: if stale {
                    STALE.into()
                } else {
                    why.unwrap_or_else(|| NOT_SAVED.into())
                },
                stale,
                theirs,
            })
        }
    })
}

/// What a header button on its way changes (not part of saving the document's text).
enum HeaderWrite {
    Follow(Option<Pending<Answer>>),
    /// With the discipline picked, to be picked again if the document moved on.
    Discipline(Option<Pending<Answer>>, Value),
}

/// The one document save currently on its way.
struct Saving {
    pending: Option<Pending<Answer>>,
    title: Option<String>,
    body: Option<String>,
    /// This request sets `status: "active"`.
    publishing: bool,
    /// The typing it writes, sent again while it is unanswered.
    again: Option<Type>,
    /// When that is.
    retry: Option<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    /// End writing once everything typed is saved.
    Done,
    /// Save what was typed, then set `status: "active"` and end writing.
    Publish,
}

/// The open page. Each read is one of the old page's, and reloads on the same topics.
struct Open {
    id: String,
    view: Load,
    me: Load,
    users: Load,
    // The picker asks for members without runs, before the server limits the list.
    members: Load,
    /// Every document, for the disciplines they are for.
    tree: Load,
    /// The list of who it is for is open.
    picking: bool,
    /// What the last change that was not made said.
    problem: Option<String>,
    /// The same of a save, which the next good one clears: typing must not take away why another
    /// change was refused.
    save_problem: Option<String>,
    tried: bool,
    /// The page while it is written.
    editor: Option<writing::Editor>,
    /// What the menus remember from one writing to the next: DocEditor.tsx stays across Done and Edit.
    menu: crate::field::menu::Choice,
    /// Whether it opens written was decided, when its document first came.
    decided: bool,
    /// Something was typed in the text since the page was opened.
    typed: bool,
    /// The version changes and saves are built on; shared with in-flight saves so a leave save
    /// builds on the version the one ahead of it made.
    version: Arc<AtomicU64>,
    saving: Option<Saving>,
    after: Option<After>,
    writes: Vec<HeaderWrite>,
    /// A Markdown text newer than the page's, which is the one last in common with the server.
    /// It is taken in once no write of mine is on its way and nothing is being composed.
    newer: Option<DocumentView>,
    /// A change of the header or of a comment was refused on this version: it waits for a newer
    /// one.
    refused_at: u64,
    /// The discipline picked while typing was not yet all accepted.
    discipline: Option<Value>,
    #[cfg(target_os = "macos")]
    frame: Option<crate::pane::Frame>,
    /// The comments beside the text.
    margin: margin::Margin,
    /// Where others have their cursor in it.
    cursors: cursors::Cursors,
}

impl Open {
    fn new(id: String, link: &Connection, wake: rune::Waker) -> Self {
        let read = |action, input: Value, topics: &[&str]| {
            Load::new(link, action, input.to_string(), topics, wake.clone())
        };
        let topic = format!("document:{id}");
        Self {
            margin: margin::Margin::new(&id, link, wake.clone()),
            view: read(
                "open_document",
                object([("id", id.as_str().into())]),
                &[&topic],
            ),
            me: read("open_user", object([]), &[]),
            members: read("search_users", object([]), &["users"]),
            users: read("search_users", object([("runs", true.into())]), &["users"]),
            tree: Load::viewing(
                Some("list"),
                link,
                "search_documents",
                object([("inTree", true.into())]).to_string(),
                &["documents"],
                wake.clone(),
            ),
            picking: false,
            problem: None,
            save_problem: None,
            tried: false,
            editor: None,
            menu: Default::default(),
            decided: false,
            typed: false,
            version: Arc::new(AtomicU64::new(0)),
            saving: None,
            after: None,
            writes: Vec::new(),
            newer: None,
            refused_at: 0,
            discipline: None,
            #[cfg(target_os = "macos")]
            frame: None,
            cursors: Default::default(),
            id,
        }
    }

    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        [
            &mut self.view,
            &mut self.me,
            &mut self.users,
            &mut self.members,
            &mut self.tree,
        ]
        .into_iter()
        .chain(self.margin.loads())
    }

    /// The topic that tells of others' typing, while a Markdown document is written.
    fn typing_topic(&self) -> Option<String> {
        self.editor.as_ref().filter(|e| !e.app())?;
        Some(format!("typing:{}", self.id))
    }

    /// Keeps the newest text not yet taken in.
    fn hold(&mut self, doc: DocumentView) {
        if self.newer.as_ref().is_none_or(|n| n.version <= doc.version) {
            self.newer = Some(doc);
        }
    }

    /// doc-page.ts `disciplinesOf`: everyone's and every document's, once each, in order.
    fn disciplines(&self) -> Vec<String> {
        let rows = [&self.users, &self.tree]
            .into_iter()
            .filter_map(|load| load.data()?.as_array())
            .flatten();
        crate::people::words::disciplines_of(rows)
    }
}

#[derive(Default)]
pub struct Panel {
    pub(crate) selected: Option<String>,
    pub(crate) opened: Option<DocumentView>,
    open: Option<Open>,
    /// What the others were last told of my cursor, kept past the page so that they hear when it
    /// is gone.
    told: Option<cursors::Told>,
    /// The window is not the focused one.
    pub(crate) away: bool,
}

impl Panel {
    /// The panel with no page, once the screens are left.
    pub(crate) fn cleared(&mut self) -> Self {
        Self {
            told: self.told.take(),
            away: self.away,
            ..Self::default()
        }
    }

    pub(crate) fn people(&self) -> Vec<crate::composer::mention::Mentionable> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let you = open
            .me
            .data()
            .and_then(|data| string(data.get("user")?, "id"))
            .unwrap_or_default();
        let members = open
            .members
            .data()
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        crate::composer::mention::mentionables(members.iter(), you)
    }

    /// The checker answered about the text being written.
    pub(crate) fn spelled(&self) -> bool {
        let editor = self.open.as_ref().and_then(|o| o.editor.as_ref());
        editor.is_some_and(|e| e.text.spelled())
    }

    /// Think.tsx `writing`: the page is written and something was typed.
    pub(crate) fn writing(&self) -> bool {
        self.open.as_ref().is_some_and(|open| {
            open.editor.as_ref().is_some_and(|e| {
                open.typed || e.titled || open.titling() || (e.dirty && self.app_open())
            })
        })
    }

    fn app_open(&self) -> bool {
        self.opened.as_ref().is_some_and(|doc| doc.app)
    }

    /// The page of `id` is up, read or being read.
    pub(crate) fn showing(&self, id: &str) -> bool {
        self.selected.as_deref() == Some(id) && self.open.is_some()
    }

    pub(crate) fn topics(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        [&open.view, &open.users, &open.tree]
            .iter()
            .flat_map(|load| load.topics().iter().cloned())
            .chain(open.margin.topics())
            .chain(open.typing_topic())
            .collect()
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        if let Some(open) = &mut self.open
            && open.typing_topic().as_deref() == Some(topic)
        {
            open.view.read_again();
        }
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.changed(topic);
        }
    }

    pub(crate) fn reread(&mut self) {
        for load in self.open.iter_mut().flat_map(Open::loads) {
            load.reload();
        }
    }

    /// Runs the app the open document holds, unless it is being written. The same page keeps
    /// running; a changed one starts over.
    fn sync_frame(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(open) = &mut self.open {
            let page = self
                .opened
                .as_ref()
                .filter(|doc| doc.app && doc.id == open.id && open.editor.is_none())
                .map(|doc| doc.body.as_str());
            if open.frame.as_ref().map(|f| f.html.as_str()) != page {
                // The old web view goes before the new one comes.
                open.frame = None;
                open.frame = page.map(|html| crate::pane::Frame::new(html.to_owned()));
            }
        }
    }

    /// Takes in what the page has read and what its changes were answered. True besides when a
    /// pending `Done` or `Publish` can take its next step now that the save on its way finished.
    fn poll_open(&mut self, link: &Connection) -> (bool, bool) {
        let Some(open) = &mut self.open else {
            return (false, false);
        };
        let mut changed = false;
        let (mut saved, mut followed, mut step) = (false, false, false);
        open.writes.retain_mut(|write| match write {
            HeaderWrite::Follow(pending) => match Pending::poll(pending, navigation::UNSENT) {
                Some(answer) => {
                    changed = true;
                    followed |= matches!(answer, Ok(Some(_)));
                    false
                }
                None => true,
            },
            HeaderWrite::Discipline(pending, picked) => {
                match Pending::poll(pending, navigation::UNSENT) {
                    Some(answer) => {
                        changed = true;
                        match answer {
                            Ok(Some(Ok(version))) => {
                                open.version.fetch_max(version, Ordering::Relaxed);
                                open.problem = None;
                                saved = true;
                            }
                            Ok(Some(Err(refusal)))
                                if refusal.stale
                                    && self.opened.as_ref().is_some_and(|d| !d.app) =>
                            {
                                open.refused_at = open.version.load(Ordering::Relaxed);
                                open.discipline.get_or_insert_with(|| picked.take());
                                saved = true;
                            }
                            Ok(Some(Err(refusal))) => open.problem = Some(refusal.why),
                            Ok(None) => {}
                            Err(unsent) => open.problem = Some(unsent.into()),
                        }
                        false
                    }
                    None => true,
                }
            }
        });
        if let Some(saving) = &mut open.saving
            && let Some(answer) = Pending::poll(&mut saving.pending, navigation::UNSENT)
        {
            changed = true;
            let typing = saving.again.is_some();
            let markdown = self.opened.as_ref().is_some_and(|d| !d.app);
            match answer {
                Ok(Some(Ok(version))) => {
                    let saving = open.saving.take().expect("the write just answered");
                    // A title already on the server succeeds even on an old version. Until
                    // we read its body, a body edit must still use the version we saw.
                    let title_only = typing && saving.body.is_none();
                    saved |= !typing || title_only;
                    let version = if title_only {
                        open.version.load(Ordering::Relaxed)
                    } else {
                        version
                    };
                    open.save_problem = None;
                    open.version.fetch_max(version, Ordering::Relaxed);
                    if let Some(doc) = &mut self.opened {
                        doc.apply(version, saving.title.as_deref(), saving.body.as_deref());
                    }
                    if let Some(editor) = &mut open.editor
                        && let Some(doc) = &self.opened
                    {
                        editor.saved(saving.body.as_deref());
                        editor.follow(doc);
                    }
                    if saving.publishing && open.after == Some(After::Publish) {
                        open.after = Some(After::Done);
                    }
                    step = open.waiting();
                }
                // A colleague wrote first: theirs is taken in and the rest goes on from there.
                Ok(Some(Err(refusal))) if refusal.stale && markdown => {
                    open.unsent();
                    // Not the next typing but the same again, at once: who waited its turn would
                    // be late each time while a colleague goes on writing.
                    if let Some(editor) = &mut open.editor {
                        editor.turn_now();
                    }
                    match refusal.theirs {
                        Some(theirs) => {
                            if let Some(doc) = &self.opened {
                                let newer = doc.with(theirs);
                                open.hold(newer);
                            }
                        }
                        None => {
                            open.refused_at = open.version.load(Ordering::Relaxed);
                            saved = true;
                        }
                    }
                }
                Ok(Some(Err(refusal))) => {
                    open.unsent();
                    open.save_problem = Some(refusal.why);
                    open.after = None;
                    open.discipline = None;
                    open.margin.save_failed();
                }
                // Typing is sent again until it is answered, and what waits for it waits on.
                Ok(None) | Err(_) if typing => open.save_problem = Some(navigation::UNSENT.into()),
                Ok(None) => {
                    open.unsent();
                    open.after = None;
                    open.margin.save_unanswered();
                }
                Err(unsent) => {
                    open.unsent();
                    open.save_problem = Some(unsent.into());
                    open.after = None;
                    open.margin.save_failed();
                }
            }
        }
        if saved {
            open.view.reload();
        }
        if followed {
            open.me.reload();
        }
        for load in open.loads() {
            load.reconnect(link);
        }
        changed |= open.me.poll() | open.users.poll() | open.members.poll() | open.tree.poll();
        let comments = open.margin.poll();
        changed |= comments.changed;
        match comments.sent {
            Some(Ok(())) => open.problem = None,
            Some(Err(why)) => open.problem = Some(why),
            None => {}
        }
        let mut applied = None;
        if let Some(settled) = comments.settled {
            // A change applied: the page shows the new text at once, also while it is written.
            if let Some((version, body)) = settled.written {
                open.problem = None;
                open.version.fetch_max(version, Ordering::Relaxed);
                applied = self.opened.as_ref().map(|doc| {
                    let title = doc.title.clone();
                    doc.with(Theirs {
                        version,
                        title,
                        body,
                    })
                });
                open.view.reload();
            }
            match settled.refused {
                // The change is made again on the newer text.
                Some(refusal) if refusal.stale && self.opened.as_ref().is_some_and(|d| !d.app) => {
                    open.refused_at = open.version.load(Ordering::Relaxed);
                    open.margin.apply_again(settled.message);
                    open.view.reload();
                }
                Some(refusal) => open.problem = Some(refusal.why),
                None => {}
            }
            step |= open.waiting();
        }
        if let Some(doc) = applied {
            // Typed since the change was asked for: both stay. Else the change is one step to
            // undo.
            match (&mut open.editor, &mut self.opened) {
                (Some(editor), _) if editor.dirty => open.hold(doc),
                (editor, opened) => {
                    if let Some(editor) = editor {
                        editor.text.replace(&doc.body);
                    }
                    *opened = Some(doc);
                }
            }
        }
        if open.view.poll() {
            changed = true;
            if open.view.problem().is_some() {
                open.picking = false;
                open.margin.clear_box();
                open.menu = Default::default();
                let mut unsent = false;
                if let Some(editor) = &mut open.editor {
                    editor.text.menu_choice = Default::default();
                    unsent = !editor.app() && (editor.dirty || editor.titled);
                }
                if let Some(saving) = &open.saving {
                    unsent |= saving.again.is_some();
                }
                // What is not yet sent is still written from the text it was typed on.
                open.newer = None;
                if !unsent {
                    self.opened = None;
                }
            } else if let Some(data) = open.view.data()
                && let Ok(doc) = DocumentView::parse(data, &open.id, self.opened.as_ref())
            {
                open.tried = false;
                if let Some(doc) = doc {
                    if let Some(editor) = &open.editor
                        && editor.app() != doc.app
                    {
                        open.newer = None;
                        if editor.dirty || editor.titled || open.saving.is_some() {
                            open.problem = Some(
                                "The document format changed. Copy your edits before leaving."
                                    .into(),
                            );
                            return (true, false);
                        }
                        open.editor = None;
                    }
                    // Other words of a Markdown document are taken in, not put over the page's.
                    let other = self.opened.as_ref().is_some_and(|had| {
                        !had.app
                            && !doc.app
                            && (had.version < doc.version
                                || had.title != doc.title
                                || had.body != doc.body)
                    });
                    if other {
                        open.hold(doc);
                    } else {
                        open.read(&doc);
                        self.opened = Some(doc);
                    }
                }
            }
        }
        self.sync_frame();
        (changed, step)
    }

    #[cfg(test)]
    pub(crate) fn loading(&mut self) -> bool {
        self.open
            .iter_mut()
            .flat_map(Open::loads)
            .any(|load| load.pending())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn app_frame(&self) -> Option<&crate::pane::Frame> {
        self.open.as_ref()?.frame.as_ref()
    }

    /// The page an app document is running.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn app_page(&self) -> Option<&str> {
        Some(&self.app_frame()?.html)
    }

    /// As if `text` had just been typed over the document's.
    #[cfg(test)]
    pub(crate) fn edit_body_for_test(&mut self, text: &str) {
        let Some(open) = &mut self.open else { return };
        if let Some(editor) = &mut open.editor {
            editor.text.set_text(text);
            editor.dirty = true;
            open.typed = true;
        }
    }

    #[cfg(test)]
    pub(crate) fn edit_body_text_for_test(&self) -> String {
        let editor = self.open.as_ref().and_then(|o| o.editor.as_ref());
        editor.map_or_else(String::new, |e| e.text.markdown())
    }
}

impl DocumentView {
    /// The same page with a colleague's words.
    fn with(&self, theirs: Theirs) -> Self {
        Self {
            id: self.id.clone(),
            text: Text::read(&theirs.body, self.app),
            title: theirs.title,
            body: theirs.body,
            version: theirs.version,
            app: self.app,
            discipline: self.discipline.clone(),
            status: self.status.clone(),
            icon: self.icon.clone(),
            followers: self.followers,
        }
    }

    /// What a save wrote shows at once, before the page is read again.
    fn apply(&mut self, version: u64, title: Option<&str>, body: Option<&str>) {
        if let Some(title) = title {
            self.title = title.to_owned();
        }
        if let Some(body) = body {
            self.body = body.to_owned();
            if !self.app {
                self.text = Text::read(body, false);
            }
        }
        // A change of the header alone shows once the page is read again.
        if title.is_some() || body.is_some() {
            self.version = version.max(self.version);
        }
    }
}

impl Open {
    /// Takes a reading of the page as it stands, or the first; what is typed stays as it is.
    fn read(&mut self, doc: &DocumentView) {
        self.version.fetch_max(doc.version, Ordering::Relaxed);
        let titling = self.titling();
        if let Some(editor) = self.editor.as_mut().filter(|_| !titling) {
            editor.follow(doc);
        }
    }

    /// The write on its way was not made: what it held is still to be sent.
    fn unsent(&mut self) {
        let Some(saving) = self.saving.take() else {
            return;
        };
        if let Some(editor) = self.editor.as_mut().filter(|e| !e.app()) {
            editor.titled |= saving.title.is_some();
            editor.dirty |= saving.body.is_some();
        }
    }

    /// A title is on its way: the page's is not yet the newer one.
    fn titling(&self) -> bool {
        self.saving.as_ref().is_some_and(|s| s.title.is_some())
    }

    /// Something waits for everything typed to be accepted.
    fn waiting(&self) -> bool {
        self.after.is_some() || self.discipline.is_some() || self.margin.waits_for_save()
    }
}

impl State {
    /// Sends what was typed on leaving a Markdown document (Think.tsx unmount cleanup). Uses the
    /// current session so a reconnect on a new port still saves; skipped if the session changed.
    /// True when something was queued.
    pub(crate) fn leave_knowledge(&mut self) -> bool {
        if self.navigation.destination != Destination::Knowledge
            || !self.navigation.same_session(&self.status)
        {
            return false;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return false;
        };
        if doc.app {
            return false;
        }
        let (typed_title, typed_body) = typing::typed(open.editor.as_ref(), open.saving.as_ref());
        let since = open
            .editor
            .as_ref()
            .map_or((false, false), |e| (e.titled, e.dirty));
        // A Publish or a pick still waiting goes out too, after what was typed.
        let saving = open.saving.take();
        let mut then = serde_json::Map::new();
        if open.after == Some(After::Publish) && !saving.as_ref().is_some_and(|s| s.publishing) {
            then.insert("status".into(), "active".into());
        }
        if let Some(discipline) = open.discipline.take() {
            then.insert("discipline".into(), discipline);
        }
        let unsent = typed_title.is_some() || typed_body.is_some();
        if saving.is_none() && then.is_empty() && !unsent {
            return false;
        }
        let leave = Leave {
            id: open.id.clone(),
            version: open.version.load(Ordering::Relaxed),
            body: doc.body.clone(),
            typed_title,
            typed_body,
            since,
            saving,
            then,
            shared: Arc::clone(&open.version),
        };
        let save = navigation::dispatch(commands, session, leave);
        let queued = save.is_some();
        if open.margin.waits_for_save() && queued {
            self.after_save(save);
        }
        queued
    }

    /// The window closes and the process may end with it: what was typed goes out first.
    pub(crate) fn close_knowledge(&mut self) {
        /// Runs after everything queued before it.
        struct Last;
        impl Request for Last {
            type Output = ();
            fn run(self, _: &Client, _: &Session) -> navigation::Result<()> {
                Ok(())
            }
        }
        if !self.leave_knowledge() {
            return;
        }
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands)
            && let Some(done) = navigation::dispatch(commands, session, Last)
        {
            let _ = done.recv_timeout(Duration::from_secs(5));
        }
    }

    pub fn open_knowledge_document(&mut self, id: String, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        self.leave_knowledge();
        let wake = self.wake.clone();
        let wake = wake.unwrap_or_else(|| Arc::new(|| {}));
        let link = self.status.as_ref().ok().map(|s| s.link.clone());
        let p = &mut self.navigation.knowledge;
        p.opened = None;
        p.selected = Some(id.clone());
        // The old web view goes before the new one comes.
        p.open = None;
        p.open = link.map(|link| Open::new(id, &link, wake));
        tx.clear_text_selection();
    }

    /// Leaves the document, on the same screen.
    pub(crate) fn close_knowledge_panel(&mut self, tx: &mut Tx) {
        if self.navigation.knowledge.selected.is_none() {
            return;
        }
        self.leave_knowledge();
        let p = &mut self.navigation.knowledge;
        p.selected = None;
        p.opened = None;
        p.open = None;
        tx.clear_text_selection();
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
        let Ok(session) = &self.status else {
            return false;
        };
        let (mut read, mut step) = self.navigation.knowledge.poll_open(&session.link);
        if self.take_newer(tx) {
            read = true;
            step |= self
                .navigation
                .knowledge
                .open
                .as_ref()
                .is_some_and(Open::waiting);
        }
        if read {
            self.place_comments(tx);
        }
        if step {
            self.step_save();
        }
        self.decide_writing(tx);
        self.save_when_due(tx);
        read | writing::reader(self, tx)
    }

    /// Takes in a newer text, once no write of mine may be in it and nothing is being composed or
    /// dragged. What is mine and unsent stays, and is then sent on the new version.
    fn take_newer(&mut self, tx: &mut Tx) -> bool {
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return false;
        };
        if open.newer.is_none() || open.saving.is_some() || open.margin.applying() {
            return false;
        }
        if open
            .editor
            .as_ref()
            .is_some_and(|e| e.text.held_up() || e.title.is_composing())
        {
            tx.wake_after(HELD);
            return false;
        }
        let Some(newer) = open.newer.take().filter(|n| n.version >= doc.version) else {
            return false;
        };
        let base = doc.body.clone();
        crate::field::take_in(
            self,
            writing::text_field,
            writing::text_changed,
            tx,
            &base,
            &newer.body,
        );
        let p = &mut self.navigation.knowledge;
        let Some(open) = &mut p.open else {
            return false;
        };
        let words = match &mut open.editor {
            Some(editor) => {
                editor.follow(&newer);
                if editor.dirty || editor.titled {
                    editor.schedule(tx);
                }
                editor.text.markdown()
            }
            None => newer.text.editor.save(),
        };
        open.margin.carry(&words);
        open.version.fetch_max(newer.version, Ordering::Relaxed);
        p.opened = Some(newer);
        true
    }

    /// Finds the comments' words in the text as it stands, then where they are drawn.
    pub(super) fn place_comments(&mut self, tx: &mut Tx) {
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return;
        };
        if doc.app {
            return;
        }
        match &open.editor {
            Some(editor) => open.margin.follow_written(&editor.text),
            None => open.margin.follow_read(&doc.text),
        }
        margin::measure(self, tx);
    }

    /// Drafts open written, published documents read, unless the address asks to write. Decided
    /// once, when the document first comes.
    fn decide_writing(&mut self, tx: &mut Tx) {
        let asked = matches!(
            self.navigation.places.history.current().page,
            crate::route::Page::Document { edit: true, .. }
        );
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return;
        };
        if open.decided || doc.id != open.id {
            return;
        }
        open.decided = true;
        if asked || (doc.status.as_deref() == Some("proposed") && !doc.app) {
            self.edit_knowledge(tx);
        }
    }

    /// `✎ Edit`.
    pub(crate) fn edit_knowledge(&mut self, tx: &mut Tx) {
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return;
        };
        if open.editor.is_some() {
            return;
        }
        let mut editor = writing::Editor::new(doc);
        editor.text.menu_choice = std::mem::take(&mut open.menu);
        open.editor = Some(editor);
        if !doc.app && writing::untitled(doc) {
            writing::focus_title(tx);
        }
        p.sync_frame();
    }

    fn save_when_due(&mut self, tx: &mut Tx) {
        let Some(open) = self.navigation.knowledge.open.as_mut() else {
            return;
        };
        if let Some(saving) = &mut open.saving
            && saving.pending.is_none()
            && let Some(again) = &saving.again
        {
            let at = *saving.retry.get_or_insert(tx.clock() + AGAIN_AFTER);
            if tx.clock() < at {
                tx.wake_at(at);
                return;
            }
            saving.retry = None;
            saving.pending = self
                .status
                .as_ref()
                .ok()
                .zip(self.commands.as_ref())
                .and_then(|(session, commands)| {
                    navigation::dispatch(commands, session, again.clone())
                });
            if saving.pending.is_none() {
                tx.wake_after(Duration::from_secs_f64(AGAIN_AFTER));
            }
            return;
        }
        let Some(editor) = open.editor.as_mut() else {
            return;
        };
        match editor.due {
            Some(due)
                if tx.clock() >= due
                    && open.saving.is_none()
                    && open.newer.is_none()
                    && !open.margin.applying() =>
            {
                editor.turn(tx.clock());
                self.step_save();
            }
            Some(due) if tx.clock() < due => tx.wake_at(due),
            _ => {}
        }
    }

    /// Sends the next write if none is on its way; finishes what waits once everything typed is
    /// accepted.
    fn step_save(&mut self) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return;
        };
        if open.saving.is_some() || open.newer.is_some() || open.margin.applying() {
            return;
        }
        let app = doc.app;
        let (title, mut body) = open
            .editor
            .as_ref()
            .map_or((None, None), |e| e.diff(&doc.body));
        // A comment covers what it covers in the editor's own spelling of the text.
        if open.margin.waits_for_save() && body.is_none() && open.margin.spelled() != doc.body {
            body = Some(open.margin.spelled().to_owned());
        }
        let behind = open.version.load(Ordering::Relaxed) <= open.refused_at;
        let typed = title.is_some() || body.is_some();
        // An app's Publish sends its page and its state in one change; a Markdown document sends
        // its text first and sets status only once that is accepted.
        let publish_now = open.after == Some(After::Publish) && (app || (!typed && !behind));
        if !typed && !publish_now {
            if let Some(editor) = &mut open.editor {
                editor.due = None;
                editor.dirty = false;
            }
            if open.after == Some(After::Done) {
                if let Some(editor) = open.editor.take() {
                    open.menu = editor.text.menu_choice;
                }
                open.after = None;
                p.sync_frame();
            }
            if !behind {
                self.send_discipline();
                self.after_save(None);
            }
            return;
        }
        if let Some(editor) = &mut open.editor {
            editor.due = None;
            // What goes out now is the person's no longer to send, unless it fails.
            if !app {
                editor.titled &= title.is_none();
                editor.dirty &= body.is_none();
            }
        }
        let again = (typed && !app).then(|| Type {
            id: open.id.clone(),
            version: open.version.load(Ordering::Relaxed),
            title: title.clone(),
            body: body.clone(),
            key: Default::default(),
        });
        let session = self.status.as_ref().ok().zip(self.commands.as_ref());
        let pending = session.and_then(|(session, commands)| match &again {
            Some(write) => navigation::dispatch(commands, session, write.clone()),
            None => {
                let edit = writing::Edit {
                    base: Arc::clone(&open.version),
                    id: open.id.clone(),
                    title: title.clone(),
                    body: body.clone(),
                    publish: publish_now,
                };
                navigation::dispatch(commands, session, edit)
            }
        });
        if pending.is_none() {
            open.save_problem = Some(navigation::UNSENT.into());
            if again.is_none() {
                // The page's words are still unsent.
                if let Some(editor) = open.editor.as_mut().filter(|_| !app) {
                    editor.titled |= title.is_some();
                    editor.dirty |= body.is_some();
                }
                open.after = None;
                open.margin.save_failed();
                return;
            }
        }
        open.saving = Some(Saving {
            pending,
            title,
            body,
            publishing: publish_now,
            again,
            retry: None,
        });
    }

    fn done_document(&mut self) {
        if let Some(open) = &mut self.navigation.knowledge.open {
            open.after = Some(After::Done);
        }
        self.step_save();
    }

    /// `Publish`: what is written is saved first, and a save that fails publishes nothing.
    fn publish_document(&mut self) {
        if let Some(open) = &mut self.navigation.knowledge.open {
            open.after = Some(After::Publish);
        }
        self.step_save();
    }

    /// `ForPick`: saves the discipline on the document's version. Typing in a Markdown document
    /// is accepted first; an app's unsent page stays unsent.
    fn set_discipline(&mut self, discipline: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        open.discipline = Some(discipline);
        if self.navigation.knowledge.app_open() {
            self.send_discipline();
        } else {
            self.step_save();
        }
    }

    /// Sends the discipline picked, if one waits.
    fn send_discipline(&mut self) {
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        let Some(picked) = open.discipline.take() else {
            return;
        };
        let body = object([
            ("id", open.id.as_str().into()),
            ("version", open.version.load(Ordering::Relaxed).into()),
            ("discipline", picked.clone()),
        ]);
        let pending = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Write("edit_document", body))
            });
        match pending {
            Some(pending) => open
                .writes
                .push(HeaderWrite::Discipline(Some(pending), picked)),
            None => open.problem = Some(navigation::UNSENT.into()),
        }
    }

    fn follow_document(&mut self, body: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let pending = self
            .status
            .as_ref()
            .ok()
            .zip(self.commands.as_ref())
            .and_then(|(session, commands)| {
                navigation::dispatch(commands, session, Write("edit_user", body))
            });
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        match pending {
            Some(pending) => open.writes.push(HeaderWrite::Follow(Some(pending))),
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
        let url = crate::transport::address(url)?;
        let port = url.port_or_default();
        Some((url.secure, url.host, port))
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
                s.set_discipline(discipline);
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
fn actions(panel: &Panel, open: Option<&Open>, doc: &DocumentView) -> El {
    let t = theme();
    let me = open.and_then(|o| o.me.data());
    let mut actions = row().items_center().gap(t.sp_3);
    if !doc.app {
        actions = actions.children(open.and_then(|o| margin::toggle(&o.margin)));
    }
    let editing = panel.open.as_ref().is_some_and(|o| o.editor.is_some());
    if editing {
        let mode = if doc.app {
            "✎ Editing the page"
        } else {
            "✎ Editing"
        };
        actions = actions
            .child(page::doc_mode(mode))
            .child(controls::button("document-done", "Done").on_press(State::done_document));
    } else {
        if !doc.app
            && doc.published()
            && let Some(me) = me
        {
            actions = actions.child(follow_button(me, doc));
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
    }
    if !doc.published() {
        actions = actions.child(
            controls::accent("document-publish", "Publish").on_press(State::publish_document),
        );
    }
    // With too little room they run off the window's right edge, not over what is before them.
    row()
        .grow(1.)
        .child(el().grow(1.))
        .child(actions.key("document-actions"))
}

fn follow_button(me: &Value, doc: &DocumentView) -> El {
    let follow = me
        .get("follows")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .find(|f| {
            string(f, "objectId") == Some(&doc.id) && string(f, "event") == Some("document.changed")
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
    controls::button("document-follow", label)
        .checked(follow.is_some())
        .on_press(move |s: &mut State| s.follow_document(body.clone()))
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
fn detail(state: &State, id: &str) -> El {
    let t = theme();
    let panel = &state.navigation.knowledge;
    let open = panel.open.as_ref().filter(|o| o.id == id);
    let editor = open.and_then(|o| o.editor.as_ref());
    if let Some(open) = open
        && panel.opened.is_none()
        && let Some(why) = open.view.problem()
    {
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
        return page::detail(Some(head), [failed]);
    }
    let Some(doc) = panel.opened.as_ref().filter(|d| d.id == id) else {
        // What the old page shows while it reads: the chip, no title and an empty text.
        let head = page::detail_head([chip(marks::Chip::Quiet, "Document")]);
        let waiting = page::doc_page([
            el().mb(t.sp_3),
            doc::body("document-loading", 0, &doc::parse(""), open_link),
        ]);
        return page::detail(Some(head), [waiting]);
    };
    let problem = open
        .and_then(|o| {
            o.view
                .problem()
                .or(o.save_problem.as_deref())
                .or(o.problem.as_deref())
        })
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
    if let Some(open) = open
        && !doc.app
    {
        head.push(for_pick(open, doc));
    }
    head.push(actions(panel, open, doc));
    let head = page::detail_head(head);
    if doc.app {
        let app = if let Some(editor) = editor {
            writing::source(editor)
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
    let mut reach = 0.;
    let marks = open.map_or_else(Default::default, |o| o.margin.marks());
    let mut parts = if let Some(editor) = editor {
        let (body, height) = writing::body(state, editor, marks);
        reach = height;
        vec![
            writing::title(editor, doc.icon.as_deref()),
            margin::body(body),
        ]
    } else {
        let title = match &doc.icon {
            Some(icon) => format!("{icon} {}", doc.title),
            None => doc.title.clone(),
        };
        vec![
            page::page_title(&title).key("knowledge-doc-title"),
            margin::body(doc::copies(
                doc::commented(
                    &format!("document-body-{}", doc.id),
                    doc.text.rev,
                    &doc.text.blocks,
                    open_link,
                    &doc::Picks {
                        comments: &marks,
                        prefix: margin::READ,
                        over: <State as crate::field::Writes>::block,
                    },
                ),
                &doc.text.blocks,
            )),
        ]
    };
    let append = editor.is_some().then(writing::append_line);
    let mut dragging = false;
    if let Some(open) = open {
        let margin = margin::view(state, open);
        // The old margin is absolutely positioned. Its last card can extend into
        // the bottom padding of .detail-scroll.
        reach = reach.max(margin.reach - t.sp_6);
        let beside = page::doc_beside(
            parts,
            margin.grips,
            margin.column,
            (margin.over, margin.under_card),
            append,
        );
        parts = vec![beside, margin::page_marker()];
        dragging = open.margin.dragging();
    } else {
        parts.extend(append);
    }
    let mut page = page::doc_page(parts).selection_group(true).min_h(reach);
    if dragging {
        page = page.cursor(rune::Cursor::ResizeEw); // app.css .page--dragging
    }
    let page = margin::watch(page);
    let page = if open.is_some_and(|o| o.margin.typing()) {
        page::document_detail(page)
    } else {
        page::detail(None, [page])
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.)
        .on_key(writing::page_key)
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
        .children(editor.into_iter().flat_map(writing::tools))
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
            .child(detail(state, id)),
    )
}

#[cfg(test)]
#[path = "knowledge_tests.rs"]
pub(crate) mod page_tests;

#[cfg(test)]
#[path = "writing_tests.rs"]
mod writing_tests;
