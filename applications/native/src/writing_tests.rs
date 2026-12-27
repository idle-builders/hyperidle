//! Writing a document through the real screen: when the page opens written, what saves it and
//! when, what is sent, and what stays when a save is not made.

use super::page_tests::{app, body, go, has, loaded, open, says, sent, with};
use crate::navigation::refresh_tests::Live;
use crate::work::tests::until;
use rune::{Key, KeyEvent, Mods};
use rune_json::Value;

const MADE: &str = r#"{"document":{"version":2}}"#;
const STALE: &str = "Someone else saved this document while you were writing. Your text is still \
                     here: copy it, then reload to see theirs.";

/// Opens a document that comes up written.
fn written(address: &str, document: &str) -> Live {
    let mut live = app(document);
    live.answer("edit_document", MADE);
    go(&mut live, address);
    until(&mut live, |live| has(live, "document-done"));
    loaded(&mut live);
    live
}

fn draft() -> Live {
    written("/knowledge/d1", &with(&[("status", "proposed")]))
}

/// A published document with `✎ Edit` pressed.
fn editing() -> Live {
    let mut live = open(&with(&[]));
    live.answer("edit_document", MADE);
    live.click("document-edit");
    live.poll();
    live
}

fn untitled() -> String {
    with(&[("status", "proposed"), ("title", "Untitled"), ("body", "")])
}

/// Puts `words` at the caret of the field `key`.
fn type_in(live: &mut Live, key: &'static str, words: &str) {
    if live.focused().as_deref() != Some(key) {
        live.focus(key);
    }
    paste(live, words);
}

/// Types `words` where the caret is.
fn paste(live: &mut Live, words: &str) {
    live.rt.paste(words);
    live.rt.frame(0.);
}

/// Lets `seconds` of the window's time pass, then the app's own poll.
fn pass(live: &mut Live, seconds: f64) {
    live.rt.frame(seconds);
    live.rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
}

/// Runs what is queued, takes the answers in, and says what was written so far.
fn saves(live: &mut Live) -> Vec<Value> {
    live.settle();
    sent(&live.sent(), "edit_document")
        .into_iter()
        .map(body)
        .collect()
}

fn word<'a>(request: &'a Value, field: &str) -> Option<&'a str> {
    request.get(field).and_then(Value::as_str)
}

fn version(request: &Value) -> Option<u64> {
    request.get("version").and_then(Value::as_u64)
}

fn writing(live: &Live) -> bool {
    live.rt.state.writing()
}

fn text(live: &Live) -> &str {
    live.rt.state.navigation.knowledge.edit_body_text_for_test()
}

#[test]
fn a_draft_opens_written_with_its_header() {
    let live = draft();
    for words in [
        "Document",
        "Draft",
        "For everyone",
        "✎ Editing",
        "Done",
        "Publish",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!live.shows("✎ Edit") && !live.shows("Follow"));
    assert!(live.shows("🤔") && !live.shows("🤔 Pricing"));
    assert!(has(&live, "document-title") && has(&live, "document-text"));
    assert!(!writing(&live), "nothing was typed yet");
}

#[test]
fn escape_stays_on_the_page_being_written() {
    let mut live = editing();
    type_in(&mut live, "document-text", "Still here. ");
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.poll();
    assert!(has(&live, "document-done"));
    assert_eq!(text(&live), "Still here. Trials run 14 days.");
}

#[test]
fn a_new_document_waits_at_its_empty_title_and_enter_goes_on_into_the_text() {
    let mut live = written("/knowledge/d1", &untitled());
    assert_eq!(live.focused().as_deref(), Some("document-title"));
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    live.poll();
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert!(saves(&mut live).is_empty());
}

#[test]
fn published_documents_open_read_unless_the_address_asks() {
    let live = open(&with(&[]));
    assert!(!has(&live, "document-done") && !has(&live, "document-title"));
    let live = written("/knowledge/d1?edit", &with(&[]));
    assert!(live.shows("✎ Editing") && !live.shows("Follow") && !live.shows("Publish"));
    // An app's draft is shown, not written, unless the address asks.
    let page = [
        ("format", "html"),
        ("body", "<p>Hi</p>"),
        ("status", "proposed"),
    ];
    let live = open(&with(&page));
    assert!(!has(&live, "document-source"));
    let live = written("/knowledge/d1?edit", &with(&page));
    assert!(has(&live, "document-source"));
}

