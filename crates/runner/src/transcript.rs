use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

const MAX_LINE: usize = 1200;

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn clip_text(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if units(text) <= max {
        return text.to_owned();
    }
    let limit = max - 1;
    let mut used = 0;
    let mut end = 0;
    for (idx, ch) in text.char_indices() {
        let width = ch.len_utf16();
        if used + width > limit {
            break;
        }
        used += width;
        end = idx + ch.len_utf8();
    }
    format!("{}…", &text[..end])
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c != '\u{85}' && c.is_whitespace()) || c == '\u{feff}')
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn clear(value: &Value, key: &str) -> bool {
    value.get(key) == Some(&Value::Null)
}

pub fn visible_payload(message: &Value) -> Option<&Value> {
    let payload = message.get("payload")?;
    (clear(message, "deletedAt")
        && clear(message, "redactedAt")
        && payload.is_object()
        && payload["redacted"].as_bool() != Some(true))
    .then_some(payload)
}

fn member<'a>(thread: &'a Value, id: &str) -> Option<&'a Value> {
    list(&thread["members"])
        .iter()
        .find(|m| m["id"].as_str() == Some(id))
}

pub fn speaker_label(thread: &Value, id: &str) -> String {
    match member(thread, id) {
        Some(m) => {
            let role = if m["isAgent"].as_bool() == Some(true) {
                "agent"
            } else {
                "person"
            };
            format!("{} (@{id}, {role})", field(m, "name"))
        }
        None => format!("@{id}"),
    }
}

fn string(value: &Value, min: usize, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| (min..=max).contains(&units(s)))
}

fn optional(value: &Value, key: &str, valid: impl FnOnce(&Value) -> bool) -> bool {
    value.get(key).is_none_or(valid)
}

fn array(value: &Value, min: usize, max: usize, valid: impl Fn(&Value) -> bool) -> bool {
    value
        .as_array()
        .is_some_and(|items| (min..=max).contains(&items.len()) && items.iter().all(valid))
}

fn strings(value: &Value, fields: &[(&str, usize, usize)]) -> bool {
    value.is_object()
        && fields
            .iter()
            .all(|&(key, min, max)| string(&value[key], min, max))
}

fn question(value: &Value) -> bool {
    strings(value, &[("title", 1, 512), ("question", 0, 2048)])
        && array(&value["options"], 0, 16, |s| string(s, 0, usize::MAX))
}

fn integer(value: &Value, min: f64) -> bool {
    value
        .as_f64()
        .is_some_and(|n| n >= min && n <= 9_007_199_254_740_991.0 && n.fract() == 0.0)
}

fn spot(value: &Value) -> bool {
    match field(value, "kind") {
        "element" => string(&value["selector"], 1, 512),
        "line" => {
            string(&value["file"], 1, 512)
                && integer(&value["line"], 1.0)
                && optional(value, "removed", Value::is_boolean)
        }
        "region" => ["x", "y", "w", "h"].into_iter().all(|key| {
            value[key]
                .as_f64()
                .is_some_and(|n| (0.0..=1.0).contains(&n))
        }),
        "figure" => string(&value["label"], 1, 128),
        "range" => integer(&value["start"], 0.0) && integer(&value["end"], 1.0),
        "item" => string(&value["item"], 1, 64),
        _ => false,
    }
}

fn part(value: &Value) -> bool {
    if !strings(value, &[("id", 1, 64), ("label", 1, 64), ("title", 1, 256)]) {
        return false;
    }
    match field(value, "kind") {
        "preview" => string(&value["url"], 1, 200_000),
        "code" => array(&value["files"], 1, 50, |file| {
            string(&file["path"], 1, 512)
                && array(&file["hunks"], 1, 50, |hunk| {
                    array(&hunk["lines"], 1, 400, |line| {
                        matches!(field(line, "op"), "add" | "del" | "same")
                            && integer(&line["n"], 1.0)
                            && string(&line["text"], 0, 2000)
                    })
                })
        }),
        "image" => {
            string(&value["url"], 1, 2_000_000) && optional(value, "alt", |s| string(s, 0, 512))
        }
        "numbers" => array(&value["figures"], 1, 24, |figure| {
            strings(figure, &[("label", 1, 128), ("value", 1, 64)])
                && optional(figure, "change", |s| string(s, 0, 64))
                && optional(figure, "good", Value::is_boolean)
        }),
        "text" => {
            string(&value["body"], 1, 20_000)
                && ["subject", "to"]
                    .into_iter()
                    .all(|key| optional(value, key, |s| string(s, 0, 512)))
        }
        "items" => array(&value["items"], 1, 50, |item| {
            strings(item, &[("id", 1, 64), ("title", 1, 128), ("body", 0, 4000)])
        }),
        _ => false,
    }
}

