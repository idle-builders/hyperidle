//! The set-up dialogs through the real screens, against a server a test changes.
use super::{Form, Start, User};
use crate::{
    navigation::{Destination, refresh_tests::Live},
    route::Route,
    work::tests::until,
};
use rune::{Ime, Key, KeyEvent, Mods};

const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[{"id":"u","name":"Maya Lin","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"bot","name":"builder","kind":"ai","status":"active","discipline":"Engineering","ownerUserId":"u","teams":[{"id":"t","name":"Product"}]},
{"id":"des","name":"design","kind":"ai","status":"active","discipline":"Design","ownerUserId":"u","teams":[{"id":"t","name":"Product"},{"id":"s","name":"Support"}]}]"#;
const AGENT: &str = r#"{"user":{"id":"bot","name":"builder","kind":"ai","what":"Writes the code","discipline":"Engineering","status":"active","ownerUserId":"u","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[{"id":"doc-af","slot":"agent_file"}]}"#;
const ME: &str = r#"{"user":{"id":"u","name":"Maya Lin","kind":"human","status":"active","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[],"follows":[
{"id":"f1","event":"mention.of_me","objectId":null,"paused":false},
{"id":"f2","event":"task.created","objectId":null,"paused":true},
{"id":"f3","event":"task.changed","objectId":"tk","paused":false}]}"#;
const DOCS: &str = r#"[{"id":"doc-af","title":"Identity","body":"Build things","discipline":"Support","updatedAt":"2030-01-06T10:00:00Z","updatedBy":"u"}]"#;
const WORKFLOWS: &str = r#"[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"bot"},"schedule":"0 9 * * *"}]}]"#;

fn app(user: &str) -> Live {
    let live = Live::new();
    live.answer("open_user", user);
    live.answer("search_users", USERS);
    live.answer("search_tasks", "[]");
    live.answer("search_threads", "[]");
    live.answer("search_sessions", "[]");
    live.answer("search_plugins", "[]");
    live.answer("search_documents", DOCS);
    live.answer("search_workflows", WORKFLOWS);
    live
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.moment = crate::reader::parse_iso_ms(MOMENT);
        s.go(route, tx);
    });
    live.poll();
}

fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn press(live: &mut Live, key: &str) {
    until(live, |live| has(live, key));
    live.click(key);
}

fn address(live: &Live) -> String {
    let history = &live.rt.state.navigation.places.history;
    history.current().to_string()
}

fn there(live: &mut Live, wanted: &str) {
    until(live, |live| address(live) == wanted);
}

fn open(live: &Live) -> bool {
    live.rt.state.navigation.dialog.is_some()
}

fn hit(live: &mut Live, key: Key) {
    live.rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
}

fn tab_to(live: &mut Live, key: &str) {
    assert!(
        (0..100).any(|_| {
            hit(live, Key::Tab);
            live.focused().as_deref() == Some(key)
        }),
        "Tab did not reach {key}"
    );
}

fn user(live: &mut Live, change: impl FnOnce(&mut User)) {
    live.rt.update(|s, _| {
        let Some(open) = &mut s.navigation.dialog else {
            panic!("no dialog")
        };
        let Form::User(user) = &mut open.form else {
            panic!("not the user dialog")
        };
        change(user);
    });
    live.rt.frame(1.);
}

fn start(live: &mut Live, change: impl FnOnce(&mut Start)) {
    live.rt.update(|s, _| {
        let Some(open) = &mut s.navigation.dialog else {
            panic!("no dialog")
        };
        let Form::Start(start) = &mut open.form else {
            panic!("not the start dialog")
        };
        change(start);
    });
    live.rt.frame(1.);
}

/// The requests that change something, oldest first.
fn changes(live: &Live) -> Vec<String> {
    let mut sent = live.sent();
    sent.retain(|r| r.starts_with("edit_"));
    sent
}

#[test]
fn editing_an_agent_saves_what_it_does_and_its_discipline() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    says(
        &mut live,
        &[
            "Edit builder",
            "What everyone sees, and how it is set up.",
            "What it does",
            "Its craft. It gets the documents marked with the same discipline, and no others \
             marked with a different one.",
            "Instructions",
            "Opens as a document, like its skills and memory. You edited it 1 day ago.",
            "Who builder is and how it works",
            "Save",
        ],
    );
    assert!(!live.shows("Works for"), "only asked while adding");

    user(&mut live, |u| {
        assert_eq!(u.name.text, "builder");
        assert_eq!(u.what.text, "Writes the code");
        u.what = rune::TextEdit::new("  Builds, tests and ships. ");
        u.discipline = rune::TextEdit::new("Platform");
    });
    live.answer("edit_user", "{}");
    live.asked();
    press(&mut live, "dialog-done");
    until(&mut live, |live| !open(live));
    assert_eq!(
        changes(&live),
        [r#"edit_user {"id":"bot","what":"Builds, tests and ships.","discipline":"Platform"}"#]
    );
    until(&mut live, |live| {
        live.asked().iter().any(|a| a == "open_user")
    });
}

