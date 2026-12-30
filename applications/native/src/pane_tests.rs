use crate::{
    navigation::{Destination, refresh_tests::Live},
    route::Route,
};
use std::{
    thread,
    time::{Duration, Instant},
};

const PAGE: &str = "<title>Price</title><p>one</p>";

fn document(title: &str, format: &str, body: &str) -> String {
    format!(
        r#"{{"document":{{"id":"d","title":"{title}","format":"{format}","body":"{body}"}},"ancestors":[],"children":[]}}"#
    )
}

/// The app signed in with a sidebar, so the frame has columns.
fn app() -> Live {
    let mut live = Live::new();
    live.rt.update(|s, _| {
        s.adopt_history();
        s.sync_sidebar();
    });
    live.answer("open_document", &document("Price", "html", PAGE));
    live.rt.set_viewport((1440., 900.), 2.);
    live.poll();
    live
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.go(route, tx);
    });
    live.poll();
}

fn address(live: &Live) -> String {
    live.rt
        .state
        .navigation
        .places
        .history
        .current()
        .to_string()
}

/// Polls until the pane shows what it should.
fn until(live: &mut Live, what: &str, mut done: impl FnMut(&Live) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done(live) {
        assert!(Instant::now() < end, "no {what}: {:?}", live.shown());
        thread::sleep(Duration::from_millis(5));
        live.poll();
    }
}

fn painted(live: &mut Live, text: &str) {
    until(live, text, |live| live.shows(text));
}

fn has(live: &Live, key: &str) -> bool {
    live.rt
        .elements()
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn rect(live: &Live, key: &str) -> [f32; 4] {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
        .rect
}

fn page(live: &Live) -> Option<&str> {
    live.rt.state.pane.as_ref()?.page()
}

#[test]
fn the_address_opens_the_pane_and_close_takes_only_it_away() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    assert!(
        live.rt.state.reader.is_thread("th"),
        "the page stays the page"
    );
    assert_eq!(live.rt.state.navigation.destination, Destination::Home);
    painted(&mut live, "Price");
    assert!(live.shows("App") && live.shows("Open as a page") && live.shows("Close"));
    assert!(has(&live, "app-frame"));
    assert_eq!(page(&live), Some(PAGE));

    live.click("app-close");
    live.poll();
    assert_eq!(address(&live), "/conversations/th");
    assert!(!has(&live, "app-close") && live.rt.state.pane.is_none());
    assert!(live.rt.state.reader.is_thread("th"));

    // Close is a new entry: back opens the pane again, forward closes it.
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/conversations/th?app=d");
    painted(&mut live, "Price");
    live.rt.update(|s, tx| assert!(s.forward(tx)));
    live.poll();
    assert_eq!(address(&live), "/conversations/th");
    assert!(live.rt.state.pane.is_none());
}

#[test]
fn another_app_replaces_the_pane_and_open_as_a_page_leaves_it() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    live.answer("open_document", &document("Other", "html", "<p>two</p>"));
    go(&mut live, "/conversations/th?app=e");
    assert_ne!(page(&live), Some(PAGE), "nothing of the last app is left");
    painted(&mut live, "Other");
    assert_eq!(page(&live), Some("<p>two</p>"));

    live.click("app-open-page");
    live.poll();
    assert_eq!(address(&live), "/knowledge/e");
    assert!(live.rt.state.pane.is_none());
    assert_eq!(live.rt.state.navigation.destination, Destination::Knowledge);
}

#[test]
fn what_is_being_written_beside_the_pane_stays() {
    let mut live = app();
    go(&mut live, "/work/t");
    // The first reads of the sidebar and the page are out before the pane opens.
    let mut first = Vec::new();
    until(&mut live, "first reads", |live| {
        live.work();
        first.extend(live.asked());
        ["search_tasks", "open_task"]
            .iter()
            .all(|read| first.iter().any(|a| a == read))
    });
    go(&mut live, "/work/t?app=d");
    painted(&mut live, "Price");
    live.click("app-close");
    live.poll();
    assert_eq!(address(&live), "/work/t");
    // Neither opening nor closing read the task list or the task again.
    live.settle();
    let again = live.asked();
    assert!(
        again
            .iter()
            .all(|a| !a.ends_with("tasks") && a != "open_task"),
        "the page was read again: {again:?}"
    );

    // A document being edited keeps its unsent text.
    live.write_in("d1");
    live.answer("open_document", &document("Price", "html", PAGE));
    live.rt
        .update(|s, _| s.navigation.knowledge.edit_body_for_test("unsent"));
    go(&mut live, "/knowledge/d1?app=d");
    painted(&mut live, "Price");
    live.click("app-close");
    live.poll();
    assert_eq!(
        live.rt.state.navigation.knowledge.edit_body_text_for_test(),
        "unsent"
    );
}

