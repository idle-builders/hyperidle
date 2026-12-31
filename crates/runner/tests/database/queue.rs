use crate::support;
use hyperidle_pg::blocking::Client;
use hyperidle_runner::queue::*;
use hyperidle_storage::Store;
use serde_json::json;

/// The server's id for the run a request was first started as.
pub(crate) fn server_session(db: &mut Client, request: &str) -> Option<String> {
    let sql = "SELECT server_session_id FROM agent_session_requests WHERE id=$1";
    db.query_one(sql, &[&request]).unwrap().get(0)
}

/// Queues the request and says which row it is.
pub(crate) fn queued(
    db: &mut Client,
    baked: serde_json::Value,
    key: &str,
    at: &str,
) -> Result<String, Error> {
    let source = baked["sourceId"].as_str().unwrap_or_default().to_owned();
    enqueue(db, baked, key, at)?;
    let row = db.query_one(
        "SELECT id FROM agent_session_requests WHERE source_id=$1 AND idempotency_key=$2",
        &[&source, &key],
    )?;
    Ok(row.get(0))
}
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn lease_and_recovery() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue", Store::Runner, "runner-db");
    let connect = || Client::connect(&local).unwrap();
    let mut a = connect();
    let mut b = connect();
    let now = "2026-01-01T00:00:00.000Z";
    let later = "2026-01-01T00:00:10.001Z";
    let add = |db: &mut Client, stream: &str, key: &str| {
        queued(db,json!({"sourceKind":"task","sourceId":stream,"taskId":stream,"defaultAgentId":"bot","streamId":stream,"sourceCorrelation":{"taskId":stream},"callingThreadId":"do it"}),key,now).unwrap()
    };
    let first = add(&mut a, "a", "1");
    assert_eq!(first, add(&mut b, "a", "1"));
    let (x, y) = std::thread::scope(|s| {
        let x = s.spawn(|| claim(&mut a, "a", now, 10000, &[], &[]).unwrap());
        let y = claim(&mut b, "b", now, 10000, &[], &[]).unwrap();
        (x.join().unwrap(), y)
    });
    assert_ne!(x.is_some(), y.is_some());
    let lease = x.or(y).unwrap();
    assert_eq!(lease.payload["callingThreadId"], "do it");
    assert_eq!(lease.id, first);
    drop(a);
    let mut a = connect();
    let replacement = claim(&mut a, "restart", later, 10000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(lease.id, replacement.id);
    assert_ne!(lease.token, replacement.token);
    assert!(!start(&mut b, &lease, "stale", later).unwrap());
    // A stale token releases nothing.
    release(&mut b, &lease).unwrap();
    assert!(start(&mut a, &replacement, "ok", later).unwrap());
    assert!(
        claim(&mut b, "b", later, 10000, &[], &[])
            .unwrap()
            .is_none()
    );
    assert!(!finish(&mut b, &replacement.id, "wrong", End::Completed, later).unwrap());
    assert!(finish(&mut a, &replacement.id, "ok", End::Completed, later).unwrap());
}

