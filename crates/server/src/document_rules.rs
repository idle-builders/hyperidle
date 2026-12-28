use serde_json::{Value, json};

const CONTENT_FIELDS: &[&str] = &[
    "title",
    "body",
    "format",
    "status",
    "as",
    "slot",
    "scopeKind",
    "scopeId",
    "discipline",
    "icon",
    "parent",
    "position",
];

fn document_as(row: &Value) -> &'static str {
    if matches!(row["parentKind"].as_str(), Some("task" | "thread")) {
        "artifact"
    } else if row["scopeKind"] == "user"
        && row.get("parentKind").is_some_and(Value::is_null)
        && row["slot"] == "ordinary"
    {
        "memory"
    } else {
        "document"
    }
}

// ECMAScript trim includes the BOM and excludes NEL.
fn js_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}' | '\u{0020}' | '\u{00A0}' | '\u{1680}'
            | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}'
            | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

pub fn problems(
    input: &Value,
    prev: Option<&Value>,
    has_task: bool,
    has_thread: bool,
    internal: bool,
) -> Vec<Value> {
    let mut problems = Vec::new();
    let mut push = |code: &str, message: &str, path: &str| {
        problems.push(json!({ "code": code, "message": message, "path": path }));
    };

    let title = input["title"]
        .as_str()
        .or_else(|| prev.and_then(|row| row["title"].as_str()))
        .unwrap_or_default();
    if title.trim_matches(js_whitespace).is_empty() {
        push("title_required", "A document needs a title.", "title");
    }

    let id = input.get("id");
    let touches = |field: &&str| input.get(*field).is_some();
    if prev.is_some() && id.is_some() && !CONTENT_FIELDS.iter().any(touches) {
        push("empty_edit", "An edit must change something.", "id");
    }

    let previous_as = prev.map(document_as);
    let explicit_as = input["as"].as_str();
    let effective_as = explicit_as.or(previous_as).unwrap_or("document");
    let parent = input.get("parent");
    let parent_kind = parent.and_then(|value| value["kind"].as_str());
    let scope = input["scopeKind"].as_str();
    let slot = input["slot"].as_str();

    if effective_as == "memory" {
        if input.get("scopeKind").is_some() || input.get("scopeId").is_some() {
            let message = if previous_as == Some("memory") {
                "A memory has no audience to change; save it as a document to share it."
            } else {
                "A memory is private to you — it has no scope to set."
            };
            push("memory_scope_fixed", message, "scopeKind");
        }
        if parent.is_some_and(|value| !value.is_null()) {
            push(
                "memory_has_parent",
                "A memory sits on its own; it has no parent.",
                "parent",
            );
        }
    }

    if effective_as == "document"
        && (prev.is_none() || input.get("scopeKind").is_some() || parent.is_some())
    {
        let effective_scope = scope.or_else(|| prev.and_then(|row| row["scopeKind"].as_str()));
        let effective_slot = slot
            .or_else(|| prev.and_then(|row| row["slot"].as_str()))
            .unwrap_or("ordinary");
        let parent_is_null = match parent {
            Some(value) => value.is_null(),
            None => prev.is_none_or(|row| row.get("parentKind").is_some_and(Value::is_null)),
        };
        if effective_scope == Some("user") && effective_slot != "ordinary" && parent_is_null {
            push(
                "memory_needs_ordinary_slot",
                "A document scoped to you alone, with no parent, must use the ordinary slot.",
                "slot",
            );
        }
    }

    // Omitting "as" allows an existing artifact to move into the document tree.
    if explicit_as == Some("artifact") {
        if parent.is_some() && !matches!(parent_kind, Some("task" | "thread")) {
            push(
                "artifact_parent_kind",
                "An artifact hangs off a task or a conversation.",
                "parent",
            );
        } else if parent.is_none() && !(has_task || has_thread) {
            push(
                "artifact_no_parent",
                "Name the task or conversation this belongs to.",
                "parent",
            );
        }
    }
    if effective_as == "artifact" && scope == Some("user") {
        push(
            "artifact_cannot_be_private",
            "An artifact is shared with the people on that task or conversation — it cannot be private.",
            "scopeKind",
        );
    }
    if matches!(parent_kind, Some("agent" | "workflow")) && !internal {
        push(
            "forbidden_parent_kind",
            "Only the system attaches a document to an agent or a workflow.",
            "parent",
        );
    }

    if effective_as != "memory" && scope == Some("team") && input["scopeId"].is_null() {
        push(
            "scope_needs_id",
            "A team-scoped document needs a team.",
            "scopeId",
        );
    }

    if let Some(row) = prev {
        if input.get("as").is_some() && explicit_as != previous_as {
            push(
                "as_is_create_only",
                "What a document is cannot change after it is written.",
                "as",
            );
        }
        if input.get("slot").is_some() && input.get("slot") != row.get("slot") {
            push(
                "slot_is_create_only",
                "A document's slot cannot change after it is written.",
                "slot",
            );
        }
        if row["slot"] != "ordinary" && parent.is_some() {
            push(
                "slotted_document_cannot_move",
                "A skill, rule, identity or prompt stays where it was attached.",
                "parent",
            );
        }
    }
    if id.is_some() && parent.and_then(|value| value.get("id")) == id {
        push(
            "self_parent",
            "A document cannot be its own parent.",
            "parent",
        );
    }
    if prev.is_none() && slot == Some("agent_file") && parent_kind != Some("agent") {
        push(
            "agent_file_needs_agent_parent",
            "An identity document must be bound to the agent it belongs to.",
            "parent",
        );
    }

    if prev.is_some_and(|row| row["status"] == "archived")
        && CONTENT_FIELDS
            .iter()
            .filter(|field| **field != "status")
            .any(touches)
    {
        push(
            "status_from_archived",
            "Reopen the document before changing anything else on it.",
            "status",
        );
    }

    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_roots_and_tree_documents() {
        let mut row = json!({"title":"Note","scopeKind":"team","slot":"skill","parentKind":null});
        let check = |input: Value, prev: Option<&Value>, expected: &str| {
            let found = problems(&input, prev, false, false, false);
            assert_eq!(
                found
                    .first()
                    .map(|p| p["code"].as_str().unwrap())
                    .unwrap_or(""),
                expected,
                "{input} {prev:?}"
            );
        };
        let ordinary = "memory_needs_ordinary_slot";
        check(
            json!({"as":"document","scopeKind":"user","slot":"skill","title":"Note"}),
            None,
            ordinary,
        );
        check(
            json!({"scopeKind":"user","slot":"skill","title":"Note"}),
            None,
            ordinary,
        );
        check(
            json!({"as":"document","scopeKind":"team","scopeId":"t1","slot":"skill","title":"Note"}),
            None,
            "",
        );
        check(
            json!({"as":"document","scopeKind":"user","slot":"skill","parent":{"kind":"document","id":"p1"},"title":"Note"}),
            None,
            "",
        );
        check(json!({"id":"d1","scopeKind":"user"}), Some(&row), ordinary);
        row["slot"] = json!("agent_file");
        check(
            json!({"id":"d1","version":1,"scopeKind":"user"}),
            Some(&row),
            ordinary,
        );
        row["scopeKind"] = json!("user");
        check(
            json!({"id":"d1","version":1,"body":"rewritten"}),
            Some(&row),
            "",
        );
        row["slot"] = json!("ordinary");
        row["parentKind"] = json!("document");
        check(
            json!({"id":"d1","scopeKind":"team","scopeId":"team-1"}),
            Some(&row),
            "",
        );
        check(
            json!({"as":"memory","slot":"skill","title":"Note"}),
            None,
            "",
        );
        check(
            json!({"as":"memory","parent":{"kind":"document","id":"p1"},"title":"Note"}),
            None,
            "memory_has_parent",
        );
        let create = problems(
            &json!({"as":"memory","scopeKind":"team","title":"Note"}),
            None,
            false,
            false,
            false,
        );
        assert_eq!(create[0]["code"], "memory_scope_fixed");
        assert_eq!(
            create[0]["message"],
            "A memory is private to you — it has no scope to set."
        );
    }

    #[test]
    fn document_kinds_and_first_refusals() {
        for (parent, scope, slot, kind) in [
            (Some("task"), "team", "ordinary", "artifact"),
            (Some("thread"), "user", "ordinary", "artifact"),
            (None, "user", "ordinary", "memory"),
            (None, "user", "skill", "document"),
            (Some("document"), "user", "ordinary", "document"),
            (None, "team", "ordinary", "document"),
        ] {
            assert_eq!(
                document_as(&json!({"parentKind":parent,"scopeKind":scope,"slot":slot})),
                kind
            );
        }
        let row = json!({"title":"Note","scopeKind":"team","slot":"ordinary","parentKind":null});
        let skill = json!({"slot":"skill","title":"Note"});
        let archived = json!({"slot":"ordinary","status":"archived","title":"Note"});
        let artifact = json!({"slot":"ordinary","parentKind":"task","title":"Out"});
        for (input, prev, code) in [
            (json!({"title":"   "}), None, "title_required"),
            (json!({"id":"d1"}), Some(&row), "empty_edit"),
            (
                json!({"as":"artifact","title":"Out","parent":{"kind":"document","id":"p1"}}),
                None,
                "artifact_parent_kind",
            ),
            (
                json!({"as":"artifact","title":"Out"}),
                None,
                "artifact_no_parent",
            ),
            (
                json!({"scopeKind":"team","title":"x"}),
                None,
                "scope_needs_id",
            ),
            (
                json!({"id":"d1","as":"memory"}),
                Some(&row),
                "as_is_create_only",
            ),
            (
                json!({"id":"d1","slot":"skill"}),
                Some(&row),
                "slot_is_create_only",
            ),
            (
                json!({"id":"d1","parent":{"kind":"document","id":"new-parent"}}),
                Some(&skill),
                "slotted_document_cannot_move",
            ),
            (
                json!({"id":"d1","parent":{"kind":"document","id":"d1"}}),
                Some(&row),
                "self_parent",
            ),
            (
                json!({"id":"d1","title":"New title"}),
                Some(&archived),
                "status_from_archived",
            ),
            (
                json!({"id":"d1","scopeKind":"user"}),
                Some(&artifact),
                "artifact_cannot_be_private",
            ),
            (
                json!({"title":"Identity","parent":{"kind":"agent","id":"a1"}}),
                None,
                "forbidden_parent_kind",
            ),
            (
                json!({"title":"Prompt","parent":{"kind":"workflow","id":"s1"}}),
                None,
                "forbidden_parent_kind",
            ),
        ] {
            assert_eq!(
                problems(&input, prev, false, false, false)[0]["code"],
                code,
                "{input}"
            );
        }
        let output = json!({"as":"artifact","title":"Out"});
        assert!(problems(&output, None, true, false, false).is_empty());
        assert_eq!(
            problems(
                &json!({"as":"artifact","scopeKind":"user","title":"Out"}),
                None,
                true,
                false,
                false
            )[0]["code"],
            "artifact_cannot_be_private"
        );
        let identity = json!({"title":"Identity","parent":{"kind":"agent","id":"a1"}});
        assert!(problems(&identity, None, false, false, true).is_empty());
        let prompt = json!({"title":"Prompt","slot":"prompt"});
        assert_eq!(
            problems(
                &json!({"id":"d1","parent":{"kind":"workflow","id":"s1"}}),
                Some(&prompt),
                false,
                false,
                true
            )[0]["code"],
            "slotted_document_cannot_move"
        );
        for (input, prev) in [
            (json!({"title":"A fine document"}), None),
            (
                json!({"title":"Note","parent":{"kind":"document","id":"d1"}}),
                None,
            ),
            (json!({"id":"d1","title":"Renamed"}), Some(&row)),
            (json!({"id":"d1","status":"active"}), Some(&archived)),
            (
                json!({"id":"d1","parent":{"kind":"document","id":"root-1"}}),
                Some(&artifact),
            ),
        ] {
            assert!(
                problems(&input, prev, false, false, false).is_empty(),
                "{input}"
            );
        }
    }

    #[test]
    fn reports_combined_problems_in_typescript_order() {
        let previous = json!({
            "title": "Identity", "scopeKind": "factory", "slot": "agent_file",
            "parentKind": "agent", "status": "archived"
        });
        let input = json!({
            "id": "same", "title": "\u{FEFF}", "as": "artifact", "scopeKind": "user",
            "parent": {"kind": "workflow", "id": "same"}, "slot": "ordinary"
        });
        let actual = problems(&input, Some(&previous), false, false, false);
        let codes: Vec<_> = actual
            .iter()
            .map(|problem| problem["code"].as_str().unwrap())
            .collect();
        assert_eq!(
            codes,
            [
                "title_required",
                "artifact_parent_kind",
                "artifact_cannot_be_private",
                "forbidden_parent_kind",
                "as_is_create_only",
                "slot_is_create_only",
                "slotted_document_cannot_move",
                "self_parent",
                "status_from_archived"
            ]
        );
    }

    #[test]
    fn existing_memory_uses_its_own_scope_error() {
        let previous = json!({
            "title": "Note", "scopeKind": "user", "slot": "ordinary", "parentKind": null
        });
        assert_eq!(
            problems(
                &json!({"scopeKind": "team", "parent": null}),
                Some(&previous),
                false,
                false,
                false
            ),
            vec![json!({
                "code": "memory_scope_fixed",
                "message": "A memory has no audience to change; save it as a document to share it.",
                "path": "scopeKind"
            })]
        );
    }

    #[test]
    fn artifact_move_distinguishes_omitted_and_explicit_kind() {
        let previous = json!({
            "title": "Output", "scopeKind": "team", "slot": "ordinary", "parentKind": "task"
        });
        assert!(
            problems(
                &json!({"parent": null}),
                Some(&previous),
                false,
                false,
                false
            )
            .is_empty()
        );
        assert_eq!(
            problems(
                &json!({"as": "artifact", "parent": null}),
                Some(&previous),
                true,
                false,
                false
            ),
            vec![json!({
                "code": "artifact_parent_kind",
                "message": "An artifact hangs off a task or a conversation.",
                "path": "parent"
            })]
        );
    }
}