#[test]
fn each_kind_of_thing_that_is_no_app_says_so() {
    let mut live = app();
    live.answer("open_document", &document("Notes", "markdown", "words"));
    go(&mut live, "/work?app=d");
    painted(&mut live, "“Notes” is a document, not an app.");

    live.answer(
        "search_tasks",
        r#"[{"id":"t","title":"Ship","description":"words","descriptionFormat":"markdown"}]"#,
    );
    go(&mut live, "/work?app=task:t");
    painted(&mut live, "“Ship” has no app.");
    assert!(!live.shows("Open as a page"));

    live.answer(
        "open_thread",
        r#"{"messages":[{"id":"m","type":"plain","payload":{"text":"words"}},{"id":"x","type":"plain","payload":{"redacted":true,"format":"html","text":"<p>gone</p>"}}]}"#,
    );
    go(&mut live, "/work?app=message:th:m");
    painted(&mut live, "This message is not an app.");
    assert!(!live.shows("Open as a page"));
    go(&mut live, "/work?app=message:th:x");
    painted(&mut live, "This message is not an app.");
}

#[test]
fn a_task_and_a_message_run_their_page() {
    let mut live = app();
    live.answer(
        "search_tasks",
        r#"[{"id":"t","title":"Ship","description":"<title>Sketch</title>","descriptionFormat":"html"}]"#,
    );
    go(&mut live, "/work?app=task:t");
    painted(&mut live, "Sketch");
    assert_eq!(page(&live), Some("<title>Sketch</title>"));

    live.answer(
        "open_thread",
        r#"{"messages":[{"id":"m","type":"plain","payload":{"format":"html","text":"<p>no title</p>"}}]}"#,
    );
    go(&mut live, "/work?app=message:th:m");
    until(&mut live, "message page", |l| {
        page(l) == Some("<p>no title</p>")
    });
    assert_eq!(live.rt.state.pane.as_ref().unwrap().title(), "App");
}

#[test]
fn a_failed_read_says_why_and_can_be_tried_again() {
    let mut live = app();
    live.fail("open_document");
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"th","computedTitle":"Thread"},"messages":[]}"#,
    );
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "This app did not load.");
    assert!(!has(&live, "app-frame"));
    live.click("app-failed-retry");
    until(&mut live, "tried again", |l| {
        l.shown()
            .iter()
            .any(|t| t.starts_with("Tried again just now. "))
    });
    live.answer("open_document", &document("Price", "html", PAGE));
    live.click("app-failed-retry");
    painted(&mut live, "Price");
    assert!(has(&live, "app-frame") && !live.shows("This app did not load."));
}

#[test]
fn failed_conversation_and_side_pane_keep_separate_try_again_buttons() {
    let mut live = app();
    live.refuse("open_thread", "Thread gone");
    live.refuse("open_document", "Doc gone");
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "This thread did not load.");
    painted(&mut live, "This app did not load.");
    assert!(has(&live, "failed-retry") && has(&live, "app-failed-retry"));
    // Focus and clicks on the side pane's Try again target only the side pane.
    live.focus("app-failed-retry");
    assert_eq!(live.focused().as_deref(), Some("app-failed-retry"));
    live.asked();
    live.click("app-failed-retry");
    painted(&mut live, "Tried again just now. Doc gone");
    assert!(
        !live.shows("Tried again just now. Thread gone"),
        "thread must not have retried"
    );
    // Clicking the conversation's Try again recovers only the conversation.
    live.answer(
        "open_thread",
        r#"{"thread":{"id":"th","computedTitle":"Recovered"},"messages":[]}"#,
    );
    live.click("failed-retry");
    painted(&mut live, "Recovered");
    assert!(live.shows("This app did not load."));
}

#[test]
fn a_change_to_what_is_shown_is_read_again() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    assert!(live.rt.state.topics().contains("document:d"));
    live.asked();
    live.rt.update(|s, _| s.changed("document:other"));
    live.answer(
        "open_document",
        &document("Price now", "html", "<p>new</p>"),
    );
    live.rt.update(|s, _| s.changed("document:d"));
    painted(&mut live, "Price now");
    assert_eq!(page(&live), Some("<p>new</p>"));
    assert_eq!(
        live.asked()
            .iter()
            .filter(|a| *a == "open_document")
            .count(),
        1,
        "only its own topic reads it again"
    );

    go(&mut live, "/work?app=task:t");
    assert!(live.rt.state.topics().contains("task:t"));
    go(&mut live, "/work?app=message:th:m");
    assert!(live.rt.state.topics().contains("thread:th"));
    go(&mut live, "/work");
    assert!(!live.rt.state.topics().contains("thread:th"));
}

