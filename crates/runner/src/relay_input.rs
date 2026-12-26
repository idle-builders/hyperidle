use serde_json::{Value, json};

use crate::context_text;

/// Reads an inbox `message` or `review_answered` row the same way the old runner did:
/// message text, verdict, and answer come straight from `row.change.after` (the words they
/// arrived with), and only `taskId` is looked up on the asked review in `thread`.
pub fn current(row: &Value, thread: &Value) -> Option<Value> {
    let reason = row["reason"].as_str()?;
    let change = &row["change"];
    let object_id = row["objectId"].as_str().filter(|id| !id.is_empty())?;
    let thread_id = match reason {
        "message" => object_id,
        "review_answered" => change["objectId"].as_str().filter(|id| !id.is_empty())?,
        _ => return None,
    };
    let sender_id = change["actor"].as_str().filter(|id| !id.is_empty())?;
    let after = &change["after"];
    let message_id = after["messageId"].as_str().filter(|id| !id.is_empty())?;
    if thread["thread"]["id"].as_str() != Some(thread_id)
        || thread["thread"].get("deletedAt") != Some(&Value::Null)
    {
        return None;
    }

    let payload = after.get("payload").filter(|p| p.is_object());
    let mut input = json!({"messageId": message_id, "senderId": sender_id, "threadId": thread_id});
    if reason == "message" {
        if after["type"] == "plain"
            && let Some(text) = payload.and_then(|p| p["text"].as_str())
        {
            input["text"] = json!(text);
        }
        return Some(input);
    }

    input["reviewMessageId"] = json!(object_id);
    if let Some(task_id) = thread["messages"]
        .as_array()
        .and_then(|msgs| msgs.iter().find(|m| m["id"].as_str() == Some(object_id)))
        .and_then(|asked| asked["payload"]["taskId"].as_str())
        .filter(|id| !id.is_empty())
    {
        input["taskId"] = json!(task_id);
    }
    if after["type"] == "verdict" {
        let decision = if payload.and_then(|p| p["decision"].as_str()) == Some("approve") {
            "approve"
        } else {
            "decline"
        };
        input["decision"] = json!(decision);
        if let Some(note) = payload.and_then(|p| p["note"].as_str()) {
            input["note"] = json!(note);
        }
    } else {
        input["decision"] = json!("answer");
        if let Some(option) = payload.and_then(|p| p["option"].as_str()) {
            input["answer"] = json!({"option": option});
        } else if let Some(text) = payload.and_then(|p| p["text"].as_str()) {
            input["answer"] = json!({"text": text});
        }
    }
    input["said"] = json!(context_text::verdict_message(&input));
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
    fn message_uses_arrived_words_even_if_edited_deleted_or_redacted() {
        let row = json!({"reason": "message", "objectId": "t", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "m", "type": "plain", "payload": {"text": "arrived"}}
        }});
        for view in [
            thread(json!([message(
                "m",
                "human",
                "plain",
                json!({"text": "edited"})
            )])),
            thread(json!([
                json!({"id": "m", "senderId": "human", "type": "plain", "payload": {"redacted": true}, "deletedAt": null, "redactedAt": "now"})
            ])),
            thread(json!([
                json!({"id": "m", "senderId": "human", "type": "plain", "payload": {"text": ""}, "deletedAt": "now", "redactedAt": null})
            ])),
            thread(json!([])),
        ] {
            assert_eq!(
                current(&row, &view),
                Some(json!({
                    "messageId": "m", "senderId": "human", "threadId": "t", "text": "arrived"
                }))
            );
        }

        // Deleted thread is skipped.
        let deleted_thread = json!({"thread": {"id": "t", "deletedAt": "now"}, "messages": []});
        assert_eq!(current(&row, &deleted_thread), None);

        // Non-plain or non-string payload text omits `text` (falls through to fresh thread turn).
        let review_row = json!({"reason": "message", "objectId": "t", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "m", "type": "review", "payload": {"title": "Plan"}}
        }});
        assert_eq!(
            current(&review_row, &thread(json!([]))),
            Some(json!({"messageId": "m", "senderId": "human", "threadId": "t"}))
        );
    }

    #[test]
    fn review_reply_uses_arrived_verdict_and_reads_task_id_from_asked() {
        let row = json!({"reason": "review_answered", "objectId": "r", "change": {
            "actor": "human", "objectId": "t",
            "after": {
                "messageId": "v", "type": "verdict",
                "payload": {"resolvesMessageId": "r", "decision": "approve", "note": "  looks good  "}
            }
        }});
        let view = thread(json!([
            message(
                "v",
                "human",
                "verdict",
                json!({"resolvesMessageId": "r", "decision": "reject", "note": "edited"})
            ),
            message("r", "agent", "review", json!({"taskId": "T-1"})),
        ]));
        assert_eq!(
            current(&row, &view),
            Some(json!({
                "messageId": "v", "senderId": "human", "threadId": "t", "reviewMessageId": "r",
                "taskId": "T-1", "decision": "approve", "note": "  looks good  ",
                "said": "A human read the review you submitted and approved it. They added: \"looks good\" Go ahead with what you proposed, then carry on with your work and decide when you are done."
            }))
        );

        // Non-"approve" verdict decision maps to "decline", matching old replyOf.
        let reject_row = json!({"reason": "review_answered", "objectId": "r", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "v", "type": "verdict", "payload": {"decision": "reject"}}
        }});
        let parsed = current(&reject_row, &thread(json!([]))).expect("valid decline");
        assert_eq!(parsed["decision"], "decline");
        assert!(parsed.get("taskId").is_none());
        assert!(parsed.get("note").is_none());
    }

    #[test]
    fn questionnaire_reply_prefers_option_and_allows_empty_answer() {
        let opt_row = json!({"reason": "review_answered", "objectId": "q", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "a", "type": "answer", "payload": {"option": "Yes", "text": "ignored"}}
        }});
        assert_eq!(
            current(&opt_row, &thread(json!([]))),
            Some(json!({
                "messageId": "a", "senderId": "human", "threadId": "t", "reviewMessageId": "q",
                "decision": "answer", "answer": {"option": "Yes"},
                "said": "A human answered the question you asked. They picked \"Yes\". Carry on with your work using that answer, and decide when you are done."
            }))
        );

        let text_row = json!({"reason": "review_answered", "objectId": "q", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "a", "type": "answer", "payload": {"text": "Go with B"}}
        }});
        let parsed = current(&text_row, &thread(json!([]))).unwrap();
        assert_eq!(parsed["answer"], json!({"text": "Go with B"}));

        let empty_row = json!({"reason": "review_answered", "objectId": "q", "change": {
            "actor": "human", "objectId": "t",
            "after": {"messageId": "a", "type": "answer", "payload": {}}
        }});
        let parsed = current(&empty_row, &thread(json!([]))).unwrap();
        assert_eq!(parsed["decision"], "answer");
        assert!(parsed.get("answer").is_none());
        assert_eq!(
            parsed["said"],
            "A human answered the question you asked. Carry on with your work using that answer, and decide when you are done."
        );
    }
}