#[test]
fn whether_it_opens_written_is_decided_once() {
    let mut live = open(&with(&[]));
    live.answer(
        "open_document",
        &with(&[("status", "proposed"), ("title", "Again")]),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["🤔 Again", "Draft"]);
    assert!(!has(&live, "document-done"));
    // Done on a draft stays done.
    let mut live = draft();
    live.click("document-done");
    live.answer(
        "open_document",
        &with(&[("status", "proposed"), ("title", "Again")]),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["🤔 Again"]);
    assert!(!has(&live, "document-done"));
}

#[test]
fn what_is_typed_saves_itself_after_typing_stops_and_only_what_changed() {
    let mut live = draft();
    type_in(&mut live, "document-text", "More. ");
    pass(&mut live, 1.0);
    assert_eq!(live.work(), 0, "not yet");
    // Typing again starts the wait over.
    paste(&mut live, "And ");
    pass(&mut live, 1.0);
    assert_eq!(live.work(), 0, "not yet");
    pass(&mut live, 0.3);
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "body"), Some("More. And Trials run 14 days."));
    assert_eq!(word(&all[0], "title"), None);
    assert_eq!(version(&all[0]), Some(1));
    assert!(live.shows("✎ Editing"), "writing goes on");
    pass(&mut live, 2.);
    assert_eq!(live.work(), 0, "saved once");

    type_in(&mut live, "document-title", " page");
    pass(&mut live, 1.3);
    let all = saves(&mut live);
    assert_eq!(word(&all[1], "title"), Some("Pricing page"));
    assert_eq!(word(&all[1], "body"), None);
    assert_eq!(version(&all[1]), Some(2));
}

#[test]
fn done_without_a_change_sends_nothing_and_keeps_the_newlines() {
    let mut live = written(
        "/knowledge/d1?edit",
        &with(&[("body", "Line one.\nLine two.")]),
    );
    assert_eq!(text(&live), "Line one.\nLine two.");
    live.click("document-done");
    live.poll();
    assert!(!has(&live, "document-done") && has(&live, "document-edit"));
    assert!(saves(&mut live).is_empty());
}

#[test]
fn done_saves_and_then_reads() {
    let mut live = editing();
    type_in(&mut live, "document-text", "Now ");
    assert!(writing(&live));
    live.click("document-done");
    assert!(has(&live, "document-done"), "not until the save is made");
    let all = saves(&mut live);
    assert_eq!(word(&all[0], "body"), Some("Now Trials run 14 days."));
    assert!(has(&live, "document-edit") && !writing(&live));
    assert!(live.shows("Now Trials run 14 days."), "{:?}", live.shown());
}

#[test]
fn an_emptied_title_is_not_sent() {
    let mut live = editing();
    live.focus("document-title");
    live.rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    live.rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    });
    pass(&mut live, 1.3);
    assert!(saves(&mut live).is_empty());
    assert!(has(&live, "document-done"));
}

#[test]
fn every_way_off_the_page_saves_what_was_typed() {
    for away in [
        "/knowledge/d2",
        "/knowledge",
        "/work/t1",
        "/people/me",
        "/conversations/th",
    ] {
        let mut live = editing();
        type_in(&mut live, "document-text", "Kept. ");
        go(&mut live, away);
        let all = saves(&mut live);
        assert_eq!(all.len(), 1, "{away}");
        assert_eq!(
            word(&all[0], "body"),
            Some("Kept. Trials run 14 days."),
            "{away}"
        );
        assert!(!writing(&live), "{away}");
    }
    // A screen without an address.
    let mut live = editing();
    type_in(&mut live, "document-text", "Kept. ");
    live.rt.update(|s, tx| s.open_follows(tx));
    assert_eq!(saves(&mut live).len(), 1);
}

#[test]
fn leaving_with_nothing_typed_sends_nothing() {
    let mut live = draft();
    go(&mut live, "/work/t1");
    assert!(saves(&mut live).is_empty());
}

