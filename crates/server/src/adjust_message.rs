use serde_json::{Value, json};

/// Compute a message update from the decoded payload and validated nested input.
pub fn patch(
    kind: &str,
    payload: &Value,
    input: &Value,
    actor: &str,
    human: bool,
    now: &str,
) -> Result<(Value, Value), Value> {
    let mut patch = json!({});
    let mut after = json!({"messageId": input["id"]});

    if let Some(state) = input.get("change") {
        let change = &payload["change"];
        let valid_text = |key: &str| {
            change[key]
                .as_str()
                .is_some_and(|text| text.chars().count() <= 16_384)
        };
        let settled = change.get("settled");
        let valid_settlement = settled.is_none_or(|value| {
            matches!(value["state"].as_str(), Some("applied" | "dismissed"))
                && nonempty_string(&value["by"])
                && nonempty_string(&value["at"])
        });
        if kind != "plain" || !valid_text("from") || !valid_text("to") || !valid_settlement {
            return Err(problem(
                "no_change",
                "That message proposes no change.",
                "message",
            ));
        }
        if settled.is_some() {
            return Err(problem(
                "change_settled",
                "This change was already applied or dismissed.",
                "message.change",
            ));
        }
        let settled = json!({"state": state, "by": actor, "at": now});
        let mut updated = payload.clone();
        updated["change"] = json!({"from": change["from"], "to": change["to"], "settled": settled});
        patch["payload"] = updated;
        after["change"] = settled;
    }

    if let Some(resolved) = input.get("resolved") {
        if kind != "plain" {
            return Err(problem(
                "message_immutable",
                "Only a comment can be resolved or reopened.",
                "message.resolved",
            ));
        }
        let resolved_at = if resolved == true {
            json!(now)
        } else {
            Value::Null
        };
        patch["resolvedAt"] = resolved_at.clone();
        after["resolvedAt"] = resolved_at;
    }

    if let Some(operation) = input.get("huddle") {
        if kind != "huddle" {
            return Err(problem(
                "not_a_huddle",
                "That message is not a huddle.",
                "message",
            ));
        }
        let mut updated = parse_huddle(payload)
            .ok_or_else(|| problem("huddle_corrupt", "Huddle payload unreadable.", "message"))?;
        if !updated["endedAt"].is_null() {
            return Err(problem(
                "huddle_ended",
                "This huddle has already ended.",
                "message",
            ));
        }
        let joining = operation == "join";
        if joining && !human {
            return Err(problem(
                "huddle_not_human",
                "Only a human may join a huddle.",
                "message",
            ));
        }

        let people = updated["people"]
            .as_array_mut()
            .expect("validated people array");
        let open_entry = people
            .iter_mut()
            .find(|person| person["id"] == actor && person["leftAt"].is_null());
        if joining {
            if open_entry.is_none() {
                people.push(json!({"id": actor, "joinedAt": now, "leftAt": null}));
            }
        } else {
            if let Some(person) = open_entry {
                person["leftAt"] = json!(now);
            }
            if people.iter().all(|person| !person["leftAt"].is_null()) {
                updated["endedAt"] = json!(now);
            }
        }
        after["huddle"] = operation.clone();
        after["huddleEndedAt"] = updated["endedAt"].clone();
        patch["payload"] = updated;
    }

    Ok((patch, after))
}

pub(crate) fn parse_huddle(payload: &Value) -> Option<Value> {
    if !nonempty_string(&payload["startedAt"]) || !nullable_string(payload.get("endedAt")) {
        return None;
    }
    let mut people = Vec::new();
    for person in payload["people"].as_array()? {
        if !nonempty_string(&person["id"])
            || !nonempty_string(&person["joinedAt"])
            || !nullable_string(person.get("leftAt"))
        {
            return None;
        }
        people.push(
            json!({"id": person["id"], "joinedAt": person["joinedAt"], "leftAt": person["leftAt"]}),
        );
    }
    Some(
        json!({"startedAt": payload["startedAt"], "endedAt": payload["endedAt"], "people": people}),
    )
}

fn nonempty_string(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.is_empty())
}

fn nullable_string(value: Option<&Value>) -> bool {
    value.is_some_and(|value| value.is_null() || value.is_string())
}

