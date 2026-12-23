use hyperidle_domain::needs::{ThreadMessage, compute_thread_need};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio_postgres::{Error, Transaction};

pub async fn list(tx: &Transaction<'_>, actor: &str, input: &Value) -> Result<Value, Error> {
    let human: bool = tx
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND kind='human')",
            &[&actor],
        )
        .await?
        .try_get(0)?;
    let limit = input["limit"].as_f64().unwrap_or(20.) as usize;
    let size = (2 * limit).clamp(25, 100);
    let mut before = input.get("before").and_then(|v| {
        Some((
            v["createdAt"].as_str()?.to_owned(),
            v["messageId"].as_str()?.to_owned(),
        ))
    });
    let mut items = Vec::new();
    let mut access = HashMap::<String, bool>::new();
    while items.len() <= limit {
        let cursor = before.as_ref().map(|(at, id)| (at.as_str(), id.as_str()));
        let batch = crate::request_rows::batch(tx, actor, human, cursor, size as i64).await?;
        let mut ids = Vec::new();
        for row in &batch {
            if access.contains_key(&row.thread_id) {
                continue;
            }
            ids.push(row.thread_id.clone());
        }
        ids.sort_unstable();
        ids.dedup();
        let allowed = crate::visibility::threads(tx, actor, &ids).await?;
        for id in ids {
            let visible = allowed.contains(&id);
            access.insert(id, visible);
        }
        let more = batch.len() == size;
        before = batch
            .last()
            .map(|row| (row.created_at.clone(), row.message_id.clone()));
        for row in batch {
            if access.get(&row.thread_id) != Some(&true) {
                continue;
            }
            let message = ThreadMessage {
                kind: &row.kind,
                sender_id: &row.sender_id,
                sender_is_agent: false,
                reviewer: (row.kind == "review")
                    .then_some(row.reviewer.as_deref())
                    .flatten()
                    .filter(|s| !s.is_empty()),
            };
            if compute_thread_need(actor, &[message]).is_none() {
                continue;
            }
            let task_id = (row.kind == "review").then_some(row.task_id).flatten();
            items.push(json!({
                "messageId": row.message_id,
                "threadId": row.thread_id,
                "kind": row.kind,
                "senderId": row.sender_id,
                "title": row.title,
                "createdAt": row.created_at,
                "taskId": task_id,
            }));
            if items.len() > limit {
                break;
            }
        }
        if !more {
            break;
        }
    }
    let next = if items.len() > limit {
        items.pop();
        items.last().map(cursor_for)
    } else {
        None
    };
    Ok(json!({"items":items,"next":next}))
}

fn cursor_for(v: &Value) -> Value {
    json!({"createdAt":v["createdAt"],"messageId":v["messageId"]})
}
