//! The task page through the real screen, against a server whose answers a test changes.
use super::tests::until;
use crate::{navigation::Destination, navigation::refresh_tests::Live, route::Route};
use std::time::{Duration, Instant};

pub(super) const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[{"id":"man","name":"Maya Lin","kind":"human"},{"id":"run","name":"Claude for Finn","kind":"ai","run":true,"status":"active"}]"#;

/// A task as the server gives it, with `more` fields after the usual ones.
pub(super) fn task(id: &str, more: &str, children: &[String]) -> String {
    format!(
        r#"{{"id":"{id}","title":"Title {id}","ownerAgentId":"man","state":"in_progress","threadId":"th-{id}","createdAt":"2029-12-29T10:00:00Z","updatedAt":"2030-01-07T09:00:00Z"{more},"children":[{}]}}"#,
        children.join(",")
    )
}

pub(super) fn view(task: &str, ancestors: &str) -> String {
    let children = task.find(r#""children":["#).unwrap();
    let children = &task[children..task.len() - 1];
    format!(r#"{{"task":{task},{children},"ancestors":[{ancestors}]}}"#)
}

/// A root with a finished part, one that waits, and one with subtasks.
fn launch() -> String {
    let done = task(
        "done",
        r#","state":"done","completedAt":"2029-12-29T10:00:00Z","outcomeSummary":"Shipped it\n\nTold Sam""#,
        &[],
    )
    .replace(r#""state":"in_progress","#, "");
    let asks = task(
        "asks",
        r#","need":"input","notes":"Waiting on a price""#,
        &[],
    );
    let later = task(
        "later",
        r#","state":"hold","dependencies":"[\"asks\"]","description":"""#,
        &[],
    )
    .replace(r#""state":"in_progress","#, "");
    task(
        "root",
        r#","description":"Keep it **short**","workflowId":"wf","workflowStepId":"two","doneWhen":[{"id":"d","what":"Names the day","by":"review","state":"open","how":null}],"reasons":[{"id":"r","kind":"decision","what":"Send early","state":"made","why":"Billing"}],"notes":"Half done""#,
        &[done, asks, later],
    )
}

pub(super) fn address(live: &Live) -> String {
    let history = &live.rt.state.navigation.places.history;
    history.current().to_string()
}

pub(super) fn app() -> Live {
    let live = Live::new();
    live.answer("search_users", USERS);
    live.answer("search_sessions", "[]");
    live.answer("search_documents", "[]");
    live.answer("open_user", r#"{"user":{"id":"u"},"follows":[]}"#);
    live.answer(
        "search_workflows",
        r#"[{"id":"wf","name":"Launch","steps":[{"id":"one"},{"id":"two"}]}]"#,
    );
    live.answer("open_task", &view(&launch(), ""));
    live
}

pub(super) fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.moment = crate::reader::parse_iso_ms(MOMENT);
        s.go(route, tx);
    });
    live.poll();
}

/// Waits for every one of `words` to be on screen.
pub(super) fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

#[test]
fn a_whole_task_says_where_it_stands() {
    let mut live = app();
    go(&mut live, "/work/root");
    says(
        &mut live,
        &[
            "Task",
            "1 of 3 done",
            "Title root",
            "One of three parts are done. One needs input.",
            "Step 2 of 2 of",
            "Launch",
            "Keep it short",
            "Parts",
            "1 of 3 done · 1 needs input",
            "Decisions and assumptions",
            "Done when",
            "1 needs a review",
            "Summary",
            "by Maya · updated 1h ago",
            "Half done",
            "Conversation",
            "also in Conversations",
            "Maya owns this",
        ],
    );
    assert!(live.rt.find("crumb-task").is_none());
}

#[test]
fn a_part_shows_under_its_task_and_its_own_address_leads_there() {
    let mut live = app();
    live.answer(
        "open_task",
        &view(&task("done", "", &[]), &task("root", "", &[])),
    );
    go(&mut live, "/work/done");
    // The part's own answer is on its way before the task's is set.
    // No poll in between: that would follow the answer before the task's is set.
    let end = Instant::now() + Duration::from_secs(10);
    while !live.sent().iter().any(|r| r.starts_with("open_task ")) {
        assert!(Instant::now() < end, "the part was never asked for");
        std::thread::sleep(Duration::from_millis(5));
    }
    live.answer("open_task", &view(&launch(), ""));
    says(
        &mut live,
        &["Title root", "Done 9 days ago. It closed by itself."],
    );
    assert_eq!(address(&live), "/work/root?part=done");
    assert!(live.rt.find("crumb-task").is_some());
    says(
        &mut live,
        &[
            "by Maya · written when it finished, 9 days ago",
            "Shipped it",
            "Told Sam",
        ],
    );

    // Picking another part, then the whole task, reads the task no further.
    live.asked();
    live.click("work-part-later");
    says(
        &mut live,
        &[
            "Waits for “Title asks”. It starts by itself when that is done.",
            "No summary yet. It has not started.",
        ],
    );
    assert_eq!(address(&live), "/work/root?part=later");
    live.click("work-part-asks");
    says(
        &mut live,
        &[
            "Maya stopped to ask a question, and waits for the answer.",
            "Needs input",
        ],
    );
    live.click("crumb-task");
    says(
        &mut live,
        &["One of three parts are done. One needs input."],
    );
    assert_eq!(address(&live), "/work/root");
    assert!(!live.asked().iter().any(|a| a == "open_task"));

    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/work/root?part=asks");
    says(&mut live, &["Waiting on a price"]);
}

#[test]
fn a_run_on_a_part_and_a_change_elsewhere_show_as_they_happen() {
    let mut live = app();
    go(&mut live, "/work/root?part=asks");
    says(&mut live, &["Waiting on a price"]);
    live.answer(
        "open_task",
        &view(
            &task(
                "root",
                "",
                &[task("asks", "", &[]).replace(r#""man""#, r#""run""#)],
            ),
            "",
        ),
    );
    live.answer(
        "search_sessions",
        r#"[{"id":"s","taskId":"asks","agentId":"run","state":"running"}]"#,
    );
    live.rt.update(|s, _| {
        s.changed("task:root");
        s.changed("sessions:running");
    });
    says(
        &mut live,
        &[
            "Claude for Finn is working on this.",
            "Claude for Finn owns this",
            "0 of 1 done",
        ],
    );
}

#[test]
fn a_task_that_does_not_load_says_why_and_tries_again() {
    let mut live = app();
    live.refuse("open_task", "No task with that id.");
    go(&mut live, "/work/root");
    says(
        &mut live,
        &["Task", "This task did not load.", "No task with that id."],
    );
    assert!(!live.shows("Title root"));
    live.click("failed-retry");
    says(&mut live, &["Tried again just now. No task with that id."]);
    live.answer("open_task", &view(&launch(), ""));
    live.click("failed-retry");
    says(&mut live, &["Title root"]);
    assert!(!live.shows("This task did not load."));
}

#[test]
fn an_app_as_a_description_opens_beside_the_task() {
    let mut live = app();
    let page = task(
        "root",
        r#","descriptionFormat":"html","description":"<title>Picker</title><p>x</p>""#,
        &[],
    );
    live.answer("open_task", &view(&page, ""));
    live.answer("search_tasks", &format!("[{page}]"));
    go(&mut live, "/work/root");
    says(&mut live, &["Picker", "Open beside →"]);
    live.click("task-app-root");
    live.poll();
    assert_eq!(address(&live), "/work/root?app=task%3Aroot");
}

#[test]
fn the_workflow_line_names_a_removed_step_and_opens_the_workflow() {
    let mut live = app();
    let made = task("root", r#","workflowId":"wf","workflowStepId":"gone""#, &[]);
    live.answer("open_task", &view(&made, ""));
    go(&mut live, "/work/root");
    says(&mut live, &["A removed step of", "Launch"]);
    live.click("task-workflow");
    live.poll();
    assert_eq!(address(&live), "/workflows/wf");
    assert_eq!(live.rt.state.navigation.destination, Destination::Workflows);
}

#[test]
fn the_conversation_link_leaves_for_the_conversation_and_back_returns() {
    let mut live = app();
    go(&mut live, "/work/root?part=asks");
    says(&mut live, &["Waiting on a price"]);
    live.click("task-conversation");
    assert_eq!(address(&live), "/conversations/th-asks");
    live.rt.update(|s, tx| assert!(s.back(tx)));
    says(&mut live, &["Waiting on a price"]);
}

#[test]
fn grandchild_unknown_root_part_and_removed_part_follow_the_old_router() {
    let mut live = app();
    let grand = task("grand", r#","notes":"Deep leaf""#, &[]);
    let mid = task("mid", "", &[grand]);
    let root = task("root", r#","notes":"Whole root""#, &[mid]);
    live.answer(
        "open_task",
        &view(
            &task("grand", "", &[]),
            &format!("{},{}", task("root", "", &[]), task("mid", "", &[])),
        ),
    );
    let route = Route::parse("/work/grand");
    live.rt.update(move |s, tx| {
        s.moment = crate::reader::parse_iso_ms(MOMENT);
        s.go(route, tx);
    });
    // Wait without polling so lead_to_top cannot fire before the root answer is set.
    let end = Instant::now() + Duration::from_secs(10);
    while !live.sent().iter().any(|r| r.starts_with("open_task ")) {
        assert!(Instant::now() < end, "the grandchild was never asked for");
        std::thread::sleep(Duration::from_millis(5));
    }
    live.answer("open_task", &view(&root, ""));
    says(&mut live, &["Title root", "Title grand", "Deep leaf"]);
    assert_eq!(address(&live), "/work/root?part=grand");
    assert!(live.rt.find("crumb-task").is_some());
    assert!(live.rt.find("crumb-mid").is_some());
    // Replace history: Back leaves for /conversations, never loops back to /work/grand.
    live.rt.update(|s, tx| assert!(s.back(tx)));
    assert_eq!(address(&live), "/conversations");
    live.rt.update(|s, tx| assert!(s.forward(tx)));
    says(&mut live, &["Title grand", "Deep leaf"]);

    // ?part= of a task not in the tree shows root without crumbs and drops bogus topic.
    go(&mut live, "/work/root?part=missing");
    says(&mut live, &["Whole root"]);
    assert_eq!(address(&live), "/work/root?part=missing");
    assert!(live.rt.find("crumb-task").is_none());
    assert!(
        !live
            .rt
            .state
            .navigation
            .work
            .topics()
            .iter()
            .any(|t| t == "task:missing"),
        "bogus topic kept: {:?}",
        live.rt.state.navigation.work.topics()
    );

    // ?part=<root> shows root without crumbs and does not double-reload search_users on task:root.
    go(&mut live, "/work/root?part=root");
    says(&mut live, &["Whole root"]);
    assert!(live.rt.find("crumb-task").is_none());
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .work
            .open
            .as_ref()
            .and_then(|o| o.users.as_ref())
            .and_then(|u| u.data())
            .is_some()
    });
    let before_open = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("open_task "))
        .count();
    let before_users = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("search_users "))
        .count();
    live.rt.update(|s, _| s.changed("task:root"));
    until(&mut live, |live| {
        live.sent()
            .iter()
            .filter(|r| r.starts_with("open_task "))
            .count()
            > before_open
            && live
                .sent()
                .iter()
                .filter(|r| r.starts_with("search_users "))
                .count()
                > before_users
            && live
                .rt
                .state
                .navigation
                .work
                .open
                .as_ref()
                .is_some_and(|o| {
                    o.view.data().is_some() && o.users.as_ref().and_then(|u| u.data()).is_some()
                })
    });
    let after_users = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("search_users "))
        .count();
    assert_eq!(after_users - before_users, 1, "sent: {:?}", live.sent());

    // Removing the open part while viewing it falls back to root and drops its topic.
    go(&mut live, "/work/root?part=grand");
    says(&mut live, &["Deep leaf"]);
    assert!(
        live.rt
            .state
            .navigation
            .work
            .topics()
            .iter()
            .any(|t| t == "task:grand")
    );
    live.answer(
        "open_task",
        &view(&task("root", r#","notes":"After removal""#, &[]), ""),
    );
    live.rt.update(|s, _| s.changed("task:root"));
    says(&mut live, &["After removal"]);
    assert!(live.rt.find("crumb-task").is_none());
    assert!(
        !live
            .rt
            .state
            .navigation
            .work
            .topics()
            .iter()
            .any(|t| t == "task:grand"),
        "removed part topic kept: {:?}",
        live.rt.state.navigation.work.topics()
    );
}

#[test]
fn reads_match_old_page_and_second_failure_resets_tried() {
    let mut live = app();
    // 1. Failing task does not make extra search_users or search_sessions reads.
    live.refuse("open_task", "Gone.");
    go(&mut live, "/work/nope");
    says(&mut live, &["This task did not load.", "Gone."]);
    let extras: Vec<_> = live
        .sent()
        .into_iter()
        .filter(|r| !r.starts_with("open_task "))
        .collect();
    assert!(extras.is_empty(), "extra reads on failed task: {extras:?}");

    // 2. Retry -> succeeds -> later second read fails -> does NOT say "Tried again just now."
    live.click("failed-retry");
    says(&mut live, &["Tried again just now. Gone."]);
    live.answer("open_task", &view(&launch(), ""));
    live.click("failed-retry");
    says(&mut live, &["Title root", "Launch"]);
    live.refuse("open_task", "Down again.");
    live.rt.update(|s, _| s.changed("task:nope"));
    says(&mut live, &["This task did not load.", "Down again."]);
    assert!(
        !live.shows("Tried again just now. Down again."),
        "stale tried flag leaked across success: {:?}",
        live.shown()
    );

    // 3. Recover, then reload open_task: reads that hang on open_task are NOT started again.
    live.answer("open_task", &view(&launch(), ""));
    live.click("failed-retry");
    says(&mut live, &["Title root", "Launch"]);
    until(&mut live, |live| {
        live.rt
            .state
            .navigation
            .work
            .open
            .as_ref()
            .is_some_and(|o| {
                o.users.as_ref().and_then(|u| u.data()).is_some()
                    && o.running.as_ref().and_then(|r| r.data()).is_some()
                    && o.workflow.as_ref().and_then(|(_, w)| w.data()).is_some()
            })
    });
    let before_open = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("open_task "))
        .count();
    let before_workflows = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("search_workflows "))
        .count();
    live.rt.update(|s, _| s.changed("task:nope"));
    until(&mut live, |live| {
        live.sent()
            .iter()
            .filter(|r| r.starts_with("open_task "))
            .count()
            > before_open
            && live
                .rt
                .state
                .navigation
                .work
                .open
                .as_ref()
                .is_some_and(|o| o.view.data().is_some())
    });
    let after_workflows = live
        .sent()
        .iter()
        .filter(|r| r.starts_with("search_workflows "))
        .count();
    assert_eq!(
        after_workflows,
        before_workflows,
        "workflow re-read on open_task answer: {:?}",
        live.sent()
    );

    // 4. Workflow rename shows after reconnect reread.
    live.answer(
        "search_workflows",
        r#"[{"id":"wf","name":"Launch v2","steps":[{"id":"one"},{"id":"two"}]}]"#,
    );
    live.rt.update(|s, _| s.navigation.work.reread());
    says(&mut live, &["Launch v2"]);
}

#[test]
fn a_write_in_flight_never_lets_address_and_page_disagree() {
    let mut live = app();
    let t1 = task(
        "t1",
        r#","state":"accepted","workflowId":"wf","workflowStepId":"one""#,
        &[],
    )
    .replace(r#""state":"in_progress","#, "");
    live.answer("open_task", &view(&t1, ""));
    go(&mut live, "/work/t1");
    says(&mut live, &["Title t1", "Launch"]);
    live.click("lifecycle-pause");
    assert!(live.rt.state.navigation.work.held());

    // Trying to leave via workflow link, another task, or conversation keeps both address and page.
    live.click("task-workflow");
    live.click("task-conversation");
    live.rt.update(|s, tx| {
        s.go(Route::task("other"), tx);
        s.go(Route::conversation("c1"), tx);
    });
    assert_eq!(address(&live), "/work/t1");
    assert_eq!(
        live.rt.state.navigation.work.task_id().as_deref(),
        Some("t1")
    );

    // Even if open_task returns an ancestor while the write is in flight, address must not jump.
    // Poll without running live.work() so the in-flight write stays pending while open_task answers.
    live.answer("open_task", &view(&t1, &task("top", "", &[])));
    live.rt.update(|s, _| s.changed("task:t1"));
    let end = Instant::now() + Duration::from_secs(10);
    while !live
        .rt
        .state
        .navigation
        .work
        .open
        .as_ref()
        .and_then(|o| o.view.data())
        .and_then(|v| v.get("ancestors"))
        .and_then(|a| a.as_array())
        .is_some_and(|a| !a.is_empty())
    {
        assert!(
            Instant::now() < end,
            "open_task ancestor answer never arrived"
        );
        live.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(live.rt.state.navigation.work.held());
    assert_eq!(address(&live), "/work/t1");
    assert_eq!(
        live.rt.state.navigation.work.task_id().as_deref(),
        Some("t1")
    );
    assert!(live.shows("Title t1"));

    // Once the write finishes, the pending redirect to the ancestor runs cleanly.
    live.answer("edit_task", &t1);
    live.answer("open_task", &view(&task("top", "", &[t1]), ""));
    says(&mut live, &["Title top", "Title t1"]);
    assert_eq!(address(&live), "/work/top?part=t1");
}

#[test]
fn descriptions_handle_rich_text_links_blank_and_html_on_part() {
    let mut live = app();
    let html_part = task(
        "phtml",
        r#","descriptionFormat":"html","description":"<title>Part app</title><meta name=\"description\" content=\"Inside part\">""#,
        &[],
    );
    let blank_part = task("pblank", r#","description":"   \n\t  ""#, &[]);
    let rich_root = task(
        "root",
        r#","description":"Intro **bold** *italic* `code` [Doc](/knowledge/d1) [Web](https://example.com/x)\n- first item\n- second item\n> quoted line""#,
        &[html_part, blank_part],
    );
    live.answer("open_task", &view(&rich_root, ""));
    live.answer(
        "search_tasks",
        &format!(
            "[{}]",
            task(
                "phtml",
                r#","descriptionFormat":"html","description":"<title>Part app</title>""#,
                &[]
            )
        ),
    );
    go(&mut live, "/work/root");
    says(
        &mut live,
        &[
            "Intro bold italic code Doc Web",
            "first item",
            "second item",
            "quoted line",
        ],
    );
    assert!(live.rt.find("/knowledge/d1").is_some());
    assert!(live.rt.find("https://example.com/x").is_some());

    // Blank markdown description renders no description block.
    live.click("work-part-pblank");
    says(&mut live, &["Title pblank"]);
    assert!(live.rt.find("task-about-pblank-0").is_none());

    // HTML app on a part opens beside the task keeping ?part=.
    live.rt.set_viewport((1440., 900.), 2.);
    live.rt.update(|s, _| s.sync_sidebar());
    live.click("work-part-phtml");
    says(&mut live, &["Part app", "Inside part", "Open beside →"]);
    live.click("task-app-phtml");
    live.poll();
    assert_eq!(address(&live), "/work/root?part=phtml&app=task%3Aphtml");
    says(&mut live, &["Close"]);

    // In-app link in description navigates in the app.
    live.click("app-close");
    live.poll();
    assert_eq!(address(&live), "/work/root?part=phtml");
    live.click("/knowledge/d1");
    live.poll();
    assert_eq!(address(&live), "/knowledge/d1");
}

#[test]
fn rapid_switching_session_change_and_reconnect_never_mix_answers() {
    let mut live = app();
    let t1 = task(
        "t1",
        r#","notes":"First task""#,
        &[
            task("a", r#","notes":"Part A""#, &[]),
            task("b", r#","notes":"Part B""#, &[]),
        ],
    );
    let t2 = task("t2", r#","notes":"Second task""#, &[]);

    // Rapidly switch tasks and parts before answers settle.
    live.answer("open_task", &view(&t2, ""));
    go(&mut live, "/work/t2");
    live.answer("open_task", &view(&t1, ""));
    go(&mut live, "/work/t1?part=a");
    go(&mut live, "/work/t1?part=b");
    says(&mut live, &["Title t1", "Title b", "Part B"]);
    assert!(!live.shows("Second task") && !live.shows("Part A"));

    // Session / workspace change clears the open task on poll.
    live.rt.update(|s, tx| {
        s.status.as_mut().unwrap().user = "other-person".into();
        s.poll_work(tx);
    });
    assert!(live.rt.state.navigation.work.task_id().is_none());

    // Reconnect after endpoint port change reloads the task cleanly.
    let mut live = app();
    live.answer("open_task", &view(&t1, ""));
    go(&mut live, "/work/t1");
    says(&mut live, &["First task"]);
    live.answer(
        "open_task",
        &view(&task("t1", r#","notes":"After reconnect""#, &[]), ""),
    );
    live.rt.update(|s, _| s.navigation.work.reread());
    says(&mut live, &["After reconnect"]);
}

#[test]
fn conversation_link_sits_on_heading_baseline_and_app_card_fills_lead_measure() {
    let mut live = app();
    for bytes in crate::design::FONTS {
        live.rt.add_static_font(bytes);
    }
    live.rt
        .set_font_families(crate::design::FONT_UI, crate::design::FONT_MONO);
    let page = task(
        "root",
        r#","descriptionFormat":"html","description":"<title>Picker</title><p>x</p>""#,
        &[],
    );
    live.answer("open_task", &view(&page, ""));
    // Match 1440x900 detail pane width (1440 - 348 sidebar = 1092).
    live.rt.set_viewport((1092., 900.), 2.);
    go(&mut live, "/work/root");
    says(
        &mut live,
        &["Picker", "Conversation", "also in Conversations"],
    );

    let rect = |rt: &rune::Runtime<crate::State>, pred: &dyn Fn(&rune::ElementInfo) -> bool| {
        rt.elements()
            .into_iter()
            .find(|e| !e.exiting && pred(e))
            .unwrap()
            .rect
    };
    let head = rect(&live.rt, &|e| e.text.as_deref() == Some("Conversation"));
    let link = rect(&live.rt, &|e| e.key.as_deref() == Some("task-conversation"));
    // On baseline, the smaller 12px link sits LOWER than the top of the 17px heading (not at head[1]).
    assert!(
        link[1] > head[1] + 2.0,
        "link sits too high beside heading: head={head:?} link={link:?}"
    );

    let card = rect(&live.rt, &|e| e.key.as_deref() == Some("task-app-root"));
    // In a 1092pt detail pane (1036 inside padding, minus 272 tbox and 28 gap = 736pt column),
    // .made uses 72ch in t-lead (>736), so the card stretches to 736pt, not 720pt.
    assert!(
        (card[2] - 736.0).abs() < 1.0,
        "app card width mismatch: got {} expected 736",
        card[2]
    );
}
