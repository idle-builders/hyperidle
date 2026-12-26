#[path = "documents.rs"]
mod documents;
use crate::design::controls::{Css, button};
use crate::route::{Page, Route};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{Failure, object, post, string},
};
pub(crate) use documents::Editor as DocEditor;
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::{HashMap, HashSet};

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "Knowledge unavailable. Try again.";
const DENIED: &str = "Document unavailable.";
const UNEXPECTED: &str = "Unexpected knowledge response.";

const UNSUPPORTED_FORMAT: &str = "Unsupported document format.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Html,
    Other,
}

impl Format {
    fn parse(raw: &str) -> Self {
        match raw {
            "markdown" => Self::Markdown,
            "html" => Self::Html,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Html => "App",
            Self::Other => "Unsupported",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Document {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) parent: Option<String>,
    pub(crate) position: u64,
}

#[derive(Debug, PartialEq)]
pub struct DocLink {
    pub(crate) id: String,
    pub(crate) title: String,
}

#[derive(Debug, PartialEq)]
pub struct DocumentView {
    pub(crate) icon: Option<String>,
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) format: Format,
    pub(crate) version: u64,
    updated_by: String,
    author_name: Option<String>,
    pub(crate) scope_kind: String,
    pub(crate) scope_id: Option<String>,
    scope_name: Option<String>,
    pub(crate) discipline: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) slot: String,
    pub(crate) parent_kind: Option<String>,
    pub(crate) parent_id: Option<String>,
    pub(crate) position: u64,
    ancestors: Vec<DocLink>,
    pub(crate) children: Vec<DocLink>,
    pub(crate) siblings: Vec<(String, String, u64)>,
}

#[derive(Debug, PartialEq)]
pub enum OpenOutcome {
    Opened(DocumentView),
    Denied(String),
}

fn optional_string(value: &Value, field: &str) -> navigation::Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let s = v.as_str().ok_or(UNEXPECTED)?.trim();
            Ok((!s.is_empty()).then(|| s.to_owned()))
        }
    }
}

fn parse_doc_refs(
    value: &Value,
    field: &str,
    exclude_id: &str,
) -> navigation::Result<Vec<(String, String, u64)>> {
    let Some(raw) = value.get(field) else {
        return Ok(Vec::new());
    };
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for item in raw.as_array().ok_or(UNEXPECTED)? {
        let Some(id) = string(item, "id").map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if id != exclude_id && seen.insert(id) {
            let t = string(item, "title")
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let pos = item.get("position").and_then(Value::as_u64).unwrap_or(0);
            out.push((id.into(), t.unwrap_or("Untitled").into(), pos));
        }
    }
    Ok(out)
}

fn parse_links(value: &Value, field: &str, exclude_id: &str) -> navigation::Result<Vec<DocLink>> {
    Ok(parse_doc_refs(value, field, exclude_id)?
        .into_iter()
        .map(|(id, title, _)| DocLink { id, title })
        .collect())
}

impl DocumentView {
    pub(crate) fn parse(data: &Value, expected_id: &str) -> navigation::Result<Self> {
        let doc = data.get("document").ok_or(UNEXPECTED)?;
        let id = string(doc, "id")
            .map(str::trim)
            .filter(|id| *id == expected_id)
            .ok_or(UNEXPECTED)?;
        let title = string(doc, "title")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("Untitled")
            .to_owned();
        let body = string(doc, "body").ok_or(UNEXPECTED)?.to_owned();
        let format = Format::parse(string(doc, "format").ok_or(UNEXPECTED)?);
        let version = doc
            .get("version")
            .and_then(Value::as_u64)
            .filter(|&v| v >= 1)
            .ok_or(UNEXPECTED)?;
        let updated_by = string(doc, "updatedBy")
            .ok_or(UNEXPECTED)?
            .trim()
            .to_owned();
        let scope_kind = string(doc, "scopeKind")
            .filter(|s| matches!(*s, "factory" | "team" | "user"))
            .ok_or(UNEXPECTED)?
            .to_owned();
        let scope_id = optional_string(doc, "scopeId")?;
        let scope_name = optional_string(data, "scopeName")?;
        let discipline = optional_string(doc, "discipline")?;
        let status = optional_string(doc, "status")?;
        let slot = optional_string(doc, "slot")?.unwrap_or_else(|| "ordinary".into());
        let parent_kind = optional_string(doc, "parentKind")?;
        let parent_id = optional_string(doc, "parentId")?
            .filter(|pid| parent_kind.as_deref() != Some("document") || pid != id);
        let position = doc.get("position").and_then(Value::as_u64).unwrap_or(0);
        let ancestors = parse_links(data, "ancestors", id)?;
        let children = parse_links(data, "children", id)?;
        let siblings = parse_doc_refs(data, "siblings", id)?;
        Ok(Self {
            id: id.to_owned(),
            icon: optional_string(doc, "icon")?,
            title,
            body,
            format,
            version,
            updated_by,
            author_name: None,
            scope_kind,
            scope_id,
            scope_name,
            discipline,
            status,
            slot,
            parent_kind,
            parent_id,
            position,
            ancestors,
            children,
            siblings,
        })
    }

    fn visibility_label(&self) -> String {
        match &self.scope_name {
            Some(name) => format!("{name} ({})", self.scope_kind),
            None => match self.scope_kind.as_str() {
                "factory" => "Factory".into(),
                "team" => "Team name unavailable".into(),
                _ => "Private · user name unavailable".into(),
            },
        }
    }

    fn author_label(&self) -> &str {
        self.author_name
            .as_deref()
            .unwrap_or("Author name unavailable")
    }

    fn revision_label(&self) -> String {
        match self.status.as_deref() {
            Some("proposed") => format!("Revision: {} · Draft", self.version),
            Some("active") => format!("Revision: {} · Active", self.version),
            Some("stale") => format!("Revision: {} · Stale", self.version),
            Some("archived") => format!("Revision: {} · Archived", self.version),
            Some(other) => format!("Revision: {} · {other}", self.version),
            None => format!("Revision: {}", self.version),
        }
    }
}

/// The documents a document can be moved under.
pub struct List;

impl Request for List {
    type Output = Vec<Document>;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let body = object([("inTree", true.into())]);
        let data = post(client, &session.link, "/api/actions/search_documents", body)
            .map_err(|_| UNAVAILABLE)?;
        let rows = data.as_array().ok_or(UNEXPECTED)?;
        let mut seen = HashSet::new();
        let mut docs = Vec::new();
        for row in rows {
            let Some(id) = string(row, "id").map(str::trim).filter(|id| !id.is_empty()) else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            let parent_kind = optional_string(row, "parentKind")?;
            if !matches!(parent_kind.as_deref(), None | Some("document")) {
                continue;
            }
            let parent = if parent_kind.as_deref() == Some("document") {
                optional_string(row, "parentId")?.filter(|parent_id| parent_id != id)
            } else {
                None
            };
            let title = string(row, "title")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or("Untitled")
                .to_owned();
            let position = row.get("position").and_then(Value::as_u64).unwrap_or(0);
            docs.push(Document {
                id: id.to_owned(),
                title,
                parent,
                position,
            });
        }
        Ok(docs)
    }
}

pub struct Open(pub String);

