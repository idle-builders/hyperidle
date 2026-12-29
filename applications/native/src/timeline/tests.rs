//! thread-timeline.test.ts and thread-page.test.ts, scenario by scenario.

use super::*;
use serde_json::json;

fn msg(id: &str, sender: &str, at: &str, kind: &str, payload: Value) -> Value {
    json!({"id":id,"threadId":"t","senderId":sender,"type":kind,"payload":payload,
        "resolvedAt":null,"deletedAt":null,"redactedAt":null,
        "createdAt":format!("2026-10-20T{at}:00.000Z")})
}

/// A task or a document started at `at`.
fn made(id: &str, at: &str) -> Value {
    json!({"id":id,"createdAt":format!("2026-10-20T{at}:00.000Z")})
}

fn who(id: &str) -> String {
    match id {
        "me" => "You",
        "maya" => "Maya",
        _ => "Builder",
    }
    .into()
}

fn id(row: &Value) -> &str {
    string(row, "id").unwrap()
}

fn said(entries: &[Entry]) -> Vec<String> {
    let ids = |rows: &[&Value]| rows.iter().map(|r| id(r)).collect::<Vec<_>>().join(",");
    entries
        .iter()
        .map(|e| match e {
            Entry::Said { sender, rows, .. } => format!("{sender}: {}", ids(rows)),
            Entry::Event { words, .. } => words.clone(),
            Entry::Huddle { row, rows } => format!("huddle {}: {}", id(row), ids(rows)),
            Entry::Task(task) => format!("strip {}", id(task)),
            Entry::Made(doc) => format!("made {}", id(doc)),
        })
        .collect()
}

#[test]
fn close_messages_group_and_a_task_answers_and_verdicts_stand_where_they_happened() {
    let text = |t: &str| json!({ "text": t });
    let rows = [
        msg("1", "maya", "08:12", "plain", text("Three tickets")),
        msg("2", "me", "08:13", "plain", text("@Builder take it")),
        msg("3", "builder", "08:13", "plain", text("Taking it")),
        msg(
            "4",
            "builder",
            "12:31",
            "questionnaire",
            json!({"title":"Name?"}),
        ),
        msg(
            "5",
            "me",
            "12:40",
            "answer",
            json!({"resolvesMessageId":"4","option":"Your first bill"}),
        ),
        msg("6", "builder", "12:48", "plain", text("Went with it")),
        msg(
            "7",
            "builder",
            "12:49",
            "review",
            json!({"title":"Trial-end explainer","reasoning":[]}),
        ),
        msg(
            "8",
            "me",
            "15:20",
            "verdict",
            json!({"decision":"reject","resolvesMessageId":"7","note":"Wrong"}),
        ),
        msg(
            "9",
            "maya",
            "15:30",
            "verdict",
            json!({"decision":"approve","resolvesMessageId":"7"}),
        ),
    ];
    let tasks = [made("task", "08:13")];
    assert_eq!(
        said(&timeline(&rows, &[&tasks[0]], &[], who)),
        [
            "maya: 1",
            "me: 2",
            "builder: 3",
            "strip task",
            "builder: 4",
            "You went with Your first bill",
            "builder: 6,7",
            "You rejected Trial-end explainer",
            "Maya approved Trial-end explainer",
        ]
    );
}

#[test]
fn a_typed_answer_and_a_verdict_on_a_missing_review_say_so() {
    let rows = [
        msg(
            "1",
            "me",
            "10:00",
            "answer",
            json!({"resolvesMessageId":"q","text":"Next week"}),
        ),
        msg(
            "2",
            "maya",
            "10:01",
            "verdict",
            json!({"decision":"approve","resolvesMessageId":"gone"}),
        ),
        msg("3", "maya", "10:02", "answer", json!({"redacted":true})),
    ];
    assert_eq!(
        said(&timeline(&rows, &[], &[], who)),
        [
            "You answered: Next week",
            "Maya approved the review",
            "maya: 3"
        ]
    );
}

#[test]
fn a_block_holds_messages_at_most_five_minutes_apart() {
    let at = |id, at| msg(id, "maya", at, "plain", json!({"text":id}));
    let rows = [at("1", "10:00"), at("2", "10:05"), at("3", "10:11")];
    assert_eq!(
        said(&timeline(&rows, &[], &[], who)),
        ["maya: 1,2", "maya: 3"]
    );
}

