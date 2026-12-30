use crate::changes::Said;
use crate::effects::{self, Effect};
use hyperidle_pg::{Error, Transaction};
use serde_json::Value;

/// The receipt, session, and task accounting share the same commit.
/// A late non-terminal report may carry usage but cannot reopen a session.
pub async fn record(
    tx: Transaction<'_>,
    agent: &str,
    input: &Value,
    now: &str,
) -> Result<Option<Value>, Error> {
    let text = |key: &str| input[key].as_str();
    let id = text("id").unwrap();
    let state = text("state").unwrap();
    // As text: one too large for the column fails in the database, as it did before.
    let attempt = input["attempt"].as_f64().map(|n| n.to_string());
    const UPSERT: &str = "INSERT INTO agent_sessions AS s
 (id,agent_id,task_id,thread_id,state,outcome,attempt,failure_reason,handover_notes,
 queued_at,started_at,ended_at,received_report_ids)
 VALUES ($1,$2,$3,$4,$5,$6,COALESCE($7::text::int,1),$8,$9,
 CASE WHEN $5='queued' THEN $10::text END,
 CASE WHEN $5='running' THEN $10 END,
 CASE WHEN $5='ended' THEN $10 END,
 array_remove(ARRAY[$11::text],NULL))
 ON CONFLICT (id) DO UPDATE SET
 state=CASE WHEN s.state='ended' THEN s.state ELSE EXCLUDED.state END,
 outcome=CASE WHEN s.state='ended' THEN s.outcome ELSE EXCLUDED.outcome END,
 attempt=CASE WHEN s.state='ended' THEN s.attempt ELSE COALESCE($7::text::int,s.attempt) END,
 failure_reason=CASE WHEN s.state='ended' THEN s.failure_reason ELSE EXCLUDED.failure_reason END,
 handover_notes=CASE WHEN s.state='ended' THEN s.handover_notes ELSE EXCLUDED.handover_notes END,
 started_at=CASE WHEN s.state='ended' THEN s.started_at ELSE COALESCE(EXCLUDED.started_at,s.started_at) END,
 ended_at=COALESCE(EXCLUDED.ended_at,s.ended_at),
 received_report_ids=s.received_report_ids || EXCLUDED.received_report_ids
 WHERE s.agent_id=EXCLUDED.agent_id AND NOT (s.state='ended' AND EXCLUDED.state='ended')
 AND ($11 IS NULL OR NOT ($11=ANY(s.received_report_ids)))";
    let applied = match tx
        .execute(
            UPSERT,
            &[
                &id,
                &agent,
                &text("taskId"),
                &text("threadId"),
                &state,
                &text("outcome"),
                &attempt,
                &text("failureReason"),
                &text("handoverNotes"),
                &now,
                &text("reportId"),
            ],
        )
        .await
    {
        Ok(count) => count == 1,
        Err(err) => {
            let _ = tx.rollback().await;
            return Err(err);
        }
    };
    let row = match tx
        .query_opt(
            &format!(
                "SELECT {} FROM agent_sessions WHERE id=$1 AND agent_id=$2",
                crate::sessions::PROJECTION
            ),
            &[&id, &agent],
        )
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => {
            tx.rollback().await?;
            return Ok(None);
        }
        Err(err) => {
            let _ = tx.rollback().await;
            return Err(err);
        }
    };
    let session: Value = serde_json::from_str(row.try_get(0)?).expect("PostgreSQL JSON");
    if applied
        && let Some(task) = text("taskId")
        && let Err(err) = effects::apply(
            &tx,
            Effect {
                task,
                agent,
                state,
                current: session["state"].as_str().unwrap(),
                outcome: text("outcome"),
                tokens: text("tokensJson"),
                now,
            },
        )
        .await
    {
        let _ = tx.rollback().await;
        return Err(err);
    }
    let mut said = Said::default();
    if applied {
        said.changed("sessions:running".into());
        for (name, kind) in [("taskId", "task"), ("threadId", "thread")] {
            if let Some(id) = session[name].as_str().filter(|s| !s.is_empty()) {
                said.changed(format!("{kind}:{id}"));
            }
        }
    }
    said.commit(tx).await?;
    Ok(Some(session))
}