impl Request for Open {
    type Output = OpenOutcome;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<OpenOutcome> {
        let id = self.0;
        match post(
            client,
            &session.link,
            "/api/actions/open_document",
            object([("id", id.as_str().into())]),
        ) {
            Ok(data) => {
                let mut doc = DocumentView::parse(&data, &id)?;
                let su = (doc.scope_kind == "user" && doc.scope_name.is_none())
                    .then(|| doc.scope_id.as_deref())
                    .flatten();
                let ids: Vec<_> = [doc.updated_by.as_str()].into_iter().chain(su).collect();
                let names = crate::reader::resolve_user_names(client, &session.link, &ids);
                doc.author_name = names.get(&doc.updated_by).cloned();
                doc.scope_name = doc.scope_name.or_else(|| names.get(su?).cloned());
                Ok(OpenOutcome::Opened(doc))
            }
            Err(Failure::Denied) => Ok(OpenOutcome::Denied(id)),
            Err(_) => Err(UNAVAILABLE),
        }
    }
}

fn ordered_tree(rows: &[Document]) -> Vec<(&Document, usize)> {
    let ids: HashSet<&str> = rows.iter().map(|d| d.id.as_str()).collect();
    let mut roots: Vec<&Document> = Vec::new();
    let mut children: HashMap<&str, Vec<&Document>> = HashMap::new();
    for doc in rows {
        match doc.parent.as_deref() {
            Some(parent) if ids.contains(parent) => {
                children.entry(parent).or_default().push(doc);
            }
            _ => roots.push(doc),
        }
    }
    let cmp = |a: &&Document, b: &&Document| {
        a.position
            .cmp(&b.position)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.id.cmp(&b.id))
    };
    roots.sort_by(cmp);
    for list in children.values_mut() {
        list.sort_by(cmp);
    }
    let mut out = Vec::with_capacity(rows.len());
    let mut visited = HashSet::with_capacity(rows.len());
    fn visit<'a>(
        doc: &'a Document,
        depth: usize,
        children: &HashMap<&'a str, Vec<&'a Document>>,
        visited: &mut HashSet<&'a str>,
        out: &mut Vec<(&'a Document, usize)>,
    ) {
        if !visited.insert(doc.id.as_str()) {
            return;
        }
        out.push((doc, depth));
        if let Some(kids) = children.get(doc.id.as_str()) {
            for kid in kids {
                visit(kid, depth + 1, children, visited, out);
            }
        }
    }
    for root in roots {
        visit(root, 0, &children, &mut visited, &mut out);
    }
    // Emit any cyclic component cleanly without hanging or dropping rows.
    let mut remaining: Vec<&Document> = rows
        .iter()
        .filter(|d| !visited.contains(d.id.as_str()))
        .collect();
    remaining.sort_by(cmp);
    for doc in remaining {
        visit(doc, 0, &children, &mut visited, &mut out);
    }
    out
}

