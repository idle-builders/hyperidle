use super::reader::{Cursor, Page, display};
use crate::local::json;

#[test]
fn previews_are_bounded_and_detail_is_plain_only() {
    let row = |source| json(source).unwrap();
    let plain = row(r#"{"type":"plain","payload":{"text":"exact <text>"}}"#);
    assert_eq!(display(&plain), "exact <text>");
    let html = row(r#"{"type":"plain","payload":{"format":"html","text":"hidden source"}}"#);
    assert_eq!(display(&html), "HTML message");
    let removed = row(r#"{"type":"plain","redactedAt":"now","payload":{"text":"hidden source"}}"#);
    assert_eq!(display(&removed), "Message removed");
    let rows = (0..41)
        .map(|id| format!(r#"{{"id":"m{id}","threadId":"t","createdAt":"now"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let oversized =
        format!(r#"{{"thread":{{"id":"t","computedTitle":"Thread"}},"rows":[{rows}]}}"#);
    assert!(Page::parse(row(&oversized), "t").is_none());
}

#[test]
fn burst_keeps_existing_rows_at_equal_timestamps_and_announces_newer() {
    let record = |id| {
        format!(r#"{{"id":"m{id:04}","threadId":"t","createdAt":"2026-01-01T00:00:00.000Z"}}"#)
    };
    let page = |range: std::ops::RangeInclusive<usize>, head| {
        let rows = range.rev().map(record).collect::<Vec<_>>().join(",");
        let body = format!(
            r#"{{"thread":{{"id":"t","computedTitle":"Title"}},"rows":[{rows}],"headMessageId":"m{head:04}"}}"#
        );
        Page::parse(json(&body).unwrap(), "t").unwrap()
    };
    let original = page(1..=20, 20);
    let mut refreshed = page(1..=40, 60);
    refreshed.retain_through(&Cursor::parse(&original.rows[0]).unwrap());
    assert_eq!(refreshed.rows, original.rows);
    assert_eq!(refreshed.newer, Cursor::parse(&original.rows[0]));
}

#[test]
fn search_answer_renders_visible_preview_and_full_option() {
    for payload in [
        r#"{"text":"Day 7"}"#,
        r#"{"option":"","text":"Day 7"}"#,
        r#"{"option":"Day 7","resolvesMessageId":"hidden"}"#,
    ] {
        let row =
            crate::local::json(&format!(r#"{{"type":"answer","payload":{payload}}}"#)).unwrap();
        assert_eq!(crate::reader::display(&row), "Day 7");
    }
    let question = crate::local::json(
        r#"{"type":"questionnaire","payload":{"title":"Rollout","question":""}}"#,
    )
    .unwrap();
    assert_eq!(crate::reader::display(&question), "Rollout");
}

#[test]
fn timeline_details_follow_real_window_and_detail_contracts_without_inventing_or_leaking() {
    let preview_huddle =
        json(r#"{"type":"huddle","payload":{"text":"Structured message"}}"#).unwrap();
    assert_eq!(super::reader::details(&preview_huddle), "Huddle");
    assert_eq!(display(&preview_huddle), "Huddle");

    let missing_end_huddle =
        json(r#"{"type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","people":[]}}"#)
            .unwrap();
    assert_eq!(super::reader::details(&missing_end_huddle), "Huddle");

    let live_huddle = json(
        r#"{"type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[]}}"#,
    )
    .unwrap();
    assert_eq!(super::reader::details(&live_huddle), "Huddle · live");

    for (ended, expected) in [
        ("2026-10-20T10:00:10.000Z", "Huddle · 1m"),
        ("2026-10-20T10:12:00.000Z", "Huddle · 12m"),
        ("2026-10-20T11:00:00.000Z", "Huddle · 1h"),
        ("2026-10-20T14:20:00.000Z", "Huddle · 4h 20m"),
        ("2026-10-20T12:12:00+02:00", "Huddle · 12m"),
        ("2026-10-20T09:59:00.000Z", "Huddle · ended"),
        ("not-a-timestamp", "Huddle · ended"),
    ] {
        let ended_huddle = json(&format!(
            r#"{{"type":"huddle","payload":{{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"{ended}","people":[]}}}}"#
        ))
        .unwrap();
        assert_eq!(super::reader::details(&ended_huddle), expected);
    }

    let review_preview = json(r#"{"type":"review","payload":{"text":"Trial email"}}"#).unwrap();
    assert_eq!(super::reader::details(&review_preview), "Trial email");

    let review_detail = json(
        r#"{"type":"review","payload":{"title":"Ship","reasoning":["Check rollout","Verify metrics"],"description":"Do not read invented field"}}"#,
    )
    .unwrap();
    assert_eq!(
        super::reader::details(&review_detail),
        "Ship\nCheck rollout\nVerify metrics"
    );

    let question_detail = json(
        r#"{"type":"questionnaire","payload":{"title":"Name?","question":"Which?","options":["A","B"]}}"#,
    )
    .unwrap();
    assert_eq!(
        super::reader::details(&question_detail),
        "Name? — Which?\nOptions: A, B"
    );

    let verdict_detail = json(
        r#"{"type":"verdict","payload":{"decision":"reject","resolvesMessageId":"r1","note":"Name day 10"}}"#,
    )
    .unwrap();
    assert_eq!(
        super::reader::details(&verdict_detail),
        "Rejected: Name day 10"
    );

    let html_with_extra = json(
        r#"{"type":"plain","payload":{"format":"html","text":"<b>hidden</b>","note":"leak","question":"leak"}}"#,
    )
    .unwrap();
    assert_eq!(super::reader::details(&html_with_extra), "HTML message");

    let unknown = json(r#"{"type":"custom","payload":{"note":"leak"}}"#).unwrap();
    assert_eq!(super::reader::details(&unknown), "Unsupported message");

    let removed_payload = json(
        r#"{"type":"review","payload":{"redacted":true,"title":"Secret","reasoning":["Hidden"]}}"#,
    )
    .unwrap();
    assert_eq!(super::reader::details(&removed_payload), "Message removed");

    let removed_at = json(
        r#"{"type":"huddle","redactedAt":"2026-10-20T10:05:00.000Z","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":null,"people":[]}}"#,
    )
    .unwrap();
    assert_eq!(super::reader::details(&removed_at), "Message removed");
}

#[test]
fn event_wording_matches_timeline_and_never_invents_missing_window_fields() {
    use std::collections::HashMap;

    let titles = HashMap::from([("r1", "Trial-end explainer")]);

    for (input, expected) in [
        (
            r#"{"id":"a1","senderId":"me","authorName":"Ada","type":"answer","payload":{"resolvesMessageId":"q1","option":"Your first bill"}}"#,
            "You went with Your first bill",
        ),
        (
            r#"{"id":"a2","senderId":"maya","authorName":"Maya","type":"answer","payload":{"resolvesMessageId":"q1","text":"Day 7"}}"#,
            "Maya answered: Day 7",
        ),
        (
            r#"{"id":"a3","senderId":"maya","authorName":"Maya","type":"answer","payload":{"text":"Day 7"}}"#,
            "Maya answered: Day 7",
        ),
        (
            r#"{"id":"a4","senderId":"maya","authorName":"Maya","type":"answer","payload":{"text":"Structured message"}}"#,
            "Maya answered",
        ),
        (
            r#"{"id":"v1","senderId":"maya","authorName":"Maya","type":"verdict","payload":{"decision":"approve","resolvesMessageId":"r1"}}"#,
            "Maya approved Trial-end explainer",
        ),
        (
            r#"{"id":"v2","senderId":"me","authorName":"Ada","type":"verdict","payload":{"decision":"reject","resolvesMessageId":"r1","note":"Wrong"}}"#,
            "You rejected Trial-end explainer — Wrong",
        ),
        (
            r#"{"id":"v2b","senderId":"maya","authorName":"Maya","type":"verdict","payload":{"decision":"approve","resolvesMessageId":"r1","text":"  "}}"#,
            "Maya approved Trial-end explainer",
        ),
        (
            r#"{"id":"v3","senderId":"maya","authorName":"Maya","type":"verdict","payload":{"decision":"approve","resolvesMessageId":"missing"}}"#,
            "Maya approved the review",
        ),
        (
            r#"{"id":"v4","senderId":"maya","authorName":"Maya","type":"verdict","payload":{"text":"Wrong"}}"#,
            "Maya left a verdict: Wrong",
        ),
        (
            r#"{"id":"v5","senderId":"maya","authorName":"Maya","type":"verdict","payload":{"text":"Structured message"}}"#,
            "Maya left a verdict",
        ),
    ] {
        let row = json(input).unwrap();
        assert_eq!(
            super::reader::event_text(&row, Some("me"), &titles).as_deref(),
            Some(expected),
            "{input}"
        );
    }
    let redacted_verdict = json(
        r#"{"id":"v6","senderId":"maya","authorName":"Maya","type":"verdict","redactedAt":"2026-10-20T10:00:00.000Z","payload":{"decision":"approve","resolvesMessageId":"r1"}}"#,
    )
    .unwrap();
    assert_eq!(
        super::reader::event_text(&redacted_verdict, Some("me"), &titles),
        None
    );
}

#[test]
fn timeline_groups_same_sender_runs_within_five_minutes_and_breaks_across_boundaries() {
    use super::reader::{TimelineEntry, build_timeline};

    // Newest-first, matching read_thread_window.
    let rows = vec![
        json(r#"{"id":"m5","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:08:00.000Z","type":"plain","payload":{"text":"After event"}}"#).unwrap(),
        json(r#"{"id":"a1","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:07:00.000Z","type":"answer","payload":{"option":"Day 7"}}"#).unwrap(),
        json(r#"{"id":"m4","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:06:01.000Z","type":"plain","payload":{"text":"Too late for run"}}"#).unwrap(),
        json(r#"{"id":"m3","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:01:00.000Z","type":"plain","payload":{"text":"Exact 5m boundary"}}"#).unwrap(),
        json(r#"{"id":"m2","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T10:01:00.000Z","type":"plain","payload":{"text":"Same minute"}}"#).unwrap(),
        json(r#"{"id":"m1","senderId":"maya","authorName":"Maya","createdAt":"2026-10-20T09:56:00.000Z","type":"plain","payload":{"text":"First"}}"#).unwrap(),
    ];
    let entries = build_timeline(&rows, None);
    let summary: Vec<(&str, bool)> = entries
        .iter()
        .map(|entry| match entry {
            TimelineEntry::Message { row, grouped } => {
                (row.get("id").unwrap().as_str().unwrap(), *grouped)
            }
            TimelineEntry::Event { row, .. } => (row.get("id").unwrap().as_str().unwrap(), false),
            TimelineEntry::Huddle { row, .. } => (row.get("id").unwrap().as_str().unwrap(), false),
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("m1", false),
            ("m2", true),
            ("m3", true),
            ("m4", false),
            ("a1", false),
            ("m5", false),
        ]
    );
}
