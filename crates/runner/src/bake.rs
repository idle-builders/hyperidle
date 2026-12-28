use serde_json::{Map, Value, json};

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
            .map(|ancestor| pick(ancestor, &["id", "title", "description", "doneWhen"]))
            .collect();
        request["contextBundle"] = json!({
            "kind": "task",
            "task": pick(row, &["id", "title", "description", "state", "doneWhen", "reasons"]),
            "ancestors": ancestors,
            "agent": pick(me, &["id", "name", "role"]),
            "team": pick(team, &["id", "name"]),
            "documents": documents(docs),
            "handoverNotes": notes,
        });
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
        for (slot, parent, id, binding) in [
            ("ordinary", None, None, None),
            ("skill", None, None, None),
            ("rule", None, None, None),
            (
                "agent_file",
                Some("agent"),
                Some("agent-xyz"),
                Some("agent-xyz"),
            ),
            ("agent_file", None, None, None),
            ("agent_file", Some("routine"), Some("routine-1"), None),
            ("prompt", Some("routine"), Some("routine-1"), None),
        ] {
            let baked = documents(&[json!({"slot":slot,"parentKind":parent,"parentId":id})]);
            assert_eq!(baked[0]["slot"], slot);
            assert_eq!(baked[0].get("agentBindingId"), Some(&json!(binding)));
        }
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
    fn projects_task_context() {
        let me = json!({"id":"a", "teams":[{"id":"home"}, {"id":"t", "name":"Team"}]});
        let view = json!({
            "task": {
                "id":"x", "title":"Task", "teamId":"t", "threadId":"q",
                "description":"<p>shown</p>", "descriptionFormat":"html", "notes":"not sent"
            },
            "ancestors":[{"id":"h", "description":"<b>goal</b>", "descriptionFormat":"html"}]
        });
        let request = task(&me, &view, &[], Some("handover"));
        assert_eq!(request["callingThreadId"], "q");
        assert_eq!(request["sourceCorrelation"]["threadId"], "q");
        let context = &request["contextBundle"];
        assert_eq!(context["team"], json!({"id":"t", "name":"Team"}));
        assert_eq!(context["task"]["description"], "<p>shown</p>");
        assert_eq!(
            context["ancestors"],
            json!([{"id":"h", "description":"<b>goal</b>"}])
        );
        assert_eq!(context["handoverNotes"], "handover");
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
