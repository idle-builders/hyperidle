use super::*;
use tokio_postgres::Error;

pub(super) struct Signal {
    pub from: String,
    pub to: String,
    pub huddle_id: String,
    pub frame: Value,
}

fn live(payload: &str) -> Option<Value> {
    let raw: Value = serde_json::from_str(payload).ok()?;
    if raw["redacted"] == true {
        return None;
    }
    let h = crate::adjust_message::parse_huddle(&raw)?;
    h["endedAt"].is_null().then_some(h)
}
fn joined(h: &Value, id: &str) -> bool {
    h["people"].as_array().is_some_and(|people| {
        people
            .iter()
            .any(|p| p["id"] == id && p["leftAt"].is_null())
    })
}
pub(crate) async fn speaking(
    tx: &tokio_postgres::Transaction<'_>,
    id: &str,
    actor: &str,
) -> Result<bool, Error> {
    let Some(row) = tx
        .query_opt(
            "SELECT payload FROM messages WHERE id=$1 AND type='huddle' AND deleted_at IS NULL AND redacted_at IS NULL FOR SHARE",
            &[&id],
        )
        .await?
    else {
        return Ok(false);
    };
    Ok(live(row.try_get(0)?).is_some_and(|h| joined(&h, actor)))
}
pub(super) async fn allowed(db: &Client, id: &str, from: &str, to: &str) -> Result<bool, Error> {
    let Some(row)=db.query_opt("SELECT thread_id,payload FROM messages WHERE id=$1 AND type='huddle' AND deleted_at IS NULL AND redacted_at IS NULL",&[&id]).await? else{return Ok(false)};
    let Some(h) = live(row.try_get(1)?) else {
        return Ok(false);
    };
    let topic = format!("thread:{}", row.try_get::<_, &str>(0)?);
    Ok(joined(&h, from)
        && joined(&h, to)
        && crate::visibility::topic(db, from, &topic).await?
        && crate::visibility::topic(db, to, &topic).await?)
}

const OPEN: &str = "SELECT id,thread_id,payload FROM messages WHERE type='huddle' AND deleted_at IS NULL AND redacted_at IS NULL AND CASE WHEN pg_input_is_valid(payload,'jsonb') THEN (payload::jsonb->'endedAt'='null'::jsonb AND payload::jsonb->'redacted' IS DISTINCT FROM 'true'::jsonb) ELSE false END";

impl Inbox {
    /// Called by the standalone server before accepting connections.
    pub async fn end_abandoned_huddles(&self) -> Result<(), Error> {
        let mut db = self.db.write().await;
        let tx = db.transaction().await?;
        let at = json!(now());
        for row in tx.query(&format!("{OPEN} FOR UPDATE"), &[]).await? {
            let Some(mut h) = live(row.try_get(2)?) else {
                continue;
            };
            for p in h["people"].as_array_mut().unwrap() {
                if p["leftAt"].is_null() {
                    p["leftAt"] = at.clone()
                }
            }
            h["endedAt"] = at.clone();
            tx.execute(
                "UPDATE messages SET payload=$1 WHERE id=$2",
                &[&h.to_string(), &row.try_get::<_, &str>(0)?],
            )
            .await?;
        }
        tx.commit().await
    }

    pub(super) async fn leave_huddles(&self, actor: &str) -> Result<(), Error> {
        let reconnected = || {
            self.connections
                .lock()
                .unwrap()
                .get(actor)
                .is_some_and(|(all, runners)| all > runners)
        };
        if reconnected() {
            return Ok(());
        }
        let mut db = self.db.write().await;
        if reconnected() {
            return Ok(());
        }
        for row in db.query(OPEN, &[]).await? {
            if !live(row.try_get(2)?).is_some_and(|h| joined(&h, actor)) {
                continue;
            }
            if reconnected() {
                break;
            }
            let input = json!({"id":row.try_get::<_,&str>(1)?,"message":{"id":row.try_get::<_,&str>(0)?,"huddle":"leave"}});
            let tx = db.transaction().await?;
            match crate::adjust::write(&tx, actor, &input, &now(), false).await {
                Ok(saved) => {
                    tx.commit().await?;
                    for event in saved.events {
                        event.publish(self)
                    }
                }
                Err(_) => tx.rollback().await?,
            }
        }
        Ok(())
    }
}
