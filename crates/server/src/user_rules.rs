use serde_json::{Value, json};

/// Returns the pure edit_user invariant problems for an already parsed input.
pub fn problems(input: &Value) -> Vec<Value> {
    let mut problems = Vec::new();
    if input.get("id").is_none() {
        create_problems(input, &mut problems);
    } else {
        edit_problems(input, &mut problems);
    }
    follow_problems(input, &mut problems);
    problems
}

fn problem(code: &str, message: &str, path: &str) -> Value {
    json!({ "code": code, "message": message, "path": path })
}

fn name_required() -> Value {
    problem("name_required", "A user needs a name.", "name")
}

fn belonging_required() -> Value {
    problem(
        "belonging_required",
        "Every user is in at least one team — name one.",
        "teams",
    )
}

fn is_blank(name: &str) -> bool {
    // ECMAScript trim includes the BOM and excludes NEXT LINE.
    name.chars()
        .all(|c| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

fn create_problems(input: &Value, problems: &mut Vec<Value>) {
    let kind = input["kind"].as_str();
    let teams = input["teams"].as_array().map_or(&[][..], Vec::as_slice);
    if kind.is_none() {
        problems.push(problem(
            "kind_required",
            "Say whether this is a person or an agent.",
            "kind",
        ));
    }
    if input["name"].as_str().is_none_or(is_blank) {
        problems.push(name_required());
    }
    if teams.is_empty() {
        problems.push(belonging_required());
    }
    if kind == Some("ai")
        && teams
            .first()
            .is_some_and(|first| teams.iter().any(|team| team != first))
    {
        problems.push(problem(
            "agent_one_team",
            "An agent is in exactly one team.",
            "teams",
        ));
    }
    if kind == Some("human") {
        if input.get("ownerUserId").is_some() {
            problems.push(problem(
                "person_has_no_owner",
                "A person is not owned by anyone.",
                "ownerUserId",
            ));
        }
        if input.get("agentCategory").is_some() {
            problems.push(problem(
                "agent_fields_for_agents",
                "Category belongs to an agent, not a person.",
                "agentCategory",
            ));
        }
        if input["run"].as_bool() == Some(true) {
            problems.push(problem(
                "run_for_agents",
                "Only an agent can be a run.",
                "run",
            ));
        }
    }
}

fn edit_problems(input: &Value, problems: &mut Vec<Value>) {
    if input["name"].as_str().is_some_and(is_blank) {
        problems.push(name_required());
    }
    if input["teams"].as_array().is_some_and(Vec::is_empty) {
        problems.push(belonging_required());
    }
    if input.get("kind").is_some() {
        problems.push(problem(
            "kind_is_create_only",
            "A user's kind cannot change after it is created.",
            "kind",
        ));
    }
    if input.get("ownerUserId").is_some() {
        problems.push(problem(
            "owner_is_create_only",
            "An agent's owner cannot change after it is created.",
            "ownerUserId",
        ));
    }
    if input.get("key").is_some()
        && input
            .as_object()
            .is_some_and(|fields| fields.keys().any(|field| field != "id" && field != "key"))
    {
        problems.push(problem(
            "key_alone",
            "A key refresh cannot be combined with other changes.",
            "key",
        ));
    }
}

fn follow_problems(input: &Value, problems: &mut Vec<Value>) {
    let Some(follows) = input["follows"]["add"].as_array() else {
        return;
    };
    for follow in follows {
        let event = follow["event"].as_str();
        if event.is_none() {
            problems.push(problem(
                "event_required",
                "A follow requires an event to hear.",
                "follows",
            ));
        }
        if follow.get("objectId").is_some()
            && matches!(
                event,
                Some(
                    "review.raised_for_me"
                        | "mention.of_me"
                        | "started.done_or_stuck"
                        | "followed.changed"
                )
            )
        {
            problems.push(problem(
                "follow_needs_object_event",
                "Following one object needs an event about objects, not a reason.",
                "follows",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::problems;
    use serde_json::{Value, json};

    fn codes(input: Value) -> Vec<String> {
        problems(&input)
            .into_iter()
            .map(|p| p["code"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn create_invariants_and_omitted_defaults() {
        assert_eq!(
            problems(&json!({})),
            vec![
                json!({
                    "code": "kind_required",
                    "message": "Say whether this is a person or an agent.",
                    "path": "kind"
                }),
                json!({
                    "code": "name_required",
                    "message": "A user needs a name.",
                    "path": "name"
                }),
                json!({
                    "code": "belonging_required",
                    "message": "Every user is in at least one team — name one.",
                    "path": "teams"
                }),
            ]
        );

        // ECMAScript trim: BOM + NBSP are blank, NEXT LINE (U+0085) is not.
        assert_eq!(
            codes(json!({ "kind": "human", "name": " \t\u{a0}\u{feff}", "teams": ["Core"] })),
            vec!["name_required"]
        );
        assert!(
            problems(&json!({ "kind": "human", "name": "\u{85}", "teams": ["Core"] })).is_empty()
        );

        // Agent team uniqueness and human-only restrictions.
        assert_eq!(
            codes(json!({ "kind": "ai", "name": "Bot", "teams": ["Core", "Sales"] })),
            vec!["agent_one_team"]
        );
        assert!(
            problems(&json!({ "kind": "ai", "name": "Bot", "teams": ["Core", "Core"] })).is_empty()
        );
        assert!(
            problems(&json!({
                "kind": "human",
                "name": "Ada",
                "teams": ["Core", "Sales"],
                "run": false,
                "identity": "About Ada"
            }))
            .is_empty()
        );
        assert_eq!(
            codes(json!({
                "kind": "human",
                "name": "Ada",
                "teams": ["Core"],
                "ownerUserId": "u1",
                "agentCategory": "individual",
                "run": true
            })),
            vec![
                "person_has_no_owner",
                "agent_fields_for_agents",
                "run_for_agents"
            ]
        );
        // Agents allow owner, category, run, and create does not trigger edit-only key_alone.
        assert!(
            problems(&json!({
                "kind": "ai",
                "name": "Bot",
                "teams": ["Core"],
                "ownerUserId": "u1",
                "agentCategory": "individual",
                "run": true,
                "key": "new"
            }))
            .is_empty()
        );
    }

    #[test]
    fn edit_invariants_and_key_alone() {
        for ok in [
            json!({ "id": "u1" }),
            json!({ "id": "u1", "key": "new" }),
            json!({ "id": "u1", "name": "\u{85}", "identity": "", "teams": ["Core", "Sales"] }),
            json!({ "id": "u1", "agentCategory": "team", "run": true }),
        ] {
            assert_eq!(problems(&ok), Vec::<Value>::new(), "input: {ok}");
        }

        // key_alone fires whenever any field besides id/key is present, including null/false/{}.
        for mixed in [
            json!({ "id": "u1", "key": "new", "name": "Ada" }),
            json!({ "id": "u1", "key": "new", "discipline": null }),
            json!({ "id": "u1", "key": "new", "inbox": {} }),
            json!({ "id": "u1", "key": "new", "run": false }),
        ] {
            assert_eq!(codes(mixed), vec!["key_alone"]);
        }

        assert_eq!(
            codes(json!({
                "id": "u1",
                "name": " \u{feff} ",
                "teams": [],
                "kind": "human",
                "ownerUserId": "u2",
                "key": "new"
            })),
            vec![
                "name_required",
                "belonging_required",
                "kind_is_create_only",
                "owner_is_create_only",
                "key_alone"
            ]
        );
    }

    #[test]
    fn follow_invariants_on_create_and_edit() {
        assert_eq!(
            codes(json!({
                "id": "u1",
                "follows": {
                    "add": [
                        { "paused": false },
                        { "objectId": "t1" },
                        { "event": "review.raised_for_me", "objectId": "t1" },
                        { "event": "mention.of_me", "objectId": "t1" },
                        { "event": "started.done_or_stuck", "objectId": "t1" },
                        { "event": "followed.changed", "objectId": "t1" },
                        { "event": "task.changed", "objectId": "t1" },
                        { "event": "mention.of_me" }
                    ]
                }
            })),
            vec![
                "event_required",
                "event_required",
                "follow_needs_object_event",
                "follow_needs_object_event",
                "follow_needs_object_event",
                "follow_needs_object_event"
            ]
        );

        assert_eq!(
            codes(json!({
                "kind": "human",
                "name": "Ada",
                "teams": ["Core"],
                "follows": { "add": [{ "event": "mention.of_me", "objectId": "t1" }] }
            })),
            vec!["follow_needs_object_event"]
        );
    }
}
