use serde_json::{Map, Value, json};

use crate::transcript::clip_text;

const MAX_TASK_NOTES_CHARS: usize = 2_000;

fn pick(row: &Value, fields: &[&str]) -> Map<String, Value> {
    fields
        .iter()
        .filter_map(|&field| {
            row.get(field)
                .map(|value| (field.to_owned(), value.clone()))
        })
        .collect()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| (c != '\u{85}' && c.is_whitespace()) || c == '\u{feff}')
}

pub fn config(me: &Value, persona: Option<&str>) -> Value {
    let mut config = pick(me, &["kind", "status", "role"]);
    if me["run"] == true {
        config.insert("run".into(), json!(true));
        config.insert("program".into(), me["program"].clone());
    }
    config.insert("teamId".into(), me["teams"][0]["id"].clone());
    if let Some(name) = me["name"].as_str().filter(|name| !name.is_empty()) {
        config.insert("name".into(), json!(name));
    }
    if let Some(persona) = persona.filter(|persona| !persona.is_empty()) {
        config.insert("persona".into(), json!(persona));
    }
    Value::Object(config)
}

pub fn documents(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut document = pick(
                row,
                &[
                    "id",
                    "title",
                    "body",
                    "format",
                    "version",
                    "scopeKind",
                    "slot",
                ],
            );
            document.insert(
                "parentChain".into(),
                row.get("parentChain")
                    .filter(|chain| !chain.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!([])),
            );
            let binding = if row["parentKind"] == "agent" {
                &row["parentId"]
            } else {
                &Value::Null
            };
            document.insert("agentBindingId".into(), binding.clone());
            Value::Object(document)
        })
        .collect()
}

fn task_fields(row: &Value, fields: &[&str]) -> Value {
    let mut projected = pick(row, fields);
    if row["descriptionFormat"] == "html" {
        projected.insert("description".into(), Value::Null);
    }
    Value::Object(projected)
}

fn push_reference(refs: &mut Vec<String>, label: &str, value: &Value) {
    if let Some(id) = value.as_str().filter(|id| !trim(id).is_empty()) {
        refs.push(format!("{label}: {id}"));
    }
}

fn references(row: &Value, attachments: &Value) -> Vec<String> {
    let mut refs = Vec::new();
    push_reference(&mut refs, "source document", &row["sourceDocumentId"]);
    for id in list(attachments).iter().take(10) {
        push_reference(&mut refs, "attachment document", id);
    }
    if let Some(dependencies) = row["dependencies"]
        .as_str()
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(raw).ok())
    {
        for id in dependencies.iter().take(10) {
            push_reference(&mut refs, "depends on task", id);
        }
    }
    push_reference(&mut refs, "review message", &row["reviewMessageId"]);
    push_reference(&mut refs, "task thread", &row["threadId"]);
    refs
}

