//! The comments of a document through the real screen (document.spec.ts): in the margin, open,
//! replied to, hidden, resolved, and handed off as a task.

use crate::knowledge::page_tests::{answers, body, go, loaded, sent, with, writes};
use crate::navigation::refresh_tests::Live;
use crate::work::tests::until;
use serde_json::Value;

const FIRST: &str = "Trials run 14 days.";
const SECOND: &str = "Most cancellations happen on day 13.";
const BODY: &str = "Trials run 14 days.\n\nMost cancellations happen on day 13.";

const USERS: &str = r#"[{"id":"man","name":"Mia Lane","kind":"human"},{"id":"builder","name":"Builder","kind":"agent"}]"#;

fn message(id: &str, pin: &str, words: &str, says: &str, more: &str) -> String {
    let start = BODY.find(words).unwrap_or(0);
    let end = start + words.len();
    format!(
        r#"{{"id":"{id}","type":"plain","senderId":"man","createdAt":"2026-09-01T10:00:{id:0>2}Z"{more},"payload":{{"text":"{says}","anchor":{{"id":"{pin}","part":"d1","label":"{words}","spot":{{"kind":"range","start":{start},"end":{end}}}}}}}}}"#
    )
}

fn thread(messages: &[String]) -> String {
    format!(r#"{{"messages":[{}]}}"#, messages.join(","))
}

/// The page of a document with `messages` in its thread, once everything is read and placed.
fn open_with(messages: &[String]) -> Live {
    open_handed(messages, "[]")
}

fn open_handed(messages: &[String], tasks: &str) -> Live {
    open_document(messages, tasks, &with(&[("body", BODY)]))
}

fn open_document(messages: &[String], tasks: &str, document: &str) -> Live {
    open_at(messages, tasks, document, "/knowledge/d1", None)
}

fn open_at(
    messages: &[String],
    tasks: &str,
    document: &str,
    path: &str,
    width: Option<f32>,
) -> Live {
    let mut live = Live::new();
    if let Some(width) = width {
        live.rt.set_viewport((width, 800.), 1.);
    }
    live.answer(
        "open_user",
        r#"{"user":{"id":"man","kind":"human"},"follows":[]}"#,
    );
    live.answer("search_users", USERS);
    live.answer("search_documents", "[]");
    live.answer("open_document", document);
    live.answer("search_threads", r#"[{"id":"th"}]"#);
    live.answer("open_thread", &thread(messages));
    live.answer("search_tasks", tasks);
    go(&mut live, path);
    until(&mut live, |live| {
        live.shows("Hide comments")
            || has(live, "document-comments")
            || messages.is_empty() && live.shows("🤔 Pricing")
    });
    loaded(&mut live);
    settle(&mut live);
    live
}

fn two() -> Vec<String> {
    vec![
        message("1", "c1", FIRST, "Still 14?", ""),
        message("2", "c2", SECOND, "Source?", ""),
    ]
}

fn route(live: &Live) -> String {
    live.rt
        .state
        .navigation
        .places
        .history
        .current()
        .to_string()
}

/// Lets the layout be read and the cards drawn where it says.
fn settle(live: &mut Live) {
    for _ in 0..4 {
        live.work();
        live.poll_after(0.1);
    }
}

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn rect(live: &Live, key: &str) -> [f32; 4] {
    let elements = live.rt.elements();
    let found = elements
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    found
        .unwrap_or_else(|| panic!("{key}: {:?}", live.shown()))
        .rect
}

fn line(live: &Live, words: &str) -> [f32; 4] {
    let elements = live.rt.elements();
    let found = elements.iter().find(|e| e.text.as_deref() == Some(words));
    found
        .unwrap_or_else(|| panic!("{words}: {:?}", live.shown()))
        .rect
}

fn click(live: &mut Live, key: &str) {
    live.click(key);
    settle(live);
}

fn press(live: &mut Live, x: f32, y: f32) {
    live.rt.pointer_down(x, y);
    live.rt.pointer_up(x, y);
    settle(live);
}

#[test]
fn each_comment_waits_level_with_its_line_and_never_on_top_of_another() {
    let mut live = open_with(&two());
    for words in ["You: Still 14?", "You: Source?"] {
        assert!(live.shows(words), "{:?}", live.shown());
    }
    let (first, second) = (rect(&live, "comment-c1"), rect(&live, "comment-c2"));
    assert!(
        (first[1] - (line(&live, FIRST)[1] - 3.)).abs() < 4.,
        "{first:?}"
    );
    assert!(
        second[1] >= first[1] + first[3] + 8. - 0.5,
        "{first:?} {second:?}"
    );
    assert_eq!(first[2], 272.);
    live.click("open-comment-c1");
    let first = rect(&live, "comment-c1");
    assert!((rect(&live, "comment-c2")[1] - first[1] - first[3] - 8.).abs() < 0.5);
}

#[test]
fn a_comment_whose_text_is_gone_stands_at_the_top() {
    let mut messages = two();
    messages[1] = messages[1].replace(SECOND, "No longer there.");
    let live = open_with(&messages);
    let (kept, gone) = (rect(&live, "comment-c1"), rect(&live, "comment-c2"));
    // It wants the top of the text, which is just under the first card's line.
    assert!(
        (gone[1] - (kept[1] + kept[3] + 8.)).abs() < 0.5,
        "{kept:?} {gone:?}"
    );
}

#[test]
fn a_summary_or_its_underlined_words_open_the_comment_and_a_press_on_the_page_sends_it_back() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    for words in [
        "Also in Conversations",
        "✓ Resolve",
        "×",
        "Still 14?",
        "You: Source?",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    // A press outside the page leaves it open.
    press(&mut live, 2., 2.);
    assert!(live.shows("✓ Resolve"));
    let title = line(&live, "🤔 Pricing");
    press(&mut live, title[0] + 4., title[1] + 4.);
    assert!(!live.shows("✓ Resolve"), "{:?}", live.shown());

    let words = line(&live, SECOND);
    press(&mut live, words[0] + 20., words[1] + words[3] / 2.);
    assert!(live.shows("✓ Resolve") && live.shows("Source?"));
    click(&mut live, "comment-close");
    assert!(!live.shows("✓ Resolve"));
}

#[test]
fn hide_takes_the_comments_away_and_show_brings_them_back() {
    let mut live = open_with(&two());
    click(&mut live, "document-comments");
    assert!(live.shows("Show comments") && !has(&live, "open-comment-c1"));
    click(&mut live, "document-comments");
    assert!(live.shows("Hide comments") && has(&live, "open-comment-c1"));
}

#[test]
fn a_reply_goes_with_what_its_comment_covers_and_the_comment_stays_open() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c2");
    assert!(!live.shows("⌘↵ to send"), "one line until used");
    live.focus("comment-reply");
    settle(&mut live);
    assert!(live.shows("⌘↵ to send"));
    live.write("Found it");
    settle(&mut live);
    live.answer("send_message", r#"{"message":{"id":"m3"}}"#);
    let mut messages = two();
    messages.push(message("3", "c2", SECOND, "Found it", ""));
    live.answer("open_thread", &thread(&messages));
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    settle(&mut live);
    assert!(live.shows("✓ Resolve"), "{:?}", live.shown());
    assert!(live.shows("⌘↵ to send"), "{:?}", live.shown());
    assert_eq!(live.focused().as_deref(), Some("comment-reply"));
    live.write("Next");
    settle(&mut live);
    assert!(live.shows("Next") && !live.shows("Found itNext"));
    let all = live.sent();
    let written = body(sent(&all, "send_message")[0]);
    let anchor = written.get("anchor").unwrap();
    assert_eq!(written.get("threadId").unwrap().as_str(), Some("th"));
    assert_eq!(written.get("text").unwrap().as_str(), Some("Found it"));
    assert_eq!(anchor.get("id").unwrap().as_str(), Some("c2"));
    assert_eq!(anchor.get("part").unwrap().as_str(), Some("d1"));
    assert_eq!(anchor.get("label").unwrap().as_str(), Some(SECOND));
    let spot = anchor.get("spot").unwrap();
    let number = |key: &str| spot.get(key).and_then(Value::as_u64);
    let start = BODY.find(SECOND).unwrap() as u64;
    assert_eq!(number("start"), Some(start));
    assert_eq!(number("end"), Some(start + SECOND.len() as u64));
    assert!(writes(&all).is_empty(), "nothing to save");
}

#[test]
fn words_that_did_not_go_stay_in_the_box_and_the_page_says_why() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Yes");
    settle(&mut live);
    live.refuse("send_message", "That thread is closed.");
    // `⌘↵` sends as `Reply` does.
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    until(&mut live, |live| live.shows("That thread is closed."));
    assert!(live.shows("Yes"), "{:?}", live.shown());
}

#[test]
fn resolving_hides_the_comment_and_undo_brings_it_back() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.answer("adjust_thread", r#"{}"#);
    let mut done = two();
    done[0] = message(
        "1",
        "c1",
        FIRST,
        "Still 14?",
        r#","resolvedAt":"2026-09-01T11:00:00Z""#,
    );
    live.answer("open_thread", &thread(&done));
    click(&mut live, "comment-resolve");
    until(&mut live, |live| {
        live.shows("Resolved. The thread stays in Conversations.") && !has(live, "comment-c1")
    });
    live.answer("open_thread", &thread(&two()));
    click(&mut live, "comment-undo");
    until(&mut live, |live| has(live, "comment-c1"));
    assert!(!live.shows("Undo"));
    let all = live.sent();
    let asked: Vec<_> = sent(&all, "adjust_thread")
        .into_iter()
        .map(|r| {
            let message = body(r).get("message").cloned().unwrap();
            let id = message.get("id").and_then(Value::as_str).map(str::to_owned);
            (
                id.unwrap(),
                message.get("resolved").and_then(Value::as_bool),
            )
        })
        .collect();
    assert_eq!(asked, [("1".into(), Some(true)), ("1".into(), Some(false))]);
}

#[test]
fn a_task_handed_off_shows_in_its_comment_and_opens() {
    let refs = r#"@Builder meter seats","refs":[{"kind":"mention","identityId":"builder","sourceText":"@Builder"}],"x":""#;
    let messages = vec![message("1", "c1", FIRST, refs, "")];
    let mut live = open_handed(
        &messages,
        r#"[{"id":"t1","title":"Meter seats per team","ownerAgentId":"builder","state":"accepted","createdAt":"2026-09-01T10:05:00Z","parentTaskId":null}]"#,
    );
    click(&mut live, "open-comment-c1");
    until(&mut live, |live| live.shows("Meter seats per team"));
    assert!(live.shows("Builder · Queued"), "{:?}", live.shown());
    live.click("comment-task-t1");
    assert_eq!(route(&live), "/work/t1");
}

#[test]
fn also_in_conversations_opens_the_documents_thread() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.click("comment-also");
    assert_eq!(route(&live), "/conversations/th");
}

