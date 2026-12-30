//! The huddle this app is in. There is at most one, and it belongs to the app, not to a screen: it
//! goes on until the person leaves, the microphone does not open, the server no longer counts them
//! in or cannot be asked for long after a dropped connection, or they start or join another.

mod speech;
#[cfg(test)]
mod tests;

use crate::transport::Client;
use crate::{
    State, app,
    navigation::{self, Pending, UNSENT},
    reader::{ask, object, string},
};
use hyperidle_audio::Call as Page;
use serde_json::Value;
use serde_json::{Value as Json, json};
use speech::{Heard, Speech};
use std::{
    path::PathBuf,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant, SystemTime},
};

const DROPPED: &str = "The connection dropped, so you left the huddle. Join again.";
const MIC_OFF: &str = "The microphone is off for HyperIdle. Turn it on in System Settings → \
                       Privacy & Security → Microphone, then join again.";
/// How long after a dropped connection the call waits to be told that it is still in.
const LOST_AFTER: Duration = Duration::from_secs(75);
const ASK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 2000 });

/// The web page that holds the microphone and talks to the others.
pub(crate) trait Sound {
    fn on_event(&self, wake: rune::Waker);
    fn drain(&self) -> Vec<Json>;
    fn receive(&self, from: &str, data: &Json);
    fn offer(&self, to: &str);
    fn remove(&self, id: &str);
    /// Who else is in, each with whether we are the side that makes the offers.
    fn roster(&self, others: &[(&str, bool)]);
    fn mute(&self, muted: bool);
    fn transcribe(&self, enabled: bool);
}

impl Sound for Page {
    fn on_event(&self, wake: rune::Waker) {
        Page::on_event(self, move || wake());
    }
    fn drain(&self) -> Vec<Json> {
        Page::drain(self)
    }
    fn receive(&self, from: &str, data: &Json) {
        Page::receive(self, from, data);
    }
    fn offer(&self, to: &str) {
        Page::offer(self, to);
    }
    fn remove(&self, id: &str) {
        Page::remove(self, id);
    }
    fn roster(&self, others: &[(&str, bool)]) {
        Page::roster(self, others);
    }
    fn mute(&self, muted: bool) {
        Page::mute(self, muted);
    }
    fn transcribe(&self, enabled: bool) {
        Page::transcribe(self, enabled);
    }
}

#[cfg(test)]
pub(crate) type Open = fn() -> Option<Box<dyn Sound>>;

#[derive(Default)]
pub(crate) struct Huddle {
    /// A start or join on its way to the server. The call in progress goes on until it is in.
    joining: Option<Joining>,
    /// Leaves still on their way to the server: the conversation reloads only once each lands.
    leaving: Vec<(String, Pending<Answer>)>,
    call: Option<Call>,
    offline: Option<app::Session>,
    #[cfg(test)]
    pub(crate) open: Option<Open>,
    #[cfg(test)]
    pub(crate) helper: Option<PathBuf>,
}

struct Joining {
    session: app::Session,
    thread: String,
    /// The visit of the conversation it was pressed in: only that one is told why it failed.
    visit: u64,
    /// The huddle joined, or none for one being started.
    huddle: Option<String>,
    changed: bool,
    reply: Option<Pending<Answer>>,
}

struct Call {
    session: app::Session,
    thread: String,
    visit: u64,
    id: String,
    sound: Box<dyn Sound>,
    mic_open: bool,
    muted: bool,
    speech: Option<Speech>,
    /// Who was in before us: we offer to them once the microphone opens.
    already_joined: Vec<String>,
    /// Who is in, as last read; a connection to someone no longer in is closed.
    members: Vec<(String, String)>,
    roster: Option<Pending<Answer>>,
    retry: Option<Instant>,
    /// The conversation changed while its roster was being read.
    changed: bool,
    /// The live connection dropped and the server has not yet said that we are still in.
    lost: Option<Lost>,
}

struct Lost {
    until: SystemTime,
    /// The connection is back, so the server can be asked.
    ask: Option<Instant>,
    _cancel: std::sync::mpsc::Sender<()>,
}

impl Call {
    /// The page repairs links that do not work: it has to know whom to expect.
    fn tell_roster(&self) {
        let me = &self.session.user;
        // Of two people, the one whose id sorts first makes the offers.
        let others: Vec<(&str, bool)> = self
            .members
            .iter()
            .filter(|(m, _)| m != me)
            .map(|(m, _)| (m.as_str(), me < m))
            .collect();
        self.sound.roster(&others);
    }
}

type Answer = Result<Value, Option<String>>;

struct Ask {
    path: &'static str,
    body: Value,
}

