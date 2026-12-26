//! The message list: what the old `Thread.tsx` shows and does, against a fake workspace.

use super::*;
use crate::{
    app::{Command, Session},
    local::{Connection, Endpoint},
    navigation::{Destination, refresh_tests::Live},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{
    sync::mpsc::{self, Receiver},
    time::Instant,
};

const NOW: &str = "2026-10-20T15:00:00.000Z";
const USERS: &str = r#"[
    {"id":"u","name":"Finn Ash","kind":"human"},
    {"id":"maya","name":"Maya Chen","kind":"human"},
    {"id":"builder","name":"Builder","kind":"agent"},
    {"id":"r1","name":"Claude for Finn","kind":"agent","run":true,"program":"claude","discipline":"build","status":"retired"},
    {"id":"r2","name":"Claude for Finn","kind":"agent","run":true,"program":"claude"}
]"#;

fn row(id: &str, sender: &str, at: &str, text: &str) -> String {
    format!(
        r#"{{"id":"{id}","threadId":"t","senderId":"{sender}","type":"plain","createdAt":"2026-10-20T{at}:00.000Z","resolvedAt":null,"deletedAt":null,"redactedAt":null,"payload":{{"text":"{text}"}}}}"#
    )
}

/// `open_thread`'s answer for rows given oldest first.
fn thread(rows: &[String]) -> String {
    let newest_first: Vec<&str> = rows.iter().rev().map(String::as_str).collect();
    format!(
        r#"{{"thread":{{"id":"t","computedTitle":"Rollout"}},"messages":[{}]}}"#,
        newest_first.join(",")
    )
}

