//! Writing a document through the real screen: when the page opens written, what saves it and
//! when, what is sent, and what stays when a save is not made.

use super::page_tests::{app, body, go, has, loaded, open, says, sent, with};
use crate::navigation::refresh_tests::Live;
use crate::work::tests::until;
use rune::{Key, KeyEvent, Mods};
use serde_json::Value;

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
    type_on(live, words);
}

/// Types `words` where the caret is.
fn type_on(live: &mut Live, words: &str) {
    live.write(words);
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

fn text(live: &Live) -> String {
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
    type_on(&mut live, "And ");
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

    type_in(&mut live, "document-title", " page\u{feff}");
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
    // The editor reads a plain newline as a space, so it must not be written back.
    assert_eq!(text(&live), "Line one. Line two.");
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
    live.rt.update(|s, tx| {
        s.open_destination(crate::navigation::Destination::Plugin, None, tx);
    });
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
    // The version the save made, or the one read again since.
    assert!(matches!(version(&all[2]), Some(2 | 3)));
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
        type_on(&mut live, "Two. ");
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
    type_on(&mut live, "Two. ");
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
    type_on(&mut live, "Two. ");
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
    type_on(&mut live, "Two. ");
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
    let shown = live.shown();
    assert!(
        live.shows("Pricing mine") && !live.shows("Theirs"),
        "{shown:?}"
    );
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

#[path = "writing_tools_tests.rs"]
mod tools;

#[path = "writing_menu_tests.rs"]
mod menu;

fn settle_frames(live: &mut Live) {
    for _ in 0..10 {
        live.rt.frame(0.05);
    }
}

#[test]
fn navigation_writing_clears_when_field_is_gone_and_other_fields_keep_ime() {
    // 1. Done (changing to reading, both immediately and after an in-flight save) clears navigation.writing.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    live.click("document-done");
    live.poll();
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "Done must clear navigation.writing"
    );

    let mut live = editing();
    type_in(&mut live, "document-text", "Saved. ");
    live.click("document-done");
    // Regain focus in document-text while the save is still in flight; finishing Done unmounts it.
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    saves(&mut live);
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "async Done completing while field has focus must clear navigation.writing"
    );

    // 2. Publish (changing to reading after save) clears navigation.writing.
    let mut live = draft();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    live.click("document-publish");
    saves(&mut live);
    live.poll();
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "Publish must clear navigation.writing"
    );

    // 3. Closing the document panel (/knowledge) clears navigation.writing.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    go(&mut live, "/knowledge");
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "closing document panel must clear navigation.writing"
    );

    // 4. Switching to another document clears navigation.writing.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    live.answer(
        "open_document",
        &with(&[("id", "d2"), ("title", "Second"), ("body", "Two.")]),
    );
    go(&mut live, "/knowledge/d2");
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "switching documents must clear navigation.writing"
    );

    // 5. Leaving to another screen clears navigation.writing.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    go(&mut live, "/work/t1");
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "leaving to another screen must clear navigation.writing"
    );

    // 6. Signing out (suspend_screens) clears navigation.writing.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    live.rt.update(|s, _| s.suspend_screens());
    live.rt.frame(0.);
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "sign out must clear navigation.writing"
    );

    // 7. Opening Find clears navigation.writing and Find still takes IME text;
    //    and field::ime never hijacks IME meant for Find or a conversation box.
    let mut live = editing();
    live.focus("document-text");
    assert!(live.rt.state.navigation.writing.is_some());
    live.rt.update(|s, tx| s.show_find(tx));
    live.poll();
    assert!(
        live.rt.state.navigation.writing.is_none(),
        "opening Find must clear navigation.writing"
    );
    assert_eq!(live.focused().as_deref(), Some("find-query"));
    live.rt.update(|s, tx| {
        assert!(
            !crate::field::ime(s, &rune::Ime::Commit("abc".into()), tx),
            "field::ime must not consume IME when Find has focus"
        );
    });
    live.rt
        .ime(rune::Ime::Preedit("nih".into(), Some((3, 3)), Vec::new()));
    live.rt.frame(0.);
    assert!(live.rt.state.find.preediting());
    live.rt.ime(rune::Ime::Commit("你好".into()));
    live.rt.frame(0.);
    assert!(live.shows("你好"), "{:?}", live.shown());
    assert_eq!(text(&live), "Trials run 14 days.");

    // 8. Conversation box still takes IME text after leaving an edited document.
    live.rt.update(|s, tx| s.close_find(tx));
    live.poll();
    live.focus("document-text");
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"th","title":"Chat","kind":"general","resolved":false,"pinned":false},"messages":[],"members":[],"tasks":[]}"#,
    );
    go(&mut live, "/conversations/th");
    until(&mut live, |live| has(live, "message-draft"));
    assert!(live.rt.state.navigation.writing.is_none());
    live.focus("message-draft");
    live.rt.update(|s, tx| {
        assert!(
            !crate::field::ime(s, &rune::Ime::Commit("hi".into()), tx),
            "field::ime must not consume IME in conversation box"
        );
    });
    live.rt
        .ime(rune::Ime::Preedit("a".into(), Some((1, 1)), Vec::new()));
    live.rt.frame(0.);
    live.rt.ime(rune::Ime::Commit("あ".into()));
    live.rt.frame(0.);
    assert!(live.shows("あ"), "{:?}", live.shown());
}

