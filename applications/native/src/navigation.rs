use crate::design::controls::button;
use crate::{
    State,
    app::{Command, Session, Status},
    reader::{Query, Window},
    route::{AppRef, History, Page, Route},
};
use rune::{El, Tx, row};
use rune_http::Client;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender, TryRecvError},
};

/// The request never left this Mac.
pub const UNSENT: &str = "Workspace unavailable. Try again.";

pub type Result<T> = std::result::Result<T, &'static str>;
/// Returns whether the screen that asked has gone.
pub type Job = Box<dyn FnOnce(&Client, &Session, &dyn Fn() -> bool) -> bool + Send>;

// Each screen owns its request and output; only the worker touches credentials.
pub trait Request: Send + 'static {
    type Output: Send + 'static;
    /// A change the person asked for happens even after they leave the screen.
    fn writes(&self) -> bool {
        false
    }
    fn run(self, client: &Client, session: &Session) -> Result<Self::Output>;
    fn run_verified(
        self,
        client: &Client,
        session: &Session,
        _verified: &dyn Fn() -> bool,
    ) -> Result<Self::Output>
    where
        Self: Sized,
    {
        self.run(client, session)
    }
}

// Dropping Pending cancels a queued read before it touches the network
// and ensures a late reply can never reach a reset or replaced screen.
pub struct Pending<T> {
    receive: Receiver<Result<T>>,
    _alive: Arc<()>,
}

impl<T> Pending<T> {
    pub fn poll(slot: &mut Option<Self>, unavailable: &'static str) -> Option<Result<T>> {
        let result = match slot.as_ref()?.receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(unavailable),
        };
        *slot = None;
        Some(result)
    }

    #[cfg(test)]
    pub fn recv(&self) -> std::result::Result<Result<T>, mpsc::RecvError> {
        self.receive.recv()
    }

    #[cfg(test)]
    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> std::result::Result<Result<T>, mpsc::RecvTimeoutError> {
        self.receive.recv_timeout(timeout)
    }
}

pub fn dispatch<R: Request>(
    commands: &Sender<Command>,
    session: &Session,
    request: R,
) -> Option<Pending<R::Output>> {
    if session.user.is_empty() {
        return None;
    }
    let (reply, receive) = mpsc::channel();
    let alive = Arc::new(());
    let token = Arc::downgrade(&alive);
    let writes = request.writes();
    commands
        .send(Command::Screen(
            session.clone(),
            Box::new(move |client, session, verified| {
                if token.strong_count() == 0 && !writes {
                    return false;
                }
                if writes {
                    crate::transport::begin_write();
                }
                let result = if verified() {
                    let result = request.run_verified(client, session, verified);
                    if token.strong_count() == 0 {
                        return true;
                    }
                    // A write keeps its own answer. The screen is reset if the person changed.
                    if writes || verified() {
                        result
                    } else {
                        Err("Workspace changed. Try again.")
                    }
                } else {
                    Err(UNSENT)
                };
                reply.send(result).is_err()
            }),
        ))
        .ok()?;
    Some(Pending {
        receive,
        _alive: alive,
    })
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Destination {
    #[default]
    Home,
    People,
    Plugins,
    Work,
    Workflows,
    Inbox,
    Knowledge,
}

impl Destination {
    /// The button on the conversation list that leads here.
    fn home_button(self) -> Option<&'static str> {
        match self {
            Self::Home => None,
            Self::People => Some("home-people"),
            Self::Plugins => Some("home-plugins"),
            Self::Work => Some("home-work"),
            Self::Workflows => Some("home-workflows"),
            Self::Inbox => Some("home-inbox"),
            Self::Knowledge => Some("home-knowledge"),
        }
    }
}

/// What a history entry's screen needs to look the same on return.
#[derive(Default)]
pub(crate) struct Kept {
    work: Option<crate::work::ListState>,
    draft: String,
    /// The newer versions a review was reached through.
    rounds: Vec<(String, String)>,
}

#[derive(Default)]
pub(crate) struct Places {
    pub(crate) history: History<Kept>,
    owner: Option<(String, String)>,
    /// Unsaved document drafts parked when leaving Knowledge.
    doc_drafts: std::collections::HashMap<crate::knowledge::DraftKey, crate::knowledge::DocEditor>,
    /// The screen was locked away; the address is shown again once the person is back.
    pub(crate) resume: bool,
}

/// The screen of today that shows a page.
fn screen_of(page: &Page, me: &str) -> Destination {
    match page {
        Page::Work | Page::Task { .. } => Destination::Work,
        Page::Knowledge | Page::Document { .. } => Destination::Knowledge,
        Page::Person { id, open } if id == "me" || id == me => {
            if open.as_deref() == Some("start") {
                Destination::Inbox
            } else {
                Destination::Home
            }
        }
        Page::Person { .. } | Page::Team { .. } => Destination::People,
        Page::Workflow { .. } => Destination::Workflows,
        Page::Plugin { .. } => Destination::Plugins,
        _ => Destination::Home,
    }
}