#[test]
fn a_comments_words_are_followed_while_the_text_is_written() {
    let mut live = open_with(&two());
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let before = rect(&live, "comment-c2")[1];
    let words = line(&live, FIRST);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    for _ in 0..3 {
        live.rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        live.write("x");
    }
    settle(&mut live);
    let after = rect(&live, "comment-c2")[1];
    assert!(after > before + 30., "{before} {after}");
    assert!((after - (line(&live, SECOND)[1] - 3.)).abs() < 4.);
}

#[test]
fn what_is_being_typed_stays_while_the_thread_says_something_new() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Half a");
    settle(&mut live);
    let mut messages = two();
    messages.push(message("3", "c1", FIRST, "Meanwhile", ""));
    live.answer("open_thread", &thread(&messages));
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("thread:th"));
    until(&mut live, |live| live.shows("Meanwhile"));
    live.write(" reply");
    settle(&mut live);
    assert!(live.shows("Half a reply"), "{:?}", live.shown());
}

#[test]
fn the_text_is_saved_before_a_reply_goes() {
    let mut live = open_with(&two());
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let words = line(&live, FIRST);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    live.write(" More");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("send_message", r#"{"message":{"id":"m3"}}"#);
    click(&mut live, "open-comment-c2");
    live.focus("comment-reply");
    live.write("Found it");
    settle(&mut live);
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    let all = live.sent();
    let at = |action: &str| all.iter().position(|r| r.starts_with(action));
    assert!(at("type_document ") < at("send_message "), "{all:?}");
    assert!(at("type_document ").is_some(), "{all:?}");
    let written = body(sent(&all, "send_message")[0]);
    let spot = written.get("anchor").unwrap().get("spot").unwrap();
    let start = (BODY.find(SECOND).unwrap() + " More".len()) as u64;
    assert_eq!(spot.get("start").and_then(Value::as_u64), Some(start));
}

#[test]
fn a_reply_waiting_while_a_colleagues_text_comes_in_still_covers_its_words() {
    const ABOVE: &str = "A colleague's line.";
    let mut live = open_with(&two());
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let words = line(&live, FIRST);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    live.write(" More");
    live.answer("send_message", r#"{"message":{"id":"m3"}}"#);
    let mut refused = false;
    live.serve(Box::new(move |action, _, _| {
        if action != "type_document" {
            return None;
        }
        Some(if std::mem::replace(&mut refused, true) {
            r#"{"document":{"version":3}}"#.into()
        } else {
            let theirs = serde_json::json!({"version":2,"title":"Pricing","body":format!("{ABOVE}\n\n{BODY}")});
            format!(
                r#"={{"ok":false,"problems":[{{"code":"stale","document":{theirs}}}]}}"#
            )
        })
    }));
    click(&mut live, "open-comment-c2");
    live.focus("comment-reply");
    live.write("Found it");
    settle(&mut live);
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    let all = live.sent();
    let written = body(writes(&all).last().unwrap());
    let text = written.get("body").and_then(Value::as_str).unwrap();
    assert!(
        text.starts_with(ABOVE) && text.contains(" More"),
        "{text:?}"
    );
    let (anchor, _) = anchor_of(&live);
    assert_eq!(spot(&anchor).0, text.find(SECOND).unwrap() as u64);
}

#[test]
fn a_change_refused_for_a_colleagues_text_is_applied_to_the_newer_one() {
    const THEIRS: &str = "A colleague's line.";
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    click(&mut live, "open-comment-c2");
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    let newer = format!("{BODY}\n\n{THEIRS}");
    live.answer(
        "open_document",
        &with(&[("body", &newer)]).replace(r#""version":1"#, r#""version":2"#),
    );
    let mut refused = false;
    live.serve(Box::new(move |action, _, _| {
        if action != "edit_document" {
            return None;
        }
        Some(if std::mem::replace(&mut refused, true) {
            r#"{"document":{"version":3}}"#.into()
        } else {
            r#"={"ok":false,"problems":[{"code":"stale"}]}"#.into()
        })
    }));
    live.click("comment-apply-1");
    until(&mut live, |live| {
        !sent(&live.sent(), "adjust_thread").is_empty()
    });
    let all = live.sent();
    let last = body(writes(&all).last().unwrap());
    assert_eq!(last.get("version").and_then(Value::as_u64), Some(2));
    assert_eq!(
        last.get("body").and_then(Value::as_str),
        Some(format!("{APPLIED}\n\n{THEIRS}").as_str())
    );
}

#[test]
fn hiding_unmounts_the_reply_and_hidden_words_do_not_open_a_comment() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Unsent draft");
    settle(&mut live);
    click(&mut live, "document-comments");
    click(&mut live, "document-comments");
    assert!(live.shows("✓ Resolve"));
    assert!(!live.shows("Unsent draft"));
    click(&mut live, "comment-close");
    click(&mut live, "document-comments");
    let words = line(&live, SECOND);
    press(&mut live, words[0] + 20., words[1] + words[3] / 2.);
    click(&mut live, "document-comments");
    assert!(!live.shows("✓ Resolve"));
}

#[test]
fn secondary_mouse_down_on_words_opens_and_on_page_closes() {
    let mut live = open_with(&two());
    for (text, open) in [(FIRST, true), ("🤔 Pricing", false)] {
        let [x, y, _, h] = line(&live, text);
        live.rt.secondary_down(x + 5., y + h / 2.);
        live.rt.secondary_up(x + 5., y + h / 2.);
        settle(&mut live);
        assert_eq!(live.shows("✓ Resolve"), open);
    }
}

#[test]
fn identical_underlines_open_the_last_decoration_but_cards_stay_in_thread_order() {
    let mut live = open_with(&[
        message("1", "c1", FIRST, "Earlier", ""),
        message("2", "c2", FIRST, "Later", ""),
    ]);
    let first = rect(&live, "comment-c1");
    assert!((rect(&live, "comment-c2")[1] - first[1] - first[3] - 8.).abs() < 0.5);
    let [x, y, _, h] = line(&live, FIRST);
    press(&mut live, x + 8., y + h / 2.);
    assert!(live.shows("Later") && live.shows("You: Earlier"));
}

#[test]
fn a_late_success_returns_to_the_comment_that_was_sent() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Answer");
    settle(&mut live);
    live.answer("send_message", "{}");
    for _ in 0..2 {
        live.rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods {
                ctrl: true,
                ..Default::default()
            },
        });
    }
    live.rt.frame(0.);
    live.click("open-comment-c2");
    assert!(live.shows("Source?"));
    settle(&mut live);
    assert!(live.shows("Still 14?"));
    assert_eq!(sent(&live.sent(), "send_message").len(), 1);
}

