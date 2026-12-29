//! The conversation on the task page: what it shows of the picked part's thread, its answers,
//! its reply box and the way to a question from the box beside it.
use super::page_tests::{address, app, go, says, task, view};
use super::tests::until;
use crate::navigation::refresh_tests::Live;
use rune::{Key, KeyEvent, Mods};

const ME: &str = r#"{"user":{"id":"u","kind":"human"},"follows":[]}"#;
const SENT: &str = r#"{"thread":{"id":"th-t","deletedAt":null},"message":{"id":"new","threadId":"th-t","senderId":"u","clientKey":"$key","type":"plain","deletedAt":null,"redactedAt":null,"payload":{"text":"$text"}}}"#;

fn message(id: &str, sender: &str, at: &str, kind: &str, more: &str) -> String {
    format!(
        r#"{{"id":"{id}","threadId":"th-t","senderId":"{sender}","createdAt":"2030-01-07T{at}:00Z","type":"{kind}","deletedAt":null,"redactedAt":null,"resolvedAt":null{more}}}"#
    )
}

fn plain(id: &str, sender: &str, at: &str, words: &str) -> String {
    message(
        id,
        sender,
        at,
        "plain",
        &format!(r#","payload":{{"text":"{words}","anchor":{{"label":"Spot {id}"}}}}"#),
    )
}

fn question(id: &str, at: &str, resolved: bool) -> String {
    let resolved_at = if resolved {
        r#""2030-01-07T09:30:00Z""#
    } else {
        "null"
    };
    message(
        id,
        "run",
        at,
        "questionnaire",
        &format!(
            r#","payload":{{"title":"Which {id}?","question":"Pick **one**","options":["Alpha","Beta"],"taskId":"t"}}"#
        ),
    )
    .replace(r#""resolvedAt":null"#, &format!(r#""resolvedAt":{resolved_at}"#))
}

/// `open_thread`'s answer: newest first, as the server gives it.
fn thread(rows: &[String]) -> String {
    let rows: Vec<&str> = rows.iter().rev().map(String::as_str).collect();
    format!(
        r#"{{"thread":{{"id":"th-t","computedTitle":"Trial","createdAt":"2029-12-29T10:00:00Z"}},"messages":[{}]}}"#,
        rows.join(",")
    )
}

/// The task `t` with one part `a`, its people and its thread.
fn page(rows: &[String]) -> (Live, hyperidle_domain::temp::TempDir) {
    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut live = app();
    live.rt.state.profile = profile.path().to_path_buf();
    live.rt.set_viewport((1440., 2400.), 2.);
    live.answer("open_user", ME);
    live.answer("open_thread", &thread(rows));
    let part = task("a", r#","need":"input""#, &[]);
    live.answer(
        "open_task",
        &view(&task("t", r#","need":"input""#, &[part]), ""),
    );
    (live, profile)
}

fn open(live: &mut Live, address: &str) {
    go(live, address);
    says(live, &["Conversation"]);
    until(live, |live| {
        live.rt.find("message-draft").is_some()
            && !live.rt.state.navigation.work.reading_thread()
            && !live.rt.state.navigation.work.reading_users()
            && !live
                .rt
                .state
                .sidebar
                .as_ref()
                .is_some_and(|s| s.data.loading())
    });
    live.settle();
}

fn hit(live: &mut Live, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    live.rt.key(event.clone());
    live.rt.key_up(event);
    live.poll();
}

fn type_in(live: &mut Live, words: &str) {
    live.focus("message-draft");
    live.rt.paste(words);
    live.poll();
}

fn draft(live: &Live) -> String {
    live.rt.state.composer.draft_text().to_owned()
}

fn sends(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter(|r| r.starts_with("send_message "))
        .collect()
}

fn pick(live: &mut Live, part: &str) {
    live.click(&format!("work-part-{part}"));
    live.poll();
    until(live, |live| !live.rt.state.navigation.work.reading_thread());
    live.settle();
}

fn label(live: &Live, key: &str) -> (Option<String>, Option<String>) {
    let nodes = live.rt.accessibility_tree().nodes;
    let node = nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some(key))
        .expect(key);
    (
        node.1.label().map(str::to_owned),
        node.1.placeholder().map(str::to_owned),
    )
}

#[test]
fn it_shows_the_blocks_and_events_and_nothing_else() {
    let huddle = message(
        "h",
        "man",
        "08:00",
        "huddle",
        r#","payload":{"people":[],"startedAt":"2030-01-07T08:00:00Z","endedAt":null}"#,
    );
    let said_in_huddle = message(
        "in",
        "man",
        "08:01",
        "plain",
        r#","payload":{"text":"Said in the huddle","huddle":"h"}"#,
    );
    let mut answer = message(
        "ans",
        "man",
        "09:10",
        "answer",
        r#","payload":{"resolvesMessageId":"q","option":"Beta"}"#,
    );
    answer = answer.replace("\"redactedAt\":null", "\"redactedAt\":null,\"x\":1");
    let removed = plain("gone", "man", "09:20", "Never shown").replace(
        "\"redactedAt\":null",
        "\"redactedAt\":\"2030-01-07T09:21:00Z\"",
    );
    let rows = [
        huddle,
        said_in_huddle,
        plain("one", "man", "09:00", "First words"),
        plain("two", "man", "09:01", "Second words"),
        question("q", "09:05", true),
        answer,
        plain("mine", "u", "09:15", "My words"),
        removed,
    ];
    let (mut live, _profile) = page(&rows);
    open(&mut live, "/work/t");
    // The names come with the people, on a read of their own.
    let all = [
        "First words",
        "Maya Lin",
        "Second words",
        "Claude for Finn",
        "Which q?",
        "Maya went with Beta",
        "You",
        "My words",
        "This message was removed.",
        "chosen by Maya Lin",
    ];
    says(&mut live, &all);
    for gone in [
        "Said in the huddle",
        "Nothing said here yet.",
        "Never shown",
    ] {
        assert!(!live.shows(gone), "{gone}");
    }
    // The old page shows no spot, and its names lead nowhere.
    assert!(!live.shown().iter().any(|s| s.contains("on Spot")));
    assert!(live.rt.find("said-q-name").is_none());
    // Two messages of one block are not spaced as two paragraphs of one message are.
    let top = |live: &Live, key: &str| live.rt.find(key).expect(key).1;
    let step = top(&live, "body-two") - top(&live, "body-one");
    assert!(step < 30., "{step}");
}

#[test]
fn nothing_said_is_said_only_of_a_thread_that_was_read() {
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    says(&mut live, &["Nothing said here yet."]);
    assert!(live.shows("Reply") || live.rt.find("message-draft").is_some());

    let (mut live, _profile) = page(&[]);
    live.refuse("open_thread", "No such thread.");
    open(&mut live, "/work/t");
    until(&mut live, |live| {
        !live.rt.state.navigation.work.reading_thread()
    });
    assert!(!live.shows("Nothing said here yet.") && !live.shows("No such thread."));

    // A thread with only a huddle has an entry, which shows nothing.
    let huddle = message("h", "man", "08:00", "huddle", r#","payload":{"people":[]}"#);
    let (mut live, _profile) = page(&[huddle]);
    open(&mut live, "/work/t");
    until(&mut live, |live| {
        !live.rt.state.navigation.work.reading_thread()
    });
    assert!(!live.shows("Nothing said here yet."));
}

#[test]
fn a_question_is_answered_in_place() {
    let (mut live, _profile) = page(&[question("q", "09:05", false)]);
    open(&mut live, "/work/t");
    says(&mut live, &["Stuck", "Which q?", "Alpha", "Beta"]);
    live.refuse("send_message", "Too late.");
    live.click("opt-q-0");
    says(&mut live, &["Too late."]);
    live.answer("send_message", r#"={"ok":false,"problems":[{"code":"x"}]}"#);
    live.click("opt-q-1");
    says(&mut live, &["It did not send."]);

    let answered = message(
        "ans",
        "u",
        "09:10",
        "answer",
        r#","payload":{"resolvesMessageId":"q","option":"Beta"}"#,
    );
    live.answer("send_message", "{}");
    live.answer(
        "open_thread",
        &thread(&[question("q", "09:05", true), answered]),
    );
    live.click("opt-q-1");
    says(
        &mut live,
        &["Answered", "chosen by you", "You went with Beta"],
    );
    assert!(!live.shows("It did not send."));
    assert_eq!(
        sends(&live),
        [
            r#"send_message {"threadId":"th-t","answer":{"resolvesMessageId":"q","option":"Alpha"}}"#,
            r#"send_message {"threadId":"th-t","answer":{"resolvesMessageId":"q","option":"Beta"}}"#,
            r#"send_message {"threadId":"th-t","answer":{"resolvesMessageId":"q","option":"Beta"}}"#,
        ]
    );
}

#[test]
fn a_lost_answer_says_nothing_and_another_persons_answer_shows_when_it_is_read() {
    let (mut live, _profile) = page(&[question("q", "09:05", false)]);
    open(&mut live, "/work/t");
    says(&mut live, &["Stuck", "Alpha"]);
    live.answer("send_message", "@500 Error\nnot json");
    live.click("opt-q-0");
    until(&mut live, |live| {
        sends(live).len() == 1 && !live.rt.state.navigation.work.answering()
    });
    assert!(!live.shows("It did not send."));
    // Each press sends again while the question is open.
    live.click("opt-q-0");
    until(&mut live, |live| sends(live).len() == 2);

    let theirs = message(
        "ans",
        "bo",
        "09:10",
        "answer",
        r#","payload":{"resolvesMessageId":"q","option":"Beta"}"#,
    );
    live.answer(
        "open_thread",
        &thread(&[question("q", "09:05", true), theirs]),
    );
    live.rt.update(|s, _| s.changed("thread:th-t"));
    says(&mut live, &["Answered"]);
    live.click("opt-q-0");
    live.click("opt-q-1");
    until(&mut live, |live| !live.rt.state.navigation.work.answering());
    assert_eq!(sends(&live).len(), 2);
}

#[test]
fn opening_a_task_leaves_the_focus_where_it_was() {
    let (mut live, _profile) = page(&[]);
    let route = crate::route::Route::parse("/work/t");
    live.rt.update(|s, tx| {
        s.go(route, tx);
        // The answer is here before the page is first drawn.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !s.poll_work(tx) {
            assert!(std::time::Instant::now() < end, "never read");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
    live.rt.frame(1.);
    assert!(live.rt.find("work-part-a").is_some());
    assert_eq!(live.focused(), None);
}

#[test]
fn the_reply_box_asks_for_the_owner_and_sends_to_the_part() {
    let (mut live, _profile) = page(&[]);
    live.rt.update(|s, _| s.sync_sidebar());
    open(&mut live, "/work/t");
    // The owner's name comes with the people, on a read of its own.
    until(&mut live, |live| {
        label(live, "message-draft").1.as_deref() == Some("Tell Maya something, or @someone…")
    });
    assert_eq!(label(&live, "message-draft").0.as_deref(), Some("Reply"));
    live.focus("message-draft");
    live.rt.paste("@cl");
    live.poll();
    says(&mut live, &["Hand to", " hand off", " keep it"]);
    hit(&mut live, Key::Escape, Mods::default());

    let (mut live, _profile) = page(&[]);
    let nobody = task("t", "", &[]).replace(r#""ownerAgentId":"man","#, "");
    live.answer("open_task", &view(&nobody, ""));
    open(&mut live, "/work/t");
    until(&mut live, |live| {
        !live.rt.state.navigation.work.reading_users()
    });
    assert_eq!(
        label(&live, "message-draft").1.as_deref(),
        Some("Reply, or @someone…")
    );

    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    hit(&mut live, Key::Enter, Mods::default());
    assert!(sends(&live).is_empty());
    live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"x","message":"Nope."}]}"#,
    );
    type_in(&mut live, "  Hello there  ");
    live.click("send-message");
    until(&mut live, |live| live.shows("Nope."));
    assert_eq!(draft(&live), "  Hello there  ");

    live.answer("send_message", SENT);
    live.answer(
        "open_thread",
        &thread(&[plain("new", "u", "09:59", "Hello there")]),
    );
    live.focus("message-draft");
    hit(&mut live, Key::Enter, Mods::default());
    until(&mut live, |live| draft(live).is_empty());
    says(&mut live, &["Hello there"]);
    assert!(!live.shows("Nope."));
    let sent = sends(&live);
    assert!(
        sent.iter().all(|s| s.contains(r#""threadId":"th-t""#)),
        "{sent:?}"
    );
    assert!(
        sent.iter().all(|s| s.contains(r#""text":"Hello there""#)),
        "{sent:?}"
    );
}

#[test]
fn a_draft_stays_with_its_thread_and_the_conversations_page_keeps_its_own() {
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    type_in(&mut live, "for the whole task");
    pick(&mut live, "a");
    until(&mut live, |live| live.rt.find("message-draft").is_some());
    assert_eq!(draft(&live), "");
    type_in(&mut live, "for the part");
    live.click("crumb-task");
    live.poll();
    live.settle();
    assert_eq!(draft(&live), "for the whole task");

    // Its Conversations page is the same thread; another one is not.
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"other","computedTitle":"Other"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/other");
    live.settle();
    until(&mut live, |live| live.rt.find("message-draft").is_some());
    assert_eq!(draft(&live), "");
    type_in(&mut live, "elsewhere");
    live.answer("open_thread", &thread(&[]));
    open(&mut live, "/work/t");
    assert_eq!(draft(&live), "for the whole task");
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.settle();
    until(&mut live, |live| draft(live) == "elsewhere");
}

#[test]
fn a_send_on_its_way_stays_with_the_thread_it_was_written_for() {
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"x","message":"Nope."}]}"#,
    );
    type_in(&mut live, "Meant for the task");
    hit(&mut live, Key::Enter, Mods::default());
    // Not answered yet: nothing has worked the queue since the click.
    live.click("work-part-a");
    live.poll();
    live.settle();
    until(&mut live, |live| live.rt.state.deliveries.is_empty());
    assert!(!live.shows("Nope."), "said on another part");
    assert_eq!(draft(&live), "");
    let sent = sends(&live);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains(r#""threadId":"th-t""#), "{sent:?}");
    type_in(&mut live, "to the part");
    live.answer("send_message", &SENT.replace("th-t", "th-a"));
    hit(&mut live, Key::Enter, Mods::default());
    until(&mut live, |live| draft(live).is_empty());
    assert!(sends(&live)[1].contains(r#""threadId":"th-a""#));
}

#[test]
fn the_thread_is_read_again_when_it_changes() {
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    says(&mut live, &["Nothing said here yet."]);
    live.answer(
        "open_thread",
        &thread(&[plain("new", "man", "09:59", "Arrived")]),
    );
    live.rt.update(|s, _| s.changed("thread:th-t"));
    says(&mut live, &["Arrived"]);
}

#[test]
fn a_question_in_the_box_brings_it_to_the_middle_of_the_page() {
    let mut rows: Vec<String> = (10..40)
        .map(|n| plain(&format!("m{n}"), "man", &format!("08:{n}"), "Filler"))
        .collect();
    rows.push(question("q", "09:00", false));
    rows.extend((10..40).map(|n| plain(&format!("n{n}"), "man", &format!("09:{n}"), "After")));
    let (mut live, _profile) = page(&rows);
    live.rt.set_viewport((1440., 700.), 2.);
    open(&mut live, "/work/t");
    says(&mut live, &["Questions"]);
    let middle = |live: &Live| {
        let e = live
            .rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("question-q"))
            .unwrap();
        e.rect[1] + e.rect[3] / 2.
    };
    let settle = |live: &mut Live| {
        for _ in 0..200 {
            live.rt.frame(16.);
        }
    };
    assert!(middle(&live) > 700.);
    live.click("att-open-q");
    live.poll();
    settle(&mut live);
    assert_eq!(address(&live), "/work/t");
    let at = middle(&live);
    assert!((250. ..450.).contains(&at), "{at}");

    // Asked again for the same question, the old page stays where it is.
    live.rt.wheel(700., 300., 400.);
    settle(&mut live);
    let moved = middle(&live);
    live.click("att-open-q");
    live.poll();
    settle(&mut live);
    assert_eq!(middle(&live), moved);

    // More messages bring it back, as the old effect ran again.
    rows.push(plain("z", "man", "09:50", "Later"));
    live.answer("open_thread", &thread(&rows));
    live.rt.update(|s, _| s.changed("thread:th-t"));
    says(&mut live, &["Later"]);
    settle(&mut live);
    assert!((250. ..450.).contains(&middle(&live)), "{}", middle(&live));
}

#[test]
fn a_question_on_a_part_picks_it_and_a_hand_pick_forgets_it() {
    let (mut live, _profile) = page(&[question("q", "09:05", false)]);
    live.answer(
        "open_thread",
        &thread(&[question("q", "09:05", false)]).replace("th-t", "th-a"),
    );
    let part = task("a", r#","need":"input""#, &[]);
    live.answer("open_task", &view(&task("t", "", &[part]), ""));
    open(&mut live, "/work/t");
    says(&mut live, &["Questions"]);
    live.click("att-open-q");
    live.poll();
    live.settle();
    assert_eq!(address(&live), "/work/t?part=a");
    assert_eq!(
        live.rt.state.navigation.work.focused().as_deref(),
        Some("q")
    );
    live.click("crumb-task");
    live.poll();
    assert_eq!(live.rt.state.navigation.work.focused(), None);
}

#[test]
fn a_review_is_opened_in_its_conversation() {
    let review = message(
        "r",
        "man",
        "09:05",
        "review",
        r#","payload":{"title":"The new page","taskId":"t","parts":[]}"#,
    );
    let (mut live, _profile) = page(&[review]);
    open(&mut live, "/work/t");
    says(&mut live, &["The new page", "Look at it"]);
    live.click("open-request-r");
    live.poll();
    assert_eq!(address(&live), "/conversations/th-t?review=r");
}

#[test]
fn tab_goes_down_the_conversation_into_the_reply_box() {
    let (mut live, _profile) = page(&[question("q", "09:00", false)]);
    open(&mut live, "/work/t?part=a");
    let mut keys = Vec::new();
    for _ in 0..60 {
        hit(&mut live, Key::Tab, Mods::default());
        let Some(key) = live.focused() else { continue };
        keys.push(key.clone());
        if key == "message-draft" {
            break;
        }
    }
    let link = keys.iter().position(|k| k == "task-conversation");
    assert_eq!(
        &keys[link.expect("the link")..],
        ["task-conversation", "opt-q-0", "opt-q-1", "message-draft"]
    );
}

#[test]
fn leaving_a_task_for_another_screen_never_leaks_refusal_to_conversations() {
    let (mut live, _profile) = page(&[]);
    // Load a conversation first so `self.reader` stays loaded underneath.
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"c1","computedTitle":"Chat"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/c1");
    until(&mut live, |live| live.rt.state.reader.can_compose());
    live.settle();

    // Open a task, send a reply that will be refused, then leave for People before it answers.
    live.answer("open_thread", &thread(&[]));
    open(&mut live, "/work/t");
    live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"x","message":"Task refusal"}]}"#,
    );
    type_in(&mut live, "Task reply");
    hit(&mut live, Key::Enter, Mods::default());
    go(&mut live, "/people/man");
    live.settle();
    until(&mut live, |live| live.rt.state.deliveries.is_empty());

    // The refusal for th-t must NOT have been written onto c1 in `self.reader`.
    assert!(
        live.rt.state.reader.problem.is_none(),
        "leaked onto reader: {:?}",
        live.rt.state.reader.problem
    );
}

#[test]
fn show_conversation_does_not_steal_composer_while_on_you_or_work() {
    let (mut live, _profile) = page(&[]);
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"c1","computedTitle":"Chat"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/c1");
    until(&mut live, |live| live.rt.state.reader.can_compose());
    live.settle();

    // Open a task and type into its reply box.
    live.answer("open_thread", &thread(&[]));
    open(&mut live, "/work/t");
    type_in(&mut live, "Half typed on task");
    let before_range = live.rt.state.composer.edit_range();

    // If `reader` receives an update while on the task page, the task composer stays untouched.
    live.rt.update(|s, _| {
        s.arrive(r#"{"thread":{"id":"c1","computedTitle":"Chat"},"messages":[]}"#);
    });
    assert_eq!(draft(&live), "Half typed on task");
    assert_eq!(live.rt.state.composer.edit_range(), before_range);
    assert_eq!(
        live.rt.state.composer.scope().map(|s| s.thread.as_str()),
        Some("th-t")
    );
}

#[test]
fn proposal_in_task_thread_renders_plain_text_not_proposed_change() {
    let proposal = message(
        "p",
        "man",
        "09:00",
        "plain",
        r#","payload":{"text":"Please **check** this","change":{"from":"old","to":"new"}}"#,
    );
    let (mut live, _profile) = page(&[proposal]);
    open(&mut live, "/work/t");
    says(&mut live, &["Please check this"]);
    assert!(!live.shows("Proposed change"));
    assert!(!live.shows("Apply change"));
}

#[test]
fn review_card_matches_old_width_and_wraps_button_beside_long_note() {
    let review = message(
        "r1",
        "run",
        "09:00",
        "review",
        r#","payload":{"title":"Trial-end explainer","taskId":"t","parts":[]}"#,
    )
    .replace(
        r#""resolvedAt":null"#,
        r#""resolvedAt":"2030-01-07T09:10:00Z""#,
    );
    let verdict = message(
        "v1",
        "u",
        "09:10",
        "verdict",
        r#","payload":{"resolvesMessageId":"r1","decision":"reject","note":"Wrong direction. Customers need the warning in the email, not only on this page — most never open the page before the charge."}"#,
    );
    let (mut live, _profile) = page(&[review, verdict]);
    open(&mut live, "/work/t");
    says(&mut live, &["Trial-end explainer", "Rejected"]);
    let rect = |key: &str| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .expect(key)
            .rect
    };
    let card = rect("review-r1");
    let reply = rect("task-reply");
    // Right edge of review card aligns with right edge of task-reply (720px column).
    assert!(
        ((card[0] + card[2]) - (reply[0] + reply[2])).abs() < 2.0,
        "review right={} vs reply right={}",
        card[0] + card[2],
        reply[0] + reply[2]
    );
    // Look at it wraps to two lines beside the long rejection note, as in the old app.
    let look = rect("open-request-r1");
    assert!(
        look[3] > 40.0,
        "Look at it should wrap to 2 lines: {look:?}"
    );
}

#[test]
fn text_selection_runs_across_messages_on_the_task_page() {
    let rows = [
        plain("m1", "man", "09:00", "First message words"),
        plain("m2", "u", "09:10", "Second message words"),
    ];
    let (mut live, _profile) = page(&rows);
    open(&mut live, "/work/t");
    says(&mut live, &["First message words", "Second message words"]);
    let rect = |words: &str| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.text.as_deref() == Some(words))
            .expect(words)
            .rect
    };
    let first = rect("First message words");
    let last = rect("Second message words");
    live.rt
        .pointer_down(first[0] + 1., first[1] + first[3] / 2.);
    live.rt
        .pointer_move(last[0] + last[2] - 1., last[1] + last[3] / 2.);
    live.rt
        .pointer_up(last[0] + last[2] - 1., last[1] + last[3] / 2.);
    live.rt.frame(1.);
    let copied = live.rt.selected_text().unwrap_or_default();
    assert!(
        copied.contains("First message words") && copied.contains("Second message words"),
        "expected cross-message selection, got: {copied:?}"
    );
}

#[test]
fn conversation_live_refreshes_preserve_task_typing_caret_picker_and_focus() {
    let (mut live, _profile) = page(&[]);
    live.rt.update(|s, _| s.sync_sidebar());
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"c1","computedTitle":"Chat"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/c1");
    until(&mut live, |live| live.rt.state.reader.can_compose());
    live.settle();

    live.answer("open_thread", &thread(&[]));
    open(&mut live, "/work/t");
    type_in(&mut live, "Ask @cl");
    says(&mut live, &["Hand to"]);
    let caret = live.rt.state.composer.edit_range();
    assert_eq!(live.focused().as_deref(), Some("message-draft"));

    // Live events for the earlier conversation + tasks + users + direct `arrive` must not disturb the task box.
    live.rt.update(|s, _| {
        s.changed("thread:c1");
        s.changed("tasks");
        s.changed("users");
        s.arrive(r#"{"thread":{"id":"c1","computedTitle":"Chat"},"messages":[]}"#);
    });
    live.poll();
    assert_eq!(draft(&live), "Ask @cl");
    assert_eq!(live.rt.state.composer.edit_range(), caret);
    assert!(live.shows("Hand to"));
    assert_eq!(live.focused().as_deref(), Some("message-draft"));
    assert_eq!(
        live.rt.state.composer.scope().map(|s| s.thread.as_str()),
        Some("th-t")
    );
}

#[test]
fn other_screens_and_overlays_never_lose_their_box_to_work() {
    let (mut live, _profile) = page(&[]);
    live.rt.update(|s, _| s.sync_sidebar());
    open(&mut live, "/work/t");

    // 1. `/conversations/new`: keeps its own Target::New box and Bring in picker.
    go(&mut live, "/conversations/new");
    until(&mut live, |live| live.shows("New conversation"));
    type_in(&mut live, "Hello @cl");
    assert!(live.rt.state.composer.starts());
    assert_eq!(draft(&live), "Hello @cl");
    assert!(live.rt.state.navigation.work.reply_thread().is_none());

    // 2. A document's conversation keeps its own thread box.
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"doc-th","computedTitle":"Doc thread","hostKind":"document","hostId":"d1"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/doc-th");
    until(&mut live, |live| live.rt.state.reader.can_compose());
    type_in(&mut live, "Doc note");
    assert_eq!(
        live.rt.state.composer.scope().map(|s| s.thread.as_str()),
        Some("doc-th")
    );

    // 3. `You` (`/people/me`): `box_page()` is None, and a late conversation load does not steal focus.
    go(&mut live, "/people/me");
    live.poll();
    assert!(live.rt.state.box_page().is_none());

    // 4. `Find` over a task page: `box_page()` is None while Find is active, and restores on close.
    live.answer("open_thread", &thread(&[]));
    open(&mut live, "/work/t");
    assert!(live.rt.state.box_page().is_some());
    live.rt.update(|s, tx| s.show_find(tx));
    live.poll();
    assert!(live.rt.state.box_page().is_none());
    live.rt.update(|s, tx| s.close_find(tx));
    live.poll();
    assert!(live.rt.state.box_page().is_some());

    // 5. `?app=` pane beside a task keeps `box_page()` on the task, while Person/Team clear it.
    go(&mut live, "/work/t?app=doc");
    live.poll();
    assert!(live.rt.state.box_page().is_some());
    go(&mut live, "/teams/Product");
    live.poll();
    assert!(live.rt.state.box_page().is_none());
}

#[test]
fn part_switch_saves_unsaved_edit_drops_ime_and_handles_in_flight_sends() {
    let (mut live, profile) = page(&[]);
    open(&mut live, "/work/t");
    // Unsaved text mutated directly (without `typed_in_box`) is saved before switching parts.
    live.rt.update(|s, _| {
        *s.composer.edit_mut() = rune::TextEdit::new("Unsaved directly");
    });
    pick(&mut live, "a");
    let scope_t = live.rt.state.status.as_ref().unwrap().scope("th-t");
    assert_eq!(
        scope_t.load(profile.path()).unwrap().unwrap().text,
        "Unsaved directly"
    );

    // 1. Navigating to another part mid-IME (without blurring) drops preedit and keeps the committed draft.
    live.click("crumb-task");
    live.poll();
    live.settle();
    assert_eq!(draft(&live), "Unsaved directly");
    live.focus("message-draft");
    live.rt
        .ime(rune::Ime::Preedit("ni".into(), Some((2, 2)), Vec::new()));
    live.rt.frame(1.);
    assert!(live.rt.state.composer.edit_mut().is_composing());
    go(&mut live, "/work/t?part=a");
    live.poll();
    live.settle();
    assert!(!live.rt.state.composer.edit_mut().is_composing());
    assert_eq!(draft(&live), "");
    assert_eq!(
        scope_t.load(profile.path()).unwrap().unwrap().text,
        "Unsaved directly"
    );

    // 2. Clicking another part mid-IME blurs the field first, committing the preedit to `th-t`'s draft
    // (as a browser does) without leaking it into `th-a`.
    live.click("crumb-task");
    live.poll();
    live.settle();
    live.focus("message-draft");
    live.rt
        .ime(rune::Ime::Preedit("ni".into(), Some((2, 2)), Vec::new()));
    live.rt.frame(1.);
    assert!(live.rt.state.composer.edit_mut().is_composing());
    pick(&mut live, "a");
    assert!(!live.rt.state.composer.edit_mut().is_composing());
    assert_eq!(draft(&live), "");
    assert_eq!(
        scope_t.load(profile.path()).unwrap().unwrap().text,
        "Unsaved directlyni"
    );

    // In-flight send to `th-t` that finishes after clicking `also in Conversations` settles there.
    live.click("crumb-task");
    live.poll();
    live.settle();
    live.answer("send_message", SENT);
    live.answer(
        "open_thread",
        &thread(&[plain("new", "u", "09:59", "Unsaved directlyni")]),
    );
    live.focus("message-draft");
    hit(&mut live, Key::Enter, Mods::default());
    // Move to Conversations for the same thread before the delivery runs.
    live.click("task-conversation");
    live.poll();
    assert_eq!(address(&live), "/conversations/th-t");
    until(&mut live, |live| live.rt.state.deliveries.is_empty());
    says(&mut live, &["Unsaved directlyni"]);
    assert_eq!(draft(&live), "");
}

#[test]
fn in_flight_send_across_shared_thread_part_and_other_task() {
    // 1. Root `t` and part `a` share thread `th-t`: send on `t`, pick `a`, send finishes cleanly.
    let (mut live, _profile) = page(&[]);
    let shared_part = task("a", "", &[]).replace(r#""threadId":"th-a""#, r#""threadId":"th-t""#);
    live.answer("open_task", &view(&task("t", "", &[shared_part]), ""));
    open(&mut live, "/work/t");
    live.answer("send_message", SENT);
    live.answer(
        "open_thread",
        &thread(&[plain("new", "u", "09:59", "Shared send")]),
    );
    type_in(&mut live, "Shared send");
    hit(&mut live, Key::Enter, Mods::default());
    pick(&mut live, "a");
    until(&mut live, |live| live.rt.state.deliveries.is_empty());
    says(&mut live, &["Shared send"]);
    assert_eq!(draft(&live), "");

    // 2. Send on `t` refused after opening a different task `t2`: refusal never leaks to `t2`.
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"x","message":"Stale refusal"}]}"#,
    );
    type_in(&mut live, "To first task");
    hit(&mut live, Key::Enter, Mods::default());
    live.answer("open_task", &view(&task("t2", "", &[]), ""));
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"th-t2","computedTitle":"Second"},"messages":[]}"#,
    );
    open(&mut live, "/work/t2");
    until(&mut live, |live| live.rt.state.deliveries.is_empty());
    assert!(!live.shows("Stale refusal"));
    assert_eq!(draft(&live), "");
}

