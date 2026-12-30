use hyperidle_pg::blocking::{Error, GenericClient};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSessionReport {
    pub sequence: i32,
    pub report_id: String,
    pub session_id: String,
    pub agent_id: String,
    pub payload_json: String,
    pub created_at: String,
    pub next_retry_at: String,
    pub attempt_count: i32,
}

pub fn persist_pending_report(
    db: &mut impl GenericClient,
    session_id: &str,
    agent_id: &str,
    payload_json: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO pending_session_reports
            (session_id, agent_id, payload_json, created_at, next_retry_at)
         VALUES ($1, $2, $3, $4, $4)",
        &[&session_id, &agent_id, &payload_json, &now],
    )?;
    Ok(())
}

pub fn load_pending_reports(
    db: &mut impl GenericClient,
) -> Result<Vec<PendingSessionReport>, Error> {
    db.query(
        "SELECT sequence, report_id::text AS report_id, session_id, agent_id,
                payload_json, created_at, next_retry_at, attempt_count
         FROM pending_session_reports ORDER BY sequence",
        &[],
    )?
    .into_iter()
    .map(|row| {
        Ok(PendingSessionReport {
            sequence: row.try_get("sequence")?,
            report_id: row.try_get("report_id")?,
            session_id: row.try_get("session_id")?,
            agent_id: row.try_get("agent_id")?,
            payload_json: row.try_get("payload_json")?,
            created_at: row.try_get("created_at")?,
            next_retry_at: row.try_get("next_retry_at")?,
            attempt_count: row.try_get("attempt_count")?,
        })
    })
    .collect()
}

pub fn delete_pending_report(db: &mut impl GenericClient, sequence: i32) -> Result<(), Error> {
    db.execute(
        "DELETE FROM pending_session_reports WHERE sequence = $1",
        &[&sequence],
    )?;
    Ok(())
}

pub fn record_pending_report_failure(
    db: &mut impl GenericClient,
    sequence: i32,
    attempt_count: i32,
    now: &str,
) -> Result<(), Error> {
    let backoff_ms = (5_000.0 * 2.0_f64.powi(attempt_count))
        .min(300_000.0)
        .trunc();
    db.execute(
        "UPDATE pending_session_reports
         SET attempt_count = $2::integer + 1,
             next_retry_at = to_char(
                 ($3::text::timestamptz + $4::double precision * interval '1 millisecond')
                     AT TIME ZONE 'UTC',
                 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'
             )
         WHERE sequence = $1",
        &[&sequence, &attempt_count, &now, &backoff_ms],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperidle_pg::blocking::Client;

    #[test]
    #[ignore = "requires HYPERIDLE_TEST_PG pointing to PostgreSQL"]
    fn queues_retries_and_deletes_reports() {
        let mut db = Client::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap()).unwrap();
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
            SET TIME ZONE 'Pacific/Auckland';",
        )
        .unwrap();

        let now = "2026-12-23T23:59:58.123Z";
        let payload = r#"{ "status": "done" }"#;
        assert!(load_pending_reports(&mut db).unwrap().is_empty());
        persist_pending_report(&mut db, "session", "agent", payload, now).unwrap();
        persist_pending_report(&mut db, "session", "agent", "{}", now).unwrap();

        let reports = load_pending_reports(&mut db).unwrap();
        let [first, second] = reports.as_slice() else {
            panic!("expected two queued reports");
        };
        assert!(first.sequence < second.sequence);
        assert_ne!(first.report_id, second.report_id);
        assert_eq!(first.report_id.len(), 36);
        assert_eq!(first.session_id, "session");
        assert_eq!(first.agent_id, "agent");
        assert_eq!(first.payload_json, payload);
        assert_eq!(first.created_at, now);
        assert_eq!(first.next_retry_at, now);
        assert_eq!(first.attempt_count, 0);

        for (attempt, expected) in [
            (0, "2026-12-24T00:00:03.123Z"),
            (1, "2026-12-24T00:00:08.123Z"),
            (5, "2026-12-24T00:02:38.123Z"),
            (6, "2026-12-24T00:04:58.123Z"),
            (1024, "2026-12-24T00:04:58.123Z"),
        ] {
            record_pending_report_failure(&mut db, first.sequence, attempt, now).unwrap();
            let reports = load_pending_reports(&mut db).unwrap();
            assert_eq!(reports[0].sequence, first.sequence);
            assert_eq!(reports[0].report_id, first.report_id);
            assert_eq!(reports[0].next_retry_at, expected);
            assert_eq!(reports[0].attempt_count, attempt + 1);
            assert_eq!(reports[0].created_at, now);
            assert_eq!(&reports[1], second);
        }

        delete_pending_report(&mut db, first.sequence).unwrap();
        delete_pending_report(&mut db, first.sequence).unwrap();
        record_pending_report_failure(&mut db, first.sequence, 0, now).unwrap();
        assert_eq!(load_pending_reports(&mut db).unwrap(), vec![second.clone()]);
    }
}
