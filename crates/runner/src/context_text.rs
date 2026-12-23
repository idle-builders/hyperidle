//! Text files for a baked task session.

use serde_json::Value;
use std::fmt::Write as _;

pub fn toon(bundle: &Value) -> String {
    let mut lines = Vec::new();
    for key in ["task", "ancestors", "agent", "team"] {
        if let Some(value) = bundle.get(key) {
            flatten(value, key, key, &mut lines);
        }
    }
    lines.join("\n")
}

fn flatten(value: &Value, path: &str, field: &str, lines: &mut Vec<String>) {
    match value {
        Value::Null => lines.push(format!("{path}:")),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten(item, &format!("{path}[{index}]"), field, lines);
            }
        }
        Value::Object(object) => {
            let fields: &[&str] = match field {
                "task" => &["id", "title", "description", "state", "doneWhen", "reasons"],
                "ancestors" => &["id", "title", "description", "doneWhen"],
                "agent" => &["id", "name", "role"],
                "team" => &["id", "name"],
                "doneWhen" => &["id", "what", "by", "state", "how"],
                "reasons" => &["id", "kind", "what", "state", "why"],
                _ => &[],
            };
            for key in fields {
                if let Some(item) = object.get(*key) {
                    flatten(item, &format!("{path}.{key}"), key, lines);
                }
            }
            for (key, item) in object {
                if !fields.contains(&key.as_str()) {
                    flatten(item, &format!("{path}.{key}"), key, lines);
                }
            }
        }
        Value::String(text) if text.contains('\n') => {
            lines.push(format!("{path}: |"));
            lines.extend(text.split('\n').map(|line| format!("  {line}")));
        }
        _ => lines.push(format!("{path}: {}", js_string(Some(value)))),
    }
}

fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(Some(item))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Number(number)) => {
            let number = number.as_f64().expect("JSON number fits in f64");
            if number == 0.0 {
                return "0".into();
            }
            if number.abs() >= 1e21 {
                let exponent = format!("{number:e}");
                return exponent.replace('e', "e+");
            }
            if number.abs() < 1e-6 {
                return format!("{number:e}");
            }
            number.to_string()
        }
        Some(value) => value.to_string(),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn optional_detail(value: &Value) -> String {
    let truthy = match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64() != Some(0.0),
        _ => true,
    };
    if truthy {
        format!(" — {}", js_string(Some(value)))
    } else {
        String::new()
    }
}

fn js_whitespace(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn persona_text<'a>(persona: &'a str, team: &Value) -> std::borrow::Cow<'a, str> {
    let persona = persona
        .strip_prefix("---\n")
        .and_then(|body| body.split_once("\n---"))
        .map_or(persona, |(_, rest)| rest.trim_start_matches('\n'));
    if !persona.contains("{{") {
        return persona.into();
    }

    let mut output = String::new();
    let mut remaining = persona;
    while let Some((before, after)) = remaining.split_once("{{") {
        output.push_str(before);
        let key_end = after
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count();
        let key = &after[..key_end];
        if key_end != 0 && after[key_end..].starts_with("}}") {
            match key {
                "product" if team.get("name").is_some() => {
                    output.push_str(&js_string(team.get("name")));
                }
                "__proto__" => output.push_str("[object Object]"),
                "constructor" => output.push_str("function Object() { [native code] }"),
                "hasOwnProperty"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
                | "toLocaleString"
                | "toString"
                | "valueOf"
                | "__defineGetter__"
                | "__defineSetter__"
                | "__lookupGetter__"
                | "__lookupSetter__" => {
                    write!(output, "function {key}() {{ [native code] }}").unwrap();
                }
                _ => output.push_str(&remaining[before.len()..before.len() + key_end + 4]),
            }
            remaining = &after[key_end + 2..];
        } else {
            output.push('{');
            remaining = &remaining[before.len() + 1..];
        }
    }
    output.push_str(remaining);
    output.into()
}

fn truncate_persona(persona: &str) -> String {
    let lines: Vec<_> = persona.split('\n').collect();
    let truncated = if let Some(heading) = lines.iter().position(|line| line.starts_with('#')) {
        let end = lines
            .iter()
            .enumerate()
            .skip(heading + 1)
            .find(|(_, line)| line.trim_matches(js_whitespace).is_empty())
            .map_or((heading + 2).min(lines.len()), |(index, _)| index + 1);
        lines[..end].join("\n")
    } else {
        // JS split(/\s+/) keeps empty words at the edges and collapses whitespace runs.
        let mut words = Vec::new();
        let mut start = 0;
        let mut in_whitespace = false;
        for (index, c) in persona.char_indices() {
            if js_whitespace(c) {
                if !in_whitespace {
                    words.push(&persona[start..index]);
                    if words.len() == 500 {
                        break;
                    }
                }
                in_whitespace = true;
                start = index + c.len_utf8();
            } else {
                in_whitespace = false;
            }
        }
        if words.len() < 500 {
            words.push(&persona[start..]);
        }
        words.join(" ")
    };
    crate::transcript::clip_text(&truncated, 12_000)
}