fn wait(live: &mut Live, what: &str, done: impl Fn(&Live) -> bool) {
    let asked = Instant::now();
    loop {
        live.work();
        live.poll();
        if done(live) {
            break;
        }
        assert!(asked.elapsed().as_secs() < 10, "never: {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
    for _ in 0..3 {
        live.poll();
    }
}

fn keyed(live: &Live, key: &str) -> Option<rune::ElementInfo> {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

/// The conversation `t`, open with these rows.
fn open(rows: &[String]) -> Live {
    let mut live = Live::new();
    live.answer("search_users", USERS);
    live.answer("open_thread", &thread(rows));
    live.rt.update(|s, tx| {
        s.moment = parse_iso_ms(NOW);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    wait(&mut live, "the conversation", |live| {
        live.rt.find("thread-controls").is_some()
            && live
                .rt
                .state
                .sidebar
                .as_ref()
                .is_some_and(|s| s.data.users().count() > 0)
    });
    live
}

#[test]
fn a_conversation_reads_oldest_first_with_names_times_and_events() {
    let live = open(&[
        row("m1", "maya", "08:12", "Three tickets"),
        row("m2", "maya", "08:14", "And one more"),
        row("m3", "u", "08:30", "On it"),
        row("m4", "r1", "08:31", "First run"),
        row("m5", "r2", "08:40", "Second run"),
        r#"{"id":"m6","threadId":"t","senderId":"u","type":"answer","createdAt":"2026-10-20T09:00:00.000Z","payload":{"resolvesMessageId":"q","option":"Plan starts"}}"#.into(),
        r#"{"id":"m7","threadId":"t","senderId":"maya","type":"plain","createdAt":"2026-10-20T09:01:00.000Z","redactedAt":"2026-10-20T09:02:00.000Z","payload":{"redacted":true}}"#.into(),
        r#"{"id":"m8","threadId":"t","senderId":"system:propagation","type":"plain","createdAt":"2026-10-20T09:03:00.000Z","payload":{"text":"Carried over","anchor":{"label":"Save"}}}"#.into(),
    ]);
    let local = |at: &str| {
        let clock = live.rt.state.clock();
        let at = format!("2026-10-20T{at}:00Z");
        timeline::clock(&at, clock.now_ms, clock.utc_offset_secs)
    };
    let (first, second, spot) = (
        local("08:12"),
        local("08:14"),
        local("09:03") + " · on Save",
    );
    for words in [
        "Maya Chen",
        &first,
        "Three tickets",
        "And one more",
        "You",
        "Claude for Finn #1",
        "build · ended",
        "Claude for Finn #2",
        "You went with Plan starts",
        "This message was removed.",
        "HyperIdle",
        &spot,
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    // One block for the two messages close together, and the oldest first.
    assert!(!live.shows(&second));
    let y = |live: &Live, key: &str| keyed(live, key).unwrap().rect[1];
    assert!(y(&live, "message-m1") < y(&live, "message-m2"));
    assert!(y(&live, "message-m2") < y(&live, "message-m8"));
    for gone in [
        "No messages yet",
        "Loading conversation…",
        "earlier",
        "latest",
    ] {
        assert!(!live.shows(gone) && live.rt.find(gone).is_none(), "{gone}");
    }
}

#[test]
fn an_empty_conversation_is_an_empty_log() {
    let live = open(&[]);
    let shown = live.shown();
    assert!(
        !shown.iter().any(|w| w.starts_with("No messages")),
        "{shown:?}"
    );
    assert!(keyed(&live, "messages").is_some());
}

#[test]
fn the_name_and_avatar_of_agents_open_their_page_and_people_are_not_pressable() {
    for key in ["said-m2-name", "said-m2-avatar"] {
        let mut live = open(&[
            row("m1", "maya", "08:12", "Please look"),
            row("m2", "builder", "08:13", "Looking"),
            row("m3", "system:propagation", "08:30", "Noted"),
        ]);
        for person in [
            "said-m1-name",
            "said-m1-avatar",
            "said-m3-name",
            "said-m3-avatar",
        ] {
            assert!(keyed(&live, person).is_none(), "{person}");
        }
        assert_eq!(
            keyed(&live, "said-m2-avatar").unwrap().label.as_deref(),
            Some("Open Builder")
        );
        live.click(key);
        assert_eq!(
            live.rt
                .state
                .navigation
                .places
                .history
                .current()
                .to_string(),
            "/people/builder"
        );
    }
}

fn last_in_view(live: &Live, key: &str) -> bool {
    let (Some(list), Some(message)) = (keyed(live, "messages"), keyed(live, key)) else {
        return false;
    };
    let bottom = |e: &rune::ElementInfo| e.rect[1] + e.rect[3];
    message.rect[1] >= list.rect[1] - 1.
        && bottom(&message) <= bottom(&list) + 1.
        && message.rect[3] > 0.
}

#[test]
fn a_conversation_opens_at_its_newest_message_and_follows_new_ones() {
    let mut rows: Vec<String> = (0..60)
        .map(|n| {
            row(
                &format!("m{n}"),
                if n % 2 == 0 { "maya" } else { "u" },
                "10:00",
                "Words",
            )
        })
        .collect();
    let mut live = open(&rows);
    for _ in 0..60 {
        live.poll();
    }
    assert!(last_in_view(&live, "message-m59"), "opens at the newest");
    let list_top = keyed(&live, "messages").unwrap().rect[1];
    assert!(
        keyed(&live, "message-m0").unwrap().rect[1] < list_top,
        "scrolled past the oldest"
    );
    rows.push(row("m60", "maya", "10:00", "The newest"));
    live.answer("open_thread", &thread(&rows));
    live.rt.update(|s, _| s.changed("thread:t"));
    wait(&mut live, "the new message in view", |live| {
        last_in_view(live, "message-m60")
    });
    // Scrolling up, an unchanged refresh or a message joining the last block leaves scroll alone.
    let (x, y) = live.rt.find("messages").unwrap();
    live.rt.wheel(x, y, 2000.);
    live.rt.frame(1.);
    assert!(!last_in_view(&live, "message-m60"), "scrolled up");
    live.rt.update(|s, _| s.reader.refresh_now());
    wait(&mut live, "unchanged refresh", |live| {
        live.asked().iter().any(|a| a == "open_thread")
    });
    for _ in 0..5 {
        live.poll();
    }
    assert!(!last_in_view(&live, "message-m60"), "unchanged stays up");
    rows.push(row("m61", "maya", "10:02", "Same block"));
    live.answer("open_thread", &thread(&rows));
    live.rt.update(|s, _| s.changed("thread:t"));
    wait(&mut live, "same block message", |live| {
        live.shows("Same block")
    });
    assert!(
        !last_in_view(&live, "message-m61"),
        "joining last block does not jump"
    );
    // Returning to the conversation by Back scrolls to the newest again.
    live.rt.update(|s, tx| {
        s.go(Route::task("tk-1"), tx);
    });
    live.poll();
    live.rt.update(|s, tx| {
        assert!(s.back(tx));
    });
    wait(&mut live, "newest after Back", |live| {
        last_in_view(live, "message-m61")
    });
}

#[test]
fn a_refresh_that_fails_keeps_what_is_shown() {
    let mut live = open(&[row("m1", "maya", "08:12", "Still here")]);
    for refused in [true, false] {
        live.asked();
        if refused {
            live.refuse("open_thread", "Database is down");
        } else {
            live.fail("open_thread");
        }
        live.rt.update(|s, _| s.changed("thread:t"));
        if refused {
            wait(&mut live, "the refusal", |live| {
                live.rt.state.reader.load.as_ref().and_then(Load::problem)
                    == Some("Database is down")
            });
        } else {
            let asked = std::cell::Cell::new(false);
            wait(&mut live, "the read", |live| {
                asked.set(asked.get() || live.asked().iter().any(|a| a == "open_thread"));
                asked.get()
            });
            std::thread::sleep(Duration::from_millis(50));
            live.poll();
        }
        assert!(live.shows("Still here"));
        assert!(!live.shows(INVALID));
    }
    // A later good refresh lands cleanly.
    live.answer(
        "open_thread",
        &thread(&[
            row("m1", "maya", "08:12", "Still here"),
            row("m2", "u", "08:13", "Back again"),
        ]),
    );
    live.rt.update(|s, _| s.changed("thread:t"));
    wait(&mut live, "recovered", |live| live.shows("Back again"));
}

#[test]
fn a_conversation_that_is_gone_is_left_with_its_draft() {
    let mut live = open(&[row("m1", "maya", "08:12", "Secret")]);
    live.refuse("open_thread", "Thread t not found");
    live.rt.update(|s, _| s.changed("thread:t"));
    wait(&mut live, "leaving", |live| {
        live.rt.state.reader.thread_id().is_none()
    });
    assert!(live.shows("Conversation unavailable."));
    assert!(!live.shows("Secret"));
}

// --- Buttons and links inside a message, with no server behind them -----------------------------

fn session(workspace: &str, user: &str) -> Session {
    Session {
        link: Connection {
            workspace: workspace.into(),
            boot: "boot".into(),
            endpoint: Endpoint::Local(1),
            key: "k".into(),
        },
        user: user.into(),
    }
}

/// The conversation as it draws `data`, and the commands it sends.
fn shows(data: &str) -> (Runtime<State>, Receiver<Command>) {
    let (mut state, _) = crate::work::tests::state();
    let (commands, jobs) = mpsc::channel();
    state.commands = Some(commands);
    state.status = Ok(session("ws", "me"));
    state.reader.thread = Some("t".into());
    state.reader.test_show(data);
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    for _ in 0..4 {
        rt.frame(0.1);
    }
    (rt, jobs)
}

fn tap(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.1);
}

fn one(kind: &str, payload: &str) -> String {
    thread(&[format!(
        r#"{{"id":"m1","threadId":"t","senderId":"a","createdAt":"2026-10-20T10:00:00.000Z","type":"{kind}","payload":{payload}}}"#
    )])
}

/// Presses the first words of the message, where the link is.
fn press_link(rt: &mut Runtime<State>) {
    let body = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("body-m1"))
        .expect("the message");
    let (x, y) = rt.find("body-m1").unwrap();
    let x = x - body.rect[2] / 2. + 10.;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.1);
}

#[test]
fn links_in_a_message_open_what_they_name() {
    let link = |href: &str| {
        let (mut rt, _jobs) = shows(&one("plain", &format!(r#"{{"text":"[Open]({href})"}}"#)));
        press_link(&mut rt);
        let at = rt.state.navigation.places.history.current().to_string();
        (at, rt.take_url_requests())
    };
    assert_eq!(link("/work/task-1").0, "/work/task-1");
    assert_eq!(link("/people/builder").0, "/people/builder");
    assert_eq!(link("/people/me").0, "/people/me");
    assert_eq!(link("/knowledge/doc-1").0, "/knowledge/doc-1");
    assert_eq!(link("/conversations/other").0, "/conversations/other");
    assert_eq!(link("/unknown/place").0, "/conversations");
    let (at, urls) = link("https://x.co/p");
    assert_eq!(urls, ["https://x.co/p"]);
    assert_eq!(at, "/conversations");
    // Unsafe or protocol-relative links never navigate or open a browser window.
    for bad in [
        "//evil.com",
        r"/\\evil.com",
        "/%5Cevil.com",
        "javascript:alert(1)",
    ] {
        let (at, urls) = link(bad);
        assert_eq!(at, "/conversations", "{bad}");
        assert!(urls.is_empty(), "{bad}");
    }
}

#[test]
fn a_link_to_work_leaves_the_conversation_for_it() {
    let (mut rt, jobs) = shows(&one(
        "plain",
        r#"{"text":"[Ship](/work/task-1) **today**"}"#,
    ));
    press_link(&mut rt);
    assert_eq!(rt.state.navigation.destination, Destination::Work);
    assert!(matches!(jobs.try_recv(), Ok(Command::Screen(..))));
    assert!(rt.state.reader.message_row("t", "m1").is_some());
}

#[test]
fn a_question_or_review_opens_its_card_only_for_the_session_it_was_drawn_for() {
    for kind in ["questionnaire", "review"] {
        let (mut rt, jobs) = shows(&one(kind, r#"{"title":"Ready?"}"#));
        let (x, y) = rt.find("open-request-m1").unwrap();
        rt.pointer_down(x, y);
        rt.state.status = Ok(session("other", "me"));
        rt.pointer_up(x, y);
        rt.frame(1.);
        assert!(jobs.try_recv().is_err());
        rt.update(|s, _| s.status = Ok(session("ws", "me")));
        rt.frame(1.);
        tap(&mut rt, "open-request-m1");
        let Command::You(_, crate::you::Request::Card(address, crate::you::Action::Open), _) =
            jobs.try_recv().unwrap()
        else {
            panic!("expected the card");
        };
        assert_eq!(address, ("t".into(), "m1".into()));
    }
}

#[test]
fn an_app_message_opens_the_pane_only_for_the_person_it_was_drawn_for() {
    let (mut rt, _jobs) = shows(&one("plain", r#"{"text":"<p>hi</p>","format":"html"}"#));
    let (x, y) = rt.find("detail-m1").unwrap();
    rt.pointer_down(x, y);
    rt.state.status = Ok(session("other", "me"));
    rt.pointer_up(x, y);
    assert!(rt.state.navigation.places.history.current().app.is_none());
    rt.update(|s, _| s.status = Ok(session("ws", "me")));
    rt.frame(1.);
    tap(&mut rt, "detail-m1");
    assert_eq!(
        rt.state.navigation.places.history.current().app,
        Some(AppRef::Message {
            thread: "t".into(),
            id: "m1".into()
        })
    );
}

#[test]
fn a_proposed_change_to_the_conversations_document_is_decided_once() {
    let data = one(
        "plain",
        r#"{"text":"Shorter","anchor":{"part":"d","label":"Long"},"change":{"from":"Long","to":"Short"}}"#,
    )
    .replace(r#""type":"plain""#, r#""resolvedAt":null,"type":"plain""#);
    let hosted = data.replace(
        r#""computedTitle":"Rollout""#,
        r#""computedTitle":"Rollout","hostKind":"document","hostId":"d""#,
    );
    // Without the document behind it there is nothing to decide.
    let (rt, _jobs) = shows(&data);
    assert!(rt.find("apply-change-m1").is_none());
    let (mut rt, jobs) = shows(&hosted);
    assert!(rt.find("dismiss-change-m1").is_some());
    tap(&mut rt, "apply-change-m1");
    let Ok(Command::Screen(session, job)) = jobs.try_recv() else {
        panic!("expected the decision");
    };
    assert!(!rt.state.reader.comment.idle());
    tap(&mut rt, "apply-change-m1");
    assert!(jobs.try_recv().is_err(), "decided once");
    // Nothing answers here, and the page says the change is not confirmed.
    job(&Client::new(), &session, &|| true);
    rt.update(|s, tx| assert!(s.poll_comment_resolution(tx)));
    assert_eq!(
        rt.state.reader.comment.notice("m1"),
        Some("Change unconfirmed. Reopen the proposal to check.")
    );
}

#[test]
fn a_huddle_folds_its_transcript() {
    let data = thread(&[
        r#"{"id":"h1","threadId":"t","senderId":"a","createdAt":"2026-10-20T10:00:00.000Z","type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T10:12:00.000Z"}}"#.into(),
        r#"{"id":"p1","threadId":"t","senderId":"a","createdAt":"2026-10-20T10:01:00.000Z","type":"plain","payload":{"text":"Said aloud","huddle":"h1"}}"#.into(),
    ]);
    let (mut rt, _jobs) = shows(&data);
    assert!(rt.find("body-p1").is_none());
    tap(&mut rt, "fold-h1");
    assert!(rt.find("body-p1").is_some());
    tap(&mut rt, "fold-h1");
    assert!(rt.find("body-p1").is_none());
}

#[test]
fn selected_words_stay_selected_while_the_conversation_is_read_again() {
    let data = one("plain", r#"{"text":"Read this sentence with care."}"#);
    let (mut rt, _jobs) = shows(&data);
    let body = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("body-m1"))
        .unwrap();
    let (x, y) = rt.find("body-m1").unwrap();
    let x = x - body.rect[2] / 2. + 10.;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Default::default()
        },
    });
    rt.frame(0.1);
    let before = rt.selected_text().expect("keyboard selection");
    rt.update(|s, tx| s.arrive(&data, tx));
    rt.frame(0.1);
    assert_eq!(rt.selected_text(), Some(before));
}

#[test]
fn element_link_requires_visible_review_comment() {
    let row = r##"{"type":"plain","payload":{"anchor":{"review":"r","part":"p","label":"Save","spot":{"kind":"element","selector":"#save"}}}}"##;
    assert_eq!(
        element_link(&json(row).unwrap()),
        Some(("r", "p", "Save", "#save"))
    );
    let md = row.replace(r#""anchor""#, r#""format":"markdown","anchor""#);
    assert_eq!(
        element_link(&json(&md).unwrap()),
        Some(("r", "p", "Save", "#save"))
    );
    for wrong in [
        row.replace("\"anchor\"", "\"redacted\":true,\"anchor\""),
        row.replace("\"anchor\"", "\"format\":\"html\",\"anchor\""),
        row.replace(
            "\"type\"",
            "\"deletedAt\":\"2026-01-01T00:00:00Z\",\"type\"",
        ),
        row.replace("plain", "review"),
        row.replace("#save", &"😀".repeat(257)),
        row.replace("element", "line"),
    ] {
        assert!(
            element_link(&json(&wrong).unwrap()).is_none(),
            "expected reject for {wrong}"
        )
    }
}

#[test]
fn a_huddle_is_named_by_how_long_it_lasted() {
    for (payload, words) in [
        (r#"{}"#, "Huddle"),
        (r#"{"startedAt":"2026-10-20T10:00:00.000Z"}"#, "Huddle"),
        (
            r#"{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null}"#,
            "Huddle · live",
        ),
        (
            r#"{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T10:12:00.000Z"}"#,
            "Huddle · 12m",
        ),
        (
            r#"{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T11:00:00.000Z"}"#,
            "Huddle · 1h",
        ),
        (
            r#"{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T14:20:00.000Z"}"#,
            "Huddle · 4h 20m",
        ),
    ] {
        assert_eq!(huddle_label(&json(payload).unwrap()), words, "{payload}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn jump_pin_requires_visible_thread_and_blocks_stale_callbacks() {
    let data = one(
        "plain",
        r##"{"text":"Fix it","anchor":{"id":"a1","review":"r1","part":"p2","label":"Save","spot":{"kind":"element","selector":"#save"}}}"##,
    );
    let (mut rt, jobs) = shows(&data);
    rt.update(|s, _| s.status = Ok(session("ws", "")));
    rt.frame(1. / 60.);
    // Unbound session must not render jump-pin button.
    assert!(rt.find("jump-pin-m1").is_none());

    // Bound session renders button in visible thread.
    rt.update(|s, _| s.status = Ok(session("ws", "me")));
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");

    // Stale click after navigating away from Home must be ignored.
    rt.state.navigation.destination = crate::navigation::Destination::Work;
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(!rt.state.you.open);
    assert!(jobs.try_recv().is_err());

    // Restore visible thread and re-render button; stale click while Find is active must be ignored.
    rt.update(|s, _| s.navigation.destination = crate::navigation::Destination::Home);
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");
    rt.state.find.active = true;
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(!rt.state.you.open);
    assert!(jobs.try_recv().is_err());

    // Restore visible thread; real click opens the exact review card ("t", "r1").
    rt.update(|s, _| s.find.active = false);
    rt.frame(1. / 60.);
    let (px, py) = rt.find("jump-pin-m1").expect("jump pin button");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1. / 60.);
    assert!(rt.state.you.open);
    let Command::You(_, crate::you::Request::Card(addr, crate::you::Action::Open), _) =
        jobs.try_recv().unwrap()
    else {
        panic!("expected card open");
    };
    assert_eq!(addr, ("t".into(), "r1".into()));
}

#[test]
fn a_change_reads_the_conversation_again_and_its_own_topic_the_people_too() {
    let mut live = open(&[row("m1", "maya", "08:12", "Hello")]);
    for (topic, people) in [
        ("thread:t", true),
        ("tasks", true),
        ("users", true),
        ("thread:x", false),
    ] {
        // Let what the last change asked for arrive.
        for _ in 0..20 {
            live.work();
            live.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        live.asked();
        live.rt.update(|s, _| s.changed(topic));
        let mut asked = Vec::new();
        for _ in 0..40 {
            live.work();
            live.poll();
            std::thread::sleep(Duration::from_millis(5));
            asked.extend(live.asked());
        }
        let read = |action: &str| asked.iter().any(|a| a == action);
        assert_eq!(read("open_thread"), topic != "thread:x", "{topic}");
        assert_eq!(read("search_users"), people, "{topic}");
    }
}

#[test]
fn a_long_conversation_opens_at_its_newest_message_and_keeps_every_message_accessible() {
    use rune::a11y::Role;
    // Two senders in turn, so every message is a block of its own.
    let mut rows: Vec<String> = (0..300)
        .map(|i| {
            let sender = ["maya", "u"][i % 2];
            let at = format!("{:02}:{:02}", 8 + i / 60, i % 60);
            row(&format!("m{i}"), sender, &at, "Words")
        })
        .collect();
    let mut live = open(&rows);
    let in_view = |live: &Live, key: &str| {
        let log = keyed(live, "messages").unwrap().rect;
        keyed(live, key).is_some_and(|m| m.rect[1] >= log[1] && m.rect[1] < log[1] + log[3])
    };
    assert!(in_view(&live, "message-m299"));
    assert!(!in_view(&live, "message-m0"));
    let articles = live
        .rt
        .accessibility_tree()
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Article)
        .count();
    assert_eq!(articles, 300);
    // Also from further up.
    let (x, y) = live.rt.find("messages").unwrap();
    live.rt.wheel(x, y, 3000.);
    live.rt.frame(1.);
    assert!(!in_view(&live, "message-m299"));
    rows.push(row("new", "maya", "14:00", "The new one"));
    live.answer("open_thread", &thread(&rows));
    live.rt.update(|s, _| s.reader.refresh_now());
    wait(&mut live, "the new message", |live| {
        live.shows("The new one")
    });
    assert!(in_view(&live, "message-new"));
}

#[test]
fn switching_conversations_drops_a_slow_answer_and_reloads_people() {
    use std::{
        io::Write,
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let (seen_a_tx, seen_a_rx) = mpsc::channel::<()>();
    let users_calls = Arc::new(AtomicUsize::new(0));
    let server = thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let release_rx = release_rx.clone();
            let seen_a_tx = seen_a_tx.clone();
            let users_calls = users_calls.clone();
            thread::spawn(move || {
                let mut stream = stream;
                let req = crate::work::tests::read_http(&mut stream);
                let path = req.split(' ').nth(1).unwrap_or("");
                let body_in = req.split_once("\r\n\r\n").map_or("", |(_, b)| b);
                let body = if path.ends_with("/open_thread") && body_in.contains(r#""id":"slow-a""#)
                {
                    let _ = seen_a_tx.send(());
                    let _ = release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5));
                    r#"{"ok":true,"data":{"thread":{"id":"slow-a","computedTitle":"Slow A"},"messages":[{"id":"ma","threadId":"slow-a","senderId":"maya","type":"plain","createdAt":"2026-10-20T08:00:00.000Z","resolvedAt":null,"deletedAt":null,"redactedAt":null,"payload":{"text":"Stale from A"}}]}}"#.to_owned()
                } else if path.ends_with("/open_thread") && body_in.contains(r#""id":"fast-b""#) {
                    r#"{"ok":true,"data":{"thread":{"id":"fast-b","computedTitle":"Fast B"},"messages":[{"id":"mb","threadId":"fast-b","senderId":"r-new","type":"plain","createdAt":"2026-10-20T08:05:00.000Z","resolvedAt":null,"deletedAt":null,"redactedAt":null,"payload":{"text":"Fresh in B"}}]}}"#.to_owned()
                } else if path.ends_with("/search_users") {
                    let n = users_calls.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        format!(r#"{{"ok":true,"data":{USERS}}}"#)
                    } else {
                        r#"{"ok":true,"data":[{"id":"u","name":"Finn Ash","kind":"human"},{"id":"r-new","name":"Claude for Finn","kind":"agent","run":true,"program":"claude"}]}"#.to_owned()
                    }
                } else {
                    r#"{"ok":true,"data":[]}"#.to_owned()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    let (mut state, _) = crate::work::tests::state();
    state.status.as_mut().unwrap().link.endpoint = Endpoint::Local(port);
    state.moment = parse_iso_ms(NOW);
    let mut rt = Runtime::new(state, crate::view, (1100., 800.), Env::new(false, 2.));
    rt.update(|s, tx| {
        s.sync_sidebar();
        s.go(Route::conversation("slow-a"), tx);
    });
    seen_a_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("slow-a requested");
    // Switch to fast-b before slow-a replies.
    rt.update(|s, tx| {
        s.go(Route::conversation("fast-b"), tx);
    });
    let asked = Instant::now();
    loop {
        rt.update(|s, tx| {
            s.poll_reader(tx);
            s.poll_sidebar(tx);
            s.follow_newest(tx);
        });
        rt.frame(0.1);
        let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        if texts.iter().any(|t| t == "Fresh in B") && texts.iter().any(|t| t == "Claude for Finn") {
            break;
        }
        assert!(asked.elapsed().as_secs() < 5, "never showed B: {texts:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Release slow-a's late answer; it must never replace B.
    let _ = release_tx.send(());
    std::thread::sleep(Duration::from_millis(50));
    rt.update(|s, tx| {
        s.poll_reader(tx);
        s.poll_sidebar(tx);
    });
    rt.frame(0.2);
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(texts.iter().any(|t| t == "Fresh in B"));
    assert!(!texts.iter().any(|t| t == "Stale from A"));
    drop(server);
}

#[test]
fn changing_person_clears_reader_and_changing_address_reconnects() {
    let mut live = open(&[row("m1", "maya", "08:12", "On first server")]);
    assert!(live.shows("On first server"));
    // Same person, new server address: keeps shown, reconnects, loads from new server.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let new_port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let req = crate::work::tests::read_http(&mut stream);
            let path = req.split(' ').nth(1).unwrap_or("");
            let body = if path.ends_with("/open_thread") {
                format!(
                    r#"{{"ok":true,"data":{}}}"#,
                    thread(&[row("m1", "maya", "08:12", "On second server")])
                )
            } else {
                format!(r#"{{"ok":true,"data":{USERS}}}"#)
            };
            let _ = std::io::Write::write_all(
                &mut stream,
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().link.endpoint = Endpoint::Local(new_port);
        s.sync_sidebar();
    });
    assert!(live.shows("On first server"));
    wait(&mut live, "new server answer", |live| {
        live.shows("On second server")
    });
    // Another signed-in person clears the open conversation.
    live.rt.update(|s, _| {
        s.suspend_reader();
    });
    live.poll();
    assert!(live.rt.state.reader.thread_id().is_none());
    assert!(!live.shows("On second server"));
}