#[test]
fn publish_saves_first_and_a_failed_save_publishes_nothing() {
    let mut live = draft();
    type_in(&mut live, "document-text", "Ready. ");
    live.answer("edit_document", "!Not allowed here.");
    live.click("document-publish");
    says(&mut live, &["Not allowed here."]);
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "status"), None);
    assert!(has(&live, "document-done"));

    live.answer("edit_document", MADE);
    let published =
        with(&[("body", "Ready. Trials run 14 days.")]).replace(r#""version":1"#, r#""version":3"#);
    live.answer("open_document", &published);
    live.click("document-publish");
    says(&mut live, &["Published", "✎ Edit"]);
    let all = saves(&mut live);
    assert_eq!(word(&all[1], "body"), Some("Ready. Trials run 14 days."));
    assert_eq!(word(&all[1], "status"), None);
    assert_eq!(word(&all[2], "status"), Some("active"));
    assert_eq!(version(&all[2]), Some(2));
    assert!(!live.shows("Not allowed here."));
}

#[test]
fn a_publish_goes_through_when_the_page_is_left_while_its_text_is_being_saved() {
    let mut live = draft();
    type_in(&mut live, "document-text", "Ready. ");
    live.click("document-publish");
    go(&mut live, "/work/t1");
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(word(&all[0], "body"), Some("Ready. Trials run 14 days."));
    assert_eq!(word(&all[1], "status"), Some("active"));
    assert_eq!((word(&all[1], "body"), version(&all[1])), (None, Some(2)));
}

#[test]
fn a_save_that_is_not_made_says_why_keeps_the_text_and_is_tried_again() {
    for (answer, words) in [
        (
            r#"={"ok":false,"problems":[{"code":"stale","message":"Stale."}]}"#,
            STALE,
        ),
        ("!Not allowed here.", "Not allowed here."),
    ] {
        let mut live = editing();
        live.answer("edit_document", answer);
        type_in(&mut live, "document-text", "Mine. ");
        pass(&mut live, 1.3);
        saves(&mut live);
        says(&mut live, &[words]);
        assert_eq!(text(&live), "Mine. Trials run 14 days.");
        pass(&mut live, 5.);
        assert_eq!(live.work(), 0, "only a change tries again");
        live.answer("edit_document", MADE);
        type_in(&mut live, "document-text", "Again. ");
        pass(&mut live, 1.3);
        let all = saves(&mut live);
        assert_eq!(version(&all[1]), Some(1));
        assert!(!live.shows(words), "{:?}", live.shown());
    }
}

