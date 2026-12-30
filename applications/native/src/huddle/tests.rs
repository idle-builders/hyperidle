//! The call as the person meets it: the real screens and poll, a workspace that answers by action,
//! and a call page that records what it is told.

use super::*;
use crate::{navigation::refresh_tests::Live, route::Route};
use std::{
    cell::RefCell,
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Told {
    /// Every call of every page, as `<page> <what>`.
    log: Vec<String>,
    events: std::collections::HashMap<usize, Vec<Json>>,
    opened: usize,
    /// The roster each page was last told.
    rosters: std::collections::HashMap<usize, Vec<(String, bool)>>,
}

thread_local! {
    static TOLD: RefCell<Told> = RefCell::default();
}

struct Fake(usize);

impl Fake {
    fn note(&self, what: String) {
        TOLD.with_borrow_mut(|told| told.log.push(format!("{} {what}", self.0)));
    }
}

impl Sound for Fake {
    fn on_event(&self, _: rune::Waker) {}
    fn drain(&self) -> Vec<Json> {
        TOLD.with_borrow_mut(|told| told.events.remove(&self.0).unwrap_or_default())
    }
    fn receive(&self, from: &str, data: &Json) {
        self.note(format!("receive {from} {data}"));
    }
    fn offer(&self, to: &str) {
        self.note(format!("offer {to}"));
    }
    fn remove(&self, id: &str) {
        self.note(format!("remove {id}"));
    }
    fn roster(&self, others: &[(&str, bool)]) {
        let others = others.iter().map(|(id, o)| ((*id).into(), *o)).collect();
        TOLD.with_borrow_mut(|told| told.rosters.insert(self.0, others));
    }
    fn mute(&self, muted: bool) {
        self.note(format!("mute {muted}"));
    }
    fn transcribe(&self, enabled: bool) {
        self.note(format!("transcribe {enabled}"));
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.note("closed".into());
    }
}

fn fake() -> Option<Box<dyn Sound>> {
    TOLD.with_borrow_mut(|told| told.opened += 1);
    let page = TOLD.with_borrow(|told| told.opened);
    Some(Box::new(Fake(page)))
}

fn told() -> Vec<String> {
    TOLD.with_borrow(|told| told.log.clone())
}

fn page_says(event: Json) {
    TOLD.with_borrow_mut(|told| told.events.entry(told.opened).or_default().push(event));
}

fn page_says_to(page: usize, event: Json) {
    TOLD.with_borrow_mut(|told| told.events.entry(page).or_default().push(event));
}

const USERS: &str = r#"[{"id":"u","name":"Finn Ash","kind":"human"},{"id":"maya","name":"Maya Chen","kind":"human"}]"#;
const AT: &str = "2026-10-20T10:00:00.000Z";

fn person(id: &str, left: bool) -> String {
    let left = if left {
        format!(r#""{AT}""#)
    } else {
        "null".into()
    };
    format!(r#"{{"id":"{id}","joinedAt":"{AT}","leftAt":{left}}}"#)
}

fn huddle(id: &str, ended: bool, people: &[(&str, bool)]) -> String {
    let ended = if ended {
        r#""2026-10-20T10:12:00.000Z""#
    } else {
        "null"
    };
    let people: Vec<String> = people.iter().map(|(id, left)| person(id, *left)).collect();
    format!(
        r#"{{"id":"{id}","threadId":"t","senderId":"maya","type":"huddle","createdAt":"{AT}","payload":{{"startedAt":"{AT}","endedAt":{ended},"people":[{}]}}}}"#,
        people.join(",")
    )
}

fn said(id: &str, huddle: &str) -> String {
    format!(
        r#"{{"id":"{id}","threadId":"t","senderId":"maya","type":"plain","createdAt":"{AT}","payload":{{"text":"Said aloud","huddle":"{huddle}"}}}}"#
    )
}

/// What `open_thread` answers: `rows` oldest first here, newest first from the server.
fn thread(id: &str, rows: &[String]) -> String {
    let rows: Vec<&str> = rows.iter().rev().map(String::as_str).collect();
    format!(
        r#"{{"thread":{{"id":"{id}","computedTitle":"Rollout","pinned":false,"resolvedAt":null}},"headMessageId":null,"members":[{{"id":"u","isAgent":false}},{{"id":"maya","isAgent":false}}],"messages":[{}]}}"#,
        rows.join(",")
    )
}

/// `t` open with `rows` in it, and calls that open the fake page.
fn open(rows: &[String]) -> Live {
    TOLD.take();
    let mut app = Live::new();
    app.answer("search_users", USERS);
    app.answer("open_thread", &thread("t", rows));
    app.answer("adjust_thread", r#"{"messages":[]}"#);
    app.answer("send_message", r#"{"message":{"id":"h1"}}"#);
    app.rt.update(|s, tx| {
        s.wake = Some(std::sync::Arc::new(|| {}));
        s.reader.wake = Some(std::sync::Arc::new(|| {}));
        s.huddle.open = Some(fake);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    until(&mut app, "the header and the names", |app| {
        let people = app.rt.state.sidebar.as_ref().map(|s| s.data.users());
        app.rt.find("pin-thread").is_some()
            && people.is_some_and(|p| p.into_iter().next().is_some())
    });
    app
}

fn go(app: &mut Live, thread: &str) {
    app.rt.update(|s, tx| {
        s.go(Route::conversation(thread), tx);
    });
}

fn until(app: &mut Live, what: &str, done: impl Fn(&Live) -> bool) {
    let asked = Instant::now();
    loop {
        app.work();
        app.poll();
        if done(app) {
            break;
        }
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "never: {what}: {:?} {:?}",
            app.shown(),
            told()
        );
        std::thread::sleep(Duration::from_millis(3));
    }
    for _ in 0..3 {
        app.poll();
    }
}

fn press(app: &mut Live, key: &str) {
    app.rt.frame(1.);
    let (x, y) = app
        .rt
        .find(key)
        .unwrap_or_else(|| panic!("no {key}: {:?}", app.shown()));
    app.rt.pointer_down(x, y);
    app.rt.pointer_up(x, y);
    app.rt.frame(1.);
}

fn has(app: &Live, key: &str) -> bool {
    app.rt.find(key).is_some()
}

fn sent(app: &Live, action: &str) -> Vec<String> {
    app.sent()
        .into_iter()
        .filter_map(|s| s.strip_prefix(&format!("{action} ")).map(str::to_owned))
        .collect()
}

/// Presses Huddle and lets the server answer: the call is in, the microphone not yet open.
fn start(app: &mut Live) {
    app.answer(
        "open_thread",
        &thread("t", &[huddle("h1", false, &[("u", false)])]),
    );
    press(app, "start-huddle");
    until(app, "the strip", |app| has(app, "huddle-strip"));
}

/// As [`start`], joining the one maya started.
fn join(app: &mut Live) {
    let joined = huddle("h1", false, &[("maya", false), ("u", false)]);
    app.answer("adjust_thread", &format!(r#"{{"messages":[{joined}]}}"#));
    app.answer("open_thread", &thread("t", &[joined.clone()]));
    press(app, "join-huddle");
    until(app, "the strip", |app| has(app, "huddle-strip"));
}

fn script(dir: &hyperidle_domain::temp::TempDir, body: &str) -> PathBuf {
    let path = dir.path().join("speech-helper");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

const WAITING: &str = "Waiting for the microphone. If macOS asks, allow it.";

#[test]
fn starting_joins_on_the_server_shows_the_strip_and_then_waits_for_the_microphone() {
    let mut app = open(&[]);
    start(&mut app);
    assert_eq!(
        sent(&app, "send_message"),
        [r#"{"huddle":{},"threadId":"t"}"#]
    );
    assert!(app.shows(WAITING));
    assert!(has(&app, "mute-huddle") && has(&app, "leave-huddle"));
    assert!(!has(&app, "start-huddle"), "one is live");
    assert!(app.rt.state.huddle.active());
    assert!(!told().iter().any(|t| t.contains("offer")), "alone in it");
    page_says(json!({"type":"ready"}));
    app.poll();
    assert!(app.shows("In huddle") && !app.shows(WAITING));
}

#[test]
fn another_persons_huddle_is_named_and_joining_offers_once_the_microphone_opens() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    assert!(app.shows("Maya started a huddle"));
    assert!(!has(&app, "start-huddle"));
    join(&mut app);
    assert_eq!(
        sent(&app, "adjust_thread"),
        [r#"{"id":"t","message":{"huddle":"join","id":"h1"}}"#]
    );
    // Do not offer before the microphone opens so an incoming offer queued while asking wins.
    assert!(told().is_empty(), "offered before ready: {:?}", told());
    assert!(!has(&app, "huddle-banner"));
    page_says(json!({"type":"ready"}));
    app.poll();
    assert_eq!(told(), ["1 offer maya"]);
}

#[test]
fn a_refused_start_or_join_says_why_above_the_box() {
    for (words, shown) in [("No.", "No."), ("", "Could not start huddle.")] {
        let mut app = open(&[]);
        if words.is_empty() {
            app.answer("send_message", r#"={"ok":false,"problems":[]}"#);
        } else {
            app.refuse("send_message", words);
        }
        press(&mut app, "start-huddle");
        until(&mut app, "why", |app| app.shows(shown));
        assert!(!app.rt.state.huddle.active() && !has(&app, "huddle-strip"));
    }
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    app.answer("adjust_thread", r#"={"ok":false,"problems":[]}"#);
    press(&mut app, "join-huddle");
    until(&mut app, "why", |app| app.shows("Could not join huddle."));
}

#[test]
fn the_call_goes_on_while_the_person_is_elsewhere() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    app.answer("open_thread", &thread("other", &[]));
    go(&mut app, "other");
    until(&mut app, "the other conversation", |app| {
        has(app, "start-huddle")
    });
    assert!(app.rt.state.huddle.active());
    assert!(!has(&app, "huddle-strip") && !has(&app, "huddle-banner"));
    assert!(app.rt.state.topics().contains("thread:t"));
    app.rt.update(|s, tx| s.follow("/work", tx));
    app.work();
    app.poll();
    assert!(app.rt.state.huddle.active() && app.rt.state.topics().contains("thread:t"));
    app.rt
        .state
        .huddle_signal("h1", "maya", r#"{"type":"answer"}"#);
    assert!(told().iter().any(|t| t.starts_with("1 receive maya")));
    assert!(!told().contains(&"1 closed".into()));
    app.answer(
        "open_thread",
        &thread(
            "t",
            &[huddle("h1", false, &[("maya", false), ("u", false)])],
        ),
    );
    go(&mut app, "t");
    until(&mut app, "the strip again", |app| has(app, "huddle-strip"));
}

#[test]
fn signals_reach_the_page_only_for_this_huddle_and_from_others_and_its_own_go_out() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    app.rt.state.huddle_signal("other", "maya", "{}");
    app.rt.state.huddle_signal("h1", "u", "{}");
    app.rt.state.huddle_signal("h1", "maya", "not json");
    assert!(told().is_empty());
    app.rt
        .state
        .huddle_signal("h1", "maya", r#"{"type":"offer"}"#);
    page_says(json!({"type":"ready"}));
    app.poll();
    // Incoming offer arrived while asking and is passed to the page BEFORE the post-ready offer.
    assert_eq!(
        told(),
        [r#"1 receive maya {"type":"offer"}"#, "1 offer maya"]
    );
}

#[test]
fn mute_is_accented_stays_within_the_call_and_is_off_again_in_the_next() {
    let mut app = open(&[]);
    start(&mut app);
    press(&mut app, "mute-huddle");
    assert!(app.shows("Unmute"));
    page_says(json!({"type":"ready"}));
    app.poll();
    assert!(app.shows("Unmute") && app.shows("In huddle"));
    app.answer(
        "open_thread",
        &thread("t", &[huddle("h1", true, &[("u", true)])]),
    );
    press(&mut app, "leave-huddle");
    assert!(!app.rt.state.huddle.active());
    until(&mut app, "Huddle again", |app| has(app, "start-huddle"));
    assert_eq!(
        sent(&app, "adjust_thread").last().unwrap(),
        r#"{"id":"t","message":{"huddle":"leave","id":"h1"}}"#
    );
    start(&mut app);
    assert!(app.shows("Mute") && !app.shows("Unmute"));
    assert_eq!(
        told()
            .iter()
            .filter(|t| !t.contains("transcribe"))
            .collect::<Vec<_>>(),
        ["1 mute true", "1 closed"]
    );
}

#[test]
fn a_microphone_that_does_not_open_leaves_the_huddle_and_says_why() {
    for (name, message, words) in [
        (
            "NotAllowedError",
            "Permission denied",
            "The microphone is off for HyperIdle. Turn it on in System Settings → Privacy & Security → Microphone, then join again.",
        ),
        (
            "NotFoundError",
            "no device",
            "The microphone could not start: no device",
        ),
    ] {
        let mut app = open(&[]);
        start(&mut app);
        app.answer(
            "open_thread",
            &thread("t", &[huddle("h1", true, &[("u", true)])]),
        );
        page_says(json!({"type":"microphone_failed","name":name,"message":message}));
        until(&mut app, "why", |app| {
            app.shows(words) && has(app, "start-huddle")
        });
        assert!(!app.rt.state.huddle.active());
        assert_eq!(
            sent(&app, "adjust_thread"),
            [r#"{"id":"t","message":{"huddle":"leave","id":"h1"}}"#]
        );
        assert!(told().contains(&"1 closed".into()));
    }
}

const DROPPED_WORDS: &str = "The connection dropped, so you left the huddle. Join again.";

fn roster_answer(app: &Live, people: &[(&str, bool)]) {
    let message = huddle("h1", false, people);
    app.answer("read_message", &format!(r#"{{"message":{message}}}"#));
}

fn confirmed(app: &Live) -> bool {
    let call = app.rt.state.huddle.call.as_ref();
    call.is_some_and(|c| c.lost.is_none())
}

fn reads(app: &Live) -> usize {
    sent(app, "read_message").len()
}

#[test]
fn a_dropped_connection_keeps_the_call_and_reads_who_is_in_until_it_can() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    page_says(json!({"type":"ready"}));
    app.poll();
    press(&mut app, "mute-huddle");
    app.fail("read_message");
    app.rt.update(|s, _| s.huddle_dropped());
    app.poll();
    assert_eq!(reads(&app), 0, "not before the connection is back");
    app.rt.update(|s, _| s.huddle_again());
    until(&mut app, "failed reads repeated", |app| reads(app) >= 3);
    assert!(!confirmed(&app) && app.rt.state.huddle.active());
    roster_answer(&app, &[("maya", false), ("u", false)]);
    until(&mut app, "still in", confirmed);
    assert_eq!(
        TOLD.with_borrow(|told| told.rosters[&1].clone()),
        [("maya".to_owned(), false)]
    );
    assert!(app.shows("Unmute") && !app.shows(DROPPED_WORDS));
    assert!(
        !told()
            .iter()
            .any(|t| t.contains("closed") || t.contains("mute false"))
    );
}

#[test]
fn a_call_that_cannot_be_confirmed_in_time_or_is_over_ends_with_the_sentence() {
    for taken_out in [false, true] {
        let mut app = open(&[]);
        start(&mut app);
        app.rt.update(|s, _| s.huddle_dropped());
        if taken_out {
            roster_answer(&app, &[("u", true)]);
            app.rt.update(|s, _| s.huddle_again());
        } else {
            // A second drop does not start the time over.
            let lost = app.rt.state.huddle.call.as_mut().unwrap().lost.as_mut();
            lost.unwrap().until = SystemTime::now();
            app.rt.update(|s, _| s.huddle_dropped());
        }
        until(&mut app, "over", |app| !app.rt.state.huddle.active());
        app.rt.frame(1.);
        assert!(app.shows(DROPPED_WORDS) && told().contains(&"1 closed".into()));
        assert!(
            sent(&app, "adjust_thread").is_empty(),
            "the server takes you out"
        );
    }
}

#[test]
fn of_two_people_the_one_whose_id_sorts_first_is_told_to_offer() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    app.rt.state.status.as_mut().unwrap().user = "a".into();
    let joined = huddle("h1", false, &[("maya", false), ("a", false)]);
    app.answer("adjust_thread", &format!(r#"{{"messages":[{joined}]}}"#));
    press(&mut app, "join-huddle");
    until(&mut app, "the call", |app| app.rt.state.huddle.active());
    assert_eq!(
        TOLD.with_borrow(|told| told.rosters[&1].clone()),
        [("maya".to_owned(), true)]
    );
}

#[test]
fn starting_another_ends_the_first_only_once_the_server_has_let_you_in() {
    let mut app = open(&[]);
    start(&mut app);
    app.answer("open_thread", &thread("other", &[]));
    go(&mut app, "other");
    until(&mut app, "the other conversation", |app| {
        has(app, "start-huddle")
    });
    app.refuse("send_message", "No.");
    press(&mut app, "start-huddle");
    until(&mut app, "why", |app| app.shows("No."));
    assert!(app.rt.state.huddle.active() && !told().contains(&"1 closed".into()));
    app.answer("send_message", r#"{"message":{"id":"h2"}}"#);
    press(&mut app, "start-huddle");
    until(&mut app, "the second call", |_| {
        told().contains(&"1 closed".into())
    });
    assert!(app.rt.state.huddle.active());
    assert!(sent(&app, "adjust_thread").is_empty(), "as huddle-call.ts");
    // What the first page still had to say (including late mic failure) is never heard.
    page_says_to(
        1,
        json!({"type":"microphone_failed","name":"NotAllowedError","message":"denied"}),
    );
    app.poll();
    assert!(app.rt.state.huddle.active());
    assert!(sent(&app, "adjust_thread").is_empty());
}

#[test]
fn another_person_or_a_closed_window_ends_the_call() {
    let mut app = open(&[]);
    start(&mut app);
    app.rt.state.huddle_dropped();
    app.rt.state.status.as_mut().unwrap().user = "someone else".into();
    app.rt.state.huddle_again();
    app.rt.update(|s, tx| assert!(s.poll_huddle(tx)));
    assert!(!app.rt.state.huddle.active() && told().contains(&"1 closed".into()));
    let mut app = open(&[]);
    start(&mut app);
    app.rt.state.end_huddle();
    assert!(told().contains(&"1 closed".into()));
}

#[test]
fn a_new_join_between_roster_reads_replaces_the_old_link() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    let message = huddle("h1", false, &[("maya", false), ("u", false)]).replace(
        &format!(r#""maya","joinedAt":"{AT}""#),
        r#""maya","joinedAt":"later""#,
    );
    app.answer("read_message", &format!(r#"{{"message":{message}}}"#));
    app.rt.state.read_roster();
    app.work();
    app.poll();
    assert!(told().contains(&"1 remove maya".into()));
    assert!(app.rt.state.huddle.active());
}

#[test]
fn a_join_that_lands_while_offline_is_also_on_the_clock() {
    let mut app = open(&[]);
    app.rt.state.huddle_dropped();
    start(&mut app);
    assert!(!confirmed(&app));
    roster_answer(&app, &[("u", false)]);
    app.rt.state.huddle_again();
    until(&mut app, "confirmed", confirmed);
}

#[test]
fn a_restart_without_a_drop_still_needs_a_fresh_roster() {
    let mut app = open(&[]);
    start(&mut app);
    roster_answer(&app, &[("u", false)]);
    app.rt.state.read_roster();
    app.work();
    app.rt.state.status.as_mut().unwrap().link.boot.push('2');
    app.poll();
    assert!(!confirmed(&app));
    app.rt.state.huddle_again();
    app.work();
    app.rt
        .state
        .huddle
        .call
        .as_mut()
        .unwrap()
        .lost
        .as_mut()
        .unwrap()
        .until = SystemTime::now();
    app.poll();
    assert!(!app.rt.state.huddle.active());
}

#[test]
fn who_left_is_disconnected_and_being_taken_out_ends_the_call() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    app.answer(
        "read_message",
        &format!(
            r#"{{"message":{}}}"#,
            huddle("h1", false, &[("maya", true), ("u", false)])
        ),
    );
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "maya removed", |_| {
        told().contains(&"1 remove maya".into())
    });
    assert!(app.rt.state.huddle.active());
    app.answer(
        "read_message",
        &format!(r#"{{"message":{}}}"#, huddle("h1", true, &[("u", true)])),
    );
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "out", |app| !app.rt.state.huddle.active());
}

#[test]
fn what_is_said_is_sent_to_the_huddles_conversation_from_anywhere_until_the_helper_fails() {
    let words = "Writing down the huddle needs Dictation on.";
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let speak = dir.path().join("speak");
    let fail = dir.path().join("fail");
    let body = format!(
        "while [ ! -e {0} ]; do sleep 0.02; done\necho '{{\"kind\":\"partial\",\"text\":\"half\"}}'\necho '{{\"kind\":\"final\",\"text\":\" \"}}'\necho '{{\"kind\":\"final\",\"text\":\"Hello there.\"}}'\nwhile [ ! -e {1} ]; do sleep 0.02; done\necho '{{\"kind\":\"error\",\"message\":\"{words}\"}}'",
        speak.display(),
        fail.display()
    );
    let mut app = open(&[]);
    app.rt.state.huddle.helper = Some(script(&dir, &body));
    start(&mut app);
    assert!(
        !told().contains(&"1 transcribe true".into()),
        "not before the microphone"
    );
    page_says(json!({"type":"ready"}));
    app.poll();
    assert!(told().contains(&"1 transcribe true".into()));
    app.rt.update(|s, tx| s.follow("/work", tx));
    std::fs::write(&speak, "").unwrap();
    until(&mut app, "the sentence", |app| {
        sent(app, "send_message").len() == 2
    });
    assert_eq!(
        sent(&app, "send_message")[1],
        r#"{"text":"Hello there.","threadId":"t"}"#
    );
    // Nobody waits for that answer: it must not be taken for a change lost with its screen.
    assert!(!crate::transport::take_unsaved());
    app.answer(
        "open_thread",
        &thread("t", &[huddle("h1", false, &[("u", false)])]),
    );
    go(&mut app, "t");
    until(&mut app, "back", |app| has(app, "huddle-strip"));
    std::fs::write(&fail, "").unwrap();
    until(&mut app, "why", |app| app.shows(words));
    assert!(app.rt.state.huddle.active(), "the call goes on");
    assert!(told().contains(&"1 transcribe false".into()));
}

#[test]
fn a_speech_helper_that_cannot_run_or_stops_says_so_and_the_call_goes_on() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    for (helper, words) in [
        (
            dir.path().join("missing"),
            "The speech helper could not start: No such file or directory (os error 2)",
        ),
        (
            script(&dir, "exit 0"),
            "The speech helper stopped unexpectedly.",
        ),
    ] {
        let mut app = open(&[]);
        app.rt.state.huddle.helper = Some(helper);
        start(&mut app);
        page_says(json!({"type":"ready"}));
        until(&mut app, words, |app| app.shows(words));
        assert!(app.rt.state.huddle.active());
    }
    let mut app = open(&[]);
    start(&mut app);
    page_says(json!({"type":"speech_failed"}));
    until(&mut app, "why", |app| {
        app.shows("Dictation could not start.")
    });
    assert!(app.rt.state.huddle.active());
}

#[test]
fn a_call_left_before_the_microphone_opens_never_starts_the_helper_and_leaving_stops_it() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let ran = dir.path().join("ran");
    let helper = script(&dir, &format!("echo $$ > {}\nexec sleep 30", ran.display()));
    let mut app = open(&[]);
    app.rt.state.huddle.helper = Some(helper);
    start(&mut app);
    press(&mut app, "leave-huddle");
    page_says(json!({"type":"ready"}));
    app.poll();
    assert!(!ran.exists());
    TOLD.with_borrow_mut(|told| told.events.clear());
    app.answer("open_thread", &thread("t", &[]));
    app.rt.update(|s, _| s.reader.refresh_now());
    until(&mut app, "Huddle again", |app| has(app, "start-huddle"));
    start(&mut app);
    page_says(json!({"type":"ready"}));
    until(&mut app, "the helper", |_| {
        ran.exists() && !std::fs::read_to_string(&ran).unwrap().is_empty()
    });
    let pid = std::fs::read_to_string(&ran).unwrap().trim().to_owned();
    press(&mut app, "leave-huddle");
    // Killed and waited for as the call is dropped.
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", &pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success());
}

#[test]
fn a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it() {
    let ended = [
        huddle("h0", true, &[("maya", true), ("u", true), ("maya", true)]),
        said("p0", "h0"),
    ];
    let mut app = open(&ended);
    let label = |app: &Live, key: &str| {
        app.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .and_then(|e| e.label)
    };
    assert_eq!(
        label(&app, "fold-h0").as_deref(),
        Some("Huddle · Maya, You · 12m")
    );
    assert!(!has(&app, "body-p0") && !has(&app, "body-h0"));
    press(&mut app, "fold-h0");
    assert!(has(&app, "body-p0"));
    press(&mut app, "fold-h0");
    assert!(!has(&app, "body-p0"));

    let live = [huddle("h1", false, &[("maya", false)]), said("p1", "h1")];
    let mut app = open(&live);
    assert_eq!(
        label(&app, "fold-h1").as_deref(),
        Some("Huddle · Maya · live")
    );
    assert!(!has(&app, "body-p1"), "not yours");
    app.answer(
        "open_thread",
        &thread(
            "t",
            &[
                huddle("h1", false, &[("maya", false), ("u", false)]),
                said("p1", "h1"),
            ],
        ),
    );
    app.rt.update(|s, _| s.reader.refresh_now());
    until(&mut app, "opened", |app| has(app, "body-p1"));
    press(&mut app, "fold-h1");
    assert!(!has(&app, "body-p1"), "closed by hand");
    app.rt.update(|s, _| s.reader.refresh_now());
    app.work();
    until(&mut app, "read again", |_| true);
    assert!(!has(&app, "body-p1"), "closed by hand it stays closed");
}

#[test]
fn in_a_huddle_record_is_off_and_a_recording_under_way_stops() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut app = open(&[]);
    let helper = script(&dir, "exec sleep 30");
    app.rt.update(|s, _| s.composer.set_test_helper(helper));
    press(&mut app, "dictate");
    assert!(app.rt.state.composer.recording());
    start(&mut app);
    until(&mut app, "recording over", |app| {
        !app.rt.state.composer.recording()
    });
    let record = app
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("dictate"))
        .unwrap();
    assert!(record.disabled);
    assert_eq!(
        record.help.as_deref(),
        Some("Your words are already written down in the huddle")
    );
}

#[test]
fn sentences_arrive_in_order_flush_before_leave_and_ignore_send_failures() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let gate = dir.path().join("gate");
    let helper = script(
        &dir,
        &format!(
            "echo '{{\"kind\":\"final\",\"text\":\"First sentence.\"}}'\n\
echo '{{\"kind\":\"final\",\"text\":\"Second sentence.\"}}'\n\
while [ ! -e {} ]; do sleep 0.01; done\n\
echo '{{\"kind\":\"final\",\"text\":\"Right before leave.\"}}'\n\
exec sleep 30",
            gate.display()
        ),
    );
    let mut app = open(&[]);
    app.rt.state.huddle.helper = Some(helper);
    start(&mut app);
    // Speech wakes the window after putting each sentence in the channel.
    let (wake, heard) = std::sync::mpsc::channel();
    app.rt.update(move |s, _| {
        s.wake = Some(std::sync::Arc::new(move || {
            let _ = wake.send(());
        }));
    });
    page_says(json!({"type":"ready"}));
    app.poll();
    until(&mut app, "first two sentences", |app| {
        sent(app, "send_message").len() == 3
    });
    assert_eq!(
        &sent(&app, "send_message")[1..],
        [
            r#"{"text":"First sentence.","threadId":"t"}"#,
            r#"{"text":"Second sentence.","threadId":"t"}"#,
        ]
    );
    // A refused sentence send is ignored silently, as in huddle-call.ts.
    app.refuse("send_message", "Refused");
    std::fs::write(&gate, "").unwrap();
    // Wait until the third sentence is sitting in the helper's channel, then Leave immediately
    // without polling first: Leave must flush it BEFORE adjust_thread(leave).
    let start_wait = Instant::now();
    for _ in 0..3 {
        while heard.try_recv().is_err() {
            assert!(start_wait.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
    }
    press(&mut app, "leave-huddle");
    until(&mut app, "leave sent", |app| {
        !sent(app, "adjust_thread").is_empty()
    });
    let all = app.sent();
    let third = all
        .iter()
        .position(|s| s.contains("Right before leave."))
        .expect("sentence flushed before leave");
    let leave = all
        .iter()
        .position(|s| s.starts_with("adjust_thread ") && s.contains(r#""leave""#))
        .expect("leave sent");
    assert!(third < leave, "sentence must precede leave: {all:?}");
    assert!(app.rt.state.reader.problem.is_none());
    assert!(app.rt.state.reader.call_problem.is_none());
    assert!(!crate::transport::take_unsaved());
}

#[test]
fn leaving_waits_for_the_server_before_reloading_and_malformed_roster_never_ends_a_call() {
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    // A roster read with no huddle message must not end an active call.
    app.answer("read_message", r#"{}"#);
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "roster read finished", |app| {
        app.rt
            .state
            .huddle
            .call
            .as_ref()
            .is_some_and(|c| c.roster.is_none())
            && app.asked().iter().any(|a| a == "read_message")
    });
    assert!(app.rt.state.huddle.active());

    // Someone who leaves before the microphone opens is not offered to once ready.
    app.answer(
        "read_message",
        &format!(
            r#"{{"message":{}}}"#,
            huddle("h1", false, &[("maya", true), ("u", false)])
        ),
    );
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "maya removed", |_| {
        told().contains(&"1 remove maya".into())
    });
    page_says(json!({"type":"ready"}));
    app.poll();
    assert!(!told().iter().any(|t| t.contains("offer maya")));

    // Pressing Leave must NOT reload open_thread before adjust_thread(leave) runs.
    until(&mut app, "changes read", |app| {
        !app.rt.state.reader.reading()
    });
    press(&mut app, "leave-huddle");
    app.poll();
    assert!(!app.rt.state.reader.reading(), "reloaded before leave ran");
    app.answer(
        "open_thread",
        &thread("t", &[huddle("h1", true, &[("maya", true), ("u", true)])]),
    );
    until(&mut app, "reloaded after leave", |app| {
        has(app, "start-huddle")
    });
}

#[test]
fn edge_cases_two_live_huddles_redacted_unknown_and_run_starters_and_fold_on_return() {
    // Unknown starter -> "Someone started a huddle"; run starter -> full run name.
    let run_users = r#"[{"id":"u","name":"Finn Ash","kind":"human"},{"id":"maya","name":"Maya Chen","kind":"human"},{"id":"r1","name":"Claude for Finn","kind":"agent","run":true}]"#;
    let unknown_huddle = r#"{"id":"h1","threadId":"t","senderId":"ghost","type":"huddle","createdAt":"2026-10-20T10:00:00.000Z","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[{"id":"ghost","joinedAt":"2026-10-20T10:00:00.000Z","leftAt":null}]}}"#;
    let app = open(&[unknown_huddle.into()]);
    assert!(app.shows("Someone started a huddle"));

    let run_huddle = r#"{"id":"h1","threadId":"t","senderId":"r1","type":"huddle","createdAt":"2026-10-20T10:00:00.000Z","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[{"id":"r1","joinedAt":"2026-10-20T10:00:00.000Z","leftAt":null}]}}"#;
    let mut app = open(&[run_huddle.into()]);
    app.answer("search_users", run_users);
    app.rt.update(|s, _| s.changed("users"));
    until(&mut app, "run starter name", |app| {
        app.shows("Claude for Finn started a huddle")
    });

    // Redacted huddle is never live and shows Huddle safely without crashing (even if payload still has timestamps).
    for redacted_huddle in [
        r#"{"id":"h1","threadId":"t","senderId":"maya","type":"huddle","createdAt":"2026-10-20T10:00:00.000Z","redactedAt":"2026-10-20T10:05:00.000Z","payload":{"redacted":true}}"#,
        r#"{"id":"h1","threadId":"t","senderId":"maya","type":"huddle","createdAt":"2026-10-20T10:00:00.000Z","redactedAt":"2026-10-20T10:05:00.000Z","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[{"id":"maya","joinedAt":"2026-10-20T10:00:00.000Z","leftAt":null}]}}"#,
    ] {
        let app = open(&[redacted_huddle.into()]);
        assert!(has(&app, "start-huddle"), "{redacted_huddle}");
        assert!(!has(&app, "huddle-banner"), "{redacted_huddle}");
        assert!(
            app.shows("Huddle") && !app.shows("live"),
            "{redacted_huddle}"
        );
    }

    // Two live huddles in one thread: the first (oldest) is the live one shown in the banner.
    let h2 = r#"{"id":"h2","threadId":"t","senderId":"u","type":"huddle","createdAt":"2026-10-20T10:05:00.000Z","payload":{"startedAt":"2026-10-20T10:05:00.000Z","endedAt":null,"people":[{"id":"u","joinedAt":"2026-10-20T10:05:00.000Z","leftAt":null}]}}"#;
    let app = open(&[huddle("h1", false, &[("maya", false)]), h2.into()]);
    assert!(app.shows("Maya started a huddle"));
    assert!(!has(&app, "start-huddle"));

    // Leaving and returning to a conversation resets a manually closed fold so a live huddle
    // you are still in opens again, and an ended huddle you opened returns closed.
    let live_and_ended = [
        huddle("h0", true, &[("maya", true), ("u", true)]),
        said("p0", "h0"),
        huddle("h1", false, &[("maya", false), ("u", false)]),
        said("p1", "h1"),
    ];
    let mut app = open(&live_and_ended);
    assert!(!has(&app, "body-p0") && has(&app, "body-p1"));
    press(&mut app, "fold-h0"); // open ended fold
    press(&mut app, "fold-h1"); // close live fold
    assert!(has(&app, "body-p0") && !has(&app, "body-p1"));
    app.answer("open_thread", &thread("other", &[]));
    go(&mut app, "other");
    until(&mut app, "other thread", |app| has(app, "start-huddle"));
    app.answer("open_thread", &thread("t", &live_and_ended));
    go(&mut app, "t");
    until(&mut app, "back in t", |app| has(app, "fold-h1"));
    assert!(!has(&app, "body-p0"), "ended fold returns closed");
    assert!(has(&app, "body-p1"), "live fold you are in opens again");
}

#[test]
fn tab_order_and_accessibility_match_the_old_dom() {
    use rune::{
        Key, KeyEvent, Mods,
        a11y::{Role, Toggled},
    };
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let helper = script(&dir, "exec sleep 30");
    let mut app = open(&[huddle("h1", false, &[("maya", false)]), said("p1", "h1")]);
    app.rt.update(|s, _| s.composer.set_test_helper(helper));
    app.poll();

    let node = |app: &Live, key: &str| {
        app.rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .find(|(_, n)| n.author_id() == Some(key))
            .map(|(_, n)| n)
            .unwrap_or_else(|| panic!("no a11y node {key}"))
    };
    let tab = |app: &mut Live| {
        app.rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        app.rt.frame(1.);
        app.focused()
    };

    // Before joining: Join banner + fold + Record enabled.
    assert_eq!(node(&app, "join-huddle").role(), Role::Button);
    assert_eq!(node(&app, "join-huddle").label(), Some("Join"));
    assert_eq!(node(&app, "fold-h1").role(), Role::Button);
    assert_eq!(node(&app, "fold-h1").label(), Some("Huddle · Maya · live"));
    assert_eq!(node(&app, "dictate").role(), Role::Button);
    assert_eq!(node(&app, "dictate").label(), Some("Record"));
    assert_eq!(node(&app, "dictate").toggled(), Some(Toggled::False));
    assert!(!node(&app, "dictate").is_disabled());

    app.focus("pin-thread");
    assert_eq!(tab(&mut app).as_deref(), Some("archive-thread"));
    assert_eq!(tab(&mut app).as_deref(), Some("join-huddle"));
    assert_eq!(tab(&mut app).as_deref(), Some("fold-h1"));
    assert_eq!(tab(&mut app).as_deref(), Some("message-draft"));

    // In call: Mute -> Leave -> fold, and Record is disabled + skipped by Tab.
    join(&mut app);
    page_says(json!({"type":"ready"}));
    app.poll();
    assert_eq!(node(&app, "mute-huddle").role(), Role::Button);
    assert_eq!(node(&app, "mute-huddle").label(), Some("Mute"));
    assert_eq!(node(&app, "leave-huddle").role(), Role::Button);
    assert_eq!(node(&app, "leave-huddle").label(), Some("Leave"));
    assert!(node(&app, "dictate").is_disabled());

    app.focus("archive-thread");
    assert_eq!(tab(&mut app).as_deref(), Some("mute-huddle"));
    assert_eq!(tab(&mut app).as_deref(), Some("leave-huddle"));
    assert_eq!(tab(&mut app).as_deref(), Some("fold-h1"));

    // Tabbing past the last format button skips disabled Record and disabled Send.
    app.focus("format-code");
    assert_ne!(tab(&mut app).as_deref(), Some("dictate"));

    // Muted switches Mute label to Unmute.
    press(&mut app, "mute-huddle");
    assert_eq!(node(&app, "mute-huddle").label(), Some("Unmute"));
}

#[test]
fn the_live_connection_is_told_which_call_the_app_is_in() {
    let mut app = open(&[]);
    app.rt
        .update(|s, _| s.live = Some(crate::live::Live::start(|| {})));
    let stated = |app: &Live| {
        let live = app.rt.state.live.as_ref().unwrap();
        live.stated().map(str::to_owned)
    };
    start(&mut app);
    until(&mut app, "stated", |app| {
        stated(app).as_deref() == Some("h1")
    });
    press(&mut app, "leave-huddle");
    until(&mut app, "none", |app| stated(app).is_none());
}

#[test]
fn editing_deleting_or_redacting_the_huddle_ends_the_call_and_closes_the_microphone() {
    for (label, answer) in [
        (
            "edited to plain",
            r#"{"message":{"id":"h1","threadId":"t","senderId":"maya","type":"plain","createdAt":"2026-10-20T10:00:00.000Z","payload":{"text":"cancelled"}}}"#,
        ),
        (
            "deleted or inaccessible",
            r#"={"ok":false,"problems":[{"code":"not_found","message":"Not found"}]}"#,
        ),
        (
            "redacted",
            r#"{"message":{"id":"h1","threadId":"t","senderId":"maya","type":"huddle","redactedAt":"2026-10-20T10:05:00.000Z","payload":{"redacted":true}}}"#,
        ),
    ] {
        let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
        join(&mut app);
        page_says(json!({"type":"ready"}));
        app.poll();
        app.answer("read_message", answer);
        app.rt.update(|s, _| s.changed("thread:t"));
        until(&mut app, label, |app| !app.rt.state.huddle.active());
        assert!(told().contains(&"1 closed".into()), "{label}");
    }

    // A transient 500 error without `ok:false` must not end the call prematurely.
    let mut app = open(&[huddle("h1", false, &[("maya", false)])]);
    join(&mut app);
    app.answer(
        "read_message",
        r#"={"error":"Internal server error","code":"INTERNAL_ERROR"}"#,
    );
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "transient error handled", |app| {
        app.rt
            .state
            .huddle
            .call
            .as_ref()
            .is_some_and(|c| c.roster.is_none())
            && app.asked().iter().any(|a| a == "read_message")
    });
    assert!(app.rt.state.huddle.active());
    roster_answer(&app, &[("u", false)]);
    until(&mut app, "retry after the server recovered", |_| {
        told().contains(&"1 remove maya".into())
    });
}

#[test]
fn a_restart_while_joining_still_reads_the_roster_on_the_new_boot() {
    let mut app = open(&[]);
    app.answer(
        "open_thread",
        &thread("t", &[huddle("h1", false, &[("u", false)])]),
    );
    roster_answer(&app, &[("u", false)]);
    press(&mut app, "start-huddle");
    app.rt.state.status.as_mut().unwrap().link.boot.push('2');
    app.rt.state.huddle_again();
    until(&mut app, "confirmed on new boot", confirmed);
    assert!(app.rt.state.huddle.active());
}

#[test]
fn a_change_while_joining_reaches_the_new_page() {
    let mut app = open(&[]);
    roster_answer(&app, &[("u", false), ("maya", false)]);
    press(&mut app, "start-huddle");
    app.rt.update(|s, _| s.changed("thread:t"));
    until(&mut app, "Maya joined before the reply", |_| {
        TOLD.with_borrow(|t| t.rosters.get(&1).is_some_and(|r| !r.is_empty()))
    });
}