#[test]
fn leaving_while_the_document_saves_sends_the_reply_only_if_saved() {
    for (answer, expected) in [
        (r#"{"document":{"version":2}}"#, 1),
        ("!Closed.", 0),
        ("@502 Bad Gateway\nnot json", 0),
    ] {
        let mut live = open_with(&two());
        live.click("document-edit");
        loaded(&mut live);
        settle(&mut live);
        live.focus("document-text");
        live.write("Mine. ");
        live.rt.frame(0.);
        answers(&live, answer);
        live.click("open-comment-c1");
        live.focus("comment-reply");
        live.write("Answer");
        live.rt.frame(0.);
        live.click("comment-send");
        go(&mut live, "/conversations/th");
        settle(&mut live);
        // A write without an answer is repeated as it was, and nothing else is written.
        let all = live.sent();
        let written = writes(&all);
        assert!(written.iter().all(|w| *w == written[0]), "{written:?}");
        assert_eq!(sent(&all, "send_message").len(), expected);
    }
}

#[test]
fn a_wrapped_title_moves_the_cards_when_editing_ends() {
    let title = "Should trials be ten days or should we keep the current trial length?";
    let mut live = open_document(
        &two(),
        "[]",
        &with(&[("title", title), ("body", BODY), ("status", "proposed")]),
    );
    click(&mut live, "document-done");
    let top = rect(&live, "comment-c1")[1];
    assert!(
        (top - line(&live, FIRST)[1] + 3.).abs() < 4.,
        "{top} {:?}",
        line(&live, FIRST)
    );
}

// Starting a comment and moving its ends (document.spec.ts 53 and 136).

fn move_to(live: &mut Live, x: f32, y: f32) {
    live.rt.pointer_move(x, y);
    settle(live);
}

/// Puts the pointer on a line and so shows its block's button.
fn hover(live: &mut Live, words: &str) {
    let at = line(live, words);
    move_to(live, at[0] + 20., at[1] + at[3] / 2.);
}

fn enter(live: &mut Live, cmd: bool) {
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods {
            cmd,
            ..Default::default()
        },
    });
    settle(live);
}

fn pressed(live: &mut Live, key: rune::Key, shift: bool) {
    live.rt.key(rune::KeyEvent {
        key,
        mods: rune::Mods {
            shift,
            ..Default::default()
        },
    });
    settle(live);
}

/// Holds the pointer from one point to another.
fn drag(live: &mut Live, from: [f32; 2], to: [f32; 2]) {
    live.rt.pointer_down(from[0], from[1]);
    settle(live);
    for step in 1..=5 {
        let t = step as f32 / 5.;
        move_to(
            live,
            from[0] + (to[0] - from[0]) * t,
            from[1] + (to[1] - from[1]) * t,
        );
    }
    live.rt.pointer_up(to[0], to[1]);
    settle(live);
}

/// Selects a whole line of the text read, as a drag across it does.
fn pick_line(live: &mut Live, words: &str) {
    let [x, y, w, h] = line(live, words);
    drag(live, [x + 1., y + h / 2.], [x + w - 1., y + h / 2.]);
}

fn middle(rect: [f32; 4]) -> [f32; 2] {
    [rect[0] + rect[2] / 2., rect[1] + rect[3] / 2.]
}

fn anchor_of(live: &Live) -> (Value, String) {
    let all = live.sent();
    let written = body(sent(&all, "send_message")[0]);
    let anchor = written.get("anchor").unwrap().clone();
    let text = written.get("text").unwrap().as_str().unwrap().to_owned();
    (anchor, text)
}

fn spot(anchor: &Value) -> (u64, u64) {
    let spot = anchor.get("spot").unwrap();
    let at = |key| spot.get(key).and_then(Value::as_u64).unwrap();
    (at("start"), at("end"))
}

/// The workspace's people, which the app's side list reads.
fn send_new(live: &mut Live, words: &str) {
    live.focus("comment-draft");
    live.write(words);
    settle(live);
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    // A text the editor spells otherwise is saved first.
    answers(&live, r#"{"document":{"version":2}}"#);
    click(live, "comment-send");
    until(live, |live| !sent(&live.sent(), "send_message").is_empty());
    settle(live);
}

#[test]
fn the_button_stands_level_with_the_block_under_the_pointer_and_stays_there() {
    let mut live = open_with(&two());
    assert!(!has(&live, "comment-add"));
    hover(&mut live, SECOND);
    let button = rect(&live, "comment-add");
    let block = line(&live, SECOND);
    assert!(
        (button[1] - (block[1] - 2.)).abs() < 1.5,
        "{button:?} {block:?}"
    );
    // Just right of the text.
    assert!(button[0] > block[0] + block[2], "{button:?} {block:?}");
    // Away from the text, it stays at the last block.
    move_to(&mut live, 3., 3.);
    assert_eq!(rect(&live, "comment-add"), button);
    hover(&mut live, FIRST);
    assert!(rect(&live, "comment-add")[1] < button[1] - 10.);
}

#[test]
fn the_button_goes_when_a_colleagues_text_moves_the_blocks() {
    for edit in [false, true] {
        let mut live = open_with(&two());
        if edit {
            live.click("document-edit");
            loaded(&mut live);
            settle(&mut live);
        }
        hover(&mut live, SECOND);
        assert!(has(&live, "comment-add"));
        let newer = format!("A colleague's line.\n\n{BODY}");
        live.answer(
            "open_document",
            &with(&[("body", &newer)]).replace(r#""version":1"#, r#""version":2"#),
        );
        live.rt.update(|s, _| {
            s.changed("document:d1");
            s.changed("typing:d1");
        });
        until(&mut live, |live| live.shows("A colleague's line."));
        settle(&mut live);
        assert!(!has(&live, "comment-add"), "edit={edit}");
        hover(&mut live, SECOND);
        assert!(has(&live, "comment-add"));
    }
}

#[test]
fn the_button_opens_a_box_for_the_whole_block_which_only_cancel_or_escape_give_up() {
    let mut live = open_with(&two());
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    for words in [
        "Drag the ends of the highlight to change what this covers.",
        "⌘↵ to send",
        "Cancel",
        "Comment",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(has(&live, "comment-grip-start") && has(&live, "comment-grip-end"));
    assert_eq!(live.focused().as_deref(), Some("comment-add"));
    let title = line(&live, "🤔 Pricing");
    press(&mut live, title[0] + 4., title[1] + 4.);
    assert!(has(&live, "comment-cancel"), "a press on the page keeps it");
    live.focus("comment-draft");
    pressed(&mut live, rune::Key::Escape, false);
    assert!(!has(&live, "comment-cancel"));
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    click(&mut live, "comment-cancel");
    assert!(!has(&live, "comment-cancel") && !has(&live, "comment-grip-end"));
}

#[test]
fn an_at_name_offers_people_and_what_is_sent_covers_the_block() {
    let mut live = open_with(&two());
    hover(&mut live, SECOND);
    click(&mut live, "comment-add");
    click(&mut live, "comment-draft");
    assert_eq!(live.focused().as_deref(), Some("comment-draft"));
    live.write("@Buil");
    settle(&mut live);
    assert!(
        live.shows("agents and people, same list") && live.shows("Builder"),
        "{:?}",
        live.shown()
    );
    // ↵ picks, ⌘ held or not; nothing is sent.
    enter(&mut live, true);
    assert!(!live.shows("agents and people, same list"));
    assert!(sent(&live.sent(), "send_message").is_empty());
    live.write("meter seats per team");
    settle(&mut live);
    let messages = two();
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    // The thread answers with the message only once it is sent, under its new id.
    live.poll();
    live.work();
    let (anchor, text) = anchor_of(&live);
    assert_eq!(text, "@Builder meter seats per team");
    assert_eq!(anchor.get("label").unwrap().as_str(), Some(SECOND));
    let start = BODY.find(SECOND).unwrap() as u64;
    assert_eq!(spot(&anchor), (start, start + SECOND.len() as u64));
    let id = anchor.get("id").unwrap().as_str().unwrap().to_owned();
    assert_eq!(id.len(), 36, "{id}");
    // Its card is open with what was sent, once the thread reads again.
    let mut said = messages;
    said.push(message("9", &id, SECOND, &text, ""));
    live.answer("open_thread", &thread(&said));
    until(&mut live, |live| {
        live.shows(&text) && live.shows("✓ Resolve")
    });
    assert!(!live.shows("Cancel"));
}

#[test]
fn the_picker_follows_arrows_and_a_press_and_shows_in_a_reply_too() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("@");
    settle(&mut live);
    assert!(has(&live, "comment-mention-builder"));
    assert!(!has(&live, "comment-mention-man"));
    live.click("comment-mention-builder");
    settle(&mut live);
    assert!(live.shows("@Builder "), "{:?}", live.shown());
    assert_eq!(live.focused().as_deref(), Some("comment-reply"));
    // Escape does nothing in a reply, picker or not.
    live.write("@B");
    settle(&mut live);
    pressed(&mut live, rune::Key::Escape, false);
    assert!(live.shows("✓ Resolve") && has(&live, "comment-mention-builder"));
}

#[test]
fn picked_words_get_their_own_button_and_a_dragged_end_changes_what_is_covered() {
    let mut live = open_with(&[]);
    assert!(!has(&live, "comment-add"));
    pick_line(&mut live, SECOND);
    assert!(live.shows("Comment"), "{:?}", live.shown());
    let button = rect(&live, "comment-add");
    let words = line(&live, SECOND);
    assert!(
        (button[1] - words[1]).abs() < words[3],
        "{button:?} {words:?}"
    );
    click(&mut live, "comment-add");
    assert!(has(&live, "comment-cancel"));
    // The end goes to the middle of the words, held by its knob, which hangs below the line.
    let words = line(&live, SECOND);
    let end = [
        middle(rect(&live, "comment-grip-end"))[0],
        words[1] + words[3] + 2.,
    ];
    let at = [words[0] + words[2] * 0.3, words[1] + words[3] / 2.];
    drag(&mut live, end, at);
    send_new(&mut live, "Is this still true?");
    let (anchor, _) = anchor_of(&live);
    let (start, end) = spot(&anchor);
    let from = BODY.find(SECOND).unwrap() as u64;
    assert_eq!(start, from);
    assert!(end > from && end < from + SECOND.len() as u64 - 10, "{end}");
    let label = anchor.get("label").unwrap().as_str().unwrap();
    assert!(SECOND.starts_with(label) && label.len() < 30, "{label}");
}

#[test]
fn a_press_beside_the_knob_does_not_drag_the_highlight() {
    for key in ["comment-grip-start", "comment-grip-end"] {
        let mut live = open_with(&two());
        click(&mut live, "open-comment-c2");
        let x = rect(&live, key)[0];
        let [_, y, _, h] = line(&live, SECOND);
        let beside = if key == "comment-grip-start" {
            y - 1.
        } else {
            y + h + 2.
        };
        press(&mut live, x + 1., beside);
        assert!(!has(&live, "comment-close"), "{key}");
    }
}

#[test]
fn a_dragged_end_never_passes_the_other_and_counts_from_the_next_reply() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c2");
    let words = line(&live, FIRST);
    let at = [words[0] + 2., words[1] + words[3] / 2.];
    // Across lines, up into the first block, held by the knob, which stands above the line.
    let start = [
        middle(rect(&live, "comment-grip-start"))[0],
        line(&live, SECOND)[1] - 1.,
    ];
    drag(&mut live, start, at);
    // The end dragged past the start stops one character after it.
    let end = middle(rect(&live, "comment-grip-end"));
    drag(&mut live, end, [at[0] - 2., at[1]]);
    live.focus("comment-reply");
    live.write("Narrow");
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    settle(&mut live);
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    let (anchor, _) = anchor_of(&live);
    assert_eq!(anchor.get("id").unwrap().as_str(), Some("c2"));
    let (from, to) = spot(&anchor);
    assert_eq!((from, to), (0, 1));
}

#[test]
fn closing_a_comment_forgets_a_dragged_end() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c2");
    let words = line(&live, FIRST);
    let start = middle(rect(&live, "comment-grip-start"));
    drag(&mut live, start, [words[0] + 2., words[1] + words[3] / 2.]);
    click(&mut live, "comment-close");
    click(&mut live, "open-comment-c2");
    let grip = rect(&live, "comment-grip-start");
    let block = line(&live, SECOND);
    assert!((grip[0] + 5. - block[0]).abs() < 4., "{grip:?} {block:?}");
}

