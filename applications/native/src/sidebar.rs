//! The one sidebar on every screen (the old `Sidebar.tsx`): find, the bell, the three sections,
//! the chosen section's list and your own page. The address decides the section shown.

mod bell;
mod conversations;
mod knowledge;
mod work;

use crate::transport::Client;
use crate::{
    State,
    app::Session,
    design::{marks, nav, theme},
    navigation::{Destination, Pending, Request, UNSENT, dispatch},
    reader::object,
    route::{Page, Route},
    sidebar_data::SidebarData,
    sidebar_lists::{
        Clock, Item, Node, Team, conversation_items, conversations_by_order, first_doc,
        knowledge_items, knowledge_tree, new_since, position_changes, split_inbox, work_by_order,
        work_items,
    },
};
use rune::{El, GrowthSpec, Key, KeyEvent, PayloadHoverPhase, Tx, Waker, col};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::Path,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spine {
    Conversations,
    Work,
    Knowledge,
}

impl Spine {
    const ALL: [Spine; 3] = [Spine::Conversations, Spine::Work, Spine::Knowledge];

    fn name(self) -> &'static str {
        match self {
            Spine::Conversations => "Conversations",
            Spine::Work => "Work",
            Spine::Knowledge => "Knowledge",
        }
    }

    fn bare(self) -> Route {
        match self {
            Spine::Conversations => Page::Conversations.into(),
            Spine::Work => Page::Work.into(),
            Spine::Knowledge => Page::Knowledge.into(),
        }
    }

    fn item(self, id: &str) -> Route {
        match self {
            Spine::Conversations => Route::conversation(id),
            Spine::Work => Route::task(id),
            Spine::Knowledge => Route::document(id),
        }
    }
}

/// The section an address is in, and the id of what it names there. Teams and workflows are work.
fn place(page: &Page) -> Option<(Spine, Option<&str>)> {
    Some(match page {
        Page::Conversations => (Spine::Conversations, None),
        Page::NewConversation { .. } => (Spine::Conversations, Some("new")),
        Page::Conversation { id, .. } => (Spine::Conversations, Some(id)),
        Page::Work => (Spine::Work, None),
        Page::Task { id, .. } | Page::Workflow { id } => (Spine::Work, Some(id)),
        Page::Team { name } => (Spine::Work, Some(name)),
        Page::Knowledge => (Spine::Knowledge, None),
        Page::Document { id, .. } => (Spine::Knowledge, Some(id)),
        Page::Start | Page::Person { .. } | Page::Plugin { .. } => return None,
    })
}

/// The row marked current in `spine` (`Sidebar.tsx`: `section === spine ? here : null`).
/// Teams and workflows belong to Work's section memory, but never highlight a task row.
fn picked(page: &Page, spine: Spine) -> Option<&str> {
    match (spine, page) {
        (Spine::Conversations, Page::NewConversation { .. }) => Some("new"),
        (Spine::Conversations, Page::Conversation { id, .. }) => Some(id),
        (Spine::Work, Page::Task { id, .. }) => Some(id),
        (Spine::Knowledge, Page::Document { id, .. }) => Some(id),
        _ => None,
    }
}

/// Where a section opens: the page you last had there, else the first row it lists. A
/// conversation or task that is still open comes before the archived.
fn home_of(
    spine: Spine,
    last: Option<&Route>,
    items: Option<&[Item]>,
    first_in_tree: Option<&str>,
) -> Option<Route> {
    if let Some(last) = last {
        return Some(last.clone());
    }
    let first = items.and_then(|items| match spine {
        Spine::Knowledge => items.first(),
        _ => items.iter().find(|i| !i.archived).or_else(|| items.first()),
    });
    first
        .map(|item| item.id.as_str())
        .or(first_in_tree.filter(|_| spine == Spine::Knowledge))
        .map(|id| spine.item(id))
}

/// The view switch of each section: false is Inbox, true is My order or Tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Views {
    conversations: bool,
    work: bool,
    knowledge: bool,
}

impl Views {
    const FILE: &str = "sidebar-views";

    fn get(&mut self, spine: Spine) -> &mut bool {
        match spine {
            Spine::Conversations => &mut self.conversations,
            Spine::Work => &mut self.work,
            Spine::Knowledge => &mut self.knowledge,
        }
    }

    /// A missing or damaged file gives the defaults.
    fn load(profile: &Path) -> Views {
        let saved = fs::read_to_string(profile.join(Self::FILE))
            .ok()
            .and_then(|text| crate::local::json(&text));
        let is =
            |key, word| saved.as_ref().and_then(|v| crate::reader::string(v, key)) == Some(word);
        Views {
            conversations: is("conversations", "order"),
            work: is("work", "order"),
            knowledge: is("knowledge", "tree"),
        }
    }

