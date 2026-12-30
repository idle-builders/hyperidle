use crate::{
    Inbox,
    changes::{Effects, Error, Said, alone},
    workflow_edit::{self, Trigger},
};
use hyperidle_pg::Transaction;
use serde_json::{Value, json};

// Check scope both when the change happens and before firing.
const HOSTS: &str =
    "LEFT JOIN threads h ON c.object='thread' AND h.id=c.object_id AND h.deleted_at IS NULL
 LEFT JOIN documents d ON (c.object='document' AND d.id=c.object_id)
 OR (h.host_kind='document' AND d.id=h.host_id)";
const REACH: &str = "CASE
 WHEN c.object='task' THEN EXISTS(SELECT FROM tasks task WHERE task.id=c.object_id AND task.team_id=w.team_id)
 WHEN c.object='document' OR h.host_kind='document' THEN d.scope_kind='factory' OR (d.scope_kind='team' AND d.scope_id=w.team_id)
 WHEN c.object='thread' THEN h.host_kind='factory' OR (h.host_kind='team' AND h.host_id=w.team_id)
 WHEN c.object='user' THEN EXISTS(SELECT FROM users WHERE id=c.object_id)
 AND (NOT EXISTS(SELECT FROM user_teams WHERE user_id=c.object_id)
 OR EXISTS(SELECT FROM user_teams WHERE user_id=c.object_id AND team_id=w.team_id))
 ELSE false END";

// Record only steps listening at write time. A newly created workflow must
// never pick up an earlier change after a restart.
/// Says whether anything now waits for delivery.
pub async fn enqueue(tx: &Transaction<'_>, change: &str) -> Result<bool, hyperidle_pg::Error> {
    let queued = tx
        .execute(
            &format!(
                "INSERT INTO pending_workflow_events(change_id,step_id)
 SELECT c.id,s.id FROM changes c JOIN workflow_steps s ON s.event=c.object||'.'||c.kind
 JOIN workflows w ON w.id=s.workflow_id
 {HOSTS}
 WHERE c.id=$1 AND {REACH} AND NOT w.paused AND s.created_at<c.at
 AND NOT (c.object IN ('task','thread') AND c.kind='created' AND c.actor='system:propagation')
 ORDER BY w.id,s.position,s.id"
            ),
            &[&change],
        )
        .await?;
    Ok(queued > 0)
}

async fn deliver(tx: &Transaction<'_>, sequence: i64) -> Result<Option<Effects>, Error> {
    let Some(row)=tx.query_opt(&format!(r#"SELECT s.id,s.filter,s.who,w.id,c.actor,c.object_id,c."before",c."after",
 t.workflow_id,t.workflow_step_id,t.started_by,
 EXISTS(SELECT FROM tasks held WHERE held.owner_agent_id=c.actor AND held.workflow_id=w.id AND held.created_at<=c.at
 AND (held.state NOT IN ('done','killed') OR held.updated_at>=c.at)),
 c.object,c.kind
 FROM pending_workflow_events p
 JOIN changes c ON c.id=p.change_id
 JOIN workflow_steps s ON s.id=p.step_id AND s.event=c.object||'.'||c.kind
 JOIN workflows w ON w.id=s.workflow_id AND NOT w.paused
 {HOSTS}
 LEFT JOIN LATERAL (
 SELECT * FROM tasks x WHERE (c.object='task' AND x.id=c.object_id)
 OR (c.object='thread' AND x.thread_id=c.object_id AND (x.workflow_id IS NOT NULL OR x.started_by='system:propagation'))
 ORDER BY position,created_at,id LIMIT 1
 ) t ON true
 WHERE p.sequence=$1 AND {REACH}
 FOR SHARE OF s,w NOWAIT"#),&[&sequence]).await? else{return Ok(None)};
    let side = |i: usize| -> Result<Value, Error> {
        Ok(row
            .try_get::<_, Option<&str>>(i)?
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default())
    };
    let id: &str = row.try_get(5)?;
    if !crate::event_rules::matches(
        row.try_get(1)?,
        row.try_get(2)?,
        row.try_get(3)?,
        row.try_get(4)?,
        id,
        &side(6)?,
        &side(7)?,
        row.try_get(8)?,
        row.try_get(9)?,
        row.try_get(10)?,
        row.try_get(11)?,
    ) {
        return Ok(None);
    }
    let object: &str = row.try_get(12)?;
    let kind: &str = row.try_get(13)?;
    let why = format!("{object}.{kind} on {object} {id}");
    let (_, effects) = workflow_edit::fire(
        tx,
        row.try_get(0)?,
        Trigger::Event(&why),
        &crate::timestamp(std::time::SystemTime::now()),
    )
    .await?;
    Ok(Some(effects))
}

#[derive(Debug)]
pub struct DeliveryFailed;
impl From<hyperidle_pg::Error> for DeliveryFailed {
    fn from(_: hyperidle_pg::Error) -> Self {
        Self
    }
}
impl Inbox {
    /// Consume a bounded batch. A crash before commit leaves both the delivery and task unchanged.
    pub async fn process_events(&self) -> Result<usize, DeliveryFailed> {
        let mut count = 0;
        let mut failed = false;
        for i in 0..64 {
            let mut db = self.db.write().await;
            let tx = db.transaction().await?;
            let Some(row)=tx.query_opt("SELECT sequence FROM pending_workflow_events WHERE retry_at<=now() ORDER BY retry_at,sequence LIMIT 1 FOR UPDATE SKIP LOCKED",&[]).await? else{
 tx.rollback().await?;break
 };
            let sequence: i64 = row.try_get(0)?;
            // Refused deliveries are final (matching the old server); only unavailable
            // ones (lock contention, transient DB errors, or a server stop before commit) retry.
            let effects = match alone(&tx, deliver(&tx, sequence)).await? {
                Ok(effects) => {
                    tx.execute(
                        "DELETE FROM pending_workflow_events WHERE sequence=$1",
                        &[&sequence],
                    )
                    .await?;
                    effects
                }
                Err(Error::Problems(problems)) => {
                    hyperidle_domain::log::warn(
                        "workflow.events",
                        "event delivery refused",
                        json!({"problems": problems}),
                    );
                    tx.execute(
                        "DELETE FROM pending_workflow_events WHERE sequence=$1",
                        &[&sequence],
                    )
                    .await?;
                    None
                }
                Err(Error::Unavailable) => {
                    tx.execute("UPDATE pending_workflow_events SET retry_at=now()+interval '30 seconds' WHERE sequence=$1",&[&sequence]).await?;
                    failed = true;
                    None
                }
            };
            let mut said = Said::default();
            if let Some(effects) = effects {
                said.effects(effects);
                count += 1;
            }
            self.commit(tx, said).await?;
            drop(db);
            if i == 63 {
                self.ready.notify_one();
            }
        }
        if failed {
            Err(DeliveryFailed)
        } else {
            Ok(count)
        }
    }
}

impl Inbox {
    /// Sweep at startup and after missed signals from another host.
    pub async fn run_events_until(&self, mut stop: tokio::sync::oneshot::Receiver<()>) {
        loop {
            if self.process_events().await.is_err() {
                hyperidle_domain::log::error(
                    "workflow.events",
                    "event delivery failed",
                    Value::Null,
                );
                if self.db.read().await.is_closed() {
                    break;
                }
            }
            tokio::select! {
                biased;
                _=&mut stop=>break,
                _=self.ready.notified()=>{},
                _=tokio::time::sleep(std::time::Duration::from_secs(30))=>{}
            }
        }
    }
}