#[test]
fn edit_document_body_matches_old_editor_across_block_types_and_reverts() {
    // 1. Canonical doc: type then Backspace, or type then Undo -> sends nothing.
    for undo in [false, true] {
        let mut live = editing();
        type_in(&mut live, "document-text", "x");
        if undo {
            live.rt.key(KeyEvent {
                key: Key::Command('z'),
                mods: Mods {
                    cmd: true,
                    ..Mods::default()
                },
            });
        } else {
            live.rt.key(KeyEvent {
                key: Key::Backspace,
                mods: Mods::default(),
            });
        }
        live.rt.frame(0.);
        pass(&mut live, 1.3);
        assert!(
            saves(&mut live).is_empty(),
            "canonical revert (undo={undo}) must send nothing"
        );
        live.click("document-done");
        assert!(saves(&mut live).is_empty());
    }

    // 2. Non-canonical docs (bare newlines, images): untouched Done sends nothing,
    //    but typing then undoing/deleting marks dirty and sends normalized old TipTap Markdown.
    for (initial, normalized) in [
        ("Line one.\nLine two.", "Line one. Line two."),
        (
            "Before ![alt](https://example.com/a.png) after",
            "Before after",
        ),
    ] {
        // Untouched Done sends nothing.
        let mut live = written("/knowledge/d1?edit", &with(&[("body", initial)]));
        live.click("document-done");
        live.poll();
        assert!(saves(&mut live).is_empty(), "untouched {initial:?}");

        // Typed then Backspace -> sends normalized bytes, matching old TipTap + Think.tsx.
        let mut live = written("/knowledge/d1?edit", &with(&[("body", initial)]));
        type_in(&mut live, "document-text", "x");
        live.rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods::default(),
        });
        live.rt.frame(0.);
        pass(&mut live, 1.3);
        let all = saves(&mut live);
        assert_eq!(all.len(), 1, "reverted dirty {initial:?}");
        assert_eq!(word(&all[0], "body"), Some(normalized));
    }

    // 3. Block types (tables, checklists, code, nested lists, links, empty) match old TipTap byte-for-byte.
    for (initial, typed, expected) in [
        (
            "| A | B |\n|---|---|\n| 1 | 2 |",
            "X",
            "| XA | B |\n| --- | --- |\n| 1 | 2 |\n",
        ),
        ("- [ ] todo\n  - [x] sub", "X", "- [ ] Xtodo\n\n  - [x] sub"),
        (
            "```rs\nfn main() {}\n```",
            "// ",
            "```rs\n// fn main() {}\n```",
        ),
        ("- a\n  - b\n    1. c", "X", "- Xa\n  - b\n    1. c"),
        (
            "[x](https://example.com) and https://example.org",
            "See ",
            "[See x](https://example.com) and https://example.org",
        ),
        ("", "Hello", "Hello"),
    ] {
        let mut live = written("/knowledge/d1?edit", &with(&[("body", initial)]));
        type_in(&mut live, "document-text", typed);
        pass(&mut live, 1.3);
        let all = saves(&mut live);
        assert_eq!(all.len(), 1, "{initial:?}");
        assert_eq!(word(&all[0], "body"), Some(expected), "{initial:?}");
    }
}

