mod speech;
use super::*;
use crate::design::controls::{Kind, Size, btn};
use hyperidle_audio::Call;
use hyperidle_connect::huddle::Channel;
use serde_json::Value as Json;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::{mpsc as async_queue, watch};

const OFFLINE: &str = "Couldn’t connect to the huddle. Refresh and try again.";
const MIC: &str =
    "Microphone unavailable. Check HyperIdle’s microphone permission in System Settings.";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, Hash, PartialEq)]
struct WorkerKey {
    base: String,
    workspace: String,
    user: String,
    thread: String,
}

static WORKERS: OnceLock<Mutex<HashMap<WorkerKey, watch::Receiver<()>>>> = OnceLock::new();

fn register_worker(key: WorkerKey) -> (watch::Sender<()>, Option<watch::Receiver<()>>) {
    let map = WORKERS.get_or_init(Default::default);
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, rx| rx.has_changed().is_ok());
    let (tx, rx) = watch::channel(());
    let prev = guard.insert(key, rx);
    (tx, prev)
}

trait AudioCall {
    fn transcribe(&self, enabled: bool);
    fn closed(&self) -> bool;
    fn on_event(&self, wake: rune::Waker);
    fn drain(&self) -> Vec<Json>;
    fn receive(&self, from: &str, data: &Json);
    fn offer(&self, to: &str);
    fn remove(&self, id: &str);
}

impl AudioCall for Call {
    fn transcribe(&self, enabled: bool) {
        Call::transcribe(self, enabled)
    }
    fn closed(&self) -> bool {
        Call::closed(self)
    }

    fn on_event(&self, wake: rune::Waker) {
        Call::on_event(self, move || wake());
    }

    fn drain(&self) -> Vec<Json> {
        Call::drain(self)
    }

    fn receive(&self, from: &str, data: &Json) {
        Call::receive(self, from, data);
    }

    fn offer(&self, to: &str) {
        Call::offer(self, to);
    }

    fn remove(&self, id: &str) {
        Call::remove(self, id);
    }
}

fn open_call() -> Option<Box<dyn AudioCall>> {
    Call::open().map(|c| Box::new(c) as Box<dyn AudioCall>)
}

#[derive(Default)]
pub(super) struct Panel {
    active: Option<Active>,
    notice: Option<(app::Session, String, &'static str)>,
}

struct Active {
    id: u64,
    session: app::Session,
    thread: String,
    window: Option<Box<dyn AudioCall>>,
    open: fn() -> Option<Box<dyn AudioCall>>,
    events: Receiver<Event>,
    speech: Option<speech::Speech>,
    speech_failed: bool,
    signals: async_queue::Sender<Outgoing>,
    members: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Outgoing {
    Signal(String, Json),
    Say(String),
}
enum Event {
    SpeechFailed,
    Joined(Vec<String>),
    Signal(String, Json),
    Roster(Vec<String>),
    Left,
}

impl Reader {
    pub(crate) fn in_huddle(&self) -> bool {
        self.huddle.active.is_some()
    }
}

fn live(page: &Page) -> Option<&str> {
    page.rows.iter().find_map(|m| {
        if redacted(m) {
            return None;
        }
        let p = m.get("payload")?;
        (string(m, "type") == Some("huddle")
            && string(p, "startedAt").is_some_and(|s| !s.is_empty())
            && p.get("endedAt") == Some(&Value::Null))
        .then(|| string(m, "id").filter(|s| !s.is_empty()))?
    })
}

pub(super) fn controls(state: &State, mut base: El) -> El {
    let reader = &state.reader;
    let (Ok(session), Some(id), Some(page)) = (&state.status, &reader.thread, &reader.page) else {
        return base;
    };
    if session.user.is_empty() || state.composer.recording() {
        return base;
    }
    if let Some(active) = &reader.huddle.active {
        if !active.matches(session, id) {
            return base;
        }
        let label = if active.window.is_some() {
            "Leave huddle"
        } else {
            "Cancel joining"
        };
        if active.speech_failed {
            base = base.child(text("Transcription unavailable. Audio is still on.").wrap());
        }
        let active_id = active.id;
        let expected_session = session.clone();
        let expected_thread = id.clone();
        return base.child(
            btn(Kind::Leave, Size::Normal, "leave-huddle", label).on_press(move |s: &mut State| {
                s.leave_huddle(&expected_session, &expected_thread, active_id);
            }),
        );
    }
    if let Some((notice_session, notice_thread, notice)) = &reader.huddle.notice
        && notice_session == session
        && notice_thread == id
    {
        base = base.child(text(*notice).color(Color::srgb(MUTED)).wrap());
    }
    let join = live(page).map(str::to_owned);
    let (key, label) = if join.is_some() {
        ("join-huddle", "Join huddle")
    } else if page.newer.is_none() {
        ("start-huddle", "Start huddle")
    } else {
        return base;
    };
    let expected_session = session.clone();
    let expected_thread = id.clone();
    base.child(
        btn(Kind::Huddle, Size::Normal, key, label).on_press(move |s: &mut State| {
            s.start_huddle(&expected_session, &expected_thread, join.as_deref())
        }),
    )
}

async fn run(
    session: app::Session,
    thread: String,
    join: Option<String>,
    mut signals: async_queue::Receiver<Outgoing>,
    prev: Option<watch::Receiver<()>>,
    publish: impl Fn(Event) -> bool,
) -> Result<(), hyperidle_connect::Error> {
    if let Some(mut prev) = prev {
        // Keep the ordering across rapid join-cancel-join, even after our UI closes.
        let _ = prev.changed().await;
    }
    if signals.is_closed() {
        return Ok(());
    }
    let base = session.link.endpoint.to_string();
    let mut channel = Channel::open(
        &base,
        &session.link.key,
        &session.user,
        &thread,
        join.as_deref(),
    )
    .await?;
    let mut members = channel.members().to_vec();
    if signals.is_closed() || !publish(Event::Joined(members.clone())) {
        return channel.leave().await;
    }
    let mut result = Ok(());
    let mut already_left = false;
    let mut speech_failed = false;
    loop {
        if signals.is_closed() {
            break;
        }
        tokio::select! {
            biased;
            outgoing = signals.recv() => {
                if signals.is_closed() {
                    break;
                }
                match outgoing {
                    None => break,
                    Some(Outgoing::Say(text)) => {
                        if !speech_failed && channel.say(&text).await.is_err() {
                            speech_failed = true;
                            if !publish(Event::SpeechFailed) {
                                break;
                            }
                        }
                    }
                    Some(Outgoing::Signal(to, data)) => {
                        if to != session.user
                            && channel.members().contains(&to)
                            && let Err(err) = channel.signal(&to, &data).await
                        {
                            result = Err(err);
                            break;
                        }
                    }
                }
            }
            incoming = channel.next() => {
                match incoming {
                    Ok(Some(frame)) => {
                        if channel.members() != members {
                            members = channel.members().to_vec();
                            if !publish(Event::Roster(members.clone())) {
                                break;
                            }
                        }
                        if frame["type"] == "signal"
                            && let Some(from) = frame["from"].as_str()
                            && from != session.user
                            && !publish(Event::Signal(from.into(), frame["data"].clone()))
                        {
                            break;
                        }
                    }
                    Ok(None) => {
                        already_left = true;
                        publish(Event::Left);
                        break;
                    }
                    Err(err) => {
                        result = Err(err);
                        break;
                    }
                }
            }
        }
    }
    if !already_left {
        let _ = channel.leave().await;
    }
    result
}

impl State {
    fn huddle_visible(&self) -> bool {
        self.navigation.is_home()
            && !self.you.open
            && !self.find.active
            && !self.reader.controls.open
            && !self.tasks.is_open()
            && !self.conversation.open
    }

