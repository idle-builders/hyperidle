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