#[cfg(target_os = "macos")]
enum PreviewWindow {
    Real(hyperidle_viewer::Window),
    #[cfg(test)]
    Test {
        closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
}

#[cfg(target_os = "macos")]
impl PreviewWindow {
    fn closed(&self) -> bool {
        match self {
            Self::Real(window) => window.closed(),
            #[cfg(test)]
            Self::Test { closed } => closed.load(std::sync::atomic::Ordering::SeqCst),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
impl Drop for PreviewWindow {
    fn drop(&mut self) {
        if let Self::Test { closed } = self {
            closed.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

#[cfg(target_os = "macos")]
struct Preview {
    doc_id: String,
    version: u64,
    window: PreviewWindow,
}

#[cfg(all(test, target_os = "macos"))]
type PreviewOpener = Box<dyn FnMut(&str) -> Option<PreviewWindow>>;

#[derive(Default)]
pub struct Panel {
    editor: documents::Editor,
    /// Drafts set aside, by the document each edits.
    drafts: std::collections::HashMap<String, documents::Editor>,
    #[cfg(target_os = "macos")]
    preview: Option<Preview>,
    #[cfg(target_os = "macos")]
    preview_notice: Option<&'static str>,
    #[cfg(all(test, target_os = "macos"))]
    preview_opener: Option<PreviewOpener>,
    seen: Option<(String, navigation::Pending<()>)>,
    seen_notice: Option<&'static str>,
    pub(crate) discussion: crate::discussion::Panel,
    pending: Option<Pending<Vec<Document>>>,
    list_again: navigation::Again<Vec<Document>>,
    doc_again: navigation::Again<OpenOutcome>,
    pub(crate) rows: Vec<Document>,
    pub(crate) opened: Option<DocumentView>,
    pub(crate) sharing: crate::sharing::Panel,
    opening: Option<Pending<OpenOutcome>>,
    pub(crate) selected: Option<String>,
    pub(crate) doc_notice: Option<&'static str>,
}

impl Panel {
    fn close_preview(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.preview = None;
            self.preview_notice = None;
        }
    }

    fn reconcile_preview(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let keep = self.preview.as_ref().is_some_and(|preview| {
                !preview.window.closed()
                    && self.opening.is_none()
                    && self.selected.as_deref() == Some(preview.doc_id.as_str())
                    && self.opened.as_ref().is_some_and(|doc| {
                        doc.id == preview.doc_id
                            && doc.version == preview.version
                            && doc.format == Format::Html
                    })
            });
            if self.preview.is_some() && !keep {
                self.close_preview();
                return true;
            }
        }
        false
    }

    /// Whether a document is being written: in the editor, with something typed.
    pub(crate) fn writing(&self) -> bool {
        self.editor.active && self.editor.typed
    }

    pub(crate) fn can_annotate(&self) -> bool {
        !self.editor.active
            && self.opened.as_ref().is_some_and(|doc| {
                doc.format == Format::Markdown
                    && !doc.body.is_empty()
                    && doc.status.as_deref() != Some("archived")
            })
    }
    pub(crate) fn reread_list(&mut self) {
        self.list_again.ask();
    }

    pub(crate) fn reread_document(&mut self) {
        self.doc_again.ask();
    }

    pub(crate) fn opened_id(&self) -> Option<&str> {
        self.opened.as_ref().map(|doc| doc.id.as_str())
    }

    #[cfg(test)]
    pub(crate) fn set_test_opened(&mut self, id: &str) {
        self.selected = Some(id.into());
        self.opened = Some(DocumentView {
            id: id.into(),
            icon: None,
            title: "Doc".into(),
            body: "Body".into(),
            format: Format::Markdown,
            version: 1,
            updated_by: "ada".into(),
            author_name: Some("Ada".into()),
            scope_kind: "factory".into(),
            scope_id: None,
            scope_name: None,
            discipline: None,
            status: Some("active".into()),
            slot: "ordinary".into(),
            parent_kind: None,
            parent_id: None,
            position: 0,
            ancestors: vec![],
            children: vec![],
            siblings: vec![],
        });
    }

    pub(crate) fn stash_drafts(&mut self) -> std::collections::HashMap<String, DocEditor> {
        self.park_draft();
        std::mem::take(&mut self.drafts)
    }

    pub(crate) fn restore_drafts(&mut self, drafts: std::collections::HashMap<String, DocEditor>) {
        self.drafts.extend(drafts);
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
    #[cfg(target_os = "macos")]
    fn open_html_preview(&mut self, id: &str, revision: u64, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        if p.opening.is_some() || p.selected.as_deref() != Some(id) {
            return;
        }
        let Some(body) = p
            .opened
            .as_ref()
            .filter(|doc| doc.id == id && doc.version == revision && doc.format == Format::Html)
            .map(|doc| doc.body.clone())
        else {
            return;
        };
        p.close_preview();
        #[cfg(test)]
        let window = match &mut p.preview_opener {
            Some(opener) => opener(&body),
            None => hyperidle_viewer::Window::open(&body).map(PreviewWindow::Real),
        };
        #[cfg(not(test))]
        let window = hyperidle_viewer::Window::open(&body).map(PreviewWindow::Real);
        if let Some(window) = window {
            p.preview = Some(Preview {
                doc_id: id.to_owned(),
                version: revision,
                window,
            });
        } else {
            p.preview_notice = Some("Couldn’t open the app preview.");
        }
    }

    pub fn mark_document_seen(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        if p.seen.is_some() {
            return;
        }
        let Some(doc_id) = p.opened.as_ref().map(|doc| doc.id.clone()) else {
            return;
        };
        p.seen_notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.seen = navigation::dispatch(
                commands,
                session,
                crate::seen::Mark("document", doc_id.clone()),
            )
            .map(|pending| (doc_id, pending));
        }
        if p.seen.is_none() {
            p.seen_notice = Some(crate::seen::ERROR);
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
        self.navigation.marked_open = None;
        let p = &mut self.navigation.knowledge;
        p.park_draft();
        p.sharing = crate::sharing::Panel::default();
        p.seen = None;
        p.seen_notice = None;
        p.discussion.leave();
        p.opening = None;
        p.close_preview();
        p.opened = None;
        p.doc_notice = None;
        p.doc_again = Default::default();
        p.selected = Some(id.clone());
        tx.clear_text_selection();
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.opening = navigation::dispatch(commands, session, Open(id));
        }
        if p.opening.is_none() {
            p.doc_notice = Some(UNAVAILABLE);
            tx.focus("knowledge-doc-retry", false);
        } else {
            tx.focus("knowledge-close-doc", false);
        }
    }

    pub fn close_knowledge_document(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if matches!(
            self.navigation.places.history.current().page,
            Page::Document { .. }
        ) {
            self.leave_to(Page::Knowledge.into(), tx);
        } else {
            self.close_knowledge_panel(tx);
        }
    }

    /// Back from a document to the list, on the same screen.
    pub(crate) fn close_knowledge_panel(&mut self, tx: &mut Tx) {
        let p = &mut self.navigation.knowledge;
        if p.selected.is_none() {
            return;
        }
        p.selected = None;
        p.park_draft();
        p.sharing = crate::sharing::Panel::default();
        p.seen = None;
        p.seen_notice = None;
        p.discussion.leave();
        p.opening = None;
        p.close_preview();
        p.opened = None;
        p.doc_notice = None;
        tx.clear_text_selection();
        tx.focus("knowledge-back", false);
    }

    /// Reads the documents this one can be moved under, unless that was done.
    pub(crate) fn load_knowledge_list(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::Knowledge {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.knowledge;
        if p.rows.is_empty()
            && p.pending.is_none()
            && let (Ok(session), Some(commands)) = (&self.status, &self.commands)
        {
            p.pending = navigation::dispatch(commands, session, List);
        }
    }

    pub(crate) fn deny_knowledge_document(&mut self, id: &str, tx: &mut Tx) {
        let p = &mut self.navigation.knowledge;
        if p.selected.as_deref() == Some(id) || p.opened_id() == Some(id) {
            p.drop_denied_document(id, tx);
        }
    }

    /// What changed elsewhere, taken in without moving. A draft being written or a save under way
    /// puts the re-read off. A read that fails leaves what is shown.
    fn reread_knowledge(&mut self, tx: &mut Tx) -> bool {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let p = &mut self.navigation.knowledge;
        let saving = p.editor.active || p.sharing.saving() || p.discussion.pending();
        let mut changed = false;
        if p.pending.is_none()
            && !saving
            && let Some(Ok(rows)) = p.list_again.poll(commands, session, || List)
        {
            changed = rows != p.rows;
            p.rows = rows;
        }
        if p.opening.is_some() || saving || p.seen.is_some() {
            return changed;
        }
        let Some(id) = p.opened.as_ref().map(|d| d.id.clone()) else {
            return changed;
        };
        match p.doc_again.poll(commands, session, || Open(id.clone())) {
            Some(Ok(OpenOutcome::Opened(doc))) if doc.id == id => {
                if p.opened.as_ref() != Some(&doc) {
                    if let Some(old) = &p.opened {
                        p.sharing.refresh(old, &doc);
                    }
                    p.sync_saved_document(&doc);
                    p.opened = Some(doc);
                    changed = true;
                }
            }
            Some(Ok(OpenOutcome::Denied(gone))) if gone == id => {
                p.drop_denied_document(&gone, tx);
                changed = true;
            }
            _ => {}
        }
        changed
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
        // Before any write settles: a re-read started before it must not overwrite its result.
        let p = &mut self.navigation.knowledge;
        let saving = p.editor.active || p.sharing.saving() || p.discussion.pending();
        if p.pending.is_some() || saving {
            p.list_again.put_off();
        }
        if p.opening.is_some() || saving || p.seen.is_some() {
            p.doc_again.put_off();
        }
        let mut changed =
            self.poll_discussion(tx) | documents::poll(self, tx) | self.poll_sharing(tx);
        let p = &mut self.navigation.knowledge;
        changed |= crate::seen::poll(
            &mut p.seen,
            |id| {
                p.opened.as_ref().is_some_and(|d| d.id == *id)
                    && p.selected.as_deref() == Some(id.as_str())
            },
            &mut p.seen_notice,
        );
        if let Some(result) = Pending::poll(&mut p.opening, UNAVAILABLE) {
            match result {
                Ok(OpenOutcome::Opened(doc)) => {
                    let p = &mut self.navigation.knowledge;
                    if p.selected.as_deref() == Some(doc.id.as_str()) {
                        p.sync_saved_document(&doc);
                        p.sharing.opened(&doc);
                        p.opened = Some(doc);
                        p.doc_notice = None;
                        tx.clear_text_selection();
                        tx.focus("knowledge-close-doc", false);
                    }
                }
                Ok(OpenOutcome::Denied(id)) => {
                    if p.selected.as_deref() == Some(id.as_str()) {
                        p.drop_denied_document(&id, tx);
                    }
                }
                Err(message) => {
                    let p = &mut self.navigation.knowledge;
                    p.close_preview();
                    p.opened = None;
                    p.doc_notice = Some(message);
                    if p.selected.is_some() {
                        tx.focus("knowledge-doc-retry", false);
                    } else {
                        tx.focus("knowledge-back", false);
                    }
                }
            }
            changed = true;
        }
        changed |= self.reread_knowledge(tx);
        changed |= self.navigation.knowledge.reconcile_preview();
        let p = &mut self.navigation.knowledge;
        // A failed read leaves no document to move under, as before the first answer.
        if let Some(result) = Pending::poll(&mut p.pending, UNAVAILABLE) {
            if let Ok(rows) = result {
                p.rows = rows;
            }
            changed = true;
        }
        changed
    }
}

fn icon_title(icon: &Option<String>, title: &str) -> String {
    icon.as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map_or_else(|| title.to_owned(), |v| format!("{v} {title}"))
}

fn detail_view(panel: &Panel) -> El {
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let mut detail = col().key("knowledge-detail-body").gap(8.).w_full().child(
        button("knowledge-close-doc", "Close document").on_press(State::close_knowledge_document),
    );
    if panel.opened.is_some() {
        detail = detail.child(
            button("document-mark-seen", "Mark seen")
                .aria_off(panel.seen.is_some())
                .press_on_return()
                .on_press(State::mark_document_seen),
        );
        if let Some(notice) = panel.seen_notice {
            detail = detail.child(text(notice).key("document-seen-notice").color(muted).wrap());
        }
    }
    if panel.opening.is_some() {
        return detail.child(
            text("Loading document…")
                .key("knowledge-doc-loading")
                .color(muted),
        );
    }
    if let Some(message) = panel.doc_notice {
        detail = detail.child(text(message).key("knowledge-doc-error").color(muted).wrap());
        if let Some(id) = panel.selected.clone() {
            detail = detail.child(button("knowledge-doc-retry", "Retry").on_press(
                move |s: &mut State, tx: &mut Tx| s.open_knowledge_document(id.clone(), tx),
            ));
        }
        return detail;
    }
    let Some(doc) = &panel.opened else {
        return detail;
    };
    let commentable = panel.can_annotate();
    detail = detail.child(crate::discussion::document(
        &panel.discussion,
        &doc.id,
        commentable,
    ));
    if !doc.ancestors.is_empty() {
        let mut crumbs = col().key("knowledge-ancestors").gap(4.).w_full().child(
            text("Path")
                .key("knowledge-ancestors-label")
                .font(TextStyle::new(12., 600.))
                .color(muted),
        );
        for (depth, ancestor) in doc.ancestors.iter().enumerate() {
            let id = ancestor.id.clone();
            let mut line = row().key(format!("ancestor-row-{}", ancestor.id)).w_full();
            if depth > 0 {
                line = line.child(
                    el().key(format!("ancestor-indent-{}", ancestor.id))
                        .w((depth.min(6) as f32) * 10.),
                );
            }
            crumbs = crumbs.child(line.child(
                button(format!("ancestor-{}", ancestor.id), &ancestor.title).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        s.go(Route::document(&id), tx);
                    },
                ),
            ));
        }
        detail = detail.child(crumbs);
    }
    detail = detail
        .child(
            text(icon_title(&doc.icon, &doc.title))
                .key("knowledge-doc-title")
                .font(TextStyle::new(17., 650.))
                .color(ink)
                .wrap(),
        )
        .child(
            text(format!("Author: {}", doc.author_label()))
                .key("knowledge-doc-author")
                .color(muted)
                .wrap(),
        )
        .child(
            text(format!("Visibility: {}", doc.visibility_label()))
                .key("knowledge-doc-visibility")
                .color(muted)
                .wrap(),
        )
        .child(
            text(format!(
                "Discipline: {}",
                doc.discipline.as_deref().unwrap_or("Everyone")
            ))
            .key("knowledge-doc-discipline")
            .color(muted)
            .wrap(),
        )
        .child(
            text(doc.revision_label())
                .key("knowledge-doc-revision")
                .color(muted)
                .wrap(),
        )
        .child(
            text(format!("Format: {}", doc.format.label()))
                .key("knowledge-doc-format")
                .color(muted)
                .wrap(),
        );
    if doc.format == Format::Markdown {
        detail = detail.child(crate::sharing::view(panel));
    }
    match doc.format {
        Format::Markdown => {
            if doc.body.is_empty() {
                detail = detail.child(
                    text("Empty document")
                        .key("knowledge-doc-empty")
                        .color(muted),
                );
            } else {
                let body = text(doc.body.clone())
                    .key(format!("document-body-{}", doc.id))
                    .select_text()
                    .color(ink)
                    .wrap();
                detail = detail.child(if commentable {
                    crate::discussion::ranges::annotate(body, doc, &panel.discussion)
                } else {
                    body
                });
            }
        }
        Format::Html => {
            #[cfg(target_os = "macos")]
            {
                let id = doc.id.clone();
                let revision = doc.version;
                detail = detail
                    .child(
                        button(format!("document-preview-{id}"), "Open app preview").on_press(
                            move |s: &mut State, tx: &mut Tx| {
                                s.open_html_preview(&id, revision, tx);
                            },
                        ),
                    )
                    .child(
                        text("Opens in a separate window with network and microphone access blocked.")
                            .wrap()
                            .color(muted),
                    );
                if let Some(notice) = panel.preview_notice {
                    detail = detail.child(
                        text(notice)
                            .key("document-preview-notice")
                            .color(muted)
                            .wrap(),
                    );
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                detail = detail.child(text("App previews require macOS."));
            }
        }
        Format::Other => {
            detail = detail.child(
                text(UNSUPPORTED_FORMAT)
                    .key(format!("document-refusal-{}", doc.id))
                    .color(muted)
                    .wrap(),
            );
        }
    }
    if !doc.children.is_empty() {
        let mut kids = col().key("knowledge-children").gap(6.).w_full().child(
            text("Sub-documents")
                .key("knowledge-children-label")
                .font(TextStyle::new(13., 600.))
                .color(muted),
        );
        for child in &doc.children {
            let id = child.id.clone();
            kids = kids.child(
                button(format!("child-{}", child.id), &child.title).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        s.go(Route::document(&id), tx);
                    },
                ),
            );
        }
        detail = detail.child(kids);
    }
    detail
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.knowledge;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let doc_open = panel.selected.is_some() || panel.opened.is_some();
    let mut page = base
        .on_key_preview(|s: &mut State, event, tx| {
            if matches!(event.key, Key::Escape)
                && event.mods == Mods::default()
                && !s.navigation.knowledge.editor.active
                && !s.navigation.knowledge.sharing.preediting()
            {
                if s.navigation.knowledge.selected.is_some()
                    || s.navigation.knowledge.opened.is_some()
                {
                    if !s.navigation.knowledge.sharing.close_picker(tx) {
                        s.close_knowledge_document(tx);
                    }
                } else {
                    s.close_screen(tx);
                }
                true
            } else {
                false
            }
        })
        .child(button("knowledge-back", "Back").on_press(State::close_screen))
        .child(
            text("Knowledge")
                .key("knowledge-heading")
                .font(TextStyle::new(19., 650.))
                .color(ink),
        );
    if panel
        .opened
        .as_ref()
        .is_some_and(|d| d.format == Format::Markdown)
    {
        page = page.child(
            button("document-edit", "Edit Markdown")
                .on_press(|s: &mut State, tx: &mut Tx| s.edit_knowledge(tx)),
        );
    }
    page = page.child(documents::view(panel));
    if doc_open {
        page = page.child(
            col()
                .key("knowledge-detail-pane")
                .grow(1.)
                .shrink()
                .w_full()
                .scroll(ScrollSpec::default())
                .child(detail_view(panel)),
        );
    } else if let Some(message) = panel.doc_notice {
        page = page.child(
            text(message)
                .key("knowledge-doc-notice")
                .color(muted)
                .wrap(),
        );
    }
    page
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, Status},
        local::Connection,
    };
    use rune::{Env, Ime, KeyEvent, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
        sync::mpsc::{self, Sender},
        thread,
    };