#[test]
fn a_refusal_keeps_the_dialog_and_what_was_typed() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    user(&mut live, |u| u.name = rune::TextEdit::new("   "));
    press(&mut live, "dialog-done");
    says(&mut live, &["A name, please."]);
    assert_eq!(changes(&live), Vec::<String>::new());

    user(&mut live, |u| {
        u.name = rune::TextEdit::new("Smith");
        u.what = rune::TextEdit::new("");
    });
    live.refuse("edit_user", "That name is taken");
    press(&mut live, "dialog-done");
    says(&mut live, &["That name is taken"]);
    user(&mut live, |u| assert_eq!(u.name.text, "Smith"));
    assert_eq!(
        changes(&live),
        [r#"edit_user {"id":"bot","name":"Smith","what":null,"discipline":"Engineering"}"#]
    );
    // Return on the button that opened it does not open it anew.
    tab_to(&mut live, "person-edit");
    hit(&mut live, Key::Enter);
    user(&mut live, |u| assert_eq!(u.name.text, "Smith"));
}

#[test]
fn a_person_is_asked_about_themselves_in_their_own_words() {
    let mut live = app(ME);
    go(&mut live, "/people/me");
    press(&mut live, "person-edit");
    says(
        &mut live,
        &[
            "Edit yourself",
            "What everyone in the team sees of you.",
            "What you do",
            "Your craft, such as Design or Support.",
            "About you",
            "Opens as a document.",
            "What agents should know when they work with you",
        ],
    );
    live.answer(
        "edit_user",
        r#"{"user":{"id":"u"},"documentIds":[{"id":"doc-new","slot":"agent_file"}]}"#,
    );
    press(&mut live, "dlg-file");
    there(&mut live, "/knowledge/doc-new?edit");
    assert_eq!(changes(&live), [r#"edit_user {"id":"u","identity":""}"#]);
    assert!(!open(&live), "leaving the page closes the dialog");
}

#[test]
fn escape_cancel_and_a_press_outside_close_it_and_composing_does_not() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    for close in ["escape", "cancel", "outside"] {
        press(&mut live, "person-edit");
        says(&mut live, &["Edit builder"]);
        match close {
            "escape" => hit(&mut live, Key::Escape),
            "cancel" => live.click("dialog-cancel"),
            _ => {
                live.rt.pointer_down(5., 5.);
                live.rt.pointer_up(5., 5.);
                live.rt.frame(1.);
            }
        }
        assert!(!open(&live), "{close}");
        assert_eq!(address(&live), "/people/bot");
    }
    press(&mut live, "person-edit");
    live.focus("dlg-name");
    live.rt
        .ime(Ime::Preedit("é".into(), Some((0, 2)), Vec::new()));
    live.rt.frame(1.);
    hit(&mut live, Key::Escape);
    assert!(open(&live), "Escape only ends the composing");
}

#[test]
fn return_in_a_field_sends_the_form() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    live.answer("edit_user", "{}");
    for key in ["dlg-name", "dlg-what", "dlg-discipline"] {
        press(&mut live, "person-edit");
        live.focus(key);
        hit(&mut live, Key::Enter);
        until(&mut live, |live| !open(live));
        assert_eq!(live.focused(), None);
    }
    assert_eq!(changes(&live).len(), 3);
}

