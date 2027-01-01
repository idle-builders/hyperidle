//! A document's page through the real screen: what its header says and sends, how it fails and
//! reads again, and what is drawn under it.

use crate::navigation::refresh_tests::Live;
use crate::route::Route;
use crate::work::tests::until;
use serde_json::Value;

const ME: &str = r#"{"user":{"id":"man","kind":"human"},"follows":[]}"#;
const FOLLOWING: &str = r#"{"user":{"id":"man","kind":"human"},"follows":[{"id":"f1","event":"document.changed","objectId":"d1"}]}"#;

/// `open_document`'s answer, with `more` fields of the document.
fn doc(more: &str, followers: u64) -> String {
    format!(
        r#"{{"document":{{"id":"d1","title":"Pricing","icon":"🤔","body":"Trials run 14 days.","format":"markdown","version":1,"discipline":null{more}}},"followers":{followers}}}"#
    )
}

/// The published document with each `(field, words)` put over it.
pub(crate) fn with(fields: &[(&str, &str)]) -> String {
    let mut document: Vec<(&str, Value)> = vec![
        ("id", "d1".into()),
        ("title", "Pricing".into()),
        ("icon", "🤔".into()),
        ("body", "Trials run 14 days.".into()),
        ("format", "markdown".into()),
        ("version", 1u64.into()),
        ("status", "active".into()),
    ];
    for (field, words) in fields {
        document.retain(|(had, _)| had != field);
        document.push((field, (*words).into()));
    }
    let document = Value::Object(document.into_iter().map(|(k, v)| (k.into(), v)).collect());
    format!(r#"{{"document":{document},"followers":0}}"#)
}

pub(super) fn app(document: &str) -> Live {
    let live = Live::new();
    live.answer("open_user", ME);
    live.answer(
        "search_users",
        r#"[{"id":"u1","discipline":"engineering"},{"id":"u2","discipline":null}]"#,
    );
    live.answer(
        "search_documents",
        r#"[{"id":"x","discipline":"Engineering"},{"id":"y","discipline":"Design"}]"#,
    );
    live.answer("open_document", document);
    live
}

pub(super) fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.go(route, tx);
    });
    live.poll();
}

pub(super) fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

pub(super) fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

/// Opens the page and waits for every read to have answered.
pub(super) fn open(document: &str) -> Live {
    let mut live = app(document);
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| {
        has(live, "document-edit") || has(live, "document-done")
    });
    loaded(&mut live);
    live
}

/// Waits for every read of the page under way to have answered and been drawn.
pub(super) fn loaded(live: &mut Live) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        live.work();
        live.poll_after(0.);
        let mut loading = false;
        live.rt
            .update(|s, _| loading = s.navigation.knowledge.loading());
        if !loading {
            break;
        }
        assert!(std::time::Instant::now() < end, "still loading");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    live.poll();
}

pub(super) fn sent<'a>(all: &'a [String], action: &str) -> Vec<&'a str> {
    let start = format!("{action} ");
    all.iter().filter_map(|r| r.strip_prefix(&start)).collect()
}

/// What the server answers to both ways a document is written.
pub(super) fn answers(live: &Live, answer: &str) {
    live.answer("type_document", answer);
    live.answer("edit_document", answer);
}

/// Every write of a document in `all`, oldest first.
pub(super) fn writes(all: &[String]) -> Vec<&str> {
    all.iter()
        .filter_map(|r| {
            let (action, request) = r.split_once(' ')?;
            ["type_document", "edit_document"]
                .contains(&action)
                .then_some(request)
        })
        .collect()
}

pub(super) fn body(request: &str) -> Value {
    crate::local::json(request).unwrap()
}