impl navigation::Request for Ask {
    type Output = Answer;
    fn writes(&self) -> bool {
        self.path.starts_with("actions/")
    }
    fn run(self, client: &Client, session: &app::Session) -> navigation::Result<Answer> {
        let answer = ask(client, &session.link, self.path, &self.body);
        // A call's write says its own failure, or none as the old page did: it is never one that
        // went missing with its screen.
        crate::transport::settled();
        answer
    }
}

fn adjust(thread: &str, huddle: &str, op: &str) -> Ask {
    let message = object([("id", huddle.into()), ("huddle", op.into())]);
    Ask {
        path: "actions/adjust_thread",
        body: object([("id", thread.into()), ("message", message)]),
    }
}

/// Everyone in the huddle message, or nobody once it has ended.
fn inside(message: &Value) -> Vec<(String, String)> {
    let Some(payload) = message.get("payload") else {
        return vec![];
    };
    if payload.get("endedAt").is_some_and(|at| !at.is_null()) {
        return vec![];
    }
    let people = payload.get("people").and_then(Value::as_array);
    people
        .into_iter()
        .flatten()
        .filter(|p| p.get("leftAt").is_some_and(Value::is_null))
        .filter_map(|p| {
            Some((
                string(p, "id")?.to_owned(),
                string(p, "joinedAt")?.to_owned(),
            ))
        })
        .collect()
}

// Rune snapshots have no window for WebKit. Supply just the microphone's answer.
#[cfg(debug_assertions)]
struct Silent(std::cell::Cell<Option<Json>>);

#[cfg(debug_assertions)]
impl Sound for Silent {
    fn on_event(&self, wake: rune::Waker) {
        wake();
    }
    fn drain(&self) -> Vec<Json> {
        self.0.take().into_iter().collect()
    }
    fn receive(&self, _: &str, _: &Json) {}
    fn offer(&self, _: &str) {}
    fn remove(&self, _: &str) {}
    fn roster(&self, _: &[(&str, bool)]) {}
    fn mute(&self, _: bool) {}
    fn transcribe(&self, _: bool) {}
}

fn page() -> Option<Box<dyn Sound>> {
    #[cfg(debug_assertions)]
    if let Ok(mic) = std::env::var("HYPERIDLE_SNAPSHOT_MIC") {
        let event = match mic.as_str() {
            "waiting" => None,
            "refused" => Some(json!({"type":"microphone_failed","name":"NotAllowedError"})),
            _ => Some(json!({"type":"ready"})),
        };
        return Some(Box::new(Silent(std::cell::Cell::new(event))));
    }
    Page::open().map(|p| Box::new(p) as Box<dyn Sound>)
}

impl Huddle {
    /// Whether the app is in a call, whatever screen is open.
    pub(crate) fn active(&self) -> bool {
        self.call.is_some()
    }

    /// The huddle this person's call is in, with whether the microphone is open and muted.
    pub(crate) fn call(&self, session: &app::Session) -> Option<(&str, bool, bool)> {
        let call = self.call.as_ref()?;
        call.session.is_person_of(&Ok(session.clone())).then_some((
            call.id.as_str(),
            call.mic_open,
            call.muted,
        ))
    }

    fn open(&self) -> Option<Box<dyn Sound>> {
        #[cfg(test)]
        if let Some(open) = self.open {
            return open();
        }
        page()
    }

    fn helper(&self) -> Option<PathBuf> {
        #[cfg(test)]
        if self.open.is_some() {
            return self.helper.clone();
        }
        crate::composer::speech_path().cloned()
    }
}