#[test]
fn focus_caret_live_update_long_scroll_with_header_and_two_documents() {
    // 1. Caret survives a live update while editing (both before and after typing).
    let mut live = editing();
    live.focus("document-text");
    for _ in 0..6 {
        live.rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
    }
    live.rt.frame(0.);
    live.answer(
        "open_document",
        &with(&[("title", "Updated title"), ("body", "Other body.")])
            .replace(r#""version":1"#, r#""version":2"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .knowledge
            .opened
            .as_ref()
            .is_some_and(|d| d.version == 2)
    });
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    type_on(&mut live, "!");
    assert_eq!(text(&live), "Trials! run 14 days.");

    // 2. Switching focus between title, text, header button, and Find.
    live.focus("document-title");
    assert_eq!(live.focused().as_deref(), Some("document-title"));
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    live.poll();
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    live.click("document-for");
    assert!(has(&live, "for-everyone"));
    live.focus("document-text");
    assert_eq!(live.focused().as_deref(), Some("document-text"));

    // 3. Long document scrolling to caret inside real document page with detail-head above it.
    let long: String = (0..220)
        .map(|n| format!("Paragraph line {n}\n\n"))
        .collect();
    let mut live = written("/knowledge/d1?edit", &with(&[("body", &long)]));
    live.focus("document-text");
    settle_frames(&mut live);
    live.rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    settle_frames(&mut live);
    let els = live.rt.elements();
    let head = els
        .iter()
        .find(|e| e.key.as_deref() == Some("detail-head"))
        .expect("detail-head")
        .rect;
    let scroll = els
        .iter()
        .find(|e| e.key.as_deref() == Some(crate::design::page::SCROLL))
        .expect("detail-scroll")
        .rect;
    let caret = els
        .iter()
        .find(|e| e.key.as_deref() == Some("caret"))
        .expect("caret highlight")
        .rect;
    assert!(
        head[3] > 30.,
        "header must be present above scroll: {head:?}"
    );
    assert!(
        scroll[1] >= head[1] + head[3] - 1.,
        "scroll must start below header: head={head:?} scroll={scroll:?}"
    );
    assert!(
        caret[1] >= scroll[1] && caret[1] + caret[3] <= scroll[1] + scroll[3],
        "caret {caret:?} must sit inside viewport {scroll:?} below header {head:?}"
    );
    // Scroll back up to top with Cmd+Up and verify caret is below header, not covered by it.
    live.rt.key(KeyEvent {
        key: Key::Up,
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    settle_frames(&mut live);
    let els = live.rt.elements();
    let caret_top = els
        .iter()
        .find(|e| e.key.as_deref() == Some("caret"))
        .expect("caret top")
        .rect;
    assert!(
        caret_top[1] >= scroll[1] && caret_top[1] + caret_top[3] <= scroll[1] + scroll[3],
        "top caret {caret_top:?} must sit inside viewport {scroll:?}"
    );

    // 4. Two documents opened one after another keep separate edits and saves.
    let mut live = draft();
    type_in(&mut live, "document-text", "First edit. ");
    live.answer(
        "open_document",
        &with(&[
            ("id", "d2"),
            ("title", "Second Doc"),
            ("body", "Second body."),
            ("status", "proposed"),
        ]),
    );
    go(&mut live, "/knowledge/d2");
    until(&mut live, |live| live.shows("Second body."));
    type_in(&mut live, "document-text", "Second edit. ");
    live.click("document-done");
    let all = saves(&mut live);
    assert_eq!(all.len(), 2);
    assert_eq!(word(&all[0], "id"), Some("d1"));
    assert_eq!(
        word(&all[0], "body"),
        Some("First edit. Trials run 14 days.")
    );
    assert_eq!(word(&all[1], "id"), Some("d2"));
    assert_eq!(word(&all[1], "body"), Some("Second edit. Second body."));
}

#[test]
fn app_keys_while_text_has_focus_match_old_app() {
    // Open from another page so Back history exists, then test Escape, Cmd+Enter, Cmd+Z,
    // Cmd+B, Cmd+I, arrows, Tab/Shift+Tab.
    let mut live = app(&with(&[("status", "proposed"), ("body", "Hello world")]));
    live.answer("edit_document", MADE);
    go(&mut live, "/work/t1");
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| has(live, "document-done"));
    loaded(&mut live);

    live.focus("document-text");
    // Escape does not leave document or exit edit mode, even with Back history.
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.poll();
    assert!(has(&live, "document-done"));
    assert_eq!(live.focused().as_deref(), Some("document-text"));

    // Arrows + Cmd+B / Cmd+I + Cmd+Z / Cmd+Shift+Z.
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    for _ in 0..5 {
        live.rt.key(KeyEvent {
            key: Key::Right,
            mods: shift,
        });
    }
    live.rt.key(KeyEvent {
        key: Key::Command('b'),
        mods: cmd,
    });
    live.rt.frame(0.);
    assert_eq!(text(&live), "**Hello** world");
    live.rt.key(KeyEvent {
        key: Key::Command('i'),
        mods: cmd,
    });
    live.rt.frame(0.);
    assert_eq!(text(&live), "***Hello*** world");
    live.rt.key(KeyEvent {
        key: Key::Command('z'),
        mods: cmd,
    });
    live.rt.frame(0.);
    assert_eq!(text(&live), "**Hello** world");
    live.rt.key(KeyEvent {
        key: Key::Command('y'),
        mods: cmd,
    });
    live.rt.frame(0.);
    assert_eq!(text(&live), "***Hello*** world");

    // Cmd+Enter inserts a hard break (TipTap Mod-Enter).
    live.rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: cmd,
    });
    live.rt.frame(0.);
    assert_eq!(text(&live), "***Hello***\\\n world");

    // Shift+Tab in plain paragraph moves focus back to document-title.
    live.rt.key(KeyEvent {
        key: Key::Tab,
        mods: shift,
    });
    live.rt.frame(0.);
    assert_eq!(live.focused().as_deref(), Some("document-title"));
    // Tab back to document-text.
    live.rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    live.rt.frame(0.);
    assert_eq!(live.focused().as_deref(), Some("document-text"));
}