    /// A failed write costs only the remembered switch.
    fn save(self, profile: &Path) {
        if profile.is_absolute() {
            let word = |other, word| if other { word } else { "inbox" };
            let _ = fs::write(
                profile.join(Self::FILE),
                format!(
                    r#"{{"conversations":"{}","work":"{}","knowledge":"{}"}}"#,
                    word(self.conversations, "order"),
                    word(self.work, "order"),
                    word(self.knowledge, "tree"),
                ),
            );
        }
    }
}

/// A section's rows in priority order, and which of them each view shows, in its order.
#[derive(Clone)]
struct List {
    items: Vec<Item>,
    /// The open rows.
    inbox: Vec<usize>,
    archived: Vec<usize>,
    /// My order.
    order: Vec<usize>,
    /// How many rows at the top of My order can be dragged.
    movable: usize,
}

impl List {
    /// `order` gives My order, and how many rows at its top can be dragged.
    fn new(items: Vec<Item>, order: impl Fn(&[Item]) -> (Vec<&Item>, usize)) -> Self {
        let at: HashMap<&str, usize> = items
            .iter()
            .enumerate()
            .map(|(n, item)| (item.id.as_str(), n))
            .collect();
        let (order, movable) = order(&items);
        let order = order.iter().map(|i| at[i.id.as_str()]).collect();
        let (archived, inbox) = (0..items.len()).partition(|&n| items[n].archived);
        Self {
            items,
            inbox,
            archived,
            order,
            movable,
        }
    }

    fn shown(&self, order: bool) -> &[usize] {
        if order { &self.order } else { &self.inbox }
    }

    /// What the list says when it shows nothing.
    fn empty(&self, order: bool, nothing: &'static str) -> &'static str {
        if order || self.items.is_empty() {
            nothing
        } else {
            "All caught up."
        }
    }
}

/// How many archived rows the fold adds at a time.
const ARCHIVED_PAGE: usize = 20;

/// A section's Archived fold, for as long as the app runs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fold {
    open: bool,
    limit: usize,
}

impl Default for Fold {
    fn default() -> Self {
        Self {
            open: false,
            limit: ARCHIVED_PAGE,
        }
    }
}

/// The row being dragged, and the one it would drop before.
struct Drag {
    id: String,
    over: Option<String>,
}

/// What a section's rows offer besides opening.
#[derive(Clone, Copy, Default)]
struct Ways {
    /// Archives a row from Inbox. The section's archived rows then fold away under it.
    archive: Option<fn(&mut State, &str)>,
    /// The action that writes a dragged row's `position`, in My order.
    place: Option<&'static str>,
    /// Stands over the rows that can be dragged, with a separator under them.
    head: Option<&'static str>,
}

/// What follows a write, told whether every call was accepted.
type Then = Box<dyn FnOnce(&mut State, bool)>;

