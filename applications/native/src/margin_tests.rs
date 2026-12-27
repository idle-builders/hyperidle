//! The comments of a document through the real screen (document.spec.ts): in the margin, open,
//! replied to, hidden, resolved, and handed off as a task.

use crate::knowledge::page_tests::{body, go, loaded, sent, with};
use crate::navigation::refresh_tests::Live;
use crate::work::tests::until;
use rune_json::Value;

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
    let mut live = Live::new();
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
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| {
        live.shows("Hide comments") || has(live, "document-comments")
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
    assert!(sent(&all, "edit_document").is_empty(), "nothing to save");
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
    live.answer("edit_document", r#"{"document":{"version":2}}"#);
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
    assert!(at("edit_document ") < at("send_message "), "{all:?}");
    assert!(at("edit_document ").is_some(), "{all:?}");
    let written = body(sent(&all, "send_message")[0]);
    let spot = written.get("anchor").unwrap().get("spot").unwrap();
    let start = (BODY.find(SECOND).unwrap() + " More".len()) as u64;
    assert_eq!(spot.get("start").and_then(Value::as_u64), Some(start));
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
        live.answer("edit_document", answer);
        live.click("open-comment-c1");
        live.focus("comment-reply");
        live.write("Answer");
        live.rt.frame(0.);
        live.click("comment-send");
        go(&mut live, "/conversations/th");
        settle(&mut live);
        assert_eq!(sent(&live.sent(), "edit_document").len(), 1);
        assert_eq!(sent(&live.sent(), "send_message").len(), expected);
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
