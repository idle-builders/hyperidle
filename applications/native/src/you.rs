use crate::design::controls::{Css, button};
use crate::route::Route;
use crate::{
    State,
    app::{Command, Session, Status},
    asks::{self, Content, Cursor, Detail, Failure, Kind, Page, Resolution},
    decision::{Outcome, Target},
    draft::Record,
    local::json,
};
use rune::{El, ScrollSpec, Tx, col};
use rune_http::Client;
use rune_json::Value;
use std::{
    fs::{DirBuilder, File},
    io::{self, ErrorKind},
    os::unix::fs::DirBuilderExt,
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};

type Address = (String, String);
type Result<T> = std::result::Result<T, Problem>;

const READ_ERROR: &str = "Could not load request. Reload to try again.";

#[derive(Debug, PartialEq)]
pub enum Problem {
    Access,
    Read,
    TooLarge,
    Storage,
}

impl From<io::Error> for Problem {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

pub enum Action {
    Open,
    Refresh,
    Send(Arc<Detail>, String),
    Retry(Arc<Detail>),
    Discard,
}

pub enum Request {
    List(Option<Cursor>),
    Card(Address, Action),
}

pub enum Output {
    List(Page, Vec<Address>),
    Card {
        card: Option<Detail>,
        record: Option<Record>,
        resolution: Option<Resolution>,
        outcome: Option<Outcome>,
    },
    Denied(Address),
    Authentication,
}

pub type Reply = Sender<Result<Output>>;

fn eligible(card: &Detail, user: &str, option: &str) -> bool {
    !user.is_empty()
        && card.sender_id != user
        && card.resolved_at.is_none()
        && matches!(&card.content, Content::Questionnaire { options, .. }
            if options.iter().any(|o| o == option))
}

fn ensure_decisions_dir(profile: &Path) -> io::Result<()> {
    let dir = profile.join("decisions");
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => File::open(profile)?.sync_all(),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn recovery(profile: &Path, session: &Session, add: Option<&Address>) -> Result<Vec<Address>> {
    let dir = profile.join("decisions");
    let scope = session.scope("you-recovery");
    let mut addresses = Vec::new();
    let mut had_record = false;
    let mut raw_len = 0;
    if let Some(record) = scope.load(&dir)? {
        had_record = true;
        let value = json(&record.text).ok_or(Problem::Storage)?;
        let rows = value.as_array().ok_or(Problem::Storage)?;
        raw_len = rows.len();
        for row in rows {
            let thread = row
                .get("thread")
                .and_then(Value::as_str)
                .ok_or(Problem::Storage)?;
            let message = row
                .get("message")
                .and_then(Value::as_str)
                .ok_or(Problem::Storage)?;
            if Target::new(profile, session, thread, message)
                .load()?
                .is_some_and(|r| r.key.is_some())
            {
                let address = (thread.into(), message.into());
                if !addresses.contains(&address) {
                    addresses.push(address);
                }
            }
        }
    }
    let save_rows = |items: &[Address]| -> Result<()> {
        ensure_decisions_dir(profile)?;
        let rows = items
            .iter()
            .map(|(thread, message)| {
                Value::Object(vec![
                    ("thread".into(), thread.as_str().into()),
                    ("message".into(), message.as_str().into()),
                ])
            })
            .collect();
        scope.save(
            &dir,
            &Record {
                text: Value::Array(rows).to_string(),
                key: None,
            },
        )?;
        Ok(())
    };
    if let Some(address) = add {
        if !addresses.contains(address) {
            addresses.push(address.clone());
        }
        save_rows(&addresses)?;
    } else if had_record && addresses.len() != raw_len {
        if addresses.is_empty() {
            scope.clear(&dir)?;
        } else {
            save_rows(&addresses)?;
        }
    }
    Ok(addresses)
}

impl Request {
    pub fn run(
        self,
        profile: &Path,
        session: &Session,
        client: &Client,
        verified: impl Fn() -> bool,
    ) -> Result<Output> {
        let Self::Card(address, action) = self else {
            let Self::List(before) = self else {
                unreachable!()
            };
            let page =
                asks::list_requests(&session.link, 20, before.as_ref()).map_err(read_problem)?;
            return Ok(Output::List(page, recovery(profile, session, None)?));
        };
        let (thread, message) = &address;
        let target = Target::new(profile, session, thread, message);
        let read = || asks::read_message(&session.link, thread, message).map_err(read_problem);
        let deny = || -> Result<Output> {
            if !verified() {
                return Ok(Output::Authentication);
            }
            target.discard()?;
            let _ = recovery(profile, session, None);
            Ok(Output::Denied(address.clone()))
        };
        let mut card = match read() {
            Ok(card) if !matches!(card.content, Content::Unavailable) => Some(card),
            Ok(_) | Err(Problem::Access) => return deny(),
            Err(error) => return Err(error),
        };
        if !verified() {
            return Ok(Output::Authentication);
        }
        let outcome = match action {
            Action::Refresh => None,
            Action::Open => {
                if target.load()?.is_some_and(|record| record.key.is_some()) {
                    Some(target.reconcile(client)?)
                } else {
                    None
                }
            }
            Action::Send(shown, choice) => {
                let current = card.as_ref().unwrap();
                if current != shown.as_ref() || !eligible(current, &session.user, &choice) {
                    Some(Outcome::Stale)
                } else {
                    target.save_draft(&choice)?;
                    recovery(profile, session, Some(&address))?;
                    Some(target.send(client)?)
                }
            }
            Action::Retry(shown) => {
                let pending = target
                    .load()?
                    .filter(|record| record.key.is_some())
                    .ok_or(Problem::Storage)?;
                let choice = saved_choice(&pending).ok_or(Problem::Storage)?;
                let current = card.as_ref().unwrap();
                if current != shown.as_ref() || !eligible(current, &session.user, &choice) {
                    let checked = target.reconcile(client)?;
                    if matches!(
                        checked,
                        Outcome::Sent { .. } | Outcome::Denied | Outcome::Authentication
                    ) {
                        Some(checked)
                    } else {
                        Some(Outcome::Stale)
                    }
                } else {
                    Some(target.retry(client)?)
                }
            }
            Action::Discard => {
                target.discard()?;
                let _ = recovery(profile, session, None);
                None
            }
        };
        match outcome {
            Some(Outcome::Authentication) => return Ok(Output::Authentication),
            Some(Outcome::Denied) => {
                let _ = recovery(profile, session, None);
                return Ok(Output::Denied(address));
            }
            Some(Outcome::Sent { .. }) => {
                let _ = recovery(profile, session, None);
                match read() {
                    Ok(next) if !matches!(next.content, Content::Unavailable) => card = Some(next),
                    Ok(_) | Err(Problem::Access) => return deny(),
                    Err(_) => card = None,
                }
            }
            Some(Outcome::Stale | Outcome::Refused(_)) => {
                let _ = recovery(profile, session, None);
                match read() {
                    Ok(next) if !matches!(next.content, Content::Unavailable) => card = Some(next),
                    Ok(_) | Err(Problem::Access) => return deny(),
                    Err(error) => return Err(error),
                }
            }
            _ => {}
        }
        let resolution = card.as_ref().and_then(|current| current.resolution.clone());
        Ok(Output::Card {
            card,
            record: target.load()?,
            resolution,
            outcome,
        })
    }
}

fn read_problem(failure: Failure) -> Problem {
    match failure {
        Failure::Unavailable => Problem::Access,
        Failure::TooLarge => Problem::TooLarge,
        _ => Problem::Read,
    }
}

struct Pending {
    label: String,
    choice: Option<String>,
}

fn same_identity(status: &Status, workspace: &str, user: &str) -> bool {
    status
        .as_ref()
        .is_ok_and(|s| !s.user.is_empty() && s.link.workspace == workspace && s.user == user)
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    generation: u64,
    address: Option<Address>,
    before: Option<Cursor>,
    last_item: Option<String>,
    list_order: Vec<String>,
    page: Option<Page>,
    recovery: Vec<Address>,
    card: Option<Arc<Detail>>,
    card_owner: Option<(String, String)>,
    resolution: Option<Resolution>,
    pending: Option<Pending>,
    sending: bool,
    reply: Option<(u64, Receiver<Result<Output>>)>,
    refresh: Option<(u64, Receiver<Result<Output>>)>,
    /// What is shown has been asked for, and nothing has changed since.
    current: bool,
    notice: Option<String>,
    blocked: bool,
}

impl Panel {
    /// The request list, not one request.
    pub(crate) fn on_list(&self) -> bool {
        self.open && self.address.is_none()
    }

    fn card_matches_session(&self, status: &Status) -> bool {
        self.card_owner
            .as_ref()
            .is_none_or(|(ws, user)| same_identity(status, ws, user))
    }

    fn replace_card(&mut self, card: Option<Detail>, owner: Option<(String, String)>) {
        if self.card.as_deref() != card.as_ref() || self.card_owner != owner {
            self.card = card.map(Arc::new);
            self.card_owner = self.card.as_ref().and(owner);
        }
    }

    pub(crate) fn card_thread(&self) -> Option<&str> {
        self.address.as_ref().map(|(thread, _)| thread.as_str())
    }

    pub fn refresh_now(&mut self) {
        self.current = false;
    }
}

impl State {
    fn set_you_card(&mut self, card: Option<Detail>) {
        let owner = card.as_ref().and_then(|_| {
            self.status
                .as_ref()
                .ok()
                .filter(|s| !s.user.is_empty())
                .map(|s| (s.link.workspace.clone(), s.user.clone()))
        });
        self.you.replace_card(card, owner);
    }

    pub fn suspend_you(&mut self) {
        self.you = Panel {
            open: self.you.open,
            generation: self.you.generation.wrapping_add(1),
            ..Panel::default()
        };
    }

    pub fn open_you(&mut self) {
        let generation = self.you.generation.wrapping_add(1);
        self.you = Panel {
            open: true,
            generation,
            ..Panel::default()
        };
        self.request_you(Request::List(None));
    }

    fn return_to_list(&mut self, tx: &mut Tx) {
        tx.clear_text_selection();
        let generation = self.you.generation.wrapping_add(1);
        let last_item = self.you.last_item.clone();
        let list_order = std::mem::take(&mut self.you.list_order);
        self.you = Panel {
            open: true,
            generation,
            last_item,
            list_order,
            ..Panel::default()
        };
        self.request_you(Request::List(None));
    }

    pub(crate) fn close_you(&mut self, tx: &mut Tx) {
        tx.clear_text_selection();
        let generation = self.you.generation.wrapping_add(1);
        self.you = Panel {
            generation,
            ..Panel::default()
        };
        self.reader.refresh_now();
    }

    fn request_you(&mut self, request: Request) {
        self.you.generation = self.you.generation.wrapping_add(1);
        self.you.refresh = None;
        self.you.sending = matches!(
            request,
            Request::Card(_, Action::Send(..) | Action::Retry(_))
        );
        self.you.reply = self.dispatch_you(request);
        self.you.current = true;
        if self.you.reply.is_none() {
            self.you.sending = false;
        }
    }

    fn dispatch_you(&self, request: Request) -> Option<(u64, Receiver<Result<Output>>)> {
        let (Ok(session), Some(worker)) = (&self.status, &self.commands) else {
            return None;
        };
        if session.user.is_empty() {
            return None;
        }
        let (send, receive) = mpsc::channel();
        worker
            .send(Command::You(session.clone(), request, send))
            .ok()?;
        Some((self.you.generation, receive))
    }

    /// The request list on your own page.
    pub(crate) fn show_you(&mut self, tx: &mut Tx) {
        if !self.you.open {
            self.open_you();
            tx.focus("you-back", false);
        } else if self.you.address.is_some() {
            self.return_to_list(tx);
        }
    }

    /// A question, opened from the list. Back leads to the list again.
    fn open_question(&mut self, address: Address, tx: &mut Tx) {
        if address.0.trim().is_empty()
            || address.1.trim().is_empty()
            || !self.record(Route::person("me"))
        {
            return;
        }
        self.you.last_item = Some(address.1.clone());
        self.you.list_order = self
            .you
            .page
            .iter()
            .flat_map(|page| &page.items)
            .map(|item| item.cursor.message_id.clone())
            .collect();
        self.you.address = Some(address.clone());
        self.set_you_card(None);
        self.you.resolution = None;
        self.you.pending = None;
        self.you.notice = None;
        self.you.blocked = false;
        self.you.current = false;
        tx.clear_text_selection();
        tx.focus("you-back", false);
        self.request_you(Request::Card(address, Action::Open));
    }

    fn page_list(&mut self, before: Option<Cursor>) {
        self.you.before = before.clone();
        self.you.current = false;
        self.request_you(Request::List(before));
    }

    fn act_you(&mut self, action: Action) {
        if self.you.reply.is_none()
            && let Some(address) = self.you.address.clone()
        {
            self.request_you(Request::Card(address, action));
        }
    }

    fn send_you(&mut self, choice: String) {
        if !self.you.blocked
            && self.you.pending.is_none()
            && self.you.card_matches_session(&self.status)
            && let (Some(card), Ok(session)) = (&self.you.card, &self.status)
            && eligible(card, &session.user, &choice)
        {
            self.act_you(Action::Send(Arc::clone(card), choice));
        }
    }

    fn retry_you(&mut self) {
        if !self.you.blocked
            && self.you.card_matches_session(&self.status)
            && let (Some(card), Some(pending), Ok(session)) =
                (&self.you.card, &self.you.pending, &self.status)
            && let Some(choice) = &pending.choice
            && eligible(card, &session.user, choice)
        {
            self.act_you(Action::Retry(Arc::clone(card)));
        }
    }

    pub fn poll_you(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if !self.you.open {
            return changed;
        }
        if let Some((generation, result)) = received(&mut self.you.refresh) {
            changed = true;
            if generation == self.you.generation {
                self.accept_you(result, true, tx);
            } else {
                match result {
                    Ok(Output::Authentication) => self.accept_you(result, true, tx),
                    Ok(Output::Denied((thread, _))) => {
                        self.refresh_after_send(&thread);
                    }
                    _ => {}
                }
            }
        }
        if let Some((generation, result)) = received(&mut self.you.reply) {
            changed = true;
            self.you.sending = false;
            if generation == self.you.generation {
                self.accept_you(result, false, tx);
            } else {
                match result {
                    Ok(Output::Authentication) => self.accept_you(result, false, tx),
                    Ok(Output::Denied((thread, _))) => {
                        self.refresh_after_send(&thread);
                    }
                    _ => {}
                }
            }
        }
        if self.you.open
            && self.you.reply.is_none()
            && self.you.refresh.is_none()
            && !self.you.current
        {
            let request = match self.you.address.clone() {
                Some(address) if self.you.card.is_none() => Request::Card(address, Action::Open),
                Some(address) => Request::Card(address, Action::Refresh),
                None => Request::List(self.you.before.clone()),
            };
            self.you.refresh = self.dispatch_you(request);
            self.you.current = true;
        }
        changed
    }

    pub fn resume_you(&mut self) {
        if !self.you.open
            || !self
                .status
                .as_ref()
                .is_ok_and(|session| !session.user.is_empty())
        {
            return;
        }
        self.you.current = false;
        if let Some(address) = self.you.address.clone() {
            self.request_you(Request::Card(address, Action::Open));
        } else {
            let before = self.you.before.clone();
            self.request_you(Request::List(before));
        }
    }

    fn restore_list_focus(&mut self, page: &Page, tx: &mut Tx) {
        if self.you.address.is_some() {
            return;
        }
        let Some(target) = self.you.last_item.take() else {
            return;
        };
        let order = std::mem::take(&mut self.you.list_order);
        let present = |id: &str| page.items.iter().any(|item| item.cursor.message_id == id);
        let focus_id = if present(&target) {
            Some(target)
        } else if let Some(pos) = order.iter().position(|id| id == &target) {
            order[pos + 1..]
                .iter()
                .chain(order[..pos].iter().rev())
                .find(|id| present(id))
                .cloned()
                .or_else(|| {
                    page.items
                        .first()
                        .map(|item| item.cursor.message_id.clone())
                })
        } else {
            page.items
                .first()
                .map(|item| item.cursor.message_id.clone())
        };
        if let Some(id) = focus_id {
            tx.focus(format!("request-{id}"), false);
        }
    }

    fn accept_you(&mut self, result: Result<Output>, background: bool, tx: &mut Tx) {
        match result {
            Ok(Output::List(page, recovery)) => {
                self.restore_list_focus(&page, tx);
                self.you.page = Some(page);
                self.you.recovery = recovery;
                if !background || self.you.notice.as_deref() == Some(READ_ERROR) {
                    self.you.notice = None;
                    if self.you.address.is_none() {
                        self.you.blocked = false;
                    }
                }
            }
            Ok(Output::Card {
                card,
                record,
                resolution,
                outcome,
            }) => {
                self.you.pending = record
                    .as_ref()
                    .filter(|r| r.key.is_some())
                    .map(pending_from_record);
                let resolved = card.as_ref().is_some_and(|c| c.resolved_at.is_some());
                if !background || outcome.is_some() {
                    self.you.notice = match outcome.as_ref() {
                        Some(Outcome::Sent { .. }) => Some("Reply saved".into()),
                        Some(Outcome::Stale) if resolved => Some(match &resolution {
                            Some(res) => {
                                format!("Already resolved by {}: {}", res.author_name, res.summary)
                            }
                            None => "This request was already resolved.".into(),
                        }),
                        Some(Outcome::Stale) => {
                            Some("This request changed. Check the current version.".into())
                        }
                        Some(Outcome::Refused(code)) => Some(format!("Reply refused ({code}).")),
                        _ => None,
                    };
                } else if self.you.notice.as_deref() == Some(READ_ERROR) {
                    self.you.notice = None;
                }
                self.you.resolution = resolution;
                // Without a notice of a failure, a readable card must not stay blocked.
                let readable = self.you.notice.is_none();
                self.set_you_card(card);
                if !background {
                    self.you.blocked = false;
                } else if self.you.card.is_some() && readable {
                    self.you.blocked = false;
                }
                if matches!(outcome, Some(Outcome::Sent { .. } | Outcome::Stale)) {
                    let thread = self
                        .you
                        .card
                        .as_ref()
                        .map(|c| c.thread_id.clone())
                        .or_else(|| self.you.address.as_ref().map(|(t, _)| t.clone()));
                    if let Some(thread) = thread {
                        self.refresh_after_send(&thread);
                    }
                    if self.you.card.is_some() {
                        self.you.generation = self.you.generation.wrapping_add(1);
                        self.you.refresh = self.dispatch_you(Request::List(None));
                    } else {
                        self.you.current = false;
                    }
                }
            }
            Ok(Output::Denied(address)) => {
                let (thread, _) = address.clone();
                if self.you.address.as_ref() == Some(&address) || !background {
                    self.suspend_you();
                    self.you.notice = Some("Request unavailable".into());
                    self.you.refresh = self.dispatch_you(Request::List(None));
                    tx.clear_text_selection();
                }
                self.refresh_after_send(&thread);
            }
            // The workspace could not be confirmed. The worker says what happened to it.
            Ok(Output::Authentication) => {
                if !background || (self.you.card.is_none() && self.you.page.is_none()) {
                    self.you.blocked = true;
                    self.you.notice = Some(READ_ERROR.into());
                }
            }
            Err(problem) => {
                if background
                    && problem == Problem::Read
                    && (self.you.card.is_some() || self.you.page.is_some())
                {
                    return;
                }
                self.you.blocked = true;
                self.you.notice = Some(
                    match problem {
                        Problem::TooLarge => "Request is too large to display.",
                        Problem::Storage => "Could not update saved reply. Reload before sending.",
                        Problem::Access | Problem::Read => READ_ERROR,
                    }
                    .into(),
                );
                if problem == Problem::TooLarge {
                    self.set_you_card(None);
                    self.you.resolution = None;
                    tx.clear_text_selection();
                }
                if problem == Problem::Access {
                    self.suspend_you();
                    self.you.notice = Some("Requests unavailable".into());
                    tx.clear_text_selection();
                }
            }
        }
    }
}

fn received(reply: &mut Option<(u64, Receiver<Result<Output>>)>) -> Option<(u64, Result<Output>)> {
    let (generation, rx) = reply.as_ref()?;
    let generation = *generation;
    let result = match rx.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Disconnected) => Err(Problem::Read),
        Err(mpsc::TryRecvError::Empty) => return None,
    };
    *reply = None;
    Some((generation, result))
}

