use std::collections::HashSet;

use hyperidle_domain::transitions::TaskState;
use serde_json::{Value, json};

fn task_state(name: &str) -> Option<TaskState> {
    use TaskState::*;

    match name {
        "proposed" => Some(Proposed),
        "accepted" => Some(Accepted),
        "hold" => Some(Hold),
        "in_progress" => Some(InProgress),
        "blocked" => Some(Blocked),
        "review" => Some(Review),
        "done" => Some(Done),
        "killed" => Some(Killed),
        _ => None,
    }
}

fn js_whitespace(c: char) -> bool {
    // JavaScript trim includes BOM and excludes NEL.
    (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}'
}

/// Check task invariants on a JSON task with the domain model's field types.
pub fn problems(next: &Value, prev: Option<&Value>) -> Vec<Value> {
    let mut problems = Vec::new();
    let mut push = |code: &str, message: &str, path: &str| {
        problems.push(json!({ "code": code, "message": message, "path": path }));
    };

    let state = next["state"].as_str().unwrap_or("undefined");
    let prev_state = prev.and_then(|task| task["state"].as_str());
    let paused = next.get("paused");

    if next["title"]
        .as_str()
        .unwrap_or_default()
        .trim_matches(js_whitespace)
        .is_empty()
    {
        push("title_required", "A task needs a title.", "title");
    }
    if prev.is_none() && next["teamId"].as_str().unwrap_or_default().is_empty() {
        push(
            "team_required",
            "A new task needs a team, or a parent to inherit one from.",
            "teamId",
        );
    }
    if prev.is_some_and(|task| task.get("paused") != paused) && matches!(state, "done" | "killed") {
        push(
            "paused_closed",
            "A finished task cannot be put on hold or stopped.",
            "paused",
        );
    }
    if next.get("archivedAt") != Some(&Value::Null) && state != "done" {
        push(
            "archive_needs_done",
            "Only a done task can be archived.",
            "archived",
        );
    }
    if paused != Some(&Value::Null) && state == "accepted" && prev_state != Some("accepted") {
        let message = if paused.and_then(Value::as_str) == Some("hold") {
            "The task is on hold."
        } else {
            "The task is stopped; start it again first."
        };
        push("paused", message, "state");
    }
    if let Some(from) = prev_state
        && from != state
        && !task_state(from)
            .zip(task_state(state))
            .is_some_and(|(from, to)| from.can_transition_to(to))
    {
        push(
            "invalid_transition",
            &format!("A task cannot move from \"{from}\" to \"{state}\"."),
            "state",
        );
    }

    let mut done_when_ids = HashSet::new();
    for line in next["doneWhen"].as_array().into_iter().flatten() {
        let id = line["id"].as_str().unwrap_or("undefined");
        if !done_when_ids.insert(id) {
            push(
                "done_when_duplicate_id",
                &format!("Duplicate id \"{id}\" in doneWhen."),
                "doneWhen",
            );
        }
    }

    let mut reason_ids = HashSet::new();
    for reason in next["reasons"].as_array().into_iter().flatten() {
        let id = reason["id"].as_str().unwrap_or("undefined");
        if !reason_ids.insert(id) {
            push(
                "reasons_duplicate_id",
                &format!("Duplicate id \"{id}\" in reasons."),
                "reasons",
            );
        }

        let state = reason["state"].as_str().unwrap_or("undefined");
        let (kind, valid_states): (&str, &[&str]) = if reason["kind"] == "decision" {
            ("Decision", &["made", "waiting"])
        } else {
            ("Assumption", &["held", "open", "broke"])
        };
        if !valid_states.contains(&state) {
            push(
                "reason_state_mismatch",
                &format!("{kind} reason \"{id}\" has invalid state \"{state}\"."),
                "reasons",
            );
        }
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(overrides: Value) -> Value {
        let mut base = json!({
            "id": "t-1",
            "parentTaskId": null,
            "teamId": "team-1",
            "ownerAgentId": null,
            "title": "Do the thing",
            "description": null,
            "descriptionFormat": "markdown",
            "doneWhen": [],
            "state": "in_progress",
            "dependencies": null,
            "threadId": "thr-1",
            "notes": null,
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z",
            "outcomeVerdict": null,
            "outcomeSummary": null,
            "outcomeRecordedAt": null,
            "outcomeRecordedBy": null,
            "tokensActualJson": null,
            "sourceDocumentId": null,
            "completedAt": null,
            "position": 0,
            "reasons": [],
            "paused": null,
            "startedBy": null,
            "workflowId": null,
            "workflowStepId": null,
            "reviewMessageId": null,
            "archivedAt": null,
            "need": null,
        });
        for (key, value) in overrides.as_object().unwrap() {
            base[key] = value.clone();
        }
        base
    }

    #[test]
    fn reports_combined_invariants_in_typescript_order() {
        let valid = task(json!({
            "doneWhen":[{"id":"dw-1","by":"check"},{"id":"dw-2","by":"review"}],
            "reasons":[{"id":"r-1","kind":"decision","state":"made"},{"id":"r-2","kind":"assumption","state":"held"}]
        }));
        assert!(problems(&valid, None).is_empty());
        let archived = task(json!({"archivedAt":"2026-01-02T00:00:00.000Z"}));
        let errors = problems(&archived, Some(&task(json!({}))));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["code"], "archive_needs_done");
        let prev = task(json!({ "state": "done", "paused": null }));
        let next = task(json!({
            "title": "\u{feff}\u{00a0} ",
            "state": "accepted",
            "paused": "stopped",
            "archivedAt": "2026-01-02T00:00:00Z",
            "doneWhen": [
                { "id": "dw-1", "what": "A", "by": "check", "state": "open", "how": null },
                { "id": "dw-1", "what": "B", "by": "review", "state": "met", "how": null }
            ],
            "reasons": [
                { "id": "r-1", "kind": "decision", "what": "A", "state": "held", "why": null },
                { "id": "r-1", "kind": "assumption", "what": "B", "state": "made", "why": null }
            ]
        }));

        assert_eq!(
            problems(&next, Some(&prev)),
            vec![
                json!({ "code": "title_required", "message": "A task needs a title.", "path": "title" }),
                json!({ "code": "archive_needs_done", "message": "Only a done task can be archived.", "path": "archived" }),
                json!({ "code": "paused", "message": "The task is stopped; start it again first.", "path": "state" }),
                json!({ "code": "invalid_transition", "message": "A task cannot move from \"done\" to \"accepted\".", "path": "state" }),
                json!({ "code": "done_when_duplicate_id", "message": "Duplicate id \"dw-1\" in doneWhen.", "path": "doneWhen" }),
                json!({ "code": "reason_state_mismatch", "message": "Decision reason \"r-1\" has invalid state \"held\".", "path": "reasons" }),
                json!({ "code": "reasons_duplicate_id", "message": "Duplicate id \"r-1\" in reasons.", "path": "reasons" }),
                json!({ "code": "reason_state_mismatch", "message": "Assumption reason \"r-1\" has invalid state \"made\".", "path": "reasons" }),
            ]
        );
    }

    #[test]
    fn checks_trim_team_pause_archive_and_transition_boundaries() {
        // NEL is not JavaScript trim whitespace; empty teamId only fails on create.
        assert!(problems(&task(json!({ "title": "\u{0085}" })), None).is_empty());
        assert_eq!(
            problems(&task(json!({ "teamId": "" })), None),
            vec![json!({
                "code": "team_required",
                "message": "A new task needs a team, or a parent to inherit one from.",
                "path": "teamId"
            })]
        );
        assert!(problems(&task(json!({ "teamId": "" })), Some(&task(json!({})))).is_empty());

        // paused_closed fires only when paused changes on an existing task in done/killed.
        let paused_in_progress = task(json!({ "state": "in_progress", "paused": "hold" }));
        assert!(
            problems(
                &task(json!({ "state": "done", "paused": "hold" })),
                Some(&paused_in_progress)
            )
            .is_empty()
        );
        assert!(problems(&task(json!({ "state": "done", "paused": "hold" })), None).is_empty());
        assert_eq!(
            problems(
                &task(json!({ "state": "killed", "paused": null })),
                Some(&paused_in_progress)
            ),
            vec![json!({
                "code": "paused_closed",
                "message": "A finished task cannot be put on hold or stopped.",
                "path": "paused"
            })]
        );

        // Accepting a held task fails on entry, succeeds if already accepted.
        assert_eq!(
            problems(
                &task(json!({ "state": "accepted", "paused": "hold" })),
                None
            ),
            vec![json!({
                "code": "paused",
                "message": "The task is on hold.",
                "path": "state"
            })]
        );
        let accepted_hold = task(json!({ "state": "accepted", "paused": "hold" }));
        assert!(problems(&accepted_hold, Some(&accepted_hold)).is_empty());

        // Archiving a done task is allowed; self-transitions on terminal states are allowed.
        let done = task(json!({ "state": "done" }));
        assert!(
            problems(
                &task(json!({ "state": "done", "archivedAt": "2026-01-02T00:00:00Z" })),
                Some(&done)
            )
            .is_empty()
        );

        // All 64 state pairs follow TaskState::can_transition_to (plus self-edits).
        let states = [
            "proposed",
            "accepted",
            "hold",
            "in_progress",
            "blocked",
            "review",
            "done",
            "killed",
        ];
        for from in states {
            for to in states {
                let allowed = from == to
                    || task_state(from)
                        .zip(task_state(to))
                        .is_some_and(|(a, b)| a.can_transition_to(b));
                let probs = problems(
                    &task(json!({ "state": to })),
                    Some(&task(json!({ "state": from }))),
                );
                assert_eq!(probs.is_empty(), allowed, "{from} -> {to}: {probs:?}");
            }
        }
    }
}