/// What an address shows: the thing `?app=` names, else its page; and a message to stop at.
fn shown(route: Route) -> (Page, Option<String>) {
    match route.app {
        None => (route.page, None),
        Some(AppRef::Task(id)) => (Route::task(id).page, None),
        Some(AppRef::Document(id)) => (Route::document(id).page, None),
        Some(AppRef::Message { thread, id }) => (Route::conversation(thread).page, Some(id)),
    }
}

#[derive(Default)]
pub struct Navigation {
    #[cfg(target_os = "macos")]
    pub(crate) finder: Option<(std::path::PathBuf, crate::local::WindowLock)>,
    #[cfg(target_os = "macos")]
    pub(crate) welcome: Option<crate::onboarding::Welcome>,
    pub(crate) marked_open: Option<crate::seen::Opened>,
    pub destination: Destination,
    owner: Option<(String, String)>,
    pub(crate) places: Places,
    pub(crate) routines: crate::routines::Panel,
    pub(crate) inbox: crate::inbox::Panel,
    pub(crate) people: crate::people::Panel,
    pub(crate) plugins: crate::plugins::Panel,
    pub(crate) work: crate::work::Panel,
    pub(crate) knowledge: crate::knowledge::Panel,
}

impl Navigation {
    pub fn is_home(&self) -> bool {
        self.destination == Destination::Home
    }

    pub fn same_session(&self, status: &Status) -> bool {
        match (status, &self.owner) {
            (Ok(session), Some((workspace, user))) if !session.user.is_empty() => {
                workspace == &session.link.workspace && user == &session.user
            }
            _ => false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            #[cfg(target_os = "macos")]
            finder: self.finder.take(),
            places: std::mem::take(&mut self.places),
            ..Self::default()
        };
    }
}

