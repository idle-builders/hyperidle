//! Runner-owned persistence for agent keys.

use hyperidle_pg::blocking::{Error, GenericClient};
use std::fmt;

#[derive(Clone, PartialEq, Eq)]
pub struct AgentRunnerKeyRow {
    pub agent_id: String,
    pub agent_key: String,
    pub moved_away: bool,
}

impl fmt::Debug for AgentRunnerKeyRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentRunnerKeyRow")
            .field("agent_id", &self.agent_id)
            .field("agent_key", &"[REDACTED]")
            .field("moved_away", &self.moved_away)
            .finish()
    }
}

/// Store a taken key and clear moved-away on reclaim.
pub fn persist_agent_runner_key(
    db: &mut impl GenericClient,
    agent_id: &str,
    agent_key: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO agent_runner_keys (agent_id, agent_key, moved_away, created_at, updated_at)
         VALUES ($1, $2, 0, $3, $3)
         ON CONFLICT (agent_id) DO UPDATE
         SET agent_key = EXCLUDED.agent_key, moved_away = 0, updated_at = EXCLUDED.updated_at",
        &[&agent_id, &agent_key, &now],
    )?;
    Ok(())
}

/// Mark a key as moved away until an explicit reclaim.
pub fn mark_agent_runner_key_moved_away(
    db: &mut impl GenericClient,
    agent_id: &str,
    failed_key: &str,
    now: &str,
) -> Result<bool, Error> {
    Ok(db.execute(
        "UPDATE agent_runner_keys SET moved_away = 1, updated_at = $2 WHERE agent_id = $1 AND agent_key=$3 AND moved_away=0",
        &[&agent_id, &now,&failed_key],
    )?==1)
}

/// Release a retired key only if it still matches the stored key and no pending reports remain.
pub fn release_agent_runner_key(
    db: &mut impl GenericClient,
    agent_id: &str,
    agent_key: &str,
) -> Result<bool, Error> {
    // A retired run still needs its key to deliver pending reports after restart.
    Ok(db.execute(
        "DELETE FROM agent_runner_keys
         WHERE agent_id = $1
           AND agent_key = $2
           AND NOT EXISTS (
               SELECT 1
               FROM pending_session_reports
               WHERE pending_session_reports.agent_id = $1
           )",
        &[&agent_id, &agent_key],
    )? > 0)
}

pub fn load_held_agent_runner_keys(
    db: &mut impl GenericClient,
) -> Result<Vec<AgentRunnerKeyRow>, Error> {
    db.query(
        "SELECT agent_id, agent_key FROM agent_runner_keys WHERE moved_away = 0 ORDER BY agent_id",
        &[],
    )?
    .into_iter()
    .map(|row| {
        Ok(AgentRunnerKeyRow {
            agent_id: row.try_get("agent_id")?,
            agent_key: row.try_get("agent_key")?,
            moved_away: false,
        })
    })
    .collect()
}

