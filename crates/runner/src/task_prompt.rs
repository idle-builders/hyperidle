use crate::transcript::clip_text;
use serde_json::Value;

const MAX_PROMPT_UNITS: usize = 12_000;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn clipped(text: &str, max: usize) -> String {
    clip_text(text, max)
}

fn bound_field(value: &mut Value, key: &str, max: usize, nullable: bool) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let content = object.get(key).and_then(Value::as_str).unwrap_or_default();
    let bounded = if nullable && content.is_empty() {
        Value::Null
    } else {
        Value::String(clipped(content, max))
    };
    object.insert(key.to_owned(), bounded);
}

fn bound_entries(value: &mut Value, max: usize, fields: &[(&str, usize, bool)]) {
    if let Some(entries) = value.as_array_mut() {
        entries.truncate(max);
        for entry in entries {
            for &(key, limit, nullable) in fields {
                bound_field(entry, key, limit, nullable);
            }
        }
    }
}

pub fn bound(bundle: &Value) -> Value {
    let mut bounded = bundle.clone();
    if let Some(task) = bounded.get_mut("task").filter(|value| value.is_object()) {
        bound_field(task, "title", 512, false);
        bound_field(task, "description", 4_000, true);
        if let Some(done_when) = task.get_mut("doneWhen") {
            bound_entries(done_when, 30, &[("what", 400, false), ("how", 300, true)]);
        }
        if let Some(reasons) = task.get_mut("reasons") {
            bound_entries(reasons, 30, &[("what", 400, false), ("why", 400, true)]);
        }
    }
    if let Some(ancestors) = bounded.get_mut("ancestors").and_then(Value::as_array_mut) {
        ancestors.truncate(8);
        for ancestor in ancestors {
            if !ancestor.is_object() {
                continue;
            }
            bound_field(ancestor, "title", 256, false);
            bound_field(ancestor, "description", 400, true);
            if let Some(done_when) = ancestor.get_mut("doneWhen") {
                bound_entries(done_when, 12, &[("what", 300, false), ("how", 200, true)]);
            }
        }
    }
    bounded
}

fn done_label(line: &Value) -> &str {
    match text(&line["state"]) {
        "met" => "[met]",
        "failed" => "[failed]",
        _ => "[ ]",
    }
}

fn review_label(line: &Value) -> &str {
    if line["by"] == "review" {
        " (needs review)"
    } else {
        ""
    }
}

fn reason_kind(reason: &Value) -> &str {
    if reason["kind"] == "decision" {
        "Decision"
    } else {
        "Assumption"
    }
}

fn detail(content: &str) -> String {
    if content.is_empty() {
        String::new()
    } else {
        format!(" — {content}")
    }
}

pub fn instruction(params: &Value) -> Option<String> {
    let bundle = &params["contextBundle"];
    if text(&params["taskId"]).is_empty() || bundle["kind"] != "task" {
        return None;
    }
    let task = &bundle["task"];
    let mut parts = vec![format!(
        "Your task ({}): {}",
        text(&task["id"]),
        clipped(text(&task["title"]), 512)
    )];
    let description = text(&task["description"]);
    if !description.is_empty() {
        parts.push(clipped(description, 8_000));
    }
    let done_when = items(&task["doneWhen"]);
    if !done_when.is_empty() {
        let lines: Vec<_> = done_when
            .iter()
            .take(20)
            .map(|line| {
                format!(
                    "- {} {}{}",
                    done_label(line),
                    clipped(text(&line["what"]), 300),
                    review_label(line)
                )
            })
            .collect();
        parts.push(format!("Done when:\n{}", lines.join("\n")));
    }
    let reasons = items(&task["reasons"]);
    if !reasons.is_empty() {
        let lines: Vec<_> = reasons
            .iter()
            .take(20)
            .map(|reason| {
                format!(
                    "- [{}] {}: {}{}",
                    text(&reason["state"]),
                    reason_kind(reason),
                    clipped(text(&reason["what"]), 300),
                    detail(&clipped(text(&reason["why"]), 300))
                )
            })
            .collect();
        parts.push(format!("Decisions and assumptions:\n{}", lines.join("\n")));
    }
    let ancestors = items(&bundle["ancestors"]);
    if !ancestors.is_empty() {
        let chain: Vec<_> = ancestors
            .iter()
            .take(8)
            .map(|ancestor| {
                let mut entry = format!(
                    "{} ({})",
                    clipped(text(&ancestor["title"]), 200),
                    text(&ancestor["id"])
                );
                let open: Vec<_> = items(&ancestor["doneWhen"])
                    .iter()
                    .filter(|line| matches!(text(&line["state"]), "open" | "failed"))
                    .take(8)
                    .map(|line| clipped(text(&line["what"]), 200))
                    .collect();
                if !open.is_empty() {
                    entry.push_str(&format!(" (done when: {})", open.join("; ")));
                }
                entry
            })
            .collect();
        parts.push(format!("This serves: {}", chain.join(" → ")));
    }
    let references = items(&params["taskReferences"]);
    if !references.is_empty() {
        let refs: Vec<_> = references
            .iter()
            .take(12)
            .map(|reference| clipped(text(reference), 160))
            .collect();
        parts.push(format!("References: {}", refs.join("; ")));
    }
    Some(clipped(&parts.join("\n\n"), MAX_PROMPT_UNITS))
}