#[test]
fn a_live_change_leaves_what_is_typed_and_the_version_it_is_built_on() {
    let mut live = editing();
    type_in(&mut live, "document-text", "Mine. ");
    live.answer(
        "open_document",
        &with(&[("body", "Theirs."), ("title", "Their title")])
            .replace(r#""version":1"#, r#""version":5"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    // The untouched title follows.
    until(&mut live, |live| {
        let shown = live.rt.state.navigation.knowledge.opened.as_ref();
        shown.is_some_and(|doc| doc.version == 5)
    });
    assert!(live.shows("Their title"), "{:?}", live.shown());
    assert_eq!(text(&live), "Mine. Trials run 14 days.");
    pass(&mut live, 1.3);
    let all = saves(&mut live);
    assert_eq!(version(all.last().unwrap()), Some(1));
}

#[test]
fn typing_while_a_save_is_out_loses_nothing_and_does_not_conflict() {
    for end in [false, true] {
        let mut live = editing();
        type_in(&mut live, "document-text", "One. ");
        pass(&mut live, 1.3);
        // The save is queued, not yet run.
        paste(&mut live, "Two. ");
        if end {
            live.click("document-done");
        } else {
            pass(&mut live, 1.3);
        }
        let all = saves(&mut live);
        assert_eq!(all.len(), 2, "end {end}");
        assert_eq!(version(&all[0]), Some(1));
        assert_eq!(version(&all[1]), Some(2));
        assert_eq!(word(&all[1], "body"), Some("One. Two. Trials run 14 days."));
        assert!(!live.shows(STALE));
        assert_eq!(has(&live, "document-done"), !end);
    }
    // Leaving while a save is out sends what came after it, once.
    let mut live = editing();
    type_in(&mut live, "document-text", "One. ");
    pass(&mut live, 1.3);
    paste(&mut live, "Two. ");
    go(&mut live, "/work/t1");
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(version(&all[1]), Some(2));
    // And nothing more when nothing came after.
    let mut live = editing();
    type_in(&mut live, "document-text", "One. ");
    pass(&mut live, 1.3);
    go(&mut live, "/work/t1");
    assert_eq!(saves(&mut live).len(), 1);
}

#[test]
fn done_that_is_overtaken_by_typing_saves_that_too_before_it_ends() {
    let mut live = editing();
    type_in(&mut live, "document-text", "One. ");
    live.click("document-done");
    live.focus("document-text");
    paste(&mut live, "Two. ");
    live.work();
    live.poll();
    let all = saves(&mut live);
    assert_eq!(
        word(all.last().unwrap(), "body"),
        Some("One. Two. Trials run 14 days.")
    );
    assert!(!has(&live, "document-done"));
}

#[test]
fn a_title_alone_counts_as_writing_until_it_is_saved() {
    let mut live = editing();
    type_in(&mut live, "document-title", "!");
    assert!(writing(&live));
    pass(&mut live, 1.3);
    saves(&mut live);
    assert!(!writing(&live));
    // Text counts until Done, saved or not.
    type_in(&mut live, "document-text", "x");
    pass(&mut live, 1.3);
    saves(&mut live);
    assert!(writing(&live));
}

fn app_page() -> String {
    with(&[
        ("format", "html"),
        ("body", "<p>Hi</p>"),
        ("status", "proposed"),
    ])
}

fn editing_app() -> Live {
    let mut live = open(&app_page());
    live.answer("edit_document", MADE);
    live.click("document-edit");
    live.poll();
    live
}

#[test]
fn an_apps_page_is_written_in_its_box_and_saved_only_on_done() {
    let mut live = editing_app();
    for words in ["App", "Pricing", "✎ Editing the page", "Done", "Publish"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!live.shows("✎ Edit the page") && !has(&live, "document-title"));
    assert!(!writing(&live));
    type_in(&mut live, "document-source", "<b>");
    assert!(writing(&live));
    pass(&mut live, 5.);
    assert_eq!(live.work(), 0);
    live.click("document-done");
    let all = saves(&mut live);
    assert_eq!(word(&all[0], "body"), Some("<b><p>Hi</p>"));
    assert_eq!(word(&all[0], "status"), None);
    assert!(has(&live, "document-edit") && !writing(&live));
}

#[test]
fn an_apps_publish_sends_page_and_state_at_once_and_leaving_drops_the_page() {
    let mut live = editing_app();
    type_in(&mut live, "document-source", "<b>");
    live.click("document-publish");
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "body"), Some("<b><p>Hi</p>"));
    assert_eq!(word(&all[0], "status"), Some("active"));
    assert!(!has(&live, "document-source"));

    let mut live = editing_app();
    type_in(&mut live, "document-source", "<b>");
    go(&mut live, "/work/t1");
    assert!(saves(&mut live).is_empty());
}

#[test]
fn for_pick_while_editing_sends_only_discipline_and_advances_version() {
    let mut live = editing();
    type_in(&mut live, "document-text", "Drafting. ");
    // Pick a discipline immediately (before the 1.2s autosave delay).
    for key in ["document-for", "for-Design"] {
        let (x, y) = live.rt.find(key).expect(key);
        live.rt.pointer_down(x, y);
        live.rt.pointer_up(x, y);
        live.rt.frame(0.1);
    }
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "discipline"), Some("Design"));
    assert_eq!(word(&all[0], "body"), None);
    assert_eq!(version(&all[0]), Some(1));
    // Autosave afterwards uses version 2, so nothing conflicts.
    pass(&mut live, 1.3);
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(word(&all[1], "body"), Some("Drafting. Trials run 14 days."));
    assert_eq!(version(&all[1]), Some(2));
}