#[test]
fn a_draft_says_so_and_offers_to_publish() {
    let live = open(&doc(r#","status":"proposed""#, 0));
    for words in [
        "Document",
        "Draft",
        "For everyone",
        "✎ Editing",
        "Done",
        "Publish",
        "🤔",
        "Pricing",
        "Trials run 14 days.",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!has(&live, "document-follow"));
}

#[test]
fn a_published_document_says_who_was_told() {
    for (followers, words) in [
        (0, "Published"),
        (1, "Published · 1 follower told"),
        (3, "Published · 3 followers told"),
    ] {
        let live = open(&doc(r#","status":"active""#, followers));
        assert!(live.shows(words), "{words}: {:?}", live.shown());
        assert!(live.shows("Follow") && !live.shows("Publish"));
    }
}

#[test]
fn a_stale_or_archived_document_says_so_and_can_be_published() {
    for (status, words) in [("stale", "Stale"), ("archived", "Archived")] {
        let live = open(&with(&[("status", status)]));
        assert!(
            live.shows(words) && live.shows("Publish"),
            "{:?}",
            live.shown()
        );
        assert!(!has(&live, "document-follow"));
    }
}

#[test]
fn nothing_the_old_page_lacks_is_shown() {
    let live = open(&doc(r#","status":"active""#, 0));
    let shown = live.shown().join("\n");
    for words in [
        "Path",
        "Sub-documents",
        "Author",
        "Visibility",
        "Revision",
        "Format",
        "Empty document",
        "Load follow status",
        "Save discipline",
        "Close document",
        "Back",
    ] {
        assert!(!shown.contains(words), "{words}: {shown}");
    }
}

#[test]
fn the_list_of_who_it_is_for_names_each_discipline_once_and_saves_at_once() {
    let mut live = open(&doc(r#","status":"active""#, 0));
    live.click("document-for");
    let shown = live.shown();
    let names: Vec<_> = shown
        .iter()
        .filter(|w| w.starts_with("agents marked ") || *w == "all agents get it")
        .collect();
    assert_eq!(
        names,
        [
            "all agents get it",
            "agents marked Design",
            "agents marked engineering"
        ]
    );
    assert!(
        live.shows("Which agents get it as they work. People can read every document either way.")
    );
    live.answer("edit_document", r#"{"document":{"version":2}}"#);
    live.answer("open_document", &with(&[("discipline", "Design")]));
    live.click("for-Design");
    says(&mut live, &["For Design"]);
    assert!(!live.shows("all agents get it"));
    let all = live.sent();
    let written = body(sent(&all, "edit_document")[0]);
    assert_eq!(
        written.get("discipline").and_then(Value::as_str),
        Some("Design")
    );
    assert_eq!(written.get("version").and_then(Value::as_u64), Some(1));
    // The next change is made on the version the last one made.
    live.click("document-for");
    live.click("for-everyone");
    live.settle();
    let all = live.sent();
    let written = body(sent(&all, "edit_document")[1]);
    assert_eq!(written.get("discipline"), Some(&Value::Null));
    assert_eq!(written.get("version").and_then(Value::as_u64), Some(2));
}

#[test]
fn follow_adds_and_removes_and_shows_what_it_reads_back() {
    let mut live = open(&doc(r#","status":"active""#, 0));
    live.answer("edit_user", r#"{}"#);
    live.answer("open_user", FOLLOWING);
    live.click("document-follow");
    says(&mut live, &["Following"]);
    live.answer("open_user", ME);
    live.click("document-follow");
    says(&mut live, &["Follow"]);
    let all = live.sent();
    let writes = sent(&all, "edit_user");
    assert_eq!(
        writes,
        [
            r#"{"id":"man","follows":{"add":[{"event":"document.changed","objectId":"d1"}]}}"#,
            r#"{"id":"man","follows":{"remove":["f1"]}}"#,
        ]
        .map(|w| body(w).to_string())
    );
}

#[test]
fn publish_writes_the_status_and_reads_again() {
    let mut live = open(&doc(r#","status":"proposed""#, 0));
    live.answer("edit_document", r#"{"document":{"version":2}}"#);
    live.answer("open_document", &doc(r#","status":"active""#, 1));
    live.click("document-publish");
    says(&mut live, &["Published · 1 follower told", "Follow"]);
    let all = live.sent();
    let written = body(sent(&all, "edit_document")[0]);
    assert_eq!(
        written.get("status").and_then(Value::as_str),
        Some("active")
    );
}

#[test]
fn a_change_the_server_does_not_make_says_why() {
    let mut live = open(&doc(r#","status":"proposed""#, 0));
    for (answer, words) in [
        ("!Reopen it first.", "Reopen it first."),
        (
            r#"={"ok":false,"problems":[{"code":"x"}]}"#,
            "That did not save.",
        ),
    ] {
        live.answer("edit_document", answer);
        live.click("document-publish");
        says(&mut live, &[words]);
    }
}

#[test]
fn a_document_that_does_not_load_says_why_and_tries_again() {
    let mut live = app("{}");
    live.refuse("open_document", "No such document.");
    go(&mut live, "/knowledge/d1");
    says(
        &mut live,
        &[
            "Document",
            "This document did not load.",
            "No such document.",
        ],
    );
    assert!(!has(&live, "document-edit") && !has(&live, "document-for"));
    live.click("failed-retry");
    says(&mut live, &["Tried again just now. No such document."]);
    live.answer("open_document", &doc(r#","status":"active""#, 0));
    live.click("failed-retry");
    says(&mut live, &["Published"]);
}

#[test]
fn while_it_loads_only_the_chip_shows() {
    let mut live = app(&doc(r#","status":"active""#, 0));
    go(&mut live, "/knowledge/d1");
    // Nothing was answered: no request has been carried out yet.
    assert!(live.shows("Document"));
    assert!(!has(&live, "document-edit") && !has(&live, "document-for"));
}

#[test]
fn it_reads_again_on_its_topics() {
    let mut live = open(&doc(r#","status":"active""#, 0));
    for (topic, action) in [
        ("document:d1", "open_document"),
        ("users", "search_users"),
        ("documents", "search_documents"),
    ] {
        let had = sent(&live.sent(), action).len();
        live.rt.update(move |s, _| s.changed(topic));
        until(&mut live, |live| sent(&live.sent(), action).len() > had);
    }
    live.answer("open_document", &doc(r#","status":"active""#, 2));
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["Published · 2 followers told"]);
}

#[cfg(target_os = "macos")]
#[test]
fn an_app_runs_inside_the_page() {
    let fields = [
        ("format", "html"),
        ("body", "<p>one</p>"),
        ("status", "proposed"),
    ];
    let mut live = open(&with(&fields));
    for words in ["App", "Pricing", "Draft", "✎ Edit the page", "Publish"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert!(!has(&live, "document-for") && !has(&live, "document-follow"));
    assert_eq!(
        live.rt.state.navigation.knowledge.app_page(),
        Some("<p>one</p>")
    );
    live.answer(
        "open_document",
        &with(&[("format", "html"), ("body", "<p>two</p>")]),
    );
    live.rt.update(|s, _| s.changed("document:d1"));
    until(&mut live, |live| {
        live.rt.state.navigation.knowledge.app_page() == Some("<p>two</p>")
    });
    // Another page takes the web view with it.
    go(&mut live, "/knowledge");
    assert_eq!(live.rt.state.navigation.knowledge.app_page(), None);
}

#[test]
fn every_kind_of_block_is_drawn() {
    let body = "# Title\n\n**bold** `code`\n\n- one\n  - two\n\n1. first\n\n- [x] ticked\n\n| Head |\n|---|\n| Cell |\n\n> quoted\n\n---\n\n```\nfn main() {}\n```\n\n<b>raw</b>";
    let live = open(&with(&[("body", body)]));
    for words in [
        "Title",
        "bold code",
        "one",
        "two",
        "1.",
        "first",
        "ticked",
        "Head",
        "Cell",
        "quoted",
        "fn main() {}",
        "<b>raw</b>",
    ] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
}

#[test]
fn unknown_status_has_empty_state_shows_publish_and_hides_follow() {
    let live = open(&with(&[("status", "weird")]));
    assert!(live.shows("Publish"));
    assert!(!has(&live, "document-follow"));
    assert!(!live.shows("Published") && !live.shows("Draft") && !live.shows("Stale"));
}

#[test]
fn for_menu_stays_open_on_outside_click_and_escape_and_matches_case_insensitively() {
    let mut live = open(&with(&[("discipline", "ENGINEERING")]));
    assert!(live.shows("For ENGINEERING"));
    live.click("document-for");
    assert!(live.shows("all agents get it"));
    // Outside click and Escape leave the menu open, matching Think.tsx ForPick.
    live.rt.pointer_down(900., 500.);
    live.rt.pointer_up(900., 500.);
    live.rt.frame(1.);
    assert!(live.shows("all agents get it"));
    live.rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    live.rt.frame(1.);
    assert!(live.shows("all agents get it"));
    // Clicking the button again closes it.
    live.click("document-for");
    assert!(!live.shows("all agents get it"));
}

#[test]
fn page_still_renders_when_me_users_or_tree_fail_to_load() {
    let mut live = Live::new();
    live.refuse("open_user", "nope");
    live.refuse("search_users", "nope");
    live.refuse("search_documents", "nope");
    live.answer("open_document", &doc(r#","status":"active""#, 0));
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| has(live, "document-edit"));
    loaded(&mut live);
    assert!(live.shows("Published") && live.shows("For everyone"));
    assert!(!has(&live, "document-follow"));
    live.click("document-for");
    assert!(live.shows("Everyone") && live.shows("all agents get it"));
}

#[test]
fn follow_failure_reloads_user_without_showing_a_problem_banner() {
    let mut live = open(&doc(r#","status":"active""#, 0));
    let before = sent(&live.sent(), "open_user").len();
    live.refuse("edit_user", "Cannot follow.");
    live.click("document-follow");
    until(&mut live, |live| {
        sent(&live.sent(), "open_user").len() > before
    });
    assert!(!has(&live, "document-problem") && !live.shows("Cannot follow."));
}

#[test]
fn quick_pick_then_publish_and_publish_on_archived_stale_and_app() {
    // Quick changes before the first completes: both send version 1; the second hits stale.
    let mut live = open(&doc(r#","status":"proposed""#, 0));
    live.click("document-for");
    live.answer("edit_document", r#"{"document":{"version":2}}"#);
    live.click("for-Design");
    // Before polling/answering #1, click Publish too.
    live.click("document-publish");
    live.settle();
    let all = live.sent();
    let edits = sent(&all, "edit_document");
    assert_eq!(edits.len(), 2);
    assert_eq!(
        body(edits[0]).get("version").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        body(edits[1]).get("version").and_then(Value::as_u64),
        Some(1)
    );

    // Publishing an HTML app, an archived doc, or a stale doc all send status: "active".
    for fields in [
        vec![
            ("format", "html"),
            ("body", "<p>app</p>"),
            ("status", "proposed"),
        ],
        vec![("status", "archived")],
        vec![("status", "stale")],
    ] {
        let mut live = open(&with(&fields));
        live.answer("edit_document", r#"{"document":{"version":2}}"#);
        live.answer("open_document", &with(&[("status", "active")]));
        live.click("document-publish");
        says(&mut live, &["Published"]);
        let all = live.sent();
        let written = body(sent(&all, "edit_document")[0]);
        assert_eq!(
            written.get("status").and_then(Value::as_str),
            Some("active")
        );
    }
}

#[test]
fn live_update_to_denied_drops_the_document_and_shows_failed() {
    let mut live = open(&doc(r#","status":"active""#, 0));
    assert!(live.shows("Trials run 14 days."));
    live.refuse("open_document", "Forbidden.");
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["This document did not load.", "Forbidden."]);
    assert!(!live.shows("Trials run 14 days."));
}

#[test]
fn only_web_addresses_outside_the_workspace_leave_for_the_browser() {
    let own = "https://team.example.com";
    for (href, leaves) in [
        ("https://example.com", true),
        ("HTTP://example.com/a", true),
        ("https://b\u{fc}cher.example/a", true),
        ("https://team.example.com/knowledge/d1", false),
        ("https://team.example.com:443/x", false),
        ("https://team.example.com:8443/x", true),
        ("http://team.example.com/x", true),
        ("mailto:a@b.c", false),
        ("/think/abc", false),
        ("foo/bar", false),
        ("#x", false),
    ] {
        assert_eq!(super::leaves(own, href), leaves, "{href}");
    }
}

#[test]
fn an_empty_reason_is_not_a_missing_reason() {
    let mut live = app("{}");
    live.refuse("open_document", "");
    go(&mut live, "/knowledge/d1");
    says(&mut live, &["This document did not load."]);
    assert!(!live.shows(crate::load::NO_REASON));
}

#[test]
fn a_failed_read_unmounts_the_audience_menu() {
    let mut live = open(&with(&[("discipline", "Design")]));
    live.click("document-for");
    assert!(live.shows("Everyone"));
    live.refuse("open_document", "Gone");
    live.rt.update(|s, _| s.changed("document:d1"));
    says(&mut live, &["Gone"]);
    live.answer("open_document", &with(&[]));
    live.click("failed-retry");
    says(&mut live, &["Published"]);
    assert!(!live.shows("Everyone"));
}

#[test]
fn an_empty_discipline_is_not_everyone() {
    let mut live = open(&with(&[("discipline", "")]));
    assert!(!live.shows("For everyone"));
    live.click("document-for");
    assert!(live.shows("Everyone"));
}
