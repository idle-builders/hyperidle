use crate::{
    State,
    app::{Command, Session, Status},
    reader::button,
};
use rune::{El, Tx, row};
use rune_http::Client;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender, TryRecvError},
};

pub type Result<T> = std::result::Result<T, &'static str>;
pub type Job = Box<dyn FnOnce(&Client, &Session, &dyn Fn() -> bool) + Send>;

// Each screen owns its request and output; only the worker touches credentials.
pub trait Request: Send + 'static {
    type Output: Send + 'static;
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

// Dropping Pending cancels a queued worker job before it touches the network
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
    commands
        .send(Command::Screen(
            session.clone(),
            Box::new(move |client, session, verified| {
                if token.strong_count() == 0 {
                    return;
                }
                let result = if verified() {
                    let result = request.run_verified(client, session, verified);
                    if token.strong_count() == 0 {
                        return;
                    }
                    if verified() {
                        result
                    } else {
                        Err("Workspace changed. Try again.")
                    }
                } else {
                    Err("Workspace unavailable. Try again.")
                };
                let _ = reply.send(result);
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
    fn return_key(self) -> Option<&'static str> {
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

#[derive(Default)]
pub struct Navigation {
    pub(crate) marked_open: Option<crate::seen::Opened>,
    pub destination: Destination,
    owner: Option<(String, String)>,
    pub(crate) inbox_return: Option<String>,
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
        *self = Self::default();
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
        self.find.clear_return();
        self.navigation.reset();
        self.navigation.destination = destination;
        self.navigation.owner = Some(owner);
        tx.clear_text_selection();
        tx.focus(focus, false);
        true
    }

    pub fn close_screen(&mut self, tx: &mut Tx) {
        if !self.navigation.is_home() && !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        if self.return_to_inbox(tx) {
            return;
        }
        if self.find.can_go_back() {
            self.show_find(tx);
            return;
        }
        let return_key = self.navigation.destination.return_key();
        self.navigation.reset();
        self.reader.refresh_now();
        tx.clear_text_selection();
        if let Some(key) = return_key {
            tx.focus(key, false);
        }
    }

    pub fn open_plugins(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Plugins, "plugins-query", tx) {
            self.refresh_plugins();
        }
    }

    pub fn open_knowledge(&mut self, tx: &mut Tx) {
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
        if self.open_destination(Destination::Work, "work-query", tx) {
            self.search_work();
        }
    }

    pub fn open_routines(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Workflows, "workflows-refresh", tx) {
            self.load_routines(tx);
        }
    }

    pub(crate) fn return_to_inbox(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.inbox_return.is_none() {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let Some(key) = self.navigation.inbox_return.take() else {
            return false;
        };
        if self.open_destination(Destination::Inbox, "inbox-back", tx) {
            self.refresh_inbox_focus(key);
        }
        true
    }

    pub fn open_inbox(&mut self, tx: &mut Tx) {
        if self.open_destination(Destination::Inbox, "inbox-back", tx) {
            self.refresh_inbox();
        }
    }

    pub fn suspend_screens(&mut self) {
        self.find.clear_return();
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