#[test]
fn disciplines_in_use_are_offered_while_typing() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    user(&mut live, |u| u.discipline = rune::TextEdit::new(""));
    live.focus("dlg-discipline");
    let discipline = |live: &Live| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("dlg-discipline"))
            .unwrap()
    };
    assert_eq!(discipline(&live).role, "combobox");
    assert_eq!(discipline(&live).expanded, Some(false));
    assert!(!has(&live, "dlg-offer-0"), "not until asked");
    hit(&mut live, Key::Down);
    says(&mut live, &["Design", "Engineering", "Support"]);
    assert_eq!(discipline(&live).expanded, Some(true));
    live.rt.paste("UPP");
    live.rt.frame(1.);
    assert!(has(&live, "dlg-offer-0") && !has(&live, "dlg-offer-1"));
    hit(&mut live, Key::Down);
    hit(&mut live, Key::Enter);
    user(&mut live, |u| assert_eq!(u.discipline.text, "Support"));
    assert!(open(&live) && !has(&live, "dlg-offer-0"));
    assert_eq!(changes(&live), Vec::<String>::new());
    // Escape closes the list first.
    hit(&mut live, Key::Down);
    assert!(has(&live, "dlg-offer-0"));
    hit(&mut live, Key::Escape);
    assert!(open(&live) && !has(&live, "dlg-offer-0"));
}

#[test]
fn adding_someone_asks_who_they_work_for_and_opens_their_page() {
    let mut live = app(ME);
    go(&mut live, "/teams/Product");
    press(&mut live, "team-add-someone");
    says(
        &mut live,
        &[
            "Add someone",
            "An agent. It shows up in the team like everyone else.",
            "Works for",
            "You",
            "A team: anyone in it can hand it work and change how it is set up.",
            "Its instructions are a document. You write them next.",
            "Add",
        ],
    );
    user(&mut live, |u| {
        u.name = rune::TextEdit::new(" Researcher ");
        u.what = rune::TextEdit::new("Reads what competitors ship.");
    });
    live.answer("edit_user", r#"{"user":{"id":"new"}}"#);
    press(&mut live, "dialog-done");
    there(&mut live, "/people/new");
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    there(&mut live, "/teams/Product");
    assert!(!open(&live));
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"kind":"ai","name":"Researcher","what":"Reads what competitors ship.","teams":["Product"],"ownerUserId":"u","identity":""}"#
        ]
    );
}

#[test]
fn a_new_agent_of_the_team_has_no_owner_and_a_team_you_are_not_in_offers_only_itself() {
    let mut live = app(ME);
    go(&mut live, "/teams/Product");
    press(&mut live, "team-add-someone");
    press(&mut live, "dlg-for-1");
    user(&mut live, |u| {
        u.name = rune::TextEdit::new("Scout");
        u.discipline = rune::TextEdit::new("Design");
    });
    live.refuse("edit_user", "No room");
    press(&mut live, "dialog-done");
    says(&mut live, &["No room"]);
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"kind":"ai","name":"Scout","what":null,"discipline":"Design","teams":["Product"],"identity":""}"#
        ]
    );

    let mut live = app(ME);
    go(&mut live, "/teams/Support");
    press(&mut live, "team-add-someone");
    says(&mut live, &["Works for"]);
    assert!(has(&live, "dlg-for-0") && !has(&live, "dlg-for-1"));
    assert!(!live.shows("You"));
    // Going somewhere else drops it.
    go(&mut live, "/teams/Product");
    assert!(!open(&live));
}

#[test]
fn an_agents_reasons_are_listed_added_and_their_document_opens() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-add-start");
    says(
        &mut live,
        &[
            "When builder starts working",
            "A list of reasons. Any one of them starts it.",
            "Someone mentions @builder",
            "it joins that thread",
            "always",
            "Every day at 09:00",
            "it starts “Daily”",
            "Add reasons",
            "Start when",
            "At a time",
            "Add a time",
            "When something happens",
            "A task",
            "is done",
            "Any one of these starts it. Things that happen count anywhere builder can see.",
            "A document with this name. You write it next.",
            "builder reads it every time one of the reasons starts it.",
            "Save",
        ],
    );
    press(&mut live, "dlg-add-time");
    says(
        &mut live,
        &["Every Monday at 08:00", "Every", "on", "at", "Add"],
    );
    press(&mut live, "dlg-day-0");
    live.rt.resolve_popup(Some("Thursday")).unwrap();
    live.rt.frame(1.);
    says(&mut live, &["Every Thursday at 08:00"]);
    press(&mut live, "dlg-event-task.changed:done");
    press(&mut live, "dialog-done");
    says(
        &mut live,
        &["Name what these reasons make it do; that is the document it reads."],
    );
    assert_eq!(changes(&live), Vec::<String>::new());

    start(&mut live, |s| {
        s.name = rune::TextEdit::new(" Pricing check ")
    });
    press(&mut live, "dlg-switch-w1");
    live.answer(
        "edit_workflow",
        r#"[{"id":"w1","steps":[{"documentId":"old"}]},{"id":"w2","steps":[{"documentId":"doc-made"}]}]"#,
    );
    press(&mut live, "dialog-done");
    there(&mut live, "/knowledge/doc-made?edit");
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    there(&mut live, "/people/bot");
    assert!(!open(&live));
    assert_eq!(
        changes(&live),
        [
            r#"edit_workflow {"add":[{"teamId":"t","name":"Pricing check","steps":[{"who":{"type":"agent","agentId":"bot"},"event":"task.changed","filter":{"state":"done"},"prompt":""}]},{"teamId":"t","name":"Pricing check","steps":[{"who":{"type":"agent","agentId":"bot"},"schedule":"0 8 * * 4","prompt":""}]}],"change":[{"id":"w1","paused":true}]}"#
        ]
    );
}

