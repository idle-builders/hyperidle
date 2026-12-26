mod support;
use hyperidle_runner::queue::*;
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use serde_json::json;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn lease_and_recovery() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue", Store::Runner, "runner-db");
    let connect = || Client::connect(&local, NoTls).unwrap();
    let mut a = connect();
    let mut b = connect();
    let now = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:10.001Z";
    let add = |db: &mut Client, stream: &str, key: &str| {
        enqueue(db,&json!({"sourceKind":"task","sourceId":stream,"taskId":stream,"defaultAgentId":"bot","streamId":stream,"sourceCorrelation":{"taskId":stream},"callingThreadId":"do it"}),key,now).unwrap()
    };
    let first = add(&mut a, "a", "1");
    assert_eq!(first, add(&mut b, "a", "1"));
    let second = add(&mut a, "a", "2");
    let (x, y) = std::thread::scope(|s| {
        let x = s.spawn(|| claim(&mut a, "a", now, 10000).unwrap());
        let y = claim(&mut b, "b", now, 10000).unwrap();
        (x.join().unwrap(), y)
    });
    assert_ne!(x.is_some(), y.is_some());
    let lease = x.or(y).unwrap();
    assert_eq!(lease.payload["callingThreadId"], "do it");
    assert!(lease.id == first || lease.id == second);
    let third = add(&mut b, "b", "3");
    let other = claim(&mut b, "b", now, 10000).unwrap().unwrap();
    assert_eq!(other.id, third);
    assert!(start(&mut b, &other, "session-b", now).unwrap());
    drop(a);
    let mut a = connect();
    let replacement = claim(&mut a, "restart", later, 10000).unwrap().unwrap();
    assert_eq!(lease.id, replacement.id);
    assert_ne!(lease.token, replacement.token);
    assert!(!start(&mut b, &lease, "stale", later).unwrap());
    assert!(start(&mut a, &replacement, "ok", later).unwrap());
    assert!(claim(&mut b, "b", later, 10000).unwrap().is_none());
    assert!(!finish(&mut b, &replacement.id, "wrong", End::Completed, later).unwrap());
    assert!(finish(&mut a, &replacement.id, "ok", End::Completed, later).unwrap());
    let waiting = claim(&mut b, "b", later, 10000).unwrap().unwrap();
    assert_ne!(waiting.id, lease.id);
    a.execute("UPDATE agent_session_requests SET status='cancelled',claim_token=NULL,claim_expires_at=NULL WHERE id=$1",&[&waiting.id]).unwrap();
    assert!(!start(&mut b, &waiting, "cancelled", later).unwrap());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn enqueue_projection_validation_and_idempotency() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_enqueue", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";

    // Reject malformed inputs: empty/non-string optional ids, invalid timestamps, unknown sourceKind.
    let base = |extra: serde_json::Value| {
        let mut obj = json!({
            "sourceKind": "task",
            "sourceId": "src-1",
            "streamId": "task:1",
            "defaultAgentId": "bot",
            "sourceCorrelation": {"taskId": "t1"}
        });
        for (k, v) in extra.as_object().unwrap() {
            obj[k] = v.clone();
        }
        obj
    };
    assert!(matches!(
        enqueue(&mut db, &base(json!({"taskId": ""})), "k-empty-task", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, &base(json!({"teamId": 42})), "k-num-team", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, &base(json!({"userId": ""})), "k-empty-user", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, &base(json!({})), "k-empty-at", ""),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, &base(json!({})), "k-bad-at", "not-a-time"),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(
            &mut db,
            &base(json!({"sourceKind": "subscription"})),
            "k-bad-kind",
            now
        ),
        Err(Error::Invalid)
    ));

    // Null optional payload fields and unprojected fields (like modelOverride) leave payload_json NULL.
    let null_payload_id = enqueue(
        &mut db,
        &base(json!({
            "taskNotes": null,
            "callingThreadId": null,
            "modelOverride": "opus"
        })),
        "k-null-payload",
        now,
    )
    .unwrap();
    let row = db
        .query_one(
            "SELECT prompt_mode, payload_json FROM agent_session_requests WHERE id=$1",
            &[&null_payload_id],
        )
        .unwrap();
    assert_eq!(row.get::<_, String>("prompt_mode"), "task");
    assert_eq!(row.get::<_, Option<String>>("payload_json"), None);

    // All 4 source kinds map to expected prompt modes; same key with different source_id creates a distinct row.
    for (kind, expected_mode) in [
        ("assistant", "conversation"),
        ("knowledge", "knowledge"),
        ("review_resume", "resume"),
    ] {
        let id = enqueue(
            &mut db,
            &json!({
                "sourceKind": kind,
                "sourceId": format!("src-{kind}"),
                "streamId": format!("stream-{kind}"),
                "defaultAgentId": "bot",
                "sourceCorrelation": {"id": kind},
                "callingThreadId": "thr-1",
                "shareRepoOf": {"taskId": "t1", "agentId": "a1"},
                "ignoredField": "drop-me"
            }),
            "shared-key",
            now,
        )
        .unwrap();
        let row = db
            .query_one(
                "SELECT prompt_mode, payload_json FROM agent_session_requests WHERE id=$1",
                &[&id],
            )
            .unwrap();
        assert_eq!(row.get::<_, String>("prompt_mode"), expected_mode);
        let payload: serde_json::Value =
            serde_json::from_str(&row.get::<_, String>("payload_json")).unwrap();
        assert_eq!(payload["callingThreadId"], "thr-1");
        assert_eq!(payload["shareRepoOf"]["agentId"], "a1");
        assert!(payload.get("ignoredField").is_none());
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn malformed_legacy_payload_does_not_block_healthy_streams() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_malformed", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let t0 = "2026-01-01T00:00:00.000Z";
    let t1 = "2026-01-01T00:00:01.000Z";
    let t2 = "2026-01-01T00:00:02.000Z";

    // Older corrupt pending row on stream "poison" and expired corrupt claimed row on stream "shared".
    db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,created_at,updated_at)
 VALUES('bad-json','task','s1','poison','bot','task','{not json','{\"taskId\":\"s1\"}','k1','pending',$1,$1)",
        &[&t0],
    )
    .unwrap();
    db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,claimed_by,claimed_at,claim_token,claim_expires_at,created_at,updated_at)
 VALUES('bad-array','task','s2','shared','bot','task','[1,2,3]','{\"taskId\":\"s2\"}','k2','claimed','old',$1,'tok-old',$1,$1,$1)",
        &[&t0],
    )
    .unwrap();

    let healthy_other = enqueue(
        &mut db,
        &json!({"sourceKind":"task","sourceId":"ok-1","taskId":"ok-1","defaultAgentId":"bot","streamId":"healthy","sourceCorrelation":{"taskId":"ok-1"},"callingThreadId":"good"}),
        "k-ok-1",
        t1,
    )
    .unwrap();
    let healthy_same = enqueue(
        &mut db,
        &json!({"sourceKind":"task","sourceId":"ok-2","taskId":"ok-2","defaultAgentId":"bot","streamId":"shared","sourceCorrelation":{"taskId":"ok-2"}}),
        "k-ok-2",
        t2,
    )
    .unwrap();

    // First claim quarantines both older malformed rows as failed and returns the healthy row.
    let first = claim(&mut db, "w1", t2, 10_000).unwrap().unwrap();
    assert_eq!(first.id, healthy_other);
    assert_eq!(first.payload["callingThreadId"], "good");

    // Second claim gets the healthy row on the same stream that previously held a corrupt expired claim.
    let second = claim(&mut db, "w2", t2, 10_000).unwrap().unwrap();
    assert_eq!(second.id, healthy_same);
    assert_eq!(second.payload, json!({}));

    for bad_id in ["bad-json", "bad-array"] {
        let row = db
            .query_one(
                "SELECT status, claimed_by, claimed_at, claim_token, claim_expires_at, error_code FROM agent_session_requests WHERE id=$1",
                &[&bad_id],
            )
            .unwrap();
        assert_eq!(row.get::<_, String>("status"), "failed");
        assert_eq!(row.get::<_, Option<String>>("claimed_by"), None);
        assert_eq!(row.get::<_, Option<String>>("claimed_at"), None);
        assert_eq!(row.get::<_, Option<String>>("claim_token"), None);
        assert_eq!(row.get::<_, Option<String>>("claim_expires_at"), None);
        assert!(row.get::<_, Option<String>>("error_code").is_some());
    }

    // Only a malformed row left -> marks failed and returns Ok(None).
    db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,created_at,updated_at)
 VALUES('bad-only','task','s3','only','bot','task','not-json','{\"taskId\":\"s3\"}','k3','pending',$1,$1)",
        &[&t2],
    )
    .unwrap();
    assert!(claim(&mut db, "w3", t2, 10_000).unwrap().is_none());
    let status: String = db
        .query_one(
            "SELECT status FROM agent_session_requests WHERE id='bad-only'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(status, "failed");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn timestamps_expiry_boundary_and_column_cleanup() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_time", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();

    // Claim at timestamp without fractional seconds; expiry is 2026-01-01T00:00:05.500Z.
    let id = enqueue(
        &mut db,
        &json!({"sourceKind":"task","sourceId":"t1","taskId":"t1","defaultAgentId":"bot","streamId":"s1","sourceCorrelation":{"taskId":"t1"}}),
        "k1",
        "2026-01-01T00:00:00Z",
    )
    .unwrap();
    let lease = claim(&mut db, "w1", "2026-01-01T00:00:00Z", 5500)
        .unwrap()
        .unwrap();
    assert_eq!(lease.id, id);

    // 500ms before expiry with no fractional seconds: must NOT be stolen, and MUST be startable.
    assert!(
        claim(&mut db, "w2", "2026-01-01T00:00:05Z", 5500)
            .unwrap()
            .is_none()
    );
    // Exact expiry boundary: cannot start AND cannot steal yet.
    assert!(!start(&mut db, &lease, "at-boundary", "2026-01-01T00:00:05.500Z").unwrap());
    assert!(
        claim(&mut db, "w2", "2026-01-01T00:00:05.500Z", 5500)
            .unwrap()
            .is_none()
    );

    // Before expiry without fractional seconds succeeds and clears all 4 claim columns.
    assert!(start(&mut db, &lease, "sess-1", "2026-01-01T00:00:05Z").unwrap());
    let row = db
        .query_one(
            "SELECT status, session_id, claimed_by, claimed_at, claim_token, claim_expires_at FROM agent_session_requests WHERE id=$1",
            &[&id],
        )
        .unwrap();
    assert_eq!(row.get::<_, String>("status"), "running");
    assert_eq!(
        row.get::<_, Option<String>>("session_id").as_deref(),
        Some("sess-1")
    );
    assert_eq!(row.get::<_, Option<String>>("claimed_by"), None);
    assert_eq!(row.get::<_, Option<String>>("claimed_at"), None);
    assert_eq!(row.get::<_, Option<String>>("claim_token"), None);
    assert_eq!(row.get::<_, Option<String>>("claim_expires_at"), None);

    // Simulate a legacy running row that still carries claim metadata; finish must clear it and pass CHECK constraint.
    db.execute(
        "UPDATE agent_session_requests SET claimed_by='legacy', claimed_at='2026-01-01T00:00:00.000Z', claim_token='tok', claim_expires_at='2026-01-01T00:00:05.500Z' WHERE id=$1",
        &[&id],
    )
    .unwrap();
    assert!(
        finish(
            &mut db,
            &id,
            "sess-1",
            End::Cancelled,
            "2026-01-01T00:00:06Z"
        )
        .unwrap()
    );
    assert!(
        !finish(
            &mut db,
            &id,
            "sess-1",
            End::Completed,
            "2026-01-01T00:00:07Z"
        )
        .unwrap()
    );
    let row = db
        .query_one(
            "SELECT status, claimed_by, claimed_at, claim_token, claim_expires_at FROM agent_session_requests WHERE id=$1",
            &[&id],
        )
        .unwrap();
    assert_eq!(row.get::<_, String>("status"), "cancelled");
    assert_eq!(row.get::<_, Option<String>>("claimed_by"), None);
    assert_eq!(row.get::<_, Option<String>>("claimed_at"), None);
    assert_eq!(row.get::<_, Option<String>>("claim_token"), None);
    assert_eq!(row.get::<_, Option<String>>("claim_expires_at"), None);

    // Retry backoff comparison must also respect timestamptz, not raw text.
    db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,source_correlation_json,idempotency_key,status,attempt_count,retry_after,server_session_id,previous_error,created_at,updated_at)
 VALUES('retry-1','task','t2','s2','bot','task','{\"taskId\":\"t2\"}','k-r1','pending',2,'2026-01-01T00:00:05.500Z','srv-1','rate limit','2026-01-01T00:00:00.000Z','2026-01-01T00:00:00.000Z')",
        &[],
    )
    .unwrap();
    assert!(
        claim(&mut db, "w1", "2026-01-01T00:00:05Z", 5000)
            .unwrap()
            .is_none()
    );
    let retry_lease = claim(&mut db, "w1", "2026-01-01T00:00:05.500Z", 5000)
        .unwrap()
        .unwrap();
    assert_eq!(retry_lease.id, "retry-1");
    assert_eq!(retry_lease.attempt, 2);
    assert_eq!(retry_lease.server_session.as_deref(), Some("srv-1"));
    assert_eq!(retry_lease.previous_error.as_deref(), Some("rate limit"));
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn stale_claim_cannot_start_after_stream_reclaimed_or_cancelled() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_race", Store::Runner, "runner-db");
    let connect = || Client::connect(&local, NoTls).unwrap();
    let mut a = connect();
    let mut b = connect();

    // Older retry row in backoff until T11 + newer pending row on the same stream.
    a.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,source_correlation_json,idempotency_key,status,attempt_count,retry_after,created_at,updated_at)
 VALUES('older-retry','task','s1','stream-x','bot','task','{\"taskId\":\"s1\"}','k-old','pending',1,'2026-01-01T00:00:11.000Z','2026-01-01T00:00:00.000Z','2026-01-01T00:00:00.000Z')",
        &[],
    )
    .unwrap();
    let newer = enqueue(
        &mut a,
        &json!({"sourceKind":"task","sourceId":"s2","taskId":"s2","defaultAgentId":"bot","streamId":"stream-x","sourceCorrelation":{"taskId":"s2"}}),
        "k-new",
        "2026-01-01T00:00:01.000Z",
    )
    .unwrap();

    // Worker A claims newer at T1 (expires T11).
    let stale_lease = claim(&mut a, "w-a", "2026-01-01T00:00:01.000Z", 10_000)
        .unwrap()
        .unwrap();
    assert_eq!(stale_lease.id, newer);

    // At T12, stale_lease has expired and older-retry's backoff has elapsed; Worker B claims older-retry.
    let active_lease = claim(&mut b, "w-b", "2026-01-01T00:00:12.000Z", 10_000)
        .unwrap()
        .unwrap();
    assert_eq!(active_lease.id, "older-retry");

    // Late start from Worker A (even with an earlier timestamp T5 < T11) MUST NOT admit alongside active_lease.
    assert!(
        !start(
            &mut a,
            &stale_lease,
            "late-session",
            "2026-01-01T00:00:05.000Z"
        )
        .unwrap()
    );
    // And newer must be cleanly back in pending, waiting for active_lease to finish or cancel.
    let newer_status: String = a
        .query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&newer],
        )
        .unwrap()
        .get(0);
    assert_eq!(newer_status, "pending");

    // Cancelling the claimed active_lease unblocks newer on the same stream.
    a.execute(
        "UPDATE agent_session_requests SET status='cancelled',claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL WHERE id=$1",
        &[&active_lease.id],
    )
    .unwrap();
    assert!(
        !start(
            &mut b,
            &active_lease,
            "after-cancel",
            "2026-01-01T00:00:13.000Z"
        )
        .unwrap()
    );
    let resumed = claim(&mut b, "w-b", "2026-01-01T00:00:13.000Z", 10_000)
        .unwrap()
        .unwrap();
    assert_eq!(resumed.id, newer);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn concurrent_start_and_claim_never_double_activate_a_stream() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_start_race", Store::Runner, "runner-db");
    let connect = || Client::connect(&local, NoTls).unwrap();
    let mut a = connect();
    let mut b = connect();
    let t0 = "2026-01-01T00:00:00.000Z";
    let t1 = "2026-01-01T00:00:01.000Z";
    let t9 = "2026-01-01T00:00:09.000Z";
    let t11 = "2026-01-01T00:00:11.000Z";

    let first = enqueue(
        &mut a,
        &json!({"sourceKind":"task","sourceId":"r1","taskId":"r1","defaultAgentId":"bot","streamId":"sync","sourceCorrelation":{"taskId":"r1"}}),
        "k1",
        t0,
    )
    .unwrap();
    let _second = enqueue(
        &mut a,
        &json!({"sourceKind":"task","sourceId":"r2","taskId":"r2","defaultAgentId":"bot","streamId":"sync","sourceCorrelation":{"taskId":"r2"}}),
        "k2",
        t1,
    )
    .unwrap();
    let lease = claim(&mut a, "w-a", t0, 10_000).unwrap().unwrap();
    assert_eq!(lease.id, first);

    // Hold an uncommitted start() on req1 while worker B runs claim() after T10:
    // without shared lock synchronization, SKIP LOCKED would skip req1 and claim req2 on the same stream.
    let mut tx = a.transaction().unwrap();
    assert!(start(&mut tx, &lease, "sess-1", t9).unwrap());
    let claimed_while_starting = std::thread::scope(|s| {
        let handle = s.spawn(|| claim(&mut b, "w-b", t11, 10_000).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(80));
        tx.commit().unwrap();
        handle.join().unwrap()
    });
    assert!(claimed_while_starting.is_none());
}