#[test]
fn unchanged_or_unanswered_saves_send_nothing_extra_and_keep_state() {
    // Unchanged body after typing and backspacing sends nothing and does not reload or clear problem.
    let mut live = editing();
    live.answer("edit_document", "!Nope.");
    type_in(&mut live, "document-text", "x");
    pass(&mut live, 1.3);
    saves(&mut live);
    says(&mut live, &["Nope."]);
    let reads_before = sent(&live.sent(), "open_document").len();
    live.focus("document-text");
    live.rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    });
    live.rt.frame(0.);
    pass(&mut live, 1.3);
    assert_eq!(live.work(), 0, "reverted text sends nothing");
    assert_eq!(sent(&live.sent(), "open_document").len(), reads_before);
    assert!(live.shows("Nope."));

    // Unanswered save (non-JSON / server drop) says nothing, stays editing, does not endlessly retry.
    let mut live = editing();
    live.answer("edit_document", "@502 Bad Gateway\nnot json");
    type_in(&mut live, "document-text", "Hold. ");
    live.click("document-done");
    saves(&mut live);
    assert!(has(&live, "document-done"));
    assert!(!has(&live, "document-problem"));
    assert_eq!(text(&live), "Hold. Trials run 14 days.");
    pass(&mut live, 5.);
    assert_eq!(live.work(), 0);
}

#[test]
fn double_done_while_saving_sends_each_change_once_and_partial_publish_keeps_saved_text() {
    // Clicking Done twice while a save is in flight sends only the one follow-up save.
    let mut live = editing();
    type_in(&mut live, "document-text", "One. ");
    live.click("document-done");
    live.focus("document-text");
    paste(&mut live, "Two. ");
    live.click("document-done");
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(word(&all[0], "body"), Some("One. Trials run 14 days."));
    assert_eq!(word(&all[1], "body"), Some("One. Two. Trials run 14 days."));
    assert!(!has(&live, "document-done"));

    // Publish whose body save succeeds (v2) then status fails keeps body saved and shows why.
    let mut live = draft();
    type_in(&mut live, "document-text", "Saved. ");
    live.click("document-publish");
    // Run only step 1 (body save succeeds -> v2).
    assert_eq!(live.work(), 1);
    live.answer("edit_document", "!Cannot publish yet.");
    live.poll();
    // Now step 2 (status: active) is queued and fails.
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(word(&all[0], "body"), Some("Saved. Trials run 14 days."));
    assert_eq!(word(&all[1], "status"), Some("active"));
    assert_eq!(version(&all[1]), Some(2));
    assert!(has(&live, "document-done"));
    assert!(live.shows("Cannot publish yet."));
    // Leaving now sends nothing because the body is already saved.
    go(&mut live, "/work/t1");
    assert_eq!(saves(&mut live).len(), 2);
}

#[test]
fn reconnect_still_saves_on_leave_and_session_change_does_not_save() {
    // Reconnecting on a new boot id (same person) still saves on leave with the current session.
    let mut live = editing();
    type_in(&mut live, "document-text", "After reconnect. ");
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().link.boot = "boot-2".into();
    });
    go(&mut live, "/work/t1");
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(
        word(&all[0], "body"),
        Some("After reconnect. Trials run 14 days.")
    );

    // Another person signing in / session ending suspends without sending the old person's text.
    let mut live = editing();
    type_in(&mut live, "document-text", "Private. ");
    live.rt.update(|s, _| s.suspend_screens());
    assert!(saves(&mut live).is_empty());

    // Find overlay does not leave or save; Back leaves and saves.
    let mut live = editing();
    go(&mut live, "/work/t1");
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| has(live, "document-edit"));
    loaded(&mut live);
    live.click("document-edit");
    live.poll();
    type_in(&mut live, "document-text", "Via back. ");
    live.rt.update(|s, tx| s.show_find(tx));
    live.poll();
    live.rt.update(|s, tx| s.close_find(tx));
    live.poll();
    assert!(saves(&mut live).is_empty());
    assert!(has(&live, "document-done"));
    live.rt.update(|s, tx| assert!(s.back(tx)));
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "body"), Some("Via back. Trials run 14 days."));
}