#[test]
fn a_time_can_be_taken_away_and_nothing_changed_sends_nothing() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-add-start");
    press(&mut live, "dlg-add-time");
    press(&mut live, "dlg-often-0");
    live.rt.resolve_popup(Some("month")).unwrap();
    live.rt.frame(1.);
    says(&mut live, &["Every month on day 1 at 08:00"]);
    assert!(!has(&live, "dlg-day-0"));
    press(&mut live, "dlg-remove-0");
    assert!(!has(&live, "dlg-time-0"));
    press(&mut live, "dialog-done");
    assert!(!open(&live));
    assert_eq!(changes(&live), Vec::<String>::new());
}

#[test]
fn your_address_asks_for_what_you_are_told_about() {
    let mut live = app(ME);
    go(&mut live, "/people/me?open=start");
    says(
        &mut live,
        &[
            "What you are told about",
            "A set of reasons. Each one sends you a notification under the bell.",
            "Someone mentions me",
            "A task is created",
            "More reasons",
            "Tell me when",
            "Things that happen count anywhere you can see.",
            "Save",
        ],
    );
    assert_eq!(live.rt.state.navigation.destination, Destination::Person);
    // What you are already told about is not offered again, nor is a state.
    assert!(!has(&live, "dlg-event-task.created"));
    assert!(!has(&live, "dlg-event-task.changed:done"));
    assert!(!live.shows("At a time") && !live.shows("Name"));

    press(&mut live, "dlg-switch-f2");
    press(&mut live, "dlg-event-thread.created");
    live.answer("edit_user", "{}");
    press(&mut live, "dialog-done");
    until(&mut live, |live| !open(live));
    assert_eq!(address(&live), "/people/me");
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"id":"u","follows":{"add":[{"event":"thread.created"}],"change":[{"id":"f2","paused":false}]}}"#
        ]
    );
    // No step back was made for the closing.
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
    assert!(!open(&live));
}

#[test]
fn closing_takes_the_request_out_of_the_address() {
    let mut live = app(ME);
    go(&mut live, "/people/me");
    go(&mut live, "/people/me?open=start");
    says(&mut live, &["What you are told about"]);
    hit(&mut live, Key::Escape);
    assert!(!open(&live));
    assert_eq!(address(&live), "/people/me");
    live.poll();
    assert!(!open(&live));
}

#[test]
fn pausing_an_agent_and_letting_it_work_are_on_its_page() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(&mut live, &["Pause"]);
    live.refuse("edit_user", "Not yours");
    press(&mut live, "person-pause");
    says(&mut live, &["Not yours"]);
    live.answer("edit_user", "{}");
    live.answer(
        "open_user",
        &AGENT.replace(r#""status":"active""#, r#""status":"inactive""#),
    );
    press(&mut live, "person-pause");
    says(&mut live, &["Let it work"]);
    assert!(!live.shows("Not yours"));
    live.answer("open_user", AGENT);
    press(&mut live, "person-pause");
    // "Paused." holds "Pause" too, so wait for the other word to go.
    until(&mut live, |l| !l.shows("Let it work"));
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"id":"bot","status":"inactive"}"#,
            r#"edit_user {"id":"bot","status":"inactive"}"#,
            r#"edit_user {"id":"bot","status":"active"}"#,
        ]
    );
}

#[test]
fn choosing_dark_in_the_app_recolours_the_open_dialog() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-add-start");
    press(&mut live, "dlg-add-time");
    says(&mut live, &["Every Monday at 08:00"]);
    let fill = |l: &Live| {
        l.rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("dlg-reason-name"))
            .unwrap()
            .fill
    };
    let light = fill(&live);
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    live.rt.update(|s, _| s.look = crate::design::Look::Dark);
    live.poll();
    assert_ne!(fill(&live), light);
}

