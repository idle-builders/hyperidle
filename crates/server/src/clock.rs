use crate::changes::Said;
use hyperidle_pg::{Client, Error, Transaction};
use std::time::SystemTime;

async fn run_step<T, E: From<Error>>(
    db: &mut Client,
    row: hyperidle_pg::Row,
    now: SystemTime,
    stamp: &str,
    fire: &mut impl AsyncFnMut(&Transaction<'_>, String) -> Result<T, E>,
    said: &mut impl FnMut(T) -> Said,
) -> Result<bool, E> {
    let id: String = row.try_get(0)?;
    let schedule: &str = row.try_get(1)?;
    let expected: &str = row.try_get(2)?;
    let next = crate::cron::next_run(schedule, now)
        .ok()
        .map(crate::timestamp);
    let tx = db.transaction().await?;
    let claimed = tx
        .execute(
            "UPDATE workflow_steps s SET next_run_at=$4,updated_at=$5
             WHERE s.id=$1 AND s.next_run_at=$2 AND s.schedule=$3
             AND EXISTS (SELECT FROM workflows w WHERE w.id=s.workflow_id AND NOT w.paused)",
            &[&id, &expected, &schedule, &next, &stamp],
        )
        .await?;
    if claimed != 1 {
        tx.rollback().await?;
        return Ok(false);
    }
    // A step that fails to start has had its run: the next one is at the next time.
    let fired = crate::changes::alone(&tx, fire(&tx, id)).await?;
    match fired {
        Ok(value) => {
            said(value).commit(tx).await?;
            Ok(true)
        }
        Err(error) => {
            tx.commit().await?;
            Err(error)
        }
    }
}

/// Claims each due step and has `fire` write what it starts in the claim's transaction.
/// `said` puts what was written into words, told as it commits.
async fn tick<T, E: From<Error>>(
    db: &mut Client,
    now: SystemTime,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<T, E>,
    mut said: impl FnMut(T) -> Said,
) -> Result<usize, E> {
    let stamp = crate::timestamp(now);
    let due = db
        .query(
            "SELECT s.id,s.schedule,s.next_run_at FROM workflow_steps s
             JOIN workflows w ON w.id=s.workflow_id
             WHERE NOT w.paused AND s.schedule IS NOT NULL AND s.next_run_at <= $1 ORDER BY s.next_run_at,s.id",
            &[&stamp],
        )
        .await?;
    let mut count = 0;
    let mut first_error = None;
    for row in due {
        match run_step(db, row, now, &stamp, &mut fire, &mut said).await {
            Ok(true) => count += 1,
            Ok(false) => {}
            Err(err) => {
                first_error.get_or_insert(err);
                if db.is_closed() {
                    break;
                }
            }
        }
    }
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(count)
}

#[derive(Debug)]
pub struct TickFailed;

impl crate::Inbox {
    pub async fn tick_workflows(&self, now: SystemTime) -> Result<usize, TickFailed> {
        let stamp = crate::timestamp(now);
        let mut events = false;
        let result = {
            let mut db = self.db.write().await;
            tick(
                &mut db,
                now,
                async |tx, step| {
                    crate::workflow_edit::fire(
                        tx,
                        &step,
                        crate::workflow_edit::Trigger::Schedule,
                        &stamp,
                    )
                    .await
                    .map(|(_, effects)| effects)
                },
                |effects| {
                    let mut said = Said::default();
                    said.effects(effects);
                    events |= said.events;
                    said
                },
            )
            .await
        };
        if events {
            self.ready.notify_one();
        }
        result.map_err(|_| TickFailed)
    }

    pub async fn run_workflows_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        cadence(TICK, stop, async || {
            if self.tick_workflows(SystemTime::now()).await.is_err() {
                hyperidle_domain::log::error(
                    "user.workflow-clock",
                    "workflow clock tick failed",
                    serde_json::Value::Null,
                );
            }
            !self.db.read().await.is_closed()
        })
        .await
    }
}

const TICK: std::time::Duration = std::time::Duration::from_secs(30);

/// Stops accepting ticks on shutdown, draining any in-flight one.
pub(crate) async fn cadence(
    interval: std::time::Duration,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    mut run: impl AsyncFnMut() -> bool,
) {
    use tokio::time::{Duration, Instant, sleep_until};
    let mut deadline = Instant::now() + interval;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            _ = sleep_until(deadline) => {}
        }
        if !run().await {
            break;
        }
        let elapsed = Instant::now().saturating_duration_since(deadline);
        let intervals = elapsed.as_secs() / interval.as_secs() + 1;
        deadline += Duration::from_secs(intervals.saturating_mul(interval.as_secs()));
    }
}

#[cfg(test)]
mod tests;