fn review(value: &Value) -> bool {
    string(&value["title"], 1, 512)
        && array(&value["reasoning"], 0, 16, |s| string(s, 0, 1024))
        && optional(value, "stage", |s| string(s, 1, 64))
        && optional(value, "parts", |parts| array(parts, 0, 12, part))
        && optional(value, "flags", |flags| {
            array(flags, 0, 26, |flag| {
                strings(
                    flag,
                    &[
                        ("id", 1, 64),
                        ("part", 1, 64),
                        ("label", 1, 128),
                        ("says", 1, 2048),
                    ],
                ) && optional(flag, "spot", spot)
            })
        })
        && optional(value, "changed", |lines| {
            array(lines, 0, 16, |s| string(s, 1, 512))
        })
        && ["previousReviewId", "reviewer"]
            .into_iter()
            .all(|key| optional(value, key, |s| string(s, 1, usize::MAX)))
        && ["producedItemId", "taskId"]
            .into_iter()
            .all(|key| optional(value, key, Value::is_string))
}

fn refs(refs: Vec<String>) -> String {
    if refs.is_empty() {
        String::new()
    } else {
        format!(" [refs: {}]", refs.join(", "))
    }
}

fn plain_refs(payload: &Value) -> String {
    let mut notes = refs(
        list(&payload["refs"])
            .iter()
            .filter_map(|reference| {
                let kind = field(reference, "kind");
                let id = reference["id"].as_str()?;
                matches!(kind, "document" | "task" | "message").then(|| format!("{kind}:{id}"))
            })
            .take(10)
            .collect(),
    );

    let anchor = &payload["anchor"];
    let part = trim(field(anchor, "part"));
    let label = trim(field(anchor, "label"));
    if !part.is_empty() && !label.is_empty() {
        let review = trim(field(anchor, "review"));
        let target = if review.is_empty() {
            format!("part:{part}")
        } else {
            format!("review:{review} part:{part}")
        };
        notes.push_str(&format!(" [anchor: {target} ({})]", clip_text(label, 80)));
    }

    let change = &payload["change"];
    if strings(change, &[("from", 0, 16_384), ("to", 0, 16_384)])
        && optional(change, "settled", |settled| {
            matches!(field(settled, "state"), "applied" | "dismissed")
                && strings(settled, &[("by", 1, usize::MAX), ("at", 1, usize::MAX)])
        })
    {
        let state = field(&change["settled"], "state");
        let status = if state.is_empty() {
            String::new()
        } else {
            format!(" ({state})")
        };
        notes.push_str(&format!(
            " [proposed change{status}: \"{}\" → \"{}\"]",
            clip_text(field(change, "from"), 140),
            clip_text(field(change, "to"), 140),
        ));
    }
    notes
}

fn review_refs(payload: &Value) -> String {
    refs(
        [("taskId", "task"), ("producedItemId", "document")]
            .into_iter()
            .filter_map(|(key, kind)| {
                let id = field(payload, key);
                (!id.is_empty()).then(|| format!("{kind}:{id}"))
            })
            .collect(),
    )
}

fn reviewer(thread: &Value, payload: &Value) -> String {
    payload["reviewer"].as_str().map_or_else(String::new, |id| {
        format!(", addressed to {}", speaker_label(thread, id))
    })
}

fn append_lines(output: &mut String, payload: &Value, key: &str, count: usize) {
    let lines = list(&payload[key]);
    if !lines.is_empty() {
        let clipped: Vec<_> = lines
            .iter()
            .take(count)
            .map(|line| clip_text(line.as_str().unwrap_or_default(), 120))
            .collect();
        output.push_str(&format!("; {key}: {}", clipped.join("; ")));
    }
}

fn sender(thread: &Value, message: &Value) -> String {
    speaker_label(thread, field(message, "senderId"))
}

