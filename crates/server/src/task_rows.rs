use hyperidle_pg::{Client, Error, types::ToSql};
use serde_json::Value;

const PROJECTION: &str = "SELECT json_build_object(
    'id', id,
    'parentTaskId', parent_task_id,
    'teamId', team_id,
    'ownerAgentId', owner_agent_id,
    'title', title,
    'description', description,
    'descriptionFormat', description_format,
    'doneWhen', done_when,
    'state', state,
    'dependencies', dependencies,
    'threadId', thread_id,
    'notes', notes,
    'createdAt', created_at,
    'updatedAt', updated_at,
    'outcomeVerdict', outcome_verdict,
    'outcomeSummary', outcome_summary,
    'outcomeRecordedAt', outcome_recorded_at,
    'outcomeRecordedBy', outcome_recorded_by,
    'tokensActualJson', tokens_actual_json,
    'sourceDocumentId', source_document_id,
    'completedAt', completed_at,
    'position', position,
    'reasons', reasons,
    'paused', paused,
    'startedBy', started_by,
    'workflowId', workflow_id,
    'workflowStepId', workflow_step_id,
    'reviewMessageId', review_message_id,
    'archivedAt', archived_at,
    'need', NULL
)::text FROM tasks";

const SIBLING_ORDER: &str = "ORDER BY position, created_at, id";

pub async fn rows(db: &Client, input: &Value) -> Result<Vec<Value>, Error> {
    let thread = input["threadId"].as_str();
    let limit = input["limit"].as_f64().map(|value| value as i64);
    let records = if let Some(ids) = input["ids"].as_array() {
        let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        db.query(
            &format!(
                "{PROJECTION} WHERE id = ANY($1) AND ($2::text IS NULL OR thread_id = $2)
                      {SIBLING_ORDER}"
            ),
            &[&ids, &thread],
        )
        .await?
    } else if let Some(text) = input["text"].as_str() {
        let mut escaped = String::with_capacity(text.len());
        for character in text.chars() {
            if matches!(character, '\\' | '%' | '_') {
                escaped.push('\\');
            }
            escaped.push(character);
        }

        db.query(
            &format!(
                r"{PROJECTION}
                WHERE (title ILIKE $1 ESCAPE E'\\'
                    OR description ILIKE $1 ESCAPE E'\\'
                    OR done_when ILIKE $1 ESCAPE E'\\')
                  AND ($2::text IS NULL OR thread_id = $2)
                  AND (NOT $3::boolean OR state <> 'killed')
                ORDER BY CASE WHEN title ILIKE $4 ESCAPE E'\\' THEN 0
                              WHEN title ILIKE $5 ESCAPE E'\\' THEN 1
                              ELSE 2 END, created_at DESC, id
                LIMIT $6"
            ),
            &[
                &format!("%{escaped}%"),
                &thread,
                &input["excludeKilled"].as_bool().unwrap_or(false),
                &format!("{escaped}%"),
                &format!("% {escaped}%"),
                &limit.unwrap_or(50),
            ],
        )
        .await?
    } else {
        let parent = input["parentTaskId"].as_str();
        let owner = input["ownerAgentId"].as_str();
        let starter = input["startedBy"].as_str();
        let state = input["state"].as_str();
        let team = input["teamId"].as_str();
        let params: &[&(dyn ToSql + Sync)] = &[
            &input.get("parentTaskId").is_some(),
            &parent,
            &owner,
            &starter,
            &state,
            &team,
            &thread,
            &limit,
        ];
        db.query(
            &format!(
                "{PROJECTION}
                WHERE (NOT $1::boolean OR parent_task_id IS NOT DISTINCT FROM $2::text)
                  AND ($3::text IS NULL OR owner_agent_id = $3)
                  AND ($4::text IS NULL OR started_by = $4)
                  AND ($5::text IS NULL OR state = $5)
                  AND ($6::text IS NULL OR team_id = $6)
                  AND ($7::text IS NULL OR thread_id = $7)
                {SIBLING_ORDER} LIMIT $8"
            ),
            params,
        )
        .await?
    };

    // Exclusions apply to the selected page without filling any resulting gaps.
    let excluded: std::collections::HashSet<&str> = input["excludeIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut result = Vec::new();
    for record in records {
        let raw: &str = record.try_get(0)?;
        let mut task: Value = serde_json::from_str(raw).expect("Postgres returned a JSON object");
        if task["id"].as_str().is_some_and(|id| excluded.contains(id)) {
            continue;
        }
        task["doneWhen"] = Value::Array(criteria(task["doneWhen"].as_str()));
        task["reasons"] = Value::Array(parse_lines(task["reasons"].as_str(), reason));
        result.push(task);
    }
    Ok(result)
}

pub(crate) fn criteria(raw: Option<&str>) -> Vec<Value> {
    parse_lines(raw, done_when_line)
}
fn parse_lines(raw: Option<&str>, parse: fn(Value) -> Option<Value>) -> Vec<Value> {
    let lines = raw.and_then(|raw| serde_json::from_str::<Vec<Value>>(raw).ok());
    lines.into_iter().flatten().filter_map(parse).collect()
}

fn done_when_line(line: Value) -> Option<Value> {
    if !matches!(line["by"].as_str(), Some("check" | "review"))
        || !matches!(line["state"].as_str(), Some("open" | "met" | "failed"))
    {
        return None;
    }
    project_line(line, "by", "how")
}

fn reason(line: Value) -> Option<Value> {
    match (line["kind"].as_str(), line["state"].as_str()) {
        (Some("decision"), Some("made" | "waiting"))
        | (Some("assumption"), Some("held" | "open" | "broke")) => {
            project_line(line, "kind", "why")
        }
        _ => None,
    }
}

fn project_line(mut line: Value, kind: &str, detail: &str) -> Option<Value> {
    line["id"].as_str()?;
    if line["what"].as_str()?.is_empty() {
        return None;
    }
    let detail_value = line.get(detail)?;
    if !detail_value.is_string() && !detail_value.is_null() {
        return None;
    }
    let fields = line.as_object_mut()?;
    Some(Value::Object(
        ["id", "what", kind, "state", detail]
            .into_iter()
            .map(|key| (key.to_owned(), fields.remove(key).expect("validated field")))
            .collect(),
    ))
}
