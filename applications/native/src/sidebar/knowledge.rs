//! The list below the separator while Knowledge is shown: what waits for you, and the tree of
//! every team's documents.

use super::{Entry, Sidebar, Spine, Ways, entries, mode, rows};
use crate::{
    State,
    app::Session,
    design::{nav, surfaces, theme},
    navigation::{self, Pending, Request, UNSENT, dispatch},
    reader::{Failure, object, string},
    route::{Page, Route},
    sidebar_lists::Doc,
};
use rune::{El, Tx, col};
use rune_http::Client;
use rune_json::Value;
use std::collections::{HashMap, HashSet};

const EMPTY: &str = "No documents yet.";

/// What a new document is called until you say otherwise.
const UNTITLED: &str = "Untitled";

/// What a document's icon can be: none, which is the page outline, or one of these.
pub(super) const ICONS: [&str; 16] = [
    "", "📦", "💷", "⏳", "📊", "✨", "🛠️", "🚀", "🧭", "💬", "📌", "🧪", "📣", "🔒", "🎯", "📚",
];

/// One row of the tree, in the order it reads top to bottom.
pub(super) struct Node {
    /// Without what is inside it, which follows it here.
    doc: Doc,
    kids: usize,
    depth: usize,
    /// The first node after everything inside this one.
    end: usize,
}

pub(super) fn flatten(tree: Vec<Doc>, depth: usize, out: &mut Vec<Node>) {
    for mut doc in tree {
        let children = std::mem::take(&mut doc.children);
        let at = out.len();
        out.push(Node {
            doc,
            kids: children.len(),
            depth,
            end: 0,
        });
        flatten(children, depth + 1, out);
        out[at].end = out.len();
    }
}

/// How the tree and Library stand, for as long as the app runs.
#[derive(Default)]
pub(super) struct Shelf {
    /// The rows that show what is inside them.
    open: HashSet<String>,
    /// The read of the documents and the address `open` was last widened for.
    widened: (u64, String),
    /// The row whose icon is being picked.
    picking: Option<String>,
    /// `None` follows the rules; a press of Library keeps it as pressed.
    library: Option<bool>,
    /// The open document outside Inbox, and whether Inbox is empty.
    looked: (Option<String>, bool),
    /// Moves whenever rows of the tree come, go or swap places.
    version: u64,
}