#[cfg(target_os = "macos")]
#[test]
fn recording_stops_on_part_switch_and_back_to_same_thread_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let (mut live, profile) = page(&[]);
    live.rt.state.reader.wake = Some(std::sync::Arc::new(|| {}));
    let helper = profile.path().join("hold.sh");
    std::fs::write(&helper, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Open conversation `th-t` first so `reader` stays loaded underneath for `uncover`.
    live.answer("open_thread", &thread(&[]));
    go(&mut live, "/conversations/th-t");
    until(&mut live, |live| live.rt.state.reader.can_compose());
    live.settle();

    // Open task `t` (same thread `th-t`), start recording, switch part -> stops recording.
    open(&mut live, "/work/t");
    live.rt.update(|s, _| {
        s.composer.set_test_helper(helper.clone());
    });
    live.poll();
    live.click("dictate");
    live.poll();
    assert!(live.rt.state.composer.recording());
    pick(&mut live, "a");
    assert!(!live.rt.state.composer.recording());

    // Return to root `t`, start recording again, press Back to `/conversations/th-t` -> stops recording.
    live.click("crumb-task");
    live.poll();
    live.settle();
    live.rt.update(|s, _| {
        s.composer.set_test_helper(helper.clone());
    });
    live.poll();
    live.click("dictate");
    live.poll();
    assert!(live.rt.state.composer.recording());
    // Go back twice (crumb pushed `/work/t`, then part `a`, then `/work/t` -> navigate directly back to loaded conversation via `uncover`).
    live.rt.update(|s, tx| {
        while s.navigation.destination == crate::navigation::Destination::Work && s.back(tx) {}
    });
    live.poll();
    assert_eq!(address(&live), "/conversations/th-t");
    assert!(!live.rt.state.composer.recording());
}