/// As the old app's: opening moves no focus, and Tab walks on from the page into the dialog.
#[test]
fn opening_takes_no_focus_and_tab_reaches_the_fields() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(&mut live, &["Edit"]);
    tab_to(&mut live, "person-edit");
    hit(&mut live, Key::Enter);
    assert!(open(&live));
    assert_eq!(live.focused().as_deref(), Some("person-edit"));
    hit(&mut live, Key::Escape);
    assert_eq!(live.focused().as_deref(), Some("person-edit"));
    hit(&mut live, Key::Enter);
    tab_to(&mut live, "dlg-name");
    let order = [
        "dlg-name",
        "dlg-what",
        "dlg-discipline",
        "dlg-file",
        "dialog-cancel",
        "dialog-done",
    ];
    for key in &order[1..] {
        hit(&mut live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some(*key));
    }
    for key in order.iter().rev().skip(1) {
        live.rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Default::default()
            },
        });
        live.rt.frame(1.);
        assert_eq!(live.focused().as_deref(), Some(*key));
    }
}

#[test]
fn a_missing_team_unmounts_the_form_and_retry_starts_it_fresh() {
    let mut live = app(ME);
    go(&mut live, "/teams/Product");
    says(&mut live, &["Add someone to Product"]);
    press(&mut live, "team-add-someone");
    live.focus("dlg-name");
    live.write("draft");
    live.answer("search_users", "[]");
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["There is no team called Product."]);
    assert!(!has(&live, "dialog"));
    live.answer("search_users", USERS);
    press(&mut live, "failed-retry");
    says(&mut live, &["Add someone"]);
    user(&mut live, |u| assert!(u.name.text.is_empty()));
}

#[test]
fn the_last_discipline_is_visible_and_can_be_picked() {
    let mut live = app(AGENT);
    live.rt.set_viewport((900., 330.), 2.);
    let docs = (0..60)
        .map(|i| format!(r#"{{"discipline":"Craft {i:02}"}}"#))
        .collect::<Vec<_>>();
    live.answer("search_documents", &format!("[{}]", docs.join(",")));
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    user(&mut live, |u| u.discipline = rune::TextEdit::new(""));
    live.focus("dlg-discipline");
    hit(&mut live, Key::Down);
    until(&mut live, |l| has(l, "dlg-offer-61"));
    hit(&mut live, Key::Up);
    let (_, y) = live.rt.find("dlg-offer-61").unwrap();
    assert!(y > 0. && y < 330., "last at {y}");
    press(&mut live, "dlg-offer-61");
    user(&mut live, |u| assert_eq!(u.discipline.text, "Engineering"));
}

#[test]
fn a_late_refusal_belongs_to_the_form_but_success_closes_the_pages_dialog() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    for success in [false, true] {
        press(&mut live, "person-edit");
        live.answer("edit_user", if success { "{}" } else { "!Denied" });
        live.click("dialog-done");
        live.click("dialog-cancel");
        live.click("person-add-start");
        assert!(open(&live));
        until(&mut live, |l| {
            l.rt.state.navigation.places.dialog_writes.is_empty()
        });
        assert!(!live.shows("Denied"));
        assert_eq!(open(&live), !success);
        if !success {
            live.click("dialog-cancel");
        }
    }
}

#[test]
fn a_rename_keeps_the_draft_but_a_missing_user_takes_the_page_away() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    live.answer(
        "open_user",
        &AGENT
            .replace("builder", "renamed")
            .replace("active", "inactive"),
    );
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Edit renamed", "Let it work"]);
    live.refuse("edit_user", "Denied");
    live.click("dialog-done");
    says(&mut live, &["Denied"]);
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"id":"bot","name":"builder","what":"Writes the code","discipline":"Engineering"}"#
        ]
    );
    live.answer("open_user", r#"{"user":null}"#);
    live.rt.update(|s, _| s.changed("users"));
    until(&mut live, |l| !has(l, "dialog"));
    assert!(!has(&live, "person-edit") && !open(&live));
}