    fn leave_huddle(&mut self, expected_session: &app::Session, expected_thread: &str, id: u64) {
        if !self.huddle_visible()
            || self.status.as_ref() != Ok(expected_session)
            || expected_session.user.is_empty()
            || self.reader.thread.as_deref() != Some(expected_thread)
            || self.reader.page.is_none()
        {
            return;
        }
        if self
            .reader
            .huddle
            .active
            .as_ref()
            .is_some_and(|a| a.id == id && a.matches(expected_session, expected_thread))
        {
            self.reader.huddle = Panel::default();
            self.reader.refresh_now();
        }
    }

    fn start_huddle(
        &mut self,
        expected_session: &app::Session,
        expected_thread: &str,
        join: Option<&str>,
    ) {
        let (Ok(session), Some(thread), Some(page), Some(wake)) = (
            &self.status,
            &self.reader.thread,
            &self.reader.page,
            self.reader.wake.clone(),
        ) else {
            return;
        };
        if session.user.is_empty()
            || session != expected_session
            || thread != expected_thread
            || self.composer.recording()
            || self.reader.huddle.active.is_some()
            || live(page) != join
            || join.is_none() && page.newer.is_some()
            || !self.huddle_visible()
        {
            return;
        }
        let (signals, rx) = async_queue::channel(128);
        let (tx, events) = mpsc::sync_channel(256);
        let session = session.clone();
        let thread = thread.clone();
        let join = join.map(str::to_owned);
        let (done, prev) = register_worker(WorkerKey {
            base: session.link.endpoint.to_string(),
            workspace: session.link.workspace.clone(),
            user: session.user.clone(),
            thread: thread.clone(),
        });
        let worker_session = session.clone();
        let worker_thread = thread.clone();
        self.reader.huddle.notice = None;
        if std::thread::Builder::new()
            .name("huddle".into())
            .spawn(move || {
                let _done = done;
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    let _ = rt.block_on(run(worker_session, worker_thread, join, rx, prev, |e| {
                        let sent = tx.try_send(e).is_ok();
                        wake();
                        sent
                    }));
                }
                drop(tx);
                wake();
            })
            .is_err()
        {
            self.reader.huddle.notice = Some((session, thread, OFFLINE));
            return;
        }
        self.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session,
            thread,
            signals,
            events,
            window: None,
            open: open_call,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
    }

    pub(crate) fn poll_huddle(&mut self) -> bool {
        if self.reader.huddle.active.is_none() {
            if let Some((session, thread, _)) = &self.reader.huddle.notice
                && (self.status.as_ref() != Ok(session)
                    || self.reader.thread.as_deref() != Some(thread.as_str()))
            {
                self.reader.huddle.notice = None;
                return true;
            }
            return false;
        }
        let Some(active) = &mut self.reader.huddle.active else {
            return false;
        };
        let result = if let (Ok(session), Some(id), Some(wake)) =
            (&self.status, &self.reader.thread, &self.reader.wake)
            && active.matches(session, id)
            && self.navigation.is_home()
            && !self.you.open
            && !self.conversation.open
        {
            active.poll(wake)
        } else {
            Err(None)
        };
        match result {
            Ok(changed) => {
                if changed {
                    self.reader.refresh_now()
                }
                changed
            }
            Err(notice) => {
                let notice = notice.and_then(|msg| {
                    let (Ok(session), Some(id)) = (&self.status, &self.reader.thread) else {
                        return None;
                    };
                    Some((session.clone(), id.clone(), msg))
                });
                self.reader.huddle = Panel {
                    active: None,
                    notice,
                };
                self.reader.refresh_now();
                true
            }
        }
    }
}

impl Active {
    fn matches(&self, session: &app::Session, thread: &str) -> bool {
        !session.user.is_empty() && self.session == *session && self.thread == thread
    }