impl State {
    pub(crate) fn open_destination(
        &mut self,
        destination: Destination,
        focus: &'static str,
        tx: &mut Tx,
    ) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        if session.user.is_empty() {
            return false;
        }
        let owner = (session.link.workspace.clone(), session.user.clone());
        self.save_edit();
        self.navigation.reset();
        self.navigation.destination = destination;
        self.navigation.owner = Some(owner);
        if destination == Destination::Knowledge {
            self.restore_doc_drafts();
        }
        tx.clear_text_selection();
        tx.focus(focus, false);
        true
    }

    /// Another workspace or person starts a new history. False while nobody is signed in.
    pub(crate) fn adopt_history(&mut self) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        if session.user.is_empty() {
            return false;
        }
        let owner = (session.link.workspace.clone(), session.user.clone());
        let places = &mut self.navigation.places;
        if places.owner.as_ref() != Some(&owner) {
            *places = Places {
                owner: Some(owner),
                ..Places::default()
            };
        }
        true
    }

    /// Whether a save in flight keeps the person here: no other task while one is being saved.
    fn stays(&self, target: Option<&Route>) -> bool {
        self.conversation.creating
            || (self.navigation.destination == Destination::Work
                && self.navigation.work.held()
                && target.is_some_and(|route| matches!(route.page, Page::Work | Page::Task { .. })))
    }

    fn restore_doc_drafts(&mut self) {
        let drafts = std::mem::take(&mut self.navigation.places.doc_drafts);
        self.navigation.knowledge.restore_drafts(drafts);
    }

    /// Keeps what the open screen would otherwise lose when left or suspended.
    pub(crate) fn save_kept(&mut self) {
        if !self.adopt_history() {
            return;
        }
        if self.navigation.is_home()
            && let Some(rounds) = self.rounds()
            && matches!(
                self.navigation.places.history.current().page,
                Page::Conversation {
                    review: Some(_),
                    ..
                }
            )
        {
            self.navigation.places.history.kept().rounds = rounds;
        }
        if self.navigation.destination == Destination::Work {
            let (list, draft) = (
                self.navigation.work.list_state(),
                self.navigation.work.draft().to_owned(),
            );
            if matches!(
                self.navigation.places.history.current().page,
                Page::Work | Page::Task { .. }
            ) {
                *self.navigation.places.history.kept() = Kept {
                    work: Some(list),
                    draft,
                    ..Kept::default()
                };
            }
        }
        if self.navigation.destination == Destination::Knowledge {
            let drafts = self.navigation.knowledge.stash_drafts();
            self.navigation.places.doc_drafts.extend(drafts);
        }
    }

    /// Readies the history for a move away from what is on screen.
    fn leaving(&mut self, target: Option<&Route>) -> bool {
        // A screen read for another person is dropped, not left.
        if !self.navigation.is_home() && !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return false;
        }
        if self.stays(target) || !self.adopt_history() {
            return false;
        }
        self.save_kept();
        true
    }

    /// A new history entry without changing the screen: its own code does that.
    pub(crate) fn record(&mut self, route: Route) -> bool {
        if !self.leaving(Some(&route)) {
            return false;
        }
        self.navigation.places.history.push(route);
        true
    }

    /// `navigate(to)`.
    pub(crate) fn go(&mut self, route: Route, tx: &mut Tx) -> bool {
        let entered = self.record(route);
        if entered {
            self.show(None, tx);
        }
        entered
    }

    /// Goes to a conversation and stops at one of its messages.
    pub(crate) fn go_to_message(&mut self, thread: String, message: Option<String>, tx: &mut Tx) {
        if self.record(Route::conversation(thread)) {
            self.show(message, tx);
        }
    }

    /// Goes there unless the address already is that.
    pub(crate) fn go_new(&mut self, route: Route, tx: &mut Tx) -> bool {
        if !self.leaving(Some(&route)) {
            return false;
        }
        if *self.navigation.places.history.current() != route {
            self.navigation.places.history.push(route);
        }
        self.show(None, tx);
        true
    }

    /// A link in the app: following one to where you are replaces the entry.
    pub(crate) fn follow(&mut self, href: &str, tx: &mut Tx) {
        let route = Route::parse(href);
        if !self.leaving(Some(&route)) {
            return;
        }
        let history = &mut self.navigation.places.history;
        if history.current().to_string() == href {
            history.replace(route);
        } else {
            history.push(route);
        }
        self.show(None, tx);
    }

    pub(crate) fn back(&mut self, tx: &mut Tx) -> bool {
        // A screen without an address lies over the current one: lifting it is the step back.
        let ours = self.navigation.is_home() || self.navigation.same_session(&self.status);
        if ours && self.adopt_history() && self.overlaid() {
            let lift = !self.conversation.creating;
            if lift {
                self.uncover(tx);
            }
            return lift;
        }
        let target = self.navigation.places.history.previous().cloned();
        let moved = target.is_some()
            && self.leaving(target.as_ref())
            && self.navigation.places.history.back();
        if moved {
            self.uncover(tx);
        }
        moved
    }

    pub(crate) fn forward(&mut self, tx: &mut Tx) -> bool {
        let target = self.navigation.places.history.next().cloned();
        let moved = target.is_some()
            && self.leaving(target.as_ref())
            && self.navigation.places.history.forward();
        if moved {
            self.uncover(tx);
        }
        moved
    }

    /// Back to a list: through history when that is where we came from.
    pub(crate) fn leave_to(&mut self, list: Route, tx: &mut Tx) {
        if self.navigation.places.history.previous() == Some(&list) {
            self.back(tx);
        } else {
            self.go(list, tx);
        }
    }

    /// The page Back would show.
    pub(crate) fn previous_page(&self) -> Option<&Page> {
        Some(&self.navigation.places.history.previous()?.page)
    }

    pub(crate) fn on_conversation(&self) -> bool {
        matches!(
            self.navigation.places.history.current().page,
            Page::Conversation { review: None, .. }
        )
    }

    pub(crate) fn open_your_page(&mut self, tx: &mut Tx) {
        self.go_new(Route::person("me"), tx);
    }

    /// Whether the screen is one without an address, lying over the current one.
    fn overlaid(&self) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let (page, _) = shown(self.navigation.places.history.current().clone());
        let screen = screen_of(&page, &session.user);
        self.find.active
            || self.navigation.destination != screen
            || (screen == Destination::People
                && matches!(page, Page::Person { .. })
                && !self.navigation.people.has_detail())
            || (screen == Destination::Home
                && (self.conversation.open != matches!(page, Page::NewConversation { .. })
                    || self.you.open != you_page(&page, &session.user)))
    }

    /// A screen's Back button and Escape.
    pub fn close_screen(&mut self, tx: &mut Tx) {
        if !self.navigation.is_home() && !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if !self.adopt_history() {
            return;
        }
        if !self.back(tx) && !self.overlaid() {
            self.go_new(Page::Conversations.into(), tx);
        }
    }

    /// Lifts the screen lying over the current address.
    fn uncover(&mut self, tx: &mut Tx) {
        // A conversation stays loaded underneath, where the person had scrolled it.
        let current = self.navigation.places.history.current();
        let loaded = current.app.is_none()
            && matches!(
                &current.page,
                Page::Conversation { id, review: None, .. } if self.reader.is_thread(id)
            );
        if loaded && (!self.navigation.is_home() || self.you.open) {
            let left = self.navigation.destination;
            if self.you.open {
                self.close_you(tx);
            }
            self.navigation.reset();
            tx.clear_text_selection();
            self.reader.refresh_now();
            if let Some(key) = left.home_button() {
                tx.focus(key, false);
            }
        } else {
            self.show(None, tx);
        }
    }

    /// Puts the current address on screen.
    pub(crate) fn show(&mut self, message: Option<String>, tx: &mut Tx) {
        let Ok(session) = &self.status else {
            return;
        };
        let me = session.user.clone();
        if me.is_empty() {
            return;
        }
        // Signed in, `/start` leads to the conversations.
        if self.navigation.places.history.current().page == Page::Start {
            self.navigation
                .places
                .history
                .replace(Page::Conversations.into());
        }
        let (page, named) = shown(self.navigation.places.history.current().clone());
        let message = message.or(named);
        let screen = screen_of(&page, &me);
        let left = self.navigation.destination;
        let was_plain = left == Destination::Home && !self.find.active && !self.you.open;
        self.find.active = false;
        self.find.purge();
        if self.you.open && !you_page(&page, &me) {
            self.close_you(tx);
        }
        if self.conversation.open && !matches!(page, Page::NewConversation { .. }) {
            self.conversation = Default::default();
        }
        if screen == Destination::Home && left != Destination::Home {
            self.navigation.reset();
            tx.clear_text_selection();
        }
        match page {
            Page::Conversations | Page::Start => {
                if self.reader.thread.is_some() {
                    self.navigate(Query::Recent);
                } else {
                    self.reader.refresh_now();
                }
                if let Some(key) = left.home_button() {
                    tx.focus(key, false);
                }
            }
            Page::NewConversation { .. } => {
                if !self.conversation.open {
                    self.open_conversation(tx);
                }
            }
            Page::Conversation {
                id, review: None, ..
            } => {
                if !was_plain || message.is_some() || !self.reader.is_thread(&id) {
                    tx.clear_text_selection();
                    let window = message.map_or(Window::Latest, Window::Match);
                    self.navigate(Query::Window(id, window));
                    tx.focus("recent", false);
                }
            }
            Page::Conversation {
                id,
                review: Some(review),
                ..
            } => {
                let rounds = self.navigation.places.history.kept().rounds.clone();
                self.show_card((id, review), rounds, tx);
            }
            Page::Person { id, .. } if screen == Destination::Home && (id == "me" || id == me) => {
                self.show_you(tx)
            }
            Page::Person { id, .. } if screen == Destination::People => {
                if left != Destination::People {
                    self.open_people(tx);
                }
                self.inspect_person(id, tx);
            }
            Page::Person { .. } => self.open_inbox(tx),
            Page::Team { .. } => self.open_people(tx),
            Page::Work => {
                if left == Destination::Work {
                    self.close_work_panel(tx);
                    self.load_work_list();
                } else if self.open_destination(Destination::Work, "work-query", tx) {
                    let list = self.navigation.places.history.kept().work.clone();
                    self.navigation.work.restore_list(list);
                    self.search_work();
                }
            }
            Page::Task { id, part } => {
                let task = part.unwrap_or(id);
                if left != Destination::Work {
                    if !self.open_destination(Destination::Work, "work-list", tx) {
                        return;
                    }
                    let list = self.navigation.places.history.kept().work.clone();
                    self.navigation.work.restore_list(list);
                }
                if self.navigation.work.task_id().as_deref() != Some(&task) {
                    self.open_work_task(task, false, tx);
                    let draft = self.navigation.places.history.kept().draft.clone();
                    if !draft.is_empty() {
                        self.navigation.work.set_draft(&draft);
                    }
                }
            }
            Page::Knowledge => {
                if left == Destination::Knowledge {
                    self.restore_doc_drafts();
                    self.close_knowledge_panel(tx);
                    self.load_knowledge_list(tx);
                } else {
                    self.open_knowledge_list(tx);
                }
            }
            Page::Document { id, .. } => {
                if left != Destination::Knowledge
                    && !self.open_destination(Destination::Knowledge, "knowledge-close-doc", tx)
                {
                    return;
                }
                self.restore_doc_drafts();
                if self.navigation.knowledge.opened_id() != Some(&id) {
                    self.open_knowledge_document(id, tx);
                }
            }
            Page::Workflow { id } => self.open_workflow_source((id, None), tx),
            Page::Plugin { team, .. } => {
                self.open_plugins(tx);
                self.navigation.plugins.want_team(team);
            }
        }
    }

    pub fn open_plugins(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Plugins, "plugins-query", tx) {
            self.refresh_plugins();
        }
    }

    pub fn open_knowledge(&mut self, tx: &mut Tx) {
        self.go_new(Page::Knowledge.into(), tx);
    }

    fn open_knowledge_list(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Knowledge, "knowledge-query", tx) {
            self.search_knowledge(tx);
        }
    }

    pub fn open_people(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::People, "people-query", tx) {
            self.search_people();
        }
    }

    pub fn open_work(&mut self, tx: &mut Tx) {
        self.go_new(Page::Work.into(), tx);
    }

    pub fn open_routines(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Workflows, "workflows-refresh", tx) {
            self.load_routines(tx);
        }
    }

    pub fn open_inbox(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Inbox, "inbox-back", tx) {
            self.refresh_inbox();
        }
    }

    pub fn suspend_screens(&mut self) {
        self.navigation.reset();
    }

    pub fn poll_screen(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.is_home() {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        match self.navigation.destination {
            Destination::Home => false,
            Destination::People => self.poll_people(tx),
            Destination::Plugins => self.poll_plugins(),
            Destination::Work => self.poll_work(tx),
            Destination::Workflows => self.poll_routines(tx),
            Destination::Inbox => self.poll_inbox(tx),
            Destination::Knowledge => self.poll_knowledge(tx),
        }
    }
}

