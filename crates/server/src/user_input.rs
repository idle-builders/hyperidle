//! JSON input validation for edit_user, matching EditUserInputSchema.
use serde_json::{Value, json};

#[derive(Clone, Copy)]
enum Rule {
    String,
    Nonempty,
    NullableString,
    Boolean,
    Enum(&'static [&'static str]),
    Literal(&'static str),
    Object(&'static [Field]),
    Array(&'static Rule),
    Seen,
}

use Rule::*;

struct Field(&'static str, Rule, bool);

const EVENTS: &[&str] = &[
    "task.created",
    "task.changed",
    "thread.created",
    "thread.message",
    "thread.changed",
    "document.created",
    "document.changed",
    "user.created",
    "user.changed",
    "review.raised_for_me",
    "mention.of_me",
    "started.done_or_stuck",
    "followed.changed",
];

const IDS: Rule = Array(&Nonempty);
const EDGE: Rule = Object(&[
    Field("mechanism", Enum(&["direct", "discipline", "team"]), true),
    Field("target", Nonempty, true),
]);
const ADD_FOLLOW: Rule = Object(&[
    Field("event", Enum(EVENTS), false),
    Field("objectId", Nonempty, false),
    Field("paused", Boolean, false),
]);
const CHANGE_FOLLOW: Rule = Object(&[Field("id", Nonempty, true), Field("paused", Boolean, false)]);
const EDIT_USER: Rule = Object(&[
    Field("id", Nonempty, false),
    Field("kind", Enum(&["human", "ai"]), false),
    Field("name", String, false),
    Field("role", String, false),
    Field("discipline", NullableString, false),
    Field("what", NullableString, false),
    Field("avatarUrl", NullableString, false),
    Field(
        "status",
        Enum(&["active", "idle", "inactive", "retired"]),
        false,
    ),
    Field("health", NullableString, false),
    Field("teams", IDS, false),
    Field("ownerUserId", Nonempty, false),
    Field("agentCategory", Enum(&["team", "individual"]), false),
    Field("run", Boolean, false),
    Field("identity", NullableString, false),
    Field(
        "edges",
        Object(&[
            Field("add", Array(&EDGE), false),
            Field("remove", IDS, false),
        ]),
        false,
    ),
    Field(
        "follows",
        Object(&[
            Field("add", Array(&ADD_FOLLOW), false),
            Field("change", Array(&CHANGE_FOLLOW), false),
            Field("remove", IDS, false),
        ]),
        false,
    ),
    Field(
        "inbox",
        Object(&[Field("seen", Seen, false), Field("read", IDS, false)]),
        false,
    ),
    Field("key", Literal("new"), false),
    Field("defaultRunnerFor", Nonempty, false),
]);

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    let mut issues = Vec::new();
    validate(EDIT_USER, Some(&input), &mut Vec::new(), &mut issues);
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(issues)
    }
}

fn invalid_type(expected: &str, input: Option<&Value>, path: &[Value]) -> Value {
    let received = match input {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    };
    json!({
        "expected": expected, "code": "invalid_type", "path": path,
        "message": format!("Invalid input: expected {expected}, received {received}")
    })
}

fn literal_issue(expected: &str, path: &[Value]) -> Value {
    json!({
        "code": "invalid_value", "values": [expected], "path": path,
        "message": format!("Invalid input: expected {expected:?}")
    })
}

fn validate(rule: Rule, input: Option<&Value>, path: &mut Vec<Value>, issues: &mut Vec<Value>) {
    match rule {
        NullableString if input == Some(&Value::Null) => {}
        String | Nonempty | NullableString => match input.and_then(Value::as_str) {
            None => issues.push(invalid_type("string", input, path)),
            Some("") if matches!(rule, Nonempty) => issues.push(json!({
                "origin": "string", "code": "too_small", "minimum": 1, "inclusive": true,
                "path": path, "message": "Too small: expected string to have >=1 characters"
            })),
            _ => {}
        },
        Boolean => {
            if input.and_then(Value::as_bool).is_none() {
                issues.push(invalid_type("boolean", input, path));
            }
        }
        Enum(values) => {
            if !input
                .and_then(Value::as_str)
                .is_some_and(|value| values.contains(&value))
            {
                let options = values
                    .iter()
                    .map(|value| format!("{value:?}"))
                    .collect::<Vec<_>>()
                    .join("|");
                issues.push(json!({
                    "code": "invalid_value", "values": values, "path": path,
                    "message": format!("Invalid option: expected one of {options}")
                }));
            }
        }
        Literal(expected) => {
            if input.and_then(Value::as_str) != Some(expected) {
                issues.push(literal_issue(expected, path));
            }
        }
        Object(fields) => {
            let Some(object) = input.and_then(Value::as_object) else {
                issues.push(invalid_type("object", input, path));
                return;
            };
            for &Field(key, rule, required) in fields {
                let value = object.get(key);
                if required || value.is_some() {
                    path.push(json!(key));
                    validate(rule, value, path, issues);
                    path.pop();
                }
            }
            let mut keys: Vec<_> = object
                .keys()
                .filter(|key| !fields.iter().any(|field| field.0 == key.as_str()))
                .collect();
            // JavaScript enumerates array-index keys first, in numeric order.
            keys.sort_by_key(|key| {
                key.parse::<u32>()
                    .ok()
                    .filter(|index| index.to_string() == **key)
                    .unwrap_or(u32::MAX)
            });
            if !keys.is_empty() {
                let names = keys
                    .iter()
                    .map(|key| format!("\"{key}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if keys.len() == 1 { "" } else { "s" };
                issues.push(json!({
                    "code": "unrecognized_keys", "keys": keys, "path": path,
                    "message": format!("Unrecognized key{suffix}: {names}")
                }));
            }
        }
        Array(item) => {
            let Some(array) = input.and_then(Value::as_array) else {
                issues.push(invalid_type("array", input, path));
                return;
            };
            for (index, value) in array.iter().enumerate() {
                path.push(json!(index));
                validate(*item, Some(value), path, issues);
                path.pop();
            }
        }
        Seen => {
            if input.and_then(Value::as_str) == Some("all") {
                return;
            }
            let mut array_issues = Vec::new();
            validate(IDS, input, &mut Vec::new(), &mut array_issues);
            // Zod surfaces the array branch directly when only its length checks fail.
            if array_issues
                .iter()
                .any(|issue| issue["code"] == "invalid_type")
            {
                issues.push(json!({
                    "code": "invalid_union", "errors": [[literal_issue("all", &[])], array_issues],
                    "path": path, "message": "Invalid input"
                }));
            } else {
                issues.extend(array_issues.into_iter().map(|mut issue| {
                    let mut full_path = path.clone();
                    full_path.append(issue["path"].as_array_mut().expect("issue has a path"));
                    issue["path"] = json!(full_path);
                    issue
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::{Value, json};

    #[test]
    fn accepts_empty_and_preserves_input_without_injecting_defaults() {
        for input in [
            json!({}),
            json!({
                "edges": {},
                "follows": { "add": [{}], "change": [{ "id": "f1" }] },
                "inbox": {}
            }),
            json!({
                "id": "u1",
                "kind": "ai",
                "name": "",
                "role": "",
                "discipline": null,
                "what": "",
                "avatarUrl": null,
                "status": "retired",
                "health": null,
                "teams": ["Core"],
                "ownerUserId": "u0",
                "agentCategory": "team",
                "run": false,
                "identity": null,
                "edges": {
                    "add": [
                        { "mechanism": "direct", "target": "u0" },
                        { "mechanism": "discipline", "target": "eng" },
                        { "mechanism": "team", "target": "t1" }
                    ],
                    "remove": ["e1"]
                },
                "follows": {
                    "add": [
                        { "event": "task.created" },
                        { "event": "task.changed", "objectId": "t1", "paused": true },
                        { "event": "thread.created" },
                        { "event": "thread.message" },
                        { "event": "thread.changed" },
                        { "event": "document.created" },
                        { "event": "document.changed" },
                        { "event": "user.created" },
                        { "event": "user.changed" },
                        { "event": "review.raised_for_me" },
                        { "event": "mention.of_me" },
                        { "event": "started.done_or_stuck" },
                        { "event": "followed.changed", "paused": false }
                    ],
                    "change": [{ "id": "f1" }, { "id": "f2", "paused": true }],
                    "remove": ["f3"]
                },
                "inbox": { "seen": "all", "read": ["i1"] },
                "key": "new",
                "defaultRunnerFor": "t1"
            }),
        ] {
            assert_eq!(parse(input.clone()), Ok(input));
        }
    }

    #[test]
    fn rejects_nested_invalid_paths_and_strict_keys() {
        assert_eq!(
            parse(json!(null)).unwrap_err(),
            vec![json!({
                "expected": "object",
                "code": "invalid_type",
                "path": [],
                "message": "Invalid input: expected object, received null"
            })]
        );

        let issues = parse(json!({
            "id": "",
            "name": null,
            "discipline": 1,
            "teams": ["ok", "", 2],
            "edges": {
                "add": [
                    {},
                    { "mechanism": "bad", "target": "", "extra": 1 }
                ],
                "remove": [""],
                "bogus": true
            },
            "follows": {
                "add": [{ "event": "bad", "objectId": "", "paused": "no", "x": 1 }],
                "change": [{}, { "id": "", "paused": 0, "y": 1 }],
                "remove": [""],
                "z": 1
            },
            "inbox": { "read": [""], "extra": 1 },
            "key": "old",
            "defaultRunnerFor": "",
            "10": 1,
            "2": 1,
            "01": 1,
            "a": 1
        }))
        .unwrap_err();

        let summary: Vec<(&str, &Value)> = issues
            .iter()
            .map(|issue| (issue["code"].as_str().unwrap(), &issue["path"]))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("too_small", &json!(["id"])),
                ("invalid_type", &json!(["name"])),
                ("invalid_type", &json!(["discipline"])),
                ("too_small", &json!(["teams", 1])),
                ("invalid_type", &json!(["teams", 2])),
                ("invalid_value", &json!(["edges", "add", 0, "mechanism"])),
                ("invalid_type", &json!(["edges", "add", 0, "target"])),
                ("invalid_value", &json!(["edges", "add", 1, "mechanism"])),
                ("too_small", &json!(["edges", "add", 1, "target"])),
                ("unrecognized_keys", &json!(["edges", "add", 1])),
                ("too_small", &json!(["edges", "remove", 0])),
                ("unrecognized_keys", &json!(["edges"])),
                ("invalid_value", &json!(["follows", "add", 0, "event"])),
                ("too_small", &json!(["follows", "add", 0, "objectId"])),
                ("invalid_type", &json!(["follows", "add", 0, "paused"])),
                ("unrecognized_keys", &json!(["follows", "add", 0])),
                ("invalid_type", &json!(["follows", "change", 0, "id"])),
                ("too_small", &json!(["follows", "change", 1, "id"])),
                ("invalid_type", &json!(["follows", "change", 1, "paused"])),
                ("unrecognized_keys", &json!(["follows", "change", 1])),
                ("too_small", &json!(["follows", "remove", 0])),
                ("unrecognized_keys", &json!(["follows"])),
                ("too_small", &json!(["inbox", "read", 0])),
                ("unrecognized_keys", &json!(["inbox"])),
                ("invalid_value", &json!(["key"])),
                ("too_small", &json!(["defaultRunnerFor"])),
                ("unrecognized_keys", &json!([])),
            ]
        );
        assert_eq!(
            issues[6]["message"],
            "Invalid input: expected string, received undefined"
        );
        assert_eq!(
            issues[16]["message"],
            "Invalid input: expected string, received undefined"
        );
        assert_eq!(
            issues.last().unwrap(),
            &json!({
                "code": "unrecognized_keys",
                "keys": ["2", "10", "01", "a"],
                "path": [],
                "message": "Unrecognized keys: \"2\", \"10\", \"01\", \"a\""
            })
        );
    }

    #[test]
    fn validates_inbox_seen_union_like_zod() {
        for valid in [json!("all"), json!([]), json!(["i1", "i2"])] {
            let input = json!({ "inbox": { "seen": valid } });
            assert_eq!(parse(input.clone()), Ok(input));
        }

        // Only string length failures surface directly from the array branch.
        assert_eq!(
            parse(json!({ "inbox": { "seen": ["ok", ""] } })).unwrap_err(),
            vec![json!({
                "origin": "string",
                "code": "too_small",
                "minimum": 1,
                "inclusive": true,
                "path": ["inbox", "seen", 1],
                "message": "Too small: expected string to have >=1 characters"
            })]
        );

        // Non-array or element type mismatches produce Zod's invalid_union wrapper.
        assert_eq!(
            parse(json!({ "inbox": { "seen": ["", 1] } })).unwrap_err(),
            vec![json!({
                "code": "invalid_union",
                "errors": [
                    [{
                        "code": "invalid_value",
                        "values": ["all"],
                        "path": [],
                        "message": "Invalid input: expected \"all\""
                    }],
                    [
                        {
                            "origin": "string",
                            "code": "too_small",
                            "minimum": 1,
                            "inclusive": true,
                            "path": [0],
                            "message": "Too small: expected string to have >=1 characters"
                        },
                        {
                            "expected": "string",
                            "code": "invalid_type",
                            "path": [1],
                            "message": "Invalid input: expected string, received number"
                        }
                    ]
                ],
                "path": ["inbox", "seen"],
                "message": "Invalid input"
            })]
        );

        for invalid in [json!("none"), json!(null), json!(123)] {
            let issues = parse(json!({ "inbox": { "seen": invalid } })).unwrap_err();
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0]["code"], "invalid_union");
            assert_eq!(issues[0]["path"], json!(["inbox", "seen"]));
        }
    }
}