pub(crate) fn strip_frontmatter(persona: &str) -> &str {
    persona
        .strip_prefix("---\n")
        .and_then(|body| body.split_once("\n---"))
        .map_or(persona, |(_, rest)| rest.trim_start_matches('\n'))
}

fn build_tools_section(tools: &Value) -> String {
    let tools = items(tools);
    let mut tools_text = String::from("## Available Tools\n\n");
    if tools.is_empty() {
        tools_text.push_str("No tools available for this session.\n");
    } else {
        tools_text.push_str("You have access to the following tools:\n\n");
        for tool in tools {
            writeln!(
                tools_text,
                "- **{}** -- {}",
                js_string(tool.get("name")),
                js_string(tool.get("description"))
            )
            .unwrap();
        }
    }
    tools_text
}

fn bounded_identity<'a>(
    persona: &'a str,
    team: &Value,
    tools_text: &str,
) -> std::borrow::Cow<'a, str> {
    let mut persona = persona_text(persona, team);
    if !persona.is_empty() && persona.len().div_ceil(4) + tools_text.len().div_ceil(4) > 4000 {
        persona = format!(
            "{}\n\n(Persona truncated to fit token budget.)",
            truncate_persona(&persona)
        )
        .into();
    }
    persona
}

pub(crate) fn assemble_request(
    persona: &str,
    team: &Value,
    tools: &Value,
    body_sections: &[String],
) -> String {
    let tools_text = build_tools_section(tools);
    let persona = bounded_identity(persona, team, &tools_text);

    let mut output = String::from("# Session Instructions\n\n");
    if !persona.is_empty() {
        write!(
            output,
            "## Identity\n\n{}\n\n",
            persona.trim_end_matches(js_whitespace)
        )
        .unwrap();
    }
    for section in body_sections {
        if !section.is_empty() {
            output.push_str(section.trim_end_matches(js_whitespace));
            output.push_str("\n\n");
        }
    }
    output.push_str(&tools_text);
    output.push('\n');
    output.push_str(WORKSPACE_SECTION);
    output
}

pub fn assemble(persona: &str, bundle: &Value, tools: &Value) -> String {
    let tools_text = build_tools_section(tools);
    let persona = bounded_identity(persona, &bundle["team"], &tools_text);

    let mut output = String::from("# Session Instructions\n\n");
    if !persona.is_empty() {
        write!(
            output,
            "## Identity\n\n{}\n\n",
            persona.trim_end_matches(js_whitespace)
        )
        .unwrap();
    }

    let task = &bundle["task"];
    let ancestors = items(&bundle["ancestors"]);
    let description = task.get("description").filter(|value| !value.is_null());
    let description = description.map_or_else(
        || "No description provided.".into(),
        |value| js_string(Some(value)),
    );
    write!(
        output,
        "## Task\n\n**Title:** {}\n**Task ID:** `{}`\n**Description:** {description}\n\n### Done When\n\n",
        js_string(task.get("title")),
        js_string(task.get("id"))
    )
    .unwrap();

    let mut done_when = items(&task["doneWhen"]);
    if done_when.is_empty() {
        done_when = ancestors
            .first()
            .map_or(&[], |root| items(&root["doneWhen"]));
    }
    if done_when.is_empty() {
        output.push_str("Not specified.\n");
    }
    for line in done_when {
        let state = match line["state"].as_str() {
            Some("met") => "[met]",
            Some("failed") => "[failed]",
            _ => "[ ]",
        };
        let review = if line["by"] == "review" {
            " (needs review)"
        } else {
            ""
        };
        writeln!(
            output,
            "- {state} {}{review}{}",
            js_string(line.get("what")),
            optional_detail(&line["how"])
        )
        .unwrap();
    }
    output.push('\n');

    let reasons = items(&task["reasons"]);
    if !reasons.is_empty() {
        output.push_str("### Decisions and Assumptions\n\n");
        for reason in reasons {
            let state = reason["state"].as_str();
            let label = match (reason["kind"].as_str(), state) {
                (Some("decision"), Some("made")) => "[made] Decision",
                (Some("decision"), _) => "[waiting] Decision",
                (_, Some("held")) => "[held] Assumption",
                (_, Some("broke")) => "[broke] Assumption",
                _ => "[open] Assumption",
            };
            writeln!(
                output,
                "- {label}: {}{}",
                js_string(reason.get("what")),
                optional_detail(&reason["why"])
            )
            .unwrap();
        }
        output.push('\n');
    }
    output.push_str("Record the decisions you make and the assumptions you rely on in this task's `reasons`. Mark an assumption held or broke once you have checked it.\n\n");

    if !ancestors.is_empty() {
        output.push_str("### Context\n\n");
        for ancestor in ancestors {
            writeln!(
                output,
                "- **{}** (`{}`){}",
                js_string(ancestor.get("title")),
                js_string(ancestor.get("id")),
                optional_detail(&ancestor["description"])
            )
            .unwrap();
        }
        output.push('\n');
    }
    output.push_str(&tools_text);
    output.push('\n');
    output.push_str(WORKSPACE_SECTION);
    output
}

