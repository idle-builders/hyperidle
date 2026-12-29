//! A team's workflow list and a workflow's page, through the real screens, against a server a
//! test changes. The scenarios of workflow.spec.ts without the step editor.

use crate::{
    navigation::{Destination, refresh_tests::Live},
    reader::string,
    route::Route,
    work::tests::until,
};
use rune::{Key, KeyEvent, Mods};
use serde_json::Value;
use std::time::Instant;

#[path = "editor_tests.rs"]
mod editor;

const USERS: &str = r#"[
{"id":"u","name":"Finn Olsen","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"growth","name":"Growth","kind":"ai","status":"active","teams":[{"id":"t","name":"Product"}]}]"#;
const ME: &str = r#"{"user":{"id":"u","name":"Finn Olsen","kind":"human","teams":[{"id":"t","name":"Product"}]}}"#;

fn step(id: &str, who: &str, extra: &str) -> String {
    let prompt = if extra.contains("\"prompt\"") {
        ""
    } else {
        r#","prompt":"""#
    };
    format!(r#"{{"id":"{id}","who":{who}{prompt}{extra}}}"#)
}
const CLAUDE: &str = r#"{"type":"program","program":"claude"}"#;
const CODEX: &str = r#"{"type":"program","program":"codex"}"#;
const FINN: &str = r#"{"type":"person","userId":"u"}"#;

fn workflow(id: &str, team: &str, name: &str, paused: bool, steps: &[String]) -> String {
    format!(
        r#"{{"id":"{id}","teamId":"{team}","name":"{name}","paused":{paused},"steps":[{}]}}"#,
        steps.join(",")
    )
}

/// "Ship a change": two steps that loop back, then the person.
fn ship(paused: bool) -> String {
    let changed = |after: &str, state: &str, prompt: &str| {
        format!(
            r#","event":"task.changed","filter":{{"step":"{after}","state":"{state}"}},"prompt":"{prompt}""#
        )
    };
    workflow(
        "ship",
        "t",
        "Ship a change",
        paused,
        &[
            step("build", CLAUDE, &changed("check", "killed", "Build it.")),
            step("check", CODEX, &changed("build", "done", "Review it.")),
            step("look", FINN, &changed("check", "done", "")),
        ],
    )
}

fn listed(rows: &[&str]) -> String {
    format!("[{}]", rows.join(","))
}

fn app() -> Live {
    let live = Live::new();
    live.answer("open_user", ME);
    live.answer("search_users", USERS);
    live.answer("search_workflows", &listed(&[&ship(false)]));
    live.answer("edit_workflow", &listed(&[&ship(false)]));
    for empty in [
        "search_plugins",
        "search_tasks",
        "search_threads",
        "search_sessions",
        "search_documents",
    ] {
        live.answer(empty, "[]");
    }
    live
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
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

fn back(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
}

fn forward(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    live.poll();
}

fn hit(live: &mut Live, key: Key) {
    live.rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
}

/// The inputs of the changes asked for so far, oldest first.
fn edits(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter_map(|r| r.strip_prefix("edit_workflow ").map(str::to_owned))
        .collect()
}

/// Every change sent has been answered and heard.
fn settled(live: &mut Live) {
    let end = Instant::now() + std::time::Duration::from_secs(10);
    while !live.rt.state.navigation.places.workflow_writes.is_empty() {
        live.work();
        live.poll_after(0.);
        assert!(Instant::now() < end, "never answered");
    }
    live.poll();
}

fn disabled(live: &mut Live, name: &str) -> bool {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .any(|(_, n)| n.label() == Some(name) && n.is_disabled())
}

fn label(live: &Live, key: &str) -> String {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_default()
}

#[test]
fn a_teams_list_says_each_workflows_steps_and_what_starts_it() {
    let mut live = app();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    let weekly = step(
        "w",
        r#"{"type":"agent","agentId":"growth"}"#,
        r#","schedule":"0 7 * * 1""#,
    );
    let manual = workflow("m", "t", "By hand one", false, &[step("m1", CLAUDE, "")]);
    let timed = workflow("w", "t", "Weekly themes", false, &[weekly.clone()]);
    let twice = workflow(
        "x",
        "t",
        "Twice over",
        false,
        &[weekly, step("x2", CODEX, r#","event":"thread.created""#)],
    );
    let paused = workflow("p", "t", "Resting", true, &[step("p1", FINN, "")]);
    live.answer(
        "search_workflows",
        &listed(&[&timed, &twice, &paused, &manual, &ship(false)]),
    );
    go(&mut live, "/teams/Product");
    says(
        &mut live,
        &[
            "WORKFLOWS",
            "Weekly themes",
            "Growth",
            "Every Monday at 07:00 UTC",
            "Multiple triggers",
            "Resting",
            "Paused",
            "By hand",
            "Claude → Codex → Finn Olsen",
            "Add a workflow",
            "or start from an example",
        ],
    );
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"search_workflows {"teamIds":["t"]}"#)
    );
    assert_eq!(
        label(&live, "wf-row-ship"),
        "Ship a change Claude → Codex → Finn Olsen By hand"
    );
    press(&mut live, "wf-row-w");
    there(&mut live, "/workflows/w");
    back(&mut live);
    there(&mut live, "/teams/Product");
    forward(&mut live);
    there(&mut live, "/workflows/w");
}

#[test]
fn no_workflows_draw_no_list_and_adding_one_opens_it() {
    let mut live = app();
    live.answer("search_workflows", "[]");
    go(&mut live, "/teams/Product");
    says(&mut live, &["Add a workflow"]);
    assert!(!has(&live, "wf-rows"));
    let made = workflow("new", "t", "New workflow", false, &[step("s", CLAUDE, "")]);
    live.answer("edit_workflow", &listed(&[&made]));
    live.answer("search_workflows", &listed(&[&made]));
    press(&mut live, "wf-or");
    until(&mut live, |live| has(live, "wf-example-0"));
    press(&mut live, "wf-add");
    live.poll();
    // Both buttons are off while it is saved, and the examples too.
    assert!(disabled(&mut live, "Add a workflow"));
    assert!(disabled(&mut live, "Ship a change"));
    settled(&mut live);
    there(&mut live, "/workflows/new");
    says(&mut live, &["New workflow"]);
    assert_eq!(
        edits(&live),
        [
            r#"{"add":[{"name":"New workflow","steps":[{"who":{"program":"claude","type":"program"}}],"teamId":"t"}]}"#
        ]
    );
}

fn uuid_like(id: &str) -> bool {
    id.len() == 36 && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

#[test]
fn the_examples_open_and_close_and_each_adds_what_it_says() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    says(&mut live, &["or start from an example"]);
    assert!(!has(&live, "wf-example-0"));
    press(&mut live, "wf-or");
    says(
        &mut live,
        &[
            "Ship a change",
            "Upgrade dependencies every Monday",
            "Codex checks Claude",
        ],
    );
    press(&mut live, "wf-or");
    until(&mut live, |live| !has(live, "wf-example-0"));
    for (i, (name, prompt)) in [
        ("Ship a change", "Build what the task asks"),
        ("Upgrade dependencies", "Upgrade the dependencies"),
        ("Second opinion", "Do the work."),
    ]
    .into_iter()
    .enumerate()
    {
        go(&mut live, "/teams/Product");
        // "for you" is there once the page knows who reads it, whom an example's last step asks.
        says(
            &mut live,
            &["or start from an example", "Nothing waits for you."],
        );
        if !has(&live, "wf-example-0") {
            press(&mut live, "wf-or");
        }
        live.answer("edit_workflow", "[]");
        press(&mut live, &format!("wf-example-{i}"));
        settled(&mut live);
        let sent = crate::local::json(edits(&live).last().unwrap()).unwrap();
        let add = &sent.get("add").and_then(Value::as_array).unwrap()[0];
        assert_eq!(string(add, "teamId"), Some("t"));
        assert_eq!(string(add, "name"), Some(name));
        let steps = add.get("steps").and_then(Value::as_array).unwrap();
        assert!(string(&steps[0], "prompt").unwrap().starts_with(prompt));
        if i == 0 {
            // The loop points at ids made for these two steps.
            let build = string(&steps[0], "id").unwrap();
            let check = string(&steps[1], "id").unwrap();
            assert!(uuid_like(build) && uuid_like(check) && build != check);
            let after = |n: usize| string(steps[n].get("filter").unwrap(), "step");
            assert_eq!(
                [after(0), after(1), after(2)],
                [Some(check), Some(build), Some(check)]
            );
            let who = steps[2].get("who").unwrap();
            assert_eq!(string(who, "userId"), Some("u"));
        }
    }
}

#[test]
fn an_example_just_made_shows_its_loop_and_when_each_step_starts() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    press(&mut live, "wf-or");
    press(&mut live, "wf-example-0");
    settled(&mut live);
    there(&mut live, "/workflows/ship");
    says(
        &mut live,
        &[
            "When step 2 is stopped",
            "When step 1 is done",
            "↺Back to 1 when stopped",
        ],
    );
}

#[test]
fn a_refused_add_says_why_and_one_nothing_answers_has_its_own_words() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    live.answer("edit_workflow", "!No room for another.");
    press(&mut live, "wf-add");
    settled(&mut live);
    says(&mut live, &["No room for another."]);
    assert!(!disabled(&mut live, "Add a workflow"));
    live.answer("edit_workflow", "@200 OK\nnot an answer");
    press(&mut live, "wf-add");
    settled(&mut live);
    says(&mut live, &["Could not add the workflow."]);
}

#[test]
fn a_list_that_does_not_load_says_so_and_can_be_tried_again() {
    let mut live = app();
    live.answer("search_workflows", "!The database is busy.");
    go(&mut live, "/teams/Product");
    says(
        &mut live,
        &[
            "Workflows did not load.",
            "The database is busy.",
            "Try again",
        ],
    );
    press(&mut live, "wf-failed-retry");
    says(&mut live, &["Tried again just now. The database is busy."]);
    live.answer("search_workflows", &listed(&[&ship(false)]));
    press(&mut live, "wf-failed-retry");
    says(&mut live, &["Claude → Codex → Finn Olsen"]);
    until(&mut live, |live| !has(live, "wf-failed-retry"));
}

#[test]
fn a_page_shows_its_team_state_and_steps() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(
        &mut live,
        &[
            "Workflow",
            "On",
            "Product",
            "· Workflows",
            "Ship a change",
            "STEPS",
            "When step 2 is stopped",
            "1",
            "Claude",
            "Build it.",
            "↺Back to 1 when stopped",
            "Finn Olsen",
            "No prompt yet.",
            "Add a step",
            "Pause it",
            "Remove this workflow",
        ],
    );
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"search_workflows {"ids":["ship"]}"#)
    );
    assert_eq!(
        label(&live, "wf-step-1"),
        "When step 1 is done 2 Codex Review it. ↺Back to 1 when stopped"
    );
    // A later step's own time is said on its row.
    let weekly = step("w", CODEX, r#","schedule":"0 7 * * 1""#);
    // Line ends and runs of spaces are one space, as the browser shows them.
    let weekly = weekly.replace(r#""prompt":"""#, r#""prompt":"Stop.\n\n  Read the note.""#);
    let timed = workflow("t", "t", "Timed", false, &[step("s", CLAUDE, ""), weekly]);
    live.answer("search_workflows", &listed(&[&timed]));
    go(&mut live, "/workflows/t");
    says(
        &mut live,
        &["Every Monday at 07:00 UTC", "Stop. Read the note."],
    );
    live.answer("search_workflows", &listed(&[&ship(false)]));
    go(&mut live, "/workflows/ship");
    // The team is named once its people are read; before that the way up leads to Work.
    says(&mut live, &["Product", "Ship a change"]);
    press(&mut live, "wf-team");
    there(&mut live, "/teams/Product");
}

#[test]
fn a_team_not_known_is_called_team_and_leads_to_work() {
    let mut live = app();
    let lost = workflow("l", "gone", "Lost", true, &[step("s", CODEX, "")]);
    live.answer("search_workflows", &listed(&[&lost]));
    go(&mut live, "/workflows/l");
    says(&mut live, &["Paused", "Team", "Turn it back on", "By hand"]);
    press(&mut live, "wf-team");
    there(&mut live, "/work");
}

#[test]
fn a_step_is_not_added_past_twenty() {
    let mut live = app();
    let steps: Vec<String> = (0..20)
        .map(|i| step(&format!("s{i}"), CLAUDE, ""))
        .collect();
    let full = workflow("f", "t", "Full", false, &steps);
    live.answer("search_workflows", &listed(&[&full]));
    go(&mut live, "/workflows/f");
    says(&mut live, &["20"]);
    assert!(!has(&live, "wf-add-step"));
}

#[test]
fn the_name_is_changed_cancelled_and_refused() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    press(&mut live, "wf-name");
    until(&mut live, |live| has(live, "wf-name-input"));
    press(&mut live, "wf-cancel");
    until(&mut live, |live| !has(live, "wf-name-input"));
    // Nothing but spaces is not sent.
    press(&mut live, "wf-name");
    until(&mut live, |live| has(live, "wf-name-input"));
    live.focus("wf-name-input");
    live.rt.update(|s, _| {
        s.navigation.workflow.set_name("   ");
    });
    live.poll();
    press(&mut live, "wf-save");
    live.focus("wf-name-input");
    hit(&mut live, Key::Enter);
    live.poll();
    assert!(edits(&live).is_empty());
    // A refusal keeps what was typed; Return sends it without the spaces round it.
    live.rt.update(|s, _| {
        s.navigation.workflow.set_name("  Shipping ");
    });
    live.answer("edit_workflow", "!That name is taken.");
    live.focus("wf-name-input");
    hit(&mut live, Key::Enter);
    live.poll();
    assert!(disabled(&mut live, "Save") && disabled(&mut live, "Cancel"));
    settled(&mut live);
    says(&mut live, &["That name is taken."]);
    assert!(has(&live, "wf-name-input"));
    let renamed = ship(false).replace("\"name\":\"Ship a change\"", "\"name\":\"Shipping\"");
    live.answer("edit_workflow", &listed(&[&renamed]));
    press(&mut live, "wf-save");
    settled(&mut live);
    // The saved answer is shown though the read still says otherwise.
    says(&mut live, &["Shipping"]);
    until(&mut live, |live| !has(live, "wf-name-input"));
    assert!(!live.shows("That name is taken."));
    let sent = r#"{"change":[{"id":"ship","name":"Shipping"}]}"#;
    assert_eq!(edits(&live), [sent, sent]);
}

#[test]
fn pausing_sends_the_change_turns_everything_off_and_shows_the_answer() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Pause it"]);
    live.answer("edit_workflow", &listed(&[&ship(true)]));
    press(&mut live, "wf-pause");
    live.poll();
    for name in [
        "Ship a change",
        "Add a step",
        "Pause it",
        "Remove this workflow",
    ] {
        assert!(disabled(&mut live, name), "{name}");
    }
    let first = label(&live, "wf-step-0");
    assert!(disabled(&mut live, &first));
    settled(&mut live);
    says(&mut live, &["Paused", "Turn it back on"]);
    live.answer("edit_workflow", &listed(&[&ship(false)]));
    press(&mut live, "wf-pause");
    settled(&mut live);
    says(&mut live, &["On", "Pause it"]);
    assert_eq!(
        edits(&live),
        [
            r#"{"change":[{"id":"ship","paused":true}]}"#,
            r#"{"change":[{"id":"ship","paused":false}]}"#,
        ]
    );
}