/// Small changes asked for from the sidebar, made one after another.
struct Writes(Vec<(&'static str, Value)>);

impl Request for Writes {
    type Output = ();
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> crate::navigation::Result<()> {
        let mut result = Ok(());
        for (action, body) in self.0 {
            let path = format!("actions/{action}");
            if crate::reader::post(client, &session.link, &path, body).is_none() {
                result = Err(UNSENT);
            }
        }
        result
    }
}

/// The conversation list as it was when you started writing.
struct Held {
    list: List,
    /// When each conversation was last active then.
    at: HashMap<String, String>,
}

/// What the sidebar shows, worked out again only when `stamp` changes: building it for every
/// frame is too slow with thousands of rows.
#[derive(Default)]
struct Cache {
    /// The data's revision, the minute the ages are from, whether the conversations are held,
    /// and the team Work is narrowed to.
    stamp: Option<(u64, i64, bool, Option<String>)>,
    lists: [Option<List>; 3],
    /// Every team, with how many tasks it has that are not archived.
    teams: Vec<(Team, usize)>,
    /// The same for all teams together.
    open_tasks: usize,
    first_doc: Option<String>,
    /// How many documents the tree is made of. `None` until the first answer.
    documents: Option<usize>,
    tree: Vec<Node>,
    /// Conversations that are new since they were held.
    new: usize,
    unread: usize,
    waiting: usize,
    /// The bell's list, newest first.
    notes: Vec<bell::Row>,
}

pub struct Sidebar {
    pub(crate) data: SidebarData,
    spine: Spine,
    /// The section of the address last seen: the shown one follows it only when it changes.
    address: Option<Spine>,
    last: [Option<Route>; 3],
    views: Views,
    held: Option<Held>,
    cache: Cache,
    folds: [Fold; 3],
    /// The page, section and place among the archived the folds were last looked at for.
    looked: Option<(Option<String>, Spine, Option<usize>)>,
    drag: Option<Drag>,
    /// The team Work is narrowed to, for as long as the app runs.
    team: Option<String>,
    team_menu: bool,
    /// The team whose page the address was last seen on.
    team_page: Option<String>,
    writes: Vec<(Option<Pending<()>>, Then)>,
    shelf: knowledge::Shelf,
    /// Documents being made, with the tree row each was asked from.
    adding: Vec<(Option<Pending<String>>, String)>,
    /// The bell's list, while it is open.
    notes: Option<bell::Notes>,
    /// The unread notifications about the open page that were last marked.
    read_here: Vec<String>,
}

impl Sidebar {
    pub fn new(session: &Session, profile: &Path, wake: Waker) -> Self {
        Self {
            data: SidebarData::new(session, wake),
            spine: Spine::Conversations,
            address: None,
            last: Default::default(),
            views: Views::load(profile),
            held: None,
            cache: Cache::default(),
            folds: Default::default(),
            looked: None,
            drag: None,
            team: None,
            team_menu: false,
            team_page: None,
            writes: Vec::new(),
            shelf: Default::default(),
            adding: Vec::new(),
            notes: None,
            read_here: Vec::new(),
        }
    }

    /// Follows the address: its section is shown, and its page is the one to come back to.
    fn follow(&mut self, route: &Route) -> bool {
        let place = place(&route.page);
        let spine = place.map(|(spine, _)| spine);
        let mut changed = false;
        if spine != self.address {
            self.address = spine;
            let next = spine.unwrap_or(self.spine);
            changed = next != self.spine;
            self.spine = next;
        }
        if let Some((spine, Some(_))) = place {
            self.last[spine as usize] = Some(route.clone());
        }
        changed
    }

    /// Works out again what is shown, if anything it is made from changed.
    fn sync(&mut self, clock: Clock) -> bool {
        let stamp = (
            self.data.revision(),
            clock.now_ms.div_euclid(60_000),
            self.held.is_some(),
            self.team.clone(),
        );
        if self.cache.stamp.as_ref() == Some(&stamp) {
            return false;
        }
        let data = &self.data;
        let (you, names, teams, inbox) = (data.you(), data.names(), data.teams(), data.inbox());
        let (threads, docs) = (data.threads(), data.docs());
        let conversations = threads.as_deref().map(|rows| {
            let items = conversation_items(rows, you, &names, &inbox, clock);
            List::new(items, |items| {
                let (pinned, rest) = conversations_by_order(items);
                let movable = pinned.len();
                (pinned.into_iter().chain(rest).collect(), movable)
            })
        });
        let mut tasks = data
            .tasks()
            .map(|rows| work_items(&rows, &names, &inbox, clock));
        let mut open_tasks = 0;
        let mut open_of: HashMap<&str, usize> = HashMap::new();
        for task in tasks.iter().flatten().filter(|i| !i.archived) {
            open_tasks += 1;
            if let Some(team) = task.team.as_deref() {
                *open_of.entry(team).or_default() += 1;
            }
        }
        let team_counts = teams
            .iter()
            .map(|team| {
                let open = open_of.get(team.id.as_str()).copied().unwrap_or(0);
                (team.clone(), open)
            })
            .collect();
        if let (Some(tasks), Some(team)) = (&mut tasks, &self.team) {
            tasks.retain(|i| i.team.as_ref() == Some(team));
        }
        let work = tasks.map(|items| {
            List::new(items, |items| {
                (work_by_order(items), split_inbox(items).0.len())
            })
        });
        let knowledge = docs.as_deref().map(|rows| {
            let items = knowledge_items(rows, you, &names, &teams, &inbox, clock);
            List::new(items, |_| (Vec::new(), 0))
        });
        let documents = docs.as_ref().map(Vec::len);
        let tree = docs
            .as_deref()
            .map(|rows| knowledge_tree(rows, &teams))
            .unwrap_or_default();
        let first_doc = first_doc(&tree).map(str::to_owned);
        self.cache = Cache {
            stamp: Some(stamp),
            lists: [conversations, work, knowledge],
            teams: team_counts,
            open_tasks,
            first_doc,
            documents,
            tree,
            new: self.held.as_ref().zip(threads).map_or(0, |(held, now)| {
                new_since(&held.at, now.iter().map(|t| (t.id, t.last_active_at)))
            }),
            unread: inbox.iter().filter(|n| !n.read).count(),
            waiting: data.waiting(),
            notes: bell::rows(&inbox, &names, you, clock),
        };
        true
    }

    /// The list a section shows: the held one while you write.
    fn list(&self, spine: Spine) -> Option<&List> {
        match &self.held {
            Some(held) if spine == Spine::Conversations => Some(&held.list),
            _ => self.cache.lists[spine as usize].as_ref(),
        }
    }

    /// Arriving on a team's page narrows Work to that team.
    fn follow_team(&mut self, page: &Page) -> bool {
        let here = match page {
            Page::Team { name } => {
                let team = self.cache.teams.iter().find(|(t, _)| t.name == *name);
                team.map(|(t, _)| t.id.clone())
            }
            _ => None,
        };
        if here == self.team_page {
            return false;
        }
        self.team_page.clone_from(&here);
        if here.is_some() && self.team != here {
            self.team = here;
            return true;
        }
        false
    }

    /// Unfolds Archived, far enough, when what the address opens is in it. Only a change of
    /// page, section or place does, so a fold you close stays closed.
    fn unfold(&mut self, page: &Page) -> bool {
        let spine = self.spine;
        let picked = picked(page, spine);
        let at = self.list(spine).and_then(|list| {
            list.archived
                .iter()
                .position(|&n| Some(list.items[n].id.as_str()) == picked)
        });
        let looked = Some((picked.map(str::to_owned), spine, at));
        if self.looked == looked {
            return false;
        }
        self.looked = looked;
        let Some(at) = at.filter(|_| spine != Spine::Knowledge) else {
            return false;
        };
        let fold = &mut self.folds[spine as usize];
        let before = *fold;
        fold.open = true;
        fold.limit = fold.limit.max((at / ARCHIVED_PAGE + 1) * ARCHIVED_PAGE);
        *fold != before
    }

    /// The unread notifications about one thing.
    fn unread_about(&self, object: &str, id: &str) -> Vec<String> {
        self.data
            .inbox()
            .iter()
            .filter(|n| !n.read && n.change.object == object && n.change.object_id == id)
            .map(|n| n.id.to_owned())
            .collect()
    }

    /// How many rows of a section wait on you.
    fn yours(&self, spine: Spine) -> usize {
        match (spine, &self.cache.lists[spine as usize]) {
            // Nothing in work is yours: its reviews are in Conversations.
            (Spine::Work, _) | (_, None) => 0,
            (_, Some(list)) => list.items.iter().filter(|i| i.yours).count(),
        }
    }

    fn home(&self, spine: Spine) -> Option<Route> {
        home_of(
            spine,
            self.last[spine as usize].as_ref(),
            self.cache.lists[spine as usize]
                .as_ref()
                .map(|list| list.items.as_slice()),
            self.cache.first_doc.as_deref(),
        )
    }

    /// While you write, the conversation list holds still.
    fn hold(&mut self, writing: bool, clock: Clock) -> bool {
        if !writing {
            return self.held.take().is_some();
        }
        if self.held.is_some() {
            return false;
        }
        self.sync(clock);
        if let Some(list) = self.cache.lists[Spine::Conversations as usize].clone()
            && let Some(threads) = self.data.threads()
        {
            let at = threads
                .iter()
                .map(|t| (t.id.to_owned(), t.last_active_at.to_owned()))
                .collect();
            self.held = Some(Held { list, at });
            return true;
        }
        false
    }
}

/// The Mac's offset from UTC, in seconds, at an instant.
fn utc_offset_secs(at_ms: i64) -> i64 {
    #[cfg(target_os = "macos")]
    return hyperidle_login::utc_offset_secs(at_ms);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = at_ms;
        0
    }
}

/// The moment a debug build is told to show, for pictures of both apps at the same time.
pub fn moment() -> Option<i64> {
    #[cfg(debug_assertions)]
    return std::env::var("HYPERIDLE_NOW")
        .ok()
        .and_then(|at| crate::reader::parse_iso_ms(&at));
    #[cfg(not(debug_assertions))]
    None
}

impl State {
    pub(crate) fn clock(&self) -> Clock<'static> {
        let now_ms = self.moment.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64)
        });
        // Fixed test dates use UTC so the same rows fall on the same days on every Mac.
        #[cfg(test)]
        if self.moment.is_some() {
            return Clock {
                now_ms,
                utc_offset_secs: &|_| 0,
            };
        }
        Clock {
            now_ms,
            utc_offset_secs: &utc_offset_secs,
        }
    }

    /// Gives the person signed in their sidebar, and points it at the workspace's address.
    pub(crate) fn sync_sidebar(&mut self) {
        let Ok(session) = &self.status else {
            return;
        };
        if session.user.is_empty() {
            return;
        }
        match &mut self.sidebar {
            Some(sidebar) => sidebar.data.reconnect(&session.link),
            None => {
                let wake = self
                    .wake
                    .clone()
                    .unwrap_or_else(|| std::sync::Arc::new(|| {}));
                self.sidebar = Some(Sidebar::new(session, &self.profile, wake));
            }
        }
    }

    /// Signed in, with your own row not read yet.
    pub(crate) fn awaiting_you(&self) -> bool {
        self.signed_in() && self.sidebar.as_ref().is_some_and(|s| !s.data.answered())
    }

    pub(crate) fn follow_address(&mut self) -> bool {
        let route = self.navigation.places.history.current();
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.follow(route) | sidebar.unfold(&route.page) | sidebar.shelve(&route.page)
        } else {
            false
        }
    }

    /// Sends changes, then does `then` with whether all of them were accepted.
    fn sidebar_write(
        &mut self,
        calls: Vec<(&'static str, Value)>,
        then: impl FnOnce(&mut State, bool) + 'static,
    ) {
        let (Some(commands), Ok(session), Some(sidebar)) =
            (&self.commands, &self.status, &mut self.sidebar)
        else {
            return;
        };
        if let Some(pending) = dispatch(commands, session, Writes(calls)) {
            sidebar.writes.push((Some(pending), Box::new(then)));
        }
    }

    /// Reads again what in the sidebar listens to `topic`.
    fn reread(&mut self, topic: &str) {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.data.changed(topic);
        }
    }

    /// Tells the server you have read these notifications.
    fn mark_read(&mut self, ids: Vec<String>) {
        let Some(sidebar) = &self.sidebar else {
            return;
        };
        let you = sidebar.data.you().to_owned();
        if ids.is_empty() || you.is_empty() {
            return;
        }
        let topic = format!("user:{you}");
        let read = Value::Array(ids.into_iter().map(Value::from).collect());
        let body = object([("id", you.into()), ("inbox", object([("read", read)]))]);
        self.sidebar_write(vec![("edit_user", body)], move |s, _| s.reread(&topic));
    }

    fn poll_writes(&mut self) -> bool {
        let Some(sidebar) = &mut self.sidebar else {
            return false;
        };
        let mut changed = false;
        for (mut pending, then) in std::mem::take(&mut sidebar.writes) {
            if let Some(answer) = Pending::poll(&mut pending, UNSENT) {
                then(self, answer.is_ok());
                changed = true;
            } else if let Some(sidebar) = &mut self.sidebar {
                sidebar.writes.push((pending, then));
            }
        }
        changed
    }

    /// Writes the positions that put the dragged row in the place of the one it was dropped on.
    fn drop_row(&mut self, spine: Spine, action: &'static str, to: &str) {
        let Some(sidebar) = &mut self.sidebar else {
            return;
        };
        let Some(drag) = sidebar.drag.take().filter(|drag| drag.id != to) else {
            return;
        };
        let Some(list) = sidebar.list(spine) else {
            return;
        };
        let rows: Vec<_> = list.order[..list.movable]
            .iter()
            .map(|&n| (list.items[n].id.as_str(), list.items[n].position))
            .collect();
        let calls: Vec<_> = position_changes(&rows, &drag.id, to)
            .into_iter()
            .map(|(id, position)| {
                let body = object([("id", id.into()), ("position", position.into())]);
                (action, body)
            })
            .collect();
        let topic = match spine {
            Spine::Conversations => "conversations",
            Spine::Work => "tasks",
            Spine::Knowledge => "documents",
        };
        if calls.is_empty() {
            self.reread(topic);
        } else {
            self.sidebar_write(calls, move |s, _| s.reread(topic));
        }
    }

    pub(crate) fn poll_sidebar(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.follow_address();
        changed |= self.poll_writes();
        changed |= self.poll_adding(tx);
        let writing = self.writing();
        let clock = self.clock();
        let Some(sidebar) = &mut self.sidebar else {
            return false;
        };
        // Held before anything new is taken in.
        changed |= sidebar.hold(writing, clock);
        let answered = sidebar.data.poll();
        changed |= answered;
        changed |= sidebar.sync(clock);
        if let Some(sidebar) = &mut self.sidebar
            && sidebar.follow_team(&self.navigation.places.history.current().page)
        {
            sidebar.sync(clock);
            changed = true;
        }
        changed |= self.start_at(tx);
        self.read_open_page();
        // The bell's list changes only with an answer.
        if answered {
            self.sync_notes();
        }
        if let Some(notes) = self.sidebar.as_mut().and_then(|s| s.notes.as_mut()) {
            changed |= notes.poll();
        }
        if let Some(sidebar) = &mut self.sidebar {
            let page = &self.navigation.places.history.current().page;
            changed |= sidebar.unfold(page) | sidebar.shelve(page);
        }
        changed
    }

    /// Opening something reads what you were told about it, and what arrives while it is open
    /// (Sidebar.tsx `readHere`). A refused call is made again only when those rows change.
    fn read_open_page(&mut self) {
        let Some(sidebar) = &mut self.sidebar else {
            return;
        };
        if sidebar.data.you().is_empty() {
            return;
        }
        let here = match &self.navigation.places.history.current().page {
            Page::Conversation { id, .. } => Some(("thread", id)),
            Page::Task { id, .. } => Some(("task", id)),
            Page::Document { id, .. } => Some(("document", id)),
            Page::Person { id, .. } => Some(("user", id)),
            _ => None,
        };
        let unread = here.map_or_else(Vec::new, |(object, id)| sidebar.unread_about(object, id));
        if sidebar.read_here != unread {
            sidebar.read_here.clone_from(&unread);
            self.mark_read(unread);
        }
    }

    pub(crate) fn writing(&self) -> bool {
        self.navigation.destination == Destination::Knowledge && self.navigation.knowledge.writing()
    }

    /// What bare `/conversations` or `/work` should be replaced by, if its list is ready.
    pub(crate) fn bare_home(&mut self) -> Option<Route> {
        let spine = match self.navigation.places.history.current() {
            Route {
                page: Page::Conversations,
                ..
            } => Spine::Conversations,
            Route {
                page: Page::Work, ..
            } => Spine::Work,
            _ => return None,
        };
        let clock = self.clock();
        let sidebar = self.sidebar.as_mut()?;
        sidebar.sync(clock);
        sidebar.home(spine).filter(|home| *home != spine.bare())
    }

    /// Bare /conversations and /work open their first item, in place of the bare address.
    fn start_at(&mut self, tx: &mut Tx) -> bool {
        if self.overlaid() {
            return false;
        }
        let Some(home) = self.bare_home() else {
            return false;
        };
        self.navigation.places.history.replace(home);
        self.show(tx);
        true
    }

    /// What a section's bare address shows while there is nothing to open there. `None` when
    /// something else is on screen.
    pub(crate) fn bare(&self) -> Option<El> {
        let route = self.navigation.places.history.current();
        if self.lost || self.overlaid() {
            return None;
        }
        match route.page {
            Page::Conversations | Page::Knowledge => Some(col()),
            // Work.tsx `WorkLanding`.
            Page::Work => Some(
                col()
                    // app.css `.detail-scroll`
                    .padding(theme().sp_6)
                    .child(nav::nav_empty("Tasks and their progress show up here.")),
            ),
            _ => None,
        }
    }

    /// Shows a section's list and opens its page; while you write, only the list.
    fn open_spine(&mut self, spine: Spine, tx: &mut Tx) {
        self.follow_address();
        let clock = self.clock();
        let writing = self.writing();
        let Some(sidebar) = &mut self.sidebar else {
            return;
        };
        sidebar.hold(writing, clock);
        sidebar.sync(clock);
        sidebar.spine = spine;
        let page = &self.navigation.places.history.current().page;
        sidebar.unfold(page);
        sidebar.shelve(page);
        let home = sidebar.home(spine).unwrap_or_else(|| spine.bare());
        if writing {
            return;
        }
        if *self.navigation.places.history.current() != home {
            self.go(home, tx);
        } else if self.overlaid() {
            self.uncover(tx);
        }
    }

    fn toggle_teams(&mut self) {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.team_menu ^= true;
        }
    }

    /// Narrows Work to a team, or to none, and closes the menu.
    fn pick_team(&mut self, team: Option<String>) {
        let clock = self.clock();
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.team = team;
            sidebar.team_menu = false;
            sidebar.sync(clock);
        }
    }

    fn set_view(&mut self, spine: Spine, other: bool) {
        if let Some(sidebar) = &mut self.sidebar {
            *sidebar.views.get(spine) = other;
            sidebar.views.save(&self.profile);
        }
    }
}

