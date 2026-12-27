use time::OffsetDateTime;
use tokio_postgres::{Client, Error, Transaction};

async fn run_step<T, E: From<Error>>(
    db: &mut Client,
    row: tokio_postgres::Row,
    now: OffsetDateTime,
    stamp: &str,
    fire: &mut impl AsyncFnMut(&Transaction<'_>, String) -> Result<T, E>,
) -> Result<Option<T>, E> {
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
        return Ok(None);
    }
    // A step that fails to start has had its run: the next one is at the next time.
    let fired = crate::changes::alone(&tx, fire(&tx, id)).await?;
    tx.commit().await?;
    fired.map(Some)
}

/// The callback writes a durable action in the claim transaction.
/// External delivery must happen after commit.
pub async fn tick(
    db: &mut Client,
    now: OffsetDateTime,
    fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), Error>,
) -> Result<usize, Error> {
    tick_inner(db, now, fire, |()| {}).await
}

async fn tick_inner<T, E: From<Error>>(
    db: &mut Client,
    now: OffsetDateTime,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<T, E>,
    mut publish: impl FnMut(T),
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
        match run_step(db, row, now, &stamp, &mut fire).await {
            Ok(Some(value)) => {
                publish(value);
                count += 1
            }
            Ok(None) => {}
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

/// Stop accepting ticks on shutdown, draining any in-flight transaction.
pub async fn run_until(
    db: &mut Client,
    stop: tokio::sync::oneshot::Receiver<()>,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), Error>,
) {
    cadence(TICK, stop, async || {
        if tick(db, OffsetDateTime::now_utc(), &mut fire)
            .await
            .is_err()
        {
            hyperidle_domain::log::error(
                "user.workflow-clock",
                "workflow clock tick failed",
                serde_json::Value::Null,
            );
        }
        !db.is_closed()
    })
    .await
}

#[derive(Debug)]
pub struct TickFailed;

impl crate::Inbox {
    pub async fn tick_workflows(&self, now: OffsetDateTime) -> Result<usize, TickFailed> {
        let stamp = crate::timestamp(now);
        let mut committed = Vec::new();
        let result = {
            let mut db = self.db.write().await;
            tick_inner(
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
                |effects| committed.push(effects),
            )
            .await
        };
        for effects in committed {
            effects.publish(self);
        }
        result.map_err(|_| TickFailed)
    }

    pub async fn run_workflows_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        cadence(TICK, stop, async || {
            if self
                .tick_workflows(OffsetDateTime::now_utc())
                .await
                .is_err()
            {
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
