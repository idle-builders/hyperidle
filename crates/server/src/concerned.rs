use std::collections::HashSet;

use crate::changes::Change;
use serde_json::Value;

/// Selects candidate recipients using caller-resolved thread members and task starter.
/// The caller checks recipient eligibility, access, and subscriptions.
pub fn recipients<'a>(
    change: &'a Change,
    members: &'a [String],
    started_by: Option<&'a str>,
) -> Vec<(&'static str, &'a str)> {
    let actor = change.actor.as_str();
    let after = &change.after;
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |reason, id| {
        if actor != id && seen.insert(id) {
            recipients.push((reason, id));
        }
    };

    let before = change.before.as_ref();
    match (change.object, change.kind) {
        ("thread", "message") if before.is_none_or(Value::is_null) => {
            let payload = &after["payload"];
            match after["type"].as_str() {
                Some("review") => {
                    if let Some(reviewer) = payload["reviewer"].as_str() {
                        add("review.raised_for_me", reviewer);
                    } else {
                        for member in members {
                            add("review.raised_for_me", member.as_str());
                        }
                    }
                }
                Some("huddle") => {
                    for member in members {
                        add("mention.of_me", member.as_str());
                    }
                }
                Some("plain") => {
                    if let Some(refs) = payload["refs"].as_array() {
                        for reference in refs {
                            if reference["kind"].as_str() == Some("mention")
                                && let Some(id) = reference["identityId"].as_str()
                            {
                                add("mention.of_me", id);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        ("task", "changed") => {
            let state = after["state"].as_str();
            if matches!(state, Some("done" | "blocked"))
                && before.and_then(|before| before["state"].as_str()) != state
                && let Some(starter) = started_by.filter(|id| !id.is_empty())
            {
                add("started.done_or_stuck", starter);
            }
        }
        _ => {}
    }

    recipients
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(object: &'static str, kind: &'static str, after: Value) -> Change {
        Change {
            id: "change".into(),
            object,
            object_id: "object".into(),
            kind,
            actor: "actor".into(),
            before: None,
            after,
            at: "2025".into(),
        }
    }

    #[test]
    fn review_uses_named_reviewer_or_ordered_members() {
        let members = ["actor", "b", "a", "b"].map(String::from);
        let after = json!({"type":"review","payload":{"reviewer":"outside"}});
        let mut change = change("thread", "message", after);
        assert_eq!(
            recipients(&change, &members, None),
            vec![("review.raised_for_me", "outside")]
        );
        change.after["payload"]["reviewer"] = json!("actor");
        assert!(recipients(&change, &members, None).is_empty());
        change.after["payload"]["reviewer"] = json!(null);
        assert_eq!(
            recipients(&change, &members, None),
            vec![("review.raised_for_me", "b"), ("review.raised_for_me", "a")]
        );
        change.before = Some(json!({}));
        assert!(recipients(&change, &members, None).is_empty());
    }

    #[test]
    fn huddles_and_mentions_skip_self_and_duplicates() {
        let members = ["actor", "b", "a", "b"].map(String::from);
        let mut change = change("thread", "message", json!({"type":"huddle"}));
        assert_eq!(
            recipients(&change, &members, None),
            vec![("mention.of_me", "b"), ("mention.of_me", "a")]
        );
        change.after = json!({"type":"plain","payload":{"refs":[null,
            {"kind":"link","identityId":"ignored"},{"kind":"mention","identityId":42},
            {"kind":"mention","identityId":"actor"},{"kind":"mention","identityId":"a"},
            {"kind":"mention","identityId":"outside"},{"kind":"mention","identityId":"a"}]}});
        assert_eq!(
            recipients(&change, &members, None),
            vec![("mention.of_me", "a"), ("mention.of_me", "outside")]
        );
        change.before = Some(json!({}));
        assert!(recipients(&change, &members, None).is_empty());
    }

    #[test]
    fn only_task_changes_entering_done_or_blocked_notify_the_starter() {
        for state in ["done", "blocked"] {
            let mut change = change("task", "changed", json!({"state":state}));
            change.before = Some(json!({"state":"active"}));
            assert_eq!(
                recipients(&change, &[], Some("starter")),
                vec![("started.done_or_stuck", "starter")]
            );
            for starter in [None, Some("actor"), Some("")] {
                assert!(recipients(&change, &[], starter).is_empty());
            }
            change.before = Some(json!({"state":state}));
            assert!(recipients(&change, &[], Some("starter")).is_empty());
            change.before = None;
            change.kind = "created";
            assert!(recipients(&change, &[], Some("starter")).is_empty());
        }
    }
}