#[test]
fn while_writing_words_picked_with_the_keyboard_get_the_button() {
    let mut live = open_with(&[]);
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let words = line(&live, SECOND);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    assert!(!live.shows("Comment"));
    for _ in 0..4 {
        pressed(&mut live, rune::Key::Left, true);
    }
    assert!(live.shows("Comment"), "{:?}", live.shown());
    click(&mut live, "comment-add");
    assert!(has(&live, "comment-cancel"));
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    live.write(" 14.");
    settle(&mut live);
    send_new(&mut live, "Which day?");
    let (anchor, _) = anchor_of(&live);
    assert_eq!(anchor.get("label").unwrap().as_str(), Some(" 14."));
}

#[test]
fn a_block_with_no_words_takes_no_comment() {
    let document = with(&[("body", "One\n\n---\n\nTwo")]);
    let mut live = open_document(&[], "[]", &document);
    // The rule stands between the two lines.
    let [x, y, _, h] = line(&live, "One");
    move_to(&mut live, x + 4., y + h + 14.);
    assert!(has(&live, "comment-add"), "{:?}", live.shown());
    click(&mut live, "comment-add");
    assert!(!has(&live, "comment-cancel"));
}

#[test]
fn words_that_did_not_go_stay_in_a_new_box() {
    let mut live = open_with(&[]);
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    live.focus("comment-draft");
    live.write("Why");
    settle(&mut live);
    live.refuse("send_message", "Not now.");
    click(&mut live, "comment-send");
    until(&mut live, |live| live.shows("Not now."));
    assert!(live.shows("Why") && has(&live, "comment-cancel"));
}

/// Hovers `words`, presses the block's button, sends, and gives back what the message covers.
fn covered(body_text: &str, words: &str) -> (String, String) {
    let document = with(&[("body", body_text)]);
    let mut live = open_document(&[], "[]", &document);
    hover(&mut live, words);
    click(&mut live, "comment-add");
    send_new(&mut live, "Hm");
    let (anchor, _) = anchor_of(&live);
    let (start, end) = spot(&anchor);
    // The places count in the text as it was saved for them.
    let all = live.sent();
    let saved = writes(&all)
        .first()
        .map(|call| body(call).get("body").unwrap().as_str().unwrap().to_owned());
    let units: Vec<u16> = saved
        .as_deref()
        .unwrap_or(body_text)
        .encode_utf16()
        .collect();
    (
        String::from_utf16(&units[start as usize..end as usize]).unwrap(),
        anchor.get("label").unwrap().as_str().unwrap().to_owned(),
    )
}

#[test]
fn the_block_button_covers_a_checklist_a_table_cell_code_and_emoji() {
    let (md, _) = covered("Top\n\n- [ ] buy milk\n- [x] pay rent", "pay rent");
    assert!(md.contains("buy milk") && md.contains("pay rent"), "{md:?}");
    let (md, _) = covered(
        "Top\n\n| Plan | Price |\n| --- | --- |\n| Team | 8 |",
        "Team",
    );
    assert!(md.contains("Plan") && md.contains('8'), "{md:?}");
    let (md, label) = covered("Top\n\n```\nlet days = 14;\n```", "let days = 14;");
    assert_eq!(md, "let days = 14;");
    assert_eq!(label, md);
    let (md, _) = covered("Top 🎉\n\nShip it 🚀 now", "Ship it 🚀 now");
    assert_eq!(md, "Ship it 🚀 now");
}

#[test]
fn a_press_on_a_card_takes_the_picked_words_button_away_while_writing() {
    let mut live = open_with(&two());
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let words = line(&live, SECOND);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    for _ in 0..4 {
        pressed(&mut live, rune::Key::Left, true);
    }
    assert!(live.shows("Comment"), "{:?}", live.shown());
    click(&mut live, "open-comment-c1");
    assert!(!live.shows("Comment"), "{:?}", live.shown());
}

