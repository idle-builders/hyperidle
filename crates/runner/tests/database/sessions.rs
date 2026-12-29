use crate::support;
use hyperidle_runner::{queue, sessions::*};
use hyperidle_storage::{Store, reports::*};
use postgres::{Client, NoTls};
use serde_json::{Value, json};

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn interrupted_turn() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "attempts", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";
    let baked = json!({"sourceKind":"task","sourceId":"a","streamId":"a","taskId":"a","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a"},"callingThreadId":"thread"});
    queue::enqueue(&mut db, &baked, "first", at).unwrap();
    let first = queue::claim(&mut db, "worker", at, 10000, &[], &[])
        .unwrap()
        .unwrap();
    db.batch_execute("ALTER TABLE pending_session_reports ADD CONSTRAINT fault CHECK(false)")
        .unwrap();
    assert!(admit(&mut db, &first, "model", &first.stream, at).is_err());
    assert!(db.query("SELECT id FROM sessions", &[]).unwrap().is_empty());
    db.batch_execute("ALTER TABLE pending_session_reports DROP CONSTRAINT fault")
        .unwrap();
    let id = admit(&mut db, &first, "model", &first.stream, at)
        .unwrap()
        .unwrap();
    assert!(
        admit(&mut db, &first, "model", &first.stream, at)
            .unwrap()
            .is_none()
    );
    assert!(
        settle(
            &mut db,
            &first.id,
            &id,
            ResultOfTurn::Retry {
                after: later,
                error: "timeout",
                remember: true,
                tokens: None,
            },
            None,
            at
        )
        .unwrap()
    );
    assert!(
        !settle(
            &mut db,
            &first.id,
            &id,
            ResultOfTurn::Stopped { tokens: None },
            None,
            at
        )
        .unwrap()
    );
    assert!(
        queue::claim(&mut db, "worker", at, 10000, &[], &[])
            .unwrap()
            .is_none()
    );
    let second = queue::claim(&mut db, "worker", later, 10000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(second.previous_error.as_deref(), Some("timeout"));
    assert_eq!(second.server_session.as_ref(), Some(&id));
    let second_id = admit(&mut db, &second, "model", &second.stream, later)
        .unwrap()
        .unwrap();
    assert_ne!(second_id, id);
    drop(db);
    let mut db = Client::connect(&local, NoTls).unwrap();
    assert_eq!(recover(&mut db, later).unwrap(), 1);
    assert_eq!(recover(&mut db, later).unwrap(), 0);
    assert!(
        !settle(
            &mut db,
            &second.id,
            &second_id,
            ResultOfTurn::Stopped { tokens: None },
            None,
            later
        )
        .unwrap()
    );
    // As in the old app, the interrupted run is over.
    assert!(
        queue::claim(
            &mut db,
            "worker",
            "2027-01-01T00:00:00.000Z",
            10000,
            &[],
            &[]
        )
        .unwrap()
        .is_none()
    );
    let reports = load_pending_reports(&mut db).unwrap();
    let payloads: Vec<Value> = reports
        .iter()
        .map(|r| {
            assert_eq!(r.session_id, id);
            serde_json::from_str(&r.payload_json).unwrap()
        })
        .collect();
    let seen: Vec<_> = payloads
        .iter()
        .map(|p| (p["state"].as_str().unwrap(), p["attempt"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [("running", 1), ("queued", 1), ("running", 2), ("ended", 2)]
    );
    assert_eq!(payloads[3]["threadId"], "thread");
    assert_eq!(payloads[3]["outcome"], "failed");
    assert_eq!(
        payloads[3]["failureReason"],
        "The runner stopped unexpectedly."
    );
    assert!(
        db.query("SELECT id FROM sessions WHERE state='active'", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn stopped_session_state_and_no_retry_after_termination_request() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "stopped_state", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";

    // Direct ResultOfTurn::Stopped marks sessions.state = 'stopped', not 'done'.
    let baked1 = json!({"sourceKind":"task","sourceId":"s1","streamId":"s1","taskId":"s1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"s1"}});
    queue::enqueue(&mut db, &baked1, "stop-direct", at).unwrap();
    let l1 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s1 = admit(&mut db, &l1, "workhorse", &l1.stream, at)
        .unwrap()
        .unwrap();
    assert!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Stopped { tokens: None },
            None,
            later
        )
        .unwrap()
    );
    let row = db
        .query_one(
            "SELECT state, outcome, ended_at FROM sessions WHERE id = $1",
            &[&s1],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "stopped");
    assert_eq!(row.get::<_, &str>(1), "stopped");
    assert_eq!(row.get::<_, Option<&str>>(2), Some(later));

    // A running attempt with termination_reason = 'user_done' refuses ResultOfTurn::Retry
    // and settles as stopped with no retry row created.
    let baked2 = json!({"sourceKind":"task","sourceId":"s2","streamId":"s2","taskId":"s2","defaultAgentId":"bot","sourceCorrelation":{"taskId":"s2"}});
    queue::enqueue(&mut db, &baked2, "stop-retry", at).unwrap();
    let l2 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s2 = admit(&mut db, &l2, "workhorse", &l2.stream, at)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE agent_session_requests SET termination_reason = 'user_done', termination_requested_at = $2 WHERE id = $1",
        &[&l2.id, &at],
    )
    .unwrap();
    assert!(
        settle(
            &mut db,
            &l2.id,
            &s2,
            ResultOfTurn::Retry {
                after: later,
                error: "killed by stop",
                remember: false,
                tokens: None,
            },
            None,
            later,
        )
        .unwrap()
    );
    let req_status: String = db
        .query_one(
            "SELECT status FROM agent_session_requests WHERE id = $1",
            &[&l2.id],
        )
        .unwrap()
        .get(0);
    assert_eq!(req_status, "cancelled");
    let sess_state: String = db
        .query_one("SELECT state FROM sessions WHERE id = $1", &[&s2])
        .unwrap()
        .get(0);
    assert_eq!(sess_state, "stopped");
    assert!(
        queue::claim(&mut db, "worker", later, 10_000, &[], &[])
            .unwrap()
            .is_none(),
        "no retry row may be enqueued after user_done"
    );
    let reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s2)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1]["state"], "ended");
    assert_eq!(reports[1]["outcome"], "stopped");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn settle_atomicity_and_completed_preserves_existing_notes() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "settle_atomic", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";

    let baked = json!({"sourceKind":"task","sourceId":"t1","streamId":"t1","taskId":"t1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"t1"}});
    queue::enqueue(&mut db, &baked, "done-key", at).unwrap();
    let lease = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let sid = admit(&mut db, &lease, "workhorse", &lease.stream, at)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE sessions SET notes = 'saved earlier' WHERE id = $1",
        &[&sid],
    )
    .unwrap();

    // Fault on pending_session_reports rolls back settle completely (no partial state).
    db.batch_execute(
        "ALTER TABLE pending_session_reports ADD CONSTRAINT fault CHECK(false) NOT VALID",
    )
    .unwrap();
    assert!(
        settle(
            &mut db,
            &lease.id,
            &sid,
            ResultOfTurn::Completed {
                program_id: "prog-1",
                tokens: Some(r#"{"workhorse":10}"#),
            },
            Some("rolled back notes"),
            later,
        )
        .is_err()
    );
    let state_after_fault: (String, String, Option<String>) = {
        let r = db
            .query_one(
                "SELECT r.status, s.state, s.notes FROM agent_session_requests r JOIN sessions s ON s.id = r.session_id WHERE r.id = $1",
                &[&lease.id],
            )
            .unwrap();
        (r.get(0), r.get(1), r.get(2))
    };
    assert_eq!(
        state_after_fault,
        (
            "running".into(),
            "active".into(),
            Some("saved earlier".into())
        )
    );
    db.batch_execute("ALTER TABLE pending_session_reports DROP CONSTRAINT fault")
        .unwrap();

    assert!(
        settle(
            &mut db,
            &lease.id,
            &sid,
            ResultOfTurn::Completed {
                program_id: "prog-1",
                tokens: Some(r#"{"workhorse":10}"#),
            },
            None,
            later,
        )
        .unwrap()
    );
    let reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1]["state"], "ended");
    assert_eq!(reports[1]["outcome"], "completed");
    assert_eq!(reports[1]["handoverNotes"], "saved earlier");
    assert_eq!(reports[1]["tokensJson"], r#"{"workhorse":10}"#);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn recover_handles_termination_reason_stopped_session_and_stale_claims() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "recover_cases", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";

    // 1. Running request with termination_reason = 'user_done' recovers as cancelled/stopped.
    let b1 = json!({"sourceKind":"task","sourceId":"r1","streamId":"r1","taskId":"r1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"r1"}});
    queue::enqueue(&mut db, &b1, "r1", at).unwrap();
    let l1 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s1 = admit(&mut db, &l1, "workhorse", &l1.stream, at)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE agent_session_requests SET termination_reason = 'user_done', termination_requested_at = $2 WHERE id = $1",
        &[&l1.id, &at],
    )
    .unwrap();

    // 2. Running request whose session row already ended as 'stopped' (partial state).
    let b2 = json!({"sourceKind":"task","sourceId":"r2","streamId":"r2","taskId":"r2","defaultAgentId":"bot","sourceCorrelation":{"taskId":"r2"}});
    queue::enqueue(&mut db, &b2, "r2", at).unwrap();
    let l2 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s2 = admit(&mut db, &l2, "workhorse", &l2.stream, at)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE sessions SET state = 'stopped', outcome = 'stopped', ended_at = $2 WHERE id = $1",
        &[&s2, &at],
    )
    .unwrap();

    // 3. Stale claimed request from dead process (unexpired lease, no session row).
    let b3 = json!({"sourceKind":"task","sourceId":"r3","streamId":"r3","taskId":"r3","defaultAgentId":"bot","sourceCorrelation":{"taskId":"r3"}});
    queue::enqueue(&mut db, &b3, "r3", at).unwrap();
    let _l3 = queue::claim(&mut db, "worker", at, 60_000, &[], &[])
        .unwrap()
        .unwrap();

    // 4. Partial-state claimed request that already has an active session row (TS pre-admission crash).
    let b4 = json!({"sourceKind":"task","sourceId":"r4","streamId":"r4","taskId":"r4","defaultAgentId":"bot","sourceCorrelation":{"taskId":"r4"}});
    queue::enqueue(&mut db, &b4, "r4", at).unwrap();
    let l4 = queue::claim(&mut db, "worker", at, 60_000, &[], &[])
        .unwrap()
        .unwrap();
    db.execute(
        "INSERT INTO sessions(id, request_id, agent_id, task_id, source_kind, source_id, model_tier, started_at, state)
         VALUES ('partial-sess', $1, 'bot', 'r4', 'task', 'r4', 'workhorse', $2, 'active')",
        &[&l4.id, &at],
    )
    .unwrap();

    // 5. Orphaned active session with no request row.
    db.execute(
        "INSERT INTO sessions(id, agent_id, model_tier, started_at, state)
         VALUES ('orphan-sess', 'bot', 'workhorse', $1, 'active')",
        &[&at],
    )
    .unwrap();

    // Fault during recover rolls back everything atomically (no partial recovery).
    db.batch_execute(
        "ALTER TABLE pending_session_reports ADD CONSTRAINT fault CHECK(false) NOT VALID",
    )
    .unwrap();
    assert!(recover(&mut db, later).is_err());
    let still_running: i64 = db
        .query_one(
            "SELECT count(*) FROM agent_session_requests WHERE status = 'running'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(still_running, 2);
    db.batch_execute("ALTER TABLE pending_session_reports DROP CONSTRAINT fault")
        .unwrap();

    assert_eq!(recover(&mut db, later).unwrap(), 5);
    assert_eq!(recover(&mut db, later).unwrap(), 0);

    // Case 1 assertions.
    let r1_row = db
        .query_one(
            "SELECT r.status, r.error_code, s.state, s.outcome FROM agent_session_requests r JOIN sessions s ON s.id = r.session_id WHERE r.id = $1",
            &[&l1.id],
        )
        .unwrap();
    assert_eq!(r1_row.get::<_, &str>(0), "cancelled");
    assert_eq!(r1_row.get::<_, Option<&str>>(1), None);
    assert_eq!(r1_row.get::<_, &str>(2), "crashed");
    assert_eq!(r1_row.get::<_, Option<&str>>(3), Some("crashed"));
    let r1_reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s1)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(r1_reports.len(), 2);
    assert_eq!(r1_reports[1]["state"], "ended");
    assert_eq!(r1_reports[1]["outcome"], "failed");

    // Case 2 assertions: a session that stopped before its run was closed counts as lost.
    let r2_row = db
        .query_one(
            "SELECT status, error_code FROM agent_session_requests WHERE id = $1",
            &[&l2.id],
        )
        .unwrap();
    assert_eq!(r2_row.get::<_, &str>(0), "failed");
    assert_eq!(r2_row.get::<_, Option<&str>>(1), Some("RUNTIME_LOST"));
    let r2_reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s2)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(r2_reports.len(), 2);
    assert_eq!(r2_reports[1]["outcome"], "failed");

    // Case 3 assertions: stale claim released immediately so it can be claimed before original lease expiry.
    let reclaimed = queue::claim(&mut db, "worker2", later, 10_000, &[], &[])
        .unwrap()
        .expect("stale claim should be immediately reclaimable after startup recovery");
    assert_eq!(reclaimed.stream, "r3");

    // Case 4 assertions: partial claimed+active failed with RUNTIME_LOST and ended/failed reported.
    let r4_row = db
        .query_one(
            "SELECT r.status, r.error_code, r.session_id, s.state FROM agent_session_requests r JOIN sessions s ON s.id = r.session_id WHERE r.id = $1",
            &[&l4.id],
        )
        .unwrap();
    assert_eq!(r4_row.get::<_, &str>(0), "failed");
    assert_eq!(r4_row.get::<_, Option<&str>>(1), Some("RUNTIME_LOST"));
    assert_eq!(r4_row.get::<_, Option<&str>>(2), Some("partial-sess"));
    assert_eq!(r4_row.get::<_, &str>(3), "crashed");
    let r4_reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == "partial-sess")
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(r4_reports.len(), 1);
    assert_eq!(r4_reports[0]["state"], "ended");
    assert_eq!(r4_reports[0]["outcome"], "failed");

    // Case 5 assertions: zero active sessions remain.
    assert!(
        db.query("SELECT id FROM sessions WHERE state = 'active'", &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn stop_cancels_pending_and_claimed_retries_and_marks_running_attempts() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "stop_retries", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";
    let even_later = "2026-01-01T00:00:10.000Z";

    // A: Stop a pending retry in backoff -> cancelled, ended/stopped reported atomically, no later claim.
    let b1 = json!({"sourceKind":"task","sourceId":"a1","streamId":"a1","taskId":"a1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a1"},"callingThreadId":"th-1"});
    queue::enqueue(&mut db, &b1, "a1", at).unwrap();
    let l1 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s1 = admit(&mut db, &l1, "workhorse", &l1.stream, at)
        .unwrap()
        .unwrap();
    assert!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Retry {
                after: later,
                error: "rate limit",
                remember: false,
                tokens: None,
            },
            None,
            at,
        )
        .unwrap()
    );
    // Wrong agent cannot stop bot's session.
    assert_eq!(stop(&mut db, "other", &s1, at).unwrap(), Stop::AlreadyEnded);

    // Fault on pending_session_reports rolls back cancellation (no partial state).
    db.batch_execute(
        "ALTER TABLE pending_session_reports ADD CONSTRAINT fault CHECK(false) NOT VALID",
    )
    .unwrap();
    assert!(stop(&mut db, "bot", &s1, at).is_err());
    let pending_after_fault: i64 = db
        .query_one(
            "SELECT count(*) FROM agent_session_requests WHERE server_session_id = $1 AND status = 'pending'",
            &[&s1],
        )
        .unwrap()
        .get(0);
    assert_eq!(pending_after_fault, 1);
    db.batch_execute("ALTER TABLE pending_session_reports DROP CONSTRAINT fault")
        .unwrap();

    assert_eq!(stop(&mut db, "bot", &s1, at).unwrap(), Stop::Cancelled);
    assert_eq!(
        stop(&mut db, "bot", &s1, later).unwrap(),
        Stop::AlreadyEnded
    );
    assert!(
        queue::claim(&mut db, "worker", later, 10_000, &[], &[])
            .unwrap()
            .is_none()
    );
    let s1_reports: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s1)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(s1_reports.len(), 3); // running(1), queued(1), ended/stopped
    assert_eq!(s1_reports[2]["state"], "ended");
    assert_eq!(s1_reports[2]["outcome"], "stopped");
    assert_eq!(s1_reports[2]["threadId"], "th-1");
    assert!(s1_reports[2].get("attempt").is_none());

    // B: Stop a claimed retry before admit -> admit returns None, zero new session row.
    let b2 = json!({"sourceKind":"task","sourceId":"a2","streamId":"a2","taskId":"a2","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a2"}});
    queue::enqueue(&mut db, &b2, "a2", at).unwrap();
    let l2 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s2 = admit(&mut db, &l2, "workhorse", &l2.stream, at)
        .unwrap()
        .unwrap();
    assert!(
        settle(
            &mut db,
            &l2.id,
            &s2,
            ResultOfTurn::Retry {
                after: later,
                error: "transient",
                remember: false,
                tokens: None,
            },
            None,
            at,
        )
        .unwrap()
    );
    let l2_retry = queue::claim(&mut db, "worker", later, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(stop(&mut db, "bot", &s2, later).unwrap(), Stop::Cancelled);
    assert!(
        admit(&mut db, &l2_retry, "workhorse", &l2_retry.stream, later)
            .unwrap()
            .is_none()
    );
    let s2_sessions: i64 = db
        .query_one(
            "SELECT count(*) FROM sessions WHERE request_id = $1",
            &[&l2_retry.id],
        )
        .unwrap()
        .get(0);
    assert_eq!(s2_sessions, 0);

    // C: Stop a running retry (attempt 2) by attempt 1's stable server session id.
    let b3 = json!({"sourceKind":"task","sourceId":"a3","streamId":"a3","taskId":"a3","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a3"}});
    queue::enqueue(&mut db, &b3, "a3", at).unwrap();
    let l3 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s3 = admit(&mut db, &l3, "workhorse", &l3.stream, at)
        .unwrap()
        .unwrap();
    assert!(
        settle(
            &mut db,
            &l3.id,
            &s3,
            ResultOfTurn::Retry {
                after: later,
                error: "timeout",
                remember: true,
                tokens: None,
            },
            None,
            at,
        )
        .unwrap()
    );
    let l3_retry = queue::claim(&mut db, "worker", later, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let s3_local = admit(&mut db, &l3_retry, "workhorse", &l3_retry.stream, later)
        .unwrap()
        .unwrap();
    assert_ne!(s3_local, s3);

    let expected = Stop::Running {
        request: l3_retry.id.clone(),
        session: s3_local.clone(),
    };
    assert_eq!(stop(&mut db, "bot", &s3, later).unwrap(), expected);
    // Repeat stop is idempotent and does not emit premature ended report.
    assert_eq!(stop(&mut db, "bot", &s3, even_later).unwrap(), expected);
    let before_settle: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s3)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(before_settle.len(), 3); // running(1), queued(1), running(2)

    // Attempt 2 tries to Retry after user stop -> forced to Stopped, no Attempt 3.
    assert!(
        settle(
            &mut db,
            &l3_retry.id,
            &s3_local,
            ResultOfTurn::Retry {
                after: even_later,
                error: "aborted",
                remember: false,
                tokens: None,
            },
            None,
            even_later,
        )
        .unwrap()
    );
    assert!(
        queue::claim(&mut db, "worker", even_later, 10_000, &[], &[])
            .unwrap()
            .is_none()
    );
    let after_settle: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == s3)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(after_settle.len(), 4);
    assert_eq!(after_settle[3]["state"], "ended");
    assert_eq!(after_settle[3]["outcome"], "stopped");
    assert_eq!(after_settle[3]["attempt"], 2);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn concurrent_stop_races_with_retry_and_admit() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "stop_races", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:05.000Z";

    // Race A: concurrent settle(Retry) vs stop across 10 iterations.
    for i in 0..10 {
        let key = format!("race-retry-{i}");
        let baked = json!({"sourceKind":"task","sourceId":key,"streamId":key,"taskId":key,"defaultAgentId":"bot","sourceCorrelation":{"taskId":key}});
        queue::enqueue(&mut db, &baked, &key, at).unwrap();
        let lease = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
            .unwrap()
            .unwrap();
        let sid = admit(&mut db, &lease, "workhorse", &lease.stream, at)
            .unwrap()
            .unwrap();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (b1, b2) = (barrier.clone(), barrier.clone());
        let (u1, u2) = (local.clone(), local.clone());
        let (req_id, s_a, s_b) = (lease.id.clone(), sid.clone(), sid.clone());

        let t1 = std::thread::spawn(move || {
            let mut c = Client::connect(&u1, NoTls).unwrap();
            b1.wait();
            settle(
                &mut c,
                &req_id,
                &s_a,
                ResultOfTurn::Retry {
                    after: later,
                    error: "boom",
                    remember: false,
                    tokens: None,
                },
                None,
                later,
            )
            .unwrap()
        });
        let t2 = std::thread::spawn(move || {
            let mut c = Client::connect(&u2, NoTls).unwrap();
            b2.wait();
            stop(&mut c, "bot", &s_b, later).unwrap()
        });
        assert!(t1.join().unwrap());
        let stop_res = t2.join().unwrap();
        assert!(matches!(stop_res, Stop::Running { .. } | Stop::Cancelled));

        assert!(
            queue::claim(&mut db, "worker", later, 10_000, &[], &[])
                .unwrap()
                .is_none(),
            "iteration {i}: retry escaped user stop"
        );
        let reports: Vec<Value> = load_pending_reports(&mut db)
            .unwrap()
            .into_iter()
            .filter(|r| r.session_id == sid)
            .map(|r| serde_json::from_str(&r.payload_json).unwrap())
            .collect();
        let last = reports.last().expect("final report");
        assert_eq!(last["state"], "ended");
        assert_eq!(last["outcome"], "stopped");
    }

    // Race B: concurrent admit vs stop on a claimed retry across 10 iterations.
    for i in 0..10 {
        let key = format!("race-admit-{i}");
        let baked = json!({"sourceKind":"task","sourceId":key,"streamId":key,"taskId":key,"defaultAgentId":"bot","sourceCorrelation":{"taskId":key}});
        queue::enqueue(&mut db, &baked, &key, at).unwrap();
        let l1 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
            .unwrap()
            .unwrap();
        let s1 = admit(&mut db, &l1, "workhorse", &l1.stream, at)
            .unwrap()
            .unwrap();
        assert!(
            settle(
                &mut db,
                &l1.id,
                &s1,
                ResultOfTurn::Retry {
                    after: later,
                    error: "transient",
                    remember: false,
                    tokens: None,
                },
                None,
                at,
            )
            .unwrap()
        );
        let l2 = queue::claim(&mut db, "worker", later, 10_000, &[], &[])
            .unwrap()
            .unwrap();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (b1, b2) = (barrier.clone(), barrier.clone());
        let (u1, u2) = (local.clone(), local.clone());
        let s1_b = s1.clone();
        let l2_id = l2.id.clone();

        let t1 = std::thread::spawn(move || {
            let mut c = Client::connect(&u1, NoTls).unwrap();
            b1.wait();
            admit(&mut c, &l2, "workhorse", &l2.stream, later).unwrap()
        });
        let t2 = std::thread::spawn(move || {
            let mut c = Client::connect(&u2, NoTls).unwrap();
            b2.wait();
            stop(&mut c, "bot", &s1_b, later).unwrap()
        });
        let admitted = t1.join().unwrap();
        let stop_res = t2.join().unwrap();
        match (admitted, stop_res) {
            (None, Stop::Cancelled) => {}
            (Some(local_s2), Stop::Running { request, session }) => {
                assert_eq!(request, l2_id);
                assert_eq!(session, local_s2);
                assert!(
                    settle(
                        &mut db,
                        &request,
                        &session,
                        ResultOfTurn::Retry {
                            after: later,
                            error: "after stop",
                            remember: false,
                            tokens: None,
                        },
                        None,
                        later,
                    )
                    .unwrap()
                );
            }
            other => panic!("iteration {i}: unexpected race outcome {other:?}"),
        }
        assert!(
            queue::claim(&mut db, "worker", later, 10_000, &[], &[])
                .unwrap()
                .is_none()
        );
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn multi_retry_keeps_stable_server_session_and_validates_inputs() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "multi_retry", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let t1 = "2026-01-01T00:00:00.000Z";
    let t2 = "2026-01-01T00:00:05.000Z";
    let t3 = "2026-01-01T00:00:10.000Z";

    let baked = json!({"sourceKind":"task","sourceId":"m1","streamId":"m1","taskId":"m1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"m1"}});
    queue::enqueue(&mut db, &baked, "m1", t1).unwrap();
    let l1 = queue::claim(&mut db, "worker", t1, 10_000, &[], &[])
        .unwrap()
        .unwrap();

    // Reject empty inputs cleanly.
    assert!(matches!(
        admit(&mut db, &l1, "", &l1.stream, t1),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(
        admit(&mut db, &l1, "workhorse", &l1.stream, ""),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(recover(&mut db, ""), Err(queue::Error::Invalid)));
    assert!(matches!(
        stop(&mut db, "", "s", t1),
        Err(queue::Error::Invalid)
    ));

    let s1 = admit(&mut db, &l1, "workhorse", &l1.stream, t1)
        .unwrap()
        .unwrap();
    assert!(matches!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Completed {
                program_id: "",
                tokens: None,
            },
            None,
            t1,
        ),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Retry {
                after: "",
                error: "e",
                remember: false,
                tokens: None,
            },
            None,
            t1,
        ),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Retry {
                after: "not-a-timestamp",
                error: "e",
                remember: false,
                tokens: None,
            },
            None,
            t1,
        ),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(
        stop(&mut db, "bot", &s1, "not-a-timestamp"),
        Err(queue::Error::Invalid)
    ));
    assert!(matches!(
        recover(&mut db, "not-a-timestamp"),
        Err(queue::Error::Invalid)
    ));

    // Attempt 1 -> Retry -> Attempt 2 -> Retry -> Attempt 3 -> Failed.
    assert!(
        settle(
            &mut db,
            &l1.id,
            &s1,
            ResultOfTurn::Retry {
                after: t2,
                error: "err1",
                remember: true,
                tokens: None,
            },
            None,
            t1,
        )
        .unwrap()
    );
    let l2 = queue::claim(&mut db, "worker", t2, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(l2.server_session.as_deref(), Some(s1.as_str()));
    assert_eq!(l2.attempt, 1);
    let s2 = admit(&mut db, &l2, "workhorse", &l2.stream, t2)
        .unwrap()
        .unwrap();
    assert_ne!(s2, s1);
    assert!(
        settle(
            &mut db,
            &l2.id,
            &s2,
            ResultOfTurn::Retry {
                after: t3,
                error: "err2",
                remember: true,
                tokens: None,
            },
            None,
            t2,
        )
        .unwrap()
    );
    let l3 = queue::claim(&mut db, "worker", t3, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(l3.server_session.as_deref(), Some(s1.as_str()));
    assert_eq!(l3.attempt, 2);
    assert_eq!(l3.previous_error.as_deref(), Some("err2"));
    let s3 = admit(&mut db, &l3, "workhorse", &l3.stream, t3)
        .unwrap()
        .unwrap();
    assert_ne!(s3, s1);
    assert_ne!(s3, s2);
    assert!(
        settle(
            &mut db,
            &l3.id,
            &s3,
            ResultOfTurn::Failed {
                reason: "gave up",
                error: Some("gave up"),
                tokens: None,
            },
            None,
            t3
        )
        .unwrap()
    );

    let err_msg: Option<String> = db
        .query_one(
            "SELECT error_message FROM agent_session_requests WHERE id = $1",
            &[&l3.id],
        )
        .unwrap()
        .get(0);
    assert_eq!(err_msg.as_deref(), Some("gave up"));

    let reports = load_pending_reports(&mut db).unwrap();
    assert_eq!(reports.len(), 6); // run1, queued1, run2, queued2, run3, ended3
    for r in &reports {
        assert_eq!(r.session_id, s1);
    }
    let last: Value = serde_json::from_str(&reports[5].payload_json).unwrap();
    assert_eq!(last["state"], "ended");
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["attempt"], 3);
    assert_eq!(last["failureReason"], "gave up");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn work_already_returned_is_not_repeated() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "returned_work", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    for (end, expected_status, expected_outcome, expected_code) in [
        // As in the old app, crash recovery reports an active session lost even if work was handed in.
        ("crash", "failed", "failed", Some("RUNTIME_LOST")),
        // Clean shutdown ends the run stopped with RUNTIME_LOST, as in the old app.
        ("stop", "failed", "stopped", Some("RUNTIME_LOST")),
        // Program error after returning during a live run keeps completed (I41).
        ("program error", "completed", "completed", None),
    ] {
        let key = format!("returned-{end}");
        let baked = json!({"sourceKind":"task","sourceId":key,"streamId":key,"taskId":key,"defaultAgentId":"bot","sourceCorrelation":{"taskId":key}});
        queue::enqueue(&mut db, &baked, &key, at).unwrap();
        let lease = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
            .unwrap()
            .unwrap();
        let id = admit(&mut db, &lease, "workhorse", &lease.stream, at)
            .unwrap()
            .unwrap();
        // What the agent's action saves once it hands the work in.
        db.execute(
            "UPDATE sessions SET outcome='completed' WHERE id=$1",
            &[&id],
        )
        .unwrap();
        if end == "stop" {
            db.execute(
                "UPDATE agent_session_requests SET termination_reason='shutdown' WHERE id=$1",
                &[&lease.id],
            )
            .unwrap();
        }
        if end == "crash" {
            assert_eq!(recover(&mut db, at).unwrap(), 1);
        } else {
            assert!(
                settle(
                    &mut db,
                    &lease.id,
                    &id,
                    ResultOfTurn::Stopped { tokens: None },
                    None,
                    at
                )
                .unwrap()
            );
        }
        assert!(
            queue::claim(
                &mut db,
                "worker",
                "2027-01-01T00:00:00.000Z",
                10_000,
                &[],
                &[]
            )
            .unwrap()
            .is_none(),
            "returned work ran again after {end}"
        );
        let req_row = db
            .query_one(
                "SELECT status, error_code FROM agent_session_requests WHERE id=$1",
                &[&lease.id],
            )
            .unwrap();
        assert_eq!(req_row.get::<_, &str>(0), expected_status, "{end}");
        assert_eq!(req_row.get::<_, Option<&str>>(1), expected_code, "{end}");
        let last = load_pending_reports(&mut db)
            .unwrap()
            .into_iter()
            .rfind(|r| r.session_id == id)
            .unwrap();
        let last: Value = serde_json::from_str(&last.payload_json).unwrap();
        assert_eq!(last["state"], "ended", "{end}");
        assert_eq!(last["outcome"], expected_outcome, "{end}");
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_stop_that_ran_out_of_time_is_not_continued() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "slow_stop", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:05:00.000Z";
    let baked = json!({"sourceKind":"task","sourceId":"a","streamId":"a","taskId":"a","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a"}});
    queue::enqueue(&mut db, &baked, "a", at).unwrap();
    let lease = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    admit(&mut db, &lease, "workhorse", &lease.stream, at)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE agent_session_requests SET termination_reason='shutdown' WHERE id=$1",
        &[&lease.id],
    )
    .unwrap();
    // A pending request in backoff survives recovery intact with its retry_after.
    db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,source_correlation_json,idempotency_key,status,attempt_count,retry_after,created_at,updated_at)
         VALUES('backoff-req','task','b','task:b','bot','task','{}','k-b','pending',1,$1,$2,$2)",
        &[&later, &at],
    )
    .unwrap();
    assert_eq!(recover(&mut db, at).unwrap(), 1);
    assert!(
        queue::claim(&mut db, "worker", at, 10_000, &[], &[])
            .unwrap()
            .is_none()
    );
    let due = queue::claim(&mut db, "worker", later, 10_000, &[], &[])
        .unwrap()
        .expect("backoff request must survive recovery and run when due");
    assert_eq!(due.id, "backoff-req");
    assert_eq!(due.attempt, 1);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn refuse_keeps_request_session_id_null_and_handles_retry_refusal() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "refuse_cases", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:01:00.000Z";

    // 1. First attempt refused: reports queued then ended/failed, creates crashed session row,
    //    and leaves agent_session_requests.session_id NULL (matching old runtime.ts).
    let b1 = json!({"sourceKind":"task","sourceId":"t1","streamId":"task:t1","taskId":"t1","defaultAgentId":"bot","sourceCorrelation":{"taskId":"t1"}});
    queue::enqueue(&mut db, &b1, "ref1", at).unwrap();
    let l1 = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    refuse(&mut db, &l1, "NoAvailableHarnessError", "no harness", at).unwrap();
    let r1 = db
        .query_one(
            "SELECT status, session_id, server_session_id, error_code, error_message
             FROM agent_session_requests WHERE id=$1",
            &[&l1.id],
        )
        .unwrap();
    assert_eq!(r1.get::<_, &str>(0), "failed");
    assert_eq!(r1.get::<_, Option<&str>>(1), None);
    let srv1 = r1.get::<_, String>(2);
    assert_eq!(
        r1.get::<_, Option<&str>>(3),
        Some("NoAvailableHarnessError")
    );
    assert_eq!(r1.get::<_, Option<&str>>(4), Some("no harness"));
    let s1 = db
        .query_one(
            "SELECT id, state, outcome FROM sessions WHERE request_id=$1",
            &[&l1.id],
        )
        .unwrap();
    assert_eq!(s1.get::<_, &str>(0), srv1);
    assert_eq!(s1.get::<_, &str>(1), "crashed");
    assert_eq!(s1.get::<_, Option<&str>>(2), Some("crashed"));
    let reports1: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == srv1)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(reports1.len(), 2);
    assert_eq!(reports1[0]["state"], "queued");
    assert_eq!(reports1[1]["state"], "ended");
    assert_eq!(reports1[1]["outcome"], "failed");
    assert_eq!(reports1[1]["failureReason"], "no harness");

    for report in &reports1 {
        assert_eq!(report.get("threadId"), Some(&Value::Null));
    }
    let mut in_thread = b1.clone();
    in_thread["callingThreadId"] = json!("thread-report");
    queue::enqueue(&mut db, &in_thread, "ref-thread", at).unwrap();
    let lease = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    refuse(&mut db, &lease, "NoAvailableHarnessError", "no harness", at).unwrap();
    let pending = load_pending_reports(&mut db).unwrap();
    assert_eq!(pending.len(), 4);
    assert_eq!(pending[2].session_id, pending[3].session_id);
    assert_ne!(pending[2].session_id, srv1);
    for (row, state) in pending[2..].iter().zip(["queued", "ended"]) {
        let report: Value = serde_json::from_str(&row.payload_json).unwrap();
        assert_eq!(report["state"], state);
        assert_eq!(report["threadId"], "thread-report");
    }

    // 2. Retry attempt refused: no duplicate queued report, distinct local session row,
    //    reports ended/failed to attempt 1's server session.
    let b2 = json!({"sourceKind":"task","sourceId":"t2","streamId":"task:t2","taskId":"t2","defaultAgentId":"bot","sourceCorrelation":{"taskId":"t2"}});
    queue::enqueue(&mut db, &b2, "ref2", at).unwrap();
    let l2a = queue::claim(&mut db, "worker", at, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    let sid2a = admit(&mut db, &l2a, "workhorse", &l2a.stream, at)
        .unwrap()
        .unwrap();
    settle(
        &mut db,
        &l2a.id,
        &sid2a,
        ResultOfTurn::Retry {
            after: later,
            error: "transient",
            remember: true,
            tokens: Some(r#"{"input":10,"output":5}"#),
        },
        None,
        at,
    )
    .unwrap();
    let l2b = queue::claim(&mut db, "worker", later, 10_000, &[], &[])
        .unwrap()
        .unwrap();
    refuse(
        &mut db,
        &l2b,
        "TargetAgentNotRunnableError",
        "deactivated",
        later,
    )
    .unwrap();
    let s2b = db
        .query_one(
            "SELECT id, state FROM sessions WHERE request_id=$1",
            &[&l2b.id],
        )
        .unwrap();
    assert_ne!(s2b.get::<_, &str>(0), sid2a);
    assert_eq!(s2b.get::<_, &str>(1), "crashed");
    let reports2: Vec<Value> = load_pending_reports(&mut db)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == sid2a)
        .map(|r| serde_json::from_str(&r.payload_json).unwrap())
        .collect();
    assert_eq!(reports2.len(), 3); // running(1), queued(1 with tokens), ended/failed(2)
    assert_eq!(reports2[1]["state"], "queued");
    assert_eq!(reports2[1]["tokensJson"], r#"{"input":10,"output":5}"#);
    assert_eq!(reports2[2]["state"], "ended");
    assert_eq!(reports2[2]["outcome"], "failed");
    assert_eq!(reports2[2]["failureReason"], "deactivated");
}