#[test]
fn a_refusal_and_no_answer_say_the_words_of_the_page() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Pause it"]);
    live.answer("edit_workflow", r#"={"ok":false,"problems":[]}"#);
    press(&mut live, "wf-pause");
    settled(&mut live);
    says(&mut live, &["Could not update the workflow."]);
    live.answer("edit_workflow", "!Not now.");
    press(&mut live, "wf-pause");
    settled(&mut live);
    says(&mut live, &["Not now."]);
    live.answer("edit_workflow", "@200 OK\nnot an answer");
    press(&mut live, "wf-remove");
    settled(&mut live);
    says(&mut live, &["Could not update the workflow."]);
    assert_eq!(address(&live), "/workflows/ship");
}

#[test]
fn removing_leads_to_the_team_even_after_the_page_was_left() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    // Removing leads to the team the page knows when pressed.
    says(&mut live, &["Product", "Remove this workflow"]);
    live.answer("edit_workflow", "[]");
    press(&mut live, "wf-remove");
    go(&mut live, "/knowledge");
    settled(&mut live);
    there(&mut live, "/teams/Product");
    assert_eq!(edits(&live), [r#"{"remove":["ship"]}"#]);
}

#[test]
fn a_page_is_blank_while_read_says_gone_and_can_be_tried_again() {
    let mut live = app();
    live.before_answers(|live| {
        go(live, "/workflows/ship");
        assert!(live.shown().iter().all(|t| t != "Workflow"));
    });
    says(&mut live, &["Workflow"]);
    live.answer("search_workflows", "[]");
    go(&mut live, "/workflows/nope");
    says(
        &mut live,
        &["Workflow", "This workflow did not load.", "It is gone."],
    );
    live.answer("search_workflows", "!Nope.");
    press(&mut live, "failed-retry");
    says(&mut live, &["Tried again just now. Nope."]);
    live.answer("search_workflows", &listed(&[&ship(false)]));
    press(&mut live, "failed-retry");
    says(&mut live, &["Ship a change"]);
}

#[test]
fn a_change_of_people_reads_them_again_and_leaves_the_workflow() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Finn Olsen"]);
    assert_eq!(live.rt.state.navigation.destination, Destination::Workflow);
    live.answer("search_users", &USERS.replace("Finn Olsen", "Finn O."));
    live.asked();
    live.rt.update(|s, _| {
        for topic in ["users", "tasks", "workflows"] {
            s.changed(topic);
        }
    });
    says(&mut live, &["Finn O."]);
    let asked = live.asked();
    assert!(!asked.iter().any(|a| a == "search_workflows"), "{asked:?}");
}

