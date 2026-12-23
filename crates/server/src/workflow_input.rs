use crate::input::{Field, Rule, Rule::*, parse_fields};
use serde_json::Value;

const WHO: Rule = Discriminated(
    "type",
    &[
        (
            "program",
            Object(
                &[
                    Field("type", Enum(&["program"]), true),
                    Field("program", Nonempty, true),
                ],
                true,
            ),
        ),
        (
            "agent",
            Object(
                &[
                    Field("type", Enum(&["agent"]), true),
                    Field("agentId", Nonempty, true),
                ],
                true,
            ),
        ),
        (
            "person",
            Object(
                &[
                    Field("type", Enum(&["person"]), true),
                    Field("userId", Nonempty, true),
                ],
                true,
            ),
        ),
    ],
);

const EVENTS: Rule = Enum(&[
    "task.created",
    "task.changed",
    "thread.created",
    "thread.message",
    "thread.changed",
    "document.created",
    "document.changed",
    "user.created",
    "user.changed",
]);

const TASK_STATES: Rule = Enum(&[
    "proposed",
    "accepted",
    "hold",
    "in_progress",
    "blocked",
    "review",
    "done",
    "killed",
]);

const FILTER: Rule = Object(
    &[
        Field("objectId", Nonempty, false),
        Field("state", TASK_STATES, false),
        Field("step", Nonempty, false),
    ],
    true,
);

const STEP: Rule = Object(
    &[
        Field("id", Nonempty, false),
        Field("who", WHO, true),
        Field("event", EVENTS, false),
        Field("filter", FILTER, false),
        Field("schedule", Nonempty, false),
        Field("prompt", String, false),
    ],
    true,
);

const STEPS: Rule = List(&STEP, 1, 20);

const ADD: Rule = Object(
    &[
        Field("teamId", Nonempty, true),
        Field("name", Nonempty, true),
        Field("paused", Boolean, false),
        Field("steps", STEPS, true),
    ],
    true,
);

const CHANGE: Rule = Object(
    &[
        Field("id", Nonempty, true),
        Field("name", Nonempty, false),
        Field("paused", Boolean, false),
        Field("steps", STEPS, false),
    ],
    true,
);

const EDIT: Rule = Object(
    &[
        Field("add", Array(&ADD, false), false),
        Field("change", Array(&CHANGE, false), false),
        Field("remove", Array(&Nonempty, false), false),
        Field("run", Array(&Nonempty, false), false),
    ],
    true,
);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    parse_fields(EDIT, input)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::{Value, json};

    #[test]
    fn accepts_valid_workflow_edits_across_all_variants() {
        let valid_step = json!({"who": {"type": "program", "program": "claude"}});
        let max_steps: Vec<Value> = (0..20).map(|_| valid_step.clone()).collect();
        for input in [
            json!({}),
            json!({"add": [], "change": [], "remove": [], "run": []}),
            json!({
                "add": [{
                    "teamId": "t1",
                    "name": "Ship",
                    "paused": true,
                    "steps": [
                        {"id": "s1", "who": {"type": "program", "program": "claude"}, "schedule": "0 9 * * *", "prompt": ""},
                        {"who": {"type": "agent", "agentId": "a1"}, "event": "task.created", "filter": {"objectId": "o1", "state": "proposed"}, "prompt": "go"},
                        {"id": "s3", "who": {"type": "person", "userId": "u1"}, "event": "task.changed", "filter": {"step": "s1", "state": "done"}}
                    ]
                }, {
                    "teamId": "t1",
                    "name": "Max",
                    "steps": max_steps
                }],
                "change": [
                    {"id": "w1"},
                    {"id": "w2", "name": "Renamed", "paused": false, "steps": [
                        {"who": {"type": "program", "program": "codex"}, "event": "user.changed", "filter": {}}
                    ]}
                ],
                "remove": ["w3"],
                "run": ["s1"]
            }),
        ] {
            assert_eq!(parse(input.clone()), Ok(input));
        }
    }

    #[test]
    fn rejects_invalid_who_bounds_strict_keys_and_field_types() {
        let valid_step = json!({"who": {"type": "program", "program": "claude"}});
        // Oversized steps short-circuit before validating elements (Zod 4 capSize).
        let oversized = parse(json!({
            "add": [{"teamId": "t", "name": "n", "steps": vec![json!({}); 21]}]
        }))
        .unwrap_err();
        assert_eq!(
            oversized,
            vec![json!({
                "origin": "array",
                "code": "too_big",
                "maximum": 20,
                "inclusive": true,
                "path": ["add", 0, "steps"],
                "message": "Too big: expected array to have <=20 items"
            })]
        );

        let issues = parse(json!({
            "add": [
                {"teamId": "", "name": "n", "paused": null, "steps": []},
                {"teamId": "t", "name": "n", "extraA": 1, "steps": [
                    {"who": {"type": "bot"}},
                    {"who": {"type": "program", "program": "", "extraW": 1}, "event": "bad", "filter": {"objectId": "", "state": "bad", "step": "", "extraF": 1}, "schedule": "", "prompt": 1, "id": "", "extraS": 1}
                ]}
            ],
            "change": [{"id": "", "steps": []}],
            "remove": [""],
            "run": [1],
            "extraTop": true
        }))
        .unwrap_err();
        let summary: Vec<(&str, &Value)> = issues
            .iter()
            .map(|i| (i["code"].as_str().unwrap(), &i["path"]))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("too_small", &json!(["add", 0, "teamId"])),
                ("invalid_type", &json!(["add", 0, "paused"])),
                ("too_small", &json!(["add", 0, "steps"])),
                (
                    "invalid_union",
                    &json!(["add", 1, "steps", 0, "who", "type"])
                ),
                ("too_small", &json!(["add", 1, "steps", 1, "id"])),
                (
                    "too_small",
                    &json!(["add", 1, "steps", 1, "who", "program"])
                ),
                ("unrecognized_keys", &json!(["add", 1, "steps", 1, "who"])),
                ("invalid_value", &json!(["add", 1, "steps", 1, "event"])),
                (
                    "too_small",
                    &json!(["add", 1, "steps", 1, "filter", "objectId"])
                ),
                (
                    "invalid_value",
                    &json!(["add", 1, "steps", 1, "filter", "state"])
                ),
                (
                    "too_small",
                    &json!(["add", 1, "steps", 1, "filter", "step"])
                ),
                (
                    "unrecognized_keys",
                    &json!(["add", 1, "steps", 1, "filter"])
                ),
                ("too_small", &json!(["add", 1, "steps", 1, "schedule"])),
                ("invalid_type", &json!(["add", 1, "steps", 1, "prompt"])),
                ("unrecognized_keys", &json!(["add", 1, "steps", 1])),
                ("unrecognized_keys", &json!(["add", 1])),
                ("too_small", &json!(["change", 0, "id"])),
                ("too_small", &json!(["change", 0, "steps"])),
                ("too_small", &json!(["remove", 0])),
                ("invalid_type", &json!(["run", 0])),
                ("unrecognized_keys", &json!([])),
            ]
        );
        assert_eq!(
            issues[3],
            json!({
                "code": "invalid_union",
                "errors": [],
                "note": "No matching discriminator",
                "discriminator": "type",
                "options": ["program", "agent", "person"],
                "path": ["add", 1, "steps", 0, "who", "type"],
                "message": "Invalid discriminator value. Expected 'program' | 'agent' | 'person'"
            })
        );
        assert_eq!(
            parse(json!({"change": [{"id": "w", "steps": vec![valid_step; 21]}]})).unwrap_err()[0]
                ["code"],
            "too_big"
        );
    }
}
