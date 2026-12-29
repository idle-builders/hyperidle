use crate::{Inbox, timestamp};
use hyperidle_domain::dates::DAY;
use std::time::{Duration, SystemTime};

const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
const KEPT: Duration = DAY.saturating_mul(30);

impl Inbox {
    /// Removes what is over 30 days old and done with: read inbox rows and
    /// finished dispatch attempts.
    pub async fn clean_up(&self, now: SystemTime) -> Result<(), tokio_postgres::Error> {
        let before = timestamp(now - KEPT);
        let db = self.db.read().await;
        db.execute(
            "DELETE FROM inbox WHERE read_at IS NOT NULL AND created_at < $1",
            &[&before],
        )
        .await?;
        db.execute(
            "DELETE FROM task_dispatch_attempts
             WHERE status IN ('completed','failed','cancelled') AND updated_at < $1",
            &[&before],
        )
        .await?;
        Ok(())
    }

    /// Cleans up every six hours. Stopping waits for a sweep that is running.
    pub async fn run_cleanup_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        crate::clock::cadence(EVERY, stop, async || {
            if let Err(error) = self.clean_up(SystemTime::now()).await {
                hyperidle_domain::log::error(
                    "server.server-factory",
                    "retention sweep failed",
                    serde_json::json!({"err": crate::format_cause(&error)}),
                );
            }
            true
        })
        .await
    }
}