fn format_visible(
    thread: &Value,
    by_id: &HashMap<&str, &Value>,
    resolved: &HashSet<&str>,
    message: &Value,
) -> Option<String> {
    let payload = visible_payload(message)?;
    let id = field(message, "id");
    let title = || clip_text(field(payload, "title"), 160);
    match field(message, "type") {
        "plain" if field(payload, "format") != "html" && payload.get("notice").is_none() => {
            let text = field(payload, "text");
            if trim(text).is_empty() {
                return None;
            }
            let notes = plain_refs(payload);
            Some(clip_text(text, MAX_LINE.saturating_sub(units(&notes)).max(200)) + &notes)
        }
        "answer" => {
            let target_id = payload["resolvesMessageId"]
                .as_str()
                .filter(|id| !id.is_empty())?;
            let answer = ["option", "text"]
                .into_iter()
                .map(|key| field(payload, key))
                .find(|s| !trim(s).is_empty())?;
            let target = by_id.get(target_id)?;
            let original = visible_payload(target)?;
            if field(target, "type") != "questionnaire" || !question(original) {
                return None;
            }
            Some(format!(
                "{} → {} answered questionnaire {target_id} ({}): {}\nAnswer: {}",
                sender(thread, message),
                sender(thread, target),
                clip_text(field(original, "title"), 160),
                clip_text(field(original, "question"), 300),
                clip_text(answer, 500)
            ))
        }
        "verdict" => {
            let decision = field(payload, "decision");
            if !matches!(decision, "approve" | "reject")
                || !optional(payload, "note", |s| string(s, 0, 2048))
            {
                return None;
            }
            let target_id = payload["resolvesMessageId"].as_str()?;
            let target = by_id.get(target_id)?;
            let original = visible_payload(target)?;
            if field(target, "type") != "review" || !review(original) {
                return None;
            }
            let revises = original["previousReviewId"]
                .as_str()
                .map_or_else(String::new, |id| format!(" (revising review {id})"));
            let note = trim(field(payload, "note"));
            let note = if note.is_empty() {
                String::new()
            } else {
                format!(" — {}", clip_text(note, 500))
            };
            Some(format!(
                "{} → {} gave a verdict on review {target_id} ({}){}{revises}: {decision}{note}{}",
                sender(thread, message),
                sender(thread, target),
                clip_text(field(original, "title"), 160),
                reviewer(thread, original),
                review_refs(original)
            ))
        }
        "review" if review(payload) => {
            let previous = payload["previousReviewId"].as_str();
            if previous.is_none()
                && list(&payload["changed"]).is_empty()
                && list(&payload["reasoning"]).is_empty()
                && field(payload, "producedItemId").is_empty()
                && resolved.contains(id)
            {
                return None;
            }
            let mut line = format!(
                "{} submitted review {id} ({}){}",
                sender(thread, message),
                title(),
                reviewer(thread, payload)
            );
            if let Some(previous) = previous {
                line.push_str(&format!(", revising review {previous}"));
            }
            append_lines(&mut line, payload, "changed", 6);
            append_lines(&mut line, payload, "reasoning", 4);
            line.push_str(&review_refs(payload));
            Some(line)
        }
        "questionnaire" if !resolved.contains(id) && question(payload) => Some(format!(
            "{} asked questionnaire {id} ({}): {}",
            sender(thread, message),
            title(),
            clip_text(field(payload, "question"), 300)
        )),
        _ => None,
    }
}

fn decision(message: &Value) -> bool {
    matches!(field(message, "type"), "answer" | "verdict")
}

fn revision(message: &Value) -> bool {
    field(message, "type") == "review"
        && visible_payload(message).is_some_and(|payload| {
            payload["previousReviewId"].is_string() || !list(&payload["changed"]).is_empty()
        })
}

pub fn format_decision_line(thread: &Value, reply_id: &str) -> Option<String> {
    if !clear(&thread["thread"], "deletedAt") {
        return None;
    }
    let by_id: HashMap<_, _> = list(&thread["messages"])
        .iter()
        .map(|m| (field(m, "id"), m))
        .collect();
    let reply = by_id.get(reply_id)?;
    if !decision(reply) {
        return None;
    }
    format_visible(thread, &by_id, &HashSet::new(), reply).map(|line| clip_text(&line, MAX_LINE))
}