#[test]
fn lost_send_shows_retry_discard_and_answer_without_response_and_double_click() {
    // 1. Lost send shows Retry/Discard only on its part, and Retry recovers & restores focus.
    let (mut live, _profile) = page(&[]);
    open(&mut live, "/work/t");
    live.fail("send_message");
    live.fail("read_message");
    type_in(&mut live, "May have landed");
    hit(&mut live, Key::Enter, Mods::default());
    until(&mut live, |live| {
        live.rt.find("retry-message").is_some() && live.rt.find("discard-message").is_some()
    });
    assert!(live.shows("Delivery unknown. Your message may already have been sent."));
    // Another part does NOT show it.
    pick(&mut live, "a");
    assert!(live.rt.find("retry-message").is_none());
    // Back on root `t`, Retry succeeds and restores focus to `message-draft`.
    live.click("crumb-task");
    live.poll();
    until(&mut live, |live| live.rt.find("retry-message").is_some());
    live.answer("send_message", SENT);
    live.answer(
        "open_thread",
        &thread(&[plain("new", "u", "09:59", "May have landed")]),
    );
    live.click("retry-message");
    until(&mut live, |live| live.rt.state.deliveries.is_empty());
    says(&mut live, &["May have landed"]);
    assert_eq!(live.focused().as_deref(), Some("message-draft"));

    // 2. Answer with no JSON response (`call` without answer) says nothing; double click sends twice.
    let (mut live, _profile) = page(&[question("q", "09:05", false)]);
    open(&mut live, "/work/t");
    says(&mut live, &["Which q?"]);
    live.answer("send_message", "@500 Error\n<html>down</html>");
    live.click("opt-q-0");
    live.click("opt-q-0");
    until(&mut live, |live| {
        !live.rt.state.navigation.work.answering() && sends(live).len() == 2
    });
    assert_eq!(sends(&live).len(), 2);
    assert!(!live.shows("It did not send.") && !live.shows("Workspace unavailable."));
}