/// Your own page, and the requests opened from it or a conversation: the You panel.
fn you_page(page: &Page, me: &str) -> bool {
    match page {
        Page::Person { id, open } => (id == "me" || id == me) && open.as_deref() != Some("start"),
        Page::Conversation { review, .. } => review.is_some(),
        _ => false,
    }
}

pub fn view(state: &State, base: El) -> El {
    match state.navigation.destination {
        Destination::Home => base,
        Destination::People => crate::people::view(state, base),
        Destination::Plugins => crate::plugins::view(state, base),
        Destination::Work => crate::work::view(state, base),
        Destination::Workflows => crate::routines::view(state, base),
        Destination::Inbox => crate::inbox::view(state, base),
        Destination::Knowledge => crate::knowledge::view(state, base),
    }
}

pub fn home(base: El) -> El {
    base.child(
        row()
            .gap(7.)
            .child(button("home-people", "People").on_press(State::open_people))
            .child(button("home-plugins", "Plugins").on_press(State::open_plugins))
            .child(button("home-work", "Work").on_press(State::open_work))
            .child(button("home-workflows", "Workflows").on_press(State::open_routines))
            .child(button("home-inbox", "Inbox").on_press(State::open_inbox))
            .child(button("home-knowledge", "Knowledge").on_press(State::open_knowledge)),
    )
}