#[test]
fn a_held_end_still_follows_after_the_page_scrolled_under_it() {
    let more: Vec<String> = (0..60).map(|i| format!("Line {i} of the plan.")).collect();
    let text = format!("{BODY}\n\n{}", more.join("\n\n"));
    let document = with(&[("body", &text)]);
    let mut live = open_document(&two(), "[]", &document);
    click(&mut live, "open-comment-c2");
    let end = middle(rect(&live, "comment-grip-end"));
    live.rt.pointer_down(end[0], end[1]);
    settle(&mut live);
    let x = line(&live, FIRST)[0] + 30.;
    move_to(&mut live, x, end[1]);
    live.rt.wheel(x, end[1], -300.);
    settle(&mut live);
    // The same place on the screen now holds a line far below.
    move_to(&mut live, x + 1., end[1]);
    live.rt.pointer_up(x + 1., end[1]);
    settle(&mut live);
    live.focus("comment-reply");
    live.write("Longer");
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    answers(&live, r#"{"document":{"version":2}}"#);
    settle(&mut live);
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    let (anchor, _) = anchor_of(&live);
    let (_, to) = spot(&anchor);
    assert!(to > BODY.len() as u64 + 40, "{to}");
}

#[test]
fn with_comments_hidden_the_new_comments_card_still_shows() {
    let mut live = open_with(&two());
    click(&mut live, "document-comments");
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    assert!(has(&live, "comment-cancel") && has(&live, "comment-grip-end"));
    assert!(!has(&live, "comment-c2"));
}

#[test]
fn shortening_the_text_keeps_the_original_spot_but_sends_the_remaining_words() {
    let mut live = open_with(&[]);
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    hover(&mut live, SECOND);
    click(&mut live, "comment-add");
    let [x, y, w, h] = line(&live, SECOND);
    press(&mut live, x + w - 1., y + h / 2.);
    pressed(&mut live, rune::Key::Backspace, false);
    settle(&mut live);
    send_new(&mut live, "Which day?");
    let (anchor, _) = anchor_of(&live);
    assert_eq!(
        anchor.get("label").unwrap().as_str(),
        Some(SECOND.trim_end_matches('.'))
    );
    assert_eq!(spot(&anchor), ((FIRST.len() + 2) as u64, BODY.len() as u64));
}

#[test]
fn selecting_only_the_break_between_paragraphs_still_offers_comment() {
    let mut live = open_with(&[]);
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let [x, y, _, h] = line(&live, SECOND);
    press(&mut live, x + 1., y + h / 2.);
    pressed(&mut live, rune::Key::Left, true);
    assert!(live.shows("Comment"));
    click(&mut live, "comment-add");
    send_new(&mut live, "Keep the break?");
    assert_eq!(
        anchor_of(&live).0.get("label").unwrap().as_str(),
        Some("\n\n")
    );
}

// Proposed changes (document.spec.ts 41, 53 and 88).

/// [`message`] that proposes `to` for the words it is pinned to, settled when `state` says so.
fn proposing(id: &str, pin: &str, words: &str, to: &str, state: &str) -> String {
    let settled = match state {
        "" => String::new(),
        state => format!(r#","settled":{{"state":"{state}","by":"man"}}"#),
    };
    let change = format!(
        r#""change":{{"from":{},"to":{}{settled}}},"anchor""#,
        Value::from(words),
        Value::from(to),
    );
    message(id, pin, words, "", "").replace(r#""anchor""#, &change)
}

fn edited(all: &[String]) -> Option<String> {
    let written = body(writes(all).first()?);
    Some(written.get("body")?.as_str()?.to_owned())
}

fn settled(all: &[String]) -> (String, String) {
    let written = body(sent(all, "adjust_thread")[0]);
    let message = written.get("message").unwrap();
    let field = |key| message.get(key).unwrap().as_str().unwrap().to_owned();
    (field("id"), field("change"))
}

const AFTER: &str = "Most cancellations happen on day 11.";
const APPLIED: &str = "Trials run 14 days.\n\nMost cancellations happen on day 11.";

#[test]
fn an_open_comment_shows_the_proposed_change_and_its_waiting_card_says_so() {
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    assert!(live.shows("You: proposed a change"), "{:?}", live.shown());
    assert!(live.shows("1 comment"));
    click(&mut live, "open-comment-c2");
    for words in ["Proposed change", "−", "+", AFTER, "Apply", "Dismiss"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert_eq!(rect(&live, "comment-c2")[2], 272.);
}

#[test]
fn applying_a_change_on_a_draft_writes_the_text_and_says_who() {
    let draft = with(&[("body", BODY), ("status", "proposed")]);
    let change = proposing("1", "c2", SECOND, AFTER, "");
    let mut live = open_document(&[change], "[]", &draft);
    click(&mut live, "open-comment-c2");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    live.answer(
        "open_document",
        &with(&[("body", APPLIED), ("status", "proposed")]),
    );
    let applied = proposing("1", "c2", SECOND, AFTER, "applied");
    live.answer("open_thread", &thread(&[applied]));
    live.click("comment-apply-1");
    live.click("comment-apply-1");
    until(&mut live, |live| live.shows("✓ Applied by You"));
    settle(&mut live);
    assert!(!live.shows("Apply"));
    let all = live.sent();
    assert_eq!(writes(&all).len(), 1, "a second press is ignored");
    assert_eq!(edited(&all).as_deref(), Some(APPLIED));
    assert_eq!(settled(&all), ("1".into(), "applied".into()));
    let at = |action: &str| all.iter().position(|r| r.starts_with(action));
    assert!(at("edit_document ") < at("adjust_thread "), "{all:?}");
    // The written text is shown at once, and can be undone.
    let editor = |live: &mut Live| live.rt.state.navigation.knowledge.edit_body_text_for_test();
    assert_eq!(editor(&mut live), APPLIED);
    assert!(
        has(&live, "comment-grip-end"),
        "the comment covers the new text"
    );
}

#[test]
fn what_is_unsaved_is_saved_before_a_change_is_applied() {
    let change = proposing("1", "c2", SECOND, AFTER, "");
    let mut live = open_with(&[change]);
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    let words = line(&live, FIRST);
    press(
        &mut live,
        words[0] + words[2] - 1.,
        words[1] + words[3] / 2.,
    );
    live.write(" More");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    click(&mut live, "open-comment-c2");
    live.click("comment-apply-1");
    until(&mut live, |live| {
        !sent(&live.sent(), "adjust_thread").is_empty()
    });
    let all = live.sent();
    let bodies: Vec<_> = writes(&all)
        .iter()
        .map(|call| body(call).get("body").unwrap().as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        bodies,
        [
            BODY.replace(FIRST, &format!("{FIRST} More")),
            APPLIED.replace(FIRST, &format!("{FIRST} More")),
        ]
    );
}

#[test]
fn undo_takes_an_applied_change_back_and_saves_the_old_text() {
    let change = proposing("1", "c2", SECOND, AFTER, "");
    let mut live = open_with(&[change]);
    live.click("document-edit");
    loaded(&mut live);
    settle(&mut live);
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    click(&mut live, "open-comment-c2");
    live.click("comment-apply-1");
    until(&mut live, |live| {
        !sent(&live.sent(), "adjust_thread").is_empty()
    });
    settle(&mut live);
    let shown = |live: &mut Live| live.rt.state.navigation.knowledge.edit_body_text_for_test();
    assert_eq!(shown(&mut live), APPLIED);
    live.focus("document-text");
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Command('z'),
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    settle(&mut live);
    assert_eq!(shown(&mut live), BODY);
    live.rt.frame(1.4);
    settle(&mut live);
    let all = live.sent();
    let writes = writes(&all);
    assert_eq!(writes.len(), 2);
    assert_eq!(body(writes[1]).get("body").unwrap().as_str(), Some(BODY));
}

#[test]
fn a_change_whose_text_is_gone_is_refused_and_nothing_is_written() {
    let change = proposing("1", "c2", SECOND, AFTER, "").replace(
        r#""from":"Most cancellations"#,
        r#""from":"Some cancellations"#,
    );
    let mut live = open_with(&[change]);
    click(&mut live, "open-comment-c2");
    click(&mut live, "comment-apply-1");
    let refusal =
        "The text this change is for has changed since. Propose it again on the new text.";
    assert!(live.shows(refusal), "{:?}", live.shown());
    assert!(writes(&live.sent()).is_empty());
    assert!(sent(&live.sent(), "adjust_thread").is_empty());
}

#[test]
fn a_refused_write_says_why_and_the_change_stays_open() {
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    click(&mut live, "open-comment-c2");
    live.refuse("edit_document", "Reopen the document first.");
    click(&mut live, "comment-apply-1");
    until(&mut live, |live| live.shows("Reopen the document first."));
    assert!(sent(&live.sent(), "adjust_thread").is_empty());
    assert!(live.shows("Apply"));
}

#[test]
fn dismissing_only_settles_and_fades_the_change() {
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    click(&mut live, "open-comment-c2");
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    let gone = proposing("1", "c2", SECOND, AFTER, "dismissed");
    live.answer("open_thread", &thread(&[gone]));
    live.click("comment-dismiss-1");
    live.click("comment-dismiss-1");
    until(&mut live, |live| live.shows("Dismissed by You"));
    let all = live.sent();
    assert!(writes(&all).is_empty());
    assert_eq!(sent(&all, "adjust_thread").len(), 1);
    assert_eq!(settled(&all), ("1".into(), "dismissed".into()));
}

fn covered_box(live: &mut Live) {
    hover(live, SECOND);
    click(live, "comment-add");
    click(live, "comment-propose");
}

#[test]
fn a_new_comment_proposes_a_change_which_goes_with_or_without_words() {
    let mut live = open_with(&[]);
    covered_box(&mut live);
    for words in ["Proposed change", "Remove", SECOND, "−"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!has(&live, "comment-propose"));
    click(&mut live, "comment-change-remove");
    assert!(!live.shows("Remove") && has(&live, "comment-propose"));
    click(&mut live, "comment-propose");
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    live.focus("comment-change");
    pressed(&mut live, rune::Key::Escape, false);
    enter(&mut live, true);
    assert!(
        has(&live, "comment-change"),
        "neither key does anything there"
    );
    assert!(sent(&live.sent(), "send_message").is_empty());
    live.write(" Really.");
    settle(&mut live);
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    let all = live.sent();
    let written = body(sent(&all, "send_message")[0]);
    assert_eq!(written.get("text").unwrap().as_str(), Some(""));
    let change = written.get("change").unwrap();
    assert_eq!(change.get("from").unwrap().as_str(), Some(SECOND));
    assert_eq!(
        change.get("to").unwrap().as_str(),
        Some(format!("{SECOND} Really.").as_str())
    );
}

#[test]
fn an_unchanged_replacement_is_sent_as_a_plain_comment() {
    let mut live = open_with(&[]);
    covered_box(&mut live);
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    click(&mut live, "comment-send");
    assert!(
        sent(&live.sent(), "send_message").is_empty(),
        "nothing to say yet"
    );
    send_new(&mut live, "Same");
    let all = live.sent();
    assert!(body(sent(&all, "send_message")[0]).get("change").is_none());
}

#[test]
fn a_reply_keeps_its_change_when_it_does_not_go_and_drops_it_with_the_comment() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c2");
    assert!(!has(&live, "comment-propose"), "one line until used");
    live.focus("comment-reply");
    settle(&mut live);
    click(&mut live, "comment-propose");
    assert_eq!(live.focused().as_deref(), Some("comment-reply"));
    live.focus("comment-change");
    live.write("!");
    settle(&mut live);
    live.refuse("send_message", "Not now.");
    click(&mut live, "comment-send");
    until(&mut live, |live| live.shows("Not now."));
    assert!(has(&live, "comment-change"));
    click(&mut live, "comment-close");
    click(&mut live, "open-comment-c2");
    assert!(!has(&live, "comment-change"));
}

#[test]
fn the_red_lines_follow_a_dragged_end_and_the_typed_text_does_not() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c2");
    live.focus("comment-reply");
    settle(&mut live);
    click(&mut live, "comment-propose");
    let end = middle(rect(&live, "comment-grip-end"));
    let words = line(&live, SECOND);
    drag(&mut live, end, [words[0] + words[2] * 0.3, end[1]]);
    let shown = live.shown();
    assert_eq!(
        shown.iter().filter(|w| *w == SECOND).count(),
        2,
        "the text read and what was typed: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|w| SECOND.starts_with(w.as_str()) && w.len() > 3 && w != SECOND),
        "{shown:?}"
    );
}

#[test]
fn leaving_while_the_document_saves_applies_the_change_only_if_saved() {
    for (answer, expected) in [
        (r#"{"document":{"version":2}}"#, (2, 1)),
        ("!Closed.", (1, 0)),
    ] {
        let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
        live.click("document-edit");
        loaded(&mut live);
        settle(&mut live);
        live.focus("document-text");
        live.write("Mine. ");
        live.rt.frame(0.);
        answers(&live, answer);
        live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
        live.click("open-comment-c2");
        live.click("comment-apply-1");
        go(&mut live, "/conversations/th");
        settle(&mut live);
        let all = live.sent();
        let calls = (writes(&all).len(), sent(&all, "adjust_thread").len());
        assert_eq!(calls, expected, "{all:?}");
    }
}

#[test]
fn typing_while_a_change_is_applied_stays_beside_it_even_when_the_thread_refuses() {
    let draft = with(&[("body", BODY), ("status", "proposed")]);
    let change = proposing("1", "c2", SECOND, AFTER, "");
    let mut live = open_document(&[change], "[]", &draft);
    click(&mut live, "open-comment-c2");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.refuse("adjust_thread", "Already dismissed.");
    live.click("comment-apply-1");
    live.focus("document-text");
    live.write("In between.");
    live.rt.frame(0.);
    assert!(
        live.rt
            .state
            .navigation
            .knowledge
            .edit_body_text_for_test()
            .contains("In between.")
    );
    until(&mut live, |live| live.shows("Already dismissed."));
    let open = live.rt.state.navigation.knowledge.open.as_ref().unwrap();
    let editor = open.editor.as_ref().unwrap();
    assert_eq!(editor.text.markdown(), format!("In between.{APPLIED}"));
}

#[test]
fn a_missing_write_answer_leaves_the_change_available_to_try_again() {
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    click(&mut live, "open-comment-c2");
    live.fail("edit_document");
    click(&mut live, "comment-apply-1");
    assert_eq!(edited(&live.sent()).as_deref(), Some(APPLIED));
    assert!(sent(&live.sent(), "adjust_thread").is_empty());
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    click(&mut live, "comment-apply-1");
    assert_eq!(settled(&live.sent()), ("1".into(), "applied".into()));
}

#[test]
fn an_empty_replacement_proposes_removing_the_words() {
    let mut live = open_with(&[]);
    covered_box(&mut live);
    live.focus("comment-change");
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Command('a'),
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    });
    pressed(&mut live, rune::Key::Backspace, false);
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    click(&mut live, "comment-send");
    let all = live.sent();
    let written = body(sent(&all, "send_message")[0]);
    let change = written.get("change").unwrap();
    assert_eq!(change.get("from").unwrap().as_str(), Some(SECOND));
    assert_eq!(change.get("to").unwrap().as_str(), Some(""));
}

#[test]
fn a_title_typed_while_applying_saves_on_the_new_version_without_rewriting_the_body() {
    let draft = with(&[("body", BODY), ("status", "proposed")]);
    let mut live = open_document(&[proposing("1", "c2", SECOND, AFTER, "")], "[]", &draft);
    click(&mut live, "open-comment-c2");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    live.click("comment-apply-1");
    live.focus("document-title");
    live.write("Title");
    live.rt.frame(0.);
    settle(&mut live);
    live.rt.frame(1.4);
    until(&mut live, |live| writes(&live.sent()).len() == 2);
    let all = live.sent();
    let edits = writes(&all);
    assert_eq!(edits.len(), 2);
    let last = body(edits[1]);
    assert_eq!(last.get("version").unwrap().as_u64(), Some(2));
    assert!(last.get("body").is_none());
    assert!(
        last.get("title")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("Title")
    );
}

#[test]
fn two_changes_on_a_published_document_build_on_each_other_and_survive_reopening() {
    let first = |state| proposing("1", "c1", FIRST, "Trials run 10 days.", state);
    let second = |state| proposing("2", "c2", SECOND, AFTER, state);
    let mut live = open_with(&[first(""), second("")]);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    click(&mut live, "open-comment-c2");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("open_thread", &thread(&[first(""), second("applied")]));
    click(&mut live, "comment-apply-2");
    until(&mut live, |live| live.shows("✓ Applied by You"));
    click(&mut live, "comment-close");
    click(&mut live, "open-comment-c1");
    answers(&live, r#"{"document":{"version":3}}"#);
    live.answer(
        "open_thread",
        &thread(&[first("applied"), second("applied")]),
    );
    click(&mut live, "comment-apply-1");
    until(&mut live, |live| writes(&live.sent()).len() == 2);
    let all = live.sent();
    let writes = writes(&all);
    assert_eq!(writes.len(), 2);
    let last = body(writes[1]);
    assert_eq!(last.get("version").unwrap().as_u64(), Some(2));
    let saved = last.get("body").unwrap().as_str().unwrap();
    assert_eq!(saved, APPLIED.replace(FIRST, "Trials run 10 days."));
    go(&mut live, "/knowledge");
    live.answer("open_document", &with(&[("body", saved)]));
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| has(live, "open-comment-c2"));
    assert!(live.shows(AFTER));
    click(&mut live, "open-comment-c2");
    until(&mut live, |live| live.shows("✓ Applied by You"));
}

#[test]
fn a_change_taller_than_the_page_scrolls_to_the_bottom_of_its_card() {
    let change = proposing("1", "c2", SECOND, &"word\n".repeat(70), "");
    let mut live = open_with(&[change]);
    click(&mut live, "open-comment-c2");
    let [x, y, _, _] = line(&live, FIRST);
    live.rt.wheel(x + 10., y + 5., -3000.);
    settle(&mut live);
    let [_, top, _, height] = rect(&live, "comment-c2");
    assert!((top + height - 1600.).abs() < 1., "{}", top + height);
}

#[test]
fn a_reply_that_grows_past_the_bottom_of_the_page_stays_under_its_caret() {
    let change = proposing("1", "c2", SECOND, &"word\n".repeat(50), "");
    let mut live = open_with(&[change]);
    click(&mut live, "open-comment-c2");
    let [x, y, _, _] = line(&live, FIRST);
    live.rt.wheel(x + 10., y + 5., -3000.);
    settle(&mut live);
    live.click("comment-reply");
    settle(&mut live);
    live.rt
        .paste(&"Then we should know before Friday. ".repeat(12));
    settle(&mut live);
    let caret = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("comment-reply"))
        .unwrap()
        .caret
        .unwrap();
    // Only the font box has to fit, leaving the last 3 px of the line below the window.
    assert!((caret[1] + caret[3] - 1603.).abs() < 0.5, "{caret:?}");
}