#[test]
fn focus_handles_on_screen_short_tall_pending_and_back_forward() {
    // 1. Very short page: clicking question keeps scroll at top without error.
    let (mut live, _profile) = page(&[question("q", "09:05", false)]);
    live.rt.set_viewport((1440., 900.), 2.);
    open(&mut live, "/work/t");
    says(&mut live, &["Questions", "Which q?"]);
    live.click("att-open-q");
    live.poll();
    for _ in 0..20 {
        live.rt.frame(16.);
    }
    assert!(live.rt.find("question-q").is_some());
    // Focus stays off `message-draft` after clicking a question in the box.
    assert_ne!(live.focused().as_deref(), Some("message-draft"));

    // 2. Card taller than the window: its vertical midpoint aligns with viewport midpoint.
    let tall_text = (0..30)
        .map(|i| format!("Line {i} explaining this option in great detail so the card is tall."))
        .collect::<Vec<_>>()
        .join("\\n\\n");
    let tall_q = message(
        "q",
        "run",
        "09:00",
        "questionnaire",
        &format!(
            r#","payload":{{"title":"Tall question?","question":"{tall_text}","options":["A","B"],"taskId":"t"}}"#
        ),
    );
    let mut rows: Vec<String> = (10..30)
        .map(|n| plain(&format!("m{n}"), "man", &format!("08:{n}"), "Before"))
        .collect();
    rows.push(tall_q);
    rows.extend((10..30).map(|n| plain(&format!("n{n}"), "man", &format!("09:{n}"), "After")));
    let (mut live, _profile) = page(&rows);
    live.rt.set_viewport((1440., 500.), 2.);
    open(&mut live, "/work/t");
    says(&mut live, &["Questions", "Tall question?"]);
    live.click("att-open-q");
    live.poll();
    for _ in 0..50 {
        live.rt.frame(16.);
    }
    let card = live
        .rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("question-q"))
        .unwrap()
        .rect;
    let scroll = live
        .rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("detail-scroll"))
        .unwrap()
        .rect;
    assert!(
        card[3] > scroll[3],
        "card must be taller than viewport: {card:?} vs {scroll:?}"
    );
    let card_mid = card[1] + card[3] / 2.;
    let view_mid = scroll[1] + scroll[3] / 2.;
    assert!(
        (card_mid - view_mid).abs() < 4.0,
        "tall card midpoint ({card_mid}) should align with viewport midpoint ({view_mid})"
    );

    // 3. Question in another part + Back/Forward preserves focus and re-centers on Forward.
    let mut part_rows: Vec<String> = (10..35)
        .map(|n| plain(&format!("p{n}"), "man", &format!("08:{n}"), "Part filler"))
        .collect();
    part_rows.push(question("qa", "09:00", false).replace(r#""taskId":"t""#, r#""taskId":"a""#));
    part_rows
        .extend((10..35).map(|n| plain(&format!("r{n}"), "man", &format!("09:{n}"), "Part after")));
    let (mut live, _profile) = page(&[]);
    live.rt.set_viewport((1440., 600.), 2.);
    let part = task("a", r#","need":"input""#, &[]);
    live.answer("open_task", &view(&task("t", "", &[part]), ""));
    live.answer("open_thread", &thread(&part_rows).replace("th-t", "th-a"));
    open(&mut live, "/work/t");
    says(&mut live, &["Questions"]);
    live.click("att-open-qa");
    live.poll();
    until(&mut live, |live| {
        !live.rt.state.navigation.work.reading_thread() && live.rt.find("question-qa").is_some()
    });
    for _ in 0..50 {
        live.rt.frame(16.);
    }
    let mid_of = |live: &Live| {
        let c = live
            .rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("question-qa"))
            .unwrap()
            .rect;
        let s = live
            .rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("detail-scroll"))
            .unwrap()
            .rect;
        ((c[1] + c[3] / 2.) - (s[1] + s[3] / 2.)).abs()
    };
    assert!(mid_of(&live) < 40., "centered on pick: {}", mid_of(&live));
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/work/t");
    live.rt.update(|s, tx| assert!(s.forward(tx)));
    live.poll();
    until(&mut live, |live| {
        !live.rt.state.navigation.work.reading_thread() && live.rt.find("question-qa").is_some()
    });
    for _ in 0..50 {
        live.rt.frame(16.);
    }
    assert!(
        mid_of(&live) < 40.,
        "re-centered on Forward: {}",
        mid_of(&live)
    );
}