impl State {
    /// Starts a huddle in `thread`, or joins the one named.
    pub(crate) fn start_huddle(&mut self, thread: &str, huddle: Option<String>) {
        if self.huddle.joining.is_some() || !self.reader.is_thread(thread) {
            return;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        let request = match &huddle {
            Some(huddle) => adjust(thread, huddle, "join"),
            None => Ask {
                path: "actions/send_message",
                body: object([
                    ("threadId", thread.into()),
                    ("huddle", Value::Object(Default::default())),
                ]),
            },
        };
        self.huddle.joining = Some(Joining {
            session: session.clone(),
            thread: thread.into(),
            visit: self.reader.visit(),
            huddle,
            changed: false,
            reply: navigation::dispatch(commands, session, request),
        });
        self.reader.call_problem = None;
    }

    /// The server has let us in: the call starts, and ends the one before it.
    fn begin(&mut self, joining: Joining, data: Value) {
        let Joining {
            session,
            thread,
            visit,
            huddle,
            ..
        } = joining;
        let id = huddle.clone().or_else(|| {
            data.get("message")
                .and_then(|m| string(m, "id"))
                .map(str::to_owned)
        });
        let Some(id) = id else { return };
        // Who is in as of this join; whoever starts one is alone.
        let members = data
            .get("messages")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .find(|row| string(row, "id") == Some(id.as_str()))
            })
            .map(inside)
            .unwrap_or_default();
        self.huddle.call = None;
        self.refresh_after_send(&thread);
        let (Some(sound), Some(wake)) = (self.huddle.open(), self.wake.clone()) else {
            self.huddle_send(&session, adjust(&thread, &id, "leave"));
            self.huddle_problem(visit, "The microphone could not start: no call page".into());
            return;
        };
        sound.on_event(wake);
        let call = Call {
            session,
            thread,
            visit,
            id,
            sound,
            mic_open: false,
            muted: false,
            speech: None,
            already_joined: members.iter().map(|(id, _)| id.clone()).collect(),
            members,
            roster: None,
            retry: None,
            changed: false,
            lost: None,
        };
        call.tell_roster();
        self.huddle.call = Some(call);
        if self
            .huddle
            .offline
            .as_ref()
            .is_some_and(|s| s.is_person_of(&self.status))
        {
            self.huddle_dropped();
        } else if joining.changed {
            // A change can arrive before the reply to our own join.
            self.read_roster();
        }
    }

    pub(crate) fn leave_huddle(&mut self) {
        // What was said just before still goes out first.
        self.poll_said();
        if let Some(call) = self.huddle.call.take() {
            if let Some(commands) = &self.commands
                && let Some(pending) = navigation::dispatch(
                    commands,
                    &call.session,
                    adjust(&call.thread, &call.id, "leave"),
                )
            {
                self.huddle.leaving.push((call.thread, pending));
            }
        }
    }

    pub(crate) fn mute_huddle(&mut self) {
        if let Some(call) = &mut self.huddle.call {
            call.muted = !call.muted;
            call.sound.mute(call.muted);
        }
    }

    /// Drops the call and whatever is on its way, as closing the window did.
    pub(crate) fn end_huddle(&mut self) {
        self.huddle.joining = None;
        self.huddle.leaving.clear();
        self.huddle.call = None;
    }

    /// Requests go out in the order they are made, so a leave never overtakes its join.
    fn huddle_send(&self, session: &app::Session, request: Ask) {
        if let Some(commands) = &self.commands {
            drop(navigation::dispatch(commands, session, request));
        }
    }

    /// Why a start, a join or the microphone failed: above the box of the conversation it was
    /// pressed in, if that is still the one open.
    fn huddle_problem(&mut self, visit: u64, words: String) {
        if self.reader.visit() == visit {
            self.reader.problem = Some(words);
        }
    }

    /// What went wrong during a call: under the strip of whichever conversation is open. With
    /// none open nobody is told.
    fn call_problem(&mut self, words: String) {
        if self.navigation.is_home() && self.reader.thread_id().is_some() {
            self.reader.call_problem = Some(words);
        }
    }

    /// A peer's signal, off the live connection.
    pub(crate) fn huddle_signal(&mut self, huddle: &str, from: &str, data: &str) {
        if let Some(call) = &self.huddle.call
            && call.id == huddle
            && call.session.user != from
            && let Ok(data) = serde_json::from_str::<Json>(data)
        {
            call.sound.receive(from, &data);
        }
    }

    /// The huddle this app is in, told to the server over the live connection.
    pub(crate) fn huddle_id(&self) -> Option<String> {
        Some(self.huddle.call.as_ref()?.id.clone())
    }

    /// The topic the call listens on, wherever the person is.
    pub(crate) fn huddle_topic(&self) -> Option<String> {
        let call = self.huddle.call.as_ref()?;
        Some(format!("thread:{}", call.thread))
    }

    /// The huddle's conversation changed: who is in it may have.
    pub(crate) fn huddle_changed(&mut self, topic: &str) {
        if let Some(joining) = &mut self.huddle.joining
            && topic.strip_prefix("thread:") == Some(joining.thread.as_str())
        {
            joining.changed = true;
        }
        if self.huddle_topic().as_deref() == Some(topic) {
            self.read_roster();
        }
    }

    pub(crate) fn read_roster(&mut self) {
        let (Some(call), Some(commands)) = (&mut self.huddle.call, &self.commands) else {
            return;
        };
        call.retry = None;
        call.changed = call.roster.is_some();
        if call.changed {
            return;
        }
        let body = object([
            ("threadId", call.thread.as_str().into()),
            ("messageId", call.id.as_str().into()),
        ]);
        let request = Ask {
            path: "reads/read_message",
            body,
        };
        call.roster = navigation::dispatch(commands, &call.session, request);
    }

    /// Sound goes from person to person, so the call outlives a dropped connection.
    pub(crate) fn huddle_dropped(&mut self) {
        self.huddle.offline = self.status.as_ref().ok().cloned();
        let Some(call) = &mut self.huddle.call else {
            return;
        };
        call.roster = None;
        call.retry = None;
        if let Some(lost) = &mut call.lost {
            lost.ask = None;
            return;
        }
        let until = SystemTime::now() + LOST_AFTER;
        let (cancel, stop) = std::sync::mpsc::channel();
        call.lost = Some(Lost {
            until,
            ask: None,
            _cancel: cancel,
        });
        if let Some(wake) = self.wake.clone() {
            std::thread::spawn(move || {
                use std::sync::mpsc::RecvTimeoutError::Timeout;
                while let Ok(left) = until.duration_since(SystemTime::now())
                    && stop.recv_timeout(left.min(ASK_AGAIN)) == Err(Timeout)
                {
                    wake();
                }
            });
        }
    }

    pub(crate) fn huddle_again(&mut self) {
        self.huddle.offline = None;
        if let Some(joining) = &mut self.huddle.joining {
            joining.changed = true;
        }
        let Some(call) = &mut self.huddle.call else {
            return;
        };
        // poll_huddle handles a new address or another person after the live events.
        if self.status.as_ref().ok() != Some(&call.session) {
            return;
        }
        if let Some(lost) = &mut call.lost {
            lost.ask = Some(Instant::now() + ASK_AGAIN);
        }
        call.roster = None;
        self.read_roster();
    }

    /// Ends a call that could not be confirmed, and asks again until then.
    fn poll_lost(&mut self) -> bool {
        let Some(call) = &mut self.huddle.call else {
            return false;
        };
        let Some(lost) = &mut call.lost else {
            return false;
        };
        let now = Instant::now();
        if SystemTime::now() >= lost.until {
            self.huddle.call = None;
            self.call_problem(DROPPED.into());
            return true;
        }
        if call.roster.is_none() && lost.ask.is_some_and(|ask| now >= ask) {
            lost.ask = Some(now + ASK_AGAIN);
            self.read_roster();
        }
        false
    }

    pub(crate) fn poll_huddle(&mut self, tx: &mut rune::Tx) -> bool {
        // Another person, or nobody: the old page was loaded afresh.
        let other = |session: &app::Session| !session.is_person_of(&self.status);
        if self
            .huddle
            .joining
            .as_ref()
            .is_some_and(|j| other(&j.session))
            || self.huddle.call.as_ref().is_some_and(|c| other(&c.session))
        {
            self.end_huddle();
            return true;
        }
        // A workspace restart changes the address without a socket drop event, and may be
        // connected already.
        if let Some(call) = &mut self.huddle.call
            && let Ok(session) = &self.status
            && call.session != *session
        {
            call.session = session.clone();
            let connected = self.huddle.offline.is_none();
            self.huddle_dropped();
            if connected {
                self.huddle_again();
            }
        }
        let mut changed = false;
        if let Some(joining) = &mut self.huddle.joining
            && let Some(answer) = Pending::poll(&mut joining.reply, UNSENT)
        {
            let joining = self.huddle.joining.take().unwrap();
            match answer {
                Ok(Ok(data)) => self.begin(joining, data),
                Ok(Err(words)) => {
                    let fallback = if joining.huddle.is_some() {
                        "Could not join huddle."
                    } else {
                        "Could not start huddle."
                    };
                    let words = words.unwrap_or_else(|| fallback.into());
                    self.huddle_problem(joining.visit, words);
                }
                // No answer to read: as the old page, nothing happens.
                Err(_) => {}
            }
            changed = true;
        }
        for (thread, pending) in std::mem::take(&mut self.huddle.leaving) {
            let mut slot = Some(pending);
            if Pending::poll(&mut slot, UNSENT).is_some() {
                self.refresh_after_send(&thread);
                changed = true;
            } else if let Some(pending) = slot {
                self.huddle.leaving.push((thread, pending));
            }
        }
        changed | self.poll_lost() | self.poll_sound() | self.poll_said() | self.poll_roster(tx)
    }

    fn poll_sound(&mut self) -> bool {
        let Some(events) = self.huddle.call.as_ref().map(|c| c.sound.drain()) else {
            return false;
        };
        let mut changed = false;
        for event in events {
            let Some(call) = &mut self.huddle.call else {
                break;
            };
            let field = |key: &str| event[key].as_str().unwrap_or_default();
            match field("type") {
                "ready" => {
                    call.mic_open = true;
                    // Only now: the page answers first what came while macOS asked, and offers
                    // nothing to someone it is connected to.
                    for other in std::mem::take(&mut call.already_joined) {
                        if other != call.session.user {
                            call.sound.offer(&other);
                        }
                    }
                    changed = true;
                    self.start_writing();
                }
                "microphone_failed" => {
                    let words = if field("name") == "NotAllowedError" {
                        MIC_OFF.into()
                    } else {
                        format!("The microphone could not start: {}", field("message"))
                    };
                    let visit = call.visit;
                    self.leave_huddle();
                    self.huddle_problem(visit, words);
                    changed = true;
                }
                "speech_failed" => {
                    call.speech = None;
                    self.call_problem("Dictation could not start.".into());
                    changed = true;
                }
                "samples" => {
                    if let Some(speech) = &call.speech {
                        speech.feed(field("pcm"));
                    }
                }
                "signal" => {
                    let frame = json!({"type":"signal","huddleId":call.id,"to":event["to"],"data":event["data"]});
                    if let Some(live) = &self.live {
                        live.order(crate::live::Order::Send(frame.to_string()));
                    }
                }
                _ => {}
            }
        }
        changed
    }

    /// Has the call's sound written down, where this computer can.
    fn start_writing(&mut self) {
        let (Some(path), Some(wake)) = (self.huddle.helper(), self.wake.clone()) else {
            return;
        };
        let Some(call) = &mut self.huddle.call else {
            return;
        };
        match Speech::start(&mut std::process::Command::new(path), wake) {
            Ok(speech) => {
                call.speech = Some(speech);
                call.sound.transcribe(true);
            }
            Err(error) => {
                self.call_problem(format!("The speech helper could not start: {error}"));
            }
        }
    }

    /// Each sentence goes to the huddle's conversation, wherever the person is.
    fn poll_said(&mut self) -> bool {
        let mut changed = false;
        while let Some(call) = &mut self.huddle.call
            && let Some(speech) = &call.speech
        {
            match speech.heard.try_recv() {
                Ok(Heard::Said(text)) => {
                    let body = object([
                        ("threadId", call.thread.as_str().into()),
                        ("text", text.into()),
                    ]);
                    let session = call.session.clone();
                    let request = Ask {
                        path: "actions/send_message",
                        body,
                    };
                    self.huddle_send(&session, request);
                }
                Ok(Heard::Failed(words)) => {
                    call.speech = None;
                    call.sound.transcribe(false);
                    self.call_problem(words);
                    changed = true;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        changed
    }

    fn poll_roster(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(call) = &mut self.huddle.call else {
            return false;
        };
        if let Some(due) = call.retry {
            if Instant::now() >= due {
                self.read_roster();
            } else {
                tx.wake_after(due.saturating_duration_since(Instant::now()));
            }
            return false;
        }
        let Some(answer) = Pending::poll(&mut call.roster, UNSENT) else {
            return false;
        };
        let again = std::mem::take(&mut call.changed);
        // A huddle that was edited into something else, was deleted, or may no longer be read is
        // over. Any other failure says nothing.
        let members = match answer {
            Ok(Ok(data)) => data.get("message").map(|message| {
                if string(message, "type") == Some("huddle") {
                    inside(message)
                } else {
                    vec![]
                }
            }),
            Ok(Err(Some(words))) if words == "Not found" => Some(vec![]),
            _ => None,
        };
        if let Some(members) = members {
            if !members.iter().any(|(id, _)| id == &call.session.user) {
                // Ended or taken out elsewhere: the microphone must not stay on.
                let thread = call.thread.clone();
                let lost = call.lost.is_some();
                self.huddle.call = None;
                self.refresh_after_send(&thread);
                if lost {
                    self.call_problem(DROPPED.into());
                }
                return true;
            }
            if call.lost.as_ref().is_some_and(|l| l.ask.is_some()) {
                call.lost = None;
            }
            // Someone may have left and rejoined between reads.
            for (gone, _) in call.members.iter().filter(|m| !members.contains(m)) {
                call.already_joined.retain(|id| id != gone);
                call.sound.remove(gone);
            }
            call.members = members;
            call.tell_roster();
        } else if !again && call.lost.is_none() {
            // This may be the only notice of somebody leaving.
            call.retry = Some(Instant::now() + ASK_AGAIN);
            tx.wake_after(ASK_AGAIN);
        }
        if again {
            self.read_roster();
        }
        false
    }
}
