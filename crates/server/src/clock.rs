use time::OffsetDateTime;
use tokio_postgres::{Client, Error, Transaction};

async fn run_step(
    db: &mut Client,
    row: tokio_postgres::Row,
    now: OffsetDateTime,
    stamp: &str,
    fire: &mut impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), Error>,
) -> Result<bool, Error> {
    let id: String = row.try_get(0)?;
    let schedule: &str = row.try_get(1)?;
    let expected: &str = row.try_get(2)?;
    let next = crate::cron::next_run(schedule, now)
        .ok()
        .map(crate::timestamp);
    let tx = db.transaction().await?;
    let step_result = async {
        let claimed = tx
            .execute(
                "UPDATE workflow_steps s SET next_run_at=$4,updated_at=$5
                 WHERE s.id=$1 AND s.next_run_at=$2 AND s.schedule=$3
                 AND EXISTS (SELECT FROM workflows w WHERE w.id=s.workflow_id AND NOT w.paused)",
                &[&id, &expected, &schedule, &next, &stamp],
            )
            .await?;
        if claimed == 1 {
            fire(&tx, id).await?;
        }
        Ok::<_, Error>(claimed == 1)
    }
    .await;
    match step_result {
        Ok(true) => {
            tx.commit().await?;
            Ok(true)
        }
        Ok(false) => {
            tx.rollback().await?;
            Ok(false)
        }
        Err(err) => {
            let _ = tx.rollback().await;
            Err(err)
        }
    }
}

/// The callback writes a durable action in the claim transaction.
/// External delivery must happen after commit.
pub async fn tick(
    db: &mut Client,
    now: OffsetDateTime,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), Error>,
) -> Result<usize, Error> {
    let stamp = crate::timestamp(now);
    let due = db
        .query(
            "SELECT s.id,s.schedule,s.next_run_at FROM workflow_steps s             JOIN workflows w ON w.id=s.workflow_id             WHERE NOT w.paused AND s.schedule IS NOT NULL AND s.next_run_at <= $1 ORDER BY s.next_run_at,s.id",
            &[&stamp],
        )
        .await?;
    let mut count = 0;
    let mut first_error = None;
    for row in due {
        match run_step(db, row, now, &stamp, &mut fire).await {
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

/// Stop accepting ticks on shutdown, draining any in-flight transaction.
pub async fn run_until(
    db: &mut Client,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), Error>,
) {
    use tokio::time::{Duration, Instant, sleep_until};
    let interval = Duration::from_secs(30);
    let mut deadline = Instant::now() + interval;
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            _ = sleep_until(deadline) => {}
        }
        if tick(db, OffsetDateTime::now_utc(), &mut fire)
            .await
            .is_err()
        {
            eprintln!("ERROR [workflow.clock] tick failed");
            if db.is_closed() {
                break;
            }
        }
        let elapsed = Instant::now().saturating_duration_since(deadline);
        let intervals = elapsed.as_secs() / interval.as_secs() + 1;
        deadline += Duration::from_secs(intervals.saturating_mul(interval.as_secs()));
    }
}
