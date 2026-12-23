//! Input validation and invariant candidate for edit_task.

use serde_json::{Value, json};

use crate::input::{Field, Rule, Rule::*, parse_fields};

const NULLABLE_STRING: Rule = Nullable(&String);
const DONE_WHEN_LINE: Rule = Object(
    &[
        Field("id", String, true),
        Field("what", Nonempty, true),
        Field("by", Enum(&["check", "review"]), true),
        Field("state", Enum(&["open", "met", "failed"]), true),
        Field("how", NULLABLE_STRING, true),
    ],
    false,
);
const REASON: Rule = Discriminated(
    "kind",
    &[
        (
            "decision",
            Object(
                &[
                    Field("id", String, true),
                    Field("what", Nonempty, true),
                    Field("state", Enum(&["made", "waiting"]), true),
                    Field("why", NULLABLE_STRING, true),
                ],
                false,
            ),
        ),
        (
            "assumption",
            Object(
                &[
                    Field("id", String, true),
                    Field("what", Nonempty, true),
                    Field("state", Enum(&["held", "open", "broke"]), true),
                    Field("why", NULLABLE_STRING, true),
                ],
                false,
            ),
        ),
    ],
);
const OUTCOME: Rule = Object(
    &[
        Field(
            "verdict",
            Enum(&["met", "met_with_rework", "partially_met", "not_met"]),
            true,
        ),
        Field("summary", String, false),
    ],
    false,
);
const EDIT_TASK: Rule = Object(
    &[
        Field("id", String, false),
        Field("parentTaskId", NULLABLE_STRING, false),
        Field("teamId", String, false),
        Field("ownerAgentId", NULLABLE_STRING, false),
        Field("startRun", Boolean, false),
        Field("program", String, false),
        Field("discipline", String, false),
        Field("title", Nonempty, false),
        Field("description", NULLABLE_STRING, false),
        Field("descriptionFormat", Enum(&["markdown", "html"]), false),
        Field("doneWhen", Array(&DONE_WHEN_LINE, false), false),
        Field(
            "state",
            Enum(&[
                "proposed",
                "accepted",
                "hold",
                "in_progress",
                "blocked",
                "review",
                "done",
                "killed",
            ]),
            false,
        ),
        Field(
            "position",
            Integer {
                min: 0,
                max: Some(i32::MAX as i64),
            },
            false,
        ),
        Field("reasons", Array(&REASON, false), false),
        Field("paused", Nullable(&Enum(&["hold", "stopped"])), false),
        Field("dependencies", Nullable(&Array(&String, false)), false),
        Field("outcome", OUTCOME, false),
        Field("sourceDocumentId", String, false),
        Field("appendNote", String, false),
        Field("tokensActualJson", NULLABLE_STRING, false),
        Field("version", String, false),
        Field("threadId", String, false),
        Field("workflowId", String, false),
        Field("workflowStepId", String, false),
        Field("reviewMessageId", String, false),
        Field("archived", Boolean, false),
    ],
    true,
);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    parse_fields(EDIT_TASK, input)
}

