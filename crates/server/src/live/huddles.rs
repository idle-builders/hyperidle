use super::*;
use crate::changes::{Error as Unsaved, Said};
use hyperidle_pg::Error;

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

// What one person's signals take in the table: as much as waits for one connection.
const SIGNAL_BYTES: i64 = MAX_QUEUED_BYTES as i64;
const SIGNAL_ROWS: i64 = TOPIC_CAPACITY as i64;

impl Inbox {
    /// Keeps a signal and tells every copy, without the content. The sender's oldest rows go
    /// past the bounds.
    pub(super) async fn keep_signal(
        &self,
        from: &str,
        to: &str,
        huddle: &str,
        frame: &str,
        hash: &str,
    ) -> Result<(), Error> {
        let sql = "WITH old AS (DELETE FROM signals WHERE id IN (
                SELECT id FROM (
                    SELECT id, sum(octet_length(frame)) OVER newest AS bytes,
                        row_number() OVER newest AS nth
                    FROM signals WHERE sender=$1 WINDOW newest AS (ORDER BY id DESC)) kept
                WHERE bytes + octet_length($4::text) > $5 OR nth >= $6 ORDER BY id)),
            new AS (INSERT INTO signals(sender,recipient,huddle_id,frame,sender_hash)
                VALUES($1,$2,$3,$4,$7) RETURNING id)
            SELECT pg_notify('hyperidle_' || quote_ident(current_schema())::regnamespace::oid,
                json_build_array(id,$2::text,$3::text)::text) FROM new";
        let _turn = self.signal_writes.lock().await;
        let db = self.db.read().await;
        db.execute(
            sql,
            &[
                &from,
                &to,
                &huddle,
                &frame,
                &SIGNAL_BYTES,
                &SIGNAL_ROWS,
                &hash,
            ],
        )
        .await?;
        Ok(())
    }

    /// Takes a person out of a call, with what the button announces, unless they gave a sign in
    /// the last `silent` seconds.
    pub(super) async fn take_out(
        &self,
        huddle: &str,
        actor: &str,
        silent: i32,
        join: i64,
    ) -> Result<(), Unsaved> {
        let mut db = self.db.write().await;
        let tx = db.transaction().await?;
        // The conversation and the message first, then the row, as joining does.
        let row = tx
            .query_opt(
                "SELECT t.id,m.payload,m.deleted_at IS NULL AND m.redacted_at IS NULL
                 FROM threads t JOIN messages m ON m.thread_id=t.id
                 WHERE m.id=$1 AND m.type='huddle' FOR UPDATE",
                &[&huddle],
            )
            .await?;
        // Looked at again under the lock: a renewal or a new join wins.
        let gone = tx
            .execute(
                "DELETE FROM huddle_presence WHERE huddle_id=$1 AND user_id=$2
                 AND join_id=$4
                 AND seen <= clock_timestamp() - $3::int * interval '1 second'",
                &[&huddle, &actor, &silent, &join],
            )
            .await?;
        if gone == 0
            || self
                .open()
                .all
                .values()
                .any(|c| c.actor == actor && c.huddle.as_ref().is_some_and(|(id, _)| id == huddle))
        {
            tx.rollback().await?;
            return Ok(());
        }
        let mut said = Said::default();
        if let Some(row) = row
            && row.try_get(2)?
            && live(row.try_get(1)?).is_some_and(|h| joined(&h, actor))
        {
            said.event(crate::adjust::leave(&tx, actor, row.try_get(0)?, huddle, &now()).await?);
        }
        Ok(self.commit(tx, said).await?)
    }
}
