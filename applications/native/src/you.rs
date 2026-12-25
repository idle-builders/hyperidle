#[cfg(target_os = "macos")]
mod pins;
use crate::design::controls::{Css, accent, button};
use crate::{
    State,
    app::{Command, Session, Status},
    asks::{
        self, Content, Cursor, Detail, Failure, Page, Resolution, ReviewMaterial, TaskContext,
        TaskRound,
    },
    decision::{Decision, Effect, Outcome, Target},
    draft::Record,
    local::json,
};
use rune::{El, ScrollSpec, TextEdit, Tx, col};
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
    time::{Duration, Instant},
};

type Address = (String, String);
type Result<T> = std::result::Result<T, Problem>;

const READ_ERROR: &str = "Could not load request. Reload to try again.";
#[cfg(target_os = "macos")]
const PREVIEW_ERROR: &str = "Couldn’t open preview.";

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
    Save(Decision),
    #[cfg(target_os = "macos")]
    Comment(Arc<Detail>, crate::send::Pin, bool, bool),
    Send(Arc<Detail>, Decision, bool),
    Retry(Arc<Detail>, bool),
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
    #[cfg(target_os = "macos")]
    Comment {
        receipt: Option<crate::send::Receipt>,
        card: Option<Detail>,
        resolution: Option<Resolution>,
    },
    Saved,
    Denied(Address),
    Authentication,
}

pub type Reply = Sender<Result<Output>>;

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && value.encode_utf16().count() <= 2048
}

#[cfg(test)]
fn eligible(card: &Detail, user: &str, choice: &Decision) -> bool {
    eligible_for(card, user, choice, false)
}

