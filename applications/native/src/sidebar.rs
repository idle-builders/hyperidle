//! The one sidebar on every screen (the old `Sidebar.tsx`): find, the bell, the three sections,
//! the chosen section's list and your own page. The address decides the section shown.

mod conversations;
mod knowledge;
mod work;

use crate::{
    State,
    app::Session,
    design::{marks, nav, theme},
    navigation::Destination,
    route::{Page, Route},
    sidebar_data::SidebarData,
    sidebar_lists::{
        Clock, Item, conversation_items, conversations_by_order, first_doc, knowledge_items,
        knowledge_tree, new_since, split_inbox, work_by_order, work_items,
    },
};
use rune::{El, GrowthSpec, Key, KeyEvent, Tx, Waker, col};
use std::{
    collections::HashMap,
    fs,
    path::Path,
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
        _ => split_inbox(items)
            .0
            .first()
            .copied()
            .or_else(|| items.first()),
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
    /// My order.
    order: Vec<usize>,
}

impl List {
    fn new(items: Vec<Item>, order: impl Fn(&[Item]) -> Vec<&Item>) -> Self {
        let at: HashMap<&str, usize> = items
            .iter()
            .enumerate()
            .map(|(n, item)| (item.id.as_str(), n))
            .collect();
        let order = order(&items).iter().map(|i| at[i.id.as_str()]).collect();
        let inbox = (0..items.len()).filter(|&n| !items[n].archived).collect();
        Self {
            items,
            inbox,
            order,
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
    /// The data's revision, the minute the ages are from, and whether the conversations are held.
    stamp: Option<(u64, i64, bool)>,
    lists: [Option<List>; 3],
    first_doc: Option<String>,
    /// Conversations that are new since they were held.
    new: usize,
    unread: usize,
    waiting: usize,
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
        );
        if self.cache.stamp == Some(stamp) {
            return false;
        }
        let data = &self.data;
        let (you, names, teams, inbox) = (data.you(), data.names(), data.teams(), data.inbox());
        let (threads, docs) = (data.threads(), data.docs());
        let conversations = threads.as_deref().map(|rows| {
            let items = conversation_items(rows, you, &names, &inbox, clock);
            List::new(items, |items| {
                let (pinned, rest) = conversations_by_order(items);
                pinned.into_iter().chain(rest).collect()
            })
        });
        let work = data
            .tasks()
            .map(|rows| List::new(work_items(&rows, &names, &inbox, clock), work_by_order));
        let knowledge = docs.as_deref().map(|rows| {
            let items = knowledge_items(rows, you, &names, &teams, &inbox, clock);
            List::new(items, |_| Vec::new())
        });
        self.cache = Cache {
            stamp: Some(stamp),
            lists: [conversations, work, knowledge],
            first_doc: docs
                .and_then(|rows| first_doc(&knowledge_tree(&rows, &teams)).map(str::to_owned)),
            new: self.held.as_ref().zip(threads).map_or(0, |(held, now)| {
                new_since(&held.at, now.iter().map(|t| (t.id, t.last_active_at)))
            }),
            unread: data.unread(),
            waiting: data.waiting(),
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
    fn clock(&self) -> Clock<'static> {
        let now_ms = self.moment.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64)
        });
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

    pub(crate) fn follow_address(&mut self) -> bool {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.follow(self.navigation.places.history.current())
        } else {
            false
        }
    }

    pub(crate) fn poll_sidebar(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.follow_address();
        let writing = self.writing();
        let clock = self.clock();
        let Some(sidebar) = &mut self.sidebar else {
            return false;
        };
        // Held before anything new is taken in.
        changed |= sidebar.hold(writing, clock);
        changed |= sidebar.data.poll();
        changed |= sidebar.sync(clock);
        changed |= self.start_at(tx);
        changed
    }

    fn writing(&self) -> bool {
        self.navigation.destination == Destination::Knowledge && self.navigation.knowledge.writing()
    }

    /// What bare `/conversations` or `/work` should be replaced by, if its list is ready.
    pub(crate) fn bare_home(&mut self) -> Option<Route> {
        let spine = match self.navigation.places.history.current() {
            Route {
                page: Page::Conversations,
                app: None,
            } => Spine::Conversations,
            Route {
                page: Page::Work,
                app: None,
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
        self.show(None, tx);
        true
    }

    /// What a section's bare address shows while there is nothing to open there. `None` when
    /// something else is on screen.
    pub(crate) fn bare(&self) -> Option<El> {
        let route = self.navigation.places.history.current();
        if route.app.is_some() || self.lost || self.overlaid() {
            return None;
        }
        match route.page {
            Page::Conversations | Page::Knowledge => Some(col()),
            // Work.tsx `WorkLanding`, unless a task is up.
            Page::Work if self.navigation.work.task_id().is_none() => Some(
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

    fn set_view(&mut self, spine: Spine, other: bool) {
        if let Some(sidebar) = &mut self.sidebar {
            *sidebar.views.get(spine) = other;
            sidebar.views.save(&self.profile);
        }
    }

    /// Until the bell has its own list, it opens and closes the Inbox screen.
    fn toggle_bell(&mut self, tx: &mut Tx) {
        if self.find.active {
            self.close_find(tx);
        }
        if self.navigation.destination == Destination::Inbox {
            self.close_screen(tx);
        } else {
            self.open_inbox(tx);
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
    if !k || !(event.mods.cmd || event.mods.ctrl) || !s.signed_in() || s.sidebar.is_none() {
        return false;
    }
    s.show_find(tx);
    true
}

/// One row, which opens its page.
fn row(spine: Spine, item: &Item, picked: Option<&str>, muted: bool) -> El {
    let route = spine.item(&item.id);
    let key = format!("row-{}", item.id);
    let row = nav::nrow(key, item, picked == Some(item.id.as_str()), muted).on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.go(route.clone(), tx);
        },
    );
    nav::nrow_wrap(row, None, nav::Dragging::No)
}

/// A section's rows. Only those in and near view are built.
fn rows(sidebar: &Sidebar, spine: Spine, order: bool, nothing: &'static str) -> Option<El> {
    fn item(s: &State, spine: Spine, order: bool, n: usize) -> Option<&Item> {
        let list = s.sidebar.as_ref()?.list(spine)?;
        list.items.get(*list.shown(order).get(n)?)
    }
    let list = sidebar.list(spine)?;
    let count = list.shown(order).len();
    if count == 0 {
        let words = list.empty(order, nothing);
        return (!words.is_empty()).then(|| nav::nav_empty(words));
    }
    let rows = col()
        .key(format!("rows-{}", spine.name().to_lowercase()))
        .w_full()
        .growth(GrowthSpec::default())
        .instant_changes()
        .virtual_rows(
            count,
            52., // about one row
            move |s: &State, n| {
                item(s, spine, order, n)
                    .map_or("", |i| i.id.as_str())
                    .into()
            },
            move |s: &State, n| {
                let Some(item) = item(s, spine, order, n) else {
                    return col();
                };
                let picked = picked(&s.navigation.places.history.current().page, spine);
                row(spine, item, picked, spine == Spine::Work && item.archived)
            },
        )
        .virtual_rows_version((sidebar.cache.stamp, order));
    Some(rows)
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
    let open = state.navigation.destination == Destination::Inbox && !state.find.active;
    let bell = nav::bell("bell", sidebar.cache.unread, open).on_press(State::toggle_bell);
    let spines = Spine::ALL.map(|s| {
        let yours = sidebar.yours(s);
        let key = format!("spine-{}", s.name().to_lowercase());
        nav::spine(key, s.name(), yours, s == spine)
            .on_press(move |state: &mut State, tx: &mut Tx| state.open_spine(s, tx))
    });
    let list = match spine {
        Spine::Conversations => conversations::list(sidebar, picked),
        Spine::Work => work::list(sidebar),
        Spine::Knowledge => knowledge::list(sidebar),
    };
    let me = matches!(&route.page, Page::Person { id, .. } if id == "me");
    let you = nav::nav_you(
        "open-you",
        &marks::initials(sidebar.data.your_name()),
        sidebar.cache.waiting,
        me,
    )
    .on_press(State::open_your_page);
    nav::nav([
        nav::nav_top(true, find, bell),
        nav::spines(spines),
        nav::nav_sep(),
        nav::nav_list(list),
        you,
    ])
    .w(theme().w_queue)
    .h_full()
}

#[cfg(test)]
#[path = "sidebar_tests.rs"]
mod tests;
