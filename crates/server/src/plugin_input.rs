use crate::input::{Field, Rule::*, parse_fields};
use serde_json::{Value, json};

const SCOPE: crate::input::Rule = Object(
    &[
        Field("kind", Enum(&["team"]), true),
        Field("teamId", Nonempty, true),
    ],
    false,
);

const SOURCE: crate::input::Rule = Discriminated(
    "kind",
    &[
        (
            "folder",
            Object(
                &[
                    Field("kind", Enum(&["folder"]), true),
                    Field("path", Nonempty, true),
                    Field("scope", SCOPE, true),
                ],
                true,
            ),
        ),
        (
            "git",
            Object(
                &[
                    Field("kind", Enum(&["git"]), true),
                    Field("url", Nonempty, true),
                    Field("scope", SCOPE, true),
                ],
                true,
            ),
        ),
        (
            "zip",
            Object(
                &[
                    Field("kind", Enum(&["zip"]), true),
                    Field("path", Nonempty, true),
                    Field("scope", SCOPE, true),
                ],
                true,
            ),
        ),
        (
            "bundled",
            Object(
                &[
                    Field("kind", Enum(&["bundled"]), true),
                    Field("name", Nonempty, true),
                    Field("scope", SCOPE, true),
                ],
                true,
            ),
        ),
    ],
);

const INPUT: crate::input::Rule = Object(
    &[
        Field("id", Nonempty, false),
        Field("source", SOURCE, false),
        Field("state", Enum(&["enabled", "disabled"]), false),
        Field("remove", True, false),
        Field(
            "restore",
            Object(&[Field("contribution", Nonempty, true)], false),
            false,
        ),
    ],
    true,
);

pub fn parse(value: Value) -> Result<Value, Vec<Value>> {
    parse_fields(INPUT, value).map_err(|mut issues| {
        for issue in &mut issues {
            if issue["path"] == json!(["source", "scope", "kind"]) {
                // Zod uses a different message for a literal than for a one-value enum.
                issue["message"] = json!("Invalid input: expected \"team\"");
            }
        }
        issues
    })
}

pub fn problems(value: &Value) -> Vec<Value> {
    let has = |field| value.get(field).is_some();
    let has_source = has("source");
    let has_id = has("id");
    let other_changes = ["state", "remove", "restore"]
        .into_iter()
        .filter(|field| has(*field))
        .count();

    let mut problems = Vec::new();
    if usize::from(has_source) + other_changes != 1 {
        problems.push(json!({
            "code": "one_change",
            "message": "Give exactly one of source, state, remove or restore.",
            "path": "source",
        }));
    }
    if has_source && has_id {
        problems.push(json!({
            "code": "id_with_source",
            "message": "A source install derives its own id from the manifest; do not name one.",
            "path": "id",
        }));
    }
    if other_changes > 0 && !has_id {
        problems.push(json!({
            "code": "plugin_id_required",
            "message": "Name the plugin.",
            "path": "id",
        }));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_source_kinds_and_projects_scope() {
        for (kind, field) in [
            ("folder", "path"),
            ("git", "url"),
            ("zip", "path"),
            ("bundled", "name"),
        ] {
            let input = json!({"source": {"kind": kind, (field): "example",
                "scope": {"kind": "team", "teamId": "t", "extra": true}}});
            let parsed = parse(input).unwrap();
            assert_eq!(
                parsed["source"]["scope"],
                json!({"kind": "team", "teamId": "t"})
            );
            assert!(problems(&parsed).is_empty());
        }
    }

    #[test]
    fn validates_literals_and_strict_objects() {
        let issues = parse(json!({
            "source": {"kind": "git", "url": "repo",
                "scope": {"kind": "user", "teamId": "t"}, "ref": "main"},
            "remove": false,
            "extra": true
        }))
        .unwrap_err();
        assert_eq!(
            issues[0],
            json!({
                "code": "invalid_value", "values": ["team"], "path": ["source", "scope", "kind"],
                "message": "Invalid input: expected \"team\""
            })
        );
        assert_eq!(issues[1]["path"], json!(["source"]));
        assert_eq!(issues[1]["keys"], json!(["ref"]));
        assert_eq!(
            issues[2],
            json!({
                "code": "invalid_value", "values": [true], "path": ["remove"],
                "message": "Invalid input: expected true"
            })
        );
        assert_eq!(issues[3]["keys"], json!(["extra"]));
    }

    #[test]
    fn returns_invariants_in_order() {
        for (input, codes) in [
            (json!({"id":"p1"}), vec!["one_change"]),
            (
                json!({"id":"p1","state":"enabled","remove":true}),
                vec!["one_change"],
            ),
            (
                json!({"id":"p1","source":{"kind":"folder","path":"/plugins/x","scope":{"kind":"team","teamId":"team-1"}}}),
                vec!["id_with_source"],
            ),
            (
                json!({"source":{"kind":"folder","path":"/plugins/x","scope":{"kind":"team","teamId":"team-1"}}}),
                vec![],
            ),
            (json!({"state":"disabled"}), vec!["plugin_id_required"]),
            (json!({"remove":true}), vec!["plugin_id_required"]),
            (
                json!({"restore":{"contribution":"p1/skill-a"}}),
                vec!["plugin_id_required"],
            ),
            (
                json!({"id":"p1","restore":{"contribution":"p1/skill-a"}}),
                vec![],
            ),
            (
                json!({"source":{"kind":"git","url":"https://x/y.git","scope":{"kind":"team","teamId":"team-1"}}}),
                vec![],
            ),
            (json!({"id":"p1","state":"enabled"}), vec![]),
            (json!({}), vec!["one_change"]),
            (
                json!({"source": {}, "state": "enabled", "id": "p"}),
                vec!["one_change", "id_with_source"],
            ),
            (
                json!({"remove": true, "restore": {"contribution": "a"}}),
                vec!["one_change", "plugin_id_required"],
            ),
            (json!({"id": "p", "state": "disabled"}), vec![]),
            (json!({"id": "p", "remove": true}), vec![]),
        ] {
            let actual: Vec<_> = problems(&input)
                .into_iter()
                .map(|issue| issue["code"].clone())
                .collect();
            assert_eq!(actual, codes);
        }
        assert_eq!(
            parse(json!({"id": "p", "restore": {"contribution": "a", "extra": true}})).unwrap(),
            json!({"id": "p", "restore": {"contribution": "a"}})
        );
    }
}
