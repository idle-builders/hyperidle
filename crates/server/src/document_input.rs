use crate::input::{Field, Rule, Rule::*, validate};
use serde_json::{Value, json};
const PARENT: &[Field] = &[
    Field(
        "kind",
        Enum(&["document", "task", "thread", "agent", "workflow"]),
        true,
    ),
    Field("id", Nonempty, false),
    Field("ids", Array(&Nonempty, true), false),
];
const SESSION: &[Field] = &[
    Field("about", String, true),
    Field("teamId", Nonempty, false),
    Field("people", Array(&String, false), false),
];
const SEARCH: Rule = Object(
    &[
        Field("ids", Array(&String, false), false),
        Field("text", Nonempty, false),
        Field("inTree", Boolean, false),
        Field("parent", Object(PARENT, false), false),
        Field(
            "slot",
            Enum(&["ordinary", "skill", "rule", "agent_file", "prompt"]),
            false,
        ),
        Field(
            "status",
            Enum(&["proposed", "active", "stale", "archived"]),
            false,
        ),
        Field("scopeKind", Enum(&["factory", "team", "user"]), false),
        Field("discipline", Nonempty, false),
        Field("as", Enum(&["memory", "artifact", "document"]), false),
        Field("unusedSince", Nonempty, false),
        Field("sort", Enum(&["least_used", "most_read"]), false),
        Field(
            "limit",
            Integer {
                min: 1,
                max: Some(500),
            },
            false,
        ),
        Field("offset", Integer { min: 0, max: None }, false),
        Field("forSession", Object(SESSION, true), false),
    ],
    true,
);

pub fn parse(mut input: Value) -> Result<Value, Vec<Value>> {
    let mut issues = Vec::new();
    validate(SEARCH, Some(&input), &mut Vec::new(), &mut issues);
    if !issues.is_empty() {
        return Err(issues);
    }
    if let Some(parent) = input.get_mut("parent").and_then(Value::as_object_mut) {
        parent.retain(|key, _| PARENT.iter().any(|field| field.0 == key));
    }
    Ok(input)
}

pub fn problems(input: &Value) -> Vec<Value> {
    let mut problems = Vec::new();
    if let Some(parent) = input.get("parent") {
        if parent.get("id").is_some() == parent.get("ids").is_some() {
            problems.push(json!({
                "code": "parent_needs_id",
                "message": "Name exactly one of id or ids for a parent filter.",
                "path": "parent"
            }));
        }
        if input["inTree"] == true {
            problems.push(json!({
                "code": "two_shapes",
                "message": "Give either inTree or a parent, not both.",
                "path": "inTree"
            }));
        }
    } else if input["as"] == "artifact" {
        problems.push(json!({
            "code": "artifact_search_needs_parent",
            "message": "Say which task or conversation's artifacts you want.",
            "path": "parent"
        }));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_parent_fields_and_checks_query_shapes_in_order() {
        for input in [
            json!({"as":"artifact","parent":{"kind":"task"}}),
            json!({"parent":{"kind":"thread"}}),
            json!({"parent":{"kind":"task","id":"t1","ids":["t1","t2"]}}),
        ] {
            assert_eq!(problems(&input)[0]["code"], "parent_needs_id", "{input}");
        }
        for input in [
            json!({"as":"artifact","parent":{"kind":"task","id":"t1"}}),
            json!({"parent":{"kind":"task","id":"t1"}}),
            json!({"parent":{"kind":"task","ids":["t1"]}}),
            json!({"inTree":true}),
        ] {
            assert!(problems(&input).is_empty(), "{input}");
        }
        let parsed = parse(json!({
            "parent": {"kind": "thread", "extra": true},
            "inTree": true,
            "forSession": {"about": "", "people": [""]}
        }))
        .unwrap();
        assert_eq!(parsed["parent"], json!({"kind": "thread"}));
        let problems = problems(&parsed);
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0]["code"], "parent_needs_id");
        assert_eq!(problems[1]["code"], "two_shapes");
    }

    #[test]
    fn reports_fractional_limits_and_strict_session_issues() {
        let issues = parse(json!({"limit": 500.5, "forSession": {"extra": true}})).unwrap_err();
        assert_eq!(
            issues,
            [
                json!({"code": "invalid_type", "expected": "int", "format": "safeint",
                "path": ["limit"], "message": "Invalid input: expected int, received number"}),
                json!({"code": "invalid_type", "expected": "string", "path": ["forSession", "about"],
                "message": "Invalid input: expected string, received undefined"}),
                json!({"code": "unrecognized_keys", "keys": ["extra"], "path": ["forSession"],
                "message": "Unrecognized key: \"extra\""}),
            ]
        );
    }
}

pub fn edit(mut input: Value) -> Result<Value, Vec<Value>> {
    const EDIT: Rule = Object(
        &[
            Field("id", Nonempty, false),
            Field("title", Nonempty, false),
            Field("body", String, false),
            Field("format", Enum(&["markdown", "html"]), false),
            Field(
                "status",
                Enum(&["proposed", "active", "stale", "archived"]),
                false,
            ),
            Field("as", Enum(&["memory", "artifact", "document"]), false),
            Field(
                "slot",
                Enum(&["ordinary", "skill", "rule", "agent_file", "prompt"]),
                false,
            ),
            Field("scopeKind", Enum(&["factory", "team", "user"]), false),
            Field("scopeId", Nullable(&String), false),
            Field("discipline", Nullable(&String), false),
            Field("icon", Nullable(&TextLimit(16, true)), false),
            Field(
                "parent",
                Nullable(&Object(
                    &[
                        Field(
                            "kind",
                            Enum(&["document", "task", "thread", "agent", "workflow"]),
                            true,
                        ),
                        Field("id", Nonempty, true),
                    ],
                    false,
                )),
                false,
            ),
            Field("position", Integer { min: 0, max: None }, false),
            Field("version", Positive, false),
        ],
        true,
    );
    let mut issues = vec![];
    validate(EDIT, Some(&input), &mut vec![], &mut issues);
    if !issues.is_empty() {
        return Err(issues);
    }
    if let Some(p) = input.get_mut("parent").and_then(Value::as_object_mut) {
        p.retain(|k, _| k == "id" || k == "kind");
    }
    Ok(input)
}