    const REAL_SEARCH_RESPONSE: &str = r##"{
        "ok": true,
        "data": [
            {
                "id": "3a78fa2d-7bb5-4ff8-b9c2-0ca327990104",
                "scopeKind": "team",
                "scopeId": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
                "title": "Checklist",
                "body": "Check billing date",
                "format": "markdown",
                "status": "proposed",
                "version": 1,
                "slot": "ordinary",
                "parentKind": "document",
                "parentId": "640eefd2-ae00-4d53-b087-f9b373020868",
                "position": 0,
                "updatedBy": "20c0b9ec-457b-4965-93fc-ce57b78a2a22",
                "discipline": null,
                "as": "document"
            },
            {
                "id": "640eefd2-ae00-4d53-b087-f9b373020868",
                "scopeKind": "team",
                "scopeId": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
                "title": "Welcome",
                "body": "# Hello Studio",
                "format": "markdown",
                "status": "proposed",
                "version": 1,
                "slot": "ordinary",
                "parentKind": null,
                "parentId": null,
                "position": 0,
                "updatedBy": "20c0b9ec-457b-4965-93fc-ce57b78a2a22",
                "discipline": null,
                "as": "document"
            }
        ]
    }"##;

    const REAL_OPEN_RESPONSE: &str = r##"{
        "ok": true,
        "data": {
            "document": {
                "id": "3a78fa2d-7bb5-4ff8-b9c2-0ca327990104",
                "scopeKind": "team",
                "scopeId": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
                "title": "Checklist",
                "body": "Check billing date",
                "format": "markdown",
                "status": "proposed",
                "version": 1,
                "slot": "ordinary",
                "parentKind": "document",
                "parentId": "640eefd2-ae00-4d53-b087-f9b373020868",
                "position": 0,
                "updatedBy": "20c0b9ec-457b-4965-93fc-ce57b78a2a22",
                "discipline": null,
                "as": "document"
            },
            "ancestors": [
                {
                    "id": "640eefd2-ae00-4d53-b087-f9b373020868",
                    "scopeKind": "team",
                    "scopeId": "team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
                    "title": "Welcome",
                    "body": "# Hello Studio",
                    "format": "markdown",
                    "status": "proposed",
                    "version": 1,
                    "slot": "ordinary",
                    "parentKind": null,
                    "parentId": null,
                    "position": 0,
                    "updatedBy": "20c0b9ec-457b-4965-93fc-ce57b78a2a22",
                    "discipline": null,
                    "as": "document"
                }
            ],
            "children": [],
            "siblings": [],
            "scopeName": "Harbor Studio",
            "followers": 0
        }
    }"##;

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
            messages: Default::default(),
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
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            delivery: None,
            updates: None,
            live: None,
            sidebar: None,
            wake: None,
            pane: None,
            moment: None,
        }
    }

    pub(crate) fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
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

    #[test]
    fn real_contracts_tree_order_markdown_html_and_metadata() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let q = r#"{"ids":["u1","u2"],"limit":2}"#;
            let u = r#"{"ok":true,"data":[{"id":"u1","name":"Ada"},{"id":"u2","name":"Mira"}]}"#;
            let p1 = r#"{"ok":true,"data":{"document":{"id":"p1","title":"N","body":"Body","format":"markdown","status":"active","version":1,"updatedBy":"u1","scopeKind":"user","scopeId":"u2"},"ancestors":[],"children":[],"scopeName":null}}"#;
            let p2 = r#"{"ok":true,"data":{"document":{"id":"p2","title":"N","body":"Kept","format":"markdown","status":"active","version":1,"updatedBy":"u1","scopeKind":"user","scopeId":"u2"},"ancestors":[],"children":[],"scopeName":null}}"#;
            for (path, expected_body, status, response) in [
                (
                    "search_documents",
                    r#"{"inTree":true}"#,
                    "200 OK",
                    REAL_SEARCH_RESPONSE,
                ),
                (
                    "search_documents",
                    r#"{"inTree":true}"#,
                    "200 OK",
                    r#"{"ok":true,"data":[
                        {"id":"art","title":"Thread Artifact","parentKind":"thread","parentId":"t1","position":0,"format":"markdown","as":"artifact"},
                        {"id":"d","title":"Hello","parentKind":null,"parentId":null,"position":0,"format":"markdown"},
                        {"id":"d","title":"Dup","parentKind":null,"parentId":null,"position":0,"format":"markdown"}
                    ]}"#,
                ),
                (
                    "open_document",
                    r#"{"id":"3a78fa2d-7bb5-4ff8-b9c2-0ca327990104"}"#,
                    "200 OK",
                    REAL_OPEN_RESPONSE,
                ),
                (
                    "search_users",
                    r#"{"ids":["20c0b9ec-457b-4965-93fc-ce57b78a2a22"],"limit":1}"#,
                    "200 OK",
                    r#"{"ok":true,"data":[{"id":"20c0b9ec-457b-4965-93fc-ce57b78a2a22","name":"Ada"}]}"#,
                ),
                (
                    "open_document",
                    r#"{"id":"html-doc"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"document":{"id":"html-doc","title":"App","body":"<script>alert(1)</script>","format":"html","version":3,"updatedBy":"ada","scopeKind":"factory","scopeId":null,"discipline":"Design","status":"active"},"ancestors":[],"children":[{"id":"sub","title":"Sub"}],"scopeName":"Factory"}}"#,
                ),
                (
                    "search_users",
                    r#"{"ids":["ada"],"limit":1}"#,
                    "200 OK",
                    r#"{"ok":true,"data":[]}"#,
                ),
                ("open_document", r#"{"id":"p1"}"#, "200 OK", p1),
                ("search_users", q, "200 OK", u),
                ("open_document", r#"{"id":"p2"}"#, "200 OK", p2),
                ("search_users", q, "500 Err", "err"),
                (
                    "open_document",
                    r#"{"id":"wrong-id"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"document":{"id":"other","title":"Other","body":"x","format":"markdown","version":1,"updatedBy":"ada","scopeKind":"factory","scopeId":null}}}"#,
                ),
                (
                    "open_document",
                    r#"{"id":"secret-doc"}"#,
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"not_found","message":"Document secret-doc not found"}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.starts_with(&format!("POST /api/actions/{path} ")));
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                assert!(req.ends_with(expected_body), "{req}");
                write_http(&mut stream, status, response);
            }
        });

        let client = no_proxy_client();
        let rows = List.run(&client, &session).unwrap();
        // Real server returns Checklist before Welcome; tree traversal puts Welcome (0) before Checklist (1).
        let tree = ordered_tree(&rows);
        assert_eq!(
            tree.iter()
                .map(|(d, depth)| (d.title.as_str(), *depth))
                .collect::<Vec<_>>(),
            vec![("Welcome", 0), ("Checklist", 1)]
        );

        // Non-document parentKind artifacts and duplicate IDs are skipped.
        let filtered = List.run(&client, &session).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "d");

        // Real open_document payload decodes author, scopeName/scopeKind/scopeId, discipline, integer version, ancestors.
        let OpenOutcome::Opened(doc) = Open("3a78fa2d-7bb5-4ff8-b9c2-0ca327990104".into())
            .run(&client, &session)
            .unwrap()
        else {
            panic!("expected opened document");
        };
        assert_eq!(doc.title, "Checklist");
        assert_eq!(doc.author_label(), "Ada");
        assert_eq!(doc.body, "Check billing date");
        assert_eq!(doc.format, Format::Markdown);
        assert_eq!(doc.version, 1);
        assert_eq!(doc.updated_by, "20c0b9ec-457b-4965-93fc-ce57b78a2a22");
        assert_eq!(doc.visibility_label(), "Harbor Studio (team)");
        assert_eq!(doc.discipline, None);
        assert_eq!(doc.revision_label(), "Revision: 1 · Draft");
        assert_eq!(
            doc.ancestors,
            vec![DocLink {
                id: "640eefd2-ae00-4d53-b087-f9b373020868".into(),
                title: "Welcome".into(),
            }]
        );

        // HTML document decodes with Format::Html, nullable factory scopeId, discipline, children.
        let OpenOutcome::Opened(html) = Open("html-doc".into()).run(&client, &session).unwrap()
        else {
            panic!("expected html doc");
        };
        assert_eq!(html.format, Format::Html);
        assert_eq!(html.author_label(), "Author name unavailable");
        assert_eq!(html.visibility_label(), "Factory (factory)");
        assert_eq!(html.discipline.as_deref(), Some("Design"));
        assert_eq!(html.revision_label(), "Revision: 3 · Active");
        assert_eq!(
            html.children,
            vec![DocLink {
                id: "sub".into(),
                title: "Sub".into(),
            }]
        );

        let open = |id: &str| match Open(id.into()).run(&client, &session).unwrap() {
            OpenOutcome::Opened(d) => d,
            _ => panic!(),
        };
        let (p1, p2) = (open("p1"), open("p2"));
        assert_eq!(p2.body, "Kept");
        let mut with_icon = doc;
        with_icon.icon = Some("🌱".into());
        let tx = mpsc::channel().0;
        let mut st = state_with(PathBuf::new(), Ok(session.clone()), tx, Default::default());
        st.navigation.destination = Destination::Knowledge;
        let mut rt = Runtime::new(st, crate::view, (720., 580.), Env::new(false, 2.));
        let fa = "Author: Author name unavailable";
        let fv = "Visibility: Private · user name unavailable";
        for (d, wt, wa, wv) in [
            (
                with_icon,
                "🌱 Checklist",
                "Author: Ada",
                "Visibility: Harbor Studio (team)",
            ),
            (p1, "N", "Author: Ada", "Visibility: Mira (user)"),
            (p2, "N", fa, fv),
        ] {
            rt.update(|s, _| {
                let k = &mut s.navigation.knowledge;
                (k.selected, k.opened) = (Some(d.id.clone()), Some(d));
            });
            rt.frame(1. / 60.);
            let elements = rt.elements();
            let title = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("knowledge-doc-title"))
                .and_then(|e| e.text.as_deref());
            assert_eq!(title, Some(wt));
            let t: Vec<_> = elements.into_iter().filter_map(|e| e.text).collect();
            assert!(t.iter().any(|x| x == wa) && t.iter().any(|x| x == wv));
            assert!(!t.iter().any(|x| x.contains("u1") || x.contains("u2")));
        }

        // Mismatched document id is rejected.
        assert_eq!(
            Open("wrong-id".into()).run(&client, &session),
            Err(UNEXPECTED)
        );

        // 422 not_found decodes as Denied.
        assert_eq!(
            Open("secret-doc".into()).run(&client, &session),
            Ok(OpenOutcome::Denied("secret-doc".into()))
        );
        server.join().unwrap();
    }

    #[test]
    fn a_documents_icon_stands_before_its_title() {
        assert_eq!(icon_title(&Some("🌱".into()), "Notes"), "🌱 Notes");
        assert_eq!(icon_title(&Some("   ".into()), "Notes"), "Notes");
        assert_eq!(icon_title(&None, "Notes"), "Notes");
    }

    #[test]
    fn ordered_tree_handles_orphans_and_cycles_without_misindenting() {
        let orphan = vec![Document {
            id: "c".into(),
            title: "Orphan".into(),
            parent: Some("missing-parent".into()),
            position: 0,
        }];
        let tree = ordered_tree(&orphan);
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].1, 0);

        let cyclic = vec![
            Document {
                id: "b".into(),
                title: "B".into(),
                parent: Some("a".into()),
                position: 0,
            },
            Document {
                id: "a".into(),
                title: "A".into(),
                parent: Some("b".into()),
                position: 0,
            },
        ];
        let tree = ordered_tree(&cyclic);
        assert_eq!(
            tree.iter()
                .map(|(d, depth)| (d.id.as_str(), *depth))
                .collect::<Vec<_>>(),
            vec![("a", 0), ("b", 1)]
        );
    }

    #[test]
    fn stale_replies_denied_clears_html_preview_and_keyboard_navigation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for response in [
                ("200 OK", REAL_SEARCH_RESPONSE),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"document":{"id":"640eefd2-ae00-4d53-b087-f9b373020868","title":"Welcome","body":"<script>alert(1)</script>","format":"markdown","status":"active","version":2,"updatedBy":"ada","scopeKind":"team","scopeId":"team-1","discipline":"Ops"},"ancestors":[],"children":[{"id":"3a78fa2d-7bb5-4ff8-b9c2-0ca327990104","title":"Checklist"}],"scopeName":"Harbor Studio"}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":[{"id":"ada","name":"Ada"}]}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"document":{"id":"3a78fa2d-7bb5-4ff8-b9c2-0ca327990104","title":"Checklist","body":"<html><body><script>evil()</script></body></html>","format":"html","status":"proposed","version":4,"updatedBy":"mira","scopeKind":"factory","scopeId":null,"discipline":null},"ancestors":[{"id":"640eefd2-ae00-4d53-b087-f9b373020868","title":"Welcome"}],"children":[],"scopeName":"Factory"}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":[{"id":"mira","name":"Mira"}]}"#,
                ),
                (
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"not_found","message":"Document not found"}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, response.0, response.1);
            }
        });

        let (commands, jobs) = mpsc::channel();
        let s = session("w", "u", port);
        let client = no_proxy_client();
        let state = state_with(PathBuf::new(), Ok(s.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-back"));
        let Command::Screen(_, list_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        list_job(&client, &s, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);

        // Rapid open A then B: stale A reply is cancelled and never overwrites B.
        rt.update(|s, tx| {
            s.open_knowledge_document("3a78fa2d-7bb5-4ff8-b9c2-0ca327990104".into(), tx);
            s.open_knowledge_document("640eefd2-ae00-4d53-b087-f9b373020868".into(), tx);
        });
        let Command::Screen(_, stale_open) = jobs.recv().unwrap() else {
            panic!()
        };
        let Command::Screen(_, current_open) = jobs.recv().unwrap() else {
            panic!()
        };
        // Stale job sees cancelled token and does not even hit the server.
        stale_open(&client, &s, &|| true);
        rt.update(|s, tx| assert!(!s.poll_screen(tx)));

        // Current job opens Welcome (markdown source literal, focus moves to close-doc, child link shown).
        current_open(&client, &s, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-close-doc"));
        let elements = rt.elements();
        let close_btn = elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("knowledge-close-doc"))
            .unwrap()
            .rect;
        let body_el = elements
            .iter()
            .find(|e| {
                !e.exiting
                    && e.key.as_deref()
                        == Some("document-body-640eefd2-ae00-4d53-b087-f9b373020868")
            })
            .unwrap()
            .rect;
        assert!(
            close_btn[0] + close_btn[2] <= 720.
                && body_el[2] >= 200.
                && body_el[0] + body_el[2] <= 720.,
            "page layout broken: close={close_btn:?} body={body_el:?}"
        );
        assert!(elements.iter().any(|e| {
            !e.exiting && e.key.as_deref() == Some("child-3a78fa2d-7bb5-4ff8-b9c2-0ca327990104")
        }));

        // Opening HTML document via keyboard Space offers an isolated preview, never document-body.
        rt.update(|_, tx| tx.focus("child-3a78fa2d-7bb5-4ff8-b9c2-0ca327990104", false));
        rt.frame(1. / 60.);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("child-3a78fa2d-7bb5-4ff8-b9c2-0ca327990104")
        );
        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(1. / 60.);
        let Command::Screen(_, html_open) = jobs.try_recv().unwrap() else {
            panic!()
        };
        html_open(&client, &s, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.elements().iter().any(|e| {
            !e.exiting
                && e.key.as_deref() == Some("document-preview-3a78fa2d-7bb5-4ff8-b9c2-0ca327990104")
        }));
        assert!(!rt.elements().iter().any(|e| {
            !e.exiting
                && e.key.as_deref() == Some("document-body-3a78fa2d-7bb5-4ff8-b9c2-0ca327990104")
        }));
        assert!(rt.elements().iter().any(|e| {
            !e.exiting && e.key.as_deref() == Some("ancestor-640eefd2-ae00-4d53-b087-f9b373020868")
        }));

        // Active IME preedit blocks Escape from closing document or screen.
        let markdown = DocumentView::parse(
            crate::local::json(REAL_OPEN_RESPONSE)
                .unwrap()
                .get("data")
                .unwrap(),
            "3a78fa2d-7bb5-4ff8-b9c2-0ca327990104",
        )
        .unwrap();
        rt.update(|s, tx| {
            let p = &mut s.navigation.knowledge;
            p.sharing.opened(&markdown);
            p.selected = Some(markdown.id.clone());
            p.opened = Some(markdown);
            tx.focus("document-title-edit", false);
        });
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.knowledge.opened.is_some());
        rt.ime(Ime::Commit("あ".into()));
        rt.frame(1. / 60.);

        // Escape with document open closes the document.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Knowledge);
        assert!(rt.state.navigation.knowledge.opened.is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-back"));

        // Denied open clears opened/selected, removes denied doc from rows, and restores valid focus.
        rt.update(|s, tx| {
            s.open_knowledge_document("3a78fa2d-7bb5-4ff8-b9c2-0ca327990104".into(), tx);
        });
        let Command::Screen(_, denied_open) = jobs.recv().unwrap() else {
            panic!()
        };
        denied_open(&client, &s, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.knowledge.opened.is_none());
        assert!(rt.state.navigation.knowledge.selected.is_none());
        assert_eq!(rt.state.navigation.knowledge.doc_notice, Some(DENIED));
        assert!(
            !rt.state
                .navigation
                .knowledge
                .rows
                .iter()
                .any(|r| r.id == "3a78fa2d-7bb5-4ff8-b9c2-0ca327990104")
        );
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-back"));

        // Escape with no document open returns to Home and leaves no focus.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert_eq!(focused_key(&rt), None);

        server.join().unwrap();
    }

    #[test]
    fn mark_document_seen_keyboard_no_repeats_and_stale_guards() {
        let press = |rt: &mut Runtime<State>, key| {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(1. / 60.);
        };
        let (commands, jobs) = mpsc::channel();
        let s1 = session("w", "u", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.state.navigation.knowledge.pending = None;
        let open_doc = |rt: &mut Runtime<State>| {
            let d = crate::local::json(REAL_OPEN_RESPONSE).unwrap();
            let id = "3a78fa2d-7bb5-4ff8-b9c2-0ca327990104";
            let p = &mut rt.state.navigation.knowledge;
            p.selected = Some(id.into());
            p.opened = Some(DocumentView::parse(d.get("data").unwrap(), id).unwrap());
            rt.frame(1. / 60.);
        };
        open_doc(&mut rt);

        rt.update(|_, tx| tx.focus("document-mark-seen", false));
        rt.frame(1. / 60.);
        press(&mut rt, Key::Enter);
        let Command::Screen(_, first_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        for k in [Key::Text(" ".into()), Key::Enter] {
            press(&mut rt, k);
        }
        assert!(
            jobs.try_recv().is_err() && focused_key(&rt).as_deref() == Some("document-mark-seen")
        );

        rt.state.navigation.destination = Destination::Home;
        first_job(&no_proxy_client(), &s1, &|| false);
        rt.update(|s, tx| assert!(!s.poll_knowledge(tx)));
        assert!(rt.state.navigation.knowledge.seen_notice.is_none());
        rt.state.navigation.destination = Destination::Knowledge;
        rt.update(|s, tx| s.close_knowledge_document(tx));
        rt.update(|s, tx| assert!(!s.poll_knowledge(tx)));
        assert!(rt.state.navigation.knowledge.seen_notice.is_none());

        open_doc(&mut rt);
        drop(jobs);
        rt.update(|_, tx| tx.focus("document-mark-seen", false));
        rt.frame(1. / 60.);
        press(&mut rt, Key::Text(" ".into()));
        assert!(rt.state.navigation.knowledge.seen_notice.is_some());
        rt.state.status = Ok(session("w", "other", 1));
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn html_preview_failure_keeps_detail_and_stale_session_suspends() {
        let press = |rt: &mut Runtime<State>, key| {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(1. / 60.);
        };
        let (commands, jobs) = mpsc::channel();
        let s1 = session("w", "u", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.state.navigation.knowledge.pending = None;

        let html_json = r#"{"ok":true,"data":{"document":{"id":"h1","title":"Calculator","body":"<button>Hi</button>","format":"html","status":"active","version":2,"updatedBy":"ada","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[],"siblings":[],"scopeName":"Factory"}}"#;
        let doc = DocumentView::parse(
            crate::local::json(html_json).unwrap().get("data").unwrap(),
            "h1",
        )
        .unwrap();
        rt.update(|s, _| {
            s.navigation.knowledge.selected = Some("h1".into());
            s.navigation.knowledge.opened = Some(doc);
        });
        rt.frame(1. / 60.);

        // On a worker test thread Window::open returns None: failure must NOT wipe out the detail view.
        rt.update(|_, tx| tx.focus("document-preview-h1", false));
        rt.frame(1. / 60.);
        press(&mut rt, Key::Text(" ".into()));
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("knowledge-doc-title")),
            "preview open failure wiped out the document detail view"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("document-preview-h1")),
            "preview open failure removed the preview button"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("document-preview-notice")),
            "preview open failure did not surface document-preview-notice"
        );

        // Stale session on preview button press must immediately suspend screens.
        rt.state.status = Ok(session("w", "other", 1));
        rt.update(|_, tx| tx.focus("document-preview-h1", false));
        rt.frame(1. / 60.);
        press(&mut rt, Key::Text(" ".into()));
        assert_eq!(
            rt.state.navigation.destination,
            Destination::Home,
            "stale session preview press did not suspend screens"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn html_preview_guards_stale_selection_and_closes_on_every_transition() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };

        let make_doc = |id: &str, format: &str, version: u64, body: &str| {
            let raw = format!(
                r#"{{"ok":true,"data":{{"document":{{"id":"{id}","title":"Doc {id}","body":"{body}","format":"{format}","status":"active","version":{version},"updatedBy":"ada","scopeKind":"factory","scopeId":null}},"ancestors":[],"children":[],"siblings":[],"scopeName":"Factory"}}}}"#
            );
            DocumentView::parse(crate::local::json(&raw).unwrap().get("data").unwrap(), id).unwrap()
        };

        let opened_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let windows: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::new(Mutex::new(Vec::new()));
        let install_opener = |panel: &mut Panel| {
            let bodies = opened_bodies.clone();
            let wins = windows.clone();
            panel.preview_opener = Some(Box::new(move |html| {
                bodies.lock().unwrap().push(html.to_owned());
                let closed = Arc::new(AtomicBool::new(false));
                wins.lock().unwrap().push(closed.clone());
                Some(PreviewWindow::Test { closed })
            }));
        };

        let (commands, jobs) = mpsc::channel();
        let s1 = session("w", "u", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.state.navigation.knowledge.pending = None;
        install_opener(&mut rt.state.navigation.knowledge);

        let load_html = |rt: &mut Runtime<State>, id: &str, version: u64, body: &str| {
            let doc = make_doc(id, "html", version, body);
            rt.update(|s, _| {
                let p = &mut s.navigation.knowledge;
                p.opening = None;
                p.selected = Some(id.into());
                p.opened = Some(doc);
            });
            rt.frame(1. / 60.);
        };

        // 1. Exact HTML document opens isolated preview with exact body; stale id/version/selection/format/opening refused.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| {
            s.open_html_preview("h2", 2, tx); // wrong id
            s.open_html_preview("h1", 1, tx); // stale revision
        });
        assert!(opened_bodies.lock().unwrap().is_empty());

        rt.state.navigation.knowledge.selected = Some("other".into());
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx)); // stale selection mismatch
        assert!(opened_bodies.lock().unwrap().is_empty());
        rt.state.navigation.knowledge.selected = Some("h1".into());

        // Non-HTML document with same id/version is refused.
        rt.state.navigation.knowledge.opened = Some(make_doc("h1", "markdown", 2, "# md"));
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        assert!(opened_bodies.lock().unwrap().is_empty());

        // Matching HTML document opens preview cleanly.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        assert_eq!(opened_bodies.lock().unwrap().as_slice(), &["<h1>v2</h1>"]);
        let w1 = windows.lock().unwrap().last().unwrap().clone();
        assert!(!w1.load(Ordering::SeqCst));

        // 2. Opening another document closes previous preview.
        rt.update(|s, tx| s.open_knowledge_document("h2".into(), tx));
        let _ = jobs.recv().unwrap();
        assert!(
            w1.load(Ordering::SeqCst),
            "selection change did not close preview"
        );

        // 3. Closing document closes preview.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w2 = windows.lock().unwrap().last().unwrap().clone();
        rt.update(|s, tx| s.close_knowledge_document(tx));
        assert!(
            w2.load(Ordering::SeqCst),
            "close document did not close preview"
        );

        // 5. Denied document closes preview.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w4 = windows.lock().unwrap().last().unwrap().clone();
        rt.update(|s, tx| s.deny_knowledge_document("h1", tx));
        assert!(w4.load(Ordering::SeqCst), "denial did not close preview");

        // 6. Replacing opened/selected document (e.g. creating a new Markdown doc via documents::poll)
        //    closes the old HTML preview on poll_knowledge.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w5 = windows.lock().unwrap().last().unwrap().clone();
        rt.update(|s, _| {
            let p = &mut s.navigation.knowledge;
            p.selected = Some("new-md".into());
            p.opened = Some(make_doc("new-md", "markdown", 1, "# New"));
        });
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert!(
            w5.load(Ordering::SeqCst),
            "replacing opened document with new markdown doc did not close preview"
        );

        // 7. User closing the preview window itself drops preview on poll_knowledge.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w6 = windows.lock().unwrap().last().unwrap().clone();
        w6.store(true, Ordering::SeqCst);
        rt.update(|s, tx| assert!(s.poll_knowledge(tx)));
        assert!(rt.state.navigation.knowledge.preview.is_none());

        // 8. Session change (via poll_screen or stale preview button press) closes preview immediately.
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w7 = windows.lock().unwrap().last().unwrap().clone();
        rt.state.status = Ok(session("w", "other", 1));
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        assert!(
            w7.load(Ordering::SeqCst),
            "session change on preview press did not close preview"
        );
        assert_eq!(rt.state.navigation.destination, Destination::Home);

        // 9. Leaving Knowledge (close_screen) closes preview.
        rt.state.status = Ok(s1);
        rt.update(|s, tx| s.go_new(crate::route::Page::Knowledge.into(), tx));
        let _ = jobs.recv().unwrap();
        rt.state.navigation.knowledge.pending = None;
        install_opener(&mut rt.state.navigation.knowledge);
        load_html(&mut rt, "h1", 2, "<h1>v2</h1>");
        rt.update(|s, tx| s.open_html_preview("h1", 2, tx));
        let w8 = windows.lock().unwrap().last().unwrap().clone();
        rt.update(|s, tx| s.close_screen(tx));
        assert!(
            w8.load(Ordering::SeqCst),
            "leaving Knowledge did not close preview"
        );
    }
}