#[test]
fn what_grows_inside_the_box_covers_the_card_under_it_until_the_page_is_drawn_again() {
    let mut live = open_with(&[message("2", "c2", SECOND, "Source?", "")]);
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    let below = rect(&live, "comment-c2");
    let [_, top, _, short] = rect(&live, "comment-new");
    click(&mut live, "comment-propose");
    let tall = rect(&live, "comment-new")[3];
    assert!(tall > short + 40., "{tall} {short}");
    assert_eq!(rect(&live, "comment-c2"), below);
    hover(&mut live, SECOND);
    let placed = rect(&live, "comment-c2")[1];
    assert!(
        (placed - top - tall - 8.).abs() < 0.5,
        "{placed} {top} {tall}"
    );
}

/// A refusal that names no problem.
const WORDLESS: &str = r#"={"ok":false,"problems":[]}"#;

#[test]
fn a_thread_refused_without_words_says_the_comment_could_not_start() {
    let mut live = Live::new();
    live.answer(
        "open_user",
        r#"{"user":{"id":"man","kind":"human"},"follows":[]}"#,
    );
    live.answer("search_users", USERS);
    live.answer("search_documents", "[]");
    live.answer("open_document", &with(&[("body", BODY)]));
    live.answer("search_threads", "[]");
    live.answer("adjust_thread", WORDLESS);
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| live.shows("🤔 Pricing"));
    loaded(&mut live);
    settle(&mut live);
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    live.focus("comment-draft");
    live.write("Why");
    settle(&mut live);
    answers(&live, r#"{"document":{"version":2}}"#);
    click(&mut live, "comment-send");
    until(&mut live, |live| live.shows("The comment could not start."));
}