#[test]
fn undo_reaches_the_text_from_the_page_once_it_was_typed_in() {
    let mut live = editing();
    let key = |live: &mut Live, key: Key, cmd: bool, shift: bool| {
        let mods = Mods {
            cmd,
            shift,
            ..Mods::default()
        };
        live.rt.key(KeyEvent { key, mods });
        live.rt.frame(0.);
    };
    let before = text(&live);
    // A button's change leaves the browser nothing to undo.
    live.focus("document-text");
    key(&mut live, Key::Command('b'), true, false);
    type_in(&mut live, "document-text", "");
    key(&mut live, Key::Tab, false, false);
    assert_eq!(live.focused().as_deref(), Some("document-line"));
    key(&mut live, Key::Command('z'), true, false);
    assert_eq!(text(&live), before);

    key(&mut live, Key::Tab, false, true);
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    type_in(&mut live, "document-text", "xy");
    let typed = text(&live);
    assert_ne!(typed, before);
    key(&mut live, Key::Tab, false, false);
    key(&mut live, Key::Command('z'), true, false);
    assert_eq!(text(&live), before);
    assert_eq!(live.focused().as_deref(), Some("document-line"));
    // And nothing there does it again.
    key(&mut live, Key::Command('z'), true, true);
    assert_eq!(text(&live), before);
}

