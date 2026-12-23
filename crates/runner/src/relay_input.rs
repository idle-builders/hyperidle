use serde_json::{Value, json};

use crate::transcript::{clip_text, visible_payload};

pub fn current(me: &str, row: &Value, thread: &Value) -> Option<Value> {
    if me.is_empty() {
        return None;
    }
    let reason = row["reason"].as_str()?;
    let change = &row["change"];
    let object_id = row["objectId"].as_str().filter(|id| !id.is_empty())?;
    let thread_id = match reason {
        "message" => object_id,
        "review_answered" => change["objectId"].as_str().filter(|id| !id.is_empty())?,
        _ => return None,
    };
    let sender_id = change["actor"]
        .as_str()
        .filter(|id| !id.is_empty() && *id != me)?;
    let message_id = change["after"]["messageId"]
        .as_str()
        .filter(|id| !id.is_empty())?;
    if thread["thread"]["id"].as_str() != Some(thread_id)
        || thread["thread"].get("deletedAt") != Some(&Value::Null)
    {
        return None;
    }

    let messages = thread["messages"].as_array()?;
    let find = |id| messages.iter().find(|m| m["id"].as_str() == Some(id));
    let message = find(message_id)?;
    let payload = visible_payload(message)?;
    if message["senderId"].as_str() != Some(sender_id) {
        return None;
    }

    let mut input = json!({"messageId": message_id, "senderId": sender_id, "threadId": thread_id});
    if reason == "message" {
        if message["type"] == "plain"
            && payload["format"] != "html"
            && payload.get("notice").is_none()
            && let Some(text) = payload["text"].as_str()
        {
            input["text"] = json!(clip_text(text, 2_000));
        }
        return Some(input);
    }

    let asked = find(object_id)?;
    let asked_payload = visible_payload(asked)?;
    if asked["senderId"].as_str() != Some(me)
        || payload["resolvesMessageId"].as_str() != Some(object_id)
    {
        return None;
    }

    input["reviewMessageId"] = json!(object_id);
    if asked["type"] == "review"
        && let Some(task_id) = asked_payload["taskId"].as_str().filter(|id| !id.is_empty())
    {
        input["taskId"] = json!(task_id);
    }
    let said = match (message["type"].as_str()?, asked["type"].as_str()?) {
        ("verdict", "review") => {
            let approved = match payload["decision"].as_str() {
                Some("approve") => true,
                Some("reject") => false,
                _ => return None,
            };
            input["decision"] = json!(if approved { "approve" } else { "decline" });
            let mut note = "";
            if let Some(raw) = payload["note"].as_str() {
                input["note"] = json!(raw);
                note = raw.trim_matches(|c: char| {
                    (c != '\u{85}' && c.is_whitespace()) || c == '\u{feff}'
                });
            }
            if approved {
                let added = if note.is_empty() {
                    String::new()
                } else {
                    format!(" They added: \"{note}\"")
                };
                format!(
                    "A human read the review you submitted and approved it.{added} Go ahead with what you proposed, then carry on with your work and decide when you are done."
                )
            } else {
                let reason = if note.is_empty() {
                    String::new()
                } else {
                    format!(" Their reason: \"{note}\"")
                };
                format!(
                    "A human read the review you submitted and declined it.{reason} What was declined is the approach you proposed, not the task itself — keep working toward the same goal another way, and submit another review if you want to make a different case."
                )
            }
        }
        ("answer", "questionnaire") => {
            input["decision"] = json!("answer");
            let said = if let Some(option) = payload["option"].as_str() {
                input["answer"] = json!({"option": option});
                format!(" They picked \"{option}\".")
            } else if let Some(text) = payload["text"].as_str() {
                input["answer"] = json!({"text": text});
                format!(" They wrote: \"{text}\"")
            } else {
                return None;
            };
            format!(
                "A human answered the question you asked.{said} Carry on with your work using that answer, and decide when you are done."
            )
        }
        _ => return None,
    };
    input["said"] = json!(said);
    Some(input)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn message(id: &str, sender: &str, kind: &str, payload: Value) -> Value {
        json!({
            "id": id, "senderId": sender, "type": kind, "payload": payload,
            "deletedAt": null, "redactedAt": null
        })
    }

    fn thread(messages: Value) -> Value {
        json!({"thread": {"id": "t", "deletedAt": null}, "messages": messages})
    }

    #[test]
    fn message_uses_fresh_text_and_omits_html_and_notices() {
        let row = json!({"reason": "message", "objectId": "t", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "m", "type": "plain", "payload": {"text": "stale"}}
        }});
        let mut view = thread(json!([message(
            "m",
            "human",
            "plain",
            json!({"text": "fresh"})
        )]));
        let base = json!({"messageId": "m", "senderId": "human", "threadId": "t"});
        let mut expected = base.clone();
        expected["text"] = json!("fresh");
        assert_eq!(current("agent", &row, &view), Some(expected));
        view["messages"][0]["payload"]["text"] = json!("x".repeat(2001));
        assert_eq!(
            current("agent", &row, &view).unwrap()["text"]
                .as_str()
                .unwrap()
                .encode_utf16()
                .count(),
            2000
        );
        for payload in [
            json!({"text": "hidden", "format": "html"}),
            json!({"text": "hidden", "notice": {}}),
        ] {
            view["messages"][0]["payload"] = payload;
            assert_eq!(current("agent", &row, &view), Some(base.clone()));
        }
        view["messages"][0]["payload"] = json!({"text": "secret", "redacted": true});
        assert_eq!(current("agent", &row, &view), None);
    }

    #[test]
    fn review_reply_uses_fresh_target_and_note() {
        let row = json!({"reason": "review_answered", "objectId": "r", "change": {
            "actor": "human", "objectId": "t", "after": {"messageId": "v"}
        }});
        let mut view = thread(json!([
            message(
                "v",
                "human",
                "verdict",
                json!({
                    "resolvesMessageId": "r", "decision": "approve", "note": "  looks good  "
                })
            ),
            message("r", "agent", "review", json!({"taskId": "T-1"})),
        ]));
        assert_eq!(
            current("agent", &row, &view),
            Some(json!({
                "messageId": "v", "senderId": "human", "threadId": "t", "reviewMessageId": "r",
                "taskId": "T-1", "decision": "approve", "note": "  looks good  ",
                "said": "A human read the review you submitted and approved it. They added: \"looks good\" Go ahead with what you proposed, then carry on with your work and decide when you are done."
            }))
        );
        let mut mixed = view.clone();
        mixed["messages"][0]["payload"]["resolvesMessageId"] = json!("elsewhere");
        assert_eq!(current("agent", &row, &mixed), None);
        mixed = view.clone();
        mixed["messages"][1]["type"] = json!("questionnaire");
        assert_eq!(current("agent", &row, &mixed), None);
        assert_eq!(current("other-agent", &row, &view), None);
        view["messages"][1]["redactedAt"] = json!("now");
        assert_eq!(current("agent", &row, &view), None);
    }

    #[test]
    fn questionnaire_reply_prefers_option() {
        let row = json!({"reason": "review_answered", "objectId": "q", "change": {
            "actor": "human", "objectId": "t", "after": {"messageId": "a"}
        }});
        let view = thread(json!([
            message(
                "a",
                "human",
                "answer",
                json!({
                    "resolvesMessageId": "q", "option": "Yes", "text": "ignored"
                })
            ),
            message("q", "agent", "questionnaire", json!({"options": ["Yes"]})),
        ]));
        assert_eq!(
            current("agent", &row, &view),
            Some(json!({
                "messageId": "a", "senderId": "human", "threadId": "t", "reviewMessageId": "q",
                "decision": "answer", "answer": {"option": "Yes"},
                "said": "A human answered the question you asked. They picked \"Yes\". Carry on with your work using that answer, and decide when you are done."
            }))
        );
    }

    #[test]
    fn rejects_invalid_decisions_empty_answers_and_questionnaire_or_empty_task_ids() {
        // Verdict with unknown/missing decision must be rejected, not coerced to decline.
        let verdict_row = json!({"reason": "review_answered", "objectId": "r", "change": {
            "actor": "human", "objectId": "t", "after": {"messageId": "v"}
        }});
        for payload in [
            json!({"resolvesMessageId": "r", "decision": "maybe"}),
            json!({"resolvesMessageId": "r"}),
        ] {
            let view = thread(json!([
                message("v", "human", "verdict", payload),
                message("r", "agent", "review", json!({"taskId": "T-1"})),
            ]));
            assert_eq!(current("agent", &verdict_row, &view), None);
        }

        // Review with empty taskId omits taskId instead of emitting "".
        let empty_task_view = thread(json!([
            message(
                "v",
                "human",
                "verdict",
                json!({"resolvesMessageId": "r", "decision": "reject"})
            ),
            message("r", "agent", "review", json!({"taskId": ""})),
        ]));
        let parsed = current("agent", &verdict_row, &empty_task_view).expect("valid reject");
        assert_eq!(parsed["decision"], "decline");
        assert!(parsed.get("taskId").is_none());

        // Questionnaire answer without option or text is rejected, and questionnaire taskId is ignored.
        let answer_row = json!({"reason": "review_answered", "objectId": "q", "change": {
            "actor": "human", "objectId": "t", "after": {"messageId": "a"}
        }});
        let empty_answer = thread(json!([
            message("a", "human", "answer", json!({"resolvesMessageId": "q"})),
            message(
                "q",
                "agent",
                "questionnaire",
                json!({"taskId": "T-ignored"})
            ),
        ]));
        assert_eq!(current("agent", &answer_row, &empty_answer), None);

        let text_answer = thread(json!([
            message(
                "a",
                "human",
                "answer",
                json!({"resolvesMessageId": "q", "text": "Go with B"})
            ),
            message(
                "q",
                "agent",
                "questionnaire",
                json!({"taskId": "T-ignored"})
            ),
        ]));
        let parsed = current("agent", &answer_row, &text_answer).expect("valid text answer");
        assert_eq!(parsed["answer"], json!({"text": "Go with B"}));
        assert!(parsed.get("taskId").is_none());

        // Self-authored and sender-mismatched rows are rejected.
        let self_row = json!({"reason": "message", "objectId": "t", "change": {
            "actor": "agent", "objectId": "t", "after": {"messageId": "m"}
        }});
        let self_view = thread(json!([message(
            "m",
            "agent",
            "plain",
            json!({"text": "hi"})
        )]));
        assert_eq!(current("agent", &self_row, &self_view), None);

        let spoof_row = json!({"reason": "message", "objectId": "t", "change": {
            "actor": "human", "objectId": "t", "after": {"messageId": "m"}
        }});
        let spoof_view = thread(json!([message(
            "m",
            "other-human",
            "plain",
            json!({"text": "hi"})
        )]));
        assert_eq!(current("agent", &spoof_row, &spoof_view), None);
    }
}