#[test]
fn huddle_message_and_marked_messages_fold_into_one_entry() {
    let rows = [
        msg("h1", "me", "10:00", "huddle", json!({})),
        msg(
            "p1",
            "maya",
            "10:01",
            "plain",
            json!({"text":"hi there","huddle":"h1"}),
        ),
        msg(
            "p2",
            "maya",
            "10:02",
            "plain",
            json!({"text":"and another","huddle":"h1"}),
        ),
    ];
    assert_eq!(said(&timeline(&rows, &[], &[], who)), ["huddle h1: p1,p2"]);
}

#[test]
fn unmarked_messages_stay_outside_the_huddle() {
    let rows = [
        msg("h1", "me", "10:00", "huddle", json!({})),
        msg(
            "p1",
            "maya",
            "10:01",
            "plain",
            json!({"text":"in call","huddle":"h1"}),
        ),
        msg("p2", "maya", "10:02", "plain", json!({"text":"outside"})),
    ];
    assert_eq!(
        said(&timeline(&rows, &[], &[], who)),
        ["huddle h1: p1", "maya: p2"]
    );
}

#[test]
fn a_message_today_shows_its_time_and_an_older_one_names_its_day() {
    let now = parse_iso_ms("2026-10-21T15:00:00Z").unwrap();
    let at = |day: &str| clock(&format!("2026-{day}T08:12:00Z"), now, |_| 0);
    assert_eq!(at("10-21"), "08:12");
    assert_eq!(at("10-20"), "yesterday 08:12");
    assert_eq!(at("10-15"), "Thu 08:12");
    assert_eq!(at("10-14"), "14 Oct 08:12");
    assert_eq!(at("09-01"), "1 Sept 08:12");
    // The days are the computer's own.
    assert_eq!(clock("2026-10-20T23:30:00Z", now, |_| 7200), "01:30");
}

fn reply(id: &str, kind: &str) -> Value {
    msg(id, "me", "10:00", kind, json!({"resolvesMessageId":"ask"}))
}

fn with(mut row: Value, field: &str, value: Value) -> Value {
    row[field] = value;
    row
}

#[test]
fn an_answer_or_verdict_uses_the_last_visible_resolution() {
    for kind in ["answer", "verdict"] {
        let now = Value::from("2026-10-20T10:00:00.000Z");
        let raw = [
            with(reply("deleted", kind), "deletedAt", now.clone()),
            with(reply("removed", kind), "payload", json!({"redacted":true})),
            with(reply("hidden", kind), "redactedAt", now),
            reply("latest", kind),
            reply("old", kind),
        ];
        let shown = messages(&raw);
        assert_eq!(
            shown.iter().map(id).collect::<Vec<_>>(),
            ["old", "latest", "hidden", "removed"]
        );
        let resolved = resolving(&shown);
        assert_eq!(resolved.len(), 1);
        assert_eq!(id(resolved["ask"]), "latest");
    }
}

#[test]
fn an_unloaded_thread_has_no_messages() {
    assert!(messages(&[]).is_empty());
    assert!(resolving(&[]).is_empty());
    assert!(timeline(&[], &[], &[], who).is_empty());
}