#[test]
#[ignore = "a measurement, not a check"]
fn real_page_speed_in_long_document_and_large_table() {
    const PART: &str = "## A heading\n\nA paragraph with **bold**, *italic*, `code` and [a link](https://example.com) that goes on long enough to wrap onto a second line of the page.\n\n- first\n  - nested\n- [ ] a task\n\n| A | B | C |\n|---|---|---|\n| one | two | three |\n\n> a quote\n\n```\nlet x = 1;\n```\n\n";
    let mut long = String::new();
    while long.lines().count() < 5000 {
        long.push_str(PART);
    }
    let row = "| cell | another cell | and a third |\n";
    let table = format!("| A | B | C |\n|---|---|---|\n{}", row.repeat(200));

    for (name, doc_body) in [("long document", long), ("200 row table", table)] {
        let payload = with(&[("status", "proposed"), ("body", &doc_body)]);
        let t0 = std::time::Instant::now();
        let mut live = written("/knowledge/d1", &payload);
        let open_ms = t0.elapsed().as_secs_f64() * 1000.;
        live.focus("document-text");
        settle_frames(&mut live);
        let mut times: Vec<f64> = (0..60)
            .map(|n| {
                let typed = if n % 6 == 5 { " " } else { "a" };
                let start = std::time::Instant::now();
                live.rt.key(KeyEvent {
                    key: Key::Text(typed.into()),
                    mods: Mods::default(),
                });
                live.rt.frame(1. / 60.);
                start.elapsed().as_secs_f64() * 1000.
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "real page {name}: {} lines, open {:.1} ms, key median {:.2} ms, 95th {:.2} ms, worst {:.2} ms",
            doc_body.lines().count(),
            open_ms,
            times[30],
            times[57],
            times[59]
        );
    }
}

#[test]
fn a_live_update_keeps_the_picked_rule_until_done_saves_its_replacement() {
    let mut live = written(
        "/knowledge/d1?edit",
        &with(&[("body", "Before\n\n---\n\nAfter")]),
    );
    type_in(&mut live, "document-text", "Mine. ");
    until(&mut live, |live| has(live, "document-text-r1"));
    live.click("document-text-r1");
    live.answer(
        "open_document",
        &with(&[("body", "Theirs.")]).replace(r#""version":1"#, r#""version":5"#),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .knowledge
            .opened
            .as_ref()
            .is_some_and(|doc| doc.version == 5)
    });
    type_on(&mut live, "Here");
    assert_eq!(text(&live), "Mine. Before\n\nHere\n\nAfter");
    live.click("document-done");
    let all = saves(&mut live);
    assert_eq!(
        word(all.last().unwrap(), "body"),
        Some("Mine. Before\n\nHere\n\nAfter")
    );
}

/// The old app sets no menu of its own and Electron shows none by itself.
#[test]
fn a_right_click_calls_up_no_menu() {
    let right_click = |live: &mut Live, label: &str| {
        let found = live.rt.elements().into_iter().find(|e| {
            e.key.as_deref() == Some(label) || e.text.as_deref().is_some_and(|t| t.contains(label))
        });
        let [x, y, w, h] = found.unwrap_or_else(|| panic!("{label}")).rect;
        live.rt.secondary_down(x + w.min(40.) / 2., y + h / 2.);
        live.rt.secondary_up(x + w.min(40.) / 2., y + h / 2.);
        live.rt.frame(0.);
        live.rt.popup_menu().is_some()
    };
    let mut live = editing();
    assert!(!right_click(&mut live, "document-title"), "a field");
    type_on(&mut live, "Cost");
    assert!(
        !right_click(&mut live, "document-text-t0"),
        "the text written"
    );
    type_on(&mut live, "Weeks");
    assert_eq!(text(&live), "Weeks run 14 days.");
    pass(&mut live, 1.3);
    assert_eq!(word(&saves(&mut live)[0], "title"), Some("Cost"));
    let mut live = open(&with(&[]));
    assert!(!right_click(&mut live, "Trials run"), "text read");
}