fn problem(code: &str, message: &str, path: &str) -> Value {
    json!({"code": code, "message": message, "path": path})
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-23T17:00:00Z";

    #[test]
    fn settles_and_reopens_preserving_outer_payload() {
        let payload = json!({"text":"test","change":{"from":"","to":"new","extra":1}});
        let input = json!({"id":"m","change":"applied","resolved":false});
        let settled = json!({"state":"applied","by":"a","at":NOW});
        assert_eq!(
            patch("plain", &payload, &input, "a", true, NOW),
            Ok((
                json!({"payload":{"text":"test","change":{"from":"","to":"new","settled":settled}},"resolvedAt":null}),
                json!({"messageId":"m","change":settled,"resolvedAt":null}),
            ))
        );
    }

    #[test]
    fn change_errors_precede_huddle_errors() {
        let input = json!({"id":"m","change":"dismissed","huddle":"join"});
        let payload =
            json!({"change":{"from":"","to":"","settled":{"state":"applied","by":"a","at":"t"}}});
        let result = patch("plain", &payload, &input, "a", false, NOW);
        assert_eq!(
            result,
            Err(
                json!({"code":"change_settled","message":"This change was already applied or dismissed.","path":"message.change"})
            )
        );

        let malformed = json!({"change":{"from":"😀".repeat(16_385),"to":""}});
        assert_eq!(
            patch("plain", &malformed, &input, "a", false, NOW),
            Err(
                json!({"code":"no_change","message":"That message proposes no change.","path":"message"})
            )
        );
    }

    #[test]
    fn proposed_change_counts_unicode_code_points() {
        let exact = "😀".repeat(16_384);
        let payload = json!({"change":{"from":exact,"to":exact}});
        let input = json!({"id":"m","change":"applied"});
        let (update, after) = patch("plain", &payload, &input, "a", true, NOW).unwrap();
        let settled = json!({"state":"applied","by":"a","at":NOW});
        assert_eq!(update["payload"]["change"]["settled"], settled);
        assert_eq!(after, json!({"messageId":"m","change":settled}));

        let over = "😀".repeat(16_385);
        for payload in [
            json!({"change":{"from":over,"to":""}}),
            json!({"change":{"from":"","to":over}}),
        ] {
            assert_eq!(
                patch("plain", &payload, &input, "a", true, NOW),
                Err(
                    json!({"code":"no_change","message":"That message proposes no change.","path":"message"})
                )
            );
        }
    }

    #[test]
    fn rejects_resolving_non_plain_messages_before_huddle() {
        let immutable = Err(json!({
            "code": "message_immutable",
            "message": "Only a comment can be resolved or reopened.",
            "path": "message.resolved"
        }));
        for kind in ["review", "questionnaire", "verdict", "answer", "huddle"] {
            for resolved in [true, false] {
                assert_eq!(
                    patch(
                        kind,
                        &json!({}),
                        &json!({"id":"m","resolved":resolved}),
                        "a",
                        true,
                        NOW,
                    ),
                    immutable,
                    "kind={kind} resolved={resolved}"
                );
            }
        }
        assert_eq!(
            patch(
                "huddle",
                &json!({}),
                &json!({"id":"m","resolved":true,"huddle":"join"}),
                "a",
                false,
                NOW,
            ),
            immutable
        );
        assert_eq!(
            patch(
                "review",
                &json!({}),
                &json!({"id":"m","change":"applied","resolved":true}),
                "a",
                true,
                NOW,
            ),
            Err(
                json!({"code":"no_change","message":"That message proposes no change.","path":"message"})
            )
        );
        assert_eq!(
            patch(
                "plain",
                &json!({}),
                &json!({"id":"m","resolved":true,"huddle":"join"}),
                "a",
                true,
                NOW,
            ),
            Err(
                json!({"code":"not_a_huddle","message":"That message is not a huddle.","path":"message"})
            )
        );
    }

    #[test]
    fn rejoins_then_leaves_and_ends() {
        let payload = json!({"startedAt":"start","endedAt":null,"extra":1,"people":[
            {"id":"a","joinedAt":"start","leftAt":"earlier","extra":1}
        ]});
        let join = json!({"id":"m","huddle":"join"});
        let leave = json!({"id":"m","huddle":"leave"});
        let (joined, after) = patch("huddle", &payload, &join, "a", true, "later").unwrap();
        assert_eq!(
            after,
            json!({"messageId":"m","huddle":"join","huddleEndedAt":null})
        );
        assert_eq!(
            joined,
            json!({"payload":{"startedAt":"start","endedAt":null,"people":[
                {"id":"a","joinedAt":"start","leftAt":"earlier"},
                {"id":"a","joinedAt":"later","leftAt":null}
            ]}})
        );
        assert_eq!(
            patch("huddle", &joined["payload"], &join, "a", true, NOW),
            Ok((joined.clone(), after))
        );
        let (left, after) = patch("huddle", &joined["payload"], &leave, "a", false, NOW).unwrap();
        assert_eq!(left["payload"]["people"][0]["leftAt"], "earlier");
        assert_eq!(left["payload"]["people"][1]["leftAt"], NOW);
        assert_eq!(left["payload"]["endedAt"], NOW);
        assert_eq!(
            after,
            json!({"messageId":"m","huddle":"leave","huddleEndedAt":NOW})
        );
    }

    #[test]
    fn leave_keeps_huddle_live_when_others_remain_and_ends_when_empty() {
        let leave = json!({"id":"m","huddle":"leave"});
        let payload = json!({"startedAt":"start","endedAt":null,"people":[
            {"id":"a","joinedAt":"t1","leftAt":null},
            {"id":"b","joinedAt":"t1","leftAt":null},
            {"id":"a","joinedAt":"t2","leftAt":null}
        ]});
        let (update, after) = patch("huddle", &payload, &leave, "a", false, NOW).unwrap();
        assert_eq!(
            update,
            json!({"payload":{"startedAt":"start","endedAt":null,"people":[
                {"id":"a","joinedAt":"t1","leftAt":NOW},
                {"id":"b","joinedAt":"t1","leftAt":null},
                {"id":"a","joinedAt":"t2","leftAt":null}
            ]}})
        );
        assert_eq!(
            after,
            json!({"messageId":"m","huddle":"leave","huddleEndedAt":null})
        );

        let empty = json!({"startedAt":"start","endedAt":null,"people":[]});
        let (ended, after) = patch("huddle", &empty, &leave, "c", false, NOW).unwrap();
        assert_eq!(ended["payload"]["endedAt"], NOW);
        assert_eq!(
            after,
            json!({"messageId":"m","huddle":"leave","huddleEndedAt":NOW})
        );
    }

    #[test]
    fn reports_huddle_errors_in_order() {
        let input = json!({"id":"m","huddle":"join"});
        let cases = [
            (
                "plain",
                json!({}),
                "not_a_huddle",
                "That message is not a huddle.",
            ),
            (
                "huddle",
                json!({"startedAt":"start","endedAt":"end","people":[{"id":"a","joinedAt":"start"}]}),
                "huddle_corrupt",
                "Huddle payload unreadable.",
            ),
            (
                "huddle",
                json!({"startedAt":"start","endedAt":"","people":[]}),
                "huddle_ended",
                "This huddle has already ended.",
            ),
            (
                "huddle",
                json!({"startedAt":"start","endedAt":null,"people":[]}),
                "huddle_not_human",
                "Only a human may join a huddle.",
            ),
        ];
        for (kind, payload, code, message) in cases {
            assert_eq!(
                patch(kind, &payload, &input, "a", false, NOW),
                Err(json!({"code":code,"message":message,"path":"message"}))
            );
        }
    }

    #[test]
    fn empty_patch_and_resolve_have_distinct_shapes() {
        assert_eq!(
            patch("plain", &json!({}), &json!({"id":"m"}), "a", false, NOW),
            Ok((json!({}), json!({"messageId":"m"})))
        );
        assert_eq!(
            patch(
                "plain",
                &json!({}),
                &json!({"id":"m","resolved":true}),
                "a",
                false,
                NOW
            ),
            Ok((
                json!({"resolvedAt":NOW}),
                json!({"messageId":"m","resolvedAt":NOW})
            ))
        );
    }
}
