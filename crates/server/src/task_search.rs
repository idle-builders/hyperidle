use hyperidle_domain::needs::{Need, TaskMessage, compute_task_need};
use serde_json::Value;
use std::collections::HashMap;
use tokio_postgres::{Client, Error};

pub async fn annotate(db: &Client, actor: &str, tasks: &mut [Value]) -> Result<(), Error> {
    let threads = tasks
        .iter()
        .filter_map(|t| t["threadId"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let visible = crate::visibility::threads(db, actor, &threads)
        .await?
        .into_iter()
        .collect::<Vec<_>>();
    let asks = if visible.is_empty() {
        Vec::new()
    } else {
        db.query(
            "SELECT DISTINCT thread_id,type FROM messages
             WHERE thread_id=ANY($1) AND resolved_at IS NULL
             AND type IN ('review','questionnaire')",
            &[&visible],
        )
        .await?
    };
    let mut by_thread = HashMap::<&str, Vec<TaskMessage>>::new();
    for row in &asks {
        by_thread
            .entry(row.try_get(0)?)
            .or_default()
            .push(TaskMessage {
                kind: row.try_get(1)?,
                resolved_at: None,
            });
    }
    for task in tasks {
        let cards = task["threadId"]
            .as_str()
            .and_then(|id| by_thread.get(id))
            .map_or(&[][..], Vec::as_slice);
        task["need"] = match compute_task_need(task["state"].as_str().unwrap_or_default(), cards) {
            Some(Need::Input) => "input".into(),
            Some(Need::Review) => "review".into(),
            Some(Need::Stuck) => "stuck".into(),
            None => Value::Null,
        };
    }
    Ok(())
}