/// The option a saved reply holds.
fn saved_choice(record: &Record) -> Option<String> {
    let body = json(&record.text)?;
    let option = body.get("answer")?.get("option")?.as_str()?;
    Some(option.to_owned())
}

fn pending_from_record(record: &Record) -> Pending {
    let choice = saved_choice(record);
    Pending {
        label: choice.clone().unwrap_or_else(|| "Pending reply".into()),
        choice,
    }
}

fn text(value: impl Into<String>) -> El {
    rune::text(value.into())
        .color(rune::Color::srgb(0x282622))
        .wrap()
}

fn question_button(key: impl Into<String>, label: &str, thread: &str, message: &str) -> El {
    let address = (thread.to_owned(), message.to_owned());
    button(key, label)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_question(address.clone(), tx))
}

pub fn view(state: &State, mut base: El) -> El {
    let panel = &state.you;
    let busy = panel.reply.is_some();
    if let Some(crate::route::Page::Task { .. }) = state.previous_page() {
        base = base.child(button("you-return-work", "Back to task").on_press(
            |s: &mut State, tx: &mut Tx| {
                s.back(tx);
            },
        ));
    }
    // Screens without a place in the sidebar: pieces 8-10 remove these.
    if panel.on_list() {
        base = base.child(
            rune::row()
                .gap(crate::design::theme().sp_2)
                .child(button("you-people", "People").on_press(State::open_people))
                .child(button("you-plugins", "Plugins").on_press(State::open_plugins))
                .child(button("you-workflows", "Workflows").on_press(State::open_routines)),
        );
    }
    base = base.child(
        button(
            "you-back",
            if panel.address.is_some() {
                "All requests"
            } else {
                "Conversations"
            },
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            if s.you.address.is_some() {
                s.leave_to(Route::person("me"), tx);
            } else {
                s.close_screen(tx);
            }
        }),
    );
    let mut content = col().gap(8.).w_full();
    if let Some(notice) = &panel.notice {
        content = content.child(text(notice.clone()).wrap());
    }
    if busy {
        content = content.child(text(if panel.sending {
            "Sending…"
        } else {
            "Checking requests…"
        }));
    }
    if let (Some(card), Ok(session)) = (&panel.card, &state.status) {
        let matches_session = panel.card_matches_session(&state.status);
        content = content.child(text(card.author_name.clone()).wrap());
        match &card.content {
            Content::Questionnaire {
                title,
                question,
                options,
            } => {
                content = content
                    .child(text(title.clone()).font(rune::TextStyle::new(19., 600.)))
                    .child(text(question.clone()).wrap());
                if matches_session
                    && card.resolved_at.is_none()
                    && card.sender_id != session.user
                    && panel.pending.is_none()
                {
                    let enabled = !busy && !panel.blocked;
                    for (index, option) in options.iter().enumerate() {
                        let choice = option.clone();
                        content = content.child(
                            button(format!("option-{index}"), option)
                                .focusable(enabled)
                                .off(!enabled)
                                .on_press(move |s: &mut State| s.send_you(choice.clone())),
                        );
                    }
                }
            }
            Content::Unavailable => content = content.child(text("Request unavailable")),
        }
        if card.resolved_at.is_some() {
            if let Some(resolution) = &panel.resolution {
                content = content
                    .child(text(format!("Resolved by {}", resolution.author_name)).wrap())
                    .child(text(resolution.summary.clone()).wrap());
            } else {
                content = content.child(text("Resolved"));
            }
        }
        if let Some(pending) = &panel.pending {
            let enabled = !busy && !panel.blocked;
            let retry_allowed = matches_session
                && pending
                    .choice
                    .as_ref()
                    .is_some_and(|choice| eligible(card, &session.user, choice));
            content = content
                .child(text("Delivery unknown"))
                .child(text(pending.label.clone()).wrap());
            if retry_allowed {
                content = content.child(
                    button("retry-reply", "Retry same reply")
                        .focusable(enabled)
                        .off(!enabled)
                        .on_press(|s: &mut State| s.retry_you()),
                );
            } else {
                content = content
                    .child(
                        text("This version can no longer be sent. Check whether your reply already arrived or discard it.")
                            .wrap(),
                    )
                    .child(
                        button("check-reply", "Check delivery")
                            .focusable(enabled)
                            .off(!enabled)
                            .on_press(|s: &mut State| s.act_you(Action::Open)),
                    );
            }
            content = content
                .child(
                    button("discard-reply", "Discard local reply")
                        .focusable(enabled)
                        .off(!enabled)
                        .on_press(|s: &mut State| s.act_you(Action::Discard)),
                )
                .child(text("A discarded reply may already have arrived.").wrap());
        }
    } else if panel.address.is_none() {
        content = content.child(text("Requests for you"));
        for (index, (thread, message)) in panel.recovery.iter().enumerate() {
            content = content.child(question_button(
                format!("pending-{index}"),
                "Check pending reply",
                thread,
                message,
            ));
        }
        if panel.before.is_some() {
            content = content.child(
                button("newest-requests", "Newest requests")
                    .focusable(!busy)
                    .off(busy)
                    .on_press(|s: &mut State| s.page_list(None)),
            );
        }
        if let Some(page) = &panel.page {
            if page.items.is_empty() && panel.recovery.is_empty() {
                content = content.child(text("No open requests"));
            }
            for item in &page.items {
                let key = format!("request-{}", item.cursor.message_id);
                let (thread, message) = (&item.thread_id, &item.cursor.message_id);
                content = content.child(match item.kind {
                    Kind::Questionnaire => question_button(key, &item.title, thread, message),
                    Kind::Review => {
                        let route = Route::review(thread.clone(), message.clone());
                        button(key, &item.title).on_press(move |s: &mut State, tx: &mut Tx| {
                            s.go(route.clone(), tx);
                        })
                    }
                });
            }
            if let Some(next) = page.next.clone() {
                content = content.child(
                    button("older-requests", "Older requests")
                        .focusable(!busy)
                        .off(busy)
                        .on_press(move |s: &mut State| s.page_list(Some(next.clone()))),
                );
            }
        }
    }
    base.child(
        button("refresh-requests", "Refresh")
            .focusable(!busy)
            .off(busy)
            .on_press(|s: &mut State| s.resume_you()),
    )
    .child(
        col()
            .grow(1.)
            .shrink()
            .scroll(ScrollSpec::default())
            .child(content),
    )
}

#[cfg(test)]
#[path = "you_tests.rs"]
mod tests;