#[test]
fn another_person_takes_the_pane_away() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    // What another person's arrival does (main.rs `poll`).
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().user = "other".into();
        s.sidebar = None;
        s.adopt_history();
        s.sync_sidebar();
    });
    live.poll();
    assert!(live.rt.state.pane.is_none() && !live.shows("Price"));
}

/// CSS `348px minmax(320px, 1fr) minmax(360px, 1fr)`, overflowing where the window is narrower.
#[test]
fn the_three_columns_are_as_wide_as_the_old_grid_gives_them() {
    for (window, screen, pane) in [
        (1440., 546., 546.),
        (1100., 376., 376.),
        (1040., 332., 360.),
        (900., 320., 360.),
    ] {
        let mut live = app();
        live.rt.set_viewport((window, 800.), 2.);
        go(&mut live, "/conversations/th?app=d");
        painted(&mut live, "Price");
        let (mid, right) = (rect(&live, "screen"), rect(&live, "app-column"));
        assert_eq!(mid[0], 348., "{window}");
        assert_eq!((mid[2], right[2]), (screen, pane), "{window}");
        assert_eq!(right[0], 348. + screen, "{window}");
    }
}

#[test]
fn bare_addresses_keep_or_drop_the_pane_as_the_old_shell_did() {
    let mut live = app();
    // Knowledge has no first item to go to: the pane stays beside its empty page.
    go(&mut live, "/knowledge?app=d");
    painted(&mut live, "Price");
    assert_eq!(address(&live), "/knowledge?app=d");
    // Bare conversations open the first one, without the pane.
    live.answer(
        "search_threads",
        r#"[{"id":"first","computedTitle":"First","lastActiveAt":"2030-01-07T09:00:00Z"}]"#,
    );
    live.rt.update(|s, _| {
        s.sidebar.as_mut().unwrap().data.reload();
    });
    go(&mut live, "/conversations?app=d");
    until(&mut live, "first conversation", |l| {
        address(l) == "/conversations/first"
    });
    assert!(live.rt.state.pane.is_none());
}

#[test]
fn a_task_app_opens_beside_the_task_which_stays_scrolled() {
    let mut live = app();
    let notes = "line\\n".repeat(80);
    live.answer(
        "open_task",
        &format!(
            r#"{{"task":{{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","description":"<title>Sketch</title>","descriptionFormat":"html","doneWhen":[],"state":"accepted","dependencies":null,"threadId":"th","notes":"{notes}","reasons":[],"paused":null,"need":null,"updatedAt":"v1"}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}},"threadId":"th"}}"#
        ),
    );
    live.answer(
        "search_tasks",
        r#"[{"id":"t1","title":"Ship","description":"<title>Sketch</title>","descriptionFormat":"html"}]"#,
    );
    go(&mut live, "/work/t1");
    painted(&mut live, "Sketch");
    let top = rect(&live, "task-app-t1")[1];
    live.rt.wheel(900., 500., -60.);
    for _ in 0..60 {
        live.rt.frame(1. / 60.);
    }
    let scrolled = rect(&live, "task-app-t1")[1];
    assert!(scrolled != top, "the task scrolled");

    live.click("task-app-t1");
    live.poll();
    assert_eq!(address(&live), "/work/t1?app=task%3At1");
    painted(&mut live, "Sketch");
    assert_eq!(rect(&live, "task-app-t1")[1], scrolled);
    live.click("app-close");
    live.poll();
    assert_eq!(address(&live), "/work/t1");
    assert_eq!(rect(&live, "task-app-t1")[1], scrolled);
}

#[test]
fn sign_out_and_workspace_change_take_the_pane_away() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    // Workspace change takes the pane away.
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().link.workspace = "other-ws".into();
        s.navigation.places = Default::default();
        s.sidebar = None;
        s.adopt_history();
        s.sync_sidebar();
    });
    live.poll();
    assert!(live.rt.state.pane.is_none() && !live.shows("Price"));

    // Sign-out takes the pane away.
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    live.rt.update(|s, _| {
        s.status = Err("Signed out");
        s.navigation.places = Default::default();
        s.sidebar = None;
    });
    live.poll();
    assert!(live.rt.state.pane.is_none() && !live.shows("Price"));
}