const WORKSPACE_SECTION: &str = r#"## Workspace

Your workspace is organized as follows:

- `context/` -- Read-only. Your session context (session.toon: task, ancestors, agent, team data).
- `knowledge/` -- Documents you can read, edit, and reorganize. It mirrors the real document tree: a folder holds an `index.md` (that item's own content) plus its children as files or nested folders. Create, edit, move, and nest items here -- changes save back automatically. An `.html` file is an app: one whole page with its own styles and scripts, which people open and use; it runs sealed off from the network, so keep every image and font inside the page, and give it a `<meta name="description">` saying what it does.
  - `rules/` -- Rules and guidelines that apply to your work.
- `work/` -- Your working area.
  - `artifacts/` -- Output artifacts.
  - `task-notes.md` -- Your session notes.
- `.fabric/manifest.json` -- Manifest of assembled context items (do not modify).
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn toon_preserves_schema_order_and_line_formats() {
        let bundle = json!({
            "task": {
                "id": "t", "title": "", "description": "first\n", "state": "open",
                "doneWhen": [{"id": "d", "what": "Ship", "by": "check", "state": "open", "how": null}],
                "reasons": [{"id": "r", "kind": "assumption", "what": "Ready", "state": "held", "why": null}]
            },
            "ancestors": [{"id": "a", "title": "Root", "description": null, "doneWhen": []}],
            "agent": {"id": "a", "name": "Agent", "role": "build"},
            "team": {"id": "p", "name": "Product"},
            "documents": [{"id": "ignored"}]
        });
        assert_eq!(
            toon(&bundle),
            concat!(
                "task.id: t\ntask.title: \ntask.description: |\n  first\n  \ntask.state: open\n",
                "task.doneWhen[0].id: d\ntask.doneWhen[0].what: Ship\ntask.doneWhen[0].by: check\n",
                "task.doneWhen[0].state: open\ntask.doneWhen[0].how:\n",
                "task.reasons[0].id: r\ntask.reasons[0].kind: assumption\ntask.reasons[0].what: Ready\n",
                "task.reasons[0].state: held\ntask.reasons[0].why:\n",
                "ancestors[0].id: a\nancestors[0].title: Root\nancestors[0].description:\n",
                "agent.id: a\nagent.name: Agent\nagent.role: build\nteam.id: p\nteam.name: Product"
            )
        );
    }

    #[test]
    fn prompt_uses_root_criteria_and_interpolates_persona() {
        let bundle = json!({
            "task": {
                "id": "t1", "title": "Ship", "description": null, "doneWhen": [],
                "reasons": [{"kind": "decision", "what": "Publish", "state": "made", "why": "Ready"}]
            },
            "ancestors": [
                {"id": "a1", "title": "Root", "description": "Goal", "doneWhen": [
                    {"what": "Verify", "state": "met", "by": "review", "how": "CI"}
                ]},
                {"id": "a2", "title": "Parent", "description": ""}
            ],
            "team": {"name": "Product"}
        });
        let prompt = assemble(
            "---\nlabel: builder\n---\n\nWork on {{product}} with {{unknown}}.  ",
            &bundle,
            &json!([{"name": "check", "description": "Run checks"}]),
        );
        assert!(prompt.starts_with(concat!(
            "# Session Instructions\n\n## Identity\n\nWork on Product with {{unknown}}.\n\n",
            "## Task\n\n**Title:** Ship\n**Task ID:** `t1`\n**Description:** No description provided.\n\n",
            "### Done When\n\n- [met] Verify (needs review) — CI\n\n",
            "### Decisions and Assumptions\n\n- [made] Decision: Publish — Ready\n\n"
        )));
        assert!(prompt.contains(concat!(
            "### Context\n\n- **Root** (`a1`) — Goal\n- **Parent** (`a2`)\n\n",
            "## Available Tools\n\nYou have access to the following tools:\n\n",
            "- **check** -- Run checks\n\n## Workspace\n"
        )));
    }

    #[test]
    fn prompt_truncates_persona_using_utf8_byte_budget() {
        let persona = format!("# Identity\nKeep this.\n\n{}", "é".repeat(8000));
        let bundle = json!({"task": {"title": "Ship", "doneWhen": [], "reasons": []}, "ancestors": [], "team": {}});
        let prompt = assemble(&persona, &bundle, &json!([]));
        assert!(prompt.contains("Keep this.\n\n\n(Persona truncated to fit token budget.)"));
        assert!(!prompt.contains('é'));
    }
}