impl Panel {
    pub(crate) fn drop_denied_document(&mut self, id: &str, tx: &mut Tx) {
        self.close_preview();
        self.discussion = Default::default();
        self.seen = None;
        self.seen_notice = None;
        (self.sharing, self.opening, self.opened, self.selected) = Default::default();
        self.rows.retain(|row| row.id != id);
        self.doc_notice = Some(DENIED);
        self.editor.deny(id);
        tx.clear_text_selection();
        tx.focus("knowledge-back", false);
    }

    pub(crate) fn sync_saved_document(&mut self, doc: &DocumentView) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.id == doc.id) {
            row.title = doc.title.clone();
            row.position = doc.position;
            let ok = doc.parent_kind.as_deref() == Some("document");
            row.parent = ok.then(|| doc.parent_id.clone()).flatten();
        }
    }

    pub(crate) fn move_targets(&self) -> Vec<(String, String)> {
        let mut blocked: HashSet<&str> = self.selected.as_deref().into_iter().collect();
        if let Some(doc) = &self.opened {
            blocked.extend(doc.children.iter().map(|c| c.id.as_str()));
        }
        while self.rows.iter().fold(false, |g, r| {
            let child = r.parent.as_deref().is_some_and(|p| blocked.contains(p));
            g | (child && blocked.insert(r.id.as_str()))
        }) {}
        let cur = self
            .opened
            .as_ref()
            .filter(|d| d.parent_kind.as_deref() == Some("document"))
            .and_then(|d| d.parent_id.as_deref());
        let titles: HashMap<&str, &str> = self
            .rows
            .iter()
            .map(|r| (r.id.as_str(), r.title.as_str()))
            .collect();
        let list: Vec<&Document> = ordered_tree(&self.rows)
            .into_iter()
            .map(|(d, _)| d)
            .filter(|d| !blocked.contains(d.id.as_str()) && Some(d.id.as_str()) != cur)
            .collect();
        list.iter()
            .map(|d| {
                let dup = list.iter().filter(|o| o.title == d.title).count() > 1;
                let p = d.parent.as_deref().and_then(|i| titles.get(i).copied());
                let label = if dup {
                    format!("{} ({})", d.title, p.unwrap_or("top level"))
                } else {
                    d.title.clone()
                };
                (d.id.clone(), label)
            })
            .collect()
    }
}