use std::time::{Duration, Instant};
pub(crate) struct Quiet<T> {
    next: Option<Instant>,
    failures: u32,
    pending: Option<Pending<T>>,
}
impl<T> Default for Quiet<T> {
    fn default() -> Self {
        Self {
            next: None,
            failures: 0,
            pending: None,
        }
    }
}
impl<T: Send + 'static> Quiet<T> {
    pub(crate) fn poll<R: Request<Output = T>>(
        &mut self,
        now: Instant,
        commands: &Sender<Command>,
        session: &Session,
        request: impl FnOnce() -> R,
        mut wake: impl FnMut(Duration),
    ) -> Option<Result<T>> {
        let next = *self.next.get_or_insert(now + Duration::from_secs(5));
        if self.pending.is_none() {
            if now < next {
                wake(next - now);
                return None;
            }
            self.pending = dispatch(commands, session, request());
        }
        let reply = if self.pending.is_none() {
            Err("Workspace unavailable.")
        } else {
            Pending::poll(&mut self.pending, "Workspace unavailable.")?
        };
        self.failures = if reply.is_err() {
            (self.failures + 1).min(3)
        } else {
            0
        };
        let delay = Duration::from_secs((5 << self.failures).min(30));
        self.next = Some(now + delay);
        wake(delay);
        Some(reply)
    }
}

impl State {
    pub(crate) fn poll_visible_lists(&mut self, tx: &mut Tx) -> bool {
        if !tx.window_visible() || !self.navigation.same_session(&self.status) {
            self.navigation.work.cancel_refresh();
            self.navigation.inbox.cancel_refresh();
            return false;
        }
        match self.navigation.destination {
            Destination::Work => self.refresh_visible_work(tx),
            Destination::Inbox => self.refresh_visible_inbox(tx),
            _ => false,
        }
    }
}