/// As in the old app, the queue holds back nothing on a busy stream: the inbox and the
/// working folder do that.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn one_stream_is_claimed_side_by_side_and_only_a_live_claim_renews_or_starts() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_renew", Store::Runner, "runner-db");
    let mut db = Client::connect(&local).unwrap();
    let mut add = |agent: &str, key: &str, at: &str| {
        queued(&mut db,json!({"sourceKind":"task","sourceId":key,"taskId":key,"defaultAgentId":agent,"streamId":"one","sourceCorrelation":{}}),key,at).unwrap()
    };
    let newer = add("bot", "newer", "2026-01-01T00:00:01.000Z");
    let older = add("other", "older", "2026-01-01T00:00:00.000Z");
    let now = "2030-01-01T00:00:00.000Z";
    let first = claim(&mut db, "w", now, 30_000, &[], &[]).unwrap().unwrap();
    let second = claim(&mut db, "w", now, 30_000, &[], &[]).unwrap().unwrap();
    assert_eq!((&first.id, &second.id), (&older, &newer));
    // Lapses are judged by the database's clock.
    db.execute(
        "UPDATE agent_session_requests SET claim_expires_at=(now()-interval '1 second')::text WHERE id=$1",
        &[&second.id],
    )
    .unwrap();
    assert!(renew(&mut db, &first, 30_000).unwrap());
    assert!(!renew(&mut db, &second, 30_000).unwrap());
    release(&mut db, &first).unwrap();
    assert!(!renew(&mut db, &first, 30_000).unwrap());
    assert!(!start(&mut db, &first, "released", now).unwrap());
    let skipped = claim(&mut db, "w", now, 30_000, &["other".into()], &[])
        .unwrap()
        .unwrap();
    assert_eq!(skipped.id, newer);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn enqueue_projection_validation_and_idempotency() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_enqueue", Store::Runner, "runner-db");
    let mut db = Client::connect(&local).unwrap();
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
        enqueue(&mut db, base(json!({"taskId": ""})), "k-empty-task", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, base(json!({"teamId": 42})), "k-num-team", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, base(json!({"userId": ""})), "k-empty-user", now),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, base(json!({})), "k-empty-at", ""),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(&mut db, base(json!({})), "k-bad-at", "not-a-time"),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        enqueue(
            &mut db,
            base(json!({"sourceKind": "subscription"})),
            "k-bad-kind",
            now
        ),
        Err(Error::Invalid)
    ));

    // Null optional payload fields and unprojected fields (like modelOverride) leave payload_json NULL.
    let null_payload_id = queued(
        &mut db,
        base(json!({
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
        let id = queued(
            &mut db,
            json!({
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
        admin: Client::connect(&url).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_malformed", Store::Runner, "runner-db");
    let mut db = Client::connect(&local).unwrap();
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

    let healthy_other = queued(
        &mut db,
        json!({"sourceKind":"task","sourceId":"ok-1","taskId":"ok-1","defaultAgentId":"bot","streamId":"healthy","sourceCorrelation":{"taskId":"ok-1"},"callingThreadId":"good"}),
        "k-ok-1",
        t1,
    )
    .unwrap();
    let healthy_same = queued(
        &mut db,
        json!({"sourceKind":"task","sourceId":"ok-2","taskId":"ok-2","defaultAgentId":"bot","streamId":"shared","sourceCorrelation":{"taskId":"ok-2"}}),
        "k-ok-2",
        t2,
    )
    .unwrap();

    // First claim quarantines both older malformed rows as failed and returns the healthy row.
    let first = claim(&mut db, "w1", t2, 10_000, &[], &[]).unwrap().unwrap();
    assert_eq!(first.id, healthy_other);
    assert_eq!(first.payload["callingThreadId"], "good");

    // Second claim gets the healthy row on the same stream that previously held a corrupt expired claim.
    let second = claim(&mut db, "w2", t2, 10_000, &[], &[]).unwrap().unwrap();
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
    assert!(
        claim(&mut db, "w3", t2, 10_000, &[], &[])
            .unwrap()
            .is_none()
    );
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
        admin: Client::connect(&url).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "queue_time", Store::Runner, "runner-db");
    let mut db = Client::connect(&local).unwrap();

    // Claim at timestamp without fractional seconds; expiry is 2026-01-01T00:00:05.500Z.
    let id = queued(
        &mut db,
        json!({"sourceKind":"task","sourceId":"t1","taskId":"t1","defaultAgentId":"bot","streamId":"s1","sourceCorrelation":{"taskId":"t1"}}),
        "k1",
        "2026-01-01T00:00:00Z",
    )
    .unwrap();
    let lease = claim(&mut db, "w1", "2026-01-01T00:00:00Z", 5500, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(lease.id, id);

    // 500ms before expiry with no fractional seconds: must NOT be stolen, and MUST be startable.
    assert!(
        claim(&mut db, "w2", "2026-01-01T00:00:05Z", 5500, &[], &[])
            .unwrap()
            .is_none()
    );
    // Exact expiry boundary: cannot start AND cannot steal yet.
    assert!(!start(&mut db, &lease, "at-boundary", "2026-01-01T00:00:05.500Z").unwrap());
    assert!(
        claim(&mut db, "w2", "2026-01-01T00:00:05.500Z", 5500, &[], &[])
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
        claim(&mut db, "w1", "2026-01-01T00:00:05Z", 5000, &[], &[])
            .unwrap()
            .is_none()
    );
    let retry_lease = claim(&mut db, "w1", "2026-01-01T00:00:05.500Z", 5000, &[], &[])
        .unwrap()
        .unwrap();
    assert_eq!(retry_lease.id, "retry-1");
    assert_eq!(retry_lease.attempt, 2);
    assert_eq!(
        crate::queue::server_session(&mut db, &retry_lease.id).as_deref(),
        Some("srv-1")
    );
    assert_eq!(retry_lease.previous_error.as_deref(), Some("rate limit"));
}