fn eligible_for(card: &Detail, user: &str, choice: &Decision, historical: bool) -> bool {
    if user.is_empty() || card.sender_id == user || card.resolved_at.is_some() {
        return false;
    }
    match (&card.content, choice) {
        (Content::Questionnaire { options, .. }, Decision::Option(value)) => {
            options.contains(value)
        }
        (Content::Questionnaire { .. }, Decision::Text(value)) => valid_text(value),
        (Content::Review(review), Decision::Approve) => {
            !historical
                && review
                    .reviewer
                    .as_deref()
                    .is_none_or(|reviewer| reviewer == user)
                && card.has_current_review_material()
        }
        (Content::Review(review), Decision::Reject(note)) => {
            !historical
                && review
                    .reviewer
                    .as_deref()
                    .is_none_or(|reviewer| reviewer == user)
                && card.has_current_review_material()
                && valid_text(note)
        }
        _ => false,
    }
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
        if let Action::Save(choice) = &action {
            let empty = matches!(choice, Decision::Text(t) | Decision::Reject(t) if t.is_empty());
            if empty {
                if let Some(existing) = target.load()? {
                    if existing.key.is_some() {
                        return Err(Problem::Storage);
                    }
                    target.discard()?;
                }
            } else {
                target.save_draft(choice)?;
            }
            return Ok(Output::Saved);
        }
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
            #[cfg(target_os = "macos")]
            Action::Comment(shown, pin, retry, historical) => {
                let current = card.as_ref().unwrap();
                if historical
                    || current != shown.as_ref()
                    || pin.review != *message
                    || !pins::allowed_point(current, &pin.part, Some(&pin.point))
                    || !valid_text(&pin.text)
                {
                    let resolution = current.resolution.clone();
                    if retry && pin.review == *message {
                        let checked = pin.lookup(client, session, thread);
                        if matches!(
                            checked,
                            crate::send::Receipt::Sent | crate::send::Receipt::Denied
                        ) {
                            return Ok(Output::Comment {
                                receipt: Some(checked),
                                card,
                                resolution,
                            });
                        }
                    }
                    return Ok(Output::Comment {
                        receipt: None,
                        card,
                        resolution,
                    });
                }
                return Ok(Output::Comment {
                    receipt: Some(pin.post(client, session, thread)),
                    card: None,
                    resolution: None,
                });
            }
            Action::Refresh => None,
            Action::Open => {
                if target.load()?.is_some_and(|record| record.key.is_some()) {
                    Some(target.reconcile(client)?)
                } else {
                    None
                }
            }
            Action::Save(_) => unreachable!(),
            Action::Send(shown, choice, historical) => {
                let current = card.as_ref().unwrap();
                if current != shown.as_ref()
                    || !eligible_for(current, &session.user, &choice, historical)
                {
                    Some(Outcome::Stale)
                } else {
                    target.save_draft(&choice)?;
                    recovery(profile, session, Some(&address))?;
                    Some(target.send(client)?)
                }
            }
            Action::Retry(shown, historical) => {
                let pending = target
                    .load()?
                    .filter(|record| record.key.is_some())
                    .ok_or(Problem::Storage)?;
                let choice = record_decision(&pending).ok_or(Problem::Storage)?;
                let current = card.as_ref().unwrap();
                if current != shown.as_ref()
                    || !eligible_for(current, &session.user, &choice, historical)
                {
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

fn editor_allowed(card: &Detail, user: &str, historical: bool) -> bool {
    eligible_for(card, user, &Decision::Text("draft".into()), historical)
        || eligible_for(card, user, &Decision::Approve, historical)
}

struct Pending {
    label: String,
    decision: Option<Decision>,
}

fn same_identity(status: &Status, workspace: &str, user: &str) -> bool {
    status
        .as_ref()
        .is_ok_and(|s| !s.user.is_empty() && s.link.workspace == workspace && s.user == user)
}

#[derive(Clone)]
struct WorkReturn {
    workspace: String,
    user: String,
    task_id: String,
    origin: crate::work::ReturnOrigin,
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    return_work: Option<WorkReturn>,
    generation: u64,
    address: Option<Address>,
    newer_rounds: Vec<Address>,
    before: Option<Cursor>,
    last_item: Option<String>,
    list_order: Vec<String>,
    page: Option<Page>,
    recovery: Vec<Address>,
    card: Option<Arc<Detail>>,
    card_owner: Option<(String, String)>,
    suspended_owner: Option<(String, String)>,
    #[cfg(target_os = "macos")]
    preview: Option<hyperidle_viewer::Window>,
    #[cfg(target_os = "macos")]
    annotations: pins::Annotations,
    #[cfg(target_os = "macos")]
    follow_element: Option<pins::FollowTarget>,
    resolution: Option<Resolution>,
    edit: TextEdit,
    pending: Option<Pending>,
    sending: bool,
    reply: Option<(u64, Receiver<Result<Output>>)>,
    save: Option<(u64, Receiver<Result<Output>>)>,
    refresh: Option<(u64, Receiver<Result<Output>>)>,
    next: Option<Instant>,
    failures: u32,
    notice: Option<String>,
    blocked: bool,
}

impl Panel {
    fn card_matches_session(&self, status: &Status) -> bool {
        self.card_owner
            .as_ref()
            .is_none_or(|(ws, user)| same_identity(status, ws, user))
    }

    fn replace_card(&mut self, card: Option<Detail>, owner: Option<(String, String)>) {
        if self.card.as_deref() != card.as_ref() || self.card_owner != owner {
            #[cfg(target_os = "macos")]
            {
                self.preview = None;
                self.annotations = Default::default();
            }
            self.card = card.map(Arc::new);
            self.card_owner = self.card.as_ref().and(owner);
        }
    }
    pub fn refresh_now(&mut self) {
        self.next = None;
    }

    fn can_open_conversation(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.annotations.composing() {
            return false;
        }
        self.reply.is_none() && !self.blocked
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
        #[cfg(target_os = "macos")]
        let changed = self.you.card.as_deref() != card.as_ref() || self.you.card_owner != owner;
        self.you.replace_card(card, owner);
        #[cfg(target_os = "macos")]
        if changed {
            self.restore_comment();
        }
    }

    pub fn suspend_you(&mut self, next: &Status) {
        #[cfg(target_os = "macos")]
        let _ = self.save_comment();
        let owner = match &self.status {
            Ok(s) if !s.user.is_empty() => Some((s.link.workspace.clone(), s.user.clone())),
            Err(_) => self.you.suspended_owner.take(),
            _ => None,
        };
        let same = match (&owner, next) {
            (Some((workspace, user)), Ok(_)) => same_identity(next, workspace, user),
            (_, Err(message)) => {
                *message != "Workspace identity changed. Close and reopen this window to reconnect."
            }
            _ => false,
        };
        let generation = self.you.generation.wrapping_add(1);
        self.you =
            if same {
                Panel {
                    open: self.you.open,
                    generation,
                    return_work: self.you.return_work.clone().filter(|ret| {
                        next.is_err() || same_identity(next, &ret.workspace, &ret.user)
                    }),
                    suspended_owner: if next.is_err() { owner } else { None },
                    address: self.you.address.clone(),
                    newer_rounds: std::mem::take(&mut self.you.newer_rounds),
                    before: self.you.before.clone(),
                    last_item: self.you.last_item.clone(),
                    list_order: std::mem::take(&mut self.you.list_order),
                    ..Panel::default()
                }
            } else {
                Panel {
                    open: self.you.open,
                    generation,
                    ..Panel::default()
                }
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
        self.flush_you_draft();
        tx.clear_text_selection();
        let generation = self.you.generation.wrapping_add(1);
        let return_work = self
            .you
            .return_work
            .clone()
            .filter(|ret| same_identity(&self.status, &ret.workspace, &ret.user));
        let last_item = self.you.last_item.clone();
        let list_order = std::mem::take(&mut self.you.list_order);
        self.you = Panel {
            open: true,
            generation,
            return_work,
            last_item,
            list_order,
            ..Panel::default()
        };
        self.request_you(Request::List(None));
    }

    fn close_you(&mut self, tx: &mut Tx) {
        self.flush_you_draft();
        tx.clear_text_selection();
        let generation = self.you.generation.wrapping_add(1);
        self.you = Panel {
            generation,
            ..Panel::default()
        };
        self.reader.refresh_now();
    }

    fn return_to_work(&mut self, tx: &mut Tx) {
        let target = self
            .you
            .return_work
            .clone()
            .filter(|ret| same_identity(&self.status, &ret.workspace, &ret.user));
        self.close_you(tx);
        if let Some(ret) = target {
            self.reopen_work_task(ret.task_id, ret.origin, tx);
        }
    }

    fn request_you(&mut self, request: Request) {
        self.you.generation = self.you.generation.wrapping_add(1);
        self.you.refresh = None;
        self.you.sending = matches!(
            request,
            Request::Card(_, Action::Send(_, _, _) | Action::Retry(_, _))
        ) || {
            #[cfg(target_os = "macos")]
            {
                matches!(request, Request::Card(_, Action::Comment(..)))
            }
            #[cfg(not(target_os = "macos"))]
            {
                false
            }
        };
        self.you.reply = self.dispatch_you(request);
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

    fn flush_you_draft(&mut self) {
        #[cfg(target_os = "macos")]
        let _ = self.save_comment();
        if self.you.card.is_some()
            && self.you.pending.is_none()
            && self.you.edit.preedit().is_none()
            && !self.you.edit.text.is_empty()
            && let Some(address) = self.you.address.clone()
        {
            let _ = self.dispatch_you(Request::Card(address, Action::Save(self.input_decision())));
        }
    }

    fn is_historical(&self) -> bool {
        !self.you.newer_rounds.is_empty()
    }

    pub(crate) fn open_card(&mut self, address: Address, tx: &mut Tx) {
        if address.0.trim().is_empty() || address.1.trim().is_empty() {
            return;
        }
        let return_work = if self.navigation.destination == crate::navigation::Destination::Work
            && self.navigation.same_session(&self.status)
        {
            self.status
                .as_ref()
                .ok()
                .filter(|s| !s.user.is_empty())
                .and_then(|s| {
                    self.work_return_origin()
                        .map(|(task_id, origin)| WorkReturn {
                            workspace: s.link.workspace.clone(),
                            user: s.user.clone(),
                            task_id,
                            origin,
                        })
                })
        } else if self.navigation.is_home() && self.you.open {
            self.you
                .return_work
                .clone()
                .filter(|ret| same_identity(&self.status, &ret.workspace, &ret.user))
        } else {
            None
        };
        if !self.navigation.is_home() {
            if !self.navigation.same_session(&self.status) {
                self.suspend_screens();
                tx.clear_text_selection();
                return;
            }
            self.navigation.reset();
            self.find.clear_return();
        }
        if !self.status.as_ref().is_ok_and(|s| !s.user.is_empty()) {
            return;
        }
        if !self.you.open {
            let generation = self.you.generation.wrapping_add(1);
            self.you = Panel {
                open: true,
                generation,
                ..Panel::default()
            };
            tx.focus("you-back", false);
        }
        self.you.return_work = return_work;
        self.you.newer_rounds.clear();
        self.open_card_preserving_history(address, tx);
    }

    fn open_previous_card(&mut self, address: Address, tx: &mut Tx) {
        if let Some(current) = self.you.address.clone() {
            if current == address {
                return;
            }
            if let Some(pos) = self.you.newer_rounds.iter().position(|a| a == &address) {
                self.you.newer_rounds.truncate(pos);
            } else {
                self.you.newer_rounds.push(current);
            }
        }
        self.open_card_preserving_history(address, tx);
    }

    fn open_next_card(&mut self, tx: &mut Tx) {
        if let Some(address) = self.you.newer_rounds.pop() {
            self.open_card_preserving_history(address, tx);
        }
    }

    fn open_current_card(&mut self, address: Address, tx: &mut Tx) {
        if let Some(pos) = self.you.newer_rounds.iter().position(|a| a == &address) {
            self.you.newer_rounds.truncate(pos);
        } else {
            self.you.newer_rounds.clear();
        }
        self.open_card_preserving_history(address, tx);
    }

    fn open_card_preserving_history(&mut self, address: Address, tx: &mut Tx) {
        self.flush_you_draft();
        if self.you.address.is_none() {
            self.you.last_item = Some(address.1.clone());
            self.you.list_order = self
                .you
                .page
                .as_ref()
                .map(|page| {
                    page.items
                        .iter()
                        .map(|item| item.cursor.message_id.clone())
                        .collect()
                })
                .unwrap_or_default();
        }
        #[cfg(target_os = "macos")]
        {
            self.you.follow_element = None;
        }
        self.you.address = Some(address.clone());
        self.set_you_card(None);
        self.you.resolution = None;
        self.you.pending = None;
        self.you.edit = TextEdit::default();
        self.you.save = None;
        self.you.notice = None;
        self.you.blocked = false;
        self.you.next = None;
        self.you.failures = 0;
        tx.clear_text_selection();
        self.request_you(Request::Card(address, Action::Open));
    }

    fn page_list(&mut self, before: Option<Cursor>) {
        self.you.before = before.clone();
        self.you.next = None;
        self.you.failures = 0;
        self.request_you(Request::List(before));
    }

    fn act_you(&mut self, action: Action) {
        if self.you.reply.is_none()
            && let Some(address) = self.you.address.clone()
        {
            self.request_you(Request::Card(address, action));
        }
    }

    fn send_you(&mut self, choice: Decision) {
        let historical = self.is_historical();
        if !self.you.blocked
            && self.you.pending.is_none()
            && self.you.edit.preedit().is_none()
            && self.you.card_matches_session(&self.status)
            && let (Some(card), Ok(session)) = (&self.you.card, &self.status)
            && eligible_for(card, &session.user, &choice, historical)
        {
            self.act_you(Action::Send(Arc::clone(card), choice, historical));
        }
    }

    fn retry_you(&mut self) {
        let historical = self.is_historical();
        if !self.you.blocked
            && self.you.card_matches_session(&self.status)
            && let (Some(card), Some(pending), Ok(session)) =
                (&self.you.card, &self.you.pending, &self.status)
            && let Some(choice) = &pending.decision
            && eligible_for(card, &session.user, choice, historical)
        {
            self.act_you(Action::Retry(Arc::clone(card), historical));
        }
    }

    fn input_decision(&self) -> Decision {
        let input = self.you.edit.text.clone();
        if self
            .you
            .card
            .as_ref()
            .is_some_and(|card| matches!(card.content, Content::Review(_)))
        {
            Decision::Reject(input)
        } else {
            Decision::Text(input)
        }
    }

    fn save_you(&mut self) {
        if self.you.reply.is_none()
            && self.you.pending.is_none()
            && self.you.edit.preedit().is_none()
            && let Some(address) = self.you.address.clone()
        {
            self.you.save =
                self.dispatch_you(Request::Card(address, Action::Save(self.input_decision())));
        }
    }

    fn schedule_next_you(&mut self, ok: bool, tx: &mut Tx) {
        self.you.failures = if ok {
            0
        } else {
            (self.you.failures + 1).min(4)
        };
        let delay = Duration::from_secs((2 << self.you.failures).min(30));
        self.you.next = Some(Instant::now() + delay);
        tx.wake_after(delay);
    }

    pub fn poll_you(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        #[cfg(target_os = "macos")]
        if self.you.preview.is_some() {
            if !self.you.open
                || !self.navigation.is_home()
                || self.you.card.is_none()
                || !self.status.as_ref().is_ok_and(|s| !s.user.is_empty())
                || self
                    .you
                    .card_owner
                    .as_ref()
                    .is_some_and(|(ws, user)| !same_identity(&self.status, ws, user))
            {
                self.you.preview = None;
                self.you.annotations = Default::default();
                changed = true;
            } else {
                changed |= self.collect_point();
            }
        }
        if !self.you.open {
            return changed;
        }
        #[cfg(target_os = "macos")]
        {
            const FAILED: &str = "Couldn’t save comment";
            let shown = self
                .you
                .notice
                .as_deref()
                .is_some_and(|n| n.starts_with(FAILED));
            let failed = self.save_comment().is_err();
            if failed != shown {
                self.you.notice = if failed {
                    Some(format!("{FAILED}."))
                } else {
                    (self.you.annotations.has_pending() && self.you.reply.is_none())
                        .then(|| pins::UNCERTAIN_NOTICE.into())
                };
                changed = true;
            }
        }
        if let Some((generation, result)) = received(&mut self.you.save) {
            changed = true;
            if matches!(result, Ok(Output::Authentication)) {
                self.accept_you(result, false, tx);
                return true;
            }
            if generation == self.you.generation {
                match result {
                    Ok(Output::Saved) => {
                        if self.you.notice.as_deref()
                            == Some("Could not update saved reply. Reload before sending.")
                        {
                            self.you.notice = None;
                            self.you.blocked = false;
                        }
                    }
                    other => self.accept_you(other, false, tx),
                }
            }
        }
        if let Some((generation, result)) = received(&mut self.you.refresh) {
            changed = true;
            let ok = result.is_ok();
            if generation == self.you.generation {
                self.schedule_next_you(ok, tx);
                self.accept_you(result, true, tx);
            } else {
                match result {
                    Ok(Output::Authentication) => self.accept_you(result, true, tx),
                    Ok(Output::Denied((thread, _))) => {
                        self.refresh_after_send(&thread, false, tx);
                    }
                    _ => {}
                }
            }
        }
        if let Some((generation, result)) = received(&mut self.you.reply) {
            changed = true;
            self.you.sending = false;
            let ok = result.is_ok();
            if generation == self.you.generation {
                self.schedule_next_you(ok, tx);
                self.accept_you(result, false, tx);
            } else {
                match result {
                    Ok(Output::Authentication) => self.accept_you(result, false, tx),
                    Ok(Output::Denied((thread, _))) => {
                        self.refresh_after_send(&thread, false, tx);
                    }
                    _ => {}
                }
            }
        }
        if self.you.open
            && tx.window_visible()
            && self.you.reply.is_none()
            && self.you.refresh.is_none()
            && self.you.next.is_none_or(|next| Instant::now() >= next)
        {
            let request = match self.you.address.clone() {
                Some(address) if self.you.card.is_none() => Request::Card(address, Action::Open),
                Some(address) => Request::Card(address, Action::Refresh),
                None => Request::List(self.you.before.clone()),
            };
            self.you.refresh = self.dispatch_you(request);
            if self.you.refresh.is_none() {
                self.schedule_next_you(false, tx);
            }
        }
        changed
    }

    #[cfg(target_os = "macos")]
    fn preview_html(
        &self,
        source: &std::sync::Weak<Detail>,
        workspace: &str,
        user: &str,
        id: &str,
    ) -> Option<&str> {
        let card = source.upgrade()?;
        if !self.you.open
            || !self.navigation.is_home()
            || !same_identity(&self.status, workspace, user)
            || self
                .you
                .card_owner
                .as_ref()
                .is_some_and(|(ws, u)| !same_identity(&self.status, ws, u))
        {
            return None;
        }
        let current = self
            .you
            .card
            .as_ref()
            .filter(|current| Arc::ptr_eq(current, &card))?;
        let Content::Review(review) = &current.content else {
            return None;
        };
        let ReviewMaterial::Parts(parts) = &review.material else {
            return None;
        };
        parts
            .iter()
            .find(|p| p.id == id)
            .and_then(|p| p.page.as_deref())
    }

    #[cfg(target_os = "macos")]
    fn open_preview(
        &mut self,
        source: &std::sync::Weak<Detail>,
        workspace: &str,
        user: &str,
        id: &str,
    ) {
        let Some(html) = self
            .preview_html(source, workspace, user, id)
            .map(str::to_owned)
        else {
            return;
        };
        self.you.annotations.picking = None;
        self.you.preview = None;
        self.you.preview = hyperidle_viewer::Window::open(&html);
        if self.you.preview.is_some() {
            if self.you.notice.as_deref() == Some(PREVIEW_ERROR) {
                self.you.notice = None;
            }
        } else {
            self.you.notice = Some(PREVIEW_ERROR.into());
        }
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
        self.you.next = None;
        self.you.failures = 0;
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
            #[cfg(target_os = "macos")]
            Ok(Output::Comment {
                receipt,
                card,
                resolution,
            }) => self.received_pin(receipt, card, resolution, tx),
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
                let saved = record.as_ref().and_then(saved_choice);
                let was_empty = self.you.card.is_none();
                if !background || was_empty {
                    if let Some((false, value)) = saved.as_ref() {
                        if self.you.edit.text != *value {
                            self.you.edit = TextEdit::new(value);
                        }
                    } else if record.is_none()
                        && (self.you.pending.is_some()
                            || matches!(outcome, Some(Outcome::Sent { .. })))
                    {
                        self.you.edit = TextEdit::default();
                    }
                }
                self.you.pending = record
                    .as_ref()
                    .filter(|r| r.key.is_some())
                    .map(pending_from_record);
                let resolved = card.as_ref().is_some_and(|c| c.resolved_at.is_some());
                if !background || outcome.is_some() {
                    self.you.notice = match outcome.as_ref() {
                        Some(Outcome::Sent {
                            effect: Some(Effect::Historical),
                            ..
                        }) => Some("Reply saved on an earlier version".into()),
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
                if matches!(
                    card.as_ref().map(|c| &c.content),
                    Some(Content::Questionnaire { .. })
                ) {
                    self.you.newer_rounds.clear();
                }
                // Restoring a comment sets its own notice, which must not keep a readable card blocked.
                let readable = self.you.notice.is_none();
                #[cfg(target_os = "macos")]
                let had_pending_pin = self.you.annotations.has_pending();
                self.set_you_card(card);
                #[cfg(target_os = "macos")]
                {
                    if had_pending_pin && outcome.is_none() {
                        if self.you.annotations.has_pending() {
                            if self.you.notice.is_none() {
                                self.you.notice = Some(pins::UNCERTAIN_NOTICE.into());
                            }
                        } else {
                            self.you.notice = Some(
                                "This request changed. Your earlier comment may already have arrived."
                                    .into(),
                            );
                        }
                    }
                    self.reveal_element();
                }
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
                        self.refresh_after_send(&thread, false, tx);
                    }
                    if self.you.card.is_some() {
                        self.you.generation = self.you.generation.wrapping_add(1);
                        self.you.refresh = self.dispatch_you(Request::List(None));
                    } else {
                        self.you.next = None;
                    }
                }
            }
            Ok(Output::Denied(address)) => {
                let (thread, _) = address.clone();
                if self.you.address.as_ref() == Some(&address) || !background {
                    #[cfg(target_os = "macos")]
                    self.forget_denied_comment(&address);
                    self.suspend_you(&self.status.clone());
                    self.you.address = None;
                    self.you.newer_rounds.clear();
                    self.you.notice = Some("Request unavailable".into());
                    self.you.refresh = self.dispatch_you(Request::List(None));
                    tx.clear_text_selection();
                }
                self.refresh_after_send(&thread, false, tx);
            }
            Ok(Output::Authentication) => {
                self.suspend_you(&Err("Reconnecting…"));
                self.suspend_reader();
                self.suspend_screens();
                self.suspend_composer(&Err("Reconnecting…"));
                self.status = Err("Reconnecting…");
                tx.clear_text_selection();
            }
            Err(problem) => {
                #[cfg(target_os = "macos")]
                {
                    self.you.follow_element = None;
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
                    self.suspend_you(&self.status.clone());
                    self.you.notice = Some("Requests unavailable".into());
                    tx.clear_text_selection();
                }
            }
            Ok(Output::Saved) => {}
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

fn saved_choice(record: &Record) -> Option<(bool, String)> {
    let body = json(&record.text)?;
    let answer = body.get("answer");
    if let Some(option) = answer
        .and_then(|value| value.get("option"))
        .and_then(Value::as_str)
    {
        return Some((true, option.to_owned()));
    }
    answer
        .and_then(|value| value.get("text"))
        .or_else(|| body.get("verdict")?.get("note"))
        .and_then(Value::as_str)
        .map(|value| (false, value.to_owned()))
}

fn record_decision(record: &Record) -> Option<Decision> {
    let body = json(&record.text)?;
    let fields = body.as_object()?;
    let (kind, payload) = fields.get(1)?;
    let payload_fields = payload.as_object()?;
    match (kind.as_str(), payload_fields.len()) {
        ("answer", 2) => {
            if let Some(option) = payload
                .get("option")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                Some(Decision::Option(option.to_owned()))
            } else {
                payload
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|s| valid_text(s))
                    .map(|s| Decision::Text(s.to_owned()))
            }
        }
        ("verdict", 2) if payload.get("decision").and_then(Value::as_str) == Some("approve") => {
            Some(Decision::Approve)
        }
        ("verdict", 3) if payload.get("decision").and_then(Value::as_str) == Some("reject") => {
            payload
                .get("note")
                .and_then(Value::as_str)
                .filter(|s| valid_text(s))
                .map(|s| Decision::Reject(s.to_owned()))
        }
        _ => None,
    }
}

fn pending_from_record(record: &Record) -> Pending {
    Pending {
        label: pending_label(record),
        decision: record_decision(record),
    }
}

fn pending_label(record: &Record) -> String {
    if let Some((_, value)) = saved_choice(record) {
        return value;
    }
    if json(&record.text)
        .and_then(|body| {
            body.get("verdict")?
                .get("decision")?
                .as_str()
                .map(|s| s == "approve")
        })
        .unwrap_or(false)
    {
        "Approve".into()
    } else {
        "Pending reply".into()
    }
}

fn text(value: impl Into<String>) -> El {
    rune::text(value.into())
        .color(rune::Color::srgb(0x282622))
        .wrap()
}

pub(crate) fn route_button(key: impl Into<String>, label: &str, thread: &str, message: &str) -> El {
    let address = (thread.to_owned(), message.to_owned());
    button(key, label).on_press(move |s: &mut State, tx: &mut Tx| s.open_card(address.clone(), tx))
}

pub fn view(state: &State, mut base: El) -> El {
    let panel = &state.you;
    let busy = panel.reply.is_some();
    if let Some(ret) = &panel.return_work
        && same_identity(&state.status, &ret.workspace, &ret.user)
    {
        base =
            base.child(button("you-return-work", "Back to task").on_press(State::return_to_work));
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
                s.return_to_list(tx);
            } else {
                s.close_you(tx);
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
        let historical = !panel.newer_rounds.is_empty();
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
                                .on_press(move |s: &mut State| {
                                    s.send_you(Decision::Option(choice.clone()))
                                }),
                        );
                    }
                }
            }
            Content::Review(review) => {
                content =
                    content.child(text(review.title.clone()).font(rune::TextStyle::new(19., 600.)));
                if matches_session && !session.user.is_empty() {
                    let source = Arc::downgrade(card);
                    let (ws, user) = (session.link.workspace.clone(), session.user.clone());
                    let enabled = panel.can_open_conversation();
                    content = content.child(
                        button("review-conversation", "Open conversation")
                            .off(!enabled)
                            .focusable(enabled)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                let Some(c) = source.upgrade() else { return };
                                if !s.navigation.is_home()
                                    || !s.you.open
                                    || !s.you.can_open_conversation()
                                    || !same_identity(&s.status, &ws, &user)
                                    || !s.you.card_matches_session(&s.status)
                                    || !s
                                        .you
                                        .card
                                        .as_ref()
                                        .is_some_and(|current| Arc::ptr_eq(current, &c))
                                {
                                    return;
                                }
                                #[cfg(target_os = "macos")]
                                if s.save_comment().is_err() {
                                    s.you.notice = Some("Couldn’t save comment.".into());
                                    return;
                                }
                                s.close_you(tx);
                                s.navigate(crate::reader::Query::Window(
                                    c.thread_id.clone(),
                                    crate::reader::Window::Match(c.message_id.clone()),
                                ));
                                tx.focus("recent", false);
                            }),
                    );
                }
                if let Some(stage) = &review.stage {
                    content = content.child(text(stage.clone()).wrap());
                }
                let routing = match review.reviewer.as_deref() {
                    Some(reviewer) if reviewer == session.user => "Addressed to you".into(),
                    Some(reviewer) => format!("Addressed to {reviewer}"),
                    None => "Open to any reviewer".into(),
                };
                content = content.child(text(routing).wrap());
                match &review.context {
                    TaskContext::None => {}
                    TaskContext::Loaded(lines) => {
                        for line in lines {
                            content = content.child(text(line.clone()));
                        }
                    }
                    TaskContext::Unavailable => {
                        content = content.child(text("Task criteria and reasons unavailable"));
                    }
                }
                for line in &review.reasoning {
                    content = content.child(text(line.clone()).wrap());
                }
                if !review.changed.is_empty() {
                    content = content.child(text("What changed"));
                    for line in &review.changed {
                        content = content.child(text(line.clone()).wrap());
                    }
                }
                if !review.flags.is_empty() {
                    content = content.child(text("Flagged by author"));
                    for flag in &review.flags {
                        content = content.child(
                            text(format!("Flagged on {}: {}", flag.label, flag.says)).wrap(),
                        );
                        #[cfg(target_os = "macos")]
                        if matches_session {
                            content = pins::flag_view(panel, session, card, flag, content);
                        }
                    }
                }
                if let ReviewMaterial::Parts(parts) = &review.material {
                    for part in parts {
                        content = content
                            .child(text(part.label.clone()).wrap())
                            .child(text(part.title.clone()).wrap());
                        for line in [&part.to, &part.subject]
                            .into_iter()
                            .flatten()
                            .filter(|s| !s.is_empty())
                        {
                            content = content.child(text(line.clone()).wrap());
                        }
                        #[cfg(target_os = "macos")]
                        if part.page.is_some() && !session.user.is_empty() && matches_session {
                            let source = Arc::downgrade(card);
                            let workspace = session.link.workspace.clone();
                            let user = session.user.clone();
                            let id = part.id.clone();
                            content = content.child(
                                button(format!("review-preview-{id}"), "Open preview").on_press(
                                    move |s: &mut State, _: &mut Tx| {
                                        s.open_preview(&source, &workspace, &user, &id);
                                    },
                                ),
                            );
                        }
                        #[cfg(target_os = "macos")]
                        {
                            content = pins::view(panel, session, card, part, content);
                        }
                        if part.body.is_empty() {
                            continue;
                        }
                        content = content.child(
                            text(part.body.clone())
                                .select_text()
                                .font(rune::TextStyle::new(16., 400.)),
                        );
                    }
                } else {
                    content = content.child(text(
                        "This review has material that can’t be shown. Ask the author for an embedded copy.",
                    ));
                }
                if let Some(previous) = &review.previous_review_id {
                    let address = (card.thread_id.clone(), previous.clone());
                    content =
                        content.child(button("previous-review", "Previous version").on_press(
                            move |s: &mut State, tx: &mut Tx| {
                                s.open_previous_card(address.clone(), tx)
                            },
                        ));
                }
                let current_round = match &review.task_round {
                    TaskRound::Linked {
                        review_message_id: Some(current),
                    } if current != &card.message_id => Some(current.as_str()),
                    _ => None,
                };
                if historical || current_round.is_some() {
                    content = content.child(
                        text("Earlier version — verdicts apply only to the current round.").wrap(),
                    );
                }
                if let Some(next) = panel.newer_rounds.last()
                    && (next.0 != card.thread_id || current_round != Some(next.1.as_str()))
                {
                    content = content.child(
                        button("next-review", "Next version")
                            .on_press(|s: &mut State, tx: &mut Tx| s.open_next_card(tx)),
                    );
                }
                if let Some(current) = current_round {
                    let address = (card.thread_id.clone(), current.to_owned());
                    content =
                        content.child(button("current-review", "Open current version").on_press(
                            move |s: &mut State, tx: &mut Tx| {
                                s.open_current_card(address.clone(), tx)
                            },
                        ));
                } else if !historical {
                    match &review.task_round {
                        TaskRound::Linked {
                            review_message_id: None,
                        } if card.resolved_at.is_none() => {
                            content = content.child(
                                text("This review is no longer the current task round.").wrap(),
                            );
                        }
                        TaskRound::Unavailable => {
                            content = content.child(text("Current review round unavailable"));
                        }
                        _ => {}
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
                    .decision
                    .as_ref()
                    .is_some_and(|choice| eligible_for(card, &session.user, choice, historical));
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
        } else if matches_session && editor_allowed(card, &session.user, historical) {
            let review = matches!(card.content, Content::Review(_));
            let label = if review { "Explain why" } else { "Your answer" };
            let enabled = !busy && !panel.blocked && panel.edit.preedit().is_none();
            let can_submit = enabled && valid_text(&panel.edit.text);
            if review {
                content = content
                    .child(text("Your verdict is final for this version.").wrap())
                    .child(
                        accent("approve", "Approve this version")
                            .focusable(enabled)
                            .off(!enabled)
                            .on_press(|s: &mut State| s.send_you(Decision::Approve)),
                    );
            }
            content = content
                .child(
                    rune::auto_grow(
                        rune::text_input(&panel.edit, rune::TextStyle::new(15., 400.))
                            .highlight()
                            .indent_with_tab(false)
                            .color(rune::Color::srgb(0x282622))
                            .key("request-input")
                            .label(label)
                            .placeholder(label, rune::Color::srgb(0x655e53))
                            .return_inserts_newline(true)
                            .w_full()
                            .on_edit_opt(|s: &mut State| {
                                (s.you.reply.is_none() && s.you.pending.is_none())
                                    .then_some(&mut s.you.edit)
                            })
                            .on_input_change(|s: &mut State, _| s.save_you())
                            .on_submit(|s: &mut State, _| s.send_you(s.input_decision())),
                        2,
                        5,
                    )
                    .key("request-scroll")
                    .fill(rune::Color::srgb(0xffffff))
                    .padding(8.),
                )
                .child(
                    button(
                        "send-decision",
                        if review {
                            "Reject this version"
                        } else {
                            "Send answer"
                        },
                    )
                    .focusable(can_submit)
                    .off(!can_submit)
                    .on_press(|s: &mut State| s.send_you(s.input_decision())),
                );
            if panel.edit.text.encode_utf16().count() > 2048 {
                content = content.child(text("Reply is too long."));
            }
        }
    } else if panel.address.is_none() {
        content = content.child(text("Requests for you"));
        for (index, (thread, message)) in panel.recovery.iter().enumerate() {
            content = content.child(route_button(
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
                content = content.child(route_button(
                    format!("request-{}", item.cursor.message_id),
                    &item.title,
                    &item.thread_id,
                    &item.cursor.message_id,
                ));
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