#[test]
fn a_message_refused_without_words_says_it_did_not_send() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Yes");
    settle(&mut live);
    live.answer("send_message", WORDLESS);
    click(&mut live, "comment-send");
    until(&mut live, |live| live.shows("It did not send."));
}

#[test]
fn a_dismissal_refused_without_words_says_it_did_not_work() {
    let mut live = open_with(&[proposing("1", "c2", SECOND, AFTER, "")]);
    click(&mut live, "open-comment-c2");
    live.answer("adjust_thread", WORDLESS);
    click(&mut live, "comment-dismiss-1");
    until(&mut live, |live| live.shows("That did not work."));
}

/// The old page does not look at what `resolve` was answered.
#[test]
fn a_refused_resolve_still_shows_its_receipt_and_reads_again() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.refuse("adjust_thread", "Not yours.");
    let before = sent(&live.sent(), "open_thread").len();
    click(&mut live, "comment-resolve");
    until(&mut live, |live| {
        live.shows("Resolved. The thread stays in Conversations.")
            && sent(&live.sent(), "open_thread").len() > before
    });
    settle(&mut live);
    // Still open on the server, so it is still on the page.
    assert!(has(&live, "comment-c1") || has(&live, "open-comment-c1"));
    assert!(!live.shows("Not yours."));
}

#[test]
fn an_unanswered_post_leaves_the_box_waiting_until_closed() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Yes");
    settle(&mut live);
    live.answer("send_message", "@200 OK\n");
    click(&mut live, "comment-send");
    until(&mut live, |live| {
        !sent(&live.sent(), "send_message").is_empty()
    });
    settle(&mut live);
    assert!(live.shows("Yes") && !live.shows(crate::navigation::UNSENT));
    enter(&mut live, true);
    assert_eq!(sent(&live.sent(), "send_message").len(), 1);
    click(&mut live, "comment-close");
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Again");
    settle(&mut live);
    live.answer("send_message", WORDLESS);
    click(&mut live, "comment-send");
    until(&mut live, |live| live.shows("It did not send."));
}

#[test]
fn resizing_waits_for_a_page_render_to_move_the_cards() {
    let mut live = open_document(
        &two(),
        "[]",
        &with(&[(
            "body",
            &format!("{FIRST} {}\n\n{SECOND}", "words ".repeat(60)),
        )]),
    );
    live.rt.set_viewport((1440., 1600.), 2.);
    settle(&mut live);
    hover(&mut live, FIRST);
    let wide = rect(&live, "comment-c2")[1];
    live.rt.set_viewport((900., 1600.), 2.);
    settle(&mut live);
    assert_eq!(rect(&live, "comment-c2")[1], wide);
    hover(&mut live, SECOND);
    assert!(rect(&live, "comment-c2")[1] > wide);
}

#[test]
fn a_reply_grows_in_place_until_an_answer_arrives_and_reopens_short() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    let below = rect(&live, "comment-c2")[1];
    click(&mut live, "comment-reply");
    live.write("Half a reply");
    settle(&mut live);
    assert_eq!(rect(&live, "comment-c2")[1], below);
    let mut messages = two();
    messages.push(message("3", "c1", FIRST, "Meanwhile", ""));
    live.answer("open_thread", &thread(&messages));
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("thread:th"));
    until(&mut live, |live| live.shows("Meanwhile"));
    settle(&mut live);
    let [_, top, _, height] = rect(&live, "comment-c1");
    assert!(
        (rect(&live, "comment-c2")[1] - top - height - 8.).abs() < 0.5,
        "{top} {height} {:?}",
        rect(&live, "comment-c2")
    );
    click(&mut live, "comment-close");
    click(&mut live, "open-comment-c1");
    let [_, top, _, short] = rect(&live, "comment-c1");
    assert!(short < height);
    assert!((rect(&live, "comment-c2")[1] - top - short - 8.).abs() < 0.5);
}

#[test]
fn a_thread_refresh_needs_both_answers_but_a_refusal_keeps_only_its_own_list() {
    let mut live = open_with(&two());
    live.answer("open_thread", &thread(&[]));
    // Both answers have arrived, but a newer change supersedes them before the window polls.
    live.rt.update(|s, _| s.changed("thread:th"));
    live.poll();
    let start = std::time::Instant::now();
    while !crate::load::quiet() {
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    live.answer("search_tasks", "@200 OK\n");
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("thread:th"));
    loaded(&mut live);
    assert!(live.shows("You: Still 14?"));
    live.refuse("search_tasks", "Unavailable");
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("tasks"));
    loaded(&mut live);
    assert!(!live.shows("You: Still 14?"));
}

#[test]
fn an_invalid_comment_date_shows_no_time() {
    let mut live = open_with(&[two()[0].replace("2026-09-01T10:00:01Z", "bad")]);
    click(&mut live, "open-comment-c1");
    assert!(live.shows("Still 14?"), "{:?}", live.shown());
    assert!(!live.shown().iter().any(|line| line.contains("Invalid")));
}

#[test]
fn a_thread_no_longer_found_keeps_its_words_but_has_nowhere_to_go() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.answer("search_threads", "[]");
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("conversations"));
    loaded(&mut live);
    assert!(live.shows("Still 14?"));
    click(&mut live, "comment-also");
    assert_eq!(route(&live), "/knowledge/d1");
}

#[test]
fn an_unanswered_anchor_save_leaves_the_reply_waiting() {
    let mut live = open_with(&two());
    click(&mut live, "document-edit");
    live.focus("document-text");
    live.write("More ");
    click(&mut live, "open-comment-c2");
    live.focus("comment-reply");
    live.write("Yes");
    answers(&live, "@200 OK\n");
    live.answer("send_message", r#"{"message":{"id":"m3"}}"#);
    enter(&mut live, true);
    live.settle();
    enter(&mut live, true);
    live.settle();
    assert!(sent(&live.sent(), "send_message").is_empty());
    // Once the text is taken the reply goes, once.
    answers(&live, r#"{"document":{"version":2}}"#);
    for _ in 0..3 {
        live.poll_after(1.1);
        settle(&mut live);
    }
    assert_eq!(sent(&live.sent(), "send_message").len(), 1);
}

#[test]
fn a_failed_document_read_unmounts_the_reply_box() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Half done");
    live.refuse("open_document", "Unavailable");
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| live.shows("Unavailable"));
    live.answer("open_document", &with(&[("body", BODY)]));
    click(&mut live, "failed-retry");
    until(&mut live, |live| live.shows("Still 14?"));
    assert!(!live.shows("Half done"));
}