#[cfg(test)]
impl<T> Quiet<T> {
    pub(crate) fn make_due(&mut self) {
        self.next = Some(Instant::now());
    }
    pub(crate) fn in_flight(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
pub(crate) mod refresh_tests {
    use super::*;
    use crate::work::tests::{read_http, write_http};
    use std::{
        collections::HashMap,
        net::TcpListener,
        sync::Mutex,
        thread,
        time::{Duration, Instant},
    };

    // One screen against a real HTTP server whose answers a test can change.
    // An action without an answer fails with a 500.
    pub(crate) struct Live {
        pub(crate) rt: rune::Runtime<State>,
        jobs: Receiver<Command>,
        answers: Arc<Mutex<HashMap<String, String>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }
    impl Live {
        pub(crate) fn new() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let (mut state, jobs) = crate::work::tests::state();
            state.status.as_mut().unwrap().link.endpoint =
                crate::local::Endpoint::Local(listener.local_addr().unwrap().port());
            let answers = Arc::new(Mutex::new(HashMap::<String, String>::new()));
            let asked = Arc::new(Mutex::new(Vec::new()));
            let (replies, log) = (answers.clone(), asked.clone());
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let request = read_http(&mut stream);
                    let path = request.split(' ').nth(1).unwrap();
                    let name = path.rsplit('/').next().unwrap().to_owned();
                    let answer = replies.lock().unwrap().get(&name).cloned();
                    log.lock().unwrap().push(name);
                    match answer {
                        Some(data) => write_http(
                            &mut stream,
                            "200 OK",
                            &format!(r#"{{"ok":true,"data":{data}}}"#),
                        ),
                        None => write_http(&mut stream, "500 Error", "{}"),
                    }
                }
            });
            let mut rt =
                rune::Runtime::new(state, crate::view, (900., 1600.), rune::Env::new(false, 2.));
            rt.frame(1.);
            Self {
                rt,
                jobs,
                answers,
                asked,
            }
        }
        pub(crate) fn answer(&self, action: &str, data: &str) {
            self.answers
                .lock()
                .unwrap()
                .insert(action.into(), data.into());
        }
        pub(crate) fn fail(&self, action: &str) {
            self.answers.lock().unwrap().remove(action);
        }
        pub(crate) fn asked(&self) -> Vec<String> {
            std::mem::take(&mut *self.asked.lock().unwrap())
        }
        // The app's own poll hook, then a drawn frame.
        pub(crate) fn poll(&mut self) -> bool {
            let mut changed = false;
            self.rt.update(|s, tx| changed = crate::poll(s, 0., tx));
            self.rt.frame(1.);
            changed
        }
        pub(crate) fn poll_hidden(&mut self) {
            self.rt.update(|s, tx| {
                tx.window_hidden = true;
                crate::poll(s, 0., tx);
            });
        }
        // Answer every queued request without polling, as the worker thread does.
        pub(crate) fn work(&self) -> usize {
            let client = Client::with_config(
                rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None),
            );
            let mut count = 0;
            for command in self.jobs.try_iter() {
                let Command::Screen(session, job) = command else {
                    continue;
                };
                job(&client, &session, &|| true);
                count += 1;
            }
            count
        }
        pub(crate) fn settle(&mut self) {
            while self.work() > 0 {
                self.poll();
            }
        }
        pub(crate) fn click(&mut self, key: &str) {
            let (x, y) = self.rt.find(key).expect(key);
            self.rt.pointer_down(x, y);
            self.rt.pointer_up(x, y);
            self.rt.frame(1.);
        }
        pub(crate) fn focus(&mut self, key: &'static str) {
            self.rt.update(move |_, tx| tx.focus(key, false));
            self.rt.frame(1.);
        }
        pub(crate) fn focused(&self) -> Option<String> {
            crate::work::tests::focused_key(&self.rt)
        }
        // Painted text and button labels, top to bottom.
        pub(crate) fn shown(&self) -> Vec<String> {
            let mut out: Vec<_> = self
                .rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.rect[2] > 0. && e.rect[3] > 0.)
                .filter_map(|e| Some((e.rect[1], e.text?)))
                .collect();
            out.sort_by(|a, b| a.0.total_cmp(&b.0));
            out.into_iter().map(|(_, text)| text).collect()
        }
        pub(crate) fn shows(&self, text: &str) -> bool {
            self.shown().iter().any(|t| t == text)
        }
    }

    struct Answered(bool);
    impl Request for Answered {
        type Output = u32;
        fn writes(&self) -> bool {
            self.0
        }
        fn run(self, _: &Client, _: &Session) -> Result<u32> {
            Err("Save not confirmed")
        }
    }
    #[test]
    fn a_write_keeps_its_own_answer_when_the_workspace_drops() {
        let (state, jobs) = crate::work::tests::state();
        let session = state.status.unwrap();
        let commands = state.commands.unwrap();
        let answer = |writes, reachable: &'static [bool]| {
            let pending = dispatch(&commands, &session, Answered(writes)).unwrap();
            let Command::Screen(s, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            let asked = std::cell::Cell::new(0);
            job(&Client::new(), &s, &|| {
                asked.set(asked.get() + 1);
                reachable[asked.get() - 1]
            });
            pending.recv().unwrap().unwrap_err()
        };
        assert_eq!(answer(true, &[true, false]), "Save not confirmed");
        assert_eq!(
            answer(false, &[true, false]),
            "Workspace changed. Try again."
        );
        assert_eq!(answer(true, &[false]), UNSENT);
    }

    struct RequestNumber(u32);
    impl Request for RequestNumber {
        type Output = u32;
        fn run(self, _: &Client, _: &Session) -> Result<u32> {
            Ok(self.0)
        }
    }
    #[test]
    fn refresh_waits_backs_off_and_can_drop_a_late_response() {
        let (state, jobs) = crate::work::tests::state();
        let session = state.status.unwrap();
        let commands = state.commands.unwrap();
        let mut quiet = Quiet::default();
        let start = Instant::now();
        let run = |quiet: &mut Quiet<u32>, seconds| {
            quiet.poll(
                start + Duration::from_secs(seconds),
                &commands,
                &session,
                || RequestNumber(7),
                |_| {},
            )
        };
        assert_eq!(run(&mut quiet, 0), None);
        assert!(jobs.try_recv().is_err());
        run(&mut quiet, 5);
        let Command::Screen(s, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        run(&mut quiet, 6);
        assert!(jobs.try_recv().is_err());
        drop(job);
        assert!(matches!(run(&mut quiet, 7), Some(Err(_))));
        run(&mut quiet, 12);
        assert!(jobs.try_recv().is_err());
        run(&mut quiet, 17);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&Client::new(), &s, &|| true);
        assert_eq!(run(&mut quiet, 18), Some(Ok(7)));
        run(&mut quiet, 23);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        quiet = Quiet::default();
        job(&Client::new(), &s, &|| panic!("stale request sent"));
        assert_eq!(run(&mut quiet, 24), None);
    }
}