#[test]
fn reopening_the_same_app_does_not_push_history_or_reload_the_page() {
    let mut live = app();
    go(&mut live, "/work/t");
    go(&mut live, "/work/t?app=d");
    painted(&mut live, "Price");
    live.asked();
    live.rt.update(|s, tx| {
        s.open_app(crate::route::AppRef::Document("d".into()), tx);
    });
    live.poll();
    assert_eq!(address(&live), "/work/t?app=d");
    assert!(!live.rt.state.pane.as_ref().unwrap().load.pending());
    assert!(
        !live
            .asked()
            .iter()
            .any(|request| request == "open_document"),
        "same app should not reload"
    );
    // One Back returns straight to /work/t (no duplicate entry).
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/work/t");
}

#[test]
fn bare_work_with_app_redirects_to_first_task_and_drops_the_pane() {
    let mut live = app();
    live.answer(
        "search_tasks",
        r#"[{"id":"t1","teamId":"team-1","title":"First task","state":"in_progress","updatedAt":"2030-01-07T09:00:00Z","position":1}]"#,
    );
    live.rt.update(|s, _| {
        s.sidebar.as_mut().unwrap().data.reload();
    });
    go(&mut live, "/work?app=d");
    until(&mut live, "first task", |l| address(l) == "/work/t1");
    assert!(live.rt.state.pane.is_none());
}

#[test]
fn menus_and_dialogs_over_the_pane_occlude_its_native_view() {
    use crate::design::surfaces;
    use rune::{Cx, El, Env, NativeView, Runtime, col, el, text};
    struct S {
        slot: NativeView,
        dialog: bool,
        dark: bool,
    }
    fn v(s: &S, cx: &mut Cx<S>) -> El {
        let t = crate::design::apply(crate::design::Look::System, s.dark, false);
        crate::design::controls::defaults(cx, t);
        let pane = el()
            .key("app-frame")
            .absolute(895., 51.)
            .size(545., 849.)
            .fill(t.surface)
            .native_view_under(&s.slot);
        let overlay = if s.dialog {
            surfaces::dialog(
                surfaces::Dialog {
                    title: "Dialog",
                    sub: "Over pane",
                    done: "OK",
                    aside: None,
                    problem: None,
                    body: vec![text("Body")],
                },
                |_: &mut S, _| {},
                |_: &mut S, _| {},
            )
        } else {
            el().absolute(1300., 120.)
                .w(240.)
                .h(40.)
                .child(surfaces::menu(
                    "Menu",
                    Some(240.),
                    [surfaces::menu_row("m1", true, "One", "1")],
                ))
        };
        col().w_full().h_full().child(pane).child(overlay)
    }
    let mut rt = Runtime::new(
        S {
            slot: NativeView::new(),
            dialog: false,
            dark: false,
        },
        v,
        (1440., 900.),
        Env::new(false, 2.),
    );
    rt.frame(0.);
    let glass = super::glass(&rt, &rt.native_views()[0]);
    assert_eq!(glass.len(), 1, "{:?}", rt.native_views()[0].occluders);
    let [x, y, w, _, r] = glass[0];
    assert_eq!([x, y, w, r], [405., 111., 240., crate::design::theme().r]);
    rt.update(|s, _| {
        s.dialog = true;
        s.dark = true;
    });
    rt.frame(0.05);
    rt.frame(1.);
    let areas = super::glass(&rt, &rt.native_views()[0]);
    assert_eq!(areas.len(), 1, "{:?}", rt.native_views()[0].occluders);
    assert!(areas[0][0] < 0., "dialog straddles the page edge");
}

#[test]
fn a_refusal_without_a_message_keeps_the_last_app_running() {
    let mut live = app();
    go(&mut live, "/conversations/th?app=d");
    painted(&mut live, "Price");
    live.answer("open_document", r#"={"ok":false,"problems":[]}"#);
    live.rt.update(|s, _| s.pane.as_mut().unwrap().reload());
    until(&mut live, "refusal", |live| {
        !live.rt.state.pane.as_ref().unwrap().load.pending()
    });
    assert_eq!(page(&live), Some(PAGE));
    assert!(!has(&live, "app-failed"));
}

#[test]
fn empty_html_leaves_an_empty_heading_and_no_frame() {
    let mut live = app();
    live.answer(
        "search_tasks",
        r#"[{"id":"t","title":"Ship","description":"","descriptionFormat":"html"}]"#,
    );
    go(&mut live, "/work?app=task:t");
    painted(&mut live, "“Ship” has no app.");
    assert_eq!(live.rt.state.pane.as_ref().unwrap().title(), "");
    live.answer(
        "open_thread",
        r#"{"messages":[{"id":"m","type":"plain","payload":{"format":"html","text":""}}]}"#,
    );
    go(&mut live, "/work?app=message:th:m");
    painted(&mut live, "This message is not an app.");
    assert_eq!(live.rt.state.pane.as_ref().unwrap().title(), "");
}