#[test]
fn a_new_thread_is_found_even_if_its_first_message_is_refused() {
    let mut live = open_with(&two());
    live.answer("search_threads", "[]");
    live.rt
        .update(|s, _| s.navigation.knowledge.changed("conversations"));
    loaded(&mut live);
    let before = sent(&live.sent(), "search_threads").len();
    live.answer("adjust_thread", r#"{"thread":{"id":"made"}}"#);
    live.answer("search_threads", r#"[{"id":"made"}]"#);
    live.refuse("send_message", "No message");
    hover(&mut live, FIRST);
    click(&mut live, "comment-add");
    live.focus("comment-draft");
    live.write("Why");
    enter(&mut live, true);
    until(&mut live, |live| live.shows("No message"));
    loaded(&mut live);
    assert_eq!(sent(&live.sent(), "search_threads").len(), before + 1);
    enter(&mut live, true);
    live.settle();
    assert_eq!(sent(&live.sent(), "adjust_thread").len(), 1);
}

#[test]
fn a_late_answer_does_not_clear_the_reopened_reply() {
    let mut live = open_with(&two());
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("First");
    live.rt.frame(0.);
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    live.click("comment-send");
    live.click("comment-close");
    live.click("open-comment-c1");
    live.focus("comment-reply");
    live.write("Second");
    live.rt.frame(0.);
    assert!(live.shows("Second"));
    live.settle();
    assert_eq!(sent(&live.sent(), "send_message").len(), 1);
    assert!(live.shows("Second"));
}

#[test]
fn a_second_reply_box_can_send_while_the_first_waits() {
    let mut live = open_with(&two());
    live.answer("send_message", r#"{"message":{"id":"m9"}}"#);
    for (id, words) in [("open-comment-c1", "First"), ("open-comment-c2", "Second")] {
        live.click(id);
        live.focus("comment-reply");
        live.write(words);
        live.rt.frame(0.);
        live.click("comment-send");
    }
    live.settle();
    assert_eq!(sent(&live.sent(), "send_message").len(), 2);
    assert!(live.shows("Source?"));
}

#[test]
fn replying_without_an_anchor_does_not_rewrite_the_document() {
    let mut live = open_document(&two(), "[]", &with(&[("body", "Line one.\nLine two.")]));
    click(&mut live, "open-comment-c1");
    live.focus("comment-reply");
    live.write("Where?");
    enter(&mut live, true);
    live.settle();
    assert!(live.shows("Where?"));
    assert!(writes(&live.sent()).is_empty());
    assert!(sent(&live.sent(), "send_message").is_empty());
}

#[test]
fn words_beside_cards_break_to_a_narrow_column_while_written() {
    let mut live = open_with(&two());
    click(&mut live, "document-edit");
    live.rt.set_viewport((360., 800.), 1.);
    settle(&mut live);
    let [_, _, width, _] = rect(&live, "document-text-column");
    assert!(width <= 24.5, "{width}");
}

#[test]
fn a_narrow_window_scrolls_sideways_to_the_document_actions() {
    let mut live = open_with(&two());
    live.rt.update(|s, _| s.sync_sidebar());
    until(&mut live, |l| has(l, "frame"));
    live.rt.set_viewport((600., 800.), 1.);
    settle(&mut live);
    settle(&mut live);
    let right = |l: &Live| {
        let [x, _, w, _] = rect(l, "document-edit");
        x + w
    };
    assert!(right(&live) > 600.);
    live.rt.wheel_xy(450., 30., -1000., 0.);
    settle(&mut live);
    assert!(right(&live) <= 600., "{}", right(&live));
    assert_eq!(rect(&live, "document-page")[2], 252.);
    click(&mut live, "document-edit");
    assert!(has(&live, "document-done"));
    live.rt.wheel_xy(450., 30., 1000., 0.);
    settle(&mut live);
    click(&mut live, "format-link");
    let [x, _, w, _] = rect(&live, "doc-link-box");
    assert!((x + w - 600.).abs() < 1., "right edge {}", x + w);
}

#[test]
fn tab_keeps_the_picked_words_for_a_comment() {
    for writing in [false, true] {
        let mut live = open_with(&two());
        if writing {
            click(&mut live, "document-edit");
        }
        pick_line(&mut live, SECOND);
        assert!(live.shows("Comment"));
        for _ in 0..20 {
            pressed(&mut live, rune::Key::Tab, false);
            assert!(live.shows("Comment"), "{writing} {:?}", live.focused());
            if live.focused().as_deref() == Some("comment-add") {
                break;
            }
        }
        assert_eq!(live.focused().as_deref(), Some("comment-add"));
        pressed(&mut live, rune::Key::Enter, false);
        assert!(has(&live, "comment-cancel"));
    }
}

#[test]
fn shift_tab_reaches_a_box_scrolled_out_of_the_window() {
    for messages in [vec![], two()] {
        let long = format!("{BODY}\n\n{}- [ ] far down", "A line.\n\n".repeat(120));
        let mut live = open_document(&messages, "[]", &with(&[("body", &long)]));
        click(&mut live, "document-edit");
        let [x, y, _, _] = line(&live, FIRST);
        press(&mut live, x + 2., y + 5.);
        pressed(&mut live, rune::Key::Tab, false);
        assert_eq!(live.focused().as_deref(), Some("document-text-check0"));
        pressed(&mut live, rune::Key::Tab, false);
        live.rt.wheel(x, y, 9000.);
        settle(&mut live);
        assert!(!has(&live, "document-text-check0"));
        pressed(&mut live, rune::Key::Tab, true);
        assert_eq!(live.focused().as_deref(), Some("document-text-check0"));
    }
}

#[test]
fn clicking_the_words_after_the_title_and_switching_windows_keeps_the_clicked_place() {
    let mut live = open_with(&[]);
    click(&mut live, "document-edit");
    click(&mut live, "document-title");
    let [x, y, _, h] = line(&live, SECOND);
    press(&mut live, x + 1., y + h / 2.);
    live.rt.window_focus(false);
    live.poll();
    live.rt.window_focus(true);
    live.poll();
    live.write("Still? ");
    settle(&mut live);
    assert!(
        live.shows(&format!("Still? {SECOND}")),
        "{:?}",
        live.shown()
    );
}

#[test]
fn narrow_pages_keep_their_left_padding_even_when_the_margin_overflows() {
    let mut live = open_with(&two());
    click(&mut live, "document-edit");
    live.rt.set_viewport((252., 800.), 1.);
    settle(&mut live);
    settle(&mut live);
    let [x, _, w, _] = rect(&live, "document-text-column");
    assert_eq!(x, 68.);
    assert!(w >= 1.);
    assert!(rect(&live, "document-line")[2] > 0.);
}

#[test]
fn space_on_a_read_only_box_leaves_it_unticked() {
    let mut live = open_document(&[], "[]", &with(&[("body", "- [ ] do this")]));
    for _ in 0..12 {
        pressed(&mut live, rune::Key::Tab, false);
        if live
            .rt
            .elements()
            .iter()
            .any(|e| e.focused && e.role == "checkbox")
        {
            pressed(&mut live, rune::Key::Text(" ".into()), false);
            let tree = live.rt.accessibility_tree();
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == rune::a11y::Role::CheckBox)
                .unwrap();
            assert_eq!(node.toggled(), Some(rune::a11y::Toggled::False));
            return;
        }
    }
    panic!("Tab skipped the checkbox");
}

#[test]
fn a_card_below_the_fold_is_reachable_when_opened_for_writing() {
    let body = format!("{}\n\n## Reasons\n\n- {SECOND}", FIRST.repeat(6));
    let mut live = open_at(
        &two()[1..],
        "[]",
        &with(&[("body", &body)]),
        "/knowledge/d1?edit",
        Some(252.),
    );
    assert!(has(&live, "document-done"));
    assert!(rect(&live, "open-comment-c2")[1] > 800.);
    let mut title = false;
    for _ in 0..20 {
        pressed(&mut live, rune::Key::Tab, false);
        title |= live.focused().as_deref() == Some("document-title");
        if live.focused().as_deref() == Some("open-comment-c2") {
            assert!(title, "Tab skipped the title");
            pressed(&mut live, rune::Key::Enter, false);
            settle(&mut live);
            assert!(live.shows("Source?"));
            return;
        }
    }
    panic!("Tab skipped the comment");
}

#[test]
fn leaving_before_the_window_reads_an_applied_change_preserves_it() {
    let draft = with(&[("body", BODY), ("status", "proposed")]);
    let mut live = open_document(&[proposing("1", "c2", SECOND, AFTER, "")], "[]", &draft);
    click(&mut live, "open-comment-c2");
    answers(&live, r#"{"document":{"version":2}}"#);
    live.answer("adjust_thread", r#"{"thread":{"id":"th"}}"#);
    live.click("comment-apply-1");
    live.focus("document-text");
    live.write("Mine. ");
    live.rt.frame(0.);
    live.work();
    live.serve(Box::new(|action, input, _| {
        if action == "type_document" && body(input)["version"] == 1 {
            let doc = with(&[("body", APPLIED)]).replace(r#""version":1"#, r#""version":2"#);
            return Some(format!(
                r#"={{"ok":false,"problems":[{{"code":"stale","document":{}}}]}}"#,
                body(&doc)["document"]
            ));
        }
        None
    }));
    go(&mut live, "/work/t1");
    live.settle();
    let all = live.sent();
    let last = body(sent(&all, "type_document").last().unwrap());
    assert_eq!(last["body"], format!("Mine. {APPLIED}"));
}