pub fn load_moved_away_agent_ids(db: &mut impl GenericClient) -> Result<Vec<String>, Error> {
    db.query(
        "SELECT agent_id FROM agent_runner_keys WHERE moved_away = 1 ORDER BY agent_id",
        &[],
    )?
    .into_iter()
    .map(|row| row.try_get("agent_id"))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::{delete_pending_report, load_pending_reports, persist_pending_report};
    use hyperidle_pg::blocking::Client;

    #[test]
    fn debug_redacts_agent_key() {
        let row = AgentRunnerKeyRow {
            agent_id: "agent".into(),
            agent_key: "super-secret-runner-key".into(),
            moved_away: false,
        };
        let rendered = format!("{row:?}");
        assert!(rendered.contains("agent"));
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("super-secret-runner-key"));
    }

    #[test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    fn tracks_key_ownership_and_timestamps() -> Result<(), hyperidle_pg::blocking::Error> {
        let mut db =
            Client::connect(&std::env::var("HYPERIDLE_TEST_PG").expect("set HYPERIDLE_TEST_PG"))?;
        db.batch_execute(
            "CREATE TEMP TABLE pending_session_reports (
                sequence serial PRIMARY KEY,
                report_id uuid NOT NULL DEFAULT gen_random_uuid(),
                session_id text NOT NULL,
                agent_id text NOT NULL,
                payload_json text NOT NULL,
                created_at text NOT NULL,
                next_retry_at text NOT NULL,
                attempt_count integer NOT NULL DEFAULT 0
             );
             CREATE TEMP TABLE agent_runner_keys (
                agent_id text PRIMARY KEY NOT NULL,
                agent_key text NOT NULL,
                moved_away integer DEFAULT 0 NOT NULL,
                created_at text NOT NULL,
                updated_at text NOT NULL
            )",
        )?;
        let mut db = db.transaction()?;
        let created_at = "2026-12-23T00:00:00.000Z";
        let moved_at = "2026-12-23T00:01:00.000Z";
        let reclaimed_at = "2026-12-23T00:02:00.000Z";

        assert!(!mark_agent_runner_key_moved_away(
            &mut db,
            "missing",
            "first-key",
            moved_at
        )?);
        assert!(load_moved_away_agent_ids(&mut db)?.is_empty());
        persist_agent_runner_key(&mut db, "agent", "first-key", created_at)?;
        let rows = load_held_agent_runner_keys(&mut db)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].agent_id, "agent");
        assert!(rows[0].agent_key == "first-key");
        assert!(!rows[0].moved_away);

        // Stale key cannot mark the current key moved-away or bump updated_at.
        assert!(!mark_agent_runner_key_moved_away(
            &mut db,
            "agent",
            "stale-key",
            moved_at
        )?);
        assert!(load_moved_away_agent_ids(&mut db)?.is_empty());
        let row = db.query_one("SELECT updated_at FROM agent_runner_keys", &[])?;
        assert_eq!(row.get::<_, String>("updated_at"), created_at);

        assert!(mark_agent_runner_key_moved_away(
            &mut db,
            "agent",
            "first-key",
            moved_at
        )?);
        // Duplicate 401 on an already moved-away row is a no-op.
        assert!(!mark_agent_runner_key_moved_away(
            &mut db,
            "agent",
            "first-key",
            reclaimed_at
        )?);
        assert!(load_held_agent_runner_keys(&mut db)?.is_empty());
        assert_eq!(load_moved_away_agent_ids(&mut db)?, ["agent"]);
        let row = db.query_one("SELECT updated_at FROM agent_runner_keys", &[])?;
        assert_eq!(row.get::<_, String>("updated_at"), moved_at);

        persist_agent_runner_key(&mut db, "agent", "new-key", reclaimed_at)?;
        assert!(load_moved_away_agent_ids(&mut db)?.is_empty());
        let row = db.query_one("SELECT created_at, updated_at FROM agent_runner_keys", &[])?;
        assert_eq!(row.get::<_, String>("created_at"), created_at);
        assert_eq!(row.get::<_, String>("updated_at"), reclaimed_at);

        // Mismatched key or agent leaves the held key intact.
        assert!(!release_agent_runner_key(&mut db, "agent", "first-key")?);
        assert!(!release_agent_runner_key(
            &mut db,
            "other-agent",
            "new-key"
        )?);
        let rows = load_held_agent_runner_keys(&mut db)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].agent_key == "new-key");

        // A pending report for this agent keeps its key held; another agent's key still releases.
        persist_agent_runner_key(&mut db, "other-agent", "other-key", created_at)?;
        persist_pending_report(&mut db, "session-1", "agent", "{}", reclaimed_at)?;
        assert!(!release_agent_runner_key(&mut db, "agent", "new-key")?);
        assert!(release_agent_runner_key(
            &mut db,
            "other-agent",
            "other-key"
        )?);
        let rows = load_held_agent_runner_keys(&mut db)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].agent_id, "agent");
        assert!(rows[0].agent_key == "new-key");

        // Once the pending report is deleted, release succeeds.
        let reports = load_pending_reports(&mut db)?;
        delete_pending_report(&mut db, reports[0].sequence)?;
        assert!(release_agent_runner_key(&mut db, "agent", "new-key")?);
        assert!(!release_agent_runner_key(&mut db, "agent", "new-key")?);
        assert!(load_held_agent_runner_keys(&mut db)?.is_empty());
        Ok(())
    }
}