impl Sidebar {
    /// The open document while Knowledge is shown, "" at its bare address, and whether Inbox
    /// lists it.
    fn open_document<'a>(&self, page: &'a Page) -> (Option<&'a str>, bool) {
        let picked = match page {
            Page::Knowledge => Some(""),
            Page::Document { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let picked = picked.filter(|_| self.spine == Spine::Knowledge);
        let listed = picked.is_some_and(|id| self.inbox_items().any(|item| item == id));
        (picked, listed)
    }

    /// The ids Inbox lists, none while another section is shown.
    fn inbox_items(&self) -> impl Iterator<Item = &str> {
        let list = self
            .list(Spine::Knowledge)
            .filter(|_| self.spine == Spine::Knowledge);
        list.into_iter()
            .flat_map(|list| list.items.iter().map(|item| item.id.as_str()))
    }

    fn library_shown(&self, page: &Page) -> bool {
        let (picked, listed) = self.open_document(page);
        self.shelf
            .library
            .unwrap_or_else(|| self.inbox_items().next().is_none() || (picked.is_some() && !listed))
    }

    /// Unfolds what the old rules unfold when the documents or the address change.
    pub(super) fn shelve(&mut self, page: &Page) -> bool {
        let mut changed = false;

        let (picked, listed) = self.open_document(page);
        let target = picked.filter(|_| !listed).map(str::to_owned);
        let empty = self.inbox_items().next().is_none();
        if self.shelf.looked != (target.clone(), empty) {
            let reset = empty || target.as_deref().is_some_and(|id| !id.is_empty());
            self.shelf.looked = (target, empty);
            if reset {
                changed |= self.shelf.library.take().is_some();
            }
        }

        let reads = self.data.docs_reads();
        let here = here(page);
        if (self.shelf.widened.0 != reads || self.shelf.widened.1 != here)
            && let Some(docs) = self.data.docs()
        {
            self.shelf.widened = (reads, here.to_owned());
            let before = self.shelf.open.len();
            // Every team's space that holds something, and the way down to the open document.
            let spaces = docs.iter().filter_map(|d| d.scope_id);
            self.shelf.open.extend(spaces.map(str::to_owned));
            if let Page::Document { id, .. } = page {
                let parents: HashMap<&str, &str> = docs
                    .iter()
                    .filter(|d| d.parent_kind == Some("document"))
                    .filter_map(|d| Some((d.id, d.parent_id?)))
                    .collect();
                let mut at = id.as_str();
                let mut seen = HashSet::new();
                while let Some(&parent) = parents.get(at) {
                    if !seen.insert(parent) {
                        break;
                    }
                    self.shelf.open.insert(parent.to_owned());
                    at = parent;
                }
            }
            if self.shelf.open.len() != before {
                self.shelf.version += 1;
                changed = true;
            }
        }
        changed
    }

    /// The tree's rows from top to bottom: nothing until the documents have arrived.
    fn tree_entries(&self, out: &mut Vec<Entry>) {
        if self.cache.documents.is_none() {
            return;
        }
        out.push(Entry::TreeTop);
        // Each team's space shows even before its first document, so it can be made.
        if self.cache.teams.is_empty() {
            out.push(Entry::NoDocuments);
            return;
        }
        let nodes = &self.cache.tree;
        let mut at = 0;
        while at < nodes.len() {
            let node = &nodes[at];
            out.push(Entry::Node(at));
            let id = &node.doc.id;
            if !node.doc.space && self.shelf.picking.as_ref() == Some(id) {
                out.push(Entry::Icons(at));
            }
            at = if self.shelf.open.contains(id) {
                at + 1
            } else {
                node.end
            };
        }
    }

    pub(super) fn node_key(&self, at: usize) -> Option<&str> {
        self.cache.tree.get(at).map(|node| node.doc.id.as_str())
    }

    /// One row of the tree.
    pub(super) fn node(&self, at: usize, picked: Option<&str>) -> El {
        let Some(node) = self.cache.tree.get(at) else {
            return col();
        };
        let id = &node.doc.id;
        let open = self.shelf.open.contains(id);
        let current = picked == Some(id.as_str());
        let row = nav::tree_row(&node.doc, node.kids, open, current, |part, button| {
            let id = id.clone();
            match part {
                nav::TreePart::Fold => button.on_press(move |s: &mut State| s.fold_tree(&id)),
                nav::TreePart::Title if node.doc.space => {
                    button.on_press(move |s: &mut State| s.fold_tree(&id))
                }
                nav::TreePart::Title => button.on_press(move |s: &mut State, tx: &mut Tx| {
                    s.go(Route::document(&id), tx);
                }),
                nav::TreePart::Icon => button.on_press(move |s: &mut State| s.pick_icon(&id)),
                nav::TreePart::Add => {
                    let team = node.doc.team.clone();
                    let space = node.doc.space;
                    button.on_press(move |s: &mut State| s.add_document(&id, &team, space))
                }
            }
        });
        nested(node.depth, row)
    }

    /// The icon picker under a row.
    pub(super) fn icons(&self, at: usize) -> El {
        let Some(node) = self.cache.tree.get(at) else {
            return col();
        };
        let now = node.doc.icon.as_deref().unwrap_or("");
        let choices = ICONS.iter().enumerate().map(|(n, &icon)| {
            let id = node.doc.id.clone();
            nav::icon_choice(format!("icon-{n}"), icon, now == icon)
                .on_press(move |s: &mut State| s.set_icon(&id, icon))
        });
        nested(node.depth, surfaces::icon_pick(choices))
    }
}

/// The decoded second path segment of `page` (`Sidebar.tsx`: `here`).
fn here(page: &Page) -> &str {
    match page {
        Page::NewConversation { .. } => "new",
        Page::Conversation { id, .. }
        | Page::Task { id, .. }
        | Page::Document { id, .. }
        | Page::Person { id, .. }
        | Page::Workflow { id }
        | Page::Plugin { id, .. } => id,
        Page::Team { name } => name,
        Page::Conversations | Page::Work | Page::Knowledge | Page::Start => "",
    }
}

/// A part of the tree, beside the lines of everything it is inside.
fn nested(depth: usize, part: El) -> El {
    nav::tree_line((0..depth).fold(part, |part, _| nav::tree_kids([part])))
}

/// What stands before the tree while it has no teams.
pub(super) fn no_documents() -> El {
    let t = theme();
    col().pl(t.sp_3).pr(t.sp_2).child(nav::nav_empty(EMPTY))
}

/// A new untitled document, answered with its id.
pub(super) struct Create(Value);

impl Request for Create {
    type Output = String;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<String> {
        let data =
            crate::threads::call_action(client, &session.link, "edit_document", self.0, false)
                .map_err(|_: Failure| UNSENT)?;
        data.get("document")
            .and_then(|d| string(d, "id"))
            .map(str::to_owned)
            .ok_or(UNSENT)
    }
}

impl State {
    fn fold_tree(&mut self, id: &str) {
        if let Some(sidebar) = &mut self.sidebar {
            let shelf = &mut sidebar.shelf;
            if !shelf.open.remove(id) {
                shelf.open.insert(id.to_owned());
            }
            shelf.version += 1;
        }
    }

    fn pick_icon(&mut self, id: &str) {
        if let Some(sidebar) = &mut self.sidebar {
            let shelf = &mut sidebar.shelf;
            shelf.picking = (shelf.picking.as_deref() != Some(id)).then(|| id.to_owned());
            shelf.version += 1;
        }
    }

    fn set_icon(&mut self, id: &str, icon: &str) {
        let Some(sidebar) = &mut self.sidebar else {
            return;
        };
        sidebar.shelf.picking = None;
        sidebar.shelf.version += 1;
        let icon = if icon.is_empty() {
            Value::Null
        } else {
            icon.into()
        };
        let body = object([("id", id.into()), ("icon", icon)]);
        self.sidebar_write(vec![("edit_document", body)], |s, _| s.reread("documents"));
    }

    /// A new document in a team's space, or inside the row's document.
    fn add_document(&mut self, row: &str, team: &str, space: bool) {
        let (Some(commands), Ok(session), Some(sidebar)) =
            (&self.commands, &self.status, &mut self.sidebar)
        else {
            return;
        };
        let mut body = vec![
            ("title".to_owned(), UNTITLED.into()),
            ("body".to_owned(), "".into()),
            ("scopeKind".to_owned(), "team".into()),
            ("scopeId".to_owned(), team.into()),
        ];
        if !space {
            let parent = object([("kind", "document".into()), ("id", row.into())]);
            body.push(("parent".to_owned(), parent));
        }
        let body = Value::Object(body.into_iter().collect());
        if let Some(pending) = dispatch(commands, session, Create(body)) {
            sidebar.adding.push((Some(pending), row.to_owned()));
        }
    }

    /// Unfolds the row a document was added in, and opens it. A refusal changes nothing.
    pub(super) fn poll_adding(&mut self, tx: &mut Tx) -> bool {
        let Some(sidebar) = &mut self.sidebar else {
            return false;
        };
        let mut changed = false;
        let mut kept = Vec::new();
        let mut done = Vec::new();
        for (mut pending, row) in std::mem::take(&mut sidebar.adding) {
            match Pending::poll(&mut pending, UNSENT) {
                Some(answer) => {
                    changed = true;
                    if let Ok(made) = answer {
                        done.push((row, made));
                    }
                }
                None => kept.push((pending, row)),
            }
        }
        sidebar.adding = kept;
        for (row, made) in done {
            if let Some(sidebar) = &mut self.sidebar
                && sidebar.shelf.open.insert(row)
            {
                sidebar.shelf.version += 1;
            }
            self.reread("documents");
            self.go(Route::document(made), tx);
        }
        changed
    }

    fn toggle_library(&mut self) {
        let page = &self.navigation.places.history.current().page;
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.shelf.library = Some(!sidebar.library_shown(page));
        }
    }
}

/// The Library fold, which opens and closes the tree under Inbox.
pub(super) fn library(count: usize, open: bool) -> El {
    let fold = nav::nav_fold("library-fold", "Library", count, open)
        .on_press(|s: &mut State| s.toggle_library());
    nav::nav_fold_wrap(fold, [])
}

pub(super) fn list(sidebar: &Sidebar, page: &Page) -> Vec<El> {
    let tree = sidebar.views.knowledge;
    let switch = mode(Spine::Knowledge, "Knowledge view", "Tree", tree);
    let mut entries = if tree {
        Vec::new()
    } else {
        entries(sidebar, Spine::Knowledge, false, "", Ways::default())
    };
    let shown = tree || sidebar.library_shown(page);
    if !tree && let Some(count) = sidebar.cache.documents {
        entries.push(Entry::Library { count, open: shown });
    }
    if shown {
        sidebar.tree_entries(&mut entries);
    }
    let mut out = vec![nav::nav_bar_end(switch)];
    let version = (shown, sidebar.shelf.version);
    out.extend(rows(
        sidebar,
        Spine::Knowledge,
        tree,
        Ways::default(),
        entries,
        version,
    ));
    out
}