#[test]
fn rows_cover_run_first_name_grouping_redacted_answer_apps_and_links() {
    let rev = message(
        "r1",
        "man",
        "08:00",
        "review",
        r#","payload":{"title":"Pricing page","taskId":"t","parts":[]}"#,
    );
    // Run user "Claude for Finn" -> first name in task events is "Claude" (split(" ")[0]).
    let approved = message(
        "v1",
        "run",
        "08:01",
        "verdict",
        r#","payload":{"resolvesMessageId":"r1","decision":"approve"}"#,
    );
    let rejected_missing = message(
        "v2",
        "run",
        "08:02",
        "verdict",
        r#","payload":{"resolvesMessageId":"missing","decision":"reject"}"#,
    );
    let text_ans = message(
        "a1",
        "run",
        "08:03",
        "answer",
        r#","payload":{"resolvesMessageId":"q0","text":"Ship now"}"#,
    );
    let redacted_ans = message(
        "a2",
        "man",
        "08:04",
        "answer",
        r#","payload":{"redacted":true}"#,
    );
    // Grouping: m1 (09:00) and m2 (09:04) share one block; m3 (09:10) starts a second block.
    let m1 = plain("m1", "man", "09:00", "Link to [Maya](/people/man)");
    let m2 = plain("m2", "man", "09:04", "Grouped four minutes later");
    let m3 = plain("m3", "man", "09:10", "Separate six minutes later");
    let app_msg = message(
        "app1",
        "man",
        "09:20",
        "plain",
        r#","payload":{"format":"html","text":"<title>Estimator</title><meta name=\"description\" content=\"Quick math\">"}"#,
    );
    let rows = [
        rev,
        approved,
        rejected_missing,
        text_ans,
        redacted_ans,
        m1,
        m2,
        m3,
        app_msg,
    ];
    let (mut live, _profile) = page(&rows);
    open(&mut live, "/work/t");
    says(&mut live, &["Estimator", "Open beside →"]);
    for expected in [
        "Claude approved Pricing page",
        "Claude rejected the review",
        "Claude answered: Ship now",
        "This message was removed.",
        "Grouped four minutes later",
        "Separate six minutes later",
    ] {
        assert!(live.shows(expected), "{expected}: {:?}", live.shown());
    }
    // Grouping check: m1 and m2 share `said-m1` (no `said-m2`); m3 gets `said-m3`.
    assert!(live.rt.find("said-m1").is_some());
    assert!(live.rt.find("said-m2").is_none());
    assert!(live.rt.find("said-m3").is_some());

    // Clicking the HTML AppCard opens it beside the task (`?app=`).
    live.click("detail-app1");
    live.poll();
    assert!(
        address(&live).contains("?app="),
        "expected ?app= pane, got {}",
        address(&live)
    );
}