#[test]
fn naming_does_not_move_focus_and_escape_keeps_typing() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    press(&mut live, "wf-name");
    until(&mut live, |l| has(l, "wf-name-input"));
    assert_ne!(live.focused().as_deref(), Some("wf-name-input"));
    hit(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("wf-name-input"));
    hit(&mut live, Key::Escape);
    assert_eq!(live.focused().as_deref(), Some("wf-name-input"));
    live.answer("edit_workflow", "!No.");
    hit(&mut live, Key::Enter);
    hit(&mut live, Key::Enter);
    settled(&mut live);
    says(&mut live, &["No."]);
    assert_eq!(edits(&live).len(), 1);
    assert_eq!(live.focused(), None);
    press(&mut live, "wf-cancel");
    until(&mut live, |l| has(l, "wf-name"));
    assert_eq!(live.focused(), None);
}

#[test]
fn a_late_pause_belongs_only_to_the_visit_that_sent_it() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Pause it"]);
    live.answer("edit_workflow", &listed(&[&ship(true)]));
    press(&mut live, "wf-pause");
    go(&mut live, "/teams/Product");
    back(&mut live);
    settled(&mut live);
    says(&mut live, &["Pause it"]);
    assert_eq!(address(&live), "/workflows/ship");
}

#[test]
fn a_different_person_cannot_submit_the_open_workflow() {
    let mut live = app();
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Pause it"]);
    live.rt
        .update(|s, _| s.status.as_mut().unwrap().user = "other".into());
    live.click("wf-pause");
    until(&mut live, |l| !has(l, "wf-pause"));
    assert!(edits(&live).is_empty());
}

