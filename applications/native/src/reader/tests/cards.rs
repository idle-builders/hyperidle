//! The cards of a conversation: Thread.tsx `Question`, `Review`, `WorkItem`, Apps.tsx
//! `AppCard` and `MadeCard`, and thread.spec.ts's two scenarios on them.

use super::*;
use crate::work::tests::until;
use rune::a11y::Toggled;

/// The conversation `t` with these rows, and what its other reads answer.
fn opened(rows: &[String], reads: &[(&str, &str)]) -> Live {
    let mut live = Live::new();
    live.answer("search_users", USERS);
    live.answer("open_thread", &thread(rows));
    for (action, data) in reads {
        live.answer(action, data);
    }
    live.rt.update(|s, tx| {
        s.moment = parse_iso_ms(NOW);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    wait(&mut live, "the conversation", |live| {
        live.rt.find("pin-thread").is_some()
            && live
                .rt
                .state
                .sidebar
                .as_ref()
                .is_some_and(|s| s.data.users().count() > 0)
    });
    settle(&mut live);
    live
}

/// Lets every read under way arrive, and what moves for it come to rest.
fn settle(live: &mut Live) {
    crate::work::tests::until(live, |_| true);
    for _ in 0..20 {
        live.poll();
    }
}

fn message(id: &str, sender: &str, at: &str, kind: &str, resolved: bool, payload: &str) -> String {
    let resolved = if resolved {
        r#""2026-10-20T14:00:00.000Z""#
    } else {
        "null"
    };
    format!(
        r#"{{"id":"{id}","threadId":"t","senderId":"{sender}","type":"{kind}","createdAt":"2026-10-20T{at}:00.000Z","resolvedAt":{resolved},"deletedAt":null,"redactedAt":null,"payload":{payload}}}"#
    )
}

fn question(id: &str, sender: &str, resolved: bool) -> String {
    message(
        id,
        sender,
        "09:00",
        "questionnaire",
        resolved,
        r#"{"title":"Own it?","question":"Once **published**.","options":["I will own it","Not me"]}"#,
    )
}

fn answer(to: &str, by: &str, option: &str) -> String {
    let payload = format!(r#"{{"resolvesMessageId":"{to}","option":"{option}"}}"#);
    message("a1", by, "09:30", "answer", false, &payload)
}

fn node(live: &mut Live, key: &str) -> (Option<String>, Option<Toggled>, bool) {
    let tree = live.rt.accessibility_tree();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    (
        node.label().map(str::to_owned),
        node.toggled(),
        node.is_disabled(),
    )
}

#[test]
fn a_question_says_who_is_stuck_and_marks_what_was_chosen() {
    for (sender, resolved, by, chip, chosen, off) in [
        ("builder", false, None, "Stuck", None, false),
        ("maya", false, None, "Needs input", None, false),
        ("u", false, None, "Needs input", None, true),
        (
            "builder",
            true,
            Some("u"),
            "Answered",
            Some("chosen by you"),
            true,
        ),
        (
            "builder",
            true,
            Some("maya"),
            "Answered",
            Some("chosen by Maya Chen"),
            true,
        ),
    ] {
        let mut rows = vec![question("q", sender, resolved)];
        rows.extend(by.map(|by| answer("q", by, "Not me")));
        let mut live = opened(&rows, &[]);
        for words in [chip, "Own it?", "I will own it", "Not me"] {
            assert!(live.shows(words), "{sender} {words}: {:?}", live.shown());
        }
        assert!(live.shows("Once published."), "{:?}", live.shown());
        assert!(live.rt.find("open-request-q").is_none());
        let (name, pressed, disabled) = node(&mut live, "opt-q-1");
        assert_eq!(disabled, off, "{sender} {chip}");
        let said = chosen.map_or_else(|| "Not me".to_owned(), |c| format!("Not me {c}"));
        assert_eq!(name.as_deref(), Some(said.as_str()));
        let on = chosen.is_some();
        assert_eq!(
            pressed,
            Some(if on { Toggled::True } else { Toggled::False })
        );
        assert_eq!(chosen.is_some_and(|c| live.shows(c)), on);
    }
}

fn sends(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter_map(|s| s.strip_prefix("send_message ").map(str::to_owned))
        .collect()
}

#[test]
fn picking_an_option_answers_in_place() {
    let mut live = opened(&[question("q", "maya", false)], &[]);
    let rows = [
        question("q", "maya", true),
        answer("q", "u", "I will own it"),
    ];
    live.answer("send_message", "{}");
    live.answer("open_thread", &thread(&rows));
    live.click("opt-q-0");
    settle(&mut live);
    let sent = sends(&live);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        json(&sent[0]).unwrap().to_string(),
        r#"{"threadId":"t","answer":{"resolvesMessageId":"q","option":"I will own it"}}"#
    );
    let (name, pressed, disabled) = node(&mut live, "opt-q-0");
    assert_eq!(name.as_deref(), Some("I will own it chosen by you"));
    assert_eq!((pressed, disabled), (Some(Toggled::True), true));
    assert!(live.shows("You went with I will own it"));
    // A chosen or passed-over option sends nothing more.
    live.click("opt-q-0");
    live.click("opt-q-1");
    settle(&mut live);
    assert_eq!(sends(&live).len(), 1);
}

#[test]
fn a_refused_pick_says_why_one_with_no_answer_changes_nothing_and_each_click_sends() {
    let mut live = opened(&[question("q", "maya", false)], &[]);
    // No answer: the old page's `fetch` throws and nothing catches it.
    live.answer("send_message", "@500 Error\nnot json");
    live.click("opt-q-0");
    settle(&mut live);
    assert!(live.rt.find("thread-problem").is_none());
    for (reply, said) in [
        ("!Already answered.", "Already answered."),
        (r#"={"ok":false,"problems":[]}"#, "It did not send."),
    ] {
        live.answer("send_message", reply);
        live.click("opt-q-0");
        settle(&mut live);
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
    live.answer("send_message", "{}");
    live.asked();
    live.click("opt-q-0");
    live.click("opt-q-0");
    settle(&mut live);
    assert_eq!(sends(&live).len(), 5);
    assert!(live.rt.find("thread-problem").is_none());
}

#[test]
fn an_answer_that_got_lost_or_came_from_another_person_shows_on_the_next_read() {
    let answered = |by| [question("q", "maya", true), answer("q", by, "Not me")];
    for (by, said) in [("u", "chosen by you"), ("maya", "chosen by Maya Chen")] {
        let mut live = opened(&[question("q", "maya", false)], &[]);
        // The server took it, or someone else got there first: nothing comes back.
        live.answer("send_message", "@500 Error\nnot json");
        live.click("opt-q-0");
        until(&mut live, |l| {
            sends(l).len() == 1 && l.rt.state.reader.writes.is_empty()
        });
        live.answer("open_thread", &thread(&answered(by)));
        live.rt.update(|s, _| s.changed("thread:t"));
        until(&mut live, |l| l.shows(said));
        live.click("opt-q-0");
        assert!(live.rt.state.reader.writes.is_empty());
        live.work();
        assert_eq!(sends(&live).len(), 1);
    }
}

#[test]
fn a_pending_answer_does_not_follow_a_sign_out_or_workspace_change() {
    for sign_out in [true, false] {
        let mut live = opened(&[question("q", "maya", false)], &[]);
        let mut other = live.rt.state.status.clone();
        if sign_out {
            other = Err(crate::api::SIGNED_OUT);
        } else {
            other.as_mut().unwrap().link.workspace = "elsewhere".into();
        }
        live.refuse("send_message", "Late refusal");
        live.click("opt-q-0");
        assert_eq!(live.rt.state.reader.writes.len(), 1);
        let (tx, rx) = std::sync::mpsc::channel();
        live.rt.state.updates = Some(rx);
        tx.send((other, None, false, None)).unwrap();
        live.poll();
        until(&mut live, |l| sends(l).len() == 1);
        assert!(live.rt.state.reader.writes.is_empty());
        assert!(live.rt.state.reader.thread_id().is_none());
        assert!(!live.shows("Late refusal"));
        assert!(live.rt.find("opt-q-0").is_none());
    }
}

fn review(id: &str, resolved: bool, reviewer: Option<&str>, sender: &str) -> String {
    let reviewer = reviewer.map_or(String::new(), |r| format!(r#""reviewer":"{r}","#));
    let payload = format!(
        r#"{{{reviewer}"title":"Explainer","reasoning":["Says the date.","Second."],"parts":[{{"id":"c","kind":"code","files":["a","b"]}},{{"id":"p","kind":"preview","url":"data:text/html,hi"}}]}}"#
    );
    message(id, sender, "09:00", "review", resolved, &payload)
}

#[test]
fn a_review_says_where_it_stands_and_who_it_waits_for() {
    let verdict = |decision: &str, note: &str| {
        let payload =
            format!(r#"{{"resolvesMessageId":"r","decision":"{decision}","note":"{note}"}}"#);
        message("v", "u", "10:00", "verdict", false, &payload)
    };
    let told = |live: &Live| {
        let clock = live.rt.state.clock();
        let at = timeline::clock(
            "2026-10-20T09:00:00.000Z",
            clock.now_ms,
            clock.utc_offset_secs,
        );
        format!("Maya Chen · told {at}")
    };
    // Yours: no reviewer named.
    let mut live = opened(&[review("r", false, None, "builder")], &[]);
    for words in [
        "Review",
        "Explainer",
        "Needs review",
        "Says the date.",
        "2 files changed",
        "Look at it",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!live.shows("Second."));
    assert!(live.rt.find("thumb-r").is_some());
    live.click("open-request-r");
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/conversations/t?review=r"
    );
    // A named reviewer: their mark, when they were told, and the note under it.
    let live = opened(&[review("r", false, Some("maya"), "builder")], &[]);
    let told = told(&live);
    for words in [told.as_str(), "MC", "Needs review by Maya", "Look at it"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    // Your own review waits for someone else, named or not.
    let live = opened(&[review("r", false, None, "u")], &[]);
    let shown = live.shown();
    assert_eq!(
        shown.iter().filter(|w| *w == "Needs review").count(),
        2,
        "{shown:?}"
    );
    // Decided.
    for (decision, note, state) in [
        ("approve", "Ship it.", "Approved"),
        ("reject", "Not yet.", "Rejected"),
        ("approve", "", "Approved"),
    ] {
        let rows = [
            review("r", true, Some("maya"), "builder"),
            verdict(decision, note),
        ];
        let live = opened(&rows, &[]);
        assert!(live.shows(state), "{state}: {:?}", live.shown());
        assert!(!live.shows("Needs review by Maya"));
        if !note.is_empty() {
            assert!(live.shows(note), "{note}");
        }
        assert!(live.shows("Look at it"));
    }
}

#[test]
fn a_review_with_one_file_and_no_preview_or_reasoning_has_neither() {
    let payload =
        r#"{"title":"One","reasoning":[],"parts":[{"id":"c","kind":"code","files":["a"]}]}"#;
    let live = opened(
        &[message("r", "builder", "09:00", "review", false, payload)],
        &[],
    );
    assert!(live.shows("1 file changed"), "{:?}", live.shown());
    assert!(live.rt.find("thumb-r").is_none());
}

#[test]
fn an_app_message_is_a_card_read_from_its_page_that_opens_the_pane() {
    let page = r#"<title>Price page</title><meta name=\"description\" content=\"What it costs\"><p>body</p>"#;
    let payload = format!(r#"{{"format":"html","text":"{page}"}}"#);
    let mut live = opened(
        &[message("m", "builder", "09:00", "plain", false, &payload)],
        &[],
    );
    for words in ["Price page", "App", "What it costs", "Open beside →"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!live.shows("body"));
    live.click("detail-m");
    assert!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .app
            .is_some()
    );
    let untitled = r#"{"format":"html","text":"<p>x</p>"}"#;
    let live = opened(
        &[message("m", "builder", "09:00", "plain", false, untitled)],
        &[],
    );
    assert!(live.shows("An app"));
}

const TASKS: &str = r#"[
    {"id":"a","title":"Explain the trial end","ownerAgentId":"builder","state":"in_progress","need":"review","createdAt":"2026-10-20T08:13:00.000Z"},
    {"id":"b","title":"A part","parentTaskId":"a","state":"done","createdAt":"2026-10-20T08:14:00.000Z"},
    {"id":"c","title":"Taken on","ownerAgentId":null,"state":"accepted","createdAt":"2026-10-20T08:15:00.000Z"},
    {"id":"d","title":"Left alone","state":"done","createdAt":"2026-10-20T08:16:00.000Z"}
]"#;
const SESSIONS: &str = r#"[{"id":"s","taskId":"c","agentId":"maya","state":"completed"}]"#;

fn said_at(live: &Live, words: &str) -> f32 {
    let at = live
        .rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.text.as_deref() == Some(words));
    at.unwrap_or_else(|| panic!("{words}: {:?}", live.shown()))
        .rect[1]
}

#[test]
fn tasks_stand_where_they_were_started_and_open_their_page() {
    let rows = [
        row("m1", "maya", "08:12", "Before"),
        row("m2", "maya", "08:20", "After"),
        review("r", false, None, "builder").replace(r#""title""#, r#""taskId":"a","title""#),
    ];
    let mut live = opened(
        &rows,
        &[("search_tasks", TASKS), ("search_sessions", SESSIONS)],
    );
    let order = [
        "Before",
        "Explain the trial end",
        "Taken on",
        "Left alone",
        "After",
    ];
    assert!(
        order
            .windows(2)
            .all(|w| said_at(&live, w[0]) < said_at(&live, w[1]))
    );
    for words in [
        "Builder owns this",
        "Needs review · 1 review",
        "Maya owns this",
        "Queued",
        "Nobody owns this",
        "Done",
        "Open ›",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!live.shows("A part"));
    assert_eq!(
        node(&mut live, "task-c").0.as_deref(),
        Some("Taken on Maya owns this Queued Open ›")
    );
    live.click("task-a");
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/work/a"
    );
}

const MADE: &str = r##"[
    {"id":"doc","title":"Rollout","format":"markdown","body":"\n## The rule\nMore","createdAt":"2026-10-20T08:13:00.000Z"},
    {"id":"app","title":"Price","format":"html","body":"<meta name=\"description\" content=\"What it costs\">","createdAt":"2026-10-20T08:14:00.000Z"}
]"##;

#[test]
fn what_was_made_here_stands_where_it_was_made_and_opens() {
    let rows = [row("m1", "maya", "08:12", "Before")];
    let mut live = opened(&rows, &[("search_documents", MADE)]);
    for words in [
        "Rollout",
        "Document",
        "The rule",
        "Open →",
        "Price",
        "App",
        "What it costs",
        "Open beside →",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    live.click("made-app");
    let app = live
        .rt
        .state
        .navigation
        .places
        .history
        .current()
        .app
        .clone();
    assert_eq!(app, Some(AppRef::Document("app".into())));
    live.click("made-doc");
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/knowledge/doc"
    );
}

#[test]
fn a_refused_read_of_tasks_or_documents_leaves_the_messages() {
    // Nothing answers them: the server refuses.
    let mut live = opened(&[row("m1", "maya", "08:12", "Still here")], &[]);
    assert!(live.shows("Still here"));
    assert!(!live.shows("This thread did not load."));
    // What has arrived stays when a later read is refused.
    live.answer("search_tasks", TASKS);
    live.rt.update(|s, _| s.changed("tasks"));
    settle(&mut live);
    live.refuse("search_tasks", "No.");
    live.rt.update(|s, _| s.changed("tasks"));
    settle(&mut live);
    assert!(live.shows("Explain the trial end"), "{:?}", live.shown());
}

#[test]
fn each_change_reads_again_what_it_concerns() {
    let reads = [("search_tasks", TASKS), ("search_documents", MADE)];
    let mut live = opened(&[row("m1", "maya", "08:12", "Hello")], &reads);
    for (topic, asked) in [
        ("tasks", &["open_thread", "search_tasks"][..]),
        ("task:a", &["search_tasks"]),
        // A part of a task is not a card here.
        ("task:b", &[]),
        ("documents", &["search_documents"]),
        (
            "thread:t",
            &["open_thread", "search_documents", "search_sessions"],
        ),
        ("users", &["open_thread"]),
        ("thread:x", &[]),
    ] {
        settle(&mut live);
        live.asked();
        live.rt.update(|s, _| s.changed(topic));
        settle(&mut live);
        let mut got = live.asked();
        got.retain(|a| a == "open_thread" || a.starts_with("search_") && a != "search_users");
        // The sidebar reads tasks and documents by itself.
        let count = |all: &[String], a: &str| all.iter().filter(|x| *x == a).count();
        for action in ["open_thread", "search_sessions"] {
            assert_eq!(
                count(&got, action) > 0,
                asked.contains(&action),
                "{topic}: {action} in {got:?}"
            );
        }
        for action in asked {
            assert!(count(&got, action) > 0, "{topic}: {action} in {got:?}");
        }
    }
    let topics = live.rt.state.reader.topics();
    assert_eq!(
        topics,
        ["thread:t", "documents", "task:a", "task:c", "task:d"]
    );
}

#[test]
fn a_card_that_arrives_goes_to_the_newest_and_a_run_does_not() {
    let rows: Vec<String> = (0..40)
        .map(|i| {
            row(
                &format!("m{i}"),
                "maya",
                "08:12",
                "Line of the conversation",
            )
        })
        .collect();
    let mut live = opened(&rows, &[]);
    let top = |live: &mut Live| {
        live.rt.update(|_, tx| tx.scroll_to("messages", 0., 0.));
        live.rt.frame(1.);
    };
    top(&mut live);
    live.answer("search_sessions", SESSIONS);
    live.rt.update(|s, _| s.changed("thread:t"));
    settle(&mut live);
    assert!(!last_in_view(&live, "message-m39"));
    top(&mut live);
    live.answer("search_tasks", TASKS);
    live.rt.update(|s, _| s.changed("tasks"));
    settle(&mut live);
    assert!(last_in_view(&live, "message-m39"));
    // A document arriving on "documents" (without open_thread reloading) also jumps to the newest.
    top(&mut live);
    live.answer("search_documents", MADE);
    live.rt.update(|s, _| s.changed("documents"));
    settle(&mut live);
    assert!(last_in_view(&live, "message-m39"));
}

#[test]
fn the_cards_are_reached_by_tab_and_pressed_by_return_or_space() {
    let key = |live: &mut Live, key| {
        live.rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        live.rt.frame(1.);
    };
    let rows = [
        question("q", "maya", false),
        review("r", false, None, "builder"),
    ];
    let reads = [("search_tasks", TASKS), ("search_documents", MADE)];
    let mut live = opened(&rows, &reads);
    let tab = |live: &mut Live| {
        key(live, Key::Tab);
        live.focused().unwrap_or_default()
    };
    let mut order = Vec::new();
    for _ in 0..40 {
        let key = tab(&mut live);
        if ["opt-", "open-request-", "task-", "made-"]
            .iter()
            .any(|p| key.starts_with(p))
        {
            order.push(key);
        }
    }
    order.dedup();
    assert!(order.len() >= 8, "{order:?}");
    assert_eq!(
        order[..8],
        [
            "task-a",
            "made-doc",
            "made-app",
            "task-c",
            "task-d",
            "opt-q-0",
            "opt-q-1",
            "open-request-r"
        ]
    );
    // Return on a work item, Space on an option.
    live.answer("send_message", "{}");
    live.focus("opt-q-0");
    key(&mut live, Key::Text(" ".into()));
    settle(&mut live);
    assert_eq!(sends(&live).len(), 1);
    live.focus("task-d");
    key(&mut live, Key::Enter);
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/work/d"
    );
}

#[test]
fn screen_reader_names_and_hidden_thumb_match_old_markup() {
    let app_payload = r#"{"format":"html","text":"<title>Calc</title><meta name=\"description\" content=\"Monthly price\">"}"#;
    let rows = [
        question("q", "maya", false),
        review("r", false, None, "builder"),
        message("m", "builder", "09:05", "plain", false, app_payload),
    ];
    let reads = [("search_tasks", TASKS), ("search_documents", MADE)];
    let mut live = opened(&rows, &reads);
    assert_eq!(
        node(&mut live, "detail-m").0.as_deref(),
        Some("Calc App Monthly price Open beside →")
    );
    assert_eq!(
        node(&mut live, "made-doc").0.as_deref(),
        Some("Rollout Document The rule Open →")
    );
    assert_eq!(
        node(&mut live, "made-app").0.as_deref(),
        Some("Price App What it costs Open beside →")
    );
    assert_eq!(
        node(&mut live, "open-request-r").0.as_deref(),
        Some("Look at it")
    );
    // Review preview thumbnail is aria-hidden from screen readers.
    let tree = live.rt.accessibility_tree();
    assert!(
        tree.nodes
            .iter()
            .all(|(_, n)| n.author_id() != Some("thumb-r")),
        "review thumb must be hidden from screen readers"
    );
}

#[test]
fn switching_conversation_while_a_pick_is_in_flight_never_leaks_the_problem_line() {
    let mut live = opened(&[question("q", "maya", false)], &[]);
    live.answer("send_message", "!Already answered.");
    live.click("opt-q-0");
    assert_eq!(live.rt.state.reader.writes.len(), 1);
    // Switch to another conversation before the write settles, then switch back to "t".
    let other = thread(&[row("o1", "maya", "08:00", "Other thread")])
        .replace(r#""id":"t""#, r#""id":"other""#);
    live.answer("open_thread", &other);
    live.rt.update(|s, tx| {
        s.go(Route::conversation("other"), tx);
    });
    live.answer("open_thread", &thread(&[question("q", "maya", false)]));
    live.rt.update(|s, tx| {
        s.go(Route::conversation("t"), tx);
    });
    settle(&mut live);
    assert!(live.rt.state.reader.writes.is_empty());
    assert!(live.rt.find("thread-problem").is_none());
    assert!(!live.shows("Already answered."));
}

#[test]
fn reads_send_exact_inputs_re_read_on_reconnect_and_never_leak_across_conversations() {
    let mut live = opened(
        &[row("m1", "maya", "08:12", "First")],
        &[
            ("search_tasks", TASKS),
            ("search_documents", MADE),
            ("search_sessions", SESSIONS),
        ],
    );
    let sent = live.sent();
    assert!(
        sent.iter().any(|s| s == r#"search_tasks {"threadId":"t"}"#),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|s| s == r#"search_documents {"parent":{"kind":"thread","id":"t"}}"#),
        "{sent:?}"
    );
    assert!(
        sent.iter()
            .any(|s| s == r#"search_sessions {"threadId":"t"}"#),
        "{sent:?}"
    );
    // Reconnect re-reads all four actions.
    live.asked();
    live.rt.update(|s, _| s.reader.reread());
    settle(&mut live);
    let asked = live.asked();
    for action in [
        "open_thread",
        "search_tasks",
        "search_documents",
        "search_sessions",
    ] {
        assert!(
            asked.iter().any(|a| a == action),
            "reconnect missed {action}: {asked:?}"
        );
    }
    // Switching conversations clears old tasks and documents immediately.
    let other = thread(&[row("o1", "maya", "08:00", "Second thread")])
        .replace(r#""id":"t""#, r#""id":"other""#);
    live.answer("open_thread", &other);
    live.answer("search_tasks", "[]");
    live.answer("search_documents", "[]");
    live.answer("search_sessions", "[]");
    live.rt.update(|s, tx| {
        s.go(Route::conversation("other"), tx);
    });
    settle(&mut live);
    assert!(live.shows("Second thread"));
    assert!(live.rt.find("task-a").is_none());
    assert!(live.rt.find("made-doc").is_none());
    assert!(!live.shows("Explain the trial end"));
}

type Asked = (String, u32, Box<dyn FnOnce(thumbs::Taken)>);
thread_local! {
    static ASKED: std::cell::RefCell<Vec<Asked>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Previews whose pictures the test makes itself.
fn thumbs_by_hand() -> std::rc::Rc<thumbs::Thumbs> {
    std::rc::Rc::new(thumbs::Thumbs::new(|shot, width, done| {
        let what = match shot {
            thumbs::Shot::Sealed(html) => html,
            thumbs::Shot::Address { url, ours } => format!("{url} for {ours}"),
        };
        ASKED.with(|asked| asked.borrow_mut().push((what, width, done)));
    }))
}

/// Makes the one picture asked for, or fails to, and tells what was asked.
fn make_picture(made: bool) -> (String, u32) {
    let mut asked = ASKED.take();
    assert_eq!(asked.len(), 1);
    let (html, width, done) = asked.remove(0);
    let rgba = vec![255; width as usize * 2 * 200 * 4];
    done(made.then_some((width * 2, 200, rgba)));
    (html, width)
}

fn preview(id: &str, words: &str) -> (String, String) {
    (id.into(), format!("data:text/html,{words}"))
}

#[test]
fn a_preview_is_pictured_once_a_width_and_only_its_own_page_lands_in_it() {
    let thumbs = thumbs_by_hand();
    let none = || ASKED.with(|asked| asked.borrow().is_empty());
    // A web address is pictured too, told which server is the workspace's; other addresses not.
    thumbs.want(&("r".into(), "ftp://example.com".into()), 500);
    thumbs.want(&("r".into(), "data:text/plain,no".into()), 500);
    assert!(none());
    let _ = thumbs.thumb("w", "HTTPS://example.com", "http://127.0.0.1:1/");
    thumbs.want(&("w".into(), "HTTPS://example.com".into()), 500);
    let (what, _) = make_picture(false);
    assert_eq!(what, "HTTPS://example.com for http://127.0.0.1:1/");
    let one = preview("r", "one");
    thumbs.want(&one, 500);
    thumbs.want(&one, 500);
    assert_eq!(make_picture(true), ("one".into(), 500));
    thumbs.want(&one, 500);
    assert!(none());
    // Resized twice while the picture is taken: the last width follows.
    thumbs.want(&one, 600);
    thumbs.want(&one, 650);
    thumbs.want(&one, 700);
    assert_eq!(make_picture(true).1, 600);
    assert_eq!(make_picture(true).1, 700);
    assert_eq!(thumbs.picture(&one).size(), (1400, 200));
    // The review got another page.
    let two = preview("r", "two");
    assert_eq!(thumbs.picture(&two).size(), (0, 0));
    thumbs.want(&two, 700);
    // One that fails is asked again only at another width.
    make_picture(false);
    thumbs.want(&two, 700);
    assert!(none());
    thumbs.want(&two, 710);
    make_picture(true);
    assert_eq!(thumbs.picture(&two).size(), (1420, 200));
}

#[test]
fn only_so_many_previews_are_kept_and_one_dropped_comes_back() {
    let thumbs = thumbs_by_hand();
    let one = 1200 * 200 * 4;
    let keys: Vec<_> = (0..40).map(|i| preview(&i.to_string(), "page")).collect();
    let handles: Vec<_> = keys.iter().map(|key| thumbs.picture(key)).collect();
    for key in &keys {
        thumbs.want(key, 600);
        make_picture(true);
    }
    assert_eq!(thumbs.bytes(), 24 * one);
    assert_eq!(handles[0].size(), (0, 0));
    thumbs.want(&keys[0], 600);
    make_picture(true);
    assert_eq!(handles[0].size(), (1200, 200));
    // The conversation is left and shown again: the same places are filled.
    thumbs.clear();
    assert_eq!(thumbs.bytes(), 0);
    thumbs.want(&keys[0], 600);
    make_picture(true);
    assert_eq!(handles[0].size(), (1200, 200));
    drop(thumbs);
    assert!(handles.iter().all(|p| p.size() == (0, 0)));
}

#[test]
fn a_preview_that_lands_does_not_draw_the_list_again_and_leaving_frees_it() {
    let rows = [
        row("m", "maya", "08:12", "Words"),
        review("r", false, None, "builder"),
    ];
    let mut live = Live::new();
    live.answer("search_users", USERS);
    live.answer("open_thread", &thread(&rows));
    let thumbs = thumbs_by_hand();
    live.rt.update(|s, tx| {
        s.moment = parse_iso_ms(NOW);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
        s.reader.thumbs = thumbs.clone();
    });
    wait(&mut live, "the preview is asked for", |_| {
        ASKED.with(|asked| !asked.borrow().is_empty())
    });
    settle(&mut live);
    let (_, width) = make_picture(true);
    let mut again = true;
    live.rt.update(|s, tx| again = s.poll_reader(tx));
    assert!(!again);
    let bytes = width as usize * 2 * 200 * 4;
    assert_eq!(thumbs.bytes(), bytes);
    // Away and back.
    live.rt.update(|s, tx| {
        s.go(Route::task("a"), tx);
    });
    assert_eq!(thumbs.bytes(), 0);
    live.rt.update(|s, tx| {
        s.go(Route::conversation("t"), tx);
        s.reader.thumbs = thumbs.clone();
    });
    wait(&mut live, "the preview is asked for again", |_| {
        ASKED.with(|asked| !asked.borrow().is_empty())
    });
    make_picture(true);
    assert_eq!(thumbs.bytes(), bytes);
}