/// Cmd+K, or Ctrl+K, finds from any screen.
pub fn keys(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let k = match &event.key {
        Key::Command(c) => c.eq_ignore_ascii_case(&'k'),
        Key::Text(text) => text.eq_ignore_ascii_case("k"),
        _ => false,
    };
    if !k
        || !(event.mods.cmd || event.mods.ctrl)
        || !s.signed_in()
        || s.sidebar.is_none()
        || s.awaiting_you()
    {
        return false;
    }
    s.show_find(tx);
    true
}

/// What a dragged row carries, so nothing else drops on a row.
struct RowDrag;

/// One row, which opens its page.
fn row(spine: Spine, item: &Item, picked: Option<&str>, muted: bool) -> El {
    let route = spine.item(&item.id);
    let key = format!("row-{}", item.id);
    nav::nrow(key, item, picked == Some(item.id.as_str()), muted).on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.go(route.clone(), tx);
        },
    )
}

/// A row's Archive button.
fn archive_button(id: &str, archive: fn(&mut State, &str)) -> El {
    let id = id.to_owned();
    nav::nrow_act(format!("act-{id}"), nav::Act::Archive)
        .on_press(move |s: &mut State| archive(s, &id))
}

/// Makes a row one that can be dragged, and dropped on.
fn draggable(row: El, spine: Spine, id: &str, place: &'static str) -> El {
    let (start, over, to) = (id.to_owned(), id.to_owned(), id.to_owned());
    row.drag_payload(RowDrag)
        .accepts_payload(|_: &State, payload| payload.is::<RowDrag>())
        .on_payload_drag_start(move |s: &mut State, _, _| {
            if let Some(sidebar) = &mut s.sidebar {
                let id = start.clone();
                sidebar.drag = Some(Drag { id, over: None });
            }
        })
        .on_payload_drag_end(|s: &mut State, _, _| {
            if let Some(sidebar) = &mut s.sidebar {
                sidebar.drag = None;
            }
        })
        // The line stays where it was last when the pointer leaves, as in the old app.
        .on_payload_hover(move |s: &mut State, hover, _| {
            if hover.phase() != PayloadHoverPhase::Leave
                && let Some(drag) = s.sidebar.as_mut().and_then(|s| s.drag.as_mut())
            {
                drag.over = Some(over.clone());
            }
        })
        .on_payload_drop_as(move |s: &mut State, _: &RowDrag, _, _| s.drop_row(spine, place, &to))
}