/// Build the task shape checked by invariants from a parsed edit and projected task.
pub fn candidate(prev: Option<&Value>, input: &Value, state: &str, now: &str) -> Value {
    let mut task = prev.cloned().unwrap_or_else(|| {
        let id = &input["id"];
        json!({
            "id": id,
            "parentTaskId": null,
            "teamId": "",
            "ownerAgentId": null,
            "title": "",
            "description": null,
            "descriptionFormat": "markdown",
            "doneWhen": [],
            "state": "proposed",
            "dependencies": null,
            "threadId": "",
            "notes": null,
            "createdAt": "",
            "updatedAt": "",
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
        })
    });

    for key in [
        "parentTaskId",
        "teamId",
        "ownerAgentId",
        "title",
        "description",
        "descriptionFormat",
        "doneWhen",
        "position",
        "reasons",
        "sourceDocumentId",
        "tokensActualJson",
        "paused",
        "workflowId",
        "workflowStepId",
        "reviewMessageId",
    ] {
        if let Some(value) = input.get(key) {
            task[key] = value.clone();
        }
    }
    if let Some(dependencies) = input.get("dependencies") {
        task["dependencies"] = if dependencies.is_null() {
            Value::Null
        } else {
            Value::String(dependencies.to_string())
        };
    }
    match input["archived"].as_bool() {
        Some(true) if task["archivedAt"].is_null() => task["archivedAt"] = json!(now),
        Some(false) => task["archivedAt"] = Value::Null,
        None if state != "done" => task["archivedAt"] = Value::Null,
        _ => {}
    }
    task["state"] = json!(state);
    task
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_projects_nested_objects_and_accepts_nullable_fields() {
        let parsed = parse(json!({
            "id": "",
            "parentTaskId": null,
            "ownerAgentId": null,
            "description": null,
            "paused": null,
            "dependencies": null,
            "tokensActualJson": null,
            "position": 0.0,
            "descriptionFormat": "html",
            "doneWhen": [{
                "id": "dw-1", "what": "Ships", "by": "check",
                "state": "open", "how": null, "extra": true
            }],
            "reasons": [
                {
                    "id": "r-1", "kind": "decision", "what": "Postgres",
                    "state": "made", "why": null, "extra": 1
                },
                {
                    "id": "r-2", "kind": "assumption", "what": "Stable API",
                    "state": "broke", "why": "Changed", "extra": 2
                }
            ],
            "outcome": { "verdict": "met_with_rework", "summary": "", "extra": 3 }
        }))
        .unwrap();

        assert_eq!(parsed["position"], json!(0));
        assert_eq!(
            parsed["doneWhen"],
            json!([{ "id": "dw-1", "what": "Ships", "by": "check", "state": "open", "how": null }])
        );
        assert_eq!(
            parsed["reasons"],
            json!([
                { "id": "r-1", "kind": "decision", "what": "Postgres", "state": "made", "why": null },
                { "id": "r-2", "kind": "assumption", "what": "Stable API", "state": "broke", "why": "Changed" }
            ])
        );
        assert_eq!(
            parsed["outcome"],
            json!({ "verdict": "met_with_rework", "summary": "" })
        );
    }

    #[test]
    fn parse_rejects_strict_top_level_and_field_contract_violations() {
        let issues = parse(json!({
            "title": "",
            "state": null,
            "position": -1,
            "doneWhen": [{ "id": "dw-1", "what": "", "by": "check", "state": "open" }],
            "reasons": [
                { "kind": "other" },
                { "id": "r-1", "kind": "decision", "what": "x", "state": "held", "why": null }
            ],
            "outcome": { "summary": null },
            "archived": null,
            "notes": "disallowed"
        }))
        .unwrap_err();

        let summary: Vec<_> = issues
            .iter()
            .map(|issue| (issue["path"].clone(), issue["code"].as_str().unwrap()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (json!(["title"]), "too_small"),
                (json!(["doneWhen", 0, "what"]), "too_small"),
                (json!(["doneWhen", 0, "how"]), "invalid_type"),
                (json!(["state"]), "invalid_value"),
                (json!(["position"]), "too_small"),
                (json!(["reasons", 0, "kind"]), "invalid_union"),
                (json!(["reasons", 1, "state"]), "invalid_value"),
                (json!(["outcome", "verdict"]), "invalid_value"),
                (json!(["outcome", "summary"]), "invalid_type"),
                (json!(["archived"]), "invalid_type"),
                (json!([]), "unrecognized_keys"),
            ]
        );
        assert_eq!(issues.last().unwrap()["keys"], json!(["notes"]));
    }

    #[test]
    fn candidate_applies_create_defaults_and_ignores_non_candidate_fields() {
        let input = json!({
            "id": "gen-1",
            "title": "Ship",
            "teamId": "team-1",
            "dependencies": ["d1", "d2"],
            "startRun": true,
            "program": "codex",
            "discipline": "eng",
            "outcome": { "verdict": "met", "summary": "done" },
            "appendNote": "note",
            "version": "v1",
            "threadId": "thr-ignored"
        });
        let next = candidate(None, &input, "hold", "2026-02-01T00:00:00Z");

        assert_eq!(next["id"], "gen-1");
        assert_eq!(next["state"], "hold");
        assert_eq!(next["dependencies"], "[\"d1\",\"d2\"]");
        assert_eq!(next["descriptionFormat"], "markdown");
        assert_eq!(next["threadId"], "");
        assert_eq!(next["notes"], Value::Null);
        assert_eq!(next["outcomeVerdict"], Value::Null);
        assert_eq!(next["archivedAt"], Value::Null);
        assert!(next.get("startRun").is_none());
        assert!(next.get("appendNote").is_none());
        assert!(next.get("version").is_none());

        let empty_deps = candidate(
            None,
            &json!({ "id": "gen-2", "dependencies": [] }),
            "proposed",
            "2026-02-01T00:00:00Z",
        );
        assert_eq!(empty_deps["dependencies"], "[]");
    }

    #[test]
    fn candidate_edit_preserves_prev_clears_nullables_and_resolves_archived_at() {
        let prev = candidate(
            None,
            &json!({
                "id": "t-1",
                "parentTaskId": "p-0",
                "teamId": "team-1",
                "ownerAgentId": "a-0",
                "title": "Old",
                "description": "Body",
                "paused": "hold",
                "dependencies": ["dep-0"],
                "tokensActualJson": "{\"fast\":1}",
                "archived": true
            }),
            "done",
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(prev["archivedAt"], "2026-01-01T00:00:00Z");

        // Explicit archive keeps existing timestamp; explicit nulls clear nullable fields; id stays prev.id.
        let kept = candidate(
            Some(&prev),
            &json!({
                "id": "different",
                "parentTaskId": null,
                "ownerAgentId": null,
                "description": null,
                "paused": null,
                "dependencies": null,
                "tokensActualJson": null,
                "archived": true
            }),
            "done",
            "2026-02-01T00:00:00Z",
        );
        assert_eq!(kept["id"], "t-1");
        assert_eq!(kept["archivedAt"], "2026-01-01T00:00:00Z");
        for key in [
            "parentTaskId",
            "ownerAgentId",
            "description",
            "paused",
            "dependencies",
            "tokensActualJson",
        ] {
            assert_eq!(kept[key], Value::Null, "{key}");
        }

        // Omitting archived preserves archivedAt on done, clears it on non-done.
        assert_eq!(
            candidate(Some(&prev), &json!({}), "done", "2026-02-01T00:00:00Z")["archivedAt"],
            "2026-01-01T00:00:00Z"
        );
        assert_eq!(
            candidate(Some(&prev), &json!({}), "killed", "2026-02-01T00:00:00Z")["archivedAt"],
            Value::Null
        );
        // Explicit archived: false clears even on done.
        assert_eq!(
            candidate(
                Some(&prev),
                &json!({ "archived": false }),
                "done",
                "2026-02-01T00:00:00Z"
            )["archivedAt"],
            Value::Null
        );
        // Explicit archived: true sets now even when state != done so invariants report archive_needs_done.
        let unarchived = candidate(
            Some(&prev),
            &json!({ "archived": false }),
            "in_progress",
            "2026-01-02T00:00:00Z",
        );
        assert_eq!(
            candidate(
                Some(&unarchived),
                &json!({ "archived": true }),
                "in_progress",
                "2026-02-01T00:00:00Z"
            )["archivedAt"],
            "2026-02-01T00:00:00Z"
        );
    }
}
