//! The box beside a task through the real screen: its buttons and what they send, the facts, what
//! is attached, its runs, and changes made while the page, the part or the person changes.
use super::page_tests::{address, app, go, says, task, view};
use super::tests::until;
use crate::navigation::refresh_tests::Live;

const ME: &str = r#"{"user":{"id":"man","kind":"human"},"follows":[]}"#;

/// A task screen wide enough for the box beside the page.
fn screen(data: &str) -> Live {
    let mut live = app();
    live.rt.set_viewport((1440., 2400.), 2.);
    live.answer("open_user", ME);
    live.answer("open_thread", &thread("2029-12-29T10:00:00Z", "[]"));
    live.answer("open_task", data);
    live
}

fn thread(created: &str, messages: &str) -> String {
    format!(
        r#"{{"thread":{{"id":"th-old","computedTitle":"Trial-end confusion","createdAt":"{created}"}},"messages":{messages}}}"#
    )
}

/// A task with `more` fields, without the state `task` gives every one.
fn with(id: &str, state: &str, more: &str) -> String {
    let more = format!(r#","state":"{state}"{more}"#);
    task(id, &more, &[]).replacen(r#""state":"in_progress","#, "", 1)
}

fn open(live: &mut Live, address: &str, words: &str) {
    go(live, address);
    says(live, &[words]);
    until(live, |live| live.rt.find("task-follow").is_some());
    live.settle();
}

/// The buttons of the box, left to right and top to bottom.
fn buttons(live: &Live) -> Vec<String> {
    const KEYS: [&str; 8] = [
        "task-follow",
        "task-archive",
        "task-again",
        "task-start",
        "task-hold",
        "task-stop-session",
        "task-stop",
        "task-review",
    ];
    let mut shown: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| KEYS.contains(&k)))
        .map(|e| ((e.rect[1] as i32, e.rect[0] as i32), e.accessible_name))
        .collect();
    shown.sort_by_key(|s| s.0);
    shown.into_iter().filter_map(|s| s.1).collect()
}

fn changes<'a>(sent: &'a [String], action: &str) -> Vec<&'a str> {
    let start = format!("{action} ");
    sent.iter().filter_map(|r| r.strip_prefix(&start)).collect()
}

fn pressed(live: &Live, key: &str) -> bool {
    let nodes = live.rt.accessibility_tree().nodes;
    let node = nodes.iter().find(|(_, n)| n.author_id() == Some(key));
    format!("{:?}", node.expect(key).1.toggled()) == "Some(True)"
}

/// Presses `key` and waits until `words` show.
fn press(live: &mut Live, key: &str, words: &str) {
    live.click(key);
    says(live, &[words]);
}