/// What stands at one place of a section's list. Rows hold the item's index.
#[derive(Clone, Copy)]
enum Entry {
    Head(&'static str),
    Row { item: usize, movable: bool },
    Separator,
    Empty(&'static str),
    Fold { count: usize, open: bool },
    Folded(usize),
    More(usize),
    Library { count: usize, open: bool },
    TreeTop,
    Node(usize),
    Icons(usize),
    NoDocuments,
}

/// A section's list from top to bottom.
fn entries(
    sidebar: &Sidebar,
    spine: Spine,
    order: bool,
    nothing: &'static str,
    ways: Ways,
) -> Vec<Entry> {
    let Some(list) = sidebar.list(spine) else {
        return Vec::new();
    };
    let shown = list.shown(order);
    let mut out = Vec::new();
    if shown.is_empty() {
        let words = list.empty(order, nothing);
        out.extend((!words.is_empty()).then_some(Entry::Empty(words)));
    }
    let movable = if ways.place.is_some() {
        list.movable
    } else {
        0
    };
    let row = |movable| move |&item| Entry::Row { item, movable };
    let head = ways.head.filter(|_| movable > 0);
    out.extend(head.map(Entry::Head));
    out.extend(shown[..movable].iter().map(row(true)));
    if head.is_some() && movable < shown.len() {
        out.push(Entry::Separator);
    }
    out.extend(shown[movable..].iter().map(row(false)));
    if ways.archive.is_some() && !list.archived.is_empty() {
        let fold = sidebar.folds[spine as usize];
        let count = list.archived.len();
        let open = fold.open;
        out.push(Entry::Fold { count, open });
        if open {
            let rows = list.archived.iter().take(fold.limit);
            out.extend(rows.map(|&item| Entry::Folded(item)));
            if count > fold.limit {
                out.push(Entry::More(count - fold.limit));
            }
        }
    }
    out
}

impl Entry {
    fn key<'a>(self, list: &'a List, sidebar: &'a Sidebar) -> Cow<'a, str> {
        let node = |kind, at| sidebar.node_key(at).map(|id| format!("{kind}:{id}").into());
        match self {
            Entry::Row { item, .. } | Entry::Folded(item) => list.items[item].id.as_str().into(),
            Entry::Head(_) => "head".into(),
            Entry::Separator => "separator".into(),
            Entry::Empty(_) => "empty".into(),
            Entry::Fold { .. } => "fold".into(),
            Entry::More(_) => "more".into(),
            Entry::Library { .. } => "library".into(),
            Entry::TreeTop => "tree-top".into(),
            Entry::Node(at) => node("tree", at).unwrap_or_default(),
            Entry::Icons(at) => node("icons", at).unwrap_or_default(),
            Entry::NoDocuments => "no-documents".into(),
        }
    }

    fn view(self, s: &State, sidebar: &Sidebar, list: &List, spine: Spine, ways: Ways) -> El {
        let picked = picked(&s.navigation.places.history.current().page, spine);
        match self {
            Entry::Row { item, movable } => {
                let item = &list.items[item];
                // My order of work shows the archived muted among the rest.
                let muted = spine == Spine::Work && item.archived;
                let mut button = row(spine, item, picked, muted);
                let mut dragging = nav::Dragging::No;
                if let Some(place) = ways.place.filter(|_| movable) {
                    button = draggable(button, spine, &item.id, place);
                    let over = sidebar.drag.as_ref().is_some_and(|drag| {
                        drag.id != item.id && drag.over.as_ref() == Some(&item.id)
                    });
                    dragging = if over {
                        nav::Dragging::Over
                    } else {
                        nav::Dragging::Can
                    };
                }
                let act = ways
                    .archive
                    .filter(|_| item.can_archive)
                    .map(|archive| archive_button(&item.id, archive))
                    .or_else(|| {
                        (spine == Spine::Knowledge && item.fresh).then(|| seen_button(&item.id))
                    });
                nav::nrow_wrap(button, act, dragging)
            }
            Entry::Folded(item) => {
                let button = row(spine, &list.items[item], picked, true);
                nav::nrow_wrap(button, None, nav::Dragging::No)
            }
            Entry::Head(words) => nav::nav_subhead(words),
            Entry::Separator => nav::nav_subsep(),
            Entry::Empty(words) => nav::nav_empty(words),
            Entry::Fold { count, open } => {
                let fold = nav::nav_fold("archived-fold", "Archived", count, open).on_press(
                    move |s: &mut State| {
                        if let Some(sidebar) = &mut s.sidebar {
                            sidebar.folds[spine as usize].open ^= true;
                        }
                    },
                );
                nav::nav_fold_wrap(fold, [])
            }
            Entry::More(left) => {
                nav::nav_more("archived-more", left).on_press(move |s: &mut State| {
                    if let Some(sidebar) = &mut s.sidebar {
                        sidebar.folds[spine as usize].limit += ARCHIVED_PAGE;
                    }
                })
            }
            Entry::Library { count, open } => knowledge::library(count, open),
            Entry::TreeTop => nav::tree_wrap([]),
            Entry::Node(at) => sidebar.node(at, picked),
            Entry::Icons(at) => sidebar.icons(at),
            Entry::NoDocuments => knowledge::no_documents(),
        }
    }
}

/// A section's list of conversations or tasks.
fn section(
    sidebar: &Sidebar,
    spine: Spine,
    order: bool,
    nothing: &'static str,
    ways: Ways,
) -> Option<El> {
    // Archiving belongs to Inbox, dragging to My order.
    let ways = Ways {
        archive: ways.archive.filter(|_| !order),
        place: ways.place.filter(|_| order),
        ..ways
    };
    let entries = entries(sidebar, spine, order, nothing, ways);
    let fold = sidebar.folds[spine as usize];
    rows(
        sidebar,
        spine,
        order,
        ways,
        entries,
        (fold.open, fold.limit),
    )
}

/// A section's list. Only what is in and near view is built. `version` moves whenever its rows
/// change while the data does not.
fn rows(
    sidebar: &Sidebar,
    spine: Spine,
    order: bool,
    ways: Ways,
    entries: Vec<Entry>,
    version: impl std::hash::Hash,
) -> Option<El> {
    let entries: Rc<[Entry]> = entries.into();
    let count = entries.len();
    if count == 0 {
        return None;
    }
    let keys = entries.clone();
    let mode = if order { "order" } else { "inbox" };
    let rows = col()
        .key(format!("rows-{}-{mode}", spine.name().to_lowercase()))
        .w_full()
        .growth(GrowthSpec::default())
        .scroll_anchor_off_top()
        .instant_changes()
        .virtual_rows(
            count,
            52., // about one row
            move |s: &State, n| {
                let found = s.sidebar.as_ref();
                let found = found.and_then(|sidebar| Some((sidebar, sidebar.list(spine)?)));
                found.map_or_else(Default::default, |(sidebar, list)| {
                    keys[n].key(list, sidebar)
                })
            },
            // A box of its own keeps a part's margins inside the height the list measures.
            move |s: &State, n| {
                let sidebar = s.sidebar.as_ref();
                let list = sidebar.and_then(|sidebar| Some((sidebar, sidebar.list(spine)?)));
                col().children(
                    list.map(|(sidebar, list)| entries[n].view(s, sidebar, list, spine, ways)),
                )
            },
        )
        // Shift+Tab from You enters the last mounted row. Keep ordinary lists whole.
        .virtual_keep_mounted_up_to(200)
        .virtual_rows_version((sidebar.cache.stamp.clone(), order, version));
    Some(rows)
}

/// Marks what changed in a document as seen.
fn seen_button(id: &str) -> El {
    let id = id.to_owned();
    nav::nrow_act(format!("act-{id}"), nav::Act::Seen).on_press(move |s: &mut State| {
        if let Some(sidebar) = &s.sidebar {
            let read = sidebar.unread_about("document", &id);
            s.mark_read(read);
        }
    })
}

/// A section's view switch: Inbox, or the other view of that section.
fn mode(spine: Spine, label: &str, other: &str, on: bool) -> El {
    let word = spine.name().to_lowercase();
    nav::nav_mode(
        label,
        [(false, "inbox", "Inbox"), (true, "other", other)].map(|(value, key, words)| {
            nav::nav_mode_btn(format!("view-{word}-{key}"), words, on == value)
                .on_press(move |s: &mut State| s.set_view(spine, value))
        }),
    )
}

pub fn view(state: &State, sidebar: &Sidebar) -> El {
    let route = state.navigation.places.history.current();
    let spine = sidebar.spine;
    let picked = picked(&route.page, spine);

    let find = nav::find_btn("open-find").on_press(State::show_find);
    let bell = nav::bell("bell", sidebar.cache.unread, sidebar.notes.is_some())
        .on_press(State::toggle_bell);
    let spines = Spine::ALL.map(|s| {
        let yours = sidebar.yours(s);
        let key = format!("spine-{}", s.name().to_lowercase());
        nav::spine(key, s.name(), yours, s == spine)
            .on_press(move |state: &mut State, tx: &mut Tx| state.open_spine(s, tx))
    });
    let list = match spine {
        Spine::Conversations => conversations::list(sidebar, picked),
        Spine::Work => work::list(sidebar, &route.page),
        Spine::Knowledge => knowledge::list(sidebar, &route.page),
    };
    let me = matches!(&route.page, Page::Person { id, .. } if id == "me");
    let you = nav::nav_you(
        "open-you",
        &marks::initials(sidebar.data.your_name()),
        sidebar.cache.waiting,
        me,
    )
    .on_press(State::open_your_page);
    let notes = sidebar.notes.as_ref();
    let notes = notes.map(|notes| bell::view(sidebar, notes));
    nav::nav(
        [
            nav::nav_top(true, find, bell),
            nav::spines(spines),
            nav::nav_sep(),
        ]
        .into_iter()
        .chain(notes)
        .chain([nav::nav_list(list), you]),
    )
    .w(theme().w_queue)
    .h_full()
}

#[cfg(test)]
#[path = "sidebar_tests.rs"]
mod tests;
