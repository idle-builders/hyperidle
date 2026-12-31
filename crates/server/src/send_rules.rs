use serde_json::{Map, Value, json};
use std::collections::HashSet;

const TEXT_MAX: usize = 16_384;
const BODY_FIELDS: [&str; 6] = [
    "text",
    "review",
    "questionnaire",
    "verdict",
    "huddle",
    "answer",
];

fn problem(code: &str, message: impl AsRef<str>, path: impl AsRef<str>) -> Value {
    json!({"code": code, "message": message.as_ref(), "path": path.as_ref()})
}

fn entries(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn length(value: &Value) -> usize {
    value.as_str().unwrap_or_default().encode_utf16().count()
}

fn blank(value: &Value) -> bool {
    // ECMAScript trim includes BOM and excludes the Unicode NEL character.
    value
        .as_str()
        .unwrap_or_default()
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{0085}'))
        .is_empty()
}

pub fn problems(input: &Value, has_calling_thread: bool) -> Vec<Value> {
    let mut result = Vec::new();
    let has = |key| input.get(key).is_some();
    let has_thread = has("threadId");
    let has_recipients = has("recipients");
    let has_text = has("text");
    if has_thread && has_recipients {
        result.push(problem(
            "two_targets",
            "Give either a thread or recipients, not both.",
            "threadId",
        ));
    } else if !(has_thread || has_recipients || has_calling_thread) {
        result.push(problem(
            "no_target",
            "Name a thread or recipients to send to.",
            "threadId",
        ));
    }
    let bodies = BODY_FIELDS.iter().filter(|&&key| has(key)).count();
    if bodies == 0 {
        result.push(problem(
            "no_body",
            "Send text, a review, a question, a verdict, an answer, or start a huddle.",
            "text",
        ));
    } else if bodies > 1 {
        result.push(problem(
            "two_bodies",
            "Send exactly one of text, a review, a question, a verdict, an answer, or a huddle.",
            "text",
        ));
    }
    if !has_text && ["refs", "anchor", "change", "format"].into_iter().any(has) {
        result.push(problem(
            "plain_fields_on_non_plain",
            "refs, anchor, change and format only apply to a text message.",
            "text",
        ));
    }
    if input["format"] == "html" && has_text {
        if has("anchor") || has("change") {
            result.push(problem(
                "app_with_anchor",
                "An app is a message of its own: it cannot comment on a spot or propose a change.",
                "format",
            ));
        }
    } else if has_text && length(&input["text"]) > TEXT_MAX {
        result.push(problem(
            "text_too_long",
            format!(
                "A text message is at most {TEXT_MAX} characters; send a longer page as an app."
            ),
            "text",
        ));
    }
    if has("change") {
        if !has("anchor") || input["anchor"].get("review").is_some() {
            result.push(problem(
                "change_needs_document_anchor",
                "A change is proposed on a stretch of a document's text: anchor it there.",
                "change",
            ));
        } else if input["change"]["from"] == input["change"]["to"] {
            result.push(problem(
                "change_same",
                "The proposed text is the same as the text it would replace.",
                "change.to",
            ));
        }
    }
    if let Some(review) = input.get("review") {
        review_problems(review, &mut result);
    }
    if has("messageId") && !has_thread {
        result.push(problem(
            "overwrite_needs_thread",
            "Overwriting a message requires its thread id.",
            "messageId",
        ));
    }
    if has("messageId") && has_recipients {
        result.push(problem(
            "overwrite_with_recipients",
            "An overwrite cannot also open a thread.",
            "messageId",
        ));
    }
    if has("verdict") && has_recipients {
        result.push(problem(
            "verdict_on_new_thread",
            "A verdict cannot open a new thread.",
            "verdict",
        ));
    }
    if input["verdict"]["decision"] == "reject" && blank(&input["verdict"]["note"]) {
        result.push(problem(
            "reject_needs_reason",
            "Say why you reject it — the agent needs the reason to try another way.",
            "verdict.note",
        ));
    }
    if let Some(answer) = input.get("answer") {
        if has_recipients {
            result.push(problem(
                "answer_on_new_thread",
                "An answer cannot open a new thread.",
                "answer",
            ));
        }
        if answer.get("option").is_some() == answer.get("text").is_some() {
            result.push(problem(
                "answer_needs_one",
                "Answer with one of the options or in your own words — exactly one of the two.",
                "answer",
            ));
        } else if answer.get("text").is_some_and(blank) {
            result.push(problem(
                "answer_empty",
                "Your answer is empty.",
                "answer.text",
            ));
        }
    }
    result
}

pub fn resolves(input: &Value, target_kind: &str, target_payload: &Value) -> Vec<Value> {
    if input.get("verdict").is_some() && target_kind != "review" {
        return vec![problem(
            "verdict_not_review",
            "A verdict resolves a review. Answer a question with one of its options.",
            "verdict.resolvesMessageId",
        )];
    }
    let Some(answer) = input.get("answer") else {
        return vec![];
    };
    if target_kind != "questionnaire" {
        return vec![problem(
            "answer_not_questionnaire",
            "An answer resolves a question. Give a review a verdict.",
            "answer.resolvesMessageId",
        )];
    }
    let Some(option) = answer["option"].as_str() else {
        return vec![];
    };
    // Match Zod 4 `questionnairePayloadSchema` string bounds (Unicode code points).
    let offers_option = target_payload["title"]
        .as_str()
        .is_some_and(|title| (1..=512).contains(&title.chars().count()))
        && target_payload["question"]
            .as_str()
            .is_some_and(|question| question.chars().count() <= 2048)
        && target_payload["options"].as_array().is_some_and(|options| {
            options.len() <= 16
                && options.iter().all(Value::is_string)
                && options.iter().any(|offered| offered == option)
        });
    if offers_option {
        return vec![];
    }
    vec![problem(
        "answer_unknown_option",
        format!(
            "\"{option}\" is not one of the options. Pick one of them, or answer in your own words."
        ),
        "answer.option",
    )]
}

pub fn body(input: &Value) -> (&'static str, Value) {
    if let Some(text) = input.get("text") {
        let mut payload = Map::new();
        payload.insert("text".into(), text.clone());
        if input["format"] == "html" {
            payload.insert("format".into(), input["format"].clone());
        }
        for key in ["refs", "anchor", "change"] {
            if let Some(value) = input.get(key) {
                payload.insert(key.into(), value.clone());
            }
        }
        return ("plain", Value::Object(payload));
    }
    for kind in ["review", "questionnaire"] {
        if let Some(payload) = input.get(kind) {
            return (kind, payload.clone());
        }
    }
    if let Some(verdict) = input.get("verdict") {
        let mut payload = Map::new();
        for key in ["decision", "resolvesMessageId", "note"] {
            if let Some(value) = verdict.get(key) {
                payload.insert(key.into(), value.clone());
            }
        }
        return ("verdict", Value::Object(payload));
    }
    if input.get("huddle").is_some() {
        return ("huddle", json!({}));
    }
    ("answer", input["answer"].clone())
}

fn duplicates<'a>(values: &'a [Value], key: &'static str) -> impl Iterator<Item = &'a str> {
    let mut seen = HashSet::new();
    values.iter().filter_map(move |value| {
        let name = value[key].as_str()?;
        (!seen.insert(name)).then_some(name)
    })
}

fn review_problems(review: &Value, result: &mut Vec<Value>) {
    let parts = entries(&review["parts"]);
    let flags = entries(&review["flags"]);
    for id in duplicates(parts, "id") {
        result.push(problem(
            "part_id_duplicate",
            format!("Two parts share the id \"{id}\"."),
            "review.parts",
        ));
    }
    for (i, part) in parts.iter().enumerate() {
        let path = format!("review.parts.{i}");
        match part["kind"].as_str().unwrap_or_default() {
            kind @ ("preview" | "image") => {
                let url = part["url"].as_str().unwrap_or_default().as_bytes();
                let (data_prefixes, message): (&[&str], _) = if kind == "preview" {
                    (
                        &["data:text/html;", "data:text/html,"],
                        "A preview is a web page: an http(s) address or a data:text/html one.",
                    )
                } else {
                    (
                        &["data:image/"],
                        "An image is an http(s) address or a data:image one.",
                    )
                };
                // Only the start is compared: a data address can be megabytes long.
                let starts = |prefix: &&str| {
                    url.get(..prefix.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
                };
                if !["http://", "https://"]
                    .iter()
                    .chain(data_prefixes)
                    .any(starts)
                {
                    result.push(problem(
                        "part_url_unsupported",
                        message,
                        format!("{path}.url"),
                    ));
                }
            }
            "numbers" => {
                for label in duplicates(entries(&part["figures"]), "label") {
                    result.push(problem(
                        "figure_label_duplicate",
                        format!("Two figures are called \"{label}\"."),
                        format!("{path}.figures"),
                    ));
                }
            }
            "items" => {
                for id in duplicates(entries(&part["items"]), "id") {
                    result.push(problem(
                        "item_id_duplicate",
                        format!("Two items share the id \"{id}\"."),
                        format!("{path}.items"),
                    ));
                }
            }
            "code" => {
                for file in duplicates(entries(&part["files"]), "path") {
                    result.push(problem(
                        "code_file_duplicate",
                        format!("\"{file}\" is shown twice."),
                        format!("{path}.files"),
                    ));
                }
            }
            _ => {}
        }
    }
    for id in duplicates(flags, "id") {
        result.push(problem(
            "flag_id_duplicate",
            format!("Two flags share the id \"{id}\"."),
            "review.flags",
        ));
    }
    for (i, flag) in flags.iter().enumerate() {
        if let Some(issue) = pin_problem(flag, parts, &format!("review.flags.{i}")) {
            result.push(issue);
        }
    }
    if !entries(&review["changed"]).is_empty() && review.get("previousReviewId").is_none() {
        result.push(problem(
            "changed_without_previous",
            "Say what changed only on a round that follows an earlier one.",
            "review.changed",
        ));
    }
}

pub(crate) fn pin_problem(pin: &Value, parts: &[Value], prefix: &str) -> Option<Value> {
    let Some(part) = parts.iter().find(|part| part["id"] == pin["part"]) else {
        let id = pin["part"].as_str().unwrap_or_default();
        return Some(problem(
            "pin_part_unknown",
            format!("The review has no part \"{id}\"."),
            format!("{prefix}.part"),
        ));
    };
    let spot = pin.get("spot")?;
    let path = format!("{prefix}.spot");
    let kind = part["kind"].as_str()?;
    let expected = match kind {
        "preview" => "element",
        "code" => "line",
        "image" => "region",
        "numbers" => "figure",
        "text" => "range",
        "items" => "item",
        _ => return None,
    };
    let actual = spot["kind"].as_str()?;
    if expected != actual {
        return Some(problem(
            "pin_wrong_kind",
            format!("Point at a {kind} part with a {expected}, not a {actual}."),
            path,
        ));
    }
    let number = |key| spot[key].as_f64().unwrap_or(f64::NAN);
    let (found, code, message) = match actual {
        "line" => (
            entries(&part["files"])
                .iter()
                .filter(|file| file["path"] == spot["file"])
                .any(|file| {
                    entries(&file["hunks"]).iter().any(|hunk| {
                        entries(&hunk["lines"]).iter().any(|line| {
                            line["n"].as_f64() == spot["line"].as_f64()
                                && (line["op"] == "del") == (spot["removed"] == true)
                        })
                    })
                }),
            "pin_line_missing",
            "That line is not in the code this part shows.",
        ),
        "region" => {
            let (x, y, w, h) = (number("x"), number("y"), number("w"), number("h"));
            (
                w > 0.0 && h > 0.0 && x + w <= 1.0 && y + h <= 1.0,
                "pin_region_outside",
                "The region must have a size and lie inside the image.",
            )
        }
        "figure" => (
            entries(&part["figures"])
                .iter()
                .any(|figure| figure["label"] == spot["label"]),
            "pin_figure_missing",
            "That figure is not in this part.",
        ),
        "range" => {
            let (start, end) = (number("start"), number("end"));
            (
                start < end && end <= length(&part["body"]) as f64,
                "pin_range_outside",
                "The range must start before it ends, inside the text.",
            )
        }
        "item" => (
            entries(&part["items"])
                .iter()
                .any(|item| item["id"] == spot["item"]),
            "pin_item_missing",
            "That item is not in this part.",
        ),
        _ => return None,
    };
    (!found).then(|| problem(code, message, path))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_matches_typescript() {
        let mut input = json!({"threadId":"t1","text":"x".repeat(16_385)});
        assert_eq!(problems(&input, false)[0]["code"], "text_too_long");
        input["format"] = json!("html");
        assert!(problems(&input, false).is_empty());
        assert_eq!(
            json!(problems(&json!({}), false)),
            json!([{"code": "no_target", "message": "Name a thread or recipients to send to.", "path": "threadId"}, {"code": "no_body", "message": "Send text, a review, a question, a verdict, an answer, or start a huddle.", "path": "text"}])
        );
        assert_eq!(json!(problems(&json!({"text": "hi"}), true)), json!([]));
        assert_eq!(
            json!(problems(
                &json!({"text": "hi", "threadId": "t", "recipients": []}),
                true
            )),
            json!([{"code": "two_targets", "message": "Give either a thread or recipients, not both.", "path": "threadId"}])
        );
        assert_eq!(
            json!(problems(&json!({"text": "😀".repeat(8193)}), true)),
            json!([{"code": "text_too_long", "message": "A text message is at most 16384 characters; send a longer page as an app.", "path": "text"}])
        );
        assert_eq!(
            json!(problems(
                &json!({"text": "hi", "format": "html", "anchor": {}, "change": {"from": "a", "to": "a"}}),
                true
            )),
            json!([{"code": "app_with_anchor", "message": "An app is a message of its own: it cannot comment on a spot or propose a change.", "path": "format"}, {"code": "change_same", "message": "The proposed text is the same as the text it would replace.", "path": "change.to"}])
        );
        assert_eq!(
            json!(problems(
                &json!({"recipients": [], "messageId": "m", "verdict": {"decision": "reject", "note": "﻿"}, "answer": {"text": " "}, "refs": []}),
                true
            )),
            json!([{"code": "two_bodies", "message": "Send exactly one of text, a review, a question, a verdict, an answer, or a huddle.", "path": "text"}, {"code": "plain_fields_on_non_plain", "message": "refs, anchor, change and format only apply to a text message.", "path": "text"}, {"code": "overwrite_needs_thread", "message": "Overwriting a message requires its thread id.", "path": "messageId"}, {"code": "overwrite_with_recipients", "message": "An overwrite cannot also open a thread.", "path": "messageId"}, {"code": "verdict_on_new_thread", "message": "A verdict cannot open a new thread.", "path": "verdict"}, {"code": "reject_needs_reason", "message": "Say why you reject it — the agent needs the reason to try another way.", "path": "verdict.note"}, {"code": "answer_on_new_thread", "message": "An answer cannot open a new thread.", "path": "answer"}, {"code": "answer_empty", "message": "Your answer is empty.", "path": "answer.text"}])
        );
        assert_eq!(
            json!(problems(
                &json!({"answer": {"option": "a", "text": "a"}}),
                true
            )),
            json!([{"code": "answer_needs_one", "message": "Answer with one of the options or in your own words — exactly one of the two.", "path": "answer"}])
        );
        assert_eq!(
            json!(problems(
                &json!({"review": {"parts": [{"id": "p", "kind": "preview", "url": "file:x"}, {"id": "p", "kind": "text", "body": "😀"}], "flags": [{"id": "f", "part": "missing"}, {"id": "f", "part": "p", "spot": {"kind": "range"}}], "changed": ["p"]}}),
                true
            )),
            json!([{"code": "part_id_duplicate", "message": "Two parts share the id \"p\".", "path": "review.parts"}, {"code": "part_url_unsupported", "message": "A preview is a web page: an http(s) address or a data:text/html one.", "path": "review.parts.0.url"}, {"code": "flag_id_duplicate", "message": "Two flags share the id \"f\".", "path": "review.flags"}, {"code": "pin_part_unknown", "message": "The review has no part \"missing\".", "path": "review.flags.0.part"}, {"code": "pin_wrong_kind", "message": "Point at a preview part with a element, not a range.", "path": "review.flags.1.spot"}, {"code": "changed_without_previous", "message": "Say what changed only on a round that follows an earlier one.", "path": "review.changed"}])
        );
        assert_eq!(
            json!(problems(
                &json!({"review": {"parts": [{"id": "c", "kind": "code", "files": [{"path": "p", "hunks": [{"lines": [{"n": 1, "op": "del"}]}]}, {"path": "p", "hunks": []}]}, {"id": "i", "kind": "items", "items": [{"id": "a"}, {"id": "a"}]}, {"id": "n", "kind": "numbers", "figures": [{"label": "a"}, {"label": "a"}]}, {"id": "t", "kind": "text", "body": "😀"}, {"id": "r", "kind": "image", "url": "DATA:IMAGE/png"}], "flags": [{"id": "1", "part": "c", "spot": {"kind": "line", "file": "p", "line": 1, "removed": true}}, {"id": "2", "part": "c", "spot": {"kind": "line", "file": "p", "line": 1}}, {"id": "3", "part": "t", "spot": {"kind": "range", "start": 0, "end": 2}}, {"id": "4", "part": "r", "spot": {"kind": "region", "x": 0.5, "y": 0, "w": 0.6, "h": 1}}]}}),
                true
            )),
            json!([{"code": "code_file_duplicate", "message": "\"p\" is shown twice.", "path": "review.parts.0.files"}, {"code": "item_id_duplicate", "message": "Two items share the id \"a\".", "path": "review.parts.1.items"}, {"code": "figure_label_duplicate", "message": "Two figures are called \"a\".", "path": "review.parts.2.figures"}, {"code": "pin_line_missing", "message": "That line is not in the code this part shows.", "path": "review.flags.1.spot"}, {"code": "pin_region_outside", "message": "The region must have a size and lie inside the image.", "path": "review.flags.3.spot"}])
        );
    }

    #[test]
    fn resolves_matches_typescript() {
        assert_eq!(
            json!(resolves(
                &json!({"answer": {"option": "yes"}}),
                "questionnaire",
                &json!({"title": "t", "question": "", "options": ["yes"]})
            )),
            json!([])
        );
        assert_eq!(
            json!(resolves(
                &json!({"answer": {"option": "yes"}}),
                "questionnaire",
                &json!({"title": "", "question": "", "options": ["yes"]})
            )),
            json!([{"code": "answer_unknown_option", "message": "\"yes\" is not one of the options. Pick one of them, or answer in your own words.", "path": "answer.option"}])
        );
        assert_eq!(
            json!(resolves(
                &json!({"answer": {"option": "yes"}}),
                "review",
                &json!({})
            )),
            json!([{"code": "answer_not_questionnaire", "message": "An answer resolves a question. Give a review a verdict.", "path": "answer.resolvesMessageId"}])
        );
        assert_eq!(
            json!(resolves(
                &json!({"verdict": {}, "answer": {"option": "yes"}}),
                "plain",
                &json!({})
            )),
            json!([{"code": "verdict_not_review", "message": "A verdict resolves a review. Answer a question with one of its options.", "path": "verdict.resolvesMessageId"}])
        );
        assert_eq!(
            json!(resolves(
                &json!({"answer": {"text": "free"}}),
                "questionnaire",
                &json!(null)
            )),
            json!([])
        );
        // Zod 4 counts Unicode code points (chars), not UTF-16 code units.
        assert_eq!(
            json!(resolves(
                &json!({"answer": {"option": "yes"}}),
                "questionnaire",
                &json!({"title": "😀".repeat(512), "question": "😀".repeat(2048), "options": vec!["yes"; 16]})
            )),
            json!([])
        );
        for bad_payload in [
            json!({"title": "😀".repeat(513), "question": "", "options": ["yes"]}),
            json!({"title": "t", "question": "😀".repeat(2049), "options": ["yes"]}),
            json!({"title": "t", "question": "", "options": vec!["yes"; 17]}),
            json!({"title": "t", "question": "", "options": ["yes", 1]}),
            json!({"redacted": true, "redactedBy": "u1", "redactedAt": "2026-01-01", "reason": "x"}),
        ] {
            assert_eq!(
                json!(resolves(
                    &json!({"answer": {"option": "yes"}}),
                    "questionnaire",
                    &bad_payload
                )),
                json!([{"code": "answer_unknown_option", "message": "\"yes\" is not one of the options. Pick one of them, or answer in your own words.", "path": "answer.option"}])
            );
        }
    }

    #[test]
    fn send_edge_cases_match_typescript() {
        for (kind, url) in [
            ("preview", "javascript:alert(1)"),
            ("image", "ftp://example.test/a.png"),
        ] {
            let input =
                json!({"threadId":"t1","review":{"parts":[{"id":"p","kind":kind,"url":url}]}});
            assert_eq!(problems(&input, false)[0]["code"], "part_url_unsupported");
        }
        // NEL (U+0085) is NOT ECMAScript trim whitespace.
        assert_eq!(
            json!(problems(
                &json!({"threadId": "t1", "verdict": {"decision": "reject", "resolvesMessageId": "r1", "note": "\u{0085}"}}),
                false
            )),
            json!([])
        );
        // Valid review pins across all six part kinds, plus changed with previousReviewId.
        let parts = json!([
            {"id": "page", "kind": "preview", "url": "DATA:TEXT/HTML,<b>hi</b>"},
            {"id": "fix", "kind": "code", "files": [{"path": "a.ts", "hunks": [{"lines": [{"op": "same", "n": 1}, {"op": "del", "n": 2}, {"op": "add", "n": 2}]}]}]},
            {"id": "shot", "kind": "image", "url": "https://example.test/a.png"},
            {"id": "nums", "kind": "numbers", "figures": [{"label": "Refunds"}]},
            {"id": "mail", "kind": "text", "body": "Hi 😀"},
            {"id": "list", "kind": "items", "items": [{"id": "zd-1"}]}
        ]);
        assert_eq!(
            json!(problems(
                &json!({
                    "threadId": "t1",
                    "review": {
                        "parts": parts,
                        "previousReviewId": "r1",
                        "changed": ["Updated copy"],
                        "flags": [
                            {"id": "f1", "part": "page", "spot": {"kind": "element", "selector": "h1"}},
                            {"id":"whole","part":"page"},
                            {"id":"added","part":"fix","spot":{"kind":"line","file":"a.ts","line":2}},
                            {"id": "f2", "part": "fix", "spot": {"kind": "line", "file": "a.ts", "line": 1}},
                            {"id": "f3", "part": "fix", "spot": {"kind": "line", "file": "a.ts", "line": 2, "removed": true}},
                            {"id": "f4", "part": "shot", "spot": {"kind": "region", "x": 0.1, "y": 0.2, "w": 0.5, "h": 0.5}},
                            {"id": "f5", "part": "nums", "spot": {"kind": "figure", "label": "Refunds"}},
                            {"id": "f6", "part": "mail", "spot": {"kind": "range", "start": 0, "end": 5}},
                            {"id": "f7", "part": "list", "spot": {"kind": "item", "item": "zd-1"}}
                        ]
                    }
                }),
                false
            )),
            json!([])
        );
        // Invalid pins: figure missing, item missing, empty range, empty region, context line as removed.
        for (pin, code) in [
            (
                json!({"part":"fix","spot":{"kind":"line","file":"other.ts","line":1}}),
                "pin_line_missing",
            ),
            (
                json!({"part":"fix","spot":{"kind":"line","file":"a.ts","line":999}}),
                "pin_line_missing",
            ),
            (
                json!({"part":"page","spot":{"kind":"line","file":"a.ts","line":1}}),
                "pin_wrong_kind",
            ),
            (
                json!({"part":"mail","spot":{"kind":"range","start":5,"end":500}}),
                "pin_range_outside",
            ),
        ] {
            assert_eq!(
                pin_problem(&pin, parts.as_array().unwrap(), "flag").unwrap()["code"],
                code
            );
        }
        assert_eq!(
            json!(problems(
                &json!({
                    "threadId": "t1",
                    "review": {
                        "parts": parts,
                        "flags": [
                            {"id": "f1", "part": "nums", "spot": {"kind": "figure", "label": "Churn"}},
                            {"id": "f2", "part": "list", "spot": {"kind": "item", "item": "zd-9"}},
                            {"id": "f3", "part": "mail", "spot": {"kind": "range", "start": 3, "end": 3}},
                            {"id": "f4", "part": "shot", "spot": {"kind": "region", "x": 0.1, "y": 0.1, "w": 0.0, "h": 0.1}},
                            {"id": "f5", "part": "fix", "spot": {"kind": "line", "file": "a.ts", "line": 1, "removed": true}}
                        ]
                    }
                }),
                false
            )),
            json!([
                {"code": "pin_figure_missing", "message": "That figure is not in this part.", "path": "review.flags.0.spot"},
                {"code": "pin_item_missing", "message": "That item is not in this part.", "path": "review.flags.1.spot"},
                {"code": "pin_range_outside", "message": "The range must start before it ends, inside the text.", "path": "review.flags.2.spot"},
                {"code": "pin_region_outside", "message": "The region must have a size and lie inside the image.", "path": "review.flags.3.spot"},
                {"code": "pin_line_missing", "message": "That line is not in the code this part shows.", "path": "review.flags.4.spot"}
            ])
        );
    }

    #[test]
    fn selects_and_projects_the_message_body() {
        let input = json!({"threadId":"t","text":"hi","format":"html","refs":[],"anchor":{},"change":{},"review":{}});
        assert_eq!(
            body(&input),
            (
                "plain",
                json!({"text":"hi","format":"html","refs":[],"anchor":{},"change":{}})
            )
        );
        assert_eq!(
            body(&json!({"text":"hi","format":"markdown"})),
            ("plain", json!({"text":"hi"}))
        );
        for kind in ["review", "questionnaire", "verdict", "answer"] {
            assert_eq!(
                body(&json!({(kind): {"note":"hi"}})),
                (kind, json!({"note":"hi"}))
            );
        }
        // messageBodyOf projects verdict to {decision, resolvesMessageId, note?}, stripping extras.
        assert_eq!(
            body(
                &json!({"verdict": {"decision": "approve", "resolvesMessageId": "r1", "extra": "x"}})
            ),
            (
                "verdict",
                json!({"decision": "approve", "resolvesMessageId": "r1"})
            )
        );
        assert_eq!(
            body(
                &json!({"verdict": {"decision": "reject", "resolvesMessageId": "r1", "note": "fix", "extra": 1}})
            ),
            (
                "verdict",
                json!({"decision": "reject", "resolvesMessageId": "r1", "note": "fix"})
            )
        );
        assert_eq!(
            body(&json!({"huddle":true,"answer":{}})),
            ("huddle", json!({}))
        );
    }
}