#[test]
fn retrying_an_example_uses_fresh_steps_and_back_returns_to_the_page_left_open() {
    let mut live = app();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    go(&mut live, "/teams/Product");
    says(&mut live, &["WORKFLOWS", "Ship a change"]);
    press(&mut live, "wf-or");
    live.answer("edit_workflow", "!Busy.");
    press(&mut live, "wf-example-0");
    live.click("wf-example-0");
    settled(&mut live);
    says(&mut live, &["Busy."]);
    assert_eq!(edits(&live).len(), 1);
    live.rt.update(|s, _| s.look = crate::design::Look::Dark);
    live.poll();
    live.answer("edit_workflow", &listed(&[&ship(false)]));
    press(&mut live, "wf-example-0");
    go(&mut live, "/knowledge");
    settled(&mut live);
    says(&mut live, &["STEPS", "Ship a change"]);
    assert!(!live.shows("Busy."));
    let sent = edits(&live);
    assert_eq!(sent.len(), 2);
    assert_ne!(sent[0], sent[1]);
    back(&mut live);
    there(&mut live, "/knowledge");
}

#[test]
fn a_live_change_of_people_keeps_the_draft_and_the_saved_answer() {
    let mut live = app();
    live.answer("search_users", "[]");
    go(&mut live, "/workflows/ship");
    says(&mut live, &["Team", "Someone who left"]);
    live.answer("edit_workflow", &listed(&[&ship(true)]));
    press(&mut live, "wf-pause");
    settled(&mut live);
    says(&mut live, &["Turn it back on"]);
    press(&mut live, "wf-name");
    until(&mut live, |l| has(l, "wf-name-input"));
    live.rt
        .update(|s, _| s.navigation.workflow.set_name("Draft"));
    live.answer("search_users", USERS);
    live.answer("search_workflows", "[]");
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Product", "Finn Olsen", "Turn it back on"]);
    press(&mut live, "wf-save");
    settled(&mut live);
    assert_eq!(
        edits(&live)[1],
        r#"{"change":[{"id":"ship","name":"Draft"}]}"#
    );
    assert_eq!(live.focused(), None);
    back(&mut live);
    forward(&mut live);
    says(&mut live, &["It is gone."]);
}