#[test]
fn each_button_shows_on_its_condition_in_the_old_order() {
    for (state, more, expected) in [
        (
            "proposed",
            "",
            &[
                "Follow",
                "Start",
                "Put on hold",
                "Stop task",
                "Ask for a review",
            ][..],
        ),
        (
            "hold",
            "",
            &[
                "Follow",
                "Start",
                "Put on hold",
                "Stop task",
                "Ask for a review",
            ],
        ),
        (
            "in_progress",
            r#","paused":"hold""#,
            &["Follow", "Take off hold", "Stop task", "Ask for a review"],
        ),
        (
            "accepted",
            r#","paused":"stopped""#,
            &["Follow", "Start again"],
        ),
        (
            "review",
            r#","doneWhen":[{"id":"d","what":"Seen","by":"review","state":"open"}]"#,
            &["Follow", "Put on hold", "Stop task"],
        ),
        ("done", "", &["Follow", "Archive"]),
        (
            "done",
            r#","archivedAt":"2030-01-01T00:00:00Z""#,
            &["Follow", "Unarchive"],
        ),
        ("done", r#","parentTaskId":"up""#, &["Follow"]),
    ] {
        let mut live = screen(&view(&with("t", state, more), ""));
        open(&mut live, "/work/t", "Title t");
        assert_eq!(buttons(&live), expected, "{state} {more}");
    }
}

#[test]
fn a_run_that_owns_the_task_takes_start_away_until_it_is_retired() {
    let owned =
        with("t", "accepted", "").replace(r#""ownerAgentId":"man""#, r#""ownerAgentId":"run""#);
    let mut live = screen(&view(&owned, ""));
    open(&mut live, "/work/t", "Claude for Finn owns this");
    assert!(live.rt.find("task-start").is_none());
    assert!(live.shows("Starting"));

    live.answer(
        "search_users",
        r#"[{"id":"run","name":"Claude for Finn","kind":"ai","run":true,"status":"retired"}]"#,
    );
    live.rt.update(|s, _| s.changed("users"));
    until(&mut live, |live| live.rt.find("task-start").is_some());
    assert!(live.shows("Not started"));
}

#[test]
fn each_change_sends_the_old_body_reads_the_task_again_and_says_a_refusal() {
    let mut live = screen(&view(&with("t", "proposed", ""), ""));
    open(&mut live, "/work/t", "Not started");

    live.answer("edit_task", "{}");
    live.answer(
        "open_task",
        &view(&with("t", "in_progress", r#","paused":"hold""#), ""),
    );
    press(&mut live, "task-start", "Take off hold");
    assert!(live.shows("Started 9 days ago"), "{:?}", live.shown());

    live.answer("open_task", &view(&with("t", "in_progress", ""), ""));
    press(&mut live, "task-hold", "Put on hold");
    live.answer(
        "open_task",
        &view(&with("t", "in_progress", r#","paused":"stopped""#), ""),
    );
    press(&mut live, "task-stop", "Start again");
    live.answer("open_task", &view(&with("t", "in_progress", ""), ""));
    press(&mut live, "task-again", "Put on hold");

    // A refusal says the server's words, or the old ones, and the next answered change clears it.
    live.refuse("edit_task", "Someone else is on it.");
    press(&mut live, "task-hold", "Someone else is on it.");
    live.answer("edit_task", r#"={"ok":false,"problems":[{"code":"x"}]}"#);
    press(&mut live, "task-hold", "That did not work.");
    live.answer("edit_task", "{}");
    live.click("task-hold");
    until(&mut live, |live| !live.shows("That did not work."));
    live.settle();

    assert_eq!(
        changes(&live.sent(), "edit_task"),
        [
            r#"{"id":"t","startRun":true,"state":"accepted"}"#,
            r#"{"id":"t","paused":null}"#,
            r#"{"id":"t","paused":"stopped"}"#,
            r#"{"id":"t","paused":null}"#,
            r#"{"id":"t","paused":"hold"}"#,
            r#"{"id":"t","paused":"hold"}"#,
            r#"{"id":"t","paused":"hold"}"#,
        ]
    );
}

#[test]
fn asking_for_a_review_adds_the_line_and_the_button_goes() {
    let line = r#"{"id":"d","what":"Works","by":"check","state":"met","how":null}"#;
    let data = with("t", "accepted", &format!(r#","doneWhen":[{line}]"#));
    let mut live = screen(&view(&data, ""));
    open(&mut live, "/work/t", "Maya owns this");
    let asked = r#"{"id":"r","what":"A person looked at it before it counts as done.","by":"review","state":"open","how":"Maya asked for this review"}"#;
    live.answer("edit_task", "{}");
    live.answer(
        "open_task",
        &view(
            &with("t", "accepted", &format!(r#","doneWhen":[{line},{asked}]"#)),
            "",
        ),
    );
    press(
        &mut live,
        "task-review",
        "A person looked at it before it counts as done.",
    );
    assert!(live.rt.find("task-review").is_none());
    let sent = live.sent();
    let body = changes(&sent, "edit_task")[0];
    let id = crate::local::json(body).unwrap()["doneWhen"][1]["id"].clone();
    let id = id.as_str().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(
        body.replace(id, "r"),
        crate::local::sorted(&format!(r#"{{"id":"t","doneWhen":[{line},{asked}]}}"#))
    );
}

#[test]
fn a_finished_task_is_archived_and_back() {
    let done = |more: &str| view(&with("t", "done", more), "");
    let mut live = screen(&done(r#","completedAt":"2030-01-07T09:00:00Z""#));
    open(&mut live, "/work/t", "Finished 1h ago");
    assert!(live.shows("Closed by itself"));
    assert!(!pressed(&live, "task-archive"));
    live.answer("edit_task", "{}");
    live.answer(
        "open_task",
        &done(r#","archivedAt":"2030-01-07T09:00:00Z""#),
    );
    press(&mut live, "task-archive", "Unarchive");
    assert!(pressed(&live, "task-archive"));
    live.click("task-archive");
    live.settle();
    assert_eq!(
        changes(&live.sent(), "edit_task"),
        [
            r#"{"archived":true,"id":"t"}"#,
            r#"{"archived":false,"id":"t"}"#
        ]
    );
}

#[test]
fn follow_adds_and_removes_the_follow_and_reads_who_you_are_again() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    assert!(!pressed(&live, "task-follow"));
    live.answer("edit_user", "{}");
    live.answer(
        "open_user",
        r#"{"user":{"id":"man"},"follows":[{"id":"other","event":"task.changed","objectId":"x"},{"id":"f","event":"task.changed","objectId":"t","paused":true}]}"#,
    );
    press(&mut live, "task-follow", "Following");
    assert!(pressed(&live, "task-follow"));
    live.refuse("edit_user", "Not yours.");
    live.answer("open_user", ME);
    live.click("task-follow");
    // Who you are is read again after a refusal too.
    says(&mut live, &["Not yours.", "Follow"]);
    assert_eq!(
        changes(&live.sent(), "edit_user"),
        [
            r#"{"follows":{"add":[{"event":"task.changed","objectId":"t"}]},"id":"man"}"#,
            r#"{"follows":{"remove":["f"]},"id":"man"}"#,
        ]
    );
}

#[test]
fn an_answer_that_never_comes_leaves_the_page_as_it_was() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    let reads = changes(&live.sent(), "open_task").len();
    live.answer("edit_task", "@503 Unavailable\n");
    live.click("task-hold");
    live.settle();
    let sent = live.sent();
    // Sent again under one key, then given up; nothing is said or read again, as in the old app.
    assert_eq!(changes(&sent, "edit_task").len(), 3);
    let keys = live.keys();
    assert!(keys.len() == 3 && keys.iter().all(|k| k == &keys[0]));
    assert_eq!(changes(&sent, "open_task").len(), reads);
    assert!(live.shows("Put on hold") && !live.shows("That did not work."));

    // Any other answer without the server's envelope says the status, as `api.ts` does.
    live.fail("edit_task");
    press(&mut live, "task-hold", "Error");
}

/// Two parts, each in the old conversation of the task.
fn two_parts() -> String {
    let parts = [with("a", "accepted", ""), with("b", "accepted", "")];
    view(&task("t", "", &parts), "")
}

#[test]
fn a_change_goes_on_after_the_part_the_task_or_the_page_is_left() {
    // The picked part: the answer's words stay on the task, as in the old app.
    let mut live = screen(&two_parts());
    open(&mut live, "/work/t?part=a", "Title a");
    live.refuse("edit_task", "Not now.");
    live.click("task-hold");
    live.click("work-part-b");
    live.poll();
    assert_eq!(address(&live), "/work/t?part=b");
    says(&mut live, &["Not now."]);
    assert_eq!(
        changes(&live.sent(), "edit_task"),
        [r#"{"id":"a","paused":"hold"}"#]
    );

    // Another page: the change is sent once all the same, and nothing is said.
    let mut live = screen(&two_parts());
    open(&mut live, "/work/t", "Title a");
    live.answer("edit_task", "{}");
    live.click("task-stop");
    live.click("task-conversation");
    assert!(address(&live).starts_with("/conversations/"));
    live.settle();
    assert_eq!(
        changes(&live.sent(), "edit_task"),
        [r#"{"id":"t","paused":"stopped"}"#]
    );

    // Another task: the same, and its box says nothing of the first one's refusal.
    let mut live = screen(&two_parts());
    open(&mut live, "/work/t", "Title a");
    live.refuse("edit_task", "Not now.");
    live.click("task-hold");
    live.answer("open_task", &view(&with("other", "accepted", ""), ""));
    go(&mut live, "/work/other");
    says(&mut live, &["Title other"]);
    live.settle();
    assert!(!live.shows("Not now."));
    assert_eq!(changes(&live.sent(), "edit_task").len(), 1);
}

#[test]
fn a_change_under_way_when_the_person_changes_is_not_lost_silently() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    live.answer("edit_task", "{}");
    live.click("task-hold");
    live.rt.update(|s, tx| {
        s.status.as_mut().unwrap().user = "someone-else".into();
        s.poll_work(tx);
    });
    assert!(live.rt.state.navigation.work.task_id().is_none());
    // The worker still has the job: it decides against the new person, never this screen.
    assert_eq!(live.work(), 1);
    assert_eq!(changes(&live.sent(), "edit_task").len(), 1);
}

#[test]
fn a_live_update_in_the_middle_of_a_change_shows_and_the_change_still_lands() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    live.answer("edit_task", "{}");
    live.click("task-hold");
    live.answer(
        "open_task",
        &view(&with("t", "accepted", r#","paused":"stopped""#), ""),
    );
    live.rt.update(|s, _| s.changed("task:t"));
    says(&mut live, &["Start again"]);
    assert_eq!(changes(&live.sent(), "edit_task").len(), 1);
}

#[test]
fn a_task_handed_off_in_a_conversation_links_back_to_it() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    live.answer("open_thread", &thread("2029-12-01T00:00:00Z", "[]"));
    open(&mut live, "/work/t", "Came from");
    live.click("task-came-from");
    live.poll();
    assert_eq!(address(&live), "/conversations/th-old");

    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    assert!(!live.shows("Came from"));
    // It follows the conversation's changes.
    live.answer("open_thread", &thread("2029-12-01T00:00:00Z", "[]"));
    live.rt.update(|s, _| s.changed("thread:th-t"));
    says(&mut live, &["Came from", "Thread · Trial-end confusion"]);
}

fn document(id: &str, parent: &str, [status, updated, format, body]: [&str; 4]) -> String {
    format!(
        r#"{{"id":"{id}","parentId":"{parent}","title":"Doc {id}","updatedBy":"man","updatedAt":"{updated}","status":"{status}","format":"{format}","body":"{body}"}}"#
    )
}

/// A task with a part that asks, with a question, a review, its own documents and the part's.
fn attached() -> Live {
    let part = with("a", "accepted", r#","need":"input""#);
    let data = view(&task("t", r#","need":"review""#, &[part]), "");
    let mut live = screen(&data);
    live.answer(
        "open_thread",
        &thread(
            "2029-12-29T10:00:00Z",
            r#"[{"id":"q","threadId":"th-a","senderId":"man","createdAt":"2030-01-07T08:00:00Z","type":"questionnaire","resolvedAt":null,"deletedAt":null,"payload":{"title":"When do we ask?","taskId":"a"}},{"id":"r","threadId":"th-t","senderId":"nobody","createdAt":"2030-01-06T10:00:00Z","type":"review","resolvedAt":null,"deletedAt":null,"payload":{"title":"The new page","taskId":"t"}}]"#,
        ),
    );
    let now = "2030-01-07T09:00:00Z";
    let page = r#"<title>x</title><meta name=\"description\" content=\"Day twelve\">"#;
    let documents = [
        document(
            "own",
            "t",
            ["proposed", "2030-01-05T09:00:00Z", "markdown", ""],
        ),
        document("app", "t", ["accepted", now, "html", page]),
        document("below", "a", ["accepted", now, "markdown", ""]),
    ];
    live.answer("search_documents", &format!("[{}]", documents.join(",")));
    live.answer("open_document", "{}");
    open(&mut live, "/work/t", "When do we ask?");
    says(&mut live, &["Doc app", "Draft by Maya · 2 days ago"]);
    live
}

/// What the line under the title of `key` says before the part it names.
fn why(live: &Live, key: &str) -> String {
    let key = format!("att-why-{key}");
    let nodes = live.rt.accessibility_tree().nodes;
    let node = nodes.iter().find(|(_, n)| n.author_id() == Some(&key));
    node.expect(&key).1.label().expect(&key).to_owned()
}

fn order(live: &Live, words: &[&str]) {
    let shown = live.shown();
    let at = |word: &&str| {
        shown
            .iter()
            .position(|s| s == word)
            .unwrap_or_else(|| panic!("no {word:?} in {shown:?}"))
    };
    let places: Vec<_> = words.iter().map(at).collect();
    assert!(places.is_sorted(), "{words:?} {places:?} {shown:?}");
}

#[test]
fn what_is_attached_is_listed_with_who_when_and_where() {
    let mut live = attached();
    order(
        &live,
        &[
            "Questions",
            "When do we ask?",
            "Reviews",
            "The new page",
            "Raised by Someone yesterday",
            "Documents",
            "Doc app",
            "App · Day twelve · By Maya · 1h ago",
            "Doc own",
            "Draft by Maya · 2 days ago",
            "Show 1 more, made while working on its parts",
        ],
    );
    assert_eq!(
        live.shown().iter().filter(|s| *s == "1 open").count(),
        2,
        "questions and reviews count what waits; documents do not"
    );
    assert_eq!(why(&live, "q"), "Asked by Maya 2h ago · on");
    assert!(!live.shows("Doc below"));
    live.click("task-more");
    order(
        &live,
        &["Hide 1 more, made while working on its parts", "Doc below"],
    );
    assert_eq!(why(&live, "below"), "By Maya · 1h ago · on");
    // Folded again for another part, which shows its own, with no "on".
    live.click("work-part-a");
    live.poll();
    says(&mut live, &["Doc below", "Asked by Maya 2h ago"]);
    assert!(
        live.rt.find("att-on-q").is_none(),
        "its own part is not named"
    );
    // Its conversation, read here with the same answer, still says the review's title.
    assert!(live.rt.find("att-open-r").is_none() && !live.shows("Doc own"));
    live.click("crumb-task");
    live.poll();
    says(&mut live, &["Show 1 more, made while working on its parts"]);
}

#[test]
fn what_is_attached_opens_where_the_old_app_opens_it() {
    for (key, expected) in [
        ("att-open-q", "/work/t?part=a"),
        ("att-open-r", "/conversations/th-t?review=r"),
        ("att-open-own", "/knowledge/own"),
        ("att-open-app", "/work/t?app=app"),
    ] {
        let mut live = attached();
        live.click(key);
        live.poll();
        assert_eq!(address(&live), expected, "{key}");
    }
}

#[test]
fn the_part_named_after_on_is_picked() {
    let mut live = attached();
    live.click("att-on-q");
    live.poll();
    assert_eq!(address(&live), "/work/t?part=a");
}

fn session(id: &str, state: &str, more: &str) -> String {
    format!(
        r#"{{"id":"{id}","taskId":"a","agentId":"run","state":"{state}","queuedAt":"2030-01-07T09:00:00Z"{more}}}"#
    )
}

#[test]
fn the_picked_part_shows_its_runs_stops_one_and_updates_when_it_ends() {
    let mut live = screen(&two_parts());
    let sessions = [
        session("live", "running", ""),
        session("next", "queued", ""),
        session(
            "bad",
            "ended",
            r#","endedAt":"2030-01-07T08:00:00Z","outcome":"failed","failureReason":"Ran out of time","handoverNotes":"x""#,
        ),
        session(
            "quiet",
            "ended",
            r#","endedAt":"2030-01-07T07:00:00Z","failureReason":"hidden""#,
        ),
    ];
    live.answer("search_sessions", &format!("[{}]", sessions.join(",")));
    open(&mut live, "/work/t", "Title a");
    assert!(!live.shows("Runs"), "the whole task has no runs of its own");
    live.click("work-part-a");
    live.poll();
    says(&mut live, &["Runs", "Running", "Queued"]);
    order(
        &live,
        &[
            "Claude for Finn",
            "Running",
            "Queued",
            "Ran out of time",
            "2h ago",
            "Ended",
            "3h ago",
        ],
    );
    assert!(!live.shows("hidden"));

    live.refuse("stop_session", "Too late.");
    press(&mut live, "task-stop-session", "Too late.");
    live.answer("stop_session", r#"={"ok":false,"problems":[{"code":"x"}]}"#);
    press(
        &mut live,
        "task-stop-session",
        "Could not stop the session.",
    );

    live.answer("stop_session", "null");
    let ended = session("live", "ended", r#","handoverNotes":"Ready to try.""#);
    live.answer("search_sessions", &format!("[{ended}]"));
    press(&mut live, "task-stop-session", "Ready to try.");
    assert!(live.rt.find("task-stop-session").is_none());
    assert!(!live.shows("Running") && !live.shows("Could not stop the session."));
    assert_eq!(
        changes(&live.sent(), "stop_session"),
        [r#"{"id":"live"}"#; 3]
    );

    // And by itself, on the part's changes.
    let last = session("live", "ended", r#","handoverNotes":"All shipped.""#);
    live.answer("search_sessions", &format!("[{last}]"));
    live.rt.update(|s, _| s.changed("task:a"));
    says(&mut live, &["All shipped."]);
}

#[test]
fn quick_clicks_send_every_request_and_last_answer_wins_problem() {
    // Double click sends two requests; both landing in one poll reload open_task only once.
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    live.answer("edit_task", "{}");
    let reads_before = changes(&live.sent(), "open_task").len();
    live.click("task-hold");
    live.click("task-hold");
    assert_eq!(live.work(), 2);
    live.poll();
    until(&mut live, |live| {
        changes(&live.sent(), "open_task").len() > reads_before
    });
    assert_eq!(changes(&live.sent(), "edit_task").len(), 2);
    assert_eq!(changes(&live.sent(), "open_task").len(), reads_before + 1);

    // Refusal followed by success in one poll clears problem.
    live.refuse("edit_task", "First refused.");
    live.answer("edit_user", "{}");
    live.click("task-hold");
    live.click("task-follow");
    assert_eq!(live.work(), 2);
    live.poll();
    assert!(live.rt.find("task-problem").is_none());

    // Success followed by refusal in one poll shows the refusal.
    live.answer("edit_task", "{}");
    live.refuse("edit_user", "Second refused.");
    live.click("task-hold");
    live.click("task-follow");
    assert_eq!(live.work(), 2);
    live.poll();
    assert!(live.shows("Second refused."));

    // Unanswered non-JSON HTML reply leaves the previous problem untouched.
    live.answer("edit_task", "@502 Bad Gateway\n<html>nope</html>");
    live.click("task-hold");
    live.settle();
    assert!(live.shows("Second refused."));

    // {"ok":true} without a data field still clears the problem; empty refusal renders nothing.
    live.answer("edit_task", "@200 OK\n{\"ok\":true}");
    live.click("task-hold");
    live.settle();
    assert!(live.rt.find("task-problem").is_none());

    live.answer(
        "edit_task",
        r#"={"ok":false,"problems":[{"code":"x","message":""}]}"#,
    );
    live.click("task-hold");
    live.settle();
    assert!(live.rt.find("task-problem").is_none());
}

#[test]
fn problem_and_show_more_clear_or_keep_at_the_old_moments() {
    let mut live = attached();
    live.click("task-more");
    says(
        &mut live,
        &["Hide 1 more, made while working on its parts", "Doc below"],
    );
    live.refuse("edit_task", "Cannot hold.");
    press(&mut live, "task-hold", "Cannot hold.");

    // Opening an HTML app beside the task keeps both the problem and the unfolded documents.
    live.rt.update(|s, _| s.sync_sidebar());
    until(&mut live, |live| !live.rt.state.awaiting_you());
    live.click("att-open-app");
    live.poll();
    assert_eq!(address(&live), "/work/t?app=app");
    assert!(live.shows("Cannot hold."));
    assert!(live.shows("Doc below"));
    live.click("app-close");
    live.poll();
    assert!(live.shows("Cannot hold."));
    assert!(live.shows("Doc below"));

    // Leaving Work and coming back clears the problem and folds the documents again.
    live.click("task-conversation");
    live.poll();
    assert!(address(&live).starts_with("/conversations/"));
    live.rt.update(|s, tx| assert!(s.back(tx)));
    says(&mut live, &["Show 1 more, made while working on its parts"]);
    assert!(!live.shows("Cannot hold.") && !live.shows("Doc below"));

    // Unsent write (no command worker) reports UNSENT without hitting the server.
    let before = changes(&live.sent(), "edit_task").len();
    live.rt.update(|s, _| s.commands = None);
    live.click("task-hold");
    assert!(live.shows(crate::navigation::UNSENT));
    assert_eq!(changes(&live.sent(), "edit_task").len(), before);

    // Session ending drops the open task cleanly.
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Title t");
    live.click("task-hold");
    live.rt.update(|s, tx| {
        s.status = Err(crate::api::OFFLINE);
        s.poll_work(tx);
    });
    assert!(live.rt.state.navigation.work.task_id().is_none());
    assert_eq!(live.work(), 1);
}

#[test]
fn topics_and_me_update_as_the_old_page_does() {
    let mut live = screen(&view(&with("t", "accepted", ""), ""));
    open(&mut live, "/work/t", "Not started");
    let me_before = changes(&live.sent(), "open_user").len();
    let docs_before = changes(&live.sent(), "search_documents").len();
    // `me` has no topics in the old app; `documents` is read only when `open_task` answers.
    live.rt.update(|s, _| {
        s.changed("user:man");
        s.changed("documents");
    });
    live.poll();
    assert_eq!(changes(&live.sent(), "open_user").len(), me_before);
    assert_eq!(changes(&live.sent(), "search_documents").len(), docs_before);

    // `sessions:running` updates Starting <-> Not started.
    live.answer(
        "search_sessions",
        r#"[{"id":"r","taskId":"t","agentId":"run","state":"running"}]"#,
    );
    live.rt.update(|s, _| s.changed("sessions:running"));
    says(&mut live, &["Starting"]);
}

#[test]
fn stop_session_picks_first_running_for_own_task_in_server_order() {
    let mut live = screen(&two_parts());
    let other = r#"{"id":"other-run","taskId":"b","agentId":"run","state":"running","startedAt":"2030-01-07T09:50:00Z"}"#;
    let older_first = session(
        "first-in-list",
        "running",
        r#","startedAt":"2030-01-07T08:00:00Z""#,
    );
    let newer_second = session(
        "newer-second",
        "running",
        r#","startedAt":"2030-01-07T09:00:00Z""#,
    );
    live.answer(
        "search_sessions",
        &format!("[{other},{older_first},{newer_second}]"),
    );
    open(&mut live, "/work/t?part=a", "Title a");
    until(&mut live, |live| {
        live.rt.find("task-stop-session").is_some()
    });
    live.answer("stop_session", "null");
    live.click("task-stop-session");
    live.settle();
    assert_eq!(
        changes(&live.sent(), "stop_session"),
        [r#"{"id":"first-in-list"}"#]
    );
}

#[test]
fn documents_preserve_equal_time_order_ignore_outside_parents_and_skip_blank_app_summary() {
    let part = with("a", "accepted", "");
    let mut live = screen(&view(&task("t", "", &[part]), ""));
    let same = "2030-01-07T09:00:00Z";
    let blank_meta = r#"<meta name=\"description\" content=\" \">"#;
    let docs = [
        document("first", "t", ["accepted", same, "markdown", ""]),
        document("second", "t", ["accepted", same, "markdown", ""]),
        document("blank-app", "t", ["accepted", same, "html", blank_meta]),
        document("outside", "elsewhere", ["accepted", same, "markdown", ""]),
        r#"{"id":"orphan","parentId":null,"title":"Orphan","updatedBy":"man","updatedAt":"2030-01-07T09:00:00Z","status":"accepted","format":"markdown","body":""}"#.into(),
    ];
    live.answer("search_documents", &format!("[{}]", docs.join(",")));
    let empty_run = r#"{"id":"e","taskId":"t","agentId":"run","state":"ended","outcome":"failed","failureReason":"","handoverNotes":"","endedAt":"2030-01-07T09:00:00Z"}"#;
    live.answer("search_sessions", &format!("[{empty_run}]"));
    open(&mut live, "/work/t", "Doc first");
    order(&live, &["Doc first", "Doc second", "Doc blank-app"]);
    assert!(live.shows("App · By Maya · 1h ago"), "{:?}", live.shown());
    assert!(!live.shows("Doc outside") && !live.shows("Orphan"));
    assert!(live.shows("Ended"));
}

#[test]
fn before_people_runs_me_and_thread_arrive_no_wrong_button_or_name_flashes() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex, mpsc},
        thread,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let task_body = view(
        &with("t", "accepted", "").replace(r#""ownerAgentId":"man""#, r#""ownerAgentId":"run""#),
        "",
    );
    let (tx_held, rx_held) = mpsc::channel();
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let sent_srv = sent.clone();
    thread::spawn(move || {
        for mut s in crate::work::tests::requests(listener) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                if s.read_exact(&mut b).is_err() {
                    break;
                }
                head.push(b[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let size: usize = crate::transport::header(&head, "content-length")
                .map_or(0, |n| n.parse().unwrap_or(0));
            let mut body = vec![0; size];
            let _ = s.read_exact(&mut body);
            let name = head
                .split(' ')
                .nth(1)
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_owned();
            sent_srv
                .lock()
                .unwrap()
                .push(format!("{name} {}", String::from_utf8_lossy(&body)));
            let send = |mut sock: std::net::TcpStream, data: &str| {
                let json = format!(r#"{{"ok":true,"data":{data}}}"#);
                let _ = write!(
                    sock,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
                    json.len()
                );
            };
            if name == "open_task" {
                send(s, &task_body);
            } else if name == "edit_task" {
                send(s, "{}");
            } else {
                let _ = tx_held.send((name, s));
            }
        }
    });

    let (mut state, jobs) = super::tests::state();
    state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
    state.moment = crate::reader::parse_iso_ms(super::page_tests::MOMENT);
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1440., 2400.),
        rune::Env::new(false, 2.),
    );
    rt.update(|s, tx| {
        s.go(crate::route::Route::task("t"), tx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.update(|s, tx| {
            crate::poll(s, 0., tx);
        });
        rt.frame(1.);
        if rt.find("task-start").is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "open_task did not render");
        thread::sleep(Duration::from_millis(5));
    }

    // Before me, users, sessions and thread answer: Follow, Came from, Stop session and Runs stay
    // hidden; Start shows and owner says " owns this" (empty owner name) until users answers.
    let shown = |rt: &rune::Runtime<crate::State>, text: &str| {
        rt.elements()
            .into_iter()
            .any(|e| !e.exiting && e.text.as_deref() == Some(text))
    };
    assert!(rt.find("task-follow").is_none());
    assert!(rt.find("task-came-from").is_none());
    assert!(rt.find("task-stop-session").is_none());
    assert!(!shown(&rt, "Runs"));
    assert!(shown(&rt, " owns this"));
    assert!(shown(&rt, "Not started"));

    // Ask for a review before me/users arrive uses "Someone asked for this review".
    let (x, y) = rt.find("task-review").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.);
    let client = crate::transport::client();
    let crate::app::Command::Screen(session, job) = jobs.try_recv().unwrap() else {
        panic!("expected write job");
    };
    job(&client, &session, &|| true);
    let edit_body = sent
        .lock()
        .unwrap()
        .iter()
        .find(|s| s.starts_with("edit_task "))
        .unwrap()
        .clone();
    assert!(
        edit_body.contains("Someone asked for this review"),
        "{edit_body}"
    );

    // Release search_users and open_user as they arrive: Follow appears, Start disappears, Starting shows.
    let reply = |mut sock: std::net::TcpStream, data: &str| {
        let json = format!(r#"{{"ok":true,"data":{data}}}"#);
        let _ = write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        );
    };
    while rt.find("task-follow").is_none() || rt.find("task-start").is_some() {
        while let Ok((name, sock)) = rx_held.try_recv() {
            match name.as_str() {
                "search_users" => reply(
                    sock,
                    r#"[{"id":"run","name":"Claude for Finn","kind":"ai","run":true,"status":"active"}]"#,
                ),
                "open_user" => reply(sock, ME),
                _ => reply(sock, "[]"),
            }
        }
        rt.update(|s, tx| {
            crate::poll(s, 0., tx);
        });
        rt.frame(1.);
        assert!(Instant::now() < deadline, "users/me did not land");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(shown(&rt, "Claude for Finn owns this"));
    assert!(shown(&rt, "Starting"));
}

#[test]
fn keyboard_tab_order_return_space_and_accessible_states_match_old_box() {
    use rune::{Key, KeyEvent, Mods};
    let mut live = attached();
    live.answer("open_thread", &thread("2029-12-01T00:00:00Z", "[]"));
    live.rt.update(|s, _| s.changed("thread:th-t"));
    says(
        &mut live,
        &[
            "Came from",
            "The new page",
            "Show 1 more, made while working on its parts",
        ],
    );

    let hit = |live: &mut Live, key: Key| {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        live.rt.key(event.clone());
        live.rt.key_up(event);
        live.rt.frame(1.);
    };

    // Accessibility landmarks and aria-expanded on Show N more.
    let expanded = |live: &Live| {
        let tree = live.rt.accessibility_tree();
        tree.nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("task-more"))
            .unwrap()
            .1
            .is_expanded()
    };
    let tree = live.rt.accessibility_tree();
    assert!(
        tree.nodes.iter().any(|(_, n)| {
            n.author_id() == Some("tbox") && n.label() == Some("About this task")
        })
    );
    assert_eq!(expanded(&live), Some(false));

    // Tab walks action buttons, Came from link, Questions, Reviews, Documents, Show N more.
    live.focus("task-follow");
    let mut keys = vec![live.focused().unwrap()];
    for _ in 0..11 {
        hit(&mut live, Key::Tab);
        keys.push(live.focused().unwrap());
    }
    assert_eq!(
        keys,
        [
            "task-follow",
            "task-start",
            "task-hold",
            "task-stop",
            "task-review",
            "task-came-from",
            "att-open-q",
            "att-on-q",
            "att-open-r",
            "att-open-app",
            "att-open-own",
            "task-more",
        ]
    );

    // Return expands Show N more; Space collapses it again.
    hit(&mut live, Key::Enter);
    assert_eq!(expanded(&live), Some(true));
    assert!(live.shows("Doc below"));
    hit(&mut live, Key::Text(" ".into()));
    assert_eq!(expanded(&live), Some(false));
    assert!(!live.shows("Doc below"));
}
