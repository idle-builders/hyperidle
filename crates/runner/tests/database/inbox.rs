use crate::support;
use axum::{body::Body, extract::Request, http::StatusCode, middleware, response::Response};
use hyperidle_runner::CancellationToken;
use hyperidle_runner::{delivery::flush, inbox::pickup, ownership::Error};
use hyperidle_storage::{Store, keys::*, reports::load_pending_reports};
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const NOW: &str = "2026-01-01T00:00:00.000Z";

struct Harness {
    _temp: support::Databases,
    local_url: String,
    ws: Client,
    db: Client,
    _rt: tokio::runtime::Runtime,
    addr: SocketAddr,
}

fn start_with_hook<F>(tag: &str, hook: F) -> Harness
where
    F: Fn(&str) -> Option<StatusCode> + Send + Sync + 'static,
{
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, &format!("{tag}_ws"), Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, &format!("{tag}_local"), Store::Runner, "runner-db");
    let db = Client::connect(&local, NoTls).unwrap();
    let ws = Client::connect(&remote, NoTls).unwrap();
    let hook = Arc::new(hook);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let (pg, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        let app = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(pg))),
            "deployment",
            "1",
        )
        .unwrap()
        .layer(middleware::from_fn(
            move |req: Request, next: middleware::Next| {
                let hook = hook.clone();
                async move {
                    if let Some(status) = hook(req.uri().path()) {
                        return Response::builder()
                            .status(status)
                            .header("content-type", "application/json")
                            .body(Body::from(r#"{"ok":false,"error":"injected"}"#))
                            .unwrap();
                    }
                    next.run(req).await
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    });
    Harness {
        _temp: temp,
        local_url: local,
        ws,
        db,
        _rt: rt,
        addr,
    }
}

fn start(tag: &str) -> Harness {
    start_with_hook(tag, |_| None)
}

#[allow(clippy::too_many_arguments)]
fn seed_request(
    db: &mut Client,
    id: &str,
    agent_id: &str,
    task_id: Option<&str>,
    stream_id: &str,
    status: &str,
    retry_after: Option<&str>,
    session_id: Option<&str>,
    server_session_id: Option<&str>,
    termination_reason: Option<&str>,
    payload_json: Option<&str>,
) {
    let (claimed_by, claimed_at, claim_token, claim_expires_at) = if status == "claimed" {
        (
            Some("worker"),
            Some(NOW),
            Some(format!("tok-{id}")),
            Some("2099-01-01T00:00:00.000Z"),
        )
    } else {
        (None, None, None, None)
    };
    let source_id = task_id.unwrap_or(id);
    db.execute(
        "INSERT INTO agent_session_requests(
            id, source_kind, source_id, stream_id, task_id, agent_id, prompt_mode,
            payload_json, source_correlation_json, idempotency_key, status,
            claimed_by, claimed_at, claim_token, claim_expires_at,
            session_id, server_session_id, retry_after, termination_reason,
            created_at, updated_at
        ) VALUES (
            $1, 'task', $2, $3, $4, $5, 'task',
            $6, '{}', $1, $7,
            $8, $9, $10, $11,
            $12, $13, $14, $15,
            $16, $16
        )",
        &[
            &id,
            &source_id,
            &stream_id,
            &task_id,
            &agent_id,
            &payload_json,
            &status,
            &claimed_by,
            &claimed_at,
            &claim_token,
            &claim_expires_at,
            &session_id,
            &server_session_id,
            &retry_after,
            &termination_reason,
            &NOW,
        ],
    )
    .unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn task_pickup() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "local", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    persist_agent_runner_key(&mut db, "bot", "secret", now).unwrap();
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    ws.batch_execute(r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
 INSERT INTO teams(id,name,created_at) VALUES('t','Test','2025');
 INSERT INTO user_teams(user_id,team_id) VALUES('bot','t');
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES ('th','team','t','bot','["bot"]','2025','2025');
 INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at,notes) VALUES('a','t','Proof','bot','accepted','th','2025','2025','hello');
 INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('i','bot','task_run','request','a','2025');
 ALTER TABLE inbox ADD CONSTRAINT no_ack CHECK(read_at IS NULL);"#).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let (db, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        let app = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    });
    assert!(pickup(&mut db, addr, "bot", now, &mut Default::default()).is_err());
    let row = db
        .query_one(
            "SELECT payload_json FROM agent_session_requests WHERE idempotency_key='inbox:i'",
            &[],
        )
        .unwrap();
    let payload: Value = serde_json::from_str(row.get(0)).unwrap();
    assert_eq!(payload["contextBundle"]["task"]["title"], "Proof");
    assert_eq!(payload["agentConfig"]["name"], "Bot");
    assert_eq!(payload["callingThreadId"], "th");
    ws.batch_execute("ALTER TABLE inbox DROP CONSTRAINT no_ack")
        .unwrap();
    assert_eq!(
        pickup(&mut db, addr, "bot", now, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(
        pickup(&mut db, addr, "bot", now, &mut Default::default()).unwrap(),
        0
    );
    assert_eq!(
        db.query("SELECT id FROM agent_session_requests", &[])
            .unwrap()
            .len(),
        1
    );
    ws.batch_execute("UPDATE tasks SET paused='hold';INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('ii','bot','task_run','second','a','2026'),('stop','bot','task_stop','stop','a','2026')").unwrap();
    assert_eq!(
        pickup(&mut db, addr, "bot", now, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(
        db.query_one("SELECT status FROM agent_session_requests", &[])
            .unwrap()
            .get::<_, &str>(0),
        "cancelled"
    );
    ws.batch_execute("UPDATE tasks SET paused=NULL").unwrap();
    assert_eq!(
        pickup(&mut db, addr, "bot", now, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(
        db.query(
            "SELECT id FROM agent_session_requests WHERE status='pending'",
            &[]
        )
        .unwrap()
        .len(),
        1
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn missing_tasks_empty_objects_and_non_task_reasons() {
    let mut h = start("missing");
    persist_agent_runner_key(&mut h.db, "bot", "secret", NOW).unwrap();
    h.ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex')),
            ('other','Other','ai','agent','active','2025',NULL);
         INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025');
         INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('th','team','t','bot','[\"bot\"]','2025','2025');
         INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('done-t','t','Done','bot','done','th','2025','2025'),
            ('moved-t','t','Moved','other','ready','th','2025','2025');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('missing-run','bot','task_run','k1','gone-task','2025-01-01'),
            ('missing-stop','bot','task_stop','k2','gone-stop','2025-01-02'),
            ('empty-run','bot','task_run','k3',NULL,'2025-01-03'),
            ('empty-stop','bot','task_stop','k4','','2025-01-04'),
            ('empty-sess','bot','stop','k5',NULL,'2025-01-05'),
            ('done-run','bot','task_run','k6','done-t','2025-01-06'),
            ('moved-run','bot','task_run','k7','moved-t','2025-01-07'),
            ('msg-row','bot','follow','k8','some-thread','2025-01-08');",
    )
    .unwrap();
    // Seed local pending + running for gone-stop (owned by bot) and another agent's row.
    seed_request(
        &mut h.db,
        "gone-p",
        "bot",
        Some("gone-stop"),
        "task:gone-stop",
        "pending",
        None,
        None,
        None,
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "gone-r",
        "bot",
        Some("gone-stop"),
        "task:gone-stop",
        "running",
        None,
        Some("s-gone"),
        None,
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "other-p",
        "other",
        Some("gone-stop"),
        "task:gone-stop",
        "pending",
        None,
        None,
        None,
        None,
        None,
    );

    // All 7 task/stop rows are marked read; unrelated notice stays unread.
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        7
    );
    let unread: Vec<String> =
        h.ws.query(
            "SELECT id FROM inbox WHERE read_at IS NULL ORDER BY id",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(unread, ["msg-row"]);
    // Missing-task task_stop still cancelled bot's pending and marked bot's running user_done,
    // without touching other's row or enqueuing anything new.
    let gone_p =
        h.db.query_one(
            "SELECT status, termination_reason FROM agent_session_requests WHERE id='gone-p'",
            &[],
        )
        .unwrap();
    assert_eq!(gone_p.get::<_, &str>(0), "cancelled");
    assert_eq!(gone_p.get::<_, Option<&str>>(1), None);
    let gone_r =
        h.db.query_one(
            "SELECT status, termination_reason FROM agent_session_requests WHERE id='gone-r'",
            &[],
        )
        .unwrap();
    assert_eq!(gone_r.get::<_, &str>(0), "running");
    assert_eq!(gone_r.get::<_, Option<&str>>(1), Some("user_done"));
    let other_p: String =
        h.db.query_one(
            "SELECT status FROM agent_session_requests WHERE id='other-p'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(other_p, "pending");
    assert_eq!(
        h.db.query("SELECT id FROM agent_session_requests", &[])
            .unwrap()
            .len(),
        3
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn busy_streams_backoff_and_own_claimed_dedup() {
    let mut h = start("busy");
    persist_agent_runner_key(&mut h.db, "bot", "secret", NOW).unwrap();
    h.ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
         INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025');
         INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('th','team','t','bot','[\"bot\"]','2025','2025');
         INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
            ('doc1','team','t','Team Doc','hello','markdown','active',1,'ordinary','bot','2025','2025');
         INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('t-claimed','t','Own Claimed','bot','ready','th','2025','2025'),
            ('t-running','t','Own Running','bot','ready','th','2025','2025'),
            ('t-other-live','t','Prior Live','bot','ready','th','2025','2025'),
            ('t-other-backoff','t','Prior Backoff','bot','ready','th','2025','2025'),
            ('t-other-stream','t','Other Stream','bot','ready','th','2025','2025');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('r-claimed','bot','task_run','k1','t-claimed','2025-01-01'),
            ('r-running','bot','task_run','k2','t-running','2025-01-02'),
            ('r-other-live','bot','task_run','k3','t-other-live','2025-01-03'),
            ('r-other-backoff','bot','task_run','k4','t-other-backoff','2025-01-04'),
            ('r-other-stream','bot','task_run','k5','t-other-stream','2025-01-05');",
    )
    .unwrap();

    // Own claimed row on t-claimed -> NothingToDo (acked, no duplicate queued).
    seed_request(
        &mut h.db,
        "own-claimed",
        "bot",
        Some("t-claimed"),
        "task:t-claimed",
        "claimed",
        None,
        None,
        None,
        None,
        None,
    );
    // Own running row on t-running -> NotYet (stays unread).
    seed_request(
        &mut h.db,
        "own-running",
        "bot",
        Some("t-running"),
        "task:t-running",
        "running",
        None,
        Some("sess-own"),
        None,
        None,
        None,
    );
    // Prior owner running on t-other-live -> NotYet (local handoff waits).
    seed_request(
        &mut h.db,
        "prior-running",
        "prior",
        Some("t-other-live"),
        "task:t-other-live",
        "running",
        None,
        Some("sess-prior"),
        None,
        None,
        None,
    );
    // Prior owner pending in future backoff on t-other-backoff -> NOT busy, bot queues!
    seed_request(
        &mut h.db,
        "prior-backoff",
        "prior",
        Some("t-other-backoff"),
        "task:t-other-backoff",
        "pending",
        Some("2099-01-01T00:00:00.000Z"),
        None,
        None,
        None,
        None,
    );

    // 3 rows handled: r-claimed (dedup ack), r-other-backoff (queued), r-other-stream (queued).
    // 2 rows held back: r-running, r-other-live.
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        3
    );
    let unread: Vec<String> =
        h.ws.query(
            "SELECT id FROM inbox WHERE read_at IS NULL ORDER BY id",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(unread, ["r-other-live", "r-running"]);

    let queued_keys: Vec<String> = h
        .db
        .query(
            "SELECT idempotency_key FROM agent_session_requests WHERE idempotency_key LIKE 'inbox:%' ORDER BY idempotency_key",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        queued_keys,
        ["inbox:r-other-backoff", "inbox:r-other-stream"]
    );

    // Once prior owner completes, r-other-live queues.
    h.db.execute(
        "UPDATE agent_session_requests SET status='completed' WHERE id='prior-running'",
        &[],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let unread_after: Vec<String> =
        h.ws.query(
            "SELECT id FROM inbox WHERE read_at IS NULL ORDER BY id",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(unread_after, ["r-running"]);
    // Pre-check prevented search_documents for busy/dedup rows: doc1 was only used by the 3 queued tasks.
    let use_count: i32 =
        h.ws.query_one(
            "SELECT session_use_count FROM documents WHERE id='doc1'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(use_count, 3);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn stop_retry_cancellation_reports_and_handoff_scoping() {
    let mut h = start("stops");
    persist_agent_runner_key(&mut h.db, "bot", "secret", NOW).unwrap();
    h.ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex')),
            ('bot2','Bot2','ai','agent','active','2025',NULL);
         INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025');
         INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t'),('bot2','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('th','team','t','bot','[\"bot\"]','2025','2025');
         INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('t-hand','t','Handed','bot2','in_progress','th','2025','2025'),
            ('t-done','t','Done','bot','done','th','2025','2025'),
            ('t-pause','t','Paused','bot','in_progress','th','2025','2025'),
            ('t-retry','t','Retry','bot','in_progress','th','2025','2025');
         INSERT INTO agent_sessions(id,agent_id,task_id,thread_id,state,queued_at) VALUES
            ('srv-only-retry','bot','t-retry','th','queued','2025'),
            ('srv-bad-thread','bot','t-retry',NULL,'queued','2025');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('s-retry','bot','stop','k1','srv-only-retry','2025-01-01');",
    )
    .unwrap();

    // 1. Waiting retry only (with backoff) -> cancelled + 1 pending_session_report, no termination_reason.
    seed_request(
        &mut h.db,
        "retry-only",
        "bot",
        Some("t-retry"),
        "task:t-retry",
        "pending",
        Some("2099-01-01T00:00:00.000Z"),
        None,
        Some("srv-only-retry"),
        None,
        Some(r#"{"callingThreadId":"th"}"#),
    );
    // Scoped ownership: another agent's retry with same server_session_id is untouched.
    seed_request(
        &mut h.db,
        "other-retry",
        "bot2",
        Some("t-retry"),
        "task:t-retry",
        "pending",
        None,
        None,
        Some("srv-only-retry"),
        None,
        None,
    );
    // Fault ack on the `stop` row itself to prove durable report + idempotent replay (no duplicate report!).
    h.ws.batch_execute("ALTER TABLE inbox ADD CONSTRAINT no_ack CHECK(read_at IS NULL)")
        .unwrap();
    assert!(pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).is_err());
    assert_eq!(load_pending_reports(&mut h.db).unwrap().len(), 1);
    h.ws.batch_execute("ALTER TABLE inbox DROP CONSTRAINT no_ack")
        .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(load_pending_reports(&mut h.db).unwrap().len(), 1);

    // Now seed remaining stop + task_stop scenarios.
    h.ws.batch_execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('s-bad-thread','bot','stop','k1b','srv-bad-thread','2025-01-01'),
            ('s-both','bot','stop','k2','srv-with-running','2025-01-02'),
            ('s-keep-reason','bot','stop','k3','srv-already-handoff','2025-01-03'),
            ('ts-hand','bot','task_stop','k4','t-hand','2025-01-04'),
            ('ts-done','bot','task_stop','k4b','t-done','2025-01-04'),
            ('ts-pause','bot','task_stop','k5','t-pause','2025-01-05');",
    )
    .unwrap();
    // Non-string callingThreadId in payload_json coerces to null so server edit_session accepts it.
    seed_request(
        &mut h.db,
        "bad-thread-retry",
        "bot",
        Some("t-retry"),
        "task:t-retry",
        "claimed",
        None,
        None,
        Some("srv-bad-thread"),
        None,
        Some(r#"{"callingThreadId":123}"#),
    );
    // 2. Running attempt + pending retry for same shared session -> running gets user_done,
    // pending retry cancelled, ZERO pending_session_reports (running owns final report).
    seed_request(
        &mut h.db,
        "both-run",
        "bot",
        Some("t-other"),
        "task:t-other",
        "running",
        None,
        Some("local-run-2"),
        Some("srv-with-running"),
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "both-retry",
        "bot",
        Some("t-other"),
        "task:t-other",
        "pending",
        None,
        None,
        Some("srv-with-running"),
        None,
        None,
    );
    // 3. Running attempt already marked handoff + pending retry -> preserves handoff, ZERO reports.
    seed_request(
        &mut h.db,
        "keep-run",
        "bot",
        Some("t-keep"),
        "task:t-keep",
        "running",
        None,
        Some("srv-already-handoff"),
        None,
        Some("handoff"),
        None,
    );
    seed_request(
        &mut h.db,
        "keep-retry",
        "bot",
        Some("t-keep"),
        "task:t-keep",
        "pending",
        None,
        None,
        Some("srv-already-handoff"),
        None,
        None,
    );
    // 4. Handoff task_stop on t-hand (now owned by bot2): cancels bot's pending retry (no report!),
    // marks bot's running row handoff, leaves bot2's pending row untouched.
    seed_request(
        &mut h.db,
        "hand-bot-p",
        "bot",
        Some("t-hand"),
        "task:t-hand",
        "pending",
        None,
        None,
        Some("srv-hand-retry"),
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "hand-bot-r",
        "bot",
        Some("t-hand"),
        "task:t-hand",
        "running",
        None,
        Some("s-hand-r"),
        None,
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "hand-bot2-p",
        "bot2",
        Some("t-hand"),
        "task:t-hand",
        "pending",
        None,
        None,
        None,
        None,
        None,
    );
    // 4b. Done task still owned by bot -> handoff=true -> running gets termination_reason='handoff'.
    seed_request(
        &mut h.db,
        "done-bot-r",
        "bot",
        Some("t-done"),
        "task:t-done",
        "running",
        None,
        Some("s-done-r"),
        None,
        None,
        None,
    );
    // 5. Paused task_stop on t-pause (owned by bot): cancels claimed (clearing lease columns),
    // marks bot's running user_done, does NOT touch bot2.
    seed_request(
        &mut h.db,
        "pause-bot-c",
        "bot",
        Some("t-pause"),
        "task:t-pause",
        "claimed",
        None,
        None,
        None,
        None,
        None,
    );
    seed_request(
        &mut h.db,
        "pause-bot-r",
        "bot",
        Some("t-pause"),
        "task:t-pause",
        "running",
        None,
        Some("s-pause-r"),
        None,
        None,
        None,
    );

    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        6
    );

    // Exactly TWO pending_session_reports: srv-only-retry and srv-bad-thread (none for task_stop or running sessions).
    let reports = load_pending_reports(&mut h.db).unwrap();
    assert_eq!(reports.len(), 2, "unexpected reports: {reports:?}");
    assert_eq!(reports[0].session_id, "srv-only-retry");
    let body0: Value = serde_json::from_str(&reports[0].payload_json).unwrap();
    assert_eq!(
        body0,
        json!({"taskId":"t-retry","threadId":"th","state":"ended","outcome":"stopped"})
    );
    assert_eq!(reports[1].session_id, "srv-bad-thread");
    let body1: Value = serde_json::from_str(&reports[1].payload_json).unwrap();
    assert_eq!(
        body1,
        json!({"taskId":"t-retry","threadId":null,"state":"ended","outcome":"stopped"})
    );

    // Prove both persisted reports actually deliver to the real server via delivery::flush.
    flush(
        &mut h.db,
        h.addr,
        |_| Ok(NOW.into()),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(load_pending_reports(&mut h.db).unwrap().is_empty());
    for sid in ["srv-only-retry", "srv-bad-thread"] {
        let srv_row =
            h.ws.query_one(
                "SELECT state, outcome FROM agent_sessions WHERE id=$1",
                &[&sid],
            )
            .unwrap();
        assert_eq!(srv_row.get::<_, &str>(0), "ended");
        assert_eq!(srv_row.get::<_, Option<&str>>(1), Some("stopped"));
    }

    // Verify per-row statuses & termination reasons.
    let check = |db: &mut Client, id: &str| -> (String, Option<String>) {
        let r = db
            .query_one(
                "SELECT status, termination_reason FROM agent_session_requests WHERE id=$1",
                &[&id],
            )
            .unwrap();
        (r.get(0), r.get(1))
    };
    assert_eq!(check(&mut h.db, "retry-only"), ("cancelled".into(), None));
    assert_eq!(
        check(&mut h.db, "bad-thread-retry"),
        ("cancelled".into(), None)
    );
    assert_eq!(check(&mut h.db, "other-retry"), ("pending".into(), None));
    assert_eq!(
        check(&mut h.db, "both-run"),
        ("running".into(), Some("user_done".into()))
    );
    assert_eq!(check(&mut h.db, "both-retry"), ("cancelled".into(), None));
    assert_eq!(
        check(&mut h.db, "keep-run"),
        ("running".into(), Some("handoff".into()))
    );
    assert_eq!(check(&mut h.db, "keep-retry"), ("cancelled".into(), None));
    assert_eq!(check(&mut h.db, "hand-bot-p"), ("cancelled".into(), None));
    assert_eq!(
        check(&mut h.db, "hand-bot-r"),
        ("running".into(), Some("handoff".into()))
    );
    assert_eq!(check(&mut h.db, "hand-bot2-p"), ("pending".into(), None));
    assert_eq!(
        check(&mut h.db, "done-bot-r"),
        ("running".into(), Some("handoff".into()))
    );
    assert_eq!(check(&mut h.db, "pause-bot-c"), ("cancelled".into(), None));
    let cleared = h
        .db
        .query_one(
            "SELECT claimed_by, claimed_at, claim_token, claim_expires_at FROM agent_session_requests WHERE id='pause-bot-c'",
            &[],
        )
        .unwrap();
    assert_eq!(
        (
            cleared.get::<_, Option<&str>>(0),
            cleared.get::<_, Option<&str>>(1),
            cleared.get::<_, Option<&str>>(2),
            cleared.get::<_, Option<&str>>(3),
        ),
        (None, None, None, None)
    );
    assert_eq!(
        check(&mut h.db, "pause-bot-r"),
        ("running".into(), Some("user_done".into()))
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn context_permissions_private_thread_and_handover_unavailable() {
    let fail_sessions = Arc::new(AtomicBool::new(false));
    let fail_sessions_hook = fail_sessions.clone();
    let mut h = start_with_hook("ctx", move |path| {
        if path == "/api/actions/search_sessions" && fail_sessions_hook.load(Ordering::SeqCst) {
            Some(StatusCode::SERVICE_UNAVAILABLE)
        } else {
            None
        }
    });
    persist_agent_runner_key(&mut h.db, "bot", "secret", NOW).unwrap();
    h.ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,owner_user_id,created_at,key_hash) VALUES
            ('pat','Pat','human','founder','active',NULL,'2025',NULL),
            ('bot','Bot','ai','agent','active','pat','2025',encode(sha256('secret'),'hex')),
            ('sys','Sys','ai','system','active',NULL,'2025',encode(sha256('sys-secret'),'hex')),
            ('ret','Ret','ai','agent','retired','pat','2025',encode(sha256('ret-secret'),'hex'));
         UPDATE users SET run=true WHERE id='ret';
         INSERT INTO teams(id,name,created_at) VALUES ('t','TeamA','2025'),('t2','TeamB','2025');
         INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t'),('pat','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('priv','user','pat','pat','[\"pat\"]','2025','2025'),
            ('pub','team','t','pat','[\"pat\",\"bot\"]','2025','2025');
         INSERT INTO messages(id,thread_id,sender_id,type,payload,client_key,created_at) VALUES
            ('m1','pub','pat','plain','{\"text\":\"visible line\"}','ck1','2025-01-01'),
            ('m2','priv','pat','plain','{\"text\":\"secret line\"}','ck2','2025-01-01');
         INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
            ('id-doc','user','bot','Identity','I am Bot','markdown','active',1,'agent_file','agent','bot','pat','2025','2025'),
            ('team-doc','team','t','Guide','Team guide','markdown','active',1,'ordinary',NULL,NULL,'pat','2025','2025');
         INSERT INTO tasks(id,team_id,title,description,description_format,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('t-priv','t','Private Thread Task','<p>secret html</p>','html','bot','ready','priv','2025','2025'),
            ('t-pub','t','Public Task','plain desc','plain','bot','ready','pub','2025','2025'),
            ('t-other-team','t2','Other Team','desc','plain','bot','ready','pub','2025','2025'),
            ('t-ret','t','Retired Task','desc','plain','ret','ready','pub','2025','2025');
         INSERT INTO agent_sessions(id,agent_id,task_id,thread_id,state,handover_notes,ended_at,queued_at) VALUES
            ('prev-s','bot','t-pub','pub','ended','Carry forward X','2025-12-01','2025-11-01');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('i-priv','bot','task_run','k1','t-priv','2025-01-01'),
            ('i-pub','bot','task_run','k2','t-pub','2025-01-02'),
            ('i-team','bot','task_run','k3','t-other-team','2025-01-03'),
            ('i-ret-run','ret','task_run','k4','t-ret','2025-01-04'),
            ('i-ret-stop','ret','task_stop','k5','t-ret','2025-01-05');",
    )
    .unwrap();

    // 1. System agent is refused.
    persist_agent_runner_key(&mut h.db, "sys", "sys-secret", NOW).unwrap();
    assert!(matches!(
        pickup(&mut h.db, h.addr, "sys", NOW, &mut Default::default()),
        Err(Error::Refused)
    ));

    // 2. Retired run skips task_run (marks read without queuing) but still processes task_stop.
    persist_agent_runner_key(&mut h.db, "ret", "ret-secret", NOW).unwrap();
    seed_request(
        &mut h.db,
        "ret-p",
        "ret",
        Some("t-ret"),
        "task:t-ret",
        "pending",
        None,
        None,
        None,
        None,
        None,
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "ret", NOW, &mut Default::default()).unwrap(),
        2
    );
    assert_eq!(
        h.db.query_one(
            "SELECT status FROM agent_session_requests WHERE id='ret-p'",
            &[]
        )
        .unwrap()
        .get::<_, &str>(0),
        "cancelled"
    );
    assert!(
        h.db.query(
            "SELECT id FROM agent_session_requests WHERE idempotency_key='inbox:i-ret-run'",
            &[]
        )
        .unwrap()
        .is_empty()
    );

    // 3. When search_sessions (handoverNotes) is unavailable (503), member-team tasks stay unread
    // (NotYet), while non-member team task (no search_sessions needed) STILL queues!
    fail_sessions.store(true, Ordering::SeqCst);
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let team_payload: Value = serde_json::from_str(
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE idempotency_key='inbox:i-team'",
            &[],
        )
        .unwrap()
        .get(0),
    )
    .unwrap();
    assert!(team_payload.get("contextBundle").is_none());
    assert_eq!(team_payload["agentConfig"]["persona"], "I am Bot");

    // 4. Restore search_sessions -> private thread (422 not_found -> Missing) still queues without
    // transcript, its HTML description as written; public thread includes handoverNotes + docs.
    fail_sessions.store(false, Ordering::SeqCst);
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        2
    );

    let priv_payload: Value = serde_json::from_str(
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE idempotency_key='inbox:i-priv'",
            &[],
        )
        .unwrap()
        .get(0),
    )
    .unwrap();
    assert!(priv_payload.get("transcript").is_none());
    assert_eq!(
        priv_payload["contextBundle"]["task"]["description"],
        "<p>secret html</p>"
    );
    assert!(!priv_payload.to_string().contains("secret line"));

    let pub_payload: Value = serde_json::from_str(
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE idempotency_key='inbox:i-pub'",
            &[],
        )
        .unwrap()
        .get(0),
    )
    .unwrap();
    assert_eq!(
        pub_payload["contextBundle"]["handoverNotes"],
        "Carry forward X"
    );
    assert_eq!(pub_payload["agentConfig"]["persona"], "I am Bot");
    // A task run never reads its thread's messages.
    assert!(pub_payload.get("transcript").is_none());
    assert!(
        pub_payload["contextBundle"]["documents"]
            .to_string()
            .contains("Team guide")
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn stale_key_refused_on_open_thread_and_mid_pass_revocation_blocks_stop_and_enqueue() {
    // Part A: HTTP 401 during open_thread or search_sessions MUST fail with Error::Revoked,
    // never silently drop transcript or treat stale key as NotYet.
    let fail_path = Arc::new(std::sync::Mutex::new("/api/actions/open_thread"));
    let fail_path_hook = fail_path.clone();
    let mut h = start_with_hook("stale_thread", move |path| {
        (path == *fail_path_hook.lock().unwrap()).then_some(StatusCode::UNAUTHORIZED)
    });
    persist_agent_runner_key(&mut h.db, "bot", "secret", NOW).unwrap();
    h.ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
         INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025');
         INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('th','team','t','bot','[\"bot\"]','2025','2025');
         INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('a','t','Task','bot','ready','th','2025','2025');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('i1','bot','task_run','k1','a','2025-01-01');",
    )
    .unwrap();
    assert!(matches!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()),
        Err(Error::Revoked)
    ));
    *fail_path.lock().unwrap() = "/api/actions/search_sessions";
    assert!(matches!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()),
        Err(Error::Revoked)
    ));
    assert!(
        h.db.query("SELECT id FROM agent_session_requests", &[])
            .unwrap()
            .is_empty()
    );

    // Part B: Mid-pass moved_away=1 in runner DB blocks BOTH task_stop AND stop commits!
    let revoke_url = Arc::new(std::sync::Mutex::new(String::new()));
    let revoke_target = revoke_url.clone();
    let mut h2 = start_with_hook("stale_mid", move |path| {
        if path == "/api/actions/open_task" {
            let url = revoke_target.lock().unwrap().clone();
            if !url.is_empty() {
                std::thread::spawn(move || {
                    let mut peer = Client::connect(&url, NoTls).unwrap();
                    mark_agent_runner_key_moved_away(&mut peer, "bot", "secret", NOW).unwrap();
                })
                .join()
                .unwrap();
            }
        }
        None
    });
    *revoke_url.lock().unwrap() = h2.local_url.clone();
    persist_agent_runner_key(&mut h2.db, "bot", "secret", NOW).unwrap();
    h2.ws
        .batch_execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
                ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
             INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025');
             INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t');
             INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                ('th','team','t','bot','[\"bot\"]','2025','2025');
             INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
                ('a','t','Task','bot','in_progress','th','2025','2025');
             INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
                ('ts1','bot','task_stop','k1','a','2025-01-01');",
        )
        .unwrap();
    seed_request(
        &mut h2.db,
        "req-keep",
        "bot",
        Some("a"),
        "task:a",
        "pending",
        None,
        None,
        None,
        None,
        None,
    );
    assert!(matches!(
        pickup(&mut h2.db, h2.addr, "bot", NOW, &mut Default::default()),
        Err(Error::Refused)
    ));
    // Request was NOT cancelled because key moved away before commit!
    assert_eq!(
        h2.db
            .query_one(
                "SELECT status FROM agent_session_requests WHERE id='req-keep'",
                &[]
            )
            .unwrap()
            .get::<_, &str>(0),
        "pending"
    );

    // Part C: Mid-pass moved_away=1 on `stop` (which does not call open_task) blocks stop_session too!
    let revoke_url_c = Arc::new(std::sync::Mutex::new(String::new()));
    let revoke_target_c = revoke_url_c.clone();
    let mut h3 = start_with_hook("stale_stop", move |path| {
        if path == "/api/actions/open_user" {
            let url = revoke_target_c.lock().unwrap().clone();
            if !url.is_empty() {
                std::thread::spawn(move || {
                    let mut peer = Client::connect(&url, NoTls).unwrap();
                    mark_agent_runner_key_moved_away(&mut peer, "bot", "secret", NOW).unwrap();
                })
                .join()
                .unwrap();
            }
        }
        None
    });
    *revoke_url_c.lock().unwrap() = h3.local_url.clone();
    persist_agent_runner_key(&mut h3.db, "bot", "secret", NOW).unwrap();
    h3.ws
        .batch_execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
                ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
             INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
                ('s1','bot','stop','k1','srv-1','2025-01-01');",
        )
        .unwrap();
    seed_request(
        &mut h3.db,
        "retry-keep",
        "bot",
        Some("a"),
        "task:a",
        "pending",
        None,
        None,
        Some("srv-1"),
        None,
        None,
    );
    assert!(matches!(
        pickup(&mut h3.db, h3.addr, "bot", NOW, &mut Default::default()),
        Err(Error::Refused)
    ));
    assert_eq!(
        h3.db
            .query_one(
                "SELECT status FROM agent_session_requests WHERE id='retry-keep'",
                &[]
            )
            .unwrap()
            .get::<_, &str>(0),
        "pending"
    );
    assert!(load_pending_reports(&mut h3.db).unwrap().is_empty());
}