pub fn task(me: &Value, view: &Value, docs: &[Value], notes: Option<&str>) -> Value {
    let row = &view["task"];
    let task_id = &row["id"];
    let team_id = &row["teamId"];
    let mut correlation = pick(row, &["teamId"]);
    correlation.insert("taskId".into(), task_id.clone());
    if let Some(thread_id) = row["threadId"].as_str().filter(|id| !id.is_empty()) {
        correlation.insert("threadId".into(), json!(thread_id));
    }
    let mut request = json!({
        "defaultAgentId": me["id"],
        "sourceKind": "task",
        "sourceId": task_id,
        "streamId": format!("task:{}", task_id.as_str().unwrap_or_default()),
        "taskId": task_id,
        "teamId": team_id,
        "sourceCorrelation": correlation,
    });
    if let Some(thread_id) = row["threadId"].as_str().filter(|id| !id.is_empty()) {
        request["callingThreadId"] = json!(thread_id);
    }

    if let Some(team) = team_id.as_str().filter(|id| !id.is_empty()).and_then(|id| {
        list(&me["teams"])
            .iter()
            .find(|team| team["id"].as_str() == Some(id))
    }) {
        let ancestors: Vec<_> = list(&view["ancestors"])
            .iter()
            .map(|ancestor| task_fields(ancestor, &["id", "title", "description", "doneWhen"]))
            .collect();
        request["contextBundle"] = json!({
            "kind": "task",
            "task": task_fields(row, &["id", "title", "description", "state", "doneWhen", "reasons"]),
            "ancestors": ancestors,
            "agent": pick(me, &["id", "name", "role"]),
            "team": pick(team, &["id", "name"]),
            "documents": documents(docs),
            "handoverNotes": notes,
        });
    }

    if let Some(task_notes) = row["notes"]
        .as_str()
        .map(trim)
        .filter(|notes| !notes.is_empty())
    {
        request["taskNotes"] = json!(clip_text(task_notes, MAX_TASK_NOTES_CHARS));
    }
    let refs = references(row, &view["attachments"]);
    if !refs.is_empty() {
        request["taskReferences"] = json!(refs);
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_runnable_config_and_document_binding() {
        assert_eq!(
            config(&json!({"run":true,"program":"codex"}), None)["program"],
            "codex"
        );
        let me = json!({
            "kind": "agent", "status": "active", "role": "builder",
            "name": "", "teams": [{"id": "home"}, {"id": "other"}], "private": true
        });
        assert_eq!(
            config(&me, Some("identity")),
            json!({"kind":"agent", "status":"active", "role":"builder", "teamId":"home", "persona":"identity"})
        );
        let rows = [
            json!({"id":"bound", "parentKind":"agent", "parentId":"a", "private":true}),
            json!({"id":"shared", "parentKind":"team", "parentId":"t", "parentChain":[{"id":"parent"}]}),
        ];
        assert_eq!(
            documents(&rows),
            vec![
                json!({"id":"bound", "agentBindingId":"a", "parentChain":[]}),
                json!({"id":"shared", "agentBindingId":null, "parentChain":[{"id":"parent"}]}),
            ]
        );
    }

    #[test]
    fn projects_task_context_and_extras() {
        let me = json!({"id":"a", "teams":[{"id":"home"}, {"id":"t", "name":"Team"}]});
        let view = json!({
            "task": {
                "id":"x", "title":"Task", "teamId":"t", "threadId":"q",
                "description":"<p>hidden</p>", "descriptionFormat":"html",
                "notes": format!("  {}  ", "x".repeat(2_001)),
                "sourceDocumentId":" d ", "dependencies":"[null,\"dep\"]", "reviewMessageId":"r"
            },
            "ancestors":[{"id":"p", "description":"plain"}, {"id":"h", "description":"hidden", "descriptionFormat":"html"}],
            "attachments":[null, "attachment", "", null, null, null, null, null, null, null, "ignored"]
        });
        let request = task(&me, &view, &[], Some("handover"));
        let context = &request["contextBundle"];
        assert_eq!(context["team"], json!({"id":"t", "name":"Team"}));
        assert_eq!(context["task"]["description"], Value::Null);
        assert_eq!(
            context["ancestors"],
            json!([{"id":"p", "description":"plain"}, {"id":"h", "description":null}])
        );
        assert_eq!(context["handoverNotes"], "handover");
        assert_eq!(request["taskNotes"], format!("{}…", "x".repeat(1_999)));
        assert_eq!(
            request["taskReferences"],
            json!([
                "source document:  d ",
                "attachment document: attachment",
                "depends on task: dep",
                "review message: r",
                "task thread: q"
            ])
        );
    }

    #[test]
    fn skips_null_team_match_and_empty_thread_id() {
        let me = json!({"id":"a", "teams":[{}]});
        let view = json!({
            "task": {"id":"x", "title":"Task", "teamId":null, "threadId":""}
        });
        let request = task(&me, &view, &[], None);
        assert!(request.get("contextBundle").is_none());
        assert!(request.get("callingThreadId").is_none());
        assert!(request["sourceCorrelation"].get("threadId").is_none());
    }
}
