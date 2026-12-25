use crate::design::controls::button;
use crate::{
    State,
    app::{Command, Session, Status},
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
    #[cfg(target_os = "macos")]
    pub(crate) finder: Option<(std::path::PathBuf, crate::local::WindowLock)>,
    #[cfg(target_os = "macos")]
    pub(crate) welcome: Option<crate::onboarding::Welcome>,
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
        *self = Self {
            #[cfg(target_os = "macos")]
            finder: self.finder.take(),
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
