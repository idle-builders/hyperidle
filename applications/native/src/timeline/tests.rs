//! thread-timeline.test.ts and thread-page.test.ts, scenario by scenario.

use super::*;
use rune_json::json;

fn msg(id: &str, sender: &str, at: &str, kind: &str, payload: Value) -> Value {
    json!({"id":id,"threadId":"t","senderId":sender,"type":kind,"payload":payload,
        "resolvedAt":null,"deletedAt":null,"redactedAt":null,
        "createdAt":format!("2026-10-20T{at}:00.000Z")})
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
        })
        .collect()
}

#[test]
fn close_messages_group_and_answers_and_verdicts_are_events() {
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
    assert_eq!(
        said(&timeline(&rows, who)),
        [
            "maya: 1",
            "me: 2",
            "builder: 3",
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
        said(&timeline(&rows, who)),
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
    assert_eq!(said(&timeline(&rows, who)), ["maya: 1,2", "maya: 3"]);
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
    assert_eq!(said(&timeline(&rows, who)), ["huddle h1: p1,p2"]);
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
    assert_eq!(said(&timeline(&rows, who)), ["huddle h1: p1", "maya: p2"]);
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
    assert!(timeline(&[], who).is_empty());
}

#[test]
fn equal_times_bad_dates_exact_five_minutes_empty_option_and_dst() {
    // Equal timestamps preserve input order.
    let same_time = [
        msg("first", "maya", "10:00", "plain", json!({"text":"1"})),
        msg("second", "maya", "10:00", "plain", json!({"text":"2"})),
    ];
    assert_eq!(said(&timeline(&same_time, who)), ["maya: first,second"]);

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
        said(&timeline(&edge, who)),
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
    assert_eq!(said(&timeline(&empty_opt, who)), ["You went with "]);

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
