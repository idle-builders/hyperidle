//! The step editor, through the real screens: what it offers, what it sends and what it keeps.

use super::*;
use rune::{a11y::Toggled, memo::MemoVerifyMode};

const TEAM: &str = r#"[
{"id":"u","name":"Finn Olsen","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"maya","name":"Maya Chen","kind":"human","status":"inactive","teams":[{"id":"t","name":"Product"}]},
{"id":"builder","name":"Builder","kind":"ai","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"asleep","name":"Asleep","kind":"ai","status":"inactive","teams":[{"id":"t","name":"Product"}]},
{"id":"gone","name":"Gone","kind":"ai","status":"retired","teams":[{"id":"t","name":"Product"}]},
{"id":"run","name":"Claude for Finn","kind":"ai","status":"active","run":true,"teams":[{"id":"t","name":"Product"}]},
{"id":"sys","name":"System","kind":"ai","role":"system","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"far","name":"Far Away","kind":"human","status":"active","teams":[{"id":"o","name":"Other"}]}]"#;

/// The page of a workflow with `steps`, whose saves answer with the same.
fn open(steps: &[String]) -> Live {
    let mut live = app();
    live.rt.verify_memos(MemoVerifyMode::Strict { every: 1 });
    live.answer("search_users", TEAM);
    let wf = listed(&[&workflow("w", "t", "Plan", false, steps)]);
    live.answer("search_workflows", &wf);
    live.answer("edit_workflow", &wf);
    go(&mut live, "/workflows/w");
    // The team is named once its people are read, whom the editor offers.
    says(&mut live, &["Plan", "Product"]);
    until(&mut live, |live| has(live, "wf-step-0"));
    live
}

fn program(id: &str, extra: &str) -> String {
    step(id, CLAUDE, extra)
}

/// Waits until `key` is there, and presses it.
fn tap(live: &mut Live, key: &str) {
    press(live, key);
    live.poll();
}

/// Opens the menu of the select `key` and picks `id`.
fn pick(live: &mut Live, key: &str, id: &str) {
    tap(live, key);
    live.rt.resolve_popup(Some(id)).expect(id);
    live.poll();
}

/// What the closed select named `name` says.
fn says_in(live: &mut Live, name: &str) -> String {
    let tree = live.rt.accessibility_tree();
    let node = tree.nodes.iter().find(|(_, n)| n.label() == Some(name));
    node.and_then(|(_, n)| n.value())
        .unwrap_or_default()
        .to_owned()
}

fn pressed(live: &mut Live, name: &str) -> bool {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .any(|(_, n)| n.label() == Some(name) && n.toggled() == Some(Toggled::True))
}

/// The chips of a line, in the order shown.
fn chips(live: &Live, prefix: &str) -> Vec<String> {
    (0..)
        .map_while(|i| {
            let key = format!("{prefix}{i}");
            has(live, &key).then(|| label(live, &key))
        })
        .collect()
}

/// Clears the field `key` and types `words` into it.
fn retype(live: &mut Live, key: &'static str, words: &str) {
    until(live, |live| has(live, key));
    live.focus(key);
    live.rt.key(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    if words.is_empty() {
        hit(live, Key::Backspace);
    }
    live.write(words);
    live.poll();
}

fn save(live: &mut Live) -> String {
    let before = edits(live).len();
    tap(live, "wf-step-save");
    settled(live);
    let sent = edits(live);
    assert_eq!(sent.len(), before + 1, "nothing was sent");
    sent[before].clone()
}

fn changed(steps: &[&str]) -> String {
    crate::local::sorted(&format!(
        r#"{{"change":[{{"id":"w","steps":[{}]}}]}}"#,
        steps.join(",")
    ))
}

#[test]
fn a_step_opens_in_place_one_at_a_time_and_drops_what_was_typed() {
    let mut live = open(&[
        program("a", r#","prompt":"First.""#),
        program("b", r#","prompt":"Second.""#),
    ]);
    tap(&mut live, "wf-step-0");
    says(&mut live, &["Starts", "Who", "Prompt", "Cancel", "Save"]);
    assert!(!has(&live, "wf-step-0") && has(&live, "wf-step-1"));
    assert!(!has(&live, "wf-add-step"));
    retype(&mut live, "wf-prompt", "Typed.");
    tap(&mut live, "wf-step-1");
    assert!(has(&live, "wf-step-0") && !has(&live, "wf-step-1"));
    tap(&mut live, "wf-step-0");
    says(&mut live, &["First."]);
    assert!(!live.shows("Typed."));
    tap(&mut live, "wf-step-cancel");
    until(&mut live, |l| has(l, "wf-add-step"));
    assert!(!has(&live, "wf-editor"));
    assert_eq!(live.focused(), None);
    assert!(edits(&live).is_empty());
}

#[test]
fn a_new_step_starts_after_the_one_before_and_keeps_the_others_as_they_are() {
    let first = program("a", r#","schedule":"*/15 9-17 * * 1-5","prompt":"Do.""#);
    let second = step(
        "b",
        CODEX,
        r#","event":"task.changed","filter":{"objectId":"o","state":"blocked"},"prompt":"Watch.""#,
    );
    let mut live = open(&[first.clone(), second.clone()]);
    tap(&mut live, "wf-add-step");
    says(&mut live, &["3", "When", "Add step"]);
    assert!(pressed(&mut live, "After a step") && pressed(&mut live, "Claude"));
    assert_eq!(says_in(&mut live, "Which step"), "step 2");
    assert_eq!(says_in(&mut live, "Becomes"), "is done");
    assert!(!has(&live, "wf-run") && !has(&live, "wf-drop"));
    let added = step(
        "new",
        CLAUDE,
        r#","event":"task.changed","filter":{"step":"b","state":"done"}"#,
    );
    let saved = workflow("w", "t", "Plan", false, &[first, second, added]);
    live.answer("edit_workflow", &listed(&[&saved]));
    let sent = save(&mut live);
    assert_eq!(
        sent,
        changed(&[
            r#"{"id":"a","who":{"type":"program","program":"claude"},"schedule":"*/15 9-17 * * 1-5"}"#,
            r#"{"id":"b","who":{"type":"program","program":"codex"},"event":"task.changed","filter":{"objectId":"o","state":"blocked"}}"#,
            r#"{"who":{"type":"program","program":"claude"},"event":"task.changed","filter":{"step":"b","state":"done"}}"#,
        ])
    );
    // The server's answer, with its own id, is shown and the editor is gone.
    says(&mut live, &["When step 2 is done", "Add a step"]);
    assert!(has(&live, "wf-step-2") && !has(&live, "wf-editor"));
}

#[test]
fn a_prompt_saved_on_each_kind_of_step_keeps_its_trigger() {
    let steps = [
        program(
            "a",
            r#","event":"task.changed","filter":{"objectId":"o","state":"blocked"},"prompt":"Watch.""#,
        ),
        program("b", r#","prompt":"By hand.""#),
        program(
            "c",
            r#","event":"task.changed","filter":{"step":"a"},"prompt":"Follow.""#,
        ),
        program("d", r#","schedule":"0 9 * * 1,3","prompt":"Timed.""#),
    ];
    let kept = [
        r#"{"id":"a","who":{"type":"program","program":"claude"},"event":"task.changed","filter":{"objectId":"o","state":"blocked"}"#,
        r#"{"id":"b","who":{"type":"program","program":"claude"}"#,
        r#"{"id":"c","who":{"type":"program","program":"claude"},"event":"task.changed","filter":{"step":"a"}"#,
        r#"{"id":"d","who":{"type":"program","program":"claude"},"schedule":"0 9 * * 1,3""#,
    ];
    for at in 0..steps.len() {
        let mut live = open(&steps);
        tap(&mut live, &format!("wf-step-{at}"));
        // What the simple choices cannot say is offered in words, and is what is picked.
        match at {
            0 => assert_eq!(
                says_in(&mut live, "What happens"),
                "When a task is blocked (only o)"
            ),
            2 => assert_eq!(says_in(&mut live, "Becomes"), "changes"),
            3 => {
                assert_eq!(says_in(&mut live, "How often"), "0 9 * * 1,3 UTC");
                assert!(!has(&live, "wf-day") && !has(&live, "wf-time"));
            }
            _ => assert!(pressed(&mut live, "By hand")),
        }
        retype(&mut live, "wf-prompt", "Edited.");
        let sent = save(&mut live);
        let wanted: Vec<String> = kept
            .iter()
            .enumerate()
            .map(|(i, step)| {
                let prompt = if i == at {
                    r#","prompt":"Edited."}"#
                } else {
                    "}"
                };
                format!("{step}{prompt}")
            })
            .collect();
        let wanted: Vec<&str> = wanted.iter().map(String::as_str).collect();
        assert_eq!(sent, changed(&wanted));
    }
}

#[test]
fn a_time_replaces_a_loop_and_its_mark() {
    let after = |id: &str, on: &str, state: &str| {
        program(
            id,
            &format!(r#","event":"task.changed","filter":{{"step":"{on}","state":"{state}"}}"#),
        )
    };
    let mut live = open(&[after("a", "b", "killed"), after("b", "a", "done")]);
    says(&mut live, &["↺Back to 1 when stopped"]);
    tap(&mut live, "wf-step-0");
    tap(&mut live, "wf-starts-time");
    assert_eq!(says_in(&mut live, "How often"), "Every week");
    assert_eq!(says_in(&mut live, "Day"), "Monday");
    says(&mut live, &["on", "at", "UTC"]);
    pick(&mut live, "wf-often", "day");
    assert!(!has(&live, "wf-day"));
    enter_time(&mut live, "1430");
    let new = program("a", r#","schedule":"30 14 * * *""#);
    let saved = workflow("w", "t", "Plan", false, &[new, after("b", "a", "done")]);
    live.answer("edit_workflow", &listed(&[&saved]));
    let sent = save(&mut live);
    assert!(sent.contains(r#""schedule":"30 14 * * *","#), "{sent}");
    says(&mut live, &["Every day at 14:30 UTC"]);
    assert!(!live.shows("↺Back to 1 when stopped"));
}

#[test]
fn a_week_and_a_month_send_their_schedules_and_an_empty_time_is_not_sent() {
    for (often, day, time, wanted) in [
        ("week", "Friday", "1430", "30 14 * * 5"),
        ("week", "Friday", "930", "30 9 * * 5"),
        ("week", "Friday", "9:05", "5 9 * * 5"),
        ("week", "Friday", "08:05", "5 8 * * 5"),
        ("week", "Sunday", "23:59", "59 23 * * 0"),
        ("month", "", "09:00", "0 9 1 * *"),
    ] {
        let mut live = open(&[program("a", "")]);
        tap(&mut live, "wf-step-0");
        tap(&mut live, "wf-starts-time");
        pick(&mut live, "wf-often", often);
        if !day.is_empty() {
            pick(&mut live, "wf-day", day);
        }
        tap(&mut live, "wf-time");
        hit(&mut live, Key::Backspace);
        assert!(disabled(&mut live, "Save"));
        enter_time(&mut live, time);
        hit(&mut live, Key::Enter);
        settled(&mut live);
        let sent = edits(&live);
        assert!(
            sent[0].contains(&format!(r#""schedule":"{wanted}""#)),
            "{sent:?}"
        );
    }
}

#[test]
fn each_event_sends_its_own_and_only_a_done_task_a_state() {
    for (choice, wanted) in [
        ("A task is created", r#""event":"task.created"}"#),
        ("A task changes", r#""event":"task.changed"}"#),
        (
            "A task is done",
            r#""event":"task.changed","filter":{"state":"done"}}"#,
        ),
        ("A thread starts", r#""event":"thread.created"}"#),
        ("A thread gets a message", r#""event":"thread.message"}"#),
        ("A document is created", r#""event":"document.created"}"#),
        ("A document changes", r#""event":"document.changed"}"#),
        ("Someone joins the team", r#""event":"user.created"}"#),
    ] {
        let mut live = open(&[program("a", "")]);
        tap(&mut live, "wf-step-0");
        // A lone step has no other to wait for.
        assert!(!has(&live, "wf-starts-step"));
        tap(&mut live, "wf-starts-event");
        assert_eq!(says_in(&mut live, "What happens"), "A task is created");
        if choice != "A task is created" {
            pick(&mut live, "wf-event", choice);
        }
        let sent = save(&mut live);
        assert!(
            sent.contains(&format!(r#"{{{},"id":"a","#, &wanted[..wanted.len() - 1])),
            "{choice}: {sent}"
        );
    }
}

#[test]
fn a_saved_event_opens_as_itself_and_one_outside_the_choices_is_kept() {
    for (trigger, said) in [
        (r#","event":"thread.message""#, "A thread gets a message"),
        (
            r#","event":"task.changed","filter":{"state":"done"}"#,
            "A task is done",
        ),
        (
            r#","event":"user.changed""#,
            "When someone's set-up changes",
        ),
        (
            r#","event":"task.changed","filter":{"state":"review"}"#,
            "When a task is in review",
        ),
    ] {
        let mut live = open(&[program("a", trigger)]);
        tap(&mut live, "wf-step-0");
        assert_eq!(says_in(&mut live, "What happens"), said);
        let sent = save(&mut live);
        let kept = format!(r#"{{{},"id":"a","#, &trigger[1..]);
        assert!(sent.contains(&kept), "{sent}");
    }
}

#[test]
fn a_later_step_shows_and_changes_the_state_it_waits_for() {
    let waits = |state: &str| {
        program(
            "b",
            &format!(r#","event":"task.changed","filter":{{"step":"a","state":"{state}"}}"#),
        )
    };
    let mut live = open(&[program("a", ""), waits("done")]);
    tap(&mut live, "wf-step-1");
    assert!(pressed(&mut live, "After a step"));
    assert_eq!(says_in(&mut live, "Which step"), "step 1");
    assert_eq!(says_in(&mut live, "Becomes"), "is done");
    // Another way and back again keeps what was picked.
    pick(&mut live, "wf-becomes", "review");
    tap(&mut live, "wf-starts-hand");
    tap(&mut live, "wf-starts-step");
    assert_eq!(says_in(&mut live, "Becomes"), "is in review");
    let sent = save(&mut live);
    assert!(
        sent.contains(r#""filter":{"state":"review","step":"a"}"#),
        "{sent}"
    );
    // A state outside the short list is offered too.
    let mut live = open(&[program("a", ""), waits("hold")]);
    tap(&mut live, "wf-step-1");
    assert_eq!(says_in(&mut live, "Becomes"), "is on hold");
    pick(&mut live, "wf-becomes", "accepted");
    assert_eq!(says_in(&mut live, "Becomes"), "is accepted");
}

#[test]
fn who_offers_the_programs_the_teams_agents_its_people_and_the_one_it_has() {
    let mut live = open(&[step("a", r#"{"type":"person","userId":"far"}"#, "")]);
    tap(&mut live, "wf-step-0");
    assert_eq!(
        chips(&live, "wf-who-"),
        [
            "Claude",
            "Codex",
            "Builder",
            "Finn Olsen",
            "Maya Chen",
            "Far Away"
        ]
    );
    assert!(pressed(&mut live, "Far Away") && !pressed(&mut live, "Claude"));
    tap(&mut live, "wf-who-2");
    assert!(pressed(&mut live, "Builder") && !pressed(&mut live, "Far Away"));
    let sent = save(&mut live);
    assert!(
        sent.contains(r#""who":{"agentId":"builder","type":"agent"}"#),
        "{sent}"
    );
    tap(&mut live, "wf-add-step");
    tap(&mut live, "wf-who-3");
    let sent = save(&mut live);
    assert!(
        sent.contains(r#""who":{"type":"person","userId":"u"}}"#),
        "{sent}"
    );
}

#[test]
fn a_step_another_starts_after_cannot_be_removed_and_others_keep_their_schedules() {
    let steps = [
        program("a", ""),
        program("b", r#","schedule":"0 9 * * 1""#),
        program("c", r#","schedule":"0 9 * * 2""#),
        program(
            "d",
            r#","event":"task.changed","filter":{"step":"c","state":"done"}"#,
        ),
    ];
    let mut live = open(&steps);
    tap(&mut live, "wf-step-2");
    says(
        &mut live,
        &["Change the steps that start after this one before removing it."],
    );
    assert!(!has(&live, "wf-drop"));
    tap(&mut live, "wf-step-1");
    until(&mut live, |l| has(l, "wf-drop"));
    assert!(!live.shows("Change the steps that start after this one before removing it."));
    tap(&mut live, "wf-drop");
    settled(&mut live);
    let claude = r#""who":{"type":"program","program":"claude"}"#;
    assert_eq!(
        edits(&live),
        [changed(&[
            &format!(r#"{{"id":"a",{claude}}}"#),
            &format!(r#"{{"id":"c",{claude},"schedule":"0 9 * * 2"}}"#),
            &format!(
                r#"{{"id":"d",{claude},"event":"task.changed","filter":{{"step":"c","state":"done"}}}}"#
            ),
        ])]
    );
    until(&mut live, |l| !has(l, "wf-editor"));
}

#[test]
fn a_lone_step_is_not_removed() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    assert!(!has(&live, "wf-drop") && has(&live, "wf-run"));
}

#[test]
fn run_it_now_needs_a_saved_step_and_says_started_beside_the_loop_words() {
    let after = |id: &str, on: &str, state: &str| {
        program(
            id,
            &format!(r#","event":"task.changed","filter":{{"step":"{on}","state":"{state}"}}"#),
        )
    };
    let mut live = open(&[
        after("a", "b", "killed"),
        after("b", "a", "done"),
        program("c", ""),
    ]);
    tap(&mut live, "wf-step-2");
    says(&mut live, &["Run it now"]);
    retype(&mut live, "wf-prompt", "New.");
    says(&mut live, &["Save to run"]);
    assert!(disabled(&mut live, "Save to run"));
    tap(&mut live, "wf-run");
    assert!(edits(&live).is_empty());
    retype(&mut live, "wf-prompt", "");
    says(&mut live, &["Run it now"]);
    tap(&mut live, "wf-run");
    settled(&mut live);
    says(&mut live, &["Started"]);
    assert!(!has(&live, "wf-editor"));
    tap(&mut live, "wf-step-1");
    tap(&mut live, "wf-run");
    settled(&mut live);
    says(&mut live, &["↺Back to 1 when stopped · Started"]);
    // Only the last one run says so.
    assert!(!live.shows("Started"));
    assert_eq!(edits(&live), [r#"{"run":["c"]}"#, r#"{"run":["b"]}"#]);
}

#[test]
fn saving_turns_everything_off_and_a_refusal_keeps_what_was_typed() {
    let mut live = open(&[program("a", ""), program("b", "")]);
    tap(&mut live, "wf-step-0");
    retype(&mut live, "wf-prompt", "Mine.");
    live.answer("edit_workflow", "!Not like that.");
    tap(&mut live, "wf-step-save");
    for name in [
        "Cancel",
        "Save",
        "By hand",
        "Claude",
        "Prompt",
        "Remove this step",
    ] {
        assert!(disabled(&mut live, name), "{name}");
    }
    let row = label(&live, "wf-step-1");
    assert!(disabled(&mut live, &row));
    settled(&mut live);
    says(&mut live, &["Not like that.", "Mine."]);
    assert!(has(&live, "wf-editor") && !disabled(&mut live, "Save"));
    // Cancel closes and leaves the words of the refusal, as the old page does.
    tap(&mut live, "wf-step-cancel");
    says(&mut live, &["Not like that.", "Add a step"]);
}

#[test]
fn what_is_picked_and_typed_stays_while_people_are_read_again() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    tap(&mut live, "wf-who-2");
    retype(&mut live, "wf-prompt", "Kept.");
    live.answer("search_users", &TEAM.replace("Finn Olsen", "Finn O."));
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Finn O.", "Kept."]);
    assert!(pressed(&mut live, "Builder"));
    // Pausing shows its answer and leaves the step open.
    let paused = workflow("w", "t", "Plan", true, &[program("a", "")]);
    live.answer("edit_workflow", &listed(&[&paused]));
    tap(&mut live, "wf-pause");
    settled(&mut live);
    says(&mut live, &["Paused", "Kept."]);
    assert!(pressed(&mut live, "Builder"));
    // Someone picked who is no longer offered cannot be saved.
    live.answer("search_users", r#"[{"id":"u","name":"Finn O.","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]}]"#);
    live.rt.update(|s, _| s.changed("users"));
    until(&mut live, |l| disabled_now(l, "wf-step-save"));
}

fn disabled_now(live: &Live, key: &str) -> bool {
    live.rt
        .elements()
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key) && e.disabled)
}

#[test]
fn tab_walks_the_form_and_return_presses_or_sends() {
    let mut live = open(&[program("a", ""), program("b", "")]);
    tap(&mut live, "wf-step-1");
    until(&mut live, |live| has(live, "wf-who-4"));
    let mut walked = Vec::new();
    for _ in 0..14 {
        hit(&mut live, Key::Tab);
        walked.push(live.focused().unwrap_or_default());
    }
    assert_eq!(
        walked,
        [
            "wf-starts-hand",
            "wf-starts-step",
            "wf-starts-time",
            "wf-starts-event",
            "wf-who-0",
            "wf-who-1",
            "wf-who-2",
            "wf-who-3",
            "wf-who-4",
            "wf-prompt",
            "wf-drop",
            "wf-run",
            "wf-step-cancel",
            "wf-step-save",
        ]
    );
    // Return on a chip presses it; in the text area it makes a line.
    live.focus("wf-starts-event");
    hit(&mut live, Key::Enter);
    live.poll();
    assert!(pressed(&mut live, "When something happens") && edits(&live).is_empty());
    live.focus("wf-prompt");
    live.write("One");
    hit(&mut live, Key::Enter);
    live.write("two");
    live.poll();
    assert!(edits(&live).is_empty());
    // On a closed select it sends the form, as in the browser.
    live.focus("wf-event");
    hit(&mut live, Key::Enter);
    settled(&mut live);
    let sent = edits(&live);
    assert!(sent[0].contains(r#""prompt":"One\ntwo""#), "{sent:?}");
}

#[test]
fn a_screen_reader_hears_the_selects_and_the_fields_by_name() {
    let mut live = open(&[program("a", ""), program("b", "")]);
    tap(&mut live, "wf-step-1");
    let named = |live: &mut Live, name: &str| {
        let tree = live.rt.accessibility_tree();
        tree.nodes.iter().any(|(_, n)| n.label() == Some(name))
    };
    tap(&mut live, "wf-starts-step");
    assert!(named(&mut live, "Which step") && named(&mut live, "Becomes"));
    tap(&mut live, "wf-starts-time");
    for name in [
        "How often",
        "Day",
        "Time (UTC)",
        "Hours",
        "Minutes",
        "Prompt",
    ] {
        assert!(named(&mut live, name), "{name}");
    }
    tap(&mut live, "wf-starts-event");
    assert!(named(&mut live, "What happens"));
}

fn enter_time(live: &mut Live, digits: &str) {
    tap(live, "wf-time");
    for digit in digits.chars() {
        hit(live, Key::Text(digit.to_string()));
    }
}

#[test]
fn clock_parts_clamp_digits_wrap_separately_and_clear_independently() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    tap(&mut live, "wf-starts-time");
    enter_time(&mut live, "2560");
    assert_eq!(says_in(&mut live, "Time (UTC)"), "23:59");
    hit(&mut live, Key::Left);
    hit(&mut live, Key::Up);
    assert_eq!(says_in(&mut live, "Time (UTC)"), "00:59");
    hit(&mut live, Key::Tab);
    hit(&mut live, Key::Up);
    assert_eq!(says_in(&mut live, "Time (UTC)"), "00:00");
    hit(&mut live, Key::Backspace);
    assert!(disabled(&mut live, "Save"));
    hit(&mut live, Key::Down);
    assert!(save(&mut live).contains(r#""schedule":"59 0 * * 1""#));
}

#[test]
fn the_clock_button_opens_both_lists_and_the_choices_reach_save() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    tap(&mut live, "wf-starts-time");
    tap(&mut live, "wf-time-clock");
    assert!(has(&live, "wf-time-picker"));
    for key in [
        Key::Text("4".into()),
        Key::Tab,
        Key::Down,
        Key::Tab,
        Key::Down,
    ] {
        hit(&mut live, key);
    }
    assert_eq!(says_in(&mut live, "Time (UTC)"), "10:01");
    hit(&mut live, Key::Escape);
    tap(&mut live, "wf-time-clock");
    for key in [Key::Down, Key::Right, Key::Up] {
        hit(&mut live, key);
    }
    assert_eq!(says_in(&mut live, "Time (UTC)"), "10:59");
    hit(&mut live, Key::Escape);
    assert_eq!(says_in(&mut live, "Time (UTC)"), "09:00");
    tap(&mut live, "wf-time-clock");
    tap(&mut live, "wf-time-0-10");
    tap(&mut live, "wf-time-1-3");
    hit(&mut live, Key::Enter);
    assert!(!has(&live, "wf-time-picker"));
    assert_eq!(says_in(&mut live, "Time (UTC)"), "10:03");
    tap(&mut live, "wf-time-clock");
    tap(&mut live, "wf-time-1-4");
    tap(&mut live, "wf-starts-hand");
    assert!(!has(&live, "wf-time-picker"));
    assert!(pressed(&mut live, "By hand"));
    tap(&mut live, "wf-starts-time");
    assert!(save(&mut live).contains(r#""schedule":"4 10 * * 1""#));
}

#[test]
fn a_pause_can_replace_hide_and_restore_the_open_row() {
    let mut live = open(&[program("a", ""), program("b", ""), program("c", "")]);
    tap(&mut live, "wf-step-2");
    retype(&mut live, "wf-prompt", "Typed");
    let pause = |live: &mut Live, steps: &[String], paused| {
        live.answer(
            "edit_workflow",
            &listed(&[&workflow("w", "t", "Plan", paused, steps)]),
        );
        tap(live, "wf-pause");
        settled(live);
    };
    pause(
        &mut live,
        &[
            program("a", ""),
            program("b", ""),
            program("fresh", r#","prompt":"Fresh""#),
        ],
        true,
    );
    says(&mut live, &["Fresh"]);
    pause(&mut live, &[program("a", "")], false);
    assert!(!has(&live, "wf-editor") && !has(&live, "wf-add-step"));
    pause(&mut live, &[program("a", ""), program("b", "")], true);
    says(&mut live, &["Add step"]);
    assert_eq!(says_in(&mut live, "Which step"), "step 2");
}

#[test]
fn pasting_a_prompt_sends_the_text_areas_line_endings() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    live.focus("wf-prompt");
    live.rt.paste("one\r\ntwo\rthree");
    live.poll();
    assert!(save(&mut live).contains(r#""prompt":"one\ntwo\nthree""#));
}

#[test]
fn the_clock_button_does_not_edit_or_send_the_time() {
    for key in [Key::Enter, Key::Text(" ".into()), Key::Tab] {
        let mut live = open(&[program("a", "")]);
        tap(&mut live, "wf-step-0");
        tap(&mut live, "wf-starts-time");
        tap(&mut live, "wf-time");
        hit(&mut live, Key::Tab);
        hit(&mut live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some("wf-time-clock"));
        hit(&mut live, Key::Text("1".into()));
        assert_eq!(says_in(&mut live, "Time (UTC)"), "09:00");
        hit(&mut live, key.clone());
        if key == Key::Tab {
            assert_eq!(live.focused().as_deref(), Some("wf-who-0"));
        } else {
            assert!(has(&live, "wf-time-picker"), "{key:?}");
        }
        assert!(edits(&live).is_empty());
    }
}

#[test]
fn saving_with_the_picker_open_keeps_the_time_editable_after_refusal() {
    let mut live = open(&[program("a", "")]);
    tap(&mut live, "wf-step-0");
    tap(&mut live, "wf-starts-time");
    tap(&mut live, "wf-time-clock");
    tap(&mut live, "wf-time-1-4");
    live.answer("edit_workflow", "!Try again.");
    tap(&mut live, "wf-step-save");
    assert!(!has(&live, "wf-time-picker"));
    settled(&mut live);
    says(&mut live, &["Try again."]);
    assert_eq!(says_in(&mut live, "Time (UTC)"), "09:04");
    enter_time(&mut live, "1234");
    assert!(save(&mut live).contains(r#""schedule":"34 12 * * 1""#));
}