#[cfg(test)]
mod walk_tests {
    use super::{refresh_tests::Live, *};

    fn at(live: &Live) -> (String, Destination) {
        let navigation = &live.rt.state.navigation;
        (
            navigation.places.history.current().to_string(),
            navigation.destination,
        )
    }

    #[test]
    fn back_and_forward_walk_the_screens_and_keep_what_was_being_written() {
        use Destination::{Home, Knowledge, People, Work};
        let mut live = Live::new();
        let rt = &mut live.rt;
        rt.update(|s, tx| {
            s.go(Route::conversation("th"), tx);
            s.go(Route::task("t1"), tx);
            s.navigation.work.set_draft("Half a note");
            s.go(Route::document("d1"), tx);
            s.go(Route::person("mira"), tx);
        });
        assert_eq!(at(&live), ("/people/mira".into(), People));
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(at(&live), ("/knowledge/d1".into(), Knowledge));
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(at(&live), ("/work/t1".into(), Work));
        assert_eq!(live.rt.state.navigation.work.draft(), "Half a note");
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(at(&live), ("/conversations/th".into(), Home));
        assert!(live.rt.state.reader.is_thread("th"));
        live.rt.update(|s, tx| assert!(s.forward(tx)));
        assert_eq!(at(&live), ("/work/t1".into(), Work));
        assert_eq!(live.rt.state.navigation.work.draft(), "Half a note");

        // Back first lifts a screen that has no address of its own.
        live.rt.update(|s, tx| {
            s.open_routines(tx);
            assert!(s.back(tx));
        });
        assert_eq!(at(&live), ("/work/t1".into(), Work));

        // Going somewhere after going back drops what was ahead.
        live.rt.update(|s, tx| {
            s.go(Route::task("t2"), tx);
            assert!(!s.forward(tx));
        });

        // Another person starts with nothing to go back to.
        live.rt.update(|s, tx| {
            s.status.as_mut().unwrap().user = "other".into();
            assert!(s.adopt_history());
            assert!(!s.back(tx));
        });
        assert_eq!(
            live.rt.state.navigation.places.history.current(),
            &Route::default()
        );
    }

    #[test]
    fn links_open_the_screen_their_address_names() {
        use Destination::{Home, Inbox, Knowledge, People, Plugins, Work, Workflows};
        let mut live = Live::new();
        for (href, address, screen) in [
            ("/work/t1?part=t2", "/work/t1?part=t2", Work),
            ("/knowledge/d1", "/knowledge/d1", Knowledge),
            ("/people/mira", "/people/mira", People),
            ("/teams/Olsen%20Labs", "/teams/Olsen%20Labs", People),
            ("/workflows/w1", "/workflows/w1", Workflows),
            ("/plugins/notes?team=t1", "/plugins/notes?team=t1", Plugins),
            ("/people/me?open=start", "/people/me?open=start", Inbox),
            (
                "/conversations/th?app=task%3At1",
                "/conversations/th?app=task%3At1",
                Work,
            ),
            ("/start", "/conversations", Home),
            ("/settings", "/conversations", Home),
        ] {
            live.rt.update(|s, tx| s.follow(href, tx));
            assert_eq!(at(&live), (address.into(), screen), "{href}");
        }
        // A link to where you are takes its place.
        live.rt.update(|s, tx| {
            s.follow("/work/t1", tx);
            let before = s.navigation.places.history.previous().cloned();
            s.follow("/work/t1", tx);
            assert_eq!(s.navigation.places.history.previous().cloned(), before);
        });
    }