#[test]
fn equal_times_bad_dates_exact_five_minutes_empty_option_and_dst() {
    // Equal timestamps preserve input order.
    let same_time = [
        msg("first", "maya", "10:00", "plain", json!({"text":"1"})),
        msg("second", "maya", "10:00", "plain", json!({"text":"2"})),
    ];
    assert_eq!(
        said(&timeline(&same_time, &[], &[], who)),
        ["maya: first,second"]
    );

    // Five minutes exactly groups; one millisecond over splits.
    let raw_at = |id: &str, created_at: &str| {
        json!({"id":id,"threadId":"t","senderId":"maya","type":"plain",
            "payload":{"text":id},"resolvedAt":null,"deletedAt":null,"redactedAt":null,
            "createdAt":created_at})
    };
    let edge = [
        raw_at("1", "2026-10-20T10:00:00.000Z"),
        raw_at("2", "2026-10-20T10:05:00.000Z"),
        raw_at("3", "2026-10-20T10:10:00.001Z"),
        raw_at("4", "not-a-date"),
        raw_at("5", "not-a-date"),
    ];
    assert_eq!(
        said(&timeline(&edge, &[], &[], who)),
        ["maya: 1,2", "maya: 3", "maya: 4", "maya: 5"]
    );

    // Empty option still renders "went with ", not "answered: ", even when the question is absent.
    let empty_opt = [msg(
        "a1",
        "me",
        "10:00",
        "answer",
        json!({"resolvesMessageId":"missing-q","option":""}),
    )];
    assert_eq!(
        said(&timeline(&empty_opt, &[], &[], who)),
        ["You went with "]
    );

    // Bad date -> empty clock string.
    let now = parse_iso_ms("2026-10-25T10:00:00Z").unwrap();
    assert_eq!(clock("not-a-date", now, |_| 0), "");

    // DST fall-back (25-hour day): 2026-10-24 23:30 UTC+2 -> 2026-10-25 10:00 UTC+1 is yesterday.
    let dst_fall = |ms: i64| {
        let change = parse_iso_ms("2026-10-25T01:00:00Z").unwrap();
        if ms < change { 7200 } else { 3600 }
    };
    assert_eq!(
        clock("2026-10-24T21:30:00Z", now, dst_fall),
        "yesterday 23:30"
    );
    // DST spring-forward (23-hour day): 2026-03-28 23:30 UTC+1 -> 2026-03-29 10:00 UTC+2 is yesterday.
    let spring_now = parse_iso_ms("2026-03-29T08:00:00Z").unwrap();
    let dst_spring = |ms: i64| {
        let change = parse_iso_ms("2026-03-29T01:00:00Z").unwrap();
        if ms < change { 3600 } else { 7200 }
    };
    assert_eq!(
        clock("2026-03-28T22:30:00Z", spring_now, dst_spring),
        "yesterday 23:30"
    );
    // Future day (< 7) names its weekday, matching thread-timeline.ts (`days < 7`).
    assert_eq!(clock("2026-10-26T08:12:00Z", now, |_| 0), "Mon 08:12");
}

#[test]
fn what_was_made_sits_where_it_was_made_and_splits_the_senders_block() {
    let rows = [
        msg("1", "maya", "08:12", "plain", json!({"text":"Show it?"})),
        msg("2", "builder", "09:30", "plain", json!({"text":"Here"})),
        msg("3", "builder", "09:32", "plain", json!({"text":"And more"})),
    ];
    let docs = [made("app", "09:29")];
    assert_eq!(
        said(&timeline(&rows, &[], &docs, who)),
        ["maya: 1", "made app", "builder: 2,3"]
    );
    // A task made between two messages of one sender splits their block.
    let docs = [made("app", "09:31")];
    assert_eq!(
        said(&timeline(&rows, &[], &docs, who)),
        ["maya: 1", "builder: 2", "made app", "builder: 3"]
    );
    // At one moment: the message, then tasks in their order, then documents in theirs.
    let (tasks, docs) = (
        [made("t2", "09:30"), made("t1", "09:30")],
        [made("d", "09:30")],
    );
    assert_eq!(
        said(&timeline(&rows, &[&tasks[0], &tasks[1]], &docs, who)),
        [
            "maya: 1",
            "builder: 2",
            "strip t2",
            "strip t1",
            "made d",
            "builder: 3"
        ]
    );
}

#[test]
fn only_the_tasks_without_a_parent_among_them_are_shown() {
    let tasks = [
        json!({"id":"a","parentTaskId":null}),
        json!({"id":"b","parentTaskId":"a"}),
        json!({"id":"c","parentTaskId":"elsewhere"}),
    ];
    let ids: Vec<&str> = roots(&tasks).into_iter().map(id).collect();
    assert_eq!(ids, ["a", "c"]);
}

#[test]
fn a_tasks_state_reads_as_on_the_old_page() {
    use crate::design::marks::Dot;
    for (need, state, reviews, words, dot) in [
        (
            Some("review"),
            "review",
            2,
            "Needs review · 2 reviews",
            Dot::Wait,
        ),
        (
            Some("review"),
            "review",
            1,
            "Needs review · 1 review",
            Dot::Wait,
        ),
        (Some("review"), "review", 0, "Needs review", Dot::Wait),
        (Some("stuck"), "blocked", 0, "Stuck", Dot::Wait),
        (Some("input"), "in_progress", 0, "Needs input", Dot::Wait),
        (None, "in_progress", 0, "Under way", Dot::Live),
        (None, "done", 0, "Done", Dot::Done),
        (None, "accepted", 0, "Queued", Dot::Plain),
        (None, "killed", 0, "Stopped", Dot::Plain),
    ] {
        let task = json!({"state":state,"need":need});
        let (said, shown) = work_state(&task, reviews);
        assert_eq!(said, words);
        assert!(shown == dot, "{words}");
    }
}