    fn poll(&mut self, wake: &rune::Waker) -> Result<bool, Option<&'static str>> {
        let mut changed = false;
        let was_failed = self.speech_failed;
        let mut outgoing = Vec::new();
        if let Some(window) = &self.window {
            if window.closed() {
                return Err(None);
            }
            for e in window.drain() {
                match e["type"].as_str() {
                    Some("ended") => return Err(None),
                    Some("microphone_failed") => return Err(Some(MIC)),
                    Some("ready") => {
                        if self.speech.is_none()
                            && !self.speech_failed
                            && let Some(path) = crate::composer::speech_path()
                        {
                            self.speech = speech::Speech::start(
                                &mut std::process::Command::new(path),
                                wake.clone(),
                            )
                            .ok();
                            if self.speech.is_some() {
                                window.transcribe(true);
                            } else {
                                self.speech_failed = true;
                            }
                            changed = true;
                        }
                    }
                    Some("speech_failed") => self.speech_failed = true,
                    Some("samples") => {
                        if !self.speech_failed
                            && let Some(s) = &self.speech
                            && !e["pcm"].as_str().is_some_and(|block| s.feed(block))
                        {
                            self.speech_failed = true;
                        }
                    }
                    Some("signal") => {
                        if let Some(to) = e["to"].as_str() {
                            outgoing.push((to.to_owned(), e["data"].clone()));
                        }
                    }
                    _ => {}
                }
            }
        }
        loop {
            match self.events.try_recv() {
                Ok(Event::SpeechFailed) => self.speech_failed = true,
                Ok(Event::Joined(members)) => {
                    if self.window.is_some() {
                        continue;
                    }
                    let Some(pos) = members.iter().position(|id| id == &self.session.user) else {
                        return Err(None);
                    };
                    let window = (self.open)().ok_or(Some(OFFLINE))?;
                    window.on_event(wake.clone());
                    let mut offered = HashSet::new();
                    for id in &members[..pos] {
                        if offered.insert(id.as_str()) {
                            window.offer(id);
                        }
                    }
                    self.members = members;
                    self.window = Some(window);
                    changed = true;
                }
                Ok(Event::Signal(from, data)) => {
                    if from != self.session.user
                        && let Some(w) = &self.window
                    {
                        w.receive(&from, &data);
                    }
                }
                Ok(Event::Roster(members)) => {
                    if !members.contains(&self.session.user) {
                        return Err(None);
                    }
                    if self.members != members {
                        if let Some(w) = &self.window {
                            for id in &self.members {
                                if !members.contains(id) {
                                    w.remove(id);
                                }
                            }
                        }
                        self.members = members;
                        changed = true;
                    }
                }
                Ok(Event::Left) => return Err(None),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err(Some(OFFLINE)),
            }
        }
        if let Some(speech) = &self.speech {
            while !self.speech_failed {
                match speech.lines.try_recv() {
                    Ok(Some(line)) => {
                        self.speech_failed = self.signals.try_send(Outgoing::Say(line)).is_err()
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    _ => self.speech_failed = true,
                }
            }
        }
        if self.speech_failed {
            if let Some(w) = &self.window
                && (self.speech.is_some() || !was_failed)
            {
                w.transcribe(false);
            }
            self.speech = None;
            if !was_failed {
                changed = true;
            }
        }
        for (to, data) in outgoing {
            if to == self.session.user || !self.members.contains(&to) {
                continue;
            }
            if let Err(err) = self.signals.try_send(Outgoing::Signal(to, data)) {
                if matches!(err, async_queue::error::TrySendError::Closed(_)) {
                    while let Ok(ev) = self.events.try_recv() {
                        if matches!(ev, Event::Left) {
                            return Err(None);
                        }
                    }
                }
                return Err(Some(OFFLINE));
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Endpoint;
    use rune::{Env, Runtime};

    #[test]
    fn huddle_controls() {
        let session = app::Session {
            user: "ada".into(),
            link: Connection {
                workspace: "studio".into(),
                key: "test".into(),
                boot: "b".into(),
                endpoint: Endpoint::Local(1),
            },
        };
        let page=Page::parse(json(r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[{"id":"old","threadId":"t","type":"huddle","createdAt":"now","payload":{"startedAt":"now","endedAt":"later"}}]}"#).unwrap(),"t").unwrap();
        let state = State {
            look: Default::default(),
            lost: false,
            status: Ok(session.clone()),
            reader: Reader {
                thread: Some("t".into()),
                page: Some(page),
                ..Default::default()
            },
            navigation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            profile: Default::default(),
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: None,
            find: Default::default(),
            conversation: Default::default(),
            composer: Default::default(),
            messages: Default::default(),
            delivery: None,
            updates: None,
        };
        let mut rt = Runtime::new(
            state,
            |s, _| view(s, col().w_full().h_full()),
            (720., 720.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        assert!(rt.find("start-huddle").is_some());
        rt.update(|s,_|s.reader.page.as_mut().unwrap().rows.push(json(r#"{"id":"live","threadId":"t","type":"huddle","createdAt":"now","payload":{"startedAt":"now","endedAt":null}}"#).unwrap()));
        for _ in 0..15 {
            rt.frame(1. / 60.);
        }
        assert!(rt.find("join-huddle").is_some());
        assert!(rt.find("start-huddle").is_none());
        let (send, rx) = mpsc::sync_channel(4);
        let (signals, mut output) = async_queue::channel(4);
        rt.update(|s, _| {
            s.reader.wake = Some(std::sync::Arc::new(|| {}));
            s.start_huddle(&session, "t", None);
            assert!(s.reader.huddle.active.is_none());
            s.reader.huddle.active = Some(Active {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                session: session.clone(),
                thread: "t".into(),
                window: None,
                open: || None,
                events: rx,
                signals,
                speech: None,
                speech_failed: false,
                members: vec![],
            });
        });
        for _ in 0..15 {
            rt.frame(1. / 60.);
        }
        assert!(rt.find("leave-huddle").is_some());
        rt.update(|s, _| {
            let Ok(active) = &mut s.status else { panic!() };
            active.link.workspace = "elsewhere".into();
            assert!(s.poll_huddle());
            assert!(s.reader.huddle.active.is_none());
        });
        assert!(send.try_send(Event::Joined(vec!["ada".into()])).is_err());
        assert!(matches!(
            output.try_recv(),
            Err(async_queue::error::TryRecvError::Disconnected)
        ));
    }

    fn test_session(workspace: &str, user: &str, boot: &str, port: u16) -> app::Session {
        app::Session {
            user: user.into(),
            link: Connection {
                workspace: workspace.into(),
                key: "test-key".into(),
                boot: boot.into(),
                endpoint: Endpoint::Local(port),
            },
        }
    }

    fn test_state(session: app::Session, page: Page) -> State {
        State {
            look: Default::default(),
            lost: false,
            status: Ok(session),
            reader: Reader {
                wake: Some(std::sync::Arc::new(|| {})),
                thread: Some("t".into()),
                page: Some(page),
                ..Default::default()
            },
            navigation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            profile: Default::default(),
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: None,
            find: Default::default(),
            conversation: Default::default(),
            composer: Default::default(),
            messages: Default::default(),
            delivery: None,
            updates: None,
        }
    }

    #[test]
    fn redacted_live_huddle_is_ignored_and_shows_start_huddle() {
        let session = test_session("studio", "ada", "b1", 1);
        let page = Page::parse(
            json(
                r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[
                    {"id":"r1","threadId":"t","type":"huddle","createdAt":"2026-10-20T10:02:00.000Z","redactedAt":"2026-10-20T10:03:00.000Z","payload":{"startedAt":"2026-10-20T10:02:00.000Z","endedAt":null}},
                    {"id":"r2","threadId":"t","type":"huddle","createdAt":"2026-10-20T10:00:00.000Z","payload":{"redacted":true,"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null}}
                ]}"#,
            )
            .unwrap(),
            "t",
        )
        .unwrap();
        assert_eq!(live(&page), None, "redacted huddles must not count as live");
        let mut rt = Runtime::new(
            test_state(session, page),
            |s, _| view(s, col().w_full().h_full()),
            (720., 720.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        assert!(rt.find("start-huddle").is_some());
        assert!(rt.find("join-huddle").is_none());
    }

    #[test]
    fn stale_leave_and_start_callbacks_and_session_boot_switch() {
        let s1 = test_session("studio", "ada", "b1", 1);
        let page = Page::parse(
            json(r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[]}"#).unwrap(),
            "t",
        )
        .unwrap();
        let mut rt = Runtime::new(
            test_state(s1.clone(), page),
            |s, _| view(s, col().w_full().h_full()),
            (720., 720.),
            Env::new(false, 2.),
        );

        // 1. Stale leave-huddle from huddle #1 must not kill huddle #2 in the same room.
        let (_tx1, rx1) = mpsc::sync_channel(4);
        let (sig1, _out1) = async_queue::channel(4);
        rt.update(|s, _| {
            s.reader.huddle.active = Some(Active {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                session: s1.clone(),
                thread: "t".into(),
                window: None,
                open: || None,
                events: rx1,
                signals: sig1,
                speech: None,
                speech_failed: false,
                members: vec![],
            });
        });
        rt.frame(1. / 60.);
        let (lx, ly) = rt.find("leave-huddle").expect("leave button");

        // Replace with huddle #2 in the same scope without re-rendering first.
        let (_tx2, rx2) = mpsc::sync_channel(4);
        let (sig2, _out2) = async_queue::channel(4);
        let id2 = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        rt.state.reader.huddle.active = Some(Active {
            id: id2,
            session: s1.clone(),
            thread: "t".into(),
            window: None,
            open: || None,
            events: rx2,
            signals: sig2,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(1. / 60.);
        assert_eq!(
            rt.state.reader.huddle.active.as_ref().map(|a| a.id),
            Some(id2),
            "stale leave-huddle from huddle #1 must not cancel huddle #2"
        );

        // 2. Stale leave-huddle must not fire when Find overlay or another screen is open.
        rt.update(|_, _| {});
        rt.frame(1. / 60.);
        let (lx, ly) = rt.find("leave-huddle").expect("leave button");
        rt.state.find.active = true;
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(1. / 60.);
        assert_eq!(
            rt.state.reader.huddle.active.as_ref().map(|a| a.id),
            Some(id2),
            "stale leave-huddle must not fire while Find is open"
        );

        // 3. Boot/endpoint change (same workspace+user+thread) must invalidate active huddle.
        let s2 = test_session("studio", "ada", "b2", 2);
        rt.update(|s, _| {
            s.find.active = false;
            s.status = Ok(s2.clone());
        });
        // Before poll_huddle runs, controls must not render leave-huddle for the old session.
        rt.frame(1. / 60.);
        assert!(
            rt.find("leave-huddle").is_none(),
            "controls must not render leave-huddle for a mismatched session"
        );
        rt.update(|s, _| {
            assert!(
                s.poll_huddle(),
                "poll_huddle must tear down active huddle when session boot/endpoint changes"
            );
            assert!(s.reader.huddle.active.is_none());
        });

        // 4. Stale start-huddle callback after session boot/endpoint change must be ignored.
        rt.frame(1. / 60.);
        let (sx, sy) = rt.find("start-huddle").expect("start button");
        rt.state.status = Ok(test_session("studio", "ada", "b3", 3));
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1. / 60.);
        assert!(
            rt.state.reader.huddle.active.is_none(),
            "stale start-huddle must be rejected when session boot/endpoint changed"
        );

        // 5. Real (non-stale) leave-huddle click clears the matching active huddle.
        let s3 = test_session("studio", "ada", "b3", 3);
        let (_tx3, rx3) = mpsc::sync_channel(4);
        let (sig3, mut out3) = async_queue::channel(4);
        rt.update(|s, _| {
            s.status = Ok(s3.clone());
            s.reader.huddle.active = Some(Active {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                session: s3.clone(),
                thread: "t".into(),
                window: None,
                open: || None,
                events: rx3,
                signals: sig3,
                speech: None,
                speech_failed: false,
                members: vec![],
            });
        });
        rt.frame(1. / 60.);
        let (lx, ly) = rt
            .find("leave-huddle")
            .expect("leave button for active huddle");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(1. / 60.);
        assert!(rt.state.reader.huddle.active.is_none());
        assert!(matches!(
            out3.try_recv(),
            Err(async_queue::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn main_poll_runs_huddle_before_reader_so_refresh_now_dispatches_immediately() {
        let session = test_session("studio", "ada", "b1", 1);
        let page = Page::parse(
            json(r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[]}"#).unwrap(),
            "t",
        )
        .unwrap();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::sync_channel(4);
        let (sig_tx, _sig_rx) = async_queue::channel(4);
        let mut state = test_state(session.clone(), page);
        state.commands = Some(cmd_tx);
        state.reader.next = Some(Instant::now() + Duration::from_secs(60));
        state.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session: session.clone(),
            thread: "t".into(),
            window: None,
            open: || None,
            events: ev_rx,
            signals: sig_tx,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
        ev_tx.try_send(Event::Left).unwrap();
        let mut rt = Runtime::new(
            state,
            |s, _| view(s, col().w_full().h_full()),
            (720., 720.),
            Env::new(false, 2.),
        );
        let mut changed = false;
        rt.update(|s, tx| {
            changed = crate::poll(s, 0., tx);
        });
        assert!(changed);
        assert!(rt.state.reader.huddle.active.is_none());
        assert!(
            cmd_rx.try_recv().is_ok(),
            "poll() must run poll_huddle before poll_reader so refresh_now dispatches immediately"
        );
    }

    // Minimal pure-Rust RFC 6455 + HTTP local test server (no external network, no mic, no Keychain).
    fn subscribe(
        mut stream: std::net::TcpStream,
        head: &str,
    ) -> tungstenite::WebSocket<std::net::TcpStream> {
        use std::io::Write;
        let key = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim())
            })
            .unwrap();
        let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
        write!(stream,"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").unwrap();
        let mut ws = tungstenite::WebSocket::from_raw_socket(
            stream,
            tungstenite::protocol::Role::Server,
            None,
        );
        ws.send(tungstenite::Message::text(r#"{"type":"connected"}"#))
            .unwrap();
        assert!(
            ws.read()
                .unwrap()
                .into_text()
                .unwrap()
                .contains(r#""type":"subscribe""#)
        );
        ws.send(tungstenite::Message::text(
            r#"{"type":"subscribed","topic":"thread:t"}"#,
        ))
        .unwrap();
        ws
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String, String) {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut header_end = None;
        let mut tmp = [0u8; 1024];
        while header_end.is_none() {
            let n = stream.read(&mut tmp).unwrap();
            assert!(n > 0);
            buf.extend_from_slice(&tmp[..n]);
            header_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
        }
        let end = header_end.unwrap();
        let head = String::from_utf8(buf[..end].to_vec()).unwrap();
        let first_line = head.lines().next().unwrap().to_string();
        let content_len = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = buf[end + 4..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut tmp).unwrap();
            assert!(n > 0);
            body.extend_from_slice(&tmp[..n]);
        }
        (
            first_line,
            head,
            String::from_utf8(body[..content_len].to_vec()).unwrap(),
        )
    }

    fn write_http_json(stream: &mut std::net::TcpStream, body: &str) {
        use std::io::Write;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    }

    #[test]
    fn run_cancellation_during_open_and_ws_drop_and_self_signal_all_leave_cleanly() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        // Scenario 1: Cancel while Channel::open is awaiting read_message (after send_message
        // already created the huddle on the server). Must still send adjust_thread(leave)!
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let log = Arc::new(Mutex::new(Vec::<String>::new()));
            let (refresh_reached_tx, refresh_reached_rx) = mpsc::channel();
            let (release_refresh_tx, release_refresh_rx) = mpsc::channel();
            let (left_tx, left_rx) = mpsc::channel();
            let log_srv = log.clone();
            let srv = std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut stream = stream;
                    let (line, head, body) = read_http_request(&mut stream);
                    if line.starts_with("GET /api/health/auth ") {
                        write_http_json(&mut stream, r#"{"status":"ok","userId":"ada"}"#);
                    } else if line.starts_with("POST /api/auth/ws-token ") {
                        write_http_json(&mut stream, r#"{"token":"tok"}"#);
                    } else if line.starts_with("GET /api/ws?") {
                        let mut stream = subscribe(stream, &head);
                        log_srv.lock().unwrap().push("subscribed".into());
                        let _keep = std::thread::spawn(move || {
                            let _ = stream.read();
                        });
                    } else if line.starts_with("POST /api/actions/send_message ") {
                        log_srv.lock().unwrap().push("send_message".into());
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h1"}}}"#,
                        );
                    } else if line.starts_with("POST /api/reads/read_message ") {
                        log_srv.lock().unwrap().push("read_message".into());
                        let _ = refresh_reached_tx.send(());
                        let _ = release_refresh_rx.recv_timeout(Duration::from_secs(3));
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h1","threadId":"t","type":"huddle","payload":{"startedAt":"now","endedAt":null,"people":[{"id":"ada","joinedAt":"now","leftAt":null}]}}}}"#,
                        );
                    } else if line.starts_with("POST /api/actions/adjust_thread ") {
                        log_srv.lock().unwrap().push(format!("adjust:{body}"));
                        write_http_json(&mut stream, r#"{"ok":true,"data":{}}"#);
                        let _ = left_tx.send(());
                        break;
                    }
                }
            });

            let session = test_session("studio", "ada", "b1", port);
            let (sig_tx, sig_rx) = async_queue::channel(16);
            let worker = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let _ = rt.block_on(run(session, "t".into(), None, sig_rx, None, |_| false));
            });

            refresh_reached_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("Channel::open should reach read_message");
            // Cancel joining while read_message is in flight!
            drop(sig_tx);
            let _ = release_refresh_tx.send(());
            assert!(
                left_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
                "cancelling during Channel::open after send_message must still send leave; log={:?}",
                *log.lock().unwrap()
            );
            let events = log.lock().unwrap().clone();
            assert_eq!(
                &events[..3],
                &["subscribed", "send_message", "read_message"]
            );
            assert!(events[3].contains(r#""huddle":"leave""#));
            worker.join().unwrap();
            srv.join().unwrap();
        }

        // Scenario 2: Self-signal must not kill huddle, and abrupt WS drop must still call HTTP leave!
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (drop_ws_tx, drop_ws_rx) = mpsc::channel();
            let drop_ws_rx = Arc::new(Mutex::new(Some(drop_ws_rx)));
            let (left_tx, left_rx) = mpsc::channel();
            let srv = std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut stream = stream;
                    let (line, head, body) = read_http_request(&mut stream);
                    if line.starts_with("GET /api/health/auth ") {
                        write_http_json(&mut stream, r#"{"status":"ok","userId":"ada"}"#);
                    } else if line.starts_with("POST /api/auth/ws-token ") {
                        write_http_json(&mut stream, r#"{"token":"tok"}"#);
                    } else if line.starts_with("GET /api/ws?") {
                        let stream = subscribe(stream, &head);
                        let rx = drop_ws_rx.lock().unwrap().take().unwrap();
                        std::thread::spawn(move || {
                            let _ = rx.recv_timeout(Duration::from_secs(3));
                            drop(stream);
                        });
                    } else if line.starts_with("POST /api/actions/send_message ") {
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h2"}}}"#,
                        );
                    } else if line.starts_with("POST /api/reads/read_message ") {
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h2","threadId":"t","type":"huddle","payload":{"startedAt":"now","endedAt":null,"people":[{"id":"ada","joinedAt":"now","leftAt":null},{"id":"ben","joinedAt":"now","leftAt":null}]}}}}"#,
                        );
                    } else if line.starts_with("POST /api/actions/adjust_thread ") {
                        assert!(body.contains(r#""huddle":"leave""#));
                        write_http_json(&mut stream, r#"{"ok":true,"data":{}}"#);
                        let _ = left_tx.send(());
                        break;
                    }
                }
            });

            let session = test_session("studio", "ada", "b1", port);
            let (sig_tx, sig_rx) = async_queue::channel(16);
            let (ev_tx, ev_rx) = mpsc::sync_channel(16);
            let worker = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let res = rt.block_on(run(session, "t".into(), None, sig_rx, None, |e| {
                    ev_tx.try_send(e).is_ok()
                }));
                drop(ev_tx);
                res
            });

            assert!(matches!(
                ev_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                Event::Joined(_)
            ));
            // Sending a signal addressed to self must be ignored, NOT kill the huddle!
            sig_tx
                .blocking_send(Outgoing::Signal(
                    "ada".into(),
                    serde_json::json!({"type":"candidate"}),
                ))
                .unwrap();
            assert!(
                matches!(
                    ev_rx.recv_timeout(Duration::from_millis(200)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ),
                "self-signal must not disconnect huddle"
            );

            // Now drop the WS abruptly; worker must still send HTTP leave!
            let _ = drop_ws_tx.send(());
            assert!(
                left_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
                "WS drop after join must still send HTTP leave"
            );
            assert!(worker.join().unwrap().is_err());
            srv.join().unwrap();
        }
    }

    #[derive(Default)]
    struct FakeCallState {
        closed: bool,
        on_event_before_offer: bool,
        waker_registered: bool,
        offers: Vec<String>,
        received: Vec<(String, Json)>,
        removed: Vec<String>,
        transcribed: Vec<bool>,
        queued: Vec<Json>,
    }

    struct FakeCall(std::sync::Arc<Mutex<FakeCallState>>);

    impl AudioCall for FakeCall {
        fn transcribe(&self, enabled: bool) {
            self.0.lock().unwrap().transcribed.push(enabled);
        }
        fn closed(&self) -> bool {
            self.0.lock().unwrap().closed
        }

        fn on_event(&self, _wake: rune::Waker) {
            let mut s = self.0.lock().unwrap();
            s.waker_registered = true;
            if s.offers.is_empty() {
                s.on_event_before_offer = true;
            }
        }

        fn drain(&self) -> Vec<Json> {
            std::mem::take(&mut self.0.lock().unwrap().queued)
        }

        fn receive(&self, from: &str, data: &Json) {
            self.0
                .lock()
                .unwrap()
                .received
                .push((from.to_owned(), data.clone()));
        }

        fn offer(&self, to: &str) {
            self.0.lock().unwrap().offers.push(to.to_owned());
        }

        fn remove(&self, id: &str) {
            self.0.lock().unwrap().removed.push(id.to_owned());
        }
    }

    thread_local! {
        static NEXT_FAKE_CALL: std::cell::RefCell<Option<std::sync::Arc<Mutex<FakeCallState>>>> =
            const { std::cell::RefCell::new(None) };
    }

    fn open_fake_call() -> Option<Box<dyn AudioCall>> {
        NEXT_FAKE_CALL
            .with(|slot| slot.borrow_mut().take())
            .map(|state| Box::new(FakeCall(state)) as Box<dyn AudioCall>)
    }

    #[test]
    fn active_poll_offer_order_signals_roster_mic_failure_and_left_race() {
        let session = test_session("studio", "ben", "b1", 1);
        let page = Page::parse(
            json(r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[]}"#).unwrap(),
            "t",
        )
        .unwrap();
        let fake = std::sync::Arc::new(Mutex::new(FakeCallState::default()));
        NEXT_FAKE_CALL.with(|slot| *slot.borrow_mut() = Some(fake.clone()));

        let (ev_tx, ev_rx) = mpsc::sync_channel(16);
        let (sig_tx, mut sig_rx) = async_queue::channel(16);
        let mut state = test_state(session.clone(), page);
        state.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session: session.clone(),
            thread: "t".into(),
            window: None,
            open: open_fake_call,
            events: ev_rx,
            signals: sig_tx,
            speech: None,
            speech_failed: false,
            members: vec![],
        });

        // 1. Joined([ada, ben, cara]) as ben: hooks on_event first, offers ONLY to ada (before self).
        ev_tx
            .try_send(Event::Joined(vec![
                "ada".into(),
                "ben".into(),
                "cara".into(),
            ]))
            .unwrap();
        ev_tx
            .try_send(Event::Signal(
                "cara".into(),
                serde_json::json!({"type": "offer"}),
            ))
            .unwrap();
        assert!(state.poll_huddle());
        {
            let f = fake.lock().unwrap();
            assert!(f.waker_registered);
            assert!(f.on_event_before_offer);
            assert_eq!(f.offers, vec!["ada"]);
            assert_eq!(
                f.received,
                vec![("cara".to_owned(), serde_json::json!({"type": "offer"}))]
            );
        }

        // 2. Roster removes ada; outgoing signal for removed ada and self ben are dropped,
        // while signal for cara is forwarded.
        fake.lock().unwrap().queued.extend([
            serde_json::json!({"type": "signal", "to": "ada", "data": {"n": 1}}),
            serde_json::json!({"type": "signal", "to": "ben", "data": {"n": 2}}),
            serde_json::json!({"type": "signal", "to": "cara", "data": {"n": 3}}),
        ]);
        ev_tx
            .try_send(Event::Roster(vec!["ben".into(), "cara".into()]))
            .unwrap();
        assert!(state.poll_huddle());
        assert_eq!(fake.lock().unwrap().removed, vec!["ada"]);
        assert_eq!(
            sig_rx.try_recv().unwrap(),
            Outgoing::Signal("cara".into(), serde_json::json!({"n": 3}))
        );
        assert!(sig_rx.try_recv().is_err());

        // 3. Clean Event::Left racing with a trailing WebKit signal must clear cleanly (notice == None).
        fake.lock()
            .unwrap()
            .queued
            .push(serde_json::json!({"type": "signal", "to": "cara", "data": {"n": 4}}));
        ev_tx.try_send(Event::Left).unwrap();
        drop(sig_rx);
        drop(ev_tx);
        assert!(state.poll_huddle());
        assert!(state.reader.huddle.active.is_none());
        assert!(
            state.reader.huddle.notice.is_none(),
            "clean Event::Left racing with outgoing signal must not show OFFLINE notice"
        );

        // 4. Joined without self in roster exits cleanly without opening Call.
        let never_open = std::sync::Arc::new(Mutex::new(FakeCallState::default()));
        NEXT_FAKE_CALL.with(|slot| *slot.borrow_mut() = Some(never_open.clone()));
        let (ev_tx, ev_rx) = mpsc::sync_channel(4);
        let (sig_tx, _sig_rx) = async_queue::channel(4);
        state.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session: session.clone(),
            thread: "t".into(),
            window: None,
            open: open_fake_call,
            events: ev_rx,
            signals: sig_tx,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
        ev_tx.try_send(Event::Joined(vec!["ada".into()])).unwrap();
        assert!(state.poll_huddle());
        assert!(state.reader.huddle.active.is_none());
        assert!(state.reader.huddle.notice.is_none());
        assert!(
            NEXT_FAKE_CALL
                .with(|slot| slot.borrow_mut().take())
                .is_some(),
            "Call must not be opened when self is absent from Joined roster"
        );

        // 5. microphone_failed sets MIC notice; switching thread clears notice so it cannot leak.
        let fake2 = std::sync::Arc::new(Mutex::new(FakeCallState::default()));
        NEXT_FAKE_CALL.with(|slot| *slot.borrow_mut() = Some(fake2.clone()));
        let (ev_tx, ev_rx) = mpsc::sync_channel(4);
        let (sig_tx, _sig_rx) = async_queue::channel(4);
        state.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session: session.clone(),
            thread: "t".into(),
            window: None,
            open: open_fake_call,
            events: ev_rx,
            signals: sig_tx,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
        ev_tx.try_send(Event::Joined(vec!["ben".into()])).unwrap();
        assert!(state.poll_huddle());
        fake2
            .lock()
            .unwrap()
            .queued
            .push(serde_json::json!({"type": "microphone_failed"}));
        assert!(state.poll_huddle());
        assert!(state.reader.huddle.active.is_none());
        assert_eq!(state.reader.huddle.notice.as_ref().map(|n| n.2), Some(MIC));

        state.reader.thread = Some("other-thread".into());
        assert!(state.poll_huddle());
        assert!(
            state.reader.huddle.notice.is_none(),
            "switching rooms must clear stale huddle notice"
        );
    }

    #[test]
    fn leave_then_rejoin_serializes_same_room_worker_cleanup() {
        let key = WorkerKey {
            base: "http://127.0.0.1:65501".into(),
            workspace: "studio".into(),
            user: "ada".into(),
            thread: "t-serial".into(),
        };
        let (done1, prev1) = register_worker(key.clone());
        assert!(prev1.is_none());
        let (_done2, prev2) = register_worker(key);
        let prev2 = prev2.expect("second worker for same room must wait on first worker");

        let (sig_tx, sig_rx) = async_queue::channel(4);
        let (started_tx, started_rx) = mpsc::channel();
        let session = test_session("studio", "ada", "b1", 1);
        let worker2 = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let res = rt.block_on(run(
                session,
                "t-serial".into(),
                None,
                sig_rx,
                Some(prev2),
                |_| true,
            ));
            let _ = started_tx.send(res.is_ok());
        });

        // While worker 1 has not finished cleanup, worker 2 stays waiting.
        assert!(matches!(
            started_rx.recv_timeout(Duration::from_millis(120)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        // A third join must still wait for the first leave even if the middle join was cancelled.
        drop(sig_tx);
        assert!(matches!(
            started_rx.recv_timeout(Duration::from_millis(120)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        drop(done1);
        assert!(started_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        worker2.join().unwrap();
    }

    #[test]
    fn speech_failure_notifies_ui_stops_capture_and_leaves_call_usable() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        // 1. Event::SpeechFailed when speech is already None must still return changed=true
        //    and call transcribe(false), keeping the huddle active and usable.
        let session = test_session("studio", "ada", "b1", 1);
        let page = Page::parse(
            json(r#"{"thread":{"id":"t","computedTitle":"Call"},"rows":[]}"#).unwrap(),
            "t",
        )
        .unwrap();
        let fake = std::sync::Arc::new(Mutex::new(FakeCallState::default()));
        NEXT_FAKE_CALL.with(|slot| *slot.borrow_mut() = Some(fake.clone()));
        let (ev_tx, ev_rx) = mpsc::sync_channel(16);
        let (sig_tx, mut sig_rx) = async_queue::channel(16);
        let mut state = test_state(session.clone(), page);
        state.reader.huddle.active = Some(Active {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            session: session.clone(),
            thread: "t".into(),
            window: None,
            open: open_fake_call,
            events: ev_rx,
            signals: sig_tx,
            speech: None,
            speech_failed: false,
            members: vec![],
        });
        ev_tx
            .try_send(Event::Joined(vec!["ada".into(), "ben".into()]))
            .unwrap();
        assert!(state.poll_huddle());
        ev_tx.try_send(Event::SpeechFailed).unwrap();
        assert!(
            state.poll_huddle(),
            "Event::SpeechFailed must report changed=true so UI shows notice even when speech is None"
        );
        assert!(
            state.reader.huddle.active.is_some(),
            "call must remain active"
        );
        assert!(state.reader.huddle.active.as_ref().unwrap().speech_failed);
        assert_eq!(
            fake.lock().unwrap().transcribed,
            vec![false],
            "transcribe(false) must be called when speech fails"
        );
        // Call must still relay WebRTC signals after speech fails.
        fake.lock().unwrap().queued.push(
            serde_json::json!({"type": "signal", "to": "ben", "data": {"type": "candidate"}}),
        );
        assert!(
            !state.poll_huddle(),
            "already-failed speech must not keep returning changed=true"
        );
        assert_eq!(
            sig_rx.try_recv().unwrap(),
            Outgoing::Signal("ben".into(), serde_json::json!({"type": "candidate"}))
        );

        // 2. Active speech feeds PCM, forwards final utterances as Outgoing::Say, and on helper error
        //    stops transcription while keeping the call usable.
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"dd bs=6400 count=1 >/dev/null 2>&1 || exit 1
echo '{"kind":"partial","text":"not yet"}'
echo '{"kind":"final","text":"   "}'
echo '{"kind":"final","text":"Spoken in huddle."}'
echo '{"kind":"error","message":"Dictation off"}'"#,
        ]);
        let speech = speech::Speech::start(&mut cmd, std::sync::Arc::new(|| {})).unwrap();
        let active = state.reader.huddle.active.as_mut().unwrap();
        active.speech_failed = false;
        active.speech = Some(speech);
        fake.lock().unwrap().transcribed.clear();
        fake.lock().unwrap().queued.push(serde_json::json!({
            "type": "samples",
            "pcm": STANDARD.encode([0u8; 6400])
        }));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got_say = None;
        while !state.reader.huddle.active.as_ref().unwrap().speech_failed {
            let _ = state.poll_huddle();
            while let Ok(out) = sig_rx.try_recv() {
                if let Outgoing::Say(text) = out {
                    got_say = Some(text);
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for speech utterance + failure"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(got_say.as_deref(), Some("Spoken in huddle."));
        assert!(
            state
                .reader
                .huddle
                .active
                .as_ref()
                .unwrap()
                .speech
                .is_none()
        );
        assert_eq!(fake.lock().unwrap().transcribed, vec![false]);
    }

    #[test]
    fn run_speech_errors_leave_call_usable_and_leave_drops_queued_utterance() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        // Scenario 1: First Say fails with 422; worker publishes SpeechFailed once, drops any
        // subsequent buffered Say without posting it, and keeps the huddle & signaling alive.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let says = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
            let ws_signals = Arc::new(Mutex::new(Vec::<String>::new()));
            let (left_tx, left_rx) = mpsc::channel();
            let says_srv = says.clone();
            let ws_sig_srv = ws_signals.clone();
            let srv = std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut stream = stream;
                    let (line, head, body) = read_http_request(&mut stream);
                    if line.starts_with("GET /api/health/auth ") {
                        write_http_json(&mut stream, r#"{"status":"ok","userId":"ada"}"#);
                    } else if line.starts_with("POST /api/auth/ws-token ") {
                        write_http_json(&mut stream, r#"{"token":"tok"}"#);
                    } else if line.starts_with("GET /api/ws?") {
                        let mut ws = subscribe(stream, &head);
                        let ws_sig_srv = ws_sig_srv.clone();
                        std::thread::spawn(move || {
                            while let Ok(msg) = ws.read() {
                                if let Ok(txt) = msg.into_text() {
                                    ws_sig_srv.lock().unwrap().push(txt.to_string());
                                }
                            }
                        });
                    } else if line.starts_with("POST /api/actions/send_message ") {
                        if body.contains(r#""huddle""#) {
                            write_http_json(
                                &mut stream,
                                r#"{"ok":true,"data":{"message":{"id":"h-say"}}}"#,
                            );
                        } else {
                            let hdr = head.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("x-hyperidle-huddle")
                                    .then(|| v.trim().to_owned())
                            });
                            says_srv.lock().unwrap().push((body.clone(), hdr));
                            use std::io::Write;
                            let err = r#"{"ok":false,"problems":[{"code":"huddle_ended"}]}"#;
                            let resp = format!(
                                "HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err}",
                                err.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    } else if line.starts_with("POST /api/reads/read_message ") {
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h-say","threadId":"t","type":"huddle","payload":{"startedAt":"now","endedAt":null,"people":[{"id":"ada","joinedAt":"now","leftAt":null},{"id":"ben","joinedAt":"now","leftAt":null}]}}}}"#,
                        );
                    } else if line.starts_with("POST /api/actions/adjust_thread ") {
                        write_http_json(&mut stream, r#"{"ok":true,"data":{}}"#);
                        let _ = left_tx.send(());
                        break;
                    }
                }
            });

            let session = test_session("studio", "ada", "b1", port);
            let (sig_tx, sig_rx) = async_queue::channel(16);
            let (ev_tx, ev_rx) = mpsc::sync_channel(16);
            let worker = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let res = rt.block_on(run(session, "t".into(), None, sig_rx, None, |e| {
                    ev_tx.try_send(e).is_ok()
                }));
                drop(ev_tx);
                res
            });

            assert!(matches!(
                ev_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                Event::Joined(_)
            ));
            // Enqueue two utterances plus a WebRTC signal.
            sig_tx
                .blocking_send(Outgoing::Say("First fails".into()))
                .unwrap();
            sig_tx
                .blocking_send(Outgoing::Say("Second skipped".into()))
                .unwrap();
            sig_tx
                .blocking_send(Outgoing::Signal(
                    "ben".into(),
                    serde_json::json!({"type": "offer"}),
                ))
                .unwrap();

            assert!(matches!(
                ev_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
                Event::SpeechFailed
            ));
            // Wait for WebRTC signal to be relayed on WS, proving call is still usable!
            let deadline = Instant::now() + Duration::from_secs(3);
            while !ws_signals
                .lock()
                .unwrap()
                .iter()
                .any(|s| s.contains(r#""to":"ben""#))
            {
                assert!(
                    Instant::now() < deadline,
                    "WebRTC signal must still flow after say error"
                );
                std::thread::sleep(Duration::from_millis(15));
            }
            // Only the first utterance should have been posted; the second must be skipped after failure.
            let posted = says.lock().unwrap().clone();
            assert_eq!(
                posted.len(),
                1,
                "subsequent queued Say must not post after failure: {posted:?}"
            );
            assert_eq!(posted[0].1.as_deref(), Some("h-say"));

            drop(sig_tx);
            assert!(left_rx.recv_timeout(Duration::from_secs(3)).is_ok());
            assert!(worker.join().unwrap().is_ok());
            srv.join().unwrap();
        }

        // Scenario 2: Queued Outgoing::Say right before Leave (closing signals) must not post before leave.
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let posted_say = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let posted_say_srv = posted_say.clone();
            let (left_tx, left_rx) = mpsc::channel();
            let srv = std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut stream = stream;
                    let (line, head, body) = read_http_request(&mut stream);
                    if line.starts_with("GET /api/health/auth ") {
                        write_http_json(&mut stream, r#"{"status":"ok","userId":"ada"}"#);
                    } else if line.starts_with("POST /api/auth/ws-token ") {
                        write_http_json(&mut stream, r#"{"token":"tok"}"#);
                    } else if line.starts_with("GET /api/ws?") {
                        let mut ws = subscribe(stream, &head);
                        std::thread::spawn(move || {
                            let _ = ws.read();
                        });
                    } else if line.starts_with("POST /api/actions/send_message ") {
                        if body.contains(r#""huddle""#) {
                            write_http_json(
                                &mut stream,
                                r#"{"ok":true,"data":{"message":{"id":"h-leave"}}}"#,
                            );
                        } else {
                            posted_say_srv.store(true, Ordering::SeqCst);
                            write_http_json(
                                &mut stream,
                                r#"{"ok":true,"data":{"message":{"id":"m"}}}"#,
                            );
                        }
                    } else if line.starts_with("POST /api/reads/read_message ") {
                        write_http_json(
                            &mut stream,
                            r#"{"ok":true,"data":{"message":{"id":"h-leave","threadId":"t","type":"huddle","payload":{"startedAt":"now","endedAt":null,"people":[{"id":"ada","joinedAt":"now","leftAt":null}]}}}}"#,
                        );
                    } else if line.starts_with("POST /api/actions/adjust_thread ") {
                        write_http_json(&mut stream, r#"{"ok":true,"data":{}}"#);
                        let _ = left_tx.send(());
                        break;
                    }
                }
            });

            let session = test_session("studio", "ada", "b1", port);
            let (sig_tx, sig_rx) = async_queue::channel(16);
            let (ev_tx, ev_rx) = mpsc::sync_channel(16);
            let (resume, paused) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let res = rt.block_on(run(session, "t".into(), None, sig_rx, None, |e| {
                    let joined = matches!(e, Event::Joined(_));
                    ev_tx.try_send(e).is_ok()
                        && (!joined || paused.recv_timeout(Duration::from_secs(3)).is_ok())
                }));
                drop(ev_tx);
                res
            });

            assert!(matches!(
                ev_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                Event::Joined(_)
            ));
            // Hold the worker at Joined until Leave closes the queue. Otherwise the
            // worker can legitimately post the utterance before we drop the sender.
            sig_tx
                .blocking_send(Outgoing::Say("Should not send after leave".into()))
                .unwrap();
            drop(sig_tx);
            resume.send(()).unwrap();
            assert!(left_rx.recv_timeout(Duration::from_secs(3)).is_ok());
            assert!(worker.join().unwrap().is_ok());
            assert!(
                !posted_say.load(Ordering::SeqCst),
                "queued Outgoing::Say must not be posted after signals closed (Leave)"
            );
            srv.join().unwrap();
        }
    }
}