fn section_reason_state(reason: &Value) -> &str {
    match (text(&reason["kind"]), text(&reason["state"])) {
        ("decision", "made") => "made",
        ("decision", _) => "waiting",
        (_, "held") => "held",
        (_, "broke") => "broke",
        _ => "open",
    }
}

fn task_section(bundle: &Value) -> String {
    let task = &bundle["task"];
    let ancestors = items(&bundle["ancestors"]);
    let description = task["description"]
        .as_str()
        .unwrap_or("No description provided.");
    let mut done_when = items(&task["doneWhen"]);
    if done_when.is_empty()
        && let Some(root) = ancestors.first()
    {
        done_when = items(&root["doneWhen"]);
    }
    let mut lines = vec![
        "## Task".to_owned(),
        String::new(),
        format!("**Title:** {}", text(&task["title"])),
        format!("**Task ID:** `{}`", text(&task["id"])),
        format!("**Description:** {description}"),
        String::new(),
        "### Done When".to_owned(),
        String::new(),
    ];
    if done_when.is_empty() {
        lines.push("Not specified.".to_owned());
    }
    lines.extend(done_when.iter().map(|line| {
        format!(
            "- {} {}{}{}",
            done_label(line),
            text(&line["what"]),
            review_label(line),
            detail(text(&line["how"]))
        )
    }));
    lines.push(String::new());
    let reasons = items(&task["reasons"]);
    if !reasons.is_empty() {
        lines.extend(["### Decisions and Assumptions".to_owned(), String::new()]);
        lines.extend(reasons.iter().map(|reason| {
            format!(
                "- [{}] {}: {}{}",
                section_reason_state(reason),
                reason_kind(reason),
                text(&reason["what"]),
                detail(text(&reason["why"]))
            )
        }));
        lines.push(String::new());
    }
    lines.extend([
        "Record the decisions you make and the assumptions you rely on in this task's `reasons`. Mark an assumption held or broke once you have checked it.".to_owned(),
        String::new(),
    ]);
    if !ancestors.is_empty() {
        lines.extend(["### Context".to_owned(), String::new()]);
        lines.extend(ancestors.iter().map(|ancestor| {
            format!(
                "- **{}** (`{}`){}",
                text(&ancestor["title"]),
                text(&ancestor["id"]),
                detail(text(&ancestor["description"]))
            )
        }));
        lines.push(String::new());
    }
    lines.join("\n")
}

pub(crate) fn trim_notes(notes: &str) -> &str {
    // ECMAScript trim includes the BOM and excludes NEL.
    notes.trim_matches(|ch: char| ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{85}'))
}

pub fn section(bundle: &Value, extras: &Value) -> String {
    if bundle["kind"] != "task" {
        return String::new();
    }
    let mut output = task_section(&bound(bundle));
    let refs = items(&extras["taskReferences"]);
    if !refs.is_empty() {
        output.push_str("\n\n## Explicit references\n");
        for item in refs.iter().take(20) {
            output.push_str("\n- ");
            output.push_str(&clipped(text(item), 200));
        }
    }
    let notes = trim_notes(text(&extras["taskNotes"]));
    if !notes.is_empty() {
        output.push_str("\n\n## Task notes\n\n");
        output.push_str(&clipped(notes, 2000));
    }
    let handover = trim_notes(text(&bundle["handoverNotes"]));
    if !handover.is_empty() {
        output.push_str("\n\n## Handover notes\n\n");
        output.push_str(&clipped(handover, 4_000));
    }
    clipped(&output, MAX_PROMPT_UNITS)
}