#[test]
fn follows_send_empty_lists_and_keep_the_first_switch_order_even_when_toggled_back() {
    let mut live = app(ME);
    live.answer("edit_user", "{}");
    for keys in [
        vec![],
        vec!["dlg-switch-f2", "dlg-switch-f1", "dlg-switch-f2"],
    ] {
        go(&mut live, "/people/me?open=start");
        says(&mut live, &["What you are told about"]);
        for key in keys {
            live.click(key);
        }
        live.click("dialog-done");
        until(&mut live, |l| !open(l));
    }
    assert_eq!(
        changes(&live),
        [
            r#"edit_user {"id":"u","follows":{"add":[],"change":[]}}"#,
            r#"edit_user {"id":"u","follows":{"add":[],"change":[{"id":"f2","paused":true},{"id":"f1","paused":true}]}}"#
        ]
    );
}

#[test]
fn a_switch_alone_survives_a_reread_and_a_refused_save() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-add-start");
    says(&mut live, &["Every day at 09:00"]);
    tab_to(&mut live, "dlg-switch-w1");
    hit(&mut live, Key::Text(" ".into()));
    live.answer("search_workflows", &WORKFLOWS.replace("0 9", "30 10"));
    live.rt.update(|s, _| s.navigation.person.reread());
    says(&mut live, &["Every day at 10:30"]);
    live.refuse("edit_workflow", "No change");
    live.click("dialog-done");
    says(&mut live, &["No change"]);
    assert_eq!(
        changes(&live),
        [r#"edit_workflow {"change":[{"id":"w1","paused":true}]}"#]
    );
}

#[test]
fn find_opens_behind_a_dialog_and_a_workspace_change_discards_the_draft() {
    let mut live = app(AGENT);
    live.rt.update(|s, _| s.sync_sidebar());
    go(&mut live, "/people/bot");
    press(&mut live, "person-edit");
    live.focus("dlg-name");
    live.write("x");
    live.rt.frame(1.);
    assert_eq!(live.focused().as_deref(), Some("dlg-name"));
    user(&mut live, |u| assert_eq!(u.name.text, "builderx"));
    live.rt.update(|s, tx| {
        let event = KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        assert!(crate::sidebar::keys(s, &event, tx));
    });
    // Find opens behind the dialog and takes the keyboard; one Escape closes both.
    until(&mut live, |l| {
        l.rt.state.find.active && has(l, "dialog") && l.focused().as_deref() == Some("find-query")
    });
    user(&mut live, |u| assert_eq!(u.name.text, "builderx"));
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    until(&mut live, |l| !l.rt.state.find.active && !open(l));
    press(&mut live, "person-edit");
    live.rt
        .update(|s, _| s.status.as_mut().unwrap().link.workspace = "elsewhere".into());
    until(&mut live, |l| !open(l));
}

#[test]
fn the_time_is_a_plain_field_read_as_typed_and_return_sends_from_a_closed_select() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    press(&mut live, "person-add-start");
    press(&mut live, "dlg-add-time");
    // A press puts the caret in the old text; it does not take all of it.
    press(&mut live, "dlg-time-0");
    live.write("1");
    live.poll();
    let typed = |live: &mut Live| {
        let mut said = String::new();
        start(live, |s| said = s.times[0].time.text.clone());
        said
    };
    assert_eq!(typed(&mut live).len(), "08:00".len() + 1);
    // The old row reads what is typed, a clock or not.
    start(&mut live, |s| s.times[0].time = rune::TextEdit::new("0900"));
    says(&mut live, &["Every Monday at 900:00"]);
    tab_to(&mut live, "dlg-day-0");
    hit(&mut live, Key::Enter);
    says(
        &mut live,
        &["Name what these reasons make it do; that is the document it reads."],
    );
}

#[test]
fn a_start_sends_the_schedule_it_shows_even_when_the_clock_would_refuse_it() {
    for (typed, words, cron) in [
        ("", "Every Monday at 00:00", "0 0"),
        ("0900", "Every Monday at 900:00", "0 900"),
        ("9:5", "Every Monday at 09:05", "5 9"),
        ("24:00", "Every Monday at 24:00", "0 24"),
        ("abc", "0 NaN * * 1", "0 NaN"),
    ] {
        let mut live = app(AGENT);
        live.answer("edit_workflow", r#"={"ok":false,"problems":[]}"#);
        go(&mut live, "/people/bot");
        press(&mut live, "person-add-start");
        press(&mut live, "dlg-add-time");
        start(&mut live, |s| {
            s.name = rune::TextEdit::new("Demo");
            s.times[0].time = rune::TextEdit::new(typed);
        });
        says(&mut live, &[words]);
        press(&mut live, "dialog-done");
        says(&mut live, &["That did not work.", words]);
        assert!(changes(&live)[0].contains(&format!(r#""schedule":"{cron} * * 1""#)));
    }
}
