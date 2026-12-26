use serde_json::{Value, json};
use tokio_postgres::{Client, Error};

pub struct Search {
    pub ids: Option<Vec<String>>,
    pub team_ids: Option<Vec<String>>,
    pub agent_id: Option<String>,
}

pub async fn search(db: &Client, actor: &str, input: Search) -> Result<Vec<Value>, Error> {
    if input.ids.as_ref().is_some_and(Vec::is_empty) {
        return Ok(Vec::new());
    }
    let team_ids = input.team_ids.filter(|ids| !ids.is_empty());
    let rows = db
        .query(
            "
            WITH actor_teams AS (
                SELECT team_id FROM user_teams WHERE user_id = $1
            ), visible_workflows AS (
                SELECT id, team_id, name, paused, updated_at FROM workflows
                WHERE ($2::text[] IS NULL OR id = ANY($2))
                  AND ($3::text[] IS NULL OR team_id = ANY($3))
                  AND (NOT EXISTS (SELECT 1 FROM actor_teams)
                       OR team_id IN (SELECT team_id FROM actor_teams))
            ), visible_steps AS (
                SELECT s.*
                FROM workflow_steps s
                JOIN visible_workflows w ON w.id = s.workflow_id
            ), prompt_search AS (
                SELECT d.id, d.parent_id, d.body, d.position, d.title
                FROM documents d
                WHERE d.parent_kind = 'workflow'
                  AND d.slot = 'prompt'
                  AND d.parent_id IN (SELECT id FROM visible_steps)
                ORDER BY d.position, d.title, d.id
                LIMIT 200
            ), prompts AS (
                SELECT DISTINCT ON (parent_id) id, parent_id, body
                FROM prompt_search
                ORDER BY parent_id, position DESC, title DESC, id DESC
            )
            SELECT w.id, w.team_id, w.name, w.paused, s.id AS step_id,
                   s.who, s.event, s.filter, s.schedule, s.next_run_at,
                   p.id AS document_id, p.body AS prompt
            FROM visible_workflows w
            LEFT JOIN visible_steps s ON s.workflow_id = w.id
            LEFT JOIN prompts p ON p.parent_id = s.id
            ORDER BY w.updated_at, w.name, w.id, s.position, s.id
            ",
            &[&actor, &input.ids, &team_ids],
        )
        .await?;

    let mut found: Vec<Value> = Vec::new();
    for row in rows {
        let id: &str = row.try_get("id")?;
        if found.last().is_none_or(|workflow| workflow["id"] != id) {
            found.push(json!({
                "id": id,
                "teamId": row.try_get::<_, &str>("team_id")?,
                "name": row.try_get::<_, &str>("name")?,
                "paused": row.try_get::<_, bool>("paused")?,
                "steps": [],
            }));
        }
        if let Some(step_id) = row.try_get::<_, Option<&str>>("step_id")? {
            let who = parse_json(row.try_get("who")?)
                .unwrap_or_else(|| json!({"type": "program", "program": "claude"}));
            let step = json!({
                "id": step_id,
                "who": who,
                "event": row.try_get::<_, Option<&str>>("event")?,
                "filter": parse_json(row.try_get("filter")?),
                "schedule": row.try_get::<_, Option<&str>>("schedule")?,
                "nextRunAt": row.try_get::<_, Option<&str>>("next_run_at")?,
                "prompt": row.try_get::<_, Option<&str>>("prompt")?.unwrap_or_default(),
                "documentId": row.try_get::<_, Option<&str>>("document_id")?,
            });
            found.last_mut().unwrap()["steps"]
                .as_array_mut()
                .unwrap()
                .push(step);
        }
    }

    if let Some(agent_id) = input.agent_id.as_deref().filter(|id| !id.is_empty()) {
        found.retain(|workflow| {
            workflow["steps"].as_array().unwrap().iter().any(|step| {
                let who = &step["who"];
                who["type"] == "agent" && who["agentId"] == agent_id
            })
        });
    }
    Ok(found)
}

fn parse_json(raw: Option<&str>) -> Option<Value> {
    raw.and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(|value| !value.is_null())
}