#[test]
fn title_tab_undo_and_live_updates_behave_as_old() {
    let mut live = written("/knowledge/d1", &untitled());
    assert_eq!(live.focused().as_deref(), Some("document-title"));
    live.rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    live.poll();
    assert_eq!(live.focused().as_deref(), Some("document-text"));

    // Cmd+A, Backspace, Cmd+Z in title restores the text and saves it when changed.
    let mut live = editing();
    type_in(&mut live, "document-title", " v2");
    live.rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    live.rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    });
    live.rt.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    live.rt.frame(0.);
    pass(&mut live, 1.3);
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "title"), Some("Pricing v2"));

    // A live title update while typed in keeps what was typed.
    let mut live = editing();
    type_in(&mut live, "document-title", " mine");
    live.answer(
        "open_document",
        &with(&[("title", "Theirs")]).replace(r#""version":1"#, r#""version":3"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .knowledge
            .opened
            .as_ref()
            .is_some_and(|d| d.version == 3)
    });
    assert!(live.shows("Pricing mine") && !live.shows("Theirs"));
}

#[test]
fn reopening_a_draft_opens_writing_again_while_same_doc_stays_reading() {
    let mut live = draft();
    live.click("document-done");
    live.poll();
    assert!(!has(&live, "document-done"));
    // Clicking the same document again stays reading.
    go(&mut live, "/knowledge/d1");
    assert!(!has(&live, "document-done"));
    // Leaving and coming back opens the draft writing again.
    go(&mut live, "/work/t1");
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| has(live, "document-done"));
}

#[test]
fn app_source_unchanged_live_updates_long_typing_and_scroll_caret() {
    // Done unchanged (even after typing and backspacing) sends nothing.
    let mut live = editing_app();
    live.click("document-done");
    live.poll();
    assert!(has(&live, "document-edit") && saves(&mut live).is_empty());

    let mut live = editing_app();
    type_in(&mut live, "document-source", "x");
    live.rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    });
    live.rt.frame(0.);
    live.click("document-done");
    live.poll();
    assert!(has(&live, "document-edit") && saves(&mut live).is_empty());

    // Live change BEFORE typing updates the source box; AFTER typing keeps what was typed.
    let mut live = editing_app();
    live.answer(
        "open_document",
        &with(&[
            ("format", "html"),
            ("body", "<p>Live</p>"),
            ("status", "proposed"),
        ])
        .replace(r#""version":1"#, r#""version":2"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["<p>Live</p>"]);
    type_in(&mut live, "document-source", "!");
    live.answer(
        "open_document",
        &with(&[
            ("format", "html"),
            ("body", "<p>Other</p>"),
            ("status", "proposed"),
        ])
        .replace(r#""version":1"#, r#""version":3"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .knowledge
            .opened
            .as_ref()
            .is_some_and(|d| d.version == 3)
    });
    assert!(live.shows("!<p>Live</p>"));
    live.click("document-done");
    let all = saves(&mut live);
    assert_eq!(all.len(), 1);
    assert_eq!(word(&all[0], "body"), Some("!<p>Live</p>"));
    assert_eq!(version(&all[0]), Some(3));

    // Very long HTML source: typing is fast and moving/typing keeps the caret inside the box.
    let mut long = String::with_capacity(140_000);
    for i in 0..2000 {
        long.push_str(&format!(
            "<p>Line {i:04}: some html content for testing long source editing speed.</p>\n"
        ));
    }
    let mut live = open(&with(&[
        ("format", "html"),
        ("body", &long),
        ("status", "active"),
    ]));
    live.click("document-edit");
    live.poll();
    live.focus("document-source");
    // Jump to end of the 2000-line source and type; measure typing latency and verify caret is in view.
    live.rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    live.rt.frame(1. / 60.);
    let started = std::time::Instant::now();
    for ch in "<!-- end -->".chars() {
        live.rt.key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
        live.rt.frame(1. / 60.);
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "long app source typing took {:?}",
        started.elapsed()
    );
    let els = live.rt.elements();
    let vp = els
        .iter()
        .find(|e| e.key.as_deref() == Some("document-source-box"))
        .unwrap()
        .rect;
    let caret = els
        .iter()
        .find(|e| e.key.as_deref() == Some("document-source"))
        .unwrap()
        .caret
        .expect("focused source caret");
    assert!(
        caret[1] >= vp[1] - 1. && caret[1] + caret[3] <= vp[1] + vp[3] + 1.,
        "caret {caret:?} outside viewport {vp:?}"
    );
}