pub fn thread_transcript(thread: &Value, priority_reply_id: Option<&str>) -> Vec<Value> {
    if !clear(&thread["thread"], "deletedAt") {
        return Vec::new();
    }
    let messages = list(&thread["messages"]);
    let by_id: HashMap<_, _> = messages
        .iter()
        .enumerate()
        .map(|(index, m)| (field(m, "id"), index))
        .collect();
    let priority = priority_reply_id
        .filter(|id| !id.is_empty())
        .and_then(|id| by_id.get(id))
        .copied();
    let by_id: HashMap<_, _> = by_id
        .into_iter()
        .map(|(id, index)| (id, &messages[index]))
        .collect();
    let resolved = messages
        .iter()
        .filter(|m| decision(m))
        .filter_map(|m| visible_payload(m)?["resolvesMessageId"].as_str())
        .collect();
    let decisions = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| decision(m))
        .map(|(i, _)| i);
    let revisions = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| revision(m))
        .map(|(i, _)| i);
    let candidates = priority
        .into_iter()
        .chain(decisions.take(12))
        .chain(revisions.take(8))
        .chain(0..messages.len().min(40));
    let mut seen = HashSet::new();
    let mut rows = HashMap::new();
    let mut remaining = 8000;
    for index in candidates {
        if remaining == 0 {
            break;
        }
        if !seen.insert(index) {
            continue;
        }
        let message = &messages[index];
        let Some(raw) = format_visible(thread, &by_id, &resolved, message) else {
            continue;
        };
        if trim(&raw).is_empty() {
            continue;
        }
        let id = field(message, "id");
        let mut line = clip_text(&raw, MAX_LINE);
        if units(&line) > remaining {
            if Some(id) != priority_reply_id && remaining < 120 {
                continue;
            }
            line = clip_text(&line, remaining);
        }
        if trim(&line).is_empty() {
            continue;
        }
        remaining -= units(&line);
        let sender = field(message, "senderId");
        let mut row = json!({"senderId": sender, "type": "plain", "payload": json!({"text": line}).to_string()});
        if let Some(member) = member(thread, sender) {
            for (from, to) in [("name", "senderName"), ("isAgent", "senderIsAgent")] {
                if let Some(value) = member.get(from) {
                    row[to] = value.clone();
                }
            }
        }
        rows.insert(id, row);
    }
    messages
        .iter()
        .rev()
        .filter_map(|m| rows.get(field(m, "id")).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn members() -> Value {
        json!([
            {"id": "u1", "name": "Tess", "discipline": null, "isAgent": false},
            {"id": "a1", "name": "Builder", "discipline": "engineering", "isAgent": true}
        ])
    }

    fn thread_with(messages: Value) -> Value {
        json!({
            "thread": {"id": "t1", "deletedAt": null},
            "members": members(),
            "messages": messages
        })
    }

    fn msg(id: &str, sender: &str, kind: &str, payload: Value) -> Value {
        json!({
            "id": id,
            "senderId": sender,
            "type": kind,
            "payload": payload,
            "deletedAt": null,
            "redactedAt": null
        })
    }

    fn row_text(row: &Value) -> String {
        let payload: Value =
            serde_json::from_str(row["payload"].as_str().expect("stringified payload"))
                .expect("valid json payload");
        payload["text"].as_str().expect("text field").to_owned()
    }

    #[test]
    fn clip_text_respects_utf16_without_splitting_surrogates() {
        assert_eq!(clip_text("hello", 0), "");
        assert_eq!(clip_text("", 1), "");
        assert_eq!(clip_text("a", 1), "a");
        assert_eq!(clip_text("ab", 1), "…");
        assert_eq!(clip_text("😀", 1), "…");
        assert_eq!(clip_text("😀", 2), "😀");
        assert_eq!(clip_text("😀b", 2), "…");
        assert_eq!(clip_text("a😀b", 3), "a…");
        assert!(!clip_text("a😀b", 3).contains('\u{FFFD}'));
        assert_eq!(clip_text("a😀bc", 4), "a😀…");
        assert_eq!(clip_text("😀😀x", 4), "😀…");
        assert!(!clip_text("😀😀x", 4).contains('\u{FFFD}'));
    }

    #[test]
    fn redactions_and_deletions_hide_messages_and_unresolve_targets() {
        assert!(visible_payload(&msg("m1", "u1", "plain", json!({"text": "ok"}))).is_some());
        assert!(
            visible_payload(&json!({
                "id": "m2", "senderId": "u1", "type": "plain",
                "payload": {"text": "ok"}, "deletedAt": "2026-01-01T00:00:00Z", "redactedAt": null
            }))
            .is_none()
        );
        assert!(
            visible_payload(&json!({
                "id": "m3", "senderId": "u1", "type": "plain",
                "payload": {"text": "ok"}, "deletedAt": null, "redactedAt": "2026-01-01T00:00:00Z"
            }))
            .is_none()
        );
        assert!(visible_payload(&msg("m4", "u1", "plain", json!({"redacted": true}))).is_none());
        assert!(visible_payload(&msg("m5", "u1", "plain", json!(["not-an-object"]))).is_none());

        // Deleted thread yields empty transcript and no decision line.
        let mut deleted_thread = thread_with(json!([
            msg(
                "ans1",
                "u1",
                "answer",
                json!({"resolvesMessageId": "q1", "option": "Yes"})
            ),
            msg(
                "q1",
                "a1",
                "questionnaire",
                json!({"title": "Ship?", "question": "Now?", "options": ["Yes"]})
            )
        ]));
        deleted_thread["thread"]["deletedAt"] = json!("2026-01-01T00:00:00Z");
        assert!(thread_transcript(&deleted_thread, None).is_empty());
        assert_eq!(format_decision_line(&deleted_thread, "ans1"), None);

        // Redacted answer leaves questionnaire unresolved and visible.
        let thread = thread_with(json!([
            json!({
                "id": "ans_redacted", "senderId": "u1", "type": "answer",
                "payload": {"redacted": true, "resolvesMessageId": "q_open"},
                "deletedAt": null, "redactedAt": null
            }),
            msg(
                "q_open",
                "a1",
                "questionnaire",
                json!({"title": "Ship?", "question": "Now?", "options": ["Yes"]})
            ),
            // Answer pointing at a redacted questionnaire is hidden.
            msg(
                "ans_hidden",
                "u1",
                "answer",
                json!({"resolvesMessageId": "q_redacted", "option": "Yes"})
            ),
            json!({
                "id": "q_redacted", "senderId": "a1", "type": "questionnaire",
                "payload": {"title": "Secret", "question": "?", "options": []},
                "deletedAt": null, "redactedAt": "2026-01-01T00:00:00Z"
            }),
            // Redacted verdict leaves a bare review unresolved and visible.
            json!({
                "id": "v_redacted", "senderId": "u1", "type": "verdict",
                "payload": {"decision": "approve", "resolvesMessageId": "r_bare"},
                "deletedAt": "2026-01-01T00:00:00Z", "redactedAt": null
            }),
            msg(
                "r_bare",
                "a1",
                "review",
                json!({"title": "Bare review", "reasoning": []})
            )
        ]));
        assert_eq!(format_decision_line(&thread, "ans_hidden"), None);
        assert_eq!(format_decision_line(&thread, "ans_redacted"), None);
        let rows = thread_transcript(&thread, None);
        let texts: Vec<_> = rows.iter().map(row_text).collect();
        assert_eq!(
            texts,
            vec![
                "Builder (@a1, agent) submitted review r_bare (Bare review)",
                "Builder (@a1, agent) asked questionnaire q_open (Ship?): Now?"
            ]
        );
    }

    #[test]
    fn revisions_keep_detail_prioritize_above_recent_and_skip_redacted_slots() {
        // Put 1 redacted revision + 8 visible revisions + 45 newer plain messages so the
        // 8th visible revision sits well past the 40-message recent window.
        let mut messages = Vec::new();
        for i in 0..45 {
            messages.push(msg(
                &format!("p{i}"),
                "u1",
                "plain",
                json!({"text": format!("chat {i}")}),
            ));
        }
        messages.push(json!({
            "id": "rev_redacted",
            "senderId": "a1",
            "type": "review",
            "payload": {"title": "Hidden", "reasoning": [], "previousReviewId": "r0", "changed": ["secret"]},
            "deletedAt": null,
            "redactedAt": "2026-01-01T00:00:00Z"
        }));
        for i in 0..8 {
            messages.push(msg(
                &format!("rev{i}"),
                "a1",
                "review",
                json!({
                    "title": format!("Round {i}"),
                    "reasoning": ["r1", "r2", "r3", "r4", "r5"],
                    "previousReviewId": format!("prev{i}"),
                    "changed": ["c1", "c2", "c3", "c4", "c5", "c6", "c7"],
                    "reviewer": "u1",
                    "taskId": "T-1",
                    "producedItemId": "D-1"
                }),
            ));
        }
        // Bare resolved review should be omitted, whereas verdict carries its title/revising info.
        messages.push(msg(
            "v_bare",
            "u1",
            "verdict",
            json!({"decision": "approve", "resolvesMessageId": "r_bare_resolved", "note": "  looks good  "}),
        ));
        messages.push(msg(
            "r_bare_resolved",
            "a1",
            "review",
            json!({"title": "Bare resolved", "reasoning": []}),
        ));

        let thread = thread_with(Value::Array(messages));
        let rows = thread_transcript(&thread, None);
        let texts: Vec<_> = rows.iter().map(row_text).collect();

        // All 8 visible revisions survived (redacted revision did not take a slot),
        // and changed/reasoning are capped at 6 and 4 respectively.
        assert!(texts.iter().any(|t| t == "Builder (@a1, agent) submitted review rev7 (Round 7), addressed to Tess (@u1, person), revising review prev7; changed: c1; c2; c3; c4; c5; c6; reasoning: r1; r2; r3; r4 [refs: task:T-1, document:D-1]"));
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("submitted review r_bare_resolved"))
        );
        assert!(texts.iter().any(|t| t == "Tess (@u1, person) → Builder (@a1, agent) gave a verdict on review r_bare_resolved (Bare resolved): approve — looks good"));
    }

    #[test]
    fn decisions_format_answers_verdicts_and_clip_surrogates() {
        let cut_question = format!("{}😀tail", "a".repeat(298));
        let thread = thread_with(json!([
            msg(
                "ans_opt",
                "u1",
                "answer",
                json!({"resolvesMessageId": "q1", "option": "   ", "text": "  custom answer  "})
            ),
            msg(
                "q1",
                "a1",
                "questionnaire",
                json!({"title": "Pick one", "question": "Which?", "options": ["A"]})
            ),
            msg(
                "v1",
                "u1",
                "verdict",
                json!({"decision": "reject", "resolvesMessageId": "r2", "note": "  fix padding  "})
            ),
            msg(
                "r2",
                "a1",
                "review",
                json!({
                    "title": "Round 2",
                    "reasoning": [],
                    "previousReviewId": "r1",
                    "reviewer": "u1",
                    "taskId": "T-9",
                    "producedItemId": "D-9"
                })
            ),
            msg(
                "ans_long",
                "u1",
                "answer",
                json!({"resolvesMessageId": "q_long", "option": "ok"})
            ),
            msg(
                "q_long",
                "a1",
                "questionnaire",
                json!({"title": "Long", "question": cut_question, "options": []})
            ),
            msg("p1", "u1", "plain", json!({"text": "not a decision"}))
        ]));

        assert_eq!(format_decision_line(&thread, "p1"), None);
        assert_eq!(
            format_decision_line(&thread, "ans_opt").as_deref(),
            Some(
                "Tess (@u1, person) → Builder (@a1, agent) answered questionnaire q1 (Pick one): Which?\nAnswer:   custom answer  "
            )
        );
        assert_eq!(
            format_decision_line(&thread, "v1").as_deref(),
            Some(
                "Tess (@u1, person) → Builder (@a1, agent) gave a verdict on review r2 (Round 2), addressed to Tess (@u1, person) (revising review r1): reject — fix padding [refs: task:T-9, document:D-9]"
            )
        );
        // Cutting question at 300 UTF-16 units lands mid-surrogate and drops the split pair.
        let long_line = format_decision_line(&thread, "ans_long").expect("formatted");
        assert_eq!(
            long_line,
            format!(
                "Tess (@u1, person) → Builder (@a1, agent) answered questionnaire q_long (Long): {}…\nAnswer: ok",
                "a".repeat(298)
            )
        );
        assert!(units(&long_line) <= MAX_LINE);
        assert!(!long_line.contains('\u{FFFD}'));
    }

    #[test]
    fn priority_answer_beats_decision_limit_and_transcript_budget() {
        let mut messages = Vec::new();
        // 15 newer decisions (each filling ~580 units so 14 of them exceed 8000 units),
        // plus an older priority answer past both the 12-decision cap and 40-message cap.
        let body = "x".repeat(480);
        for i in 0..15 {
            messages.push(msg(
                &format!("ans{i}"),
                "u1",
                "answer",
                json!({"resolvesMessageId": format!("q{i}"), "text": body}),
            ));
            messages.push(msg(
                &format!("q{i}"),
                "a1",
                "questionnaire",
                json!({"title": format!("Q{i}"), "question": "?", "options": []}),
            ));
        }
        for i in 0..20 {
            messages.push(msg(
                &format!("pad{i}"),
                "u1",
                "plain",
                json!({"text": format!("pad {i}")}),
            ));
        }
        messages.push(msg(
            "ans_priority",
            "u1",
            "answer",
            json!({"resolvesMessageId": "q_priority", "option": "Ship Tuesday"}),
        ));
        messages.push(msg(
            "q_priority",
            "a1",
            "questionnaire",
            json!({"title": "Launch day", "question": "When?", "options": ["Ship Tuesday"]}),
        ));

        let thread = thread_with(Value::Array(messages));
        let rows = thread_transcript(&thread, Some("ans_priority"));
        let texts: Vec<_> = rows.iter().map(row_text).collect();

        // Priority answer is included first chronologically (since it is oldest in messages)
        // and its questionnaire is resolved/omitted.
        assert_eq!(
            texts.first().map(String::as_str),
            Some(
                "Tess (@u1, person) → Builder (@a1, agent) answered questionnaire q_priority (Launch day): When?\nAnswer: Ship Tuesday"
            )
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("asked questionnaire q_priority"))
        );
        let total_units: usize = texts.iter().map(|t| units(t)).sum();
        assert!(total_units <= 8000);
    }

    #[test]
    fn speaker_labels_and_transcript_sender_metadata_match_members() {
        let thread = thread_with(json!([
            msg("m3", "ghost", "plain", json!({"text": "who?"})),
            msg("m2", "a1", "plain", json!({"text": "hi"})),
            msg("m1", "u1", "plain", json!({"text": "hello"}))
        ]));

        assert_eq!(speaker_label(&thread, "u1"), "Tess (@u1, person)");
        assert_eq!(speaker_label(&thread, "a1"), "Builder (@a1, agent)");
        assert_eq!(speaker_label(&thread, "ghost"), "@ghost");

        let rows = thread_transcript(&thread, None);
        assert_eq!(rows.len(), 3);
        // Chronological order (reversed from newest-first messages): m1, m2, m3.
        assert_eq!(rows[0]["senderId"], "u1");
        assert_eq!(rows[0]["senderName"], "Tess");
        assert_eq!(rows[0]["senderIsAgent"], false);
        assert_eq!(rows[1]["senderId"], "a1");
        assert_eq!(rows[1]["senderName"], "Builder");
        assert_eq!(rows[1]["senderIsAgent"], true);
        assert_eq!(rows[2]["senderId"], "ghost");
        assert!(rows[2].get("senderName").is_none());
        assert!(rows[2].get("senderIsAgent").is_none());
    }

    #[test]
    fn transcript_utf16_budget_skips_overflow_below_120_and_clips_without_replacement() {
        // 6 lines of 1200 units (= 7200) + 1 line of 679 units (= 7879, remaining = 121)
        // Next line has 119 'a' + '😀' + "tail" (125 units > 121).
        // Clipping to 121 must drop the split surrogate => 119 'a' + '…' (120 units, remaining = 1).
        // Next line of 200 units sees remaining = 1 < 120 and is skipped, while a 1-unit line fits!
        let mut messages = Vec::new();
        for i in 0..6 {
            messages.push(msg(
                &format!("full{i}"),
                "u1",
                "plain",
                json!({"text": "z".repeat(1200)}),
            ));
        }
        messages.push(msg("near", "u1", "plain", json!({"text": "y".repeat(679)})));
        messages.push(msg(
            "emoji_cut",
            "u1",
            "plain",
            json!({"text": format!("{}😀tail", "a".repeat(119))}),
        ));
        messages.push(msg(
            "too_big",
            "u1",
            "plain",
            json!({"text": "b".repeat(200)}),
        ));
        messages.push(msg("tiny", "u1", "plain", json!({"text": "!"})));

        let thread = thread_with(Value::Array(messages));
        let rows = thread_transcript(&thread, None);
        let texts: Vec<_> = rows.iter().map(row_text).collect();

        // Chronological order: tiny, emoji_cut, near, full5..full0 (too_big skipped).
        assert_eq!(texts[0], "!");
        assert_eq!(texts[1], format!("{}…", "a".repeat(119)));
        assert!(!texts[1].contains('\u{FFFD}'));
        assert!(!texts.iter().any(|t| t.starts_with("bbb")));
        let total_units: usize = texts.iter().map(|t| units(t)).sum();
        assert_eq!(total_units, 8000);
    }
}