    #[test]
    fn direct_task_loads_team_name_and_uncover_keeps_app_param() {
        let mut live = Live::new();
        live.answer(
            "open_task",
            r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","description":null,"doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v1"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}"#,
        );
        live.answer(
            "open_user",
            r#"{"user":{"id":"u","teams":[{"id":"team-1","name":"Product"}]}}"#,
        );
        // Opening a task directly (without visiting Work list) resolves its team name.
        live.rt.update(|s, tx| {
            s.go(Route::conversation("th"), tx);
            s.follow("/conversations/th?app=task%3At1", tx);
        });
        live.settle();
        assert!(live.shows("Team: Product"), "{:?}", live.shown());
        assert!(!live.shows("Team: Team name unavailable"));

        // Lifting an overlay over `/conversations/th?app=task%3At1` keeps the task, not the thread.
        live.rt.update(|s, tx| {
            s.open_inbox(tx);
            assert!(s.back(tx));
        });
        assert_eq!(
            at(&live),
            ("/conversations/th?app=task%3At1".into(), Destination::Work)
        );
    }

    #[test]
    fn document_draft_survives_back_forward_and_sleep_and_drops_on_user_switch() {
        let mut live = Live::new();
        live.answer(
            "open_document",
            r#"{"document":{"id":"d1","title":"Plan","body":"Old","format":"markdown","version":1,"updatedBy":"u","scopeKind":"factory","scopeId":null},"ancestors":[],"children":[]}"#,
        );
        live.rt.update(|s, tx| {
            s.go(Route::document("d1"), tx);
        });
        live.settle();
        live.rt.update(|s, tx| {
            s.edit_knowledge(false, tx);
            s.navigation.knowledge.edit_body_for_test("Unsaved notes");
        });
        // Leave Knowledge via Back, then Forward back: draft is still parked for d1.
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(at(&live), ("/conversations".into(), Destination::Home));
        live.rt.update(|s, tx| assert!(s.forward(tx)));
        live.settle();
        live.rt.update(|s, tx| s.edit_knowledge(false, tx));
        assert_eq!(
            live.rt.state.navigation.knowledge.edit_body_text_for_test(),
            "Unsaved notes"
        );

        // Sleep and wake keep Work and Knowledge drafts and restore the screen.
        let status = live.rt.state.status.clone();
        live.rt.update(|s, tx| {
            crate::power(s, rune::PowerEvent::WillSleep, tx);
            assert!(s.navigation.is_home());
            s.status = status.clone();
            assert!(crate::poll(s, 0., tx));
        });
        live.settle();
        assert_eq!(at(&live), ("/knowledge/d1".into(), Destination::Knowledge));
        live.rt.update(|s, tx| s.edit_knowledge(false, tx));
        assert_eq!(
            live.rt.state.navigation.knowledge.edit_body_text_for_test(),
            "Unsaved notes"
        );

        // Another person never inherits the previous person's stashed drafts.
        live.rt.update(|s, tx| {
            s.save_kept();
            s.status.as_mut().unwrap().user = "other".into();
            assert!(s.adopt_history());
            assert!(s.navigation.places.doc_drafts.is_empty());
            assert!(!s.back(tx));
        });
    }

    #[test]
    fn back_cancels_in_flight_reads_and_people_list_is_overlaid() {
        let mut live = Live::new();
        live.answer(
            "open_task",
            r#"{"task":{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Late task","description":null,"doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":null,"reasons":[],"paused":null,"need":null,"updatedAt":"v1"},"ancestors":[],"children":[],"openBelow":{"input":0,"review":0},"threadId":"th"}"#,
        );
        // Back while open_task is still in flight drops the read before it can land.
        live.rt.update(|s, tx| {
            s.go(Route::task("t1"), tx);
            assert!(s.back(tx));
        });
        live.settle();
        assert_eq!(at(&live), ("/conversations".into(), Destination::Home));
        assert!(live.asked().is_empty());

        // Closing person detail from /people/a -> /people/b leaves the People list overlaid over /people/a.
        live.rt.update(|s, tx| {
            s.go(Route::person("a"), tx);
            s.go(Route::person("b"), tx);
            s.close_detail(tx);
            assert!(s.back(tx));
        });
        assert_eq!(at(&live), ("/people/a".into(), Destination::People));
        assert!(live.rt.state.navigation.people.has_detail());
    }
}
