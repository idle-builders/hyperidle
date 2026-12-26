use super::support;

use crate::{
    Turn, queue,
    worker::{Error, TurnRequest, Worker},
};
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use serde_json::json;
use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Queues work for a runnable agent, as every real request carries it.
fn enqueue(
    db: &mut Client,
    baked: &serde_json::Value,
    key: &str,
    at: &str,
) -> Result<String, queue::Error> {
    let mut baked = baked.clone();
    let config = &mut baked["agentConfig"];
    if config.is_null() {
        *config = json!({});
    }
    config["kind"] = "ai".into();
    config["status"] = "active".into();
    queue::enqueue(db, &baked, key, at)
}

struct Harness {
    _temp: support::Databases,
    _rt: tokio::runtime::Runtime,
    server_stop: CancellationToken,
    addr: SocketAddr,
    remote: String,
    local: String,
    spaces: tempfile::TempDir,
    /// Paths the server answers with 503.
    broken: Arc<Mutex<Vec<&'static str>>>,
}

impl Harness {
    fn new(name: &str) -> Self {
        let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let mut temp = support::Databases {
            admin: Client::connect(&url, NoTls).unwrap(),
            names: vec![],
        };
        let remote = temp.prepare(&url, &format!("{name}_ws"), Store::LocalWorkspace, "db");
        let local = temp.prepare(&url, &format!("{name}_local"), Store::Runner, "runner-db");
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server_stop = CancellationToken::new();
        let stop_clone = server_stop.clone();
        let remote_clone = remote.clone();
        let broken: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let gate = broken.clone();
        let addr = rt.block_on(async move {
            let (db, driver) = tokio_postgres::connect(&remote_clone, NoTls).await.unwrap();
            tokio::spawn(driver);
            let app = hyperidle_server::router(
                hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
                "deployment",
                "1",
            )
            .unwrap()
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let down = gate.lock().unwrap().contains(&req.uri().path());
                    async move {
                        if down {
                            return axum::response::IntoResponse::into_response(
                                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            );
                        }
                        next.run(req).await
                    }
                },
            ));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                axum::serve(listener, app)
                    .with_graceful_shutdown(stop_clone.cancelled_owned())
                    .await
                    .unwrap()
            });
            addr
        });
        Self {
            _temp: temp,
            _rt: rt,
            server_stop,
            addr,
            remote,
            local,
            spaces: tempfile::tempdir().unwrap(),
            broken,
        }
    }

    fn ws(&self) -> Client {
        Client::connect(&self.remote, NoTls).unwrap()
    }

    fn local(&self) -> Client {
        Client::connect(&self.local, NoTls).unwrap()
    }

    fn seed_basic_workspace(&self) {
        self.ws()
            .batch_execute(
                r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
                    ('person','Person','human','founder','active','2025',encode(sha256('person-key'),'hex')),
                    ('bot','Bot','ai','agent','active','2025',encode(sha256('bot-key'),'hex')),
                    ('bot2','Bot2','ai','agent','active','2025',encode(sha256('bot2-key'),'hex'));
                   INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025');
                   INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
                    ('person','t',true),('bot','t',false),('bot2','t',false);
                   INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                    ('th','team','t','person','["person","bot","bot2"]','2025','2025');
                   INSERT INTO tasks(id,team_id,title,description,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
                    ('task-1','t','First task','Carry out work','bot','accepted','th','2025','2025'),
                    ('task-2','t','Second task','Other work','bot2','accepted','th','2025','2025');"#,
            )
            .unwrap();
        let mut db = self.local();
        let now = "2026-01-01T00:00:00.000Z";
        persist_agent_runner_key(&mut db, "bot", "bot-key", now).unwrap();
        persist_agent_runner_key(&mut db, "bot2", "bot2-key", now).unwrap();
    }
}

mod notices;

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) {
    let start = Instant::now();
    while !pred() {
        assert!(start.elapsed() < timeout, "timed out waiting for condition");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn single_profile_lock_and_startup_recovery() {
    let h = Harness::new("lock");
    h.seed_basic_workspace();

    // Seed a crashed running request + active session before startup.
    let mut db = h.local();
    db.batch_execute(
        r#"INSERT INTO agent_session_requests(
               id,source_kind,source_id,stream_id,task_id,agent_id,prompt_mode,
               source_correlation_json,idempotency_key,status,session_id,created_at,updated_at
           ) VALUES (
               'crashed-req','task','task-1','task:task-1','task-1','bot','task',
               '{"taskId":"task-1"}','k-crashed','running','crashed-sess',
               '2025-01-01T00:00:00.000Z','2025-01-01T00:00:00.000Z'
           );
           INSERT INTO sessions(
               id,request_id,agent_id,task_id,source_kind,source_id,
               source_correlation_json,model_tier,started_at,state
           ) VALUES (
               'crashed-sess','crashed-req','bot','task-1','task','task-1',
               '{"taskId":"task-1"}','default','2025-01-01T00:00:00.000Z','active'
           );"#,
    )
    .unwrap();

    let mut w1 = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();

    // Startup recovered the crashed session under the exclusive profile lock.
    let req_row = db
        .query_one(
            "SELECT status, error_code FROM agent_session_requests WHERE id='crashed-req'",
            &[],
        )
        .unwrap();
    assert_eq!(req_row.get::<_, String>(0), "failed");
    assert_eq!(
        req_row.get::<_, Option<String>>(1).as_deref(),
        Some("RUNTIME_LOST")
    );
    let sess_state: String = db
        .query_one("SELECT state FROM sessions WHERE id='crashed-sess'", &[])
        .unwrap()
        .get(0);
    assert_eq!(sess_state, "crashed");

    // Second Worker::open on the same profile returns Error::Busy.
    assert!(matches!(
        Worker::open(&h.local, h.addr, "person-key", h.spaces.path()),
        Err(Error::Busy)
    ));

    // As in the old app, the interrupted run is over: no other try.
    let requests: i64 = db
        .query_one("SELECT count(*) FROM agent_session_requests", &[])
        .unwrap()
        .get(0);
    assert_eq!(requests, 1);

    // Tick tells the workspace server that the run failed.
    w1.tick().unwrap();
    let ended = h
        .ws()
        .query_one(
            "SELECT state, outcome, failure_reason FROM agent_sessions WHERE id='crashed-sess'",
            &[],
        )
        .unwrap();
    assert_eq!(
        (
            ended.get::<_, &str>(0),
            ended.get::<_, &str>(1),
            ended.get::<_, &str>(2)
        ),
        ("ended", "failed", "The runner stopped unexpectedly.")
    );

    // Shutdown releases the profile lock so a new Worker can open.
    w1.shutdown().unwrap();
    let w2 = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    assert!(matches!(
        Worker::open(&h.local, h.addr, "person-key", h.spaces.path()),
        Err(Error::Busy)
    ));

    // Drop also releases the profile lock.
    drop(w2);
    let w3 = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    w3.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn no_launch_after_ownership_lost() {
    let mut h = Harness::new("owner_lost");
    h.seed_basic_workspace();
    let launches = Arc::new(AtomicUsize::new(0));
    let gate_entered = Arc::new(AtomicBool::new(false));
    let gate_cancelled = Arc::new(AtomicBool::new(false));

    let launches_run = launches.clone();
    let entered_run = gate_entered.clone();
    let cancelled_run = gate_cancelled.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let launches = launches_run.clone();
            let entered = entered_run.clone();
            let cancelled = cancelled_run.clone();
            async move {
                launches.fetch_add(1, Ordering::SeqCst);
                entered.store(true, Ordering::SeqCst);
                req.cancel.cancelled().await;
                cancelled.store(true, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    // Launch an active turn for bot.
    let mut db = h.local();
    let req1 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "run-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        gate_entered.load(Ordering::SeqCst)
    });
    assert_eq!(launches.load(Ordering::SeqCst), 1);

    // A second runner takes ownership through the same control call as the app.
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("repo");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("keep"), "original").unwrap();
    let control = |worker: &mut Worker, kind: &str| {
        worker.control(
            json!({"reqId":"test","type":kind,"agentId":"bot","name":"repo","path":source}),
        )
    };
    assert_eq!(control(&mut worker, "folder_add")["data"]["ok"], true);
    let link = worker.active[0]
        .space
        .ancestors()
        .nth(2)
        .unwrap()
        .join("repo");
    let target = std::fs::read_link(&link).unwrap();
    assert_eq!(
        target.canonicalize().unwrap(),
        source.canonicalize().unwrap()
    );
    hyperidle_storage::reports::persist_pending_report(
        &mut db,
        "stale",
        "bot",
        r#"{"state":"running","taskId":"task-1"}"#,
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let other_url = h._temp.prepare(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        "second",
        Store::Runner,
        "runner-db",
    );
    let spaces = tempfile::tempdir().unwrap();
    let next = Arc::new(AtomicUsize::new(0));
    let count = next.clone();
    let mut other = Worker::open_with(
        &other_url,
        h.addr,
        "person-key",
        spaces.path(),
        move |req: TurnRequest| {
            count.fetch_add(1, Ordering::SeqCst);
            async move {
                assert!(
                    !req.space
                        .ancestors()
                        .nth(2)
                        .unwrap()
                        .join("repo")
                        .try_exists()
                        .unwrap()
                );
                Ok(Turn {
                    usage: None,
                    id: "new-turn".into(),
                    text: "New assignment".into(),
                })
            }
        },
    )
    .unwrap();
    assert_eq!(control(&mut other, "state")["held"], false);
    assert_eq!(control(&mut other, "take")["held"], true);
    assert_eq!(control(&mut other, "state")["held"], true);
    assert_eq!(control(&mut other, "folder_list")["data"], json!([]));
    let req2 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:other-stream",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "run-2",
        "2026-01-01T00:00:01.000Z",
    )
    .unwrap();

    // Tick detects 401 -> cancels live turn and queued request.
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        let status: String = db
            .query_one(
                "SELECT status FROM agent_session_requests WHERE id=$1",
                &[&req1],
            )
            .unwrap()
            .get(0);
        status == "cancelled"
    });
    assert!(gate_cancelled.load(Ordering::SeqCst));
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    assert_eq!(
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&req2]
        )
        .unwrap()
        .get::<_, String>(0),
        "cancelled"
    );

    // Even if another pending request arrives for the moved-away bot, tick MUST NOT admit or launch it,
    // AND must cancel it cleanly rather than stranding it in `claimed`.
    let req3 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:late-stream",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "run-3",
        "2026-01-01T00:00:02.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    let r3 = db
        .query_one(
            "SELECT status, session_id, claim_token FROM agent_session_requests WHERE id=$1",
            &[&req3],
        )
        .unwrap();
    assert_eq!(r3.get::<_, String>(0), "cancelled");
    assert_eq!(r3.get::<_, Option<String>>(1), None);
    assert_eq!(r3.get::<_, Option<String>>(2), None);

    // Even if moved_away=1 is set directly in local DB for bot2 (bypassing HTTP 401),
    // tick MUST NOT admit or launch a queued request for bot2 and must cancel it.
    db.execute(
        "UPDATE agent_runner_keys SET moved_away=1 WHERE agent_id='bot2'",
        &[],
    )
    .unwrap();
    let req4 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-2","taskId":"task-2",
            "defaultAgentId":"bot2","streamId":"task:task-2",
            "sourceCorrelation":{"taskId":"task-2"}
        }),
        "run-4",
        "2026-01-01T00:00:03.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    let r4 = db
        .query_one(
            "SELECT status, session_id, claim_token FROM agent_session_requests WHERE id=$1",
            &[&req4],
        )
        .unwrap();
    assert_eq!(r4.get::<_, String>(0), "cancelled");
    assert_eq!(r4.get::<_, Option<String>>(1), None);
    assert_eq!(r4.get::<_, Option<String>>(2), None);

    assert_eq!(control(&mut worker, "state")["held"], false);
    assert_eq!(control(&mut worker, "folder_remove")["type"], "error");
    assert_eq!(
        std::fs::read_to_string(source.join("keep")).unwrap(),
        "original"
    );
    assert_eq!(h.ws().query_one("SELECT count(*) FROM agent_sessions WHERE agent_id='bot' AND state='ended' AND outcome='stopped'",&[]).unwrap().get::<_,i64>(0),1);
    h.ws()
        .execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
         VALUES ('next','bot','task_run','next-run','task-1','2026-01-01T00:00:04.000Z')",
            &[],
        )
        .unwrap();
    worker.tick().unwrap();
    assert_eq!(launches.load(Ordering::SeqCst), 1);
    wait_until(Duration::from_secs(4), || {
        other.tick().unwrap();
        h.ws()
            .query_one(
                "SELECT count(*) FROM agent_sessions WHERE agent_id='bot' AND outcome='completed'",
                &[],
            )
            .unwrap()
            .get::<_, i64>(0)
            == 1
    });
    assert_eq!(next.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_link(&link).unwrap(), target);
    assert_eq!(control(&mut worker, "take")["held"], true);
    assert_eq!(control(&mut other, "state")["held"], false);
    assert_eq!(
        control(&mut worker, "folder_list")["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        db.query(
            "SELECT FROM pending_session_reports WHERE agent_id='bot'",
            &[]
        )
        .unwrap()
        .is_empty()
    );
    worker.tick().unwrap();
    assert!(
        h.ws()
            .query("SELECT FROM agent_sessions WHERE id='stale'", &[])
            .unwrap()
            .is_empty()
    );
    other.shutdown().unwrap();
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn revoked_person_stops_turn() {
    let h = Harness::new("person_lost");
    h.seed_basic_workspace();
    let launches = Arc::new(AtomicUsize::new(0));
    let gate_entered = Arc::new(AtomicBool::new(false));
    let gate_cancelled = Arc::new(AtomicBool::new(false));

    let launches_run = launches.clone();
    let entered_run = gate_entered.clone();
    let cancelled_run = gate_cancelled.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let launches = launches_run.clone();
            let entered = entered_run.clone();
            let cancelled = cancelled_run.clone();
            async move {
                launches.fetch_add(1, Ordering::SeqCst);
                entered.store(true, Ordering::SeqCst);
                req.cancel.cancelled().await;
                cancelled.store(true, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    // Launch an active turn for bot.
    let mut db = h.local();
    let req1 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "run-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        gate_entered.load(Ordering::SeqCst)
    });
    assert_eq!(launches.load(Ordering::SeqCst), 1);

    hyperidle_storage::reports::persist_pending_report(
        &mut db,
        "queued-before-logout",
        "bot",
        r#"{"state":"running","taskId":"task-1"}"#,
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    for payload in [
        r#"{"state":"running"}"#,
        r#"{"state":"ended","outcome":"completed"}"#,
    ] {
        hyperidle_storage::reports::persist_pending_report(
            &mut db,
            "already-done",
            "bot",
            payload,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
    }
    h.ws()
        .execute("UPDATE users SET key_hash=NULL WHERE id='person'", &[])
        .unwrap();
    assert!(matches!(worker.tick(), Err(Error::Revoked)));
    worker.shutdown().unwrap();
    assert!(load_held_agent_runner_keys(&mut db).unwrap().is_empty());
    let reports = hyperidle_storage::reports::load_pending_reports(&mut db).unwrap();
    for (id, outcome) in [
        ("queued-before-logout", "stopped"),
        ("already-done", "completed"),
    ] {
        let mut matching = reports.iter().filter(|r| r.session_id == id);
        let report = matching.next().unwrap();
        assert!(matching.next().is_none());
        assert_eq!(report.attempt_count, 0);
        let body: serde_json::Value = serde_json::from_str(&report.payload_json).unwrap();
        assert_eq!(body["state"], "ended");
        assert_eq!(body["outcome"], outcome);
    }
    assert!(
        h.ws()
            .query_opt(
                "SELECT FROM agent_sessions WHERE id='queued-before-logout'",
                &[]
            )
            .unwrap()
            .is_none()
    );
    assert!(gate_cancelled.load(Ordering::SeqCst));
    assert_eq!(
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&req1]
        )
        .unwrap()
        .get::<_, String>(0),
        "cancelled"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn prompt_contains_task_context() {
    let h = Harness::new("prompt");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        r#"INSERT INTO tasks(id,team_id,title,description,done_when,state,thread_id,created_at,updated_at) VALUES
            ('parent-t','t','Parent Objective','Parent description details','[{"id":"d0","what":"parent done","by":"check","how":null,"state":"open"}]','in_progress','th','2025','2025');
           UPDATE tasks SET
            parent_task_id='parent-t',
            title='Ship billing export',
            description='Generate CSV export with UTC timestamps',
            done_when='[{"id":"d1","what":"csv passes schema","by":"check","how":null,"state":"open"}]',
            notes='Keep header column names stable.',
            dependencies='["dep-task-9"]'
            WHERE id='task-1';
           INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
            ('doc-guide','team','t','Billing Format Guide','Always format money in integer cents.','markdown','active',1,'ordinary',NULL,NULL,'person','2025','2025'),
            ('doc-persona','agent','bot','Bot Persona','You are the meticulous billing specialist.','markdown','active',1,'agent_file','agent','bot','person','2025','2025');
           INSERT INTO messages(id,sender_id,thread_id,created_at,type,payload,client_key) VALUES
            ('msg-1','person','th','2025-01-01T00:00:00.000Z','plain','{"text":"Remember to include zero-amount invoices."}','ck-1');
           INSERT INTO agent_sessions(id,agent_id,task_id,thread_id,state,outcome,handover_notes,started_at,ended_at) VALUES
            ('prev-sess','bot','task-1','th','ended','completed','Schema verified; implement CSV writer next.','2025-01-01T00:00:00.000Z','2025-01-01T00:01:00.000Z');
           INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
            ('inb-1','bot','task_run','req-1','task-1','2026-01-01T00:00:00.000Z');"#,
    )
    .unwrap();

    let prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let prompts_run = prompts.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let prompts = prompts_run.clone();
            async move {
                std::fs::create_dir_all(req.space.join("work")).unwrap();
                std::fs::write(
                    req.space.join("work/session-notes.md"),
                    "Handover from disk.",
                )
                .unwrap();
                prompts.lock().unwrap().push(req.prompt);
                Ok(Turn {
                    usage: Some(json!({
                        "input": 120,
                        "output": 45,
                        "cachedInput": 30,
                        "cacheCreationInput": 15
                    })),
                    id: "prog-sess-1".into(),
                    text: "Completed export".into(),
                })
            }
        },
    )
    .unwrap();

    // Tick picks up inbox task_run, bakes full task context, claims, admits, and launches.
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        prompts.lock().unwrap().len() == 1
            && h.local()
                .query_one(
                    "SELECT count(*) FROM sessions WHERE state='done' AND harness_session_id='prog-sess-1'",
                    &[],
                )
                .unwrap()
                .get::<_, i64>(0)
                == 1
    });

    assert_eq!(
        ws.query_one(
            "SELECT handover_notes FROM agent_sessions WHERE task_id='task-1' AND id<>'prev-sess'",
            &[]
        )
        .unwrap()
        .get::<_, String>(0),
        "Handover from disk."
    );
    let full_prompt = prompts.lock().unwrap()[0].clone();
    let space = std::path::PathBuf::from(
        h.local()
            .query_one(
                "SELECT sandbox_snapshot FROM sessions WHERE harness_session_id='prog-sess-1'",
                &[],
            )
            .unwrap()
            .get::<_, String>(0),
    );
    assert!(space.join("AGENTS.md").is_file());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(space.join(".fabric/manifest.json")).unwrap())
            .unwrap();
    let path = manifest["items"]["doc-guide"]["source_path"]
        .as_str()
        .unwrap();
    assert!(path.contains("Billing_Format_Guide"));
    assert_eq!(
        std::fs::read_to_string(space.join(path)).unwrap(),
        "Always format money in integer cents."
    );
    assert!(!full_prompt.contains("Always format money in integer cents."));
    let tokens_actual: String = h
        .ws()
        .query_one(
            "SELECT tokens_actual_json FROM tasks WHERE id='task-1'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&tokens_actual).unwrap(),
        json!({"input": 120, "output": 45, "cachedInput": 30, "cacheCreationInput": 15})
    );
    assert_eq!(
        full_prompt,
        "Your task: Ship billing export\n\nGenerate CSV export with UTC timestamps\n\nThis serves: Parent Objective (done when: parent done)"
    );
    let instructions = std::fs::read_to_string(space.join("AGENTS.md")).unwrap();
    assert!(instructions.starts_with("You are the meticulous billing specialist."));

    // A task run of an agent outside the task's team carries no task context.
    let mut db = h.local();
    enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-no-bundle","taskId":"task-no-bundle",
            "defaultAgentId":"bot","streamId":"task:task-no-bundle",
            "sourceCorrelation":{"taskId":"task-no-bundle"}
        }),
        "k-no-bundle",
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        prompts.lock().unwrap().len() == 2
    });
    assert_eq!(prompts.lock().unwrap()[1], "proceed");

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_program_that_fails_after_returning_its_work_is_not_retried() {
    let h = Harness::new("returned");
    h.seed_basic_workspace();
    let mut db = h.local();
    let local = h.local.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let local = local.clone();
            async move {
                // What Actions::call does when the agent hands its task in.
                let (db, io) = tokio_postgres::connect(&local, NoTls).await.unwrap();
                tokio::spawn(io);
                db.batch_execute("UPDATE sessions SET outcome='completed' WHERE state='active'")
                    .await
                    .unwrap();
                req.gate.observe(
                    "edit_task",
                    &json!({"id":"task-1","state":"done"}),
                    Some("task-1"),
                    "bot",
                );
                Err(io::Error::other("Program ended before result"))
            }
        },
    )
    .unwrap();
    enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "returned",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(5), || {
        worker.tick().unwrap();
        worker.active.is_empty()
    });
    let rows: Vec<String> = db
        .query("SELECT status FROM agent_session_requests", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(rows, ["completed"]);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn genuine_errors_do_not_strand_turns() {
    let h = Harness::new("errors");
    h.seed_basic_workspace();
    let mut db = h.local();

    let launches = Arc::new(AtomicUsize::new(0));
    let mode = Arc::new(Mutex::new("retryable"));

    let launches_run = launches.clone();
    let mode_run = mode.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |_req: TurnRequest| {
            let launches = launches_run.clone();
            let current = *mode_run.lock().unwrap();
            async move {
                launches.fetch_add(1, Ordering::SeqCst);
                match current {
                    "retryable" => Err(io::Error::other("transient crash boom")),
                    "no_retry" => Err(io::Error::other(
                        "prompt is too long: context_length_exceeded",
                    )),
                    "panic" => panic!("unexpected task panic"),
                    "ok" => Ok(Turn {
                        usage: None,
                        id: "prog-ok".into(),
                        text: "Recovered fine".into(),
                    }),
                    _ => unreachable!(),
                }
            }
        },
    )
    .unwrap();

    // 1. Pre-admission genuine errors: unsupported harness_type, and unwritable space_path.
    let blocking_file = h.spaces.path().join("not-a-directory");
    std::fs::write(&blocking_file, "blocker").unwrap();

    let pre_cases = [
        ("bad-harness", "bogus-harness", None, "owner"),
        (
            "bad-space",
            "claude-code",
            Some(blocking_file.to_str().unwrap()),
            "owner",
        ),
    ];
    for (case, harness_type, space_path, login) in pre_cases {
        db.execute(
            "INSERT INTO agent_run_config(agent_user_id,harness_type,space_path,login)
             VALUES('bot',$1,$2,$3)
             ON CONFLICT(agent_user_id) DO UPDATE
             SET harness_type=excluded.harness_type,space_path=excluded.space_path,login=excluded.login",
            &[&harness_type, &space_path, &login],
        )
        .unwrap();
        let req_id = enqueue(
            &mut db,
            &json!({
                "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
                "defaultAgentId":"bot","streamId":format!("task:{case}"),
                "sourceCorrelation":{"taskId":"task-1"}
            }),
            case,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();

        worker
            .tick()
            .unwrap_or_else(|e| panic!("tick failed on pre-admission case {case}: {e:?}"));

        let row = db
            .query_one(
                "SELECT status, claim_token, error_message, session_id, server_session_id FROM agent_session_requests WHERE id=$1",
                &[&req_id],
            )
            .unwrap();
        assert_eq!(
            row.get::<_, String>(0),
            "failed",
            "pre-admission error {case} stranded request"
        );
        assert_eq!(row.get::<_, Option<String>>(1), None);
        assert!(row.get::<_, Option<String>>(2).is_some());
        assert_eq!(row.get::<_, Option<String>>(3), None);
        let sess_id = row.get::<_, Option<String>>(4).unwrap();
        assert_eq!(
            db.query_one("SELECT state FROM sessions WHERE id=$1", &[&sess_id])
                .unwrap()
                .get::<_, String>(0),
            "crashed"
        );
        // Report was flushed to workspace server as ended/failed.
        let ws_row = h
            .ws()
            .query_one(
                "SELECT state, outcome FROM agent_sessions WHERE id=$1",
                &[&sess_id],
            )
            .unwrap();
        assert_eq!(ws_row.get::<_, String>(0), "ended");
        assert_eq!(ws_row.get::<_, String>(1), "failed");
    }
    assert_eq!(launches.load(Ordering::SeqCst), 0);

    // Restore valid config for bot.
    db.execute(
        "UPDATE agent_run_config SET harness_type='claude-code', space_path=$1, login='owner' WHERE agent_user_id='bot'",
        &[&h.spaces.path().join("retry-test").to_str().unwrap()],
    )
    .unwrap();

    // 2. Runtime retryable error -> settles current attempt failed + creates pending retry row + flushes queued report.
    *mode.lock().unwrap() = "retryable";
    let retry_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:runtime-retry",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "rt-retry",
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&retry_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "failed"
    });
    let retry_row = db
        .query_one(
            "SELECT status, attempt_count, previous_error, retry_after FROM agent_session_requests WHERE idempotency_key='rt-retry:retry:1'",
            &[],
        )
        .unwrap();
    assert_eq!(retry_row.get::<_, String>(0), "pending");
    assert_eq!(retry_row.get::<_, i32>(1), 1);
    assert_eq!(
        retry_row.get::<_, Option<String>>(2).as_deref(),
        Some("transient crash boom")
    );
    assert!(retry_row.get::<_, Option<String>>(3).is_some());

    // 3. Non-retryable runtime error -> permanently failed, no retry row.
    *mode.lock().unwrap() = "no_retry";
    let fatal_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:runtime-fatal",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "rt-fatal",
        "2026-01-01T00:02:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&fatal_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "failed"
    });
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM agent_session_requests WHERE idempotency_key LIKE 'rt-fatal:retry:%'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0),
        0
    );

    // 4. Panicking turn task -> caught and settled, not stranded.
    *mode.lock().unwrap() = "panic";
    let panic_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:runtime-panic",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "rt-panic",
        "2026-01-01T00:03:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&panic_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "failed"
    });

    // 5. A deleted task in bot's inbox (Missing error on pickup) MUST NOT strand bot2's turn or block flush!
    *mode.lock().unwrap() = "ok";
    let bot2_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-2","taskId":"task-2",
            "defaultAgentId":"bot2","streamId":"task:bot2-healthy",
            "sourceCorrelation":{"taskId":"task-2"}
        }),
        "bot2-ok",
        "2026-01-01T00:04:00.000Z",
    )
    .unwrap();
    // Insert an inbox row for bot pointing to a nonexistent task so inbox::pickup("bot") returns Error::Missing.
    h.ws()
        .execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('bad-inb','bot','task_run','bad','does-not-exist','2026')",
            &[],
        )
        .unwrap();

    // Launch and collect bot2's turn despite bot's failing inbox item.
    wait_until(Duration::from_secs(3), || {
        let _ = worker.tick();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&bot2_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let bot2_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&bot2_req],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        h.ws()
            .query_one(
                "SELECT outcome FROM agent_sessions WHERE id=$1",
                &[&bot2_sess],
            )
            .unwrap()
            .get::<_, String>(0),
        "completed"
    );

    // 6. Workspace server going down mid-turn still collects and settles finished turns locally instead of stranding them.
    let offline_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-2","taskId":"task-2",
            "defaultAgentId":"bot2","streamId":"task:bot2-offline",
            "sourceCorrelation":{"taskId":"task-2"}
        }),
        "bot2-offline",
        "2026-01-01T00:05:00.000Z",
    )
    .unwrap();
    let _ = worker.tick();
    // Wait briefly for the instant turn future to complete, then shut down the workspace server.
    std::thread::sleep(Duration::from_millis(50));
    h.server_stop.cancel();
    wait_until(Duration::from_secs(3), || {
        matches!(worker.tick(), Err(Error::Unavailable))
            && db
                .query_one(
                    "SELECT status FROM agent_session_requests WHERE id=$1",
                    &[&offline_req],
                )
                .unwrap()
                .get::<_, String>(0)
                == "completed"
    });
    let offline_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&offline_req],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one("SELECT state FROM sessions WHERE id=$1", &[&offline_sess])
            .unwrap()
            .get::<_, String>(0),
        "done"
    );
    assert!(
        db.query_one(
            "SELECT count(*) FROM pending_session_reports WHERE session_id=$1",
            &[&offline_sess],
        )
        .unwrap()
        .get::<_, i64>(0)
            >= 1
    );

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
#[cfg(target_os = "macos")]
fn mac_stays_awake_only_for_active_work_and_only_when_chosen() {
    let h = Harness::new("keep_awake");
    h.seed_basic_workspace();
    let mut db = h.local();
    let root = h.spaces.path().join("Local/spaces");
    std::fs::create_dir_all(&root).unwrap();
    let choice = h.spaces.path().join("keep-awake");
    let finish = CancellationToken::new();
    let finished = finish.clone();
    let mut worker = Worker::open_with(&h.local, h.addr, "person-key", &root, move |req| {
        let finished = finished.clone();
        async move {
            tokio::select! {
                _ = finished.cancelled() => {}
                _ = req.cancel.cancelled() => {}
            }
            Ok(Turn {
                usage: None,
                id: "program".into(),
                text: "Done".into(),
            })
        }
    })
    .unwrap();
    // macOS lists who holds it awake: `pid 123(name): [...] PreventUserIdleSystemSleep named: ...`
    let holds = || {
        let out = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| {
                l.contains(&format!("pid {}(", std::process::id()))
                    && l.contains("PreventUserIdleSystemSleep")
            })
            .count()
    };

    std::fs::write(&choice, "").unwrap();
    worker.keep_awake();
    assert_eq!(holds(), 0, "an idle runner lets the Mac sleep");
    std::fs::remove_file(&choice).unwrap();

    enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:awake",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "awake-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    assert_eq!(worker.active.len(), 1);
    worker.keep_awake();
    assert_eq!(holds(), 0, "off unless chosen");
    std::fs::write(&choice, "").unwrap();
    worker.keep_awake();
    worker.keep_awake();
    assert_eq!(holds(), 1);
    std::fs::remove_file(&choice).unwrap();
    worker.keep_awake();
    assert_eq!(holds(), 0, "turning it off applies during a run");
    std::fs::write(&choice, "").unwrap();
    worker.keep_awake();
    assert_eq!(holds(), 1);

    finish.cancel();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        worker.active.is_empty()
    });
    worker.keep_awake();
    assert_eq!(holds(), 0, "finished work lets the Mac sleep again");
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn drain_cancellation_on_stop_handoff_and_shutdown() {
    let h = Harness::new("drain_cancel");
    h.seed_basic_workspace();
    let mut db = h.local();

    let entered = Arc::new(AtomicUsize::new(0));
    let cancelled = Arc::new(AtomicUsize::new(0));
    let finish_now = Arc::new(AtomicBool::new(false));
    let mode = Arc::new(Mutex::new("wait_cancel"));

    let entered_r = entered.clone();
    let cancelled_r = cancelled.clone();
    let finish_r = finish_now.clone();
    let mode_r = mode.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let entered = entered_r.clone();
            let cancelled = cancelled_r.clone();
            let finish = finish_r.clone();
            let mode = *mode_r.lock().unwrap();
            async move {
                entered.fetch_add(1, Ordering::SeqCst);
                if mode == "handoff_complete" {
                    while !finish.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    std::fs::write(
                        req.space.join("work/task-notes.md"),
                        "Handoff summary notes",
                    )
                    .unwrap();
                    return Ok(Turn {
                        usage: Some(json!({"input": 50, "output": 10, "cachedInput": 20})),
                        id: "handoff-prog-id".into(),
                        text: "Handoff summary notes".into(),
                    });
                }
                req.cancel.cancelled().await;
                tokio::time::sleep(Duration::from_millis(30)).await;
                cancelled.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    // 1. Remote stop_session via workspace API cancels and drains the active turn.
    let stop_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:stop-test",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "stop-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 1
    });
    let stop_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&stop_req],
        )
        .unwrap()
        .get(0);
    let resp = ureq::post(format!("http://{}/api/actions/stop_session", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(json!({"id": stop_sess}).to_string().as_str())
        .unwrap();
    assert_eq!(resp.status(), 200);

    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one("SELECT state FROM sessions WHERE id=$1", &[&stop_sess])
            .unwrap()
            .get::<_, String>(0)
            == "stopped"
    });
    assert_eq!(cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(
        h.ws()
            .query_one(
                "SELECT outcome FROM agent_sessions WHERE id=$1",
                &[&stop_sess],
            )
            .unwrap()
            .get::<_, String>(0),
        "stopped"
    );

    // 2. Handoff termination_reason set while turn completes with Ok(turn) preserves program_id and notes.
    *mode.lock().unwrap() = "handoff_complete";
    let handoff_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:handoff-test",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "handoff-1",
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 2
    });
    finish_now.store(true, Ordering::SeqCst);
    // Give the turn future a moment to complete before handoff arrives in DB.
    std::thread::sleep(Duration::from_millis(40));
    db.execute(
        "UPDATE agent_session_requests SET termination_reason='handoff' WHERE id=$1",
        &[&handoff_req],
    )
    .unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&handoff_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let handoff_sess = db
        .query_one(
            "SELECT state, outcome, harness_session_id, notes FROM sessions WHERE request_id=$1",
            &[&handoff_req],
        )
        .unwrap();
    assert_eq!(handoff_sess.get::<_, String>(0), "done");
    assert_eq!(handoff_sess.get::<_, String>(1), "completed");
    assert_eq!(
        handoff_sess.get::<_, Option<String>>(2).as_deref(),
        Some("handoff-prog-id")
    );
    assert_eq!(
        handoff_sess.get::<_, Option<String>>(3).as_deref(),
        Some("Handoff summary notes")
    );
    let handoff_tokens: String = h
        .ws()
        .query_one(
            "SELECT tokens_actual_json FROM tasks WHERE id='task-1'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&handoff_tokens).unwrap(),
        json!({"input": 50, "output": 10, "cachedInput": 20})
    );

    // 3. Shutdown cancels and drains two active turns with RUNTIME_LOST without cancelling unrelated pending work.
    *mode.lock().unwrap() = "wait_cancel";
    let sd1 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:sd-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "sd-1",
        "2026-01-01T00:02:00.000Z",
    )
    .unwrap();
    let sd2 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-2","taskId":"task-2",
            "defaultAgentId":"bot2","streamId":"task:sd-2",
            "sourceCorrelation":{"taskId":"task-2"}
        }),
        "sd-2",
        "2026-01-01T00:02:01.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 4
    });

    let queued_next = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:sd-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "sd-queued",
        "2026-01-01T00:02:02.000Z",
    )
    .unwrap();

    worker.shutdown().unwrap();

    // Both active turns drained to completion during shutdown.
    assert_eq!(cancelled.load(Ordering::SeqCst), 3);
    for id in [&sd1, &sd2] {
        let row = db
            .query_one(
                "SELECT status, termination_reason, error_code, session_id FROM agent_session_requests WHERE id=$1",
                &[id],
            )
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "failed");
        assert_eq!(row.get::<_, Option<String>>(1).as_deref(), Some("shutdown"));
        assert_eq!(
            row.get::<_, Option<String>>(2).as_deref(),
            Some("RUNTIME_LOST")
        );
        let sid: String = row.get(3);
        assert_eq!(
            db.query_one("SELECT state FROM sessions WHERE id=$1", &[&sid])
                .unwrap()
                .get::<_, String>(0),
            "stopped"
        );
        let ended = h
            .ws()
            .query_one(
                "SELECT state, outcome FROM agent_sessions WHERE id=$1",
                &[&sid],
            )
            .unwrap();
        assert_eq!(
            (ended.get::<_, &str>(0), ended.get::<_, &str>(1)),
            ("ended", "stopped")
        );
        // It is not continued at the next start.
        assert_eq!(
            db.query_one(
                "SELECT count(*) FROM agent_session_requests WHERE server_session_id=$1 AND id<>$2",
                &[&sid, id],
            )
            .unwrap()
            .get::<_, i64>(0),
            0
        );
    }
    // Unrelated queued request stays pending for the next runner startup.
    assert_eq!(
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&queued_next],
        )
        .unwrap()
        .get::<_, String>(0),
        "pending"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn no_active_processes_after_drop() {
    let h = Harness::new("drop_cleanup");
    h.seed_basic_workspace();
    let mut db = h.local();

    let active_now = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(AtomicUsize::new(0));
    let cleaned_up = Arc::new(AtomicUsize::new(0));

    let active_r = active_now.clone();
    let entered_r = entered.clone();
    let cleaned_r = cleaned_up.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let active = active_r.clone();
            let entered = entered_r.clone();
            let cleaned = cleaned_r.clone();
            async move {
                active.fetch_add(1, Ordering::SeqCst);
                entered.fetch_add(1, Ordering::SeqCst);
                req.cancel.cancelled().await;
                // Simulate async teardown (e.g. SIGTERM -> reap + bridge stop).
                tokio::time::sleep(Duration::from_millis(80)).await;
                cleaned.fetch_add(1, Ordering::SeqCst);
                active.fetch_sub(1, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    for (stream, agent, key) in [("task:d1", "bot", "d1"), ("task:d2", "bot2", "d2")] {
        enqueue(
            &mut db,
            &json!({
                "sourceKind":"task","sourceId":key,"taskId":"task-1",
                "defaultAgentId":agent,"streamId":stream,
                "sourceCorrelation":{"taskId":"task-1"}
            }),
            key,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
    }
    worker.tick().unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 2
    });
    assert_eq!(active_now.load(Ordering::SeqCst), 2);

    // Drop Worker WITHOUT calling shutdown(): Drop must cancel and fully drain all active turns
    // before returning and before releasing the profile lock.
    drop(worker);

    assert_eq!(
        active_now.load(Ordering::SeqCst),
        0,
        "active turn outlived Worker::drop"
    );
    assert_eq!(
        cleaned_up.load(Ordering::SeqCst),
        2,
        "Worker::drop did not wait for active turns to finish cancellation cleanup"
    );

    // Profile lock is released after drop; reopening recovers the interrupted running sessions cleanly.
    let reopened = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    assert_eq!(
        db.query_one("SELECT count(*) FROM sessions WHERE state='crashed'", &[],)
            .unwrap()
            .get::<_, i64>(0),
        2
    );
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM agent_session_requests WHERE status='failed' AND error_code='RUNTIME_LOST'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    reopened.shutdown().unwrap();
}

#[test]
fn handover_files_take_precedence_and_ignore_blank_or_external_notes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    assert_eq!(super::handover(path), None);

    let work = path.join("work");
    std::fs::create_dir(&work).unwrap();
    let task = work.join("task-notes.md");
    let session = work.join("session-notes.md");
    assert_eq!(super::handover(path), None);

    std::fs::write(&task, "Task notes only.").unwrap();
    assert_eq!(super::handover(path).as_deref(), Some("Task notes only."));

    std::fs::write(&session, "Session wins.\n").unwrap();
    assert_eq!(super::handover(path).as_deref(), Some("Session wins.\n"));

    // Blank session notes (including UTF-8 BOM) suppress fallback to task-notes.md.
    std::fs::write(&session, " \n\u{feff}").unwrap();
    assert_eq!(super::handover(path), None);

    // JS String.prototype.trim() does not strip U+0085 (NEL).
    std::fs::write(&session, "\u{85}").unwrap();
    assert_eq!(super::handover(path).as_deref(), Some("\u{85}"));

    // Symlink session-notes.md is rejected and suppresses fallback.
    std::fs::remove_file(&session).unwrap();
    std::os::unix::fs::symlink(&task, &session).unwrap();
    assert_eq!(super::handover(path), None);

    // Directory named session-notes.md is rejected and suppresses fallback.
    std::fs::remove_file(&session).unwrap();
    std::fs::create_dir(&session).unwrap();
    assert_eq!(super::handover(path), None);

    // Symlinked work/ directory is rejected even if target has session-notes.md.
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("session-notes.md"), "Outside notes.").unwrap();
    let linked_root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), linked_root.path().join("work")).unwrap();
    assert_eq!(super::handover(linked_root.path()), None);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_agents_run_settings_reach_the_program() {
    let h = Harness::new("run_settings");
    h.seed_basic_workspace();
    let mut db = h.local();
    let space = h.spaces.path().join("bot-space");
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,harness_type,space_path,login,model_id,model_provider,model_options_json)
         VALUES('bot','claude-code',$1,'own','opus','anthropic','{\"effort\":\"low\"}')",
        &[&space.to_str().unwrap()],
    )
    .unwrap();
    let seen: Arc<Mutex<Vec<(std::path::PathBuf, crate::Agent)>>> = Arc::default();
    let record = seen.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            record.lock().unwrap().push((req.space, req.agent));
            async move {
                Ok(Turn {
                    usage: None,
                    id: "s1".into(),
                    text: "done".into(),
                })
            }
        },
    )
    .unwrap();

    let mut run = |key: &str, resume: serde_json::Value| -> String {
        let req_id = enqueue(
            &mut db,
            &json!({
                "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
                "defaultAgentId":"bot","streamId":format!("task:{key}"),
                "sourceCorrelation":{"taskId":"task-1"},"resume":resume
            }),
            key,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        worker.tick().unwrap();
        let settled = |db: &mut Client| {
            db.query_one(
                "SELECT status FROM agent_session_requests WHERE id=$1",
                &[&req_id],
            )
            .unwrap()
            .get::<_, String>(0)
        };
        wait_until(Duration::from_secs(5), || {
            worker.tick().unwrap();
            settled(&mut db) != "running"
        });
        settled(&mut db)
    };
    assert_eq!(run("fresh", json!(null)), "completed");
    assert_eq!(
        run("resumed", json!({"harnessSessionId":"s0"})),
        "completed"
    );
    let seen = seen.lock().unwrap();
    let (folder, agent) = &seen[0];
    assert!(folder.starts_with(&space) && folder != &space);
    assert_eq!(agent.space.as_deref(), Some(space.as_path()));
    assert!(agent.own_login);
    assert_eq!(
        (agent.model.as_str(), agent.model_provider.as_str()),
        ("opus", "anthropic")
    );
    assert_eq!(agent.options.as_deref(), Some(r#"{"effort":"low"}"#));
    // As in the old app: a verdict resume keeps the model and takes no options.
    assert_eq!(seen[1].1.model, "opus");
    assert_eq!(seen[1].1.options, None);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn handover_notes_selection_precedence_seeded_and_blank_summary() {
    let h = Harness::new("handover_select");
    h.seed_basic_workspace();
    let mut db = h.local();
    let mut ws = h.ws();

    let base_space = h.spaces.path().join("bot-handover");
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,harness_type,space_path,login)
         VALUES('bot','claude-code',$1,'owner')",
        &[&base_space.to_str().unwrap()],
    )
    .unwrap();
    let task_space = base_space.join("tasks/task-1");
    let work = task_space.join("work");
    std::fs::create_dir_all(&work).unwrap();

    type Action = Box<dyn FnOnce(&std::path::Path) -> io::Result<Turn> + Send>;
    let next_action: Arc<Mutex<Option<Action>>> = Arc::new(Mutex::new(None));
    let next_run = next_action.clone();

    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let action = next_run
                .lock()
                .unwrap()
                .take()
                .expect("expected test action");
            async move { action(&req.space) }
        },
    )
    .unwrap();

    let mut run_turn = |key: &str, action: Action| -> (Option<String>, Option<String>) {
        *next_action.lock().unwrap() = Some(action);
        let req_id = enqueue(
            &mut db,
            &json!({
                "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
                "defaultAgentId":"bot","streamId":"task:task-1",
                "sourceCorrelation":{"taskId":"task-1"}
            }),
            key,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        worker.tick().unwrap();
        wait_until(Duration::from_secs(3), || {
            worker.tick().unwrap();
            db.query_one(
                "SELECT status FROM agent_session_requests WHERE id=$1",
                &[&req_id],
            )
            .unwrap()
            .get::<_, String>(0)
                == "completed"
        });
        let sess_id: String = db
            .query_one(
                "SELECT session_id FROM agent_session_requests WHERE id=$1",
                &[&req_id],
            )
            .unwrap()
            .get(0);
        let local_notes: Option<String> = db
            .query_one("SELECT notes FROM sessions WHERE id=$1", &[&sess_id])
            .unwrap()
            .get(0);
        let ws_notes: Option<String> = ws
            .query_one(
                "SELECT handover_notes FROM agent_sessions WHERE id=$1",
                &[&sess_id],
            )
            .unwrap()
            .get(0);
        (local_notes, ws_notes)
    };

    // 1. The task notes are handed over, never the turn's closing words.
    let (local_notes, ws_notes) = run_turn(
        "h-task-only",
        Box::new(|space| {
            std::fs::write(space.join("work/task-notes.md"), "Task notes only.").unwrap();
            Ok(Turn {
                usage: None,
                id: "p-1".into(),
                text: "Turn summary 1".into(),
            })
        }),
    );
    assert_eq!(local_notes.as_deref(), Some("Task notes only."));
    assert_eq!(ws_notes.as_deref(), Some("Task notes only."));

    // 2. Notes a run left as they were are handed over again.
    let (local_notes, ws_notes) = run_turn(
        "h-unchanged",
        Box::new(|_space| {
            Ok(Turn {
                usage: None,
                id: "p-2".into(),
                text: "New turn summary.".into(),
            })
        }),
    );
    assert_eq!(local_notes.as_deref(), Some("Task notes only."));
    assert_eq!(ws_notes.as_deref(), Some("Task notes only."));

    // 4. session-notes.md beats task-notes.md when both are updated.
    let (local_notes, ws_notes) = run_turn(
        "h-session-wins",
        Box::new(|space| {
            std::fs::write(space.join("work/task-notes.md"), "Updated task notes.").unwrap();
            std::fs::write(space.join("work/session-notes.md"), "Session wins.\n").unwrap();
            Ok(Turn {
                usage: None,
                id: "p-4".into(),
                text: "Chat reply 4".into(),
            })
        }),
    );
    assert_eq!(local_notes.as_deref(), Some("Session wins.\n"));
    assert_eq!(ws_notes.as_deref(), Some("Session wins.\n"));

    // 5. Blank session notes hide the task notes, and nothing is handed over.
    let (local_notes, ws_notes) = run_turn(
        "h-blank-session",
        Box::new(|space| {
            std::fs::write(space.join("work/session-notes.md"), " \n\u{feff}").unwrap();
            Ok(Turn {
                usage: None,
                id: "p-5".into(),
                text: "Summary after blank session notes.".into(),
            })
        }),
    );
    assert_eq!(local_notes, None);
    assert_eq!(ws_notes, None);

    // 9. Non-whitespace under JS trim() (U+0085) in session-notes.md survives collect() verbatim.
    let (local_notes, ws_notes) = run_turn(
        "h-nel-session",
        Box::new(|space| {
            std::fs::write(space.join("work/session-notes.md"), "\u{85}").unwrap();
            Ok(Turn {
                usage: None,
                id: "p-9".into(),
                text: "Ignored reply".into(),
            })
        }),
    );
    assert_eq!(local_notes.as_deref(), Some("\u{85}"));
    assert_eq!(ws_notes.as_deref(), Some("\u{85}"));

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn handover_notes_across_retries_stop_and_handoff() {
    let h = Harness::new("handover_lifecycle");
    h.seed_basic_workspace();
    let mut db = h.local();
    let mut ws = h.ws();

    let base_space = h.spaces.path().join("bot-lifecycle");
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,harness_type,space_path,login)
         VALUES('bot','claude-code',$1,'owner')",
        &[&base_space.to_str().unwrap()],
    )
    .unwrap();

    type Step = Box<dyn FnOnce(TurnRequest) -> super::TurnFuture + Send>;
    let steps: Arc<Mutex<std::collections::VecDeque<Step>>> =
        Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let steps_run = steps.clone();

    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let step = steps_run
                .lock()
                .unwrap()
                .pop_front()
                .expect("expected test step");
            step(req)
        },
    )
    .unwrap();

    // 1. Retry cycle A: attempt 1 writes session-notes.md then crashes (retryable). This computer
    //    keeps the notes, the server hears of none until attempt 2 ends.
    steps.lock().unwrap().push_back(Box::new(|req| {
        Box::pin(async move {
            std::fs::create_dir_all(req.space.join("work")).unwrap();
            std::fs::write(req.space.join("work/session-notes.md"), "Attempt 1 draft.").unwrap();
            Err(io::Error::other("transient crash boom"))
        })
    }));
    steps.lock().unwrap().push_back(Box::new(|_req| {
        Box::pin(async move {
            Ok(Turn {
                usage: None,
                id: "retry-a-2".into(),
                text: "Completed on attempt 2.".into(),
            })
        })
    }));

    let retry_a1 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "retry-a",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&retry_a1],
        )
        .unwrap()
        .get::<_, String>(0)
            == "failed"
    });
    let retry_a1_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&retry_a1],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&retry_a1_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Attempt 1 draft.")
    );
    let ws_retry_a = ws
        .query_one(
            "SELECT state, handover_notes FROM agent_sessions WHERE id=$1",
            &[&retry_a1_sess],
        )
        .unwrap();
    assert_eq!(ws_retry_a.get::<_, String>(0), "queued");
    assert_eq!(ws_retry_a.get::<_, Option<String>>(1), None);

    // Make retry attempt 2 immediately due.
    let retry_a2: String = db
        .query_one(
            "UPDATE agent_session_requests
             SET retry_after='2025-01-01T00:00:00.000Z'
             WHERE idempotency_key='retry-a:retry:1'
             RETURNING id",
            &[],
        )
        .unwrap()
        .get(0);
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&retry_a2],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let retry_a2_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&retry_a2],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&retry_a2_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Attempt 1 draft.")
    );
    let ws_retry_a_done = ws
        .query_one(
            "SELECT state, outcome, handover_notes FROM agent_sessions WHERE id=$1",
            &[&retry_a1_sess],
        )
        .unwrap();
    assert_eq!(ws_retry_a_done.get::<_, String>(0), "ended");
    assert_eq!(ws_retry_a_done.get::<_, String>(1), "completed");
    assert_eq!(
        ws_retry_a_done.get::<_, Option<String>>(2).as_deref(),
        Some("Attempt 1 draft.")
    );

    // 2. Retry cycle B: attempt 1 writes draft and crashes; attempt 2 updates session-notes.md -> updated file wins.
    steps.lock().unwrap().push_back(Box::new(|req| {
        Box::pin(async move {
            std::fs::write(req.space.join("work/session-notes.md"), "Retry B draft 1.").unwrap();
            Err(io::Error::other("transient crash boom"))
        })
    }));
    steps.lock().unwrap().push_back(Box::new(|req| {
        Box::pin(async move {
            std::fs::write(req.space.join("work/session-notes.md"), "Retry B final.").unwrap();
            Ok(Turn {
                usage: None,
                id: "retry-b-2".into(),
                text: "Ignored reply".into(),
            })
        })
    }));

    let retry_b1 = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "retry-b",
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&retry_b1],
        )
        .unwrap()
        .get::<_, String>(0)
            == "failed"
    });
    let retry_b1_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&retry_b1],
        )
        .unwrap()
        .get(0);
    let retry_b2: String = db
        .query_one(
            "UPDATE agent_session_requests
             SET retry_after='2025-01-01T00:00:00.000Z'
             WHERE idempotency_key='retry-b:retry:1'
             RETURNING id",
            &[],
        )
        .unwrap()
        .get(0);
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&retry_b2],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let retry_b2_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&retry_b2],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&retry_b2_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Retry B final.")
    );
    assert_eq!(
        ws.query_one(
            "SELECT handover_notes FROM agent_sessions WHERE id=$1",
            &[&retry_b1_sess],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref(),
        Some("Retry B final.")
    );

    // 3. Stop (cancelled): turn writes session-notes.md, then stop_session cancels it. A stopped run hands its notes over.
    let stop_entered = Arc::new(AtomicBool::new(false));
    let stop_entered_r = stop_entered.clone();
    steps.lock().unwrap().push_back(Box::new(move |req| {
        Box::pin(async move {
            std::fs::write(
                req.space.join("work/session-notes.md"),
                "Partial notes before stop.",
            )
            .unwrap();
            stop_entered_r.store(true, Ordering::SeqCst);
            req.cancel.cancelled().await;
            Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
        })
    }));

    let stop_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "stop-notes",
        "2026-01-01T00:02:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        stop_entered.load(Ordering::SeqCst)
    });
    let stop_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&stop_req],
        )
        .unwrap()
        .get(0);
    let resp = ureq::post(format!("http://{}/api/actions/stop_session", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(json!({"id": stop_sess}).to_string().as_str())
        .unwrap();
    assert_eq!(resp.status(), 200);
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one("SELECT state FROM sessions WHERE id=$1", &[&stop_sess])
            .unwrap()
            .get::<_, String>(0)
            == "stopped"
    });
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&stop_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Partial notes before stop.")
    );
    let ws_stop = ws
        .query_one(
            "SELECT outcome, handover_notes FROM agent_sessions WHERE id=$1",
            &[&stop_sess],
        )
        .unwrap();
    assert_eq!(ws_stop.get::<_, String>(0), "stopped");
    assert_eq!(
        ws_stop.get::<_, Option<String>>(1).as_deref(),
        Some("Partial notes before stop.")
    );

    // 4. Stop raced with Ok(turn): even if turn writes session-notes.md and returns Ok(Turn),
    //    user_done settles as stopped with the notes, which the next run in the same space finds.
    let race_entered = Arc::new(AtomicBool::new(false));
    let race_release = Arc::new(AtomicBool::new(false));
    let race_entered_r = race_entered.clone();
    let race_release_r = race_release.clone();
    steps.lock().unwrap().push_back(Box::new(move |req| {
        Box::pin(async move {
            std::fs::write(
                req.space.join("work/session-notes.md"),
                "Leftover stopped turn notes.",
            )
            .unwrap();
            race_entered_r.store(true, Ordering::SeqCst);
            while !race_release_r.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(Turn {
                usage: None,
                id: "raced-stop-prog".into(),
                text: "Raced summary".into(),
            })
        })
    }));
    steps.lock().unwrap().push_back(Box::new(|_req| {
        Box::pin(async move {
            Ok(Turn {
                usage: None,
                id: "after-stop-prog".into(),
                text: "Clean summary after stop.".into(),
            })
        })
    }));

    let race_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "stop-race",
        "2026-01-01T00:03:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        race_entered.load(Ordering::SeqCst)
    });
    let race_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&race_req],
        )
        .unwrap()
        .get(0);
    let resp = ureq::post(format!("http://{}/api/actions/stop_session", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(json!({"id": race_sess}).to_string().as_str())
        .unwrap();
    assert_eq!(resp.status(), 200);
    // Let tick pick up user_done stop before releasing the turn to return Ok(Turn).
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT termination_reason FROM agent_session_requests WHERE id=$1",
            &[&race_req],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref()
            == Some("user_done")
    });
    race_release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one("SELECT state FROM sessions WHERE id=$1", &[&race_sess])
            .unwrap()
            .get::<_, String>(0)
            == "stopped"
    });
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&race_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Leftover stopped turn notes.")
    );
    assert_eq!(
        ws.query_one(
            "SELECT handover_notes FROM agent_sessions WHERE id=$1",
            &[&race_sess],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref(),
        Some("Leftover stopped turn notes.")
    );

    // Follow-up turn in the same space hands over the file as it stands.
    let after_stop_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "after-stop",
        "2026-01-01T00:04:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&after_stop_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let after_stop_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&after_stop_req],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one(
            "SELECT notes FROM sessions WHERE id=$1",
            &[&after_stop_sess],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref(),
        Some("Leftover stopped turn notes.")
    );
    assert_eq!(
        ws.query_one(
            "SELECT handover_notes FROM agent_sessions WHERE id=$1",
            &[&after_stop_sess],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref(),
        Some("Leftover stopped turn notes.")
    );

    // 5. Handoff completion chooses updated handover file from disk.
    let handoff_entered = Arc::new(AtomicBool::new(false));
    let handoff_release = Arc::new(AtomicBool::new(false));
    let handoff_entered_r = handoff_entered.clone();
    let handoff_release_r = handoff_release.clone();
    steps.lock().unwrap().push_back(Box::new(move |req| {
        Box::pin(async move {
            std::fs::write(
                req.space.join("work/session-notes.md"),
                "Handoff notes from disk.",
            )
            .unwrap();
            handoff_entered_r.store(true, Ordering::SeqCst);
            while !handoff_release_r.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(Turn {
                usage: None,
                id: "handoff-prog-2".into(),
                text: "Handoff chat text".into(),
            })
        })
    }));
    let handoff_req = enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "handoff-notes",
        "2026-01-01T00:05:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        handoff_entered.load(Ordering::SeqCst)
    });
    db.execute(
        "UPDATE agent_session_requests SET termination_reason='handoff' WHERE id=$1",
        &[&handoff_req],
    )
    .unwrap();
    handoff_release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        db.query_one(
            "SELECT status FROM agent_session_requests WHERE id=$1",
            &[&handoff_req],
        )
        .unwrap()
        .get::<_, String>(0)
            == "completed"
    });
    let handoff_sess: String = db
        .query_one(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &[&handoff_req],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        db.query_one("SELECT notes FROM sessions WHERE id=$1", &[&handoff_sess])
            .unwrap()
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("Handoff notes from disk.")
    );
    assert_eq!(
        ws.query_one(
            "SELECT handover_notes FROM agent_sessions WHERE id=$1",
            &[&handoff_sess],
        )
        .unwrap()
        .get::<_, Option<String>>(0)
        .as_deref(),
        Some("Handoff notes from disk.")
    );

    worker.shutdown().unwrap();
}
#[test]
fn worker_usage_tokens_filters_invalid_and_serializes_counts() {
    assert_eq!(super::usage_tokens(None), None);
    for bad in [
        json!(null),
        json!({}),
        json!("bad"),
        json!([1, 2]),
        json!({"input": 0, "output": 0}),
        json!({"input": "10", "output": 2}),
        json!({"input": -1, "output": 2}),
        json!({"input": true, "output": 2}),
    ] {
        assert_eq!(
            super::usage_tokens(Some(&bad)),
            None,
            "malformed or empty usage {bad} must not be serialized into session report tokensJson"
        );
    }

    let valid = json!({"input": 10, "output": 2, "cachedInput": 4, "cacheCreationInput": 1});
    let encoded = super::usage_tokens(Some(&valid)).expect("valid usage must serialize");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
        valid
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn live_inbox_wakes_and_releases_presence() {
    let h = Harness::new("wakeup");
    h.seed_basic_workspace();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    let http = crate::ownership::client();
    let call = |path: &str, input| {
        crate::ownership::post(&http, &h.addr.into(), "person-key", path, input).unwrap()
    };
    let online =
        || call("actions/search_users", json!({"ids":["bot"]}))[0]["runnerConnected"] == true;
    assert!(!online());
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), online);
    let ready = worker.wakeup();
    assert_eq!(worker.idle_seconds().unwrap(), 30);
    let mut local = h.local();
    let request=enqueue(&mut local,&json!({"sourceKind":"task","sourceId":"later","taskId":"later","defaultAgentId":"bot","streamId":"task:later","sourceCorrelation":{"taskId":"later"}}),"later","2026-01-01T00:00:00.000Z").unwrap();
    local.execute("UPDATE agent_session_requests SET retry_after=(now()+interval '5 seconds')::text WHERE id=$1",&[&request]).unwrap();
    assert!((1..=5).contains(&worker.idle_seconds().unwrap()));
    local
        .execute(
            "DELETE FROM agent_session_requests WHERE id=$1",
            &[&request],
        )
        .unwrap();
    let wait = |d| {
        h._rt
            .block_on(async { tokio::time::timeout(d, ready.notified()).await.is_ok() })
    };
    while wait(Duration::from_millis(150)) {}
    h.ws().batch_execute("INSERT INTO agent_sessions(id,agent_id,state,started_at) VALUES('ws-session','bot','running','2025')").unwrap();
    call("actions/stop_session", json!({"id":"ws-session"}));
    assert!(wait(Duration::from_secs(2)));
    worker.tick().unwrap();
    assert!(
        h.ws()
            .query_one(
                "SELECT read_at IS NOT NULL FROM inbox WHERE object_id='ws-session'",
                &[]
            )
            .unwrap()
            .get::<_, bool>(0)
    );
    worker.shutdown().unwrap();
    wait_until(Duration::from_secs(3), || !online());
}

#[test]
fn live_socket_reconnects_on_forbidden_wakes_on_401_and_cancels_stalled_mint() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    use tokio_tungstenite::{accept_hdr_async, tungstenite::Message};

    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. Forbidden response must break and reconnect, and agent socket must not send runner=1.
    let ws_attempts = Arc::new(AtomicUsize::new(0));
    let saw_agent_runner_flag = Arc::new(AtomicBool::new(false));
    let saw_person_runner_flag = Arc::new(AtomicBool::new(false));
    let ws_attempts_srv = ws_attempts.clone();
    let agent_flag_srv = saw_agent_runner_flag.clone();
    let person_flag_srv = saw_person_runner_flag.clone();
    let addr = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let ws_attempts = ws_attempts_srv.clone();
                let agent_flag = agent_flag_srv.clone();
                let person_flag = person_flag_srv.clone();
                tokio::spawn(async move {
                    let mut peek = [0u8; 2048];
                    let Ok(n) = stream.peek(&mut peek).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&peek[..n]);
                    if head.starts_with("POST /api/auth/ws-token") {
                        let mut req_buf = [0u8; 2048];
                        let _ = stream.read(&mut req_buf).await;
                        let req = String::from_utf8_lossy(&req_buf);
                        let is_agent = req.contains("bot-key");
                        let token = if is_agent { "agent_tok" } else { "person_tok" };
                        let body = format!(r#"{{"token":"{token}"}}"#);
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let mut uri = String::new();
                    let Ok(mut ws) = accept_hdr_async(
                        stream,
                        |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                         resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                            uri = req.uri().to_string();
                            Ok(resp)
                        },
                    )
                    .await
                    else {
                        return;
                    };
                    let is_agent = uri.contains("token=agent_tok");
                    let has_runner = uri.contains("runner=1");
                    if is_agent && has_runner {
                        agent_flag.store(true, Ordering::SeqCst);
                    }
                    if !is_agent && has_runner {
                        person_flag.store(true, Ordering::SeqCst);
                    }
                    let _ = ws
                        .send(Message::text(json!({"type":"connected"}).to_string()))
                        .await;
                    if let Some(Ok(Message::Text(text))) = ws.next().await
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
                    {
                        let topic = v["topic"].as_str().unwrap_or_default();
                        if is_agent && ws_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                            let _ = ws
                                .send(Message::text(
                                    json!({"type":"forbidden","error":"forbidden","topic":topic})
                                        .to_string(),
                                ))
                                .await;
                            // Keep open to ensure client breaks on forbidden instead of hanging.
                            tokio::time::sleep(Duration::from_secs(10)).await;
                        } else {
                            let _ = ws
                                .send(Message::text(
                                    json!({"type":"subscribed","topic":topic}).to_string(),
                                ))
                                .await;
                            while ws.next().await.is_some() {}
                        }
                    }
                });
            }
        });
        addr
    });

    let keys = vec![AgentRunnerKeyRow {
        agent_id: "bot".into(),
        agent_key: "bot-key".into(),
        moved_away: false,
    }];
    let mut live = super::live::Live::default();
    live.sync(&rt, addr, "person-key", &keys);
    wait_until(Duration::from_secs(4), || {
        ws_attempts.load(Ordering::SeqCst) >= 2
    });
    assert!(
        saw_person_runner_flag.load(Ordering::SeqCst),
        "person socket must pass runner=1"
    );
    assert!(
        !saw_agent_runner_flag.load(Ordering::SeqCst),
        "agent socket must not pass runner=1"
    );
    drop(live);

    // 2. HTTP 401 on ws-token must wake ready promptly so worker checks ownership.
    let auth_hits = Arc::new(AtomicUsize::new(0));
    let auth_hits_srv = auth_hits.clone();
    let addr_401 = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                auth_hits_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let body = r#"{"error":"Unauthorized"}"#;
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        addr
    });
    let mut live_401 = super::live::Live::default();
    let ready_401 = live_401.ready.clone();
    live_401.sync(&rt, addr_401, "person-key", &[]);
    let woke = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(1), ready_401.notified())
            .await
            .is_ok()
    });
    assert!(woke, "401 on ws-token must wake worker immediately");
    drop(live_401);

    // 3. Stalled ws-token endpoint must not block runtime shutdown / drop.
    let stalled_accepted = Arc::new(AtomicBool::new(false));
    let stalled_accepted_srv = stalled_accepted.clone();
    let stall_rt = tokio::runtime::Runtime::new().unwrap();
    let addr_stall = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                stalled_accepted_srv.store(true, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    // Hold open without replying.
                    tokio::time::sleep(Duration::from_secs(15)).await;
                });
            }
        });
        addr
    });
    let mut live_stall = super::live::Live::default();
    live_stall.sync(&stall_rt, addr_stall, "person-key", &[]);
    wait_until(Duration::from_secs(2), || {
        stalled_accepted.load(Ordering::SeqCst)
    });
    let drop_start = Instant::now();
    drop(live_stall);
    drop(stall_rt);
    assert!(
        drop_start.elapsed() < Duration::from_secs(1),
        "dropping Live + Runtime blocked on stalled ws-token for {:?}",
        drop_start.elapsed()
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn fallback_timer_respects_head_of_line_reports() {
    let h = Harness::new("fallback_timer");
    h.seed_basic_workspace();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    let mut local = h.local();

    // Idle with no local work -> 30s fallback.
    assert_eq!(worker.idle_seconds().unwrap(), 30);

    // Head report for session S is backed off 20s; a second queued report for the SAME session
    // with next_retry_at in the past is blocked behind the head and must not cause 1s spinning.
    local
        .batch_execute(
            "INSERT INTO pending_session_reports(session_id,agent_id,payload_json,created_at,next_retry_at,attempt_count) VALUES
             ('sess-blocked','bot','{}',(now()-interval '10 seconds')::text,(now()+interval '20 seconds')::text,1),
             ('sess-blocked','bot','{}',(now()-interval '5 seconds')::text,(now()-interval '5 seconds')::text,0);",
        )
        .unwrap();
    let wait_reports = worker.idle_seconds().unwrap();
    assert!(
        (15..=20).contains(&wait_reports),
        "blocked follow-up report caused busy timer: {wait_reports}s"
    );
    local
        .execute(
            "DELETE FROM pending_session_reports WHERE session_id='sess-blocked'",
            &[],
        )
        .unwrap();

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn agent_move_then_account_logout_drops_presence_and_reclaims_cleanly() {
    let h = Harness::new("key_move_live");
    h.seed_basic_workspace();
    // Add a second human so we can query presence even while person's key is temporarily broken.
    h.ws()
        .execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
             VALUES('observer','Observer','human','member','active','2025',encode(sha256('obs-key'),'hex'))",
            &[],
        )
        .unwrap();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    let http = crate::ownership::client();
    let online = |id: &str| {
        crate::ownership::post(
            &http,
            &h.addr.into(),
            "obs-key",
            "actions/search_users",
            json!({"ids":[id]}),
        )
        .unwrap()[0]["runnerConnected"]
            == true
    };
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || online("bot") && online("bot2"));

    // A transfer only retires the moved agent.
    h.ws()
        .execute(
            "UPDATE users SET key_hash=encode(sha256('bot-moved'),'hex') WHERE id='bot'",
            &[],
        )
        .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(2), || !online("bot"));
    assert!(online("bot2"), "unrelated held agent should remain online");

    // Revoking the person also stops the remaining agent.
    h.ws()
        .execute(
            "UPDATE users SET key_hash=encode(sha256('person-broken'),'hex') WHERE id='person'",
            &[],
        )
        .unwrap();
    assert!(matches!(worker.tick(), Err(Error::Revoked)));
    worker.shutdown().unwrap();
    wait_until(Duration::from_secs(2), || !online("bot2"));

    // Restore person's key, reclaim bot with a new key, and verify bot comes back online.
    h.ws()
        .execute(
            "UPDATE users SET key_hash=encode(sha256('person-key'),'hex') WHERE id='person'",
            &[],
        )
        .unwrap();
    let rotated = crate::ownership::post(
        &http,
        &h.addr.into(),
        "person-key",
        "actions/edit_user",
        json!({"id":"bot","key":"new"}),
    )
    .unwrap();
    let new_key = rotated["key"].as_str().unwrap();
    let mut local = h.local();
    persist_agent_runner_key(&mut local, "bot", new_key, "2026-01-01T00:05:00.000Z").unwrap();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || online("bot"));

    worker.shutdown().unwrap();
    wait_until(Duration::from_secs(3), || !online("bot") && !online("bot2"));
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn shutdown_releases_presence_before_draining_turns() {
    let h = Harness::new("shutdown_presence");
    h.seed_basic_workspace();
    let entered = Arc::new(AtomicBool::new(false));
    let presence_during_drain = Arc::new(AtomicBool::new(true));

    let entered_r = entered.clone();
    let presence_r = presence_during_drain.clone();
    let addr = h.addr;
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let entered = entered_r.clone();
            let presence = presence_r.clone();
            async move {
                entered.store(true, Ordering::SeqCst);
                req.cancel.cancelled().await;
                // Give server a moment to process the closed TCP socket, then check presence
                // BEFORE this turn finishes draining.
                tokio::time::sleep(Duration::from_millis(120)).await;
                let still_online = tokio::task::spawn_blocking(move || {
                    let http = crate::ownership::client();
                    crate::ownership::post(
                        &http,
                        &addr.into(),
                        "person-key",
                        "actions/search_users",
                        json!({"ids":["bot"]}),
                    )
                    .unwrap()[0]["runnerConnected"]
                        == true
                })
                .await
                .unwrap();
                presence.store(still_online, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    let http = crate::ownership::client();
    let online = || {
        crate::ownership::post(
            &http,
            &h.addr.into(),
            "person-key",
            "actions/search_users",
            json!({"ids":["bot"]}),
        )
        .unwrap()[0]["runnerConnected"]
            == true
    };
    let mut db = h.local();
    enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:sd-presence",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "sd-presence",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) && online()
    });

    worker.shutdown().unwrap();
    assert!(
        !presence_during_drain.load(Ordering::SeqCst),
        "live presence socket stayed open while shutdown drained turns"
    );
}

#[test]
fn live_socket_bounded_backoff_hung_subscribe_and_ping_timeout() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. Bounded exponential backoff when server returns 503: delays double and cap at max_delay.
    let timestamps = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let ts_srv = timestamps.clone();
    let addr_503 = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                ts_srv.lock().unwrap().push(Instant::now());
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        addr
    });
    let mut live_backoff = super::live::Live::with_timings(super::live::Timings {
        connect: Duration::from_millis(200),
        initial_delay: Duration::from_millis(40),
        max_delay: Duration::from_millis(120),
        ping: Duration::from_secs(30),
    });
    live_backoff.sync(&rt, addr_503, "person-key", &[]);
    wait_until(Duration::from_secs(2), || {
        timestamps.lock().unwrap().len() >= 5
    });
    live_backoff.stop(&rt);
    let hits = timestamps.lock().unwrap().clone();
    let gaps: Vec<u128> = hits
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_millis())
        .collect();
    assert!(gaps[0] >= 30, "first backoff too short: {gaps:?}");
    assert!(gaps[1] >= 65, "second backoff did not double: {gaps:?}");
    assert!(
        gaps[2] >= 100 && gaps[3] >= 100 && gaps[3] < 220,
        "backoff did not cap around max_delay (120ms): {gaps:?}"
    );

    // 2. Hung subscribe (never replies subscribed) times out and reconnects;
    //    on attempt 2 it replies subscribed, then stops reading -> ping timeout triggers attempt 3!
    let ws_count = Arc::new(AtomicUsize::new(0));
    let ws_count_srv = ws_count.clone();
    let addr_ws = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let ws_count = ws_count_srv.clone();
                tokio::spawn(async move {
                    let mut peek = [0u8; 512];
                    let Ok(n) = stream.peek(&mut peek).await else {
                        return;
                    };
                    if peek[..n].starts_with(b"POST ") {
                        let mut buf = [0u8; 1024];
                        let _ = stream.read(&mut buf).await;
                        let body = r#"{"token":"ok_tok"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let Ok(mut ws) = accept_async(stream).await else {
                        return;
                    };
                    let attempt = ws_count.fetch_add(1, Ordering::SeqCst);
                    if let Some(Ok(Message::Text(_))) = ws.next().await {
                        if attempt == 0 {
                            // Hung subscribe: hold open without sending subscribed.
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        } else if attempt == 1 {
                            // Subscribe succeeds, then stop polling so incoming Pings get no Pong!
                            let _ = ws
                                .send(Message::text(
                                    json!({"type":"subscribed","topic":"users"}).to_string(),
                                ))
                                .await;
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        } else {
                            let _ = ws
                                .send(Message::text(
                                    json!({"type":"subscribed","topic":"users"}).to_string(),
                                ))
                                .await;
                            while ws.next().await.is_some() {}
                        }
                    }
                });
            }
        });
        addr
    });
    let mut live_ws = super::live::Live::with_timings(super::live::Timings {
        connect: Duration::from_millis(120),
        initial_delay: Duration::from_millis(30),
        max_delay: Duration::from_millis(120),
        ping: Duration::from_millis(60),
    });
    live_ws.sync(&rt, addr_ws, "person-key", &[]);
    wait_until(Duration::from_secs(3), || {
        ws_count.load(Ordering::SeqCst) >= 3
    });
    live_ws.stop(&rt);
}

#[test]
fn only_typed_missing_returns_trigger_the_return_retry_policy() {
    use crate::{retry::Outcome, returns::NotReturned, worker::failure_outcome};
    use std::io::Error;
    assert_eq!(
        failure_outcome(&Error::other(NotReturned { usage: None })),
        Outcome::NotReturned
    );
    assert_eq!(
        failure_outcome(&Error::other(NotReturned { usage: None }.to_string())),
        Outcome::Crashed
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn return_requires_success_and_durable_ask_link() {
    use axum::{Json, Router, routing::post};
    use serde_json::json;
    let (db, driver) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(driver);
    db.batch_execute("CREATE TEMP TABLE agent_runner_keys(agent_id text,agent_key text,moved_away integer); INSERT INTO agent_runner_keys VALUES('bot','key',0); CREATE TEMP TABLE review_sessions(id text,review_message_id text UNIQUE,session_id text,created_at text, CONSTRAINT reject CHECK(false));").await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/api/actions/send_message",
        post(|| async {
            Json(json!({"ok":true,"data":{"messageId":"m","message":{"id":"m"},"id":"m"}}))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let db = std::sync::Arc::new(db);
    let actions =
        crate::actions::Actions::new(db.clone(), addr, "bot", "s", Some("t"), None).unwrap();
    assert!(
        actions
            .call("edit_task", json!({"id":"t","state":"done"}))
            .await
            .is_err()
    );
    let ask = json!({"questionnaire":{"question":"Which?"}});
    assert!(actions.call("send_message", ask.clone()).await.is_err());
    assert!(!actions.gate.satisfied());
    db.batch_execute("ALTER TABLE review_sessions DROP CONSTRAINT reject")
        .await
        .unwrap();
    actions.call("send_message", ask).await.unwrap();
    assert!(actions.gate.satisfied());
    server.abort();
}

#[test]
fn live_honors_base_path_refuses_redirects_and_enforces_tls() {
    use futures_util::{SinkExt, StreamExt};
    use std::io::{BufRead, BufReader, Read, Write};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    use tokio_tungstenite::{accept_hdr_async, connect_async, tungstenite::Message};

    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. Base path + no redirects on both ws-token mint and WebSocket upgrade.
    let redirect_target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    redirect_target.set_nonblocking(true).unwrap();
    let target_addr = redirect_target.local_addr().unwrap();

    let mint_hits = Arc::new(AtomicUsize::new(0));
    let ws_hits = Arc::new(AtomicUsize::new(0));
    let seen_ws_uri = Arc::new(Mutex::new(String::new()));
    let mint_hits_srv = mint_hits.clone();
    let ws_hits_srv = ws_hits.clone();
    let seen_ws_uri_srv = seen_ws_uri.clone();

    let server_port = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mint_hits = mint_hits_srv.clone();
                let ws_hits = ws_hits_srv.clone();
                let seen_ws_uri = seen_ws_uri_srv.clone();
                tokio::spawn(async move {
                    let mut peek = [0u8; 2048];
                    let Ok(n) = stream.peek(&mut peek).await else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&peek[..n]);
                    if head.starts_with("POST ") {
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf).await;
                        let req = String::from_utf8_lossy(&buf);
                        assert!(
                            req.starts_with("POST /company/api/auth/ws-token HTTP/1.1"),
                            "unexpected mint request: {req}"
                        );
                        let resp = if mint_hits.fetch_add(1, Ordering::SeqCst) == 0 {
                            format!(
                                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal-mint\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            )
                        } else {
                            let body = r#"{"token":"base_tok"}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        };
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                    if ws_hits.fetch_add(1, Ordering::SeqCst) == 0 {
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf).await;
                        let req = String::from_utf8_lossy(&buf);
                        assert!(
                            req.starts_with("GET /company/api/ws?token=base_tok&runner=1 HTTP/1.1"),
                            "unexpected ws redirect request: {req}"
                        );
                        let resp = format!(
                            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal-ws\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                    let uri_capture = seen_ws_uri.clone();
                    let Ok(mut ws) = accept_hdr_async(
                        stream,
                        move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                              resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                            *uri_capture.lock().unwrap() = req.uri().to_string();
                            Ok(resp)
                        },
                    )
                    .await
                    else {
                        return;
                    };
                    if let Some(Ok(Message::Text(_))) = ws.next().await {
                        let _ = ws
                            .send(Message::text(
                                json!({"type":"subscribed","topic":"users"}).to_string(),
                            ))
                            .await;
                        let _ = ws
                            .send(Message::text(
                                json!({"type":"update","topic":"users"}).to_string(),
                            ))
                            .await;
                        while ws.next().await.is_some() {}
                    }
                });
            }
        });
        port
    });

    let base_server =
        crate::Server::parse(&format!("http://127.0.0.1:{server_port}/company/")).unwrap();
    let mut live = super::live::Live::with_timings(super::live::Timings {
        connect: Duration::from_secs(2),
        initial_delay: Duration::from_millis(25),
        max_delay: Duration::from_millis(50),
        ping: Duration::from_secs(30),
    });
    let ready = live.ready.clone();
    live.sync(&rt, base_server, "person-key", &[]);
    wait_until(Duration::from_secs(3), || {
        ws_hits.load(Ordering::SeqCst) >= 2 && !seen_ws_uri.lock().unwrap().is_empty()
    });
    assert_eq!(
        seen_ws_uri.lock().unwrap().as_str(),
        "/company/api/ws?token=base_tok&runner=1"
    );
    assert!(
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(1), ready.notified())
                .await
                .is_ok()
        }),
        "live update on base-path socket must wake worker"
    );
    live.stop(&rt);
    assert!(matches!(
        redirect_target.accept(),
        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));

    // 2. System TLS trust on HTTPS mint and WSS connect, plus trusted HTTPS mint with base path.
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let tls = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )
        .unwrap(),
    );
    let tls_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let tls_server = crate::Server::parse(&format!(
        "https://localhost:{}/company/",
        tls_listener.local_addr().unwrap().port()
    ))
    .unwrap();
    let wss_sni = Arc::new(Mutex::new(None::<String>));
    let wss_sni_srv = wss_sni.clone();
    let tls_task = std::thread::spawn(move || {
        // Attempt 1: default reqwest system TLS trust must reject self-signed cert.
        let (tcp, _) = tls_listener.accept().unwrap();
        let mut conn =
            rustls::StreamOwned::new(rustls::ServerConnection::new(tls.clone()).unwrap(), tcp);
        assert!(conn.read(&mut [0]).is_err());

        // Attempt 2: custom-trusted reqwest client succeeds over HTTPS + base path.
        let (tcp, _) = tls_listener.accept().unwrap();
        let mut incoming = BufReader::new(rustls::StreamOwned::new(
            rustls::ServerConnection::new(tls.clone()).unwrap(),
            tcp,
        ));
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(incoming.read_line(&mut head).unwrap() > 0);
        }
        assert!(head.starts_with("POST /company/api/auth/ws-token HTTP/1.1"));
        assert!(head.to_ascii_lowercase().contains("x-api-key: person-key"));
        let body = r#"{"token":"tls_tok"}"#;
        write!(
            incoming.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        incoming.get_mut().flush().unwrap();

        // Attempt 3: default WSS connect_async uses TLS (with SNI) and rejects self-signed cert.
        let (tcp, _) = tls_listener.accept().unwrap();
        let mut conn =
            rustls::StreamOwned::new(rustls::ServerConnection::new(tls.clone()).unwrap(), tcp);
        assert!(conn.read(&mut [0]).is_err());
        *wss_sni_srv.lock().unwrap() = conn.conn.server_name().map(str::to_owned);
    });

    assert!(matches!(
        rt.block_on(super::live::mint(&tls_server, "person-key")),
        super::live::Mint::Unavailable
    ));
    let trusted_client = reqwest::Client::builder()
        .tls_backend_native()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .tls_certs_only([reqwest::Certificate::from_pem(cert.cert.pem().as_bytes()).unwrap()])
        .build()
        .unwrap();
    assert!(matches!(
        rt.block_on(super::live::mint_with(&trusted_client, &tls_server, "person-key")),
        super::live::Mint::Token(ref t) if t == "tls_tok"
    ));
    let wss_url = format!("{}?token=tls_tok&runner=1", tls_server.ws("ws"));
    assert!(rt.block_on(connect_async(wss_url)).is_err());
    tls_task.join().unwrap();
    assert_eq!(wss_sni.lock().unwrap().as_deref(), Some("localhost"));

    // 3. Stalled HTTPS/TLS handshake must not block Live drop / runtime shutdown.
    let stalled_tls = Arc::new(AtomicBool::new(false));
    let stalled_tls_srv = stalled_tls.clone();
    let stall_rt = tokio::runtime::Runtime::new().unwrap();
    let stall_port = rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                stalled_tls_srv.store(true, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 512];
                    let _ = stream.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_secs(15)).await;
                });
            }
        });
        port
    });
    let stall_server =
        crate::Server::parse(&format!("https://localhost:{stall_port}/company")).unwrap();
    let mut live_tls_stall = super::live::Live::default();
    live_tls_stall.sync(&stall_rt, stall_server, "person-key", &[]);
    wait_until(Duration::from_secs(2), || {
        stalled_tls.load(Ordering::SeqCst)
    });
    let drop_start = Instant::now();
    drop(live_tls_stall);
    drop(stall_rt);
    assert!(
        drop_start.elapsed() < Duration::from_secs(1),
        "dropping Live + Runtime blocked on stalled HTTPS handshake for {:?}",
        drop_start.elapsed()
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn all_runner_paths_honor_same_base_path() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "base_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "base_local", Store::Runner, "runner-db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let remote_clone = remote.clone();
    let port = rt.block_on(async move {
        let (db, driver) = tokio_postgres::connect(&remote_clone, NoTls).await.unwrap();
        tokio::spawn(driver);
        let inner = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment",
            "1",
        )
        .unwrap();
        let app = axum::Router::new().nest("/company", inner);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    });
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    ws.batch_execute(
        r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
            ('person','Person','human','founder','active','2025',encode(sha256('person-key'),'hex'),NULL),
            ('bot','Bot','ai','agent','active','2025',NULL,'person');
           INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025');
           INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
            ('person','t',true),('bot','t',false);
           INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
            ('th','team','t','person','["person","bot"]','2025','2025');
           INSERT INTO tasks(id,team_id,title,description,owner_agent_id,state,thread_id,created_at,updated_at) VALUES
            ('task-1','t','Nested task','Do work','bot','accepted','th','2025','2025');"#,
    )
    .unwrap();

    let server = crate::Server::parse(&format!("http://127.0.0.1:{port}/company/")).unwrap();
    let spaces = tempfile::tempdir().unwrap();
    let mut worker = Worker::open(&local, server.clone(), "person-key", spaces.path()).unwrap();

    // 1. Claims/discover + live presence all use /company/api/*.
    let http = crate::ownership::client();
    let call = |path: &str, input| {
        crate::ownership::post(&http, &server, "person-key", path, input).unwrap()
    };
    let online =
        || call("actions/search_users", json!({"ids":["bot"]}))[0]["runnerConnected"] == true;
    worker.tick().unwrap();
    let mut local_db = Client::connect(&local, NoTls).unwrap();
    assert_eq!(
        load_held_agent_runner_keys(&mut local_db)
            .unwrap()
            .into_iter()
            .map(|r| r.agent_id)
            .collect::<Vec<_>>(),
        ["bot"]
    );
    wait_until(Duration::from_secs(3), online);

    // 2. Actions bridge uses /company/api/actions/*.
    let (async_local, driver) = rt.block_on(tokio_postgres::connect(&local, NoTls)).unwrap();
    rt.spawn(driver);
    let actions = crate::actions::Actions::new(
        Arc::new(async_local),
        server.clone(),
        "bot",
        "s-base",
        Some("task-1"),
        Some("th"),
    )
    .unwrap();
    let tasks = rt
        .block_on(actions.call("search_tasks", json!({"ids":["task-1"]})))
        .unwrap();
    assert_eq!(tasks[0]["id"], "task-1");

    // 3. Report delivery flush uses /company/api/actions/edit_session.
    hyperidle_storage::reports::persist_pending_report(
        &mut local_db,
        "sess-base",
        "bot",
        r#"{"state":"running","taskId":"task-1"}"#,
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    crate::delivery::flush(
        &mut local_db,
        server.clone(),
        "2026-01-01T00:00:01.000Z",
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(
        hyperidle_storage::reports::load_pending_reports(&mut local_db)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ws.query_one("SELECT state FROM agent_sessions WHERE id='sess-base'", &[])
            .unwrap()
            .get::<_, &str>(0),
        "running"
    );

    // 4. Live wake + inbox pickup use /company/api/ws + /company/api/actions/*.
    let ready = worker.wakeup();
    while rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(120), ready.notified())
            .await
            .is_ok()
    }) {}
    call("actions/stop_session", json!({"id":"sess-base"}));
    assert!(rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), ready.notified())
            .await
            .is_ok()
    }));
    worker.tick().unwrap();
    assert!(
        ws.query_one(
            "SELECT read_at IS NOT NULL FROM inbox WHERE object_id='sess-base'",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );

    // 5. Shutdown releases live presence cleanly on /company/api/ws.
    worker.shutdown().unwrap();
    wait_until(Duration::from_secs(3), || !online());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn saves_changed_knowledge() {
    use std::fs;
    let h = Harness::new("savefiles");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute("INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
    SELECT x,'team','t',x,'original','markdown','active',1,'ordinary','person','2025','2025'
    FROM unnest(ARRAY['edited','removed','unchanged','linked','hardlinked','racing','hidden','folder','linkdir']) x;
    INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
    ('child','team','t','child','original','markdown','active',1,'ordinary','document','folder','person','2025','2025'),
    ('linkchild','team','t','linkchild','original','markdown','active',1,'ordinary','document','linkdir','person','2025','2025');
    INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at) VALUES
    ('skilldoc','team','t','my-skill','original','markdown','active',1,'skill','person','2025','2025');
    INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-1','bot','task_run','req-1','task-1','2026');").unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let ready = release.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let ready = ready.clone();
            async move {
                let manifest = req.space.join(".fabric/manifest.json");
                let data: serde_json::Value =
                    serde_json::from_slice(&fs::read(&manifest)?).unwrap();
                let path = |id: &str| {
                    req.space
                        .join(data["items"][id]["source_path"].as_str().unwrap())
                };
                fs::write(path("edited"), "new content")?;
                fs::write(path("folder").join("index.md"), "folder update")?;
                fs::write(path("child"), "child update")?;
                fs::write(path("racing"), "conflicted draft")?;
                fs::write(path("hidden"), "private draft")?;
                fs::write(path("skilldoc"), "skill edit ignored")?;
                fs::write(req.space.join("knowledge/.untracked.md"), "new untracked")?;
                fs::remove_file(path("removed"))?;
                fs::remove_file(path("linked"))?;
                std::os::unix::fs::symlink(req.space.join("AGENTS.md"), path("linked"))?;
                fs::remove_file(path("hardlinked"))?;
                fs::hard_link(req.space.join("AGENTS.md"), path("hardlinked"))?;
                let decoy = req.space.join("work/decoy");
                fs::create_dir_all(&decoy)?;
                fs::write(decoy.join("index.md"), "symlinked dir index")?;
                let child_name = path("linkchild").file_name().unwrap().to_owned();
                fs::write(decoy.join(child_name), "symlinked dir child")?;
                fs::remove_dir_all(path("linkdir"))?;
                std::os::unix::fs::symlink(&decoy, path("linkdir"))?;
                fs::write(manifest, "{}")?;
                ready.notified().await;
                Ok(Turn {
                    id: "save".into(),
                    text: "saved".into(),
                    usage: None,
                })
            }
        },
    )
    .unwrap();
    worker.tick().unwrap();
    ws.batch_execute(
        "UPDATE documents SET body='person edit', version=2 WHERE id='racing';
    UPDATE documents SET scope_kind='user',scope_id='person' WHERE id='hidden'",
    )
    .unwrap();
    release.notify_one();
    wait_until(Duration::from_secs(4), || {
        worker.active[0].turn.is_finished()
    });
    worker.tick().unwrap();
    for row in ws
        .query(
            "SELECT id,body,version,updated_by FROM documents ORDER BY id",
            &[],
        )
        .unwrap()
    {
        let id: &str = row.get(0);
        let expected = match id {
            "edited" => ("new content", 2, "bot"),
            "folder" => ("folder update", 2, "bot"),
            "child" => ("child update", 2, "bot"),
            "racing" => ("person edit", 2, "person"),
            _ => ("original", 1, "person"),
        };
        assert_eq!(
            (
                row.get::<_, &str>(1),
                row.get::<_, i32>(2),
                row.get::<_, &str>(3)
            ),
            expected,
            "{id}"
        );
    }
    let mut drafts = fs::read_dir(h.spaces.path().join(".unsaved"))
        .unwrap()
        .map(|e| {
            let file = e.unwrap().path();
            let v: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
            (
                v["id"].as_str().unwrap().to_owned(),
                v["version"].as_i64().unwrap(),
                v["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    drafts.sort();
    assert_eq!(
        drafts,
        [
            ("hidden".into(), 1, "private draft".into()),
            ("racing".into(), 1, "conflicted draft".into()),
        ]
    );
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn writeback_cancellation_preserves_drafts_without_saving() {
    use std::fs;
    let h = Harness::new("wb_cancel");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
         SELECT x,'team','t',x,'original','markdown','active',1,'ordinary','person','2025','2025'
         FROM unnest(ARRAY['stop_doc','moved_doc','shut_doc']) x;",
    )
    .unwrap();
    let entered = Arc::new(AtomicUsize::new(0));
    let target = Arc::new(Mutex::new(("stop_doc", "stopped draft")));
    let entered_r = entered.clone();
    let target_r = target.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let entered = entered_r.clone();
            let (doc_id, body) = *target_r.lock().unwrap();
            async move {
                let data: serde_json::Value =
                    serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                        .unwrap();
                let path = req
                    .space
                    .join(data["items"][doc_id]["source_path"].as_str().unwrap());
                fs::write(path, body)?;
                entered.fetch_add(1, Ordering::SeqCst);
                req.cancel.cancelled().await;
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap();

    // 1. Remote stop_session cancels turn -> no server save, recoverable draft preserved.
    ws.execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-stop','bot','task_run','req-stop','task-1','2026')",
        &[],
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 1
    });
    let stop_sess: String = h
        .local()
        .query_one(
            "SELECT id FROM sessions WHERE agent_id='bot' AND state='active'",
            &[],
        )
        .unwrap()
        .get(0);
    let resp = ureq::post(format!("http://{}/api/actions/stop_session", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(json!({"id": stop_sess}).to_string().as_str())
        .unwrap();
    assert_eq!(resp.status(), 200);
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        h.local()
            .query_one("SELECT state FROM sessions WHERE id=$1", &[&stop_sess])
            .unwrap()
            .get::<_, String>(0)
            == "stopped"
    });

    // 2. Ownership lost (key rotated) cancels turn -> no server save, recoverable draft preserved.
    *target.lock().unwrap() = ("moved_doc", "moved draft");
    ws.execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-move','bot','task_run','req-move','task-1','2026')",
        &[],
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 2
    });
    ws.execute(
        "UPDATE users SET key_hash=encode(sha256('rotated-away'),'hex') WHERE id='bot'",
        &[],
    )
    .unwrap();
    wait_until(Duration::from_secs(3), || {
        worker.tick().unwrap();
        h.local()
            .query_one(
                "SELECT count(*) FROM sessions WHERE agent_id='bot' AND state='stopped'",
                &[],
            )
            .unwrap()
            .get::<_, i64>(0)
            == 2
    });

    // 3. Shutdown cancels active turn -> no server save, recoverable draft preserved.
    *target.lock().unwrap() = ("shut_doc", "shutdown draft");
    ws.execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-shut','bot2','task_run','req-shut','task-2','2026')",
        &[],
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(3), || {
        entered.load(Ordering::SeqCst) == 3
    });
    worker.shutdown().unwrap();

    for id in ["stop_doc", "moved_doc", "shut_doc"] {
        let row = ws
            .query_one(
                "SELECT body,version,updated_by FROM documents WHERE id=$1",
                &[&id],
            )
            .unwrap();
        assert_eq!(
            (
                row.get::<_, &str>(0),
                row.get::<_, i32>(1),
                row.get::<_, &str>(2)
            ),
            ("original", 1, "person"),
            "{id}"
        );
    }
    let mut drafts = fs::read_dir(h.spaces.path().join(".unsaved"))
        .unwrap()
        .map(|e| {
            let v: serde_json::Value =
                serde_json::from_slice(&fs::read(e.unwrap().path()).unwrap()).unwrap();
            (
                v["id"].as_str().unwrap().to_owned(),
                v["version"].as_i64().unwrap(),
                v["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    drafts.sort();
    assert_eq!(
        drafts,
        [
            ("moved_doc".into(), 1, "moved draft".into()),
            ("shut_doc".into(), 1, "shutdown draft".into()),
            ("stop_doc".into(), 1, "stopped draft".into()),
        ]
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn writeback_save_cancels_in_flight_request_and_preserves_drafts() {
    use axum::{Json, Router, routing::post};
    use std::fs;
    let (db, driver) = tokio_postgres::connect(
        &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
        tokio_postgres::NoTls,
    )
    .await
    .unwrap();
    tokio::spawn(driver);
    db.batch_execute("CREATE TEMP TABLE agent_runner_keys(agent_id text,agent_key text,moved_away integer); INSERT INTO agent_runner_keys VALUES('bot','key',0);")
        .await
        .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let started_h = started.clone();
    let release_h = release.clone();
    let calls_h = calls.clone();
    let app = Router::new().route(
        "/api/actions/edit_document",
        post(move || {
            let started = started_h.clone();
            let release = release_h.clone();
            let calls = calls_h.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                started.notify_one();
                release.notified().await;
                Json(json!({"ok":true,"data":{}}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let root = tempfile::tempdir().unwrap();
    let space = root.path().join("space");
    fs::create_dir_all(space.join(".fabric")).unwrap();
    fs::create_dir_all(space.join("knowledge")).unwrap();
    fs::write(space.join("knowledge/a.md"), "orig a").unwrap();
    fs::write(space.join("knowledge/b.md"), "orig b").unwrap();
    fs::write(
        space.join(".fabric/manifest.json"),
        json!({
            "items": {
                "doc-a": {"version": 1, "source_path": "knowledge/a.md"},
                "doc-b": {"version": 2, "source_path": "knowledge/b.md"}
            }
        })
        .to_string(),
    )
    .unwrap();
    let tracked = super::writeback::capture(&space).unwrap();
    fs::write(space.join("knowledge/a.md"), "changed a").unwrap();
    fs::write(space.join("knowledge/b.md"), "changed b").unwrap();

    let actions =
        crate::actions::Actions::new(Arc::new(db), addr, "bot", "s", Some("t"), None).unwrap();
    let cancel = CancellationToken::new();
    let cancel_task = cancel.clone();
    let space_task = space.clone();
    let root_path = root.path().to_path_buf();
    let save_task = tokio::spawn(async move {
        super::writeback::save(tracked, &space_task, &root_path, &actions, &cancel_task).await
    });

    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("first edit_document request should start");
    cancel.cancel();

    let res = tokio::time::timeout(Duration::from_secs(1), save_task)
        .await
        .expect("writeback::save must cancel in-flight request promptly")
        .unwrap();
    assert!(res.is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let mut drafts = fs::read_dir(root.path().join(".unsaved"))
        .unwrap()
        .map(|e| {
            let v: serde_json::Value =
                serde_json::from_slice(&fs::read(e.unwrap().path()).unwrap()).unwrap();
            (
                v["id"].as_str().unwrap().to_owned(),
                v["version"].as_i64().unwrap(),
                v["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    drafts.sort();
    assert_eq!(
        drafts,
        [
            ("doc-a".into(), 1, "changed a".into()),
            ("doc-b".into(), 2, "changed b".into()),
        ]
    );
    release.notify_waiters();
    server.abort();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn writeback_preserve_error_does_not_abort_remaining_files_or_clobber_turn_error() {
    use std::fs;
    let h = Harness::new("wb_err");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
         SELECT x,'team','t',x,'original','markdown','active',1,'ordinary','person','2025','2025'
         FROM unnest(ARRAY['aaa_racing','zzz_edited']) x;
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-err','bot','task_run','req-err','task-1','2026');",
    )
    .unwrap();
    // Block .unsaved so preserve() fails on aaa_racing.
    fs::write(h.spaces.path().join(".unsaved"), "not a directory").unwrap();

    let release = Arc::new(tokio::sync::Notify::new());
    let ready = release.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let ready = ready.clone();
            async move {
                let data: serde_json::Value =
                    serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                        .unwrap();
                let path = |id: &str| {
                    req.space
                        .join(data["items"][id]["source_path"].as_str().unwrap())
                };
                fs::write(path("aaa_racing"), "stale draft")?;
                fs::write(path("zzz_edited"), "still saved")?;
                ready.notified().await;
                Err(io::Error::other(crate::returns::NotReturned {
                    usage: None,
                }))
            }
        },
    )
    .unwrap();
    worker.tick().unwrap();
    ws.execute(
        "UPDATE documents SET body='person edit', version=2 WHERE id='aaa_racing'",
        &[],
    )
    .unwrap();
    release.notify_one();
    wait_until(Duration::from_secs(4), || {
        worker.active[0].turn.is_finished()
    });
    worker.tick().unwrap();

    let saved = ws
        .query_one(
            "SELECT body,version,updated_by FROM documents WHERE id='zzz_edited'",
            &[],
        )
        .unwrap();
    assert_eq!(
        (
            saved.get::<_, &str>(0),
            saved.get::<_, i32>(1),
            saved.get::<_, &str>(2)
        ),
        ("still saved", 2, "bot")
    );
    let err_msg: String = h
        .local()
        .query_one(
            "SELECT error_message FROM agent_session_requests WHERE status='failed' ORDER BY created_at DESC LIMIT 1",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        err_msg,
        crate::returns::NotReturned { usage: None }.to_string()
    );
    worker.shutdown().unwrap();
}

#[test]
fn writeback_capture_rejects_traversal_and_non_positive_versions() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path();
    fs::create_dir_all(space.join(".fabric")).unwrap();
    fs::create_dir_all(space.join("knowledge")).unwrap();
    fs::create_dir_all(space.join("escape")).unwrap();
    fs::write(space.join("escape/index.md"), "outside").unwrap();
    fs::write(space.join("knowledge/ok.md"), "inside").unwrap();

    // Non-positive versions are skipped rather than tracked.
    fs::write(
        space.join(".fabric/manifest.json"),
        json!({
            "items": {
                "zero": {"version": 0, "source_path": "knowledge/ok.md"},
                "neg": {"version": -1, "source_path": "knowledge/ok.md"},
                "good": {"version": 1, "source_path": "knowledge/ok.md"}
            }
        })
        .to_string(),
    )
    .unwrap();
    let tracked = super::writeback::capture(space).unwrap();
    assert_eq!(tracked.tracked.len(), 1);

    // Path traversal starting with "knowledge/.." is rejected.
    fs::write(
        space.join(".fabric/manifest.json"),
        json!({
            "items": {
                "bad": {"version": 1, "source_path": "knowledge/../escape"}
            }
        })
        .to_string(),
    )
    .unwrap();
    assert!(super::writeback::capture(space).is_err());

    // Symlinked directory inside knowledge is rejected.
    std::os::unix::fs::symlink(space.join("escape"), space.join("knowledge/symdir")).unwrap();
    fs::write(
        space.join(".fabric/manifest.json"),
        json!({
            "items": {
                "sym": {"version": 1, "source_path": "knowledge/symdir"}
            }
        })
        .to_string(),
    )
    .unwrap();
    assert!(super::writeback::capture(space).is_err());
}
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn creates_and_moves_knowledge() {
    use std::fs;
    let h = Harness::new("treedocs");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute("INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
    SELECT x,'team','t',x,'before','markdown','active',1,'ordinary','person','2025','2025'
    FROM unnest(ARRAY['existing','copied']) x;
    INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-1','bot','task_run','req-1','task-1','2026');").unwrap();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| async move {
            let data: serde_json::Value =
                serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                    .unwrap();
            let path = |id: &str| {
                req.space
                    .join(data["items"][id]["source_path"].as_str().unwrap())
            };
            let dir = req.space.join("knowledge");
            let sub = dir.join("project-alpha/apps");
            fs::create_dir_all(&sub)?;
            fs::write(dir.join("new-file.md"), "root file")?;
            fs::write(dir.join("project-alpha/index.md"), "project body")?;
            fs::write(sub.join("chart.html"), "<p>Results</p>")?;
            fs::write(dir.join(".draft.md"), "temp")?;
            std::os::unix::fs::symlink(req.space.join("work"), dir.join("linked"))?;
            let moved = sub.join(path("existing").file_name().unwrap());
            fs::rename(path("existing"), &moved)?;
            fs::write(moved, "moved and edited")?;
            fs::copy(
                path("copied"),
                sub.join(path("copied").file_name().unwrap()),
            )?;
            Ok(Turn {
                id: "tree".into(),
                text: "done".into(),
                usage: None,
            })
        },
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(5), || {
        worker.active[0].turn.is_finished()
    });
    worker.tick().unwrap();
    let rows=ws.query("SELECT d.id,d.title,d.body,d.format,d.parent_kind,p.title,d.scope_kind,d.scope_id,d.parent_id FROM documents d LEFT JOIN documents p ON p.id=d.parent_id ORDER BY d.title",&[]).unwrap();
    let col = |row: &postgres::Row, i: usize| row.get::<_, Option<String>>(i).unwrap_or_default();
    let titles = rows.iter().map(|r| col(r, 1)).collect::<Vec<_>>();
    assert_eq!(rows.len(), 7, "{titles:?}");
    for row in &rows {
        let get = |i| col(row, i);
        assert_eq!((get(6), get(7)), ("team".to_string(), "t".to_string()));
        match get(1).as_str() {
            "new file" => {
                assert_eq!(get(4), "task");
                assert_eq!(get(8), "task-1");
            }
            "project-alpha" => assert_eq!(get(2), "project body"),
            "apps" => assert_eq!(get(5), "project-alpha"),
            "chart" => {
                assert_eq!(get(3), "html");
                assert_eq!(get(5), "apps");
            }
            "existing" => {
                assert_eq!(get(0), "existing");
                assert_eq!(get(2), "moved and edited");
                assert_eq!(get(5), "apps");
            }
            "copied" => {
                assert_eq!(get(0), "copied");
                assert_eq!(get(4), "");
            }
            _ => {
                assert!(get(1).starts_with("copied "));
                assert_eq!(get(5), "apps");
            }
        }
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn existing_knowledge_folders_use_live_scope() {
    use std::fs;
    let h = Harness::new("livescope");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute("INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at,parent_kind,parent_id)
    VALUES ('top','team','t','Top','top text','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
    ('nested','team','t','Nested','child','markdown','active',1,'ordinary','person','2025','2025','document','top'),
    ('gone','team','t','Gone','gone text','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
    ('stays','team','t','Stays','child','markdown','active',1,'ordinary','person','2025','2025','document','gone');
    INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-1','bot','task_run','req-1','task-1','2026');").unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let ready = release.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let ready = ready.clone();
            async move {
                let data: serde_json::Value =
                    serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                        .unwrap();
                for id in ["top", "gone"] {
                    let folder = req
                        .space
                        .join(data["items"][id]["source_path"].as_str().unwrap());
                    fs::write(folder.join("additional.md"), id)?;
                }
                ready.notified().await;
                Ok(Turn {
                    id: "scope".into(),
                    text: "done".into(),
                    usage: None,
                })
            }
        },
    )
    .unwrap();
    worker.tick().unwrap();
    ws.batch_execute(
        "UPDATE documents SET scope_kind='factory',scope_id=NULL,version=2 WHERE id='top';
    UPDATE documents SET scope_kind='user',scope_id='person',version=2 WHERE id='gone'",
    )
    .unwrap();
    release.notify_one();
    wait_until(Duration::from_secs(5), || {
        worker.active[0].turn.is_finished()
    });
    worker.tick().unwrap();
    let row = ws
        .query_one(
            "SELECT body,parent_id,scope_kind,scope_id FROM documents WHERE title='additional'",
            &[],
        )
        .unwrap();
    assert_eq!(
        (
            row.get::<_, &str>(0),
            row.get::<_, &str>(1),
            row.get::<_, &str>(2),
            row.get::<_, Option<&str>>(3)
        ),
        ("top", "top", "factory", None)
    );
    let draft = fs::read_dir(h.spaces.path().join(".unsaved"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(draft).unwrap()).unwrap()["body"],
        "gone"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn knowledge_writeback_edge_cases() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let h = Harness::new("knowledge_edges");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at,parent_kind,parent_id) VALUES
        ('gone','team','t','Gone','gone text','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
        ('stays','team','t','Stays','child','markdown','active',1,'ordinary','person','2025','2025','document','gone'),
        ('olddir','team','t','OldDir','old dir','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
        ('movedout','team','t','MovedOut','initial','markdown','active',1,'ordinary','person','2025','2025','document','olddir'),
        ('removed','team','t','Removed','keep me','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
        ('about_p','user','person','About Person','likes concise notes','markdown','active',1,'agent_file','person','2025','2025','agent','person');
        INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-1','bot','task_run','req-1','task-1','2026');",
    )
    .unwrap();

    let locked_path = Arc::new(Mutex::new(None::<std::path::PathBuf>));
    let locked_for_turn = locked_path.clone();
    let release = Arc::new(tokio::sync::Notify::new());
    let ready = release.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let ready = ready.clone();
            let locked_for_turn = locked_for_turn.clone();
            async move {
                let data: serde_json::Value =
                    serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                        .unwrap();
                let path = |id: &str| {
                    req.space
                        .join(data["items"][id]["source_path"].as_str().unwrap())
                };
                let dir = req.space.join("knowledge");

                // 1. Blocked folder gets a normal child (sorts first), a nested subdir+file,
                //    AND a moved About doc from knowledge/people/ (sorts AFTER a_blocked.md).
                let gone_dir = path("gone");
                fs::write(gone_dir.join("a_blocked.md"), "blocked leaf")?;
                fs::create_dir_all(gone_dir.join("sub"))?;
                fs::write(gone_dir.join("sub/deep.md"), "blocked deep")?;
                let about_src = path("about_p");
                assert!(
                    data["items"]["about_p"]["source_path"]
                        .as_str()
                        .unwrap()
                        .starts_with("knowledge/people/")
                );
                let about_dst = gone_dir.join(format!(
                    "z_{}",
                    about_src.file_name().unwrap().to_str().unwrap()
                ));
                fs::rename(&about_src, &about_dst)?;
                fs::write(&about_dst, "updated about in blocked folder")?;

                // 2. Move tracked file out of OldDir to knowledge/ root and replace OldDir with a regular file (ENOTDIR).
                let moved_src = path("movedout");
                let moved_dst = dir.join(moved_src.file_name().unwrap());
                fs::rename(&moved_src, &moved_dst)?;
                fs::write(&moved_dst, "moved to root")?;
                let old_dir = path("olddir");
                fs::remove_dir_all(&old_dir)?;
                fs::write(&old_dir, "now a regular file")?;

                // 3. Delete a tracked file on disk: must NOT delete on server.
                fs::remove_file(path("removed"))?;

                // 4. Reserved paths, hidden dirs, and symlinked files must be skipped.
                fs::write(dir.join("rules/new-rule.md"), "reserved rule")?;
                fs::write(dir.join("people/new-person.md"), "reserved person")?;
                fs::create_dir_all(dir.join(".hidden"))?;
                fs::write(dir.join(".hidden/secret.md"), "hidden secret")?;
                let outside = req.space.join("work/outside.md");
                fs::write(&outside, "outside")?;
                std::os::unix::fs::symlink(&outside, dir.join("symlinked.md"))?;

                // 5. Unreadable subdirectory inside knowledge/ must not abort writeback for siblings.
                let locked = dir.join("locked");
                fs::create_dir_all(&locked)?;
                fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
                *locked_for_turn.lock().unwrap() = Some(locked);
                fs::write(dir.join("survives.md"), "saved alongside locked dir")?;

                ready.notified().await;
                Ok(Turn {
                    id: "edges".into(),
                    text: "done".into(),
                    usage: None,
                })
            }
        },
    )
    .unwrap();
    worker.tick().unwrap();
    ws.execute(
        "UPDATE documents SET scope_kind='user',scope_id='person',version=2 WHERE id='gone'",
        &[],
    )
    .unwrap();
    release.notify_one();
    wait_until(Duration::from_secs(5), || {
        worker.active[0].turn.is_finished()
    });
    let locked = locked_path.lock().unwrap().take();
    let tick_res = worker.tick();
    if let Some(p) = locked {
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
    }
    tick_res.unwrap();

    // Turn must succeed despite unreadable subdirectory.
    let session_state: String = h
        .local()
        .query_one(
            "SELECT state FROM sessions ORDER BY started_at DESC LIMIT 1",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(session_state, "done");

    // Sibling created alongside unreadable directory persisted.
    assert_eq!(
        ws.query_one("SELECT body FROM documents WHERE title='survives'", &[])
            .unwrap()
            .get::<_, String>(0),
        "saved alongside locked dir"
    );

    // About doc moved into blocked folder still saved and kept its agent parent.
    let about = ws
        .query_one(
            "SELECT body, parent_kind, parent_id FROM documents WHERE id='about_p'",
            &[],
        )
        .unwrap();
    assert_eq!(about.get::<_, String>(0), "updated about in blocked folder");
    assert_eq!(about.get::<_, Option<String>>(1).as_deref(), Some("agent"));
    assert_eq!(about.get::<_, Option<String>>(2).as_deref(), Some("person"));

    // File moved out of OldDir (replaced with regular file -> ENOTDIR) preserved identity and moved to root.
    let moved = ws
        .query_one(
            "SELECT body, parent_kind, parent_id FROM documents WHERE id='movedout'",
            &[],
        )
        .unwrap();
    assert_eq!(moved.get::<_, String>(0), "moved to root");
    assert_eq!(moved.get::<_, Option<String>>(1), None);
    assert_eq!(moved.get::<_, Option<String>>(2), None);
    let dup_count: i64 = ws
        .query_one(
            "SELECT count(*) FROM documents WHERE title LIKE 'MovedOut%'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        dup_count, 1,
        "move with ENOTDIR old path must not duplicate"
    );

    // Deleted file was NOT deleted on server.
    assert_eq!(
        ws.query_one("SELECT body FROM documents WHERE id='removed'", &[])
            .unwrap()
            .get::<_, String>(0),
        "keep me"
    );

    // Reserved/hidden/symlinked/blocked items did not create extra documents.
    let titles: Vec<String> = ws
        .query("SELECT title FROM documents ORDER BY title", &[])
        .unwrap()
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        titles,
        vec![
            "About Person",
            "Gone",
            "MovedOut",
            "OldDir",
            "Removed",
            "Stays",
            "survives",
        ]
    );

    // Preserved drafts in .unsaved/ must not carry invalid null scopeKind/scopeId.
    let mut drafts = vec![];
    for entry in fs::read_dir(h.spaces.path().join(".unsaved")).unwrap() {
        let draft: serde_json::Value =
            serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).unwrap();
        assert!(
            draft.get("scopeKind").is_none_or(|v| v.is_string()),
            "preserved draft has invalid scopeKind: {draft}"
        );
        drafts.push(draft["body"].as_str().unwrap().to_owned());
    }
    drafts.sort();
    assert_eq!(drafts, vec!["", "blocked deep", "blocked leaf"]);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn linked_folders_are_mounted_shared_and_removed_when_the_task_is_finished() {
    use crate::mounts::tests::{repo, sh};
    crate::mounts::tests::isolate();
    let h = Harness::new("folders");
    h.seed_basic_workspace();
    let root = std::fs::canonicalize(h.spaces.path()).unwrap();
    let project = repo(&root.join("project"));
    let mut db = h.local();
    for (agent, name) in [("bot", "Bot"), ("bot2", "Bot2")] {
        let space = root.join(name);
        std::fs::create_dir(&space).unwrap();
        std::os::unix::fs::symlink(&project, space.join("project")).unwrap();
        db.execute(
            "INSERT INTO agent_run_config(agent_user_id,space_path) VALUES($1,$2)",
            &[&agent, &space.to_str().unwrap()],
        )
        .unwrap();
    }
    let owner_finish = Arc::new(AtomicBool::new(false));
    let owner_finish_run = owner_finish.clone();
    let helper_finish = Arc::new(AtomicBool::new(false));
    let helper_finish_run = helper_finish.clone();
    let seen = Arc::new(Mutex::new(Vec::<std::path::PathBuf>::new()));
    let seen_run = seen.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let (owner_finish, helper_finish, seen) = (
                owner_finish_run.clone(),
                helper_finish_run.clone(),
                seen_run.clone(),
            );
            async move {
                assert!(req.space.join(".git").is_dir());
                let is_helper = req.space.to_string_lossy().contains("conversations");
                seen.lock().unwrap().push(req.space);
                let flag = if is_helper {
                    helper_finish
                } else {
                    owner_finish
                };
                while !flag.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Ok(Turn {
                    usage: None,
                    id: "turn".into(),
                    text: "Done".into(),
                })
            }
        },
    )
    .unwrap();

    let now = "2026-01-01T00:00:00.000Z";
    let owned = root.join("Bot/tasks/task-1/project");
    let shared = root.join("Bot2/conversations/th/project");
    let turns = |count: usize| seen.lock().unwrap().len() == count;

    enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "one",
        now,
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(20), || turns(1));
    assert_eq!(
        sh(&owned, &["symbolic-ref", "--short", "HEAD"]).trim(),
        "agent/Bot/tasks/task-1"
    );

    // Real helper shape: assistant turn in the task's thread, no taskId, with shareRepoOf.
    enqueue(
        &mut db,
        &json!({
            "sourceKind":"assistant","sourceId":"msg-1",
            "defaultAgentId":"bot2","streamId":"thread:th",
            "callingThreadId":"th",
            "shareRepoOf":{"taskId":"task-1","agentId":"bot"},
            "sourceCorrelation":{"threadId":"th","messageId":"msg-1","userId":"person","agentId":"bot2"}
        }),
        "two",
        now,
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(20), || turns(2));
    assert_eq!(std::fs::read_link(&shared).unwrap(), owned);

    // Owner finishes and task is done while the helper is STILL working in the shared copy:
    // the owner's worktree must stay until the helper finishes too.
    h.ws()
        .batch_execute("UPDATE tasks SET state='done' WHERE id='task-1'")
        .unwrap();
    owner_finish.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(20), || {
        worker.tick().unwrap();
        worker.finish_cleanup();
        db.query_one(
            "SELECT count(*) FROM sessions WHERE agent_id='bot' AND state='done'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0)
            == 1
    });
    worker.cleanup_due = true;
    worker.tick().unwrap();
    worker.finish_cleanup();
    assert!(owned.join("README.md").is_file());

    // Once the helper finishes, cleanup removes the owner's worktree and empty branch.
    helper_finish.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(20), || {
        worker.tick().unwrap();
        worker.finish_cleanup();
        !owned.exists()
    });
    let branches = sh(&project, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches, "main\n");
    // The helper's link is not the helper's to remove.
    assert!(std::fs::symlink_metadata(&shared).unwrap().is_symlink());
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_repository_that_cannot_be_attached_fails_immediately_without_retry() {
    use crate::mounts::tests::{repo, sh};
    crate::mounts::tests::isolate();
    let h = Harness::new("attach");
    h.seed_basic_workspace();
    let root = std::fs::canonicalize(h.spaces.path()).unwrap();
    let project = repo(&root.join("project"));
    sh(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/Bot/tasks/task-1",
            "../blocking",
        ],
    );
    let space = root.join("Bot");
    std::fs::create_dir(&space).unwrap();
    std::os::unix::fs::symlink(&project, space.join("project")).unwrap();
    let mut db = h.local();
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,space_path) VALUES('bot',$1)",
        &[&space.to_str().unwrap()],
    )
    .unwrap();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        |_: TurnRequest| async { panic!("the program must not start") },
    )
    .unwrap();
    enqueue(
        &mut db,
        &json!({"sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}}),
        "run",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let expected = "Could not attach repo 'project' to this run. The branch 'agent/Bot/tasks/task-1' is already checked out elsewhere.";
    let mut ws = h.ws();
    wait_until(Duration::from_secs(20), || {
        worker.tick().unwrap();
        ws.query_one(
            "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='failed'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0)
            == 1
    });
    // Zero retries: only the single failed request exists, no pending retry row was queued.
    let rows: Vec<(String, Option<String>)> = db
        .query(
            "SELECT status, error_message FROM agent_session_requests",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(rows, vec![("failed".into(), Some(expected.into()))]);
    let reason: String = ws
        .query_one(
            "SELECT failure_reason FROM agent_sessions WHERE state='ended' AND outcome='failed'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(reason, expected);
    // git init must not run when mounting fails.
    assert!(!space.join("tasks/task-1/.git").exists());
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn git_init_runs_for_conversations_and_retries_without_clobbering_worktree() {
    use crate::mounts::tests::repo;
    crate::mounts::tests::isolate();
    let h = Harness::new("conv_retry");
    h.seed_basic_workspace();
    let root = std::fs::canonicalize(h.spaces.path()).unwrap();
    let project = repo(&root.join("project"));
    let space = root.join("Bot");
    std::fs::create_dir(&space).unwrap();
    std::os::unix::fs::symlink(&project, space.join("project")).unwrap();
    let mut db = h.local();
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,space_path) VALUES('bot',$1)",
        &[&space.to_str().unwrap()],
    )
    .unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_run = attempts.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let attempts = attempts_run.clone();
            async move {
                assert!(req.space.join(".git").is_dir());
                assert!(req.space.join("project/.git").is_file());
                let n = attempts.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    std::fs::write(req.space.join("project/wip.txt"), "kept").unwrap();
                    return Err(io::Error::other("transient crash"));
                }
                assert_eq!(
                    std::fs::read_to_string(req.space.join("project/wip.txt")).unwrap(),
                    "kept"
                );
                Ok(Turn {
                    usage: None,
                    id: "conv-turn".into(),
                    text: "Recovered".into(),
                })
            }
        },
    )
    .unwrap();
    enqueue(
        &mut db,
        &json!({
            "sourceKind":"assistant","sourceId":"msg-conv",
            "defaultAgentId":"bot","streamId":"thread:th",
            "callingThreadId":"th",
            "sourceCorrelation":{"threadId":"th","messageId":"msg-conv","userId":"person","agentId":"bot"}
        }),
        "conv",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    wait_until(Duration::from_secs(20), || {
        worker.tick().unwrap();
        // Fast-forward retry_after once the retry row is queued.
        let _ = db.execute(
            "UPDATE agent_session_requests SET retry_after='2020-01-01T00:00:00.000Z'
             WHERE status='pending' AND retry_after IS NOT NULL",
            &[],
        );
        attempts.load(Ordering::SeqCst) == 2
            && db
                .query_one(
                    "SELECT count(*) FROM sessions WHERE agent_id='bot' AND state='done'",
                    &[],
                )
                .unwrap()
                .get::<_, i64>(0)
                == 1
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn resumed_run_leftover_knowledge_matches_old_app() {
    use std::fs;
    let h = Harness::new("resumed_leftover");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at,parent_kind,parent_id) VALUES
         ('doc-keep','team','t','Keep Guide','unchanged body','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
         ('doc-edit','team','t','Edit Guide','before edit','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
         ('doc-parent','team','t','Parent','parent body','markdown','active',1,'ordinary','person','2025','2025',NULL,NULL),
         ('doc-child','team','t','Child','child body','markdown','active',1,'ordinary','person','2025','2025','document','doc-parent');
         INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES ('inb-1','bot','task_run','req-1','task-1','2026');",
    )
    .unwrap();

    let turns = Arc::new(AtomicUsize::new(0));
    let turns_run = turns.clone();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let n = turns_run.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 1 {
                    let manifest: serde_json::Value =
                        serde_json::from_slice(&fs::read(req.space.join(".fabric/manifest.json"))?)
                            .unwrap();
                    assert_eq!(manifest["items"], json!({}));

                    // 1. Leave Keep_Guide untouched.
                    // 2. Edit leftover Edit_Guide file.
                    let edit_path = fs::read_dir(req.space.join("knowledge"))?
                        .flatten()
                        .map(|e| e.path())
                        .find(|p| {
                            p.file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with("Edit_Guide_")
                        })
                        .unwrap();
                    fs::write(edit_path, "edited on resume")?;
                    // 3. Add brand new root file.
                    fs::write(req.space.join("knowledge/fresh.md"), "fresh note")?;
                    // 4. Add a file inside leftover Parent folder without touching Parent/index.md.
                    fs::write(req.space.join("knowledge/Parent/nested.md"), "nested note")?;
                }
                Ok(Turn {
                    id: format!("prog-{n}"),
                    text: "done".into(),
                    usage: None,
                })
            }
        },
    )
    .unwrap();

    // Run 1: task run materializes all 4 documents into the task folder.
    worker.tick().unwrap();
    wait_until(Duration::from_secs(5), || {
        worker.tick().unwrap();
        h.local()
            .query_one("SELECT count(*) FROM sessions WHERE state='done'", &[])
            .unwrap()
            .get::<_, i64>(0)
            == 1
    });

    // Run 2: resume in the same folder (empty manifest, leftover knowledge/ files).
    let (sess_id, space_path): (String, String) = {
        let r = h
            .local()
            .query_one(
                "SELECT id, sandbox_snapshot FROM sessions WHERE state='done' LIMIT 1",
                &[],
            )
            .unwrap();
        (r.get(0), r.get(1))
    };
    let mut db = h.local();
    enqueue(
        &mut db,
        &json!({
            "sourceKind": "review_resume",
            "sourceId": "m-rev",
            "streamId": "review_resume:m-rev",
            "taskId": "task-1",
            "defaultAgentId": "bot",
            "callingThreadId": "th",
            "sourceCorrelation": {"reviewMessageId": "m-rev", "threadId": "th", "resumedSessionId": sess_id},
            "resume": {
                "sessionId": sess_id,
                "harnessSessionId": "prog-0",
                "sandboxPath": space_path,
                "threadId": "th",
                "agentId": "bot",
                "taskId": "task-1",
                "decision": "approve"
            }
        }),
        "resume-1",
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(5), || {
        worker.tick().unwrap();
        h.local()
            .query_one("SELECT count(*) FROM sessions WHERE state='done'", &[])
            .unwrap()
            .get::<_, i64>(0)
            == 2
    });

    let created: Vec<(String, String, Option<String>)> = ws
        .query(
            "SELECT d.title, d.body, p.title FROM documents d
             LEFT JOIN documents p ON p.id = d.parent_id
             WHERE d.id NOT IN ('doc-keep','doc-edit','doc-parent','doc-child')
             ORDER BY d.title",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    // Untouched Keep_Guide and Child were NOT duplicated; edited leftover file, new root file,
    // new nested file, and Parent folder (with empty body, matching old ensureDirectoryChainItem) were created.
    assert_eq!(created.len(), 4, "unexpected created docs: {created:?}");
    assert!(created[0].0.starts_with("Edit Guide "));
    assert_eq!(created[0].1, "edited on resume");
    assert_eq!(created[1], ("Parent".into(), String::new(), None));
    assert_eq!(created[2], ("fresh".into(), "fresh note".into(), None));
    assert_eq!(
        created[3],
        ("nested".into(), "nested note".into(), Some("Parent".into()))
    );

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn server_refuses_unknown_tool_fields() {
    let h = Harness::new("unknown_fields");
    h.seed_basic_workspace();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (local, driver) = rt
        .block_on(tokio_postgres::connect(&h.local, NoTls))
        .unwrap();
    rt.spawn(driver);
    let actions = crate::actions::Actions::new(
        Arc::new(local),
        h.addr,
        "bot",
        "s-1",
        Some("task-1"),
        Some("th"),
    )
    .unwrap();
    for (tool, args) in [
        ("open_task", json!({"id": "task-1", "bogus": true})),
        ("search_tasks", json!({"bogus": 1})),
        ("open_user", json!({"bogus": "x"})),
        (
            "send_message",
            json!({"threadId": "th", "text": "hi", "bogus": 1}),
        ),
    ] {
        let err = rt.block_on(actions.call(tool, args)).unwrap_err();
        assert_eq!(
            err["code"], "INVALID_INPUT",
            "{tool} accepted unknown field: {err}"
        );
    }
}

/// A worker whose programs do what `say` tells them: `ok` ends well, `hold` stays
/// until `release`, `not_returned` ends without returning, anything else is an error.
struct Limits {
    h: Harness,
    release: Arc<AtomicBool>,
    say: Arc<Mutex<String>>,
    usage: Arc<Mutex<Option<serde_json::Value>>>,
    clock: Mutex<Instant>,
}

impl Limits {
    fn new(name: &str) -> Self {
        let h = Harness::new(name);
        h.seed_basic_workspace();
        h.ws()
            .batch_execute(
                "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
                    ('bot3','Bot3','ai','agent','active','2025',encode(sha256('bot3-key'),'hex')),
                    ('bot4','Bot4','ai','agent','active','2025',encode(sha256('bot4-key'),'hex'));
                 INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
                    ('bot3','t',false),('bot4','t',false);
                 INSERT INTO tasks(id,team_id,title,description,owner_agent_id,state,thread_id,created_at,updated_at)
                 SELECT id,'t',id,'Work','bot','accepted','th','2025','2025' FROM unnest(ARRAY['a','b','c','d','e','f']) id",
            )
            .unwrap();
        let now = "2026-01-01T00:00:00.000Z";
        let mut db = h.local();
        persist_agent_runner_key(&mut db, "bot3", "bot3-key", now).unwrap();
        persist_agent_runner_key(&mut db, "bot4", "bot4-key", now).unwrap();
        for (agent, harness) in [
            ("bot", Some("claude-code")),
            ("bot2", Some("claude-code")),
            ("bot3", Some("codex")),
            ("bot4", Some("codex")),
        ] {
            let space = h.spaces.path().join(agent);
            db.execute(
                "INSERT INTO agent_run_config(agent_user_id,harness_type,space_path)
                 VALUES($1,$2,$3)",
                &[&agent, &harness, &space.to_str().unwrap()],
            )
            .unwrap();
        }
        Self {
            h,
            release: Arc::default(),
            say: Arc::new(Mutex::new("ok".into())),
            usage: Arc::default(),
            clock: Mutex::new(Instant::now()),
        }
    }

    fn worker(&self) -> Worker {
        let (release, say, usage) = (self.release.clone(), self.say.clone(), self.usage.clone());
        Worker::open_with(
            &self.h.local,
            self.h.addr,
            "person-key",
            self.h.spaces.path(),
            move |req: TurnRequest| {
                let release = release.clone();
                let said = say.lock().unwrap().clone();
                let tokens = usage.lock().unwrap().clone();
                async move {
                    if said == "hold" {
                        while !release.load(Ordering::SeqCst) && !req.cancel.is_cancelled() {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        if req.cancel.is_cancelled() {
                            return Err(crate::turn_error(
                                io::ErrorKind::Interrupted,
                                "Turn cancelled",
                                tokens,
                            ));
                        }
                    } else if said == "not_returned" {
                        return Err(io::Error::other(crate::returns::NotReturned {
                            usage: tokens,
                        }));
                    } else if said != "ok" {
                        return Err(crate::turn_error(io::ErrorKind::Other, said, tokens));
                    }
                    Ok(Turn {
                        usage: tokens,
                        id: "program".into(),
                        text: "done".into(),
                    })
                }
            },
        )
        .unwrap()
    }

    fn say(&self, what: &str) {
        *self.say.lock().unwrap() = what.into();
    }

    fn set_usage(&self, usage: Option<serde_json::Value>) {
        *self.usage.lock().unwrap() = usage;
    }

    fn tick(&self, worker: &mut Worker) {
        let now = *self.clock.lock().unwrap();
        worker.tick_at(now).unwrap();
    }

    /// Requests are as old as their order: `second` orders them.
    fn add(&self, agent: &str, task: &str, second: u8) -> String {
        enqueue(
            &mut self.h.local(),
            &json!({"sourceKind":"task","sourceId":task,"taskId":task,"defaultAgentId":agent,
                    "streamId":format!("task:{task}:{second}"),"sourceCorrelation":{"taskId":task}}),
            &format!("{agent}-{task}-{second}"),
            &format!("2026-01-01T00:00:{second:02}.000Z"),
        )
        .unwrap()
    }

    fn text(&self, sql: &str, id: &str) -> String {
        self.h
            .local()
            .query_opt(sql, &[&id])
            .unwrap()
            .and_then(|row| row.get::<_, Option<String>>(0))
            .unwrap_or_default()
    }

    fn status(&self, id: &str) -> String {
        self.text("SELECT status FROM agent_session_requests WHERE id=$1", id)
    }

    fn settle(&self, worker: &mut Worker) {
        wait_until(Duration::from_secs(5), || {
            self.tick(worker);
            worker.active.is_empty()
        });
    }

    /// Advances the pause clock by `seconds` and makes waiting retries due if `due` is set.
    fn pass_time(&self, seconds: u64) {
        *self.clock.lock().unwrap() += Duration::from_secs(seconds);
        self.h
            .local()
            .execute(
                "UPDATE agent_session_requests SET retry_after=NULL WHERE status='pending'",
                &[],
            )
            .unwrap();
    }

    fn retry_of(&self, id: &str) -> String {
        self.text(
            "SELECT n.id FROM agent_session_requests o JOIN agent_session_requests n
             ON n.idempotency_key=o.idempotency_key||':retry:'||(o.attempt_count+1) WHERE o.id=$1",
            id,
        )
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn one_pass_starts_all_it_can_oldest_first_and_the_rest_say_they_wait() {
    let l = Limits::new("caps");
    l.say("hold");
    let mut worker = l.worker();
    worker.pool = crate::pool::Pool::new(&[crate::Program::Claude], Some("2"));
    let newest = l.add("bot", "c", 4);
    let oldest = l.add("bot", "a", 1);
    // The same folder as the oldest: it waits, and does not hold up the next one.
    let same = l.add("bot", "a", 2);
    let other = l.add("bot2", "b", 3);

    l.tick(&mut worker);
    assert_eq!(l.status(&oldest), "running");
    assert_eq!(l.status(&other), "running");
    assert_eq!(l.status(&same), "pending");
    assert_eq!(l.status(&newest), "pending");
    let waiting = l.text(
        "SELECT server_session_id FROM agent_session_requests WHERE id=$1",
        &newest,
    );
    let server = |id: &str| -> String {
        l.h.ws()
            .query_one("SELECT state FROM agent_sessions WHERE id=$1", &[&id])
            .unwrap()
            .get(0)
    };
    assert_eq!(server(&waiting), "queued");
    // Looking again says it no second time.
    l.tick(&mut worker);
    let reports: i64 =
        l.h.local()
            .query_one(
                "SELECT count(*) FROM sessions WHERE request_id=$1",
                &[&newest],
            )
            .unwrap()
            .get(0);
    assert_eq!(reports, 0);

    l.release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&newest) == "completed" && l.status(&same) == "completed"
    });
    // It ran as the session the server was told of.
    assert_eq!(server(&waiting), "ended");
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_account_in_trouble_holds_its_runs_until_one_probe_goes_well() {
    let l = Limits::new("pause");
    let mut worker = l.worker();
    l.say("API error: rate limit reached");
    let first = l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let retry = l.retry_of(&first);
    let sibling = l.add("bot2", "b", 2);
    l.tick(&mut worker);
    assert_eq!(l.status(&sibling), "pending");

    // The wait is over: one run goes to try, the other stays.
    l.say("hold");
    l.pass_time(31);
    l.tick(&mut worker);
    let running = [&retry, &sibling].map(|id| l.status(id));
    assert_eq!(running.iter().filter(|s| *s == "running").count(), 1);
    assert_eq!(running.iter().filter(|s| *s == "pending").count(), 1);

    l.release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&retry) == "completed" && l.status(&sibling) == "completed"
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_restarted_runner_has_no_pauses() {
    let l = Limits::new("pause_restart");
    let mut worker = l.worker();
    l.say("API error: rate limit reached");
    l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    worker.shutdown().unwrap();

    l.say("ok");
    let mut worker = l.worker();
    let sibling = l.add("bot2", "b", 2);
    l.tick(&mut worker);
    assert_ne!(l.status(&sibling), "pending");
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_same_error_twice_is_given_up_with_a_short_reason() {
    let l = Limits::new("give_up");
    let mut worker = l.worker();
    let long = "é".repeat(130);
    l.say(&long);
    let first = l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let retry = l.retry_of(&first);
    l.pass_time(31);
    l.tick(&mut worker);
    l.settle(&mut worker);
    assert_eq!(l.status(&retry), "failed");
    assert_eq!(l.retry_of(&retry), "");
    // Local request keeps the uncut text; server report cuts at 120 characters plus ellipsis.
    let local_err = l.text(
        "SELECT error_message FROM agent_session_requests WHERE id=$1",
        &retry,
    );
    assert_eq!(local_err, long);
    let srv_id = l.text(
        "SELECT server_session_id FROM agent_session_requests WHERE id=$1",
        &retry,
    );
    let server_reason: String =
        l.h.ws()
            .query_one(
                "SELECT failure_reason FROM agent_sessions WHERE id=$1",
                &[&srv_id],
            )
            .unwrap()
            .get(0);
    assert_eq!(server_reason, format!("{}…", "é".repeat(120)));
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_run_no_program_can_take_fails_at_once_and_says_why() {
    let l = Limits::new("refused");
    let mut worker = l.worker();
    l.h.local()
        .execute(
            "UPDATE agent_run_config SET model_provider='openai' WHERE agent_user_id='bot'",
            &[],
        )
        .unwrap();
    let id = l.add("bot", "a", 1);
    l.tick(&mut worker);
    assert_eq!(l.status(&id), "failed");
    assert_eq!(l.retry_of(&id), "");
    assert_eq!(
        l.text(
            "SELECT session_id FROM agent_session_requests WHERE id=$1",
            &id
        ),
        ""
    );
    let row =
        l.h.ws()
            .query_one(
                "SELECT state, outcome, failure_reason FROM agent_sessions",
                &[],
            )
            .unwrap();
    assert_eq!(row.get::<_, &str>(0), "ended");
    assert_eq!(row.get::<_, &str>(1), "failed");
    assert!(
        row.get::<_, &str>(2)
            .contains("supports the required model providers (openai)")
    );
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_turn_that_ended_before_the_stop_keeps_its_result() {
    let l = Limits::new("ended_before_stop");
    let mut worker = l.worker();
    let id = l.add("bot", "a", 1);
    l.tick(&mut worker);
    wait_until(Duration::from_secs(5), || {
        worker.active.iter().all(|a| a.turn.is_finished())
    });
    worker.shutdown().unwrap();
    assert_eq!(l.status(&id), "completed");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn pauses_for_account_network_provider_agent_and_unpinned_through_worker() {
    let l = Limits::new("pause_scopes");
    let mut worker = l.worker();

    // 1. Account sign-in trouble on claude-code holds bot2 (claude-code), NOT bot3 (codex).
    //    Failing the probe again escalates backoff to 120s.
    l.say("Not logged in · Please run /login");
    let r1 = l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let r1_retry = l.retry_of(&r1);
    let claude_sib = l.add("bot2", "b", 2);
    l.say("ok");
    let codex_run = l.add("bot3", "c", 3);
    l.tick(&mut worker);
    assert_eq!(l.status(&claude_sib), "pending");
    assert_eq!(l.status(&codex_run), "running");
    l.settle(&mut worker);
    assert_eq!(l.status(&codex_run), "completed");
    assert_eq!(l.status(&claude_sib), "pending");

    // After 30s, the oldest waiting run (claude_sib) probes and fails again -> backoff escalates.
    // Let r1_retry (attempt 1) be the probe by making claude_sib newer than r1_retry.
    l.h.local()
        .execute(
            "UPDATE agent_session_requests SET created_at='2099-01-01T00:00:00.000Z' WHERE id=$1",
            &[&claude_sib],
        )
        .unwrap();
    l.say("Not logged in · Please run /login");
    l.pass_time(30);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let r1_retry2 = l.retry_of(&r1_retry);
    assert_ne!(r1_retry2, "");
    // At +60s (less than 120s), still paused!
    l.say("ok");
    l.pass_time(60);
    l.tick(&mut worker);
    assert_eq!(l.status(&claude_sib), "pending");
    assert_eq!(l.status(&r1_retry2), "pending");
    // At +60s more (120s total), probe succeeds and lifts the pause for the sibling.
    l.pass_time(60);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&r1_retry2) == "completed" && l.status(&claude_sib) == "completed"
    });

    // 2. network:runner pauses ALL programs (both claude-code and codex).
    l.say("connect ECONNREFUSED 127.0.0.1:3001");
    let net1 = l.add("bot", "a", 10);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let net_retry = l.retry_of(&net1);
    let net_codex = l.add("bot3", "c", 11);
    l.say("ok");
    l.tick(&mut worker);
    assert_eq!(l.status(&net_codex), "pending");
    l.pass_time(30);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&net_retry) == "completed" && l.status(&net_codex) == "completed"
    });

    // 3. network:provider:codex pauses codex sibling (bot4), NOT claude-code (bot).
    l.say("failed to connect to Responses WebSocket");
    let prov1 = l.add("bot3", "c", 20);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let prov_retry = l.retry_of(&prov1);
    let codex_sib = l.add("bot4", "d", 21);
    let claude_ok = l.add("bot", "a", 22);
    l.say("ok");
    l.tick(&mut worker);
    assert_eq!(l.status(&codex_sib), "pending");
    assert_eq!(l.status(&claude_ok), "running");
    l.settle(&mut worker);
    assert_eq!(l.status(&claude_ok), "completed");
    l.pass_time(30);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&prov_retry) == "completed" && l.status(&codex_sib) == "completed"
    });

    // 4. agent:bot pause lasts 1 hour, holds bot's sibling, NOT bot2.
    l.say("The 'bad' model is not supported when using Codex");
    let ag1 = l.add("bot", "a", 30);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let ag_retry = l.retry_of(&ag1);
    let ag_sib = l.add("bot", "b", 31);
    let other_agent = l.add("bot2", "e", 32);
    l.say("ok");
    l.tick(&mut worker);
    assert_eq!(l.status(&ag_sib), "pending");
    assert_eq!(l.status(&other_agent), "running");
    l.settle(&mut worker);
    assert_eq!(l.status(&other_agent), "completed");
    // Still paused at 3599s, opens at 3600s.
    l.pass_time(3599);
    l.tick(&mut worker);
    assert_eq!(l.status(&ag_sib), "pending");
    l.pass_time(1);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&ag_retry) == "completed" && l.status(&ag_sib) == "completed"
    });

    // 5. Unpinned agent (harness_type IS NULL): failing on claude-code pauses account:claude-code
    //    (holding pinned bot2), while unpinned bot itself checks account:unknown (same as old).
    l.h.local()
        .execute(
            "UPDATE agent_run_config SET harness_type=NULL WHERE agent_user_id='bot'",
            &[],
        )
        .unwrap();
    l.say("API error: rate limit reached");
    let unpinned = l.add("bot", "a", 40);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let pinned_sib = l.add("bot2", "b", 41);
    let unpinned_next = l.add("bot", "f", 42);
    l.say("ok");
    l.tick(&mut worker);
    assert_eq!(l.status(&pinned_sib), "pending");
    assert_eq!(l.status(&unpinned_next), "running");
    l.settle(&mut worker);
    assert_eq!(l.status(&unpinned_next), "completed");
    assert_eq!(l.status(&pinned_sib), "pending");
    // Clear retry row from unpinned so shutdown is clean.
    let _ = unpinned;
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn probe_stopped_refused_or_not_returned_behaves_like_old_app() {
    let l = Limits::new("pause_probe_outcomes");
    let mut worker = l.worker();

    // Pause account:claude-code.
    l.say("API error: rate limit reached");
    let first = l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let retry = l.retry_of(&first);

    // A. Probe refused before start (deactivated agent) releases probe, keeps scope paused.
    let mut db = l.h.local();
    let bad_probe = queue::enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"d","taskId":"d","defaultAgentId":"bot",
            "streamId":"task:d","sourceCorrelation":{"taskId":"d"},
            "agentConfig":{"kind":"ai","status":"retired"}
        }),
        "bad-probe",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let sib = l.add("bot2", "b", 2);
    l.say("hold");
    l.pass_time(30);
    l.tick(&mut worker);
    assert_eq!(l.status(&bad_probe), "failed");
    // Probe was released, so ONE of retry/sib was immediately allowed to probe while the other waits.
    let running = [&retry, &sib].map(|id| l.status(id));
    assert_eq!(running.iter().filter(|s| *s == "running").count(), 1);
    assert_eq!(running.iter().filter(|s| *s == "pending").count(), 1);

    // B. Probe stopped by a person lifts the pause -> sibling runs!
    let probe_id = if l.status(&retry) == "running" {
        retry.clone()
    } else {
        sib.clone()
    };
    let probe_srv = l.text(
        "SELECT coalesce(nullif(server_session_id,''), session_id) FROM agent_session_requests WHERE id=$1",
        &probe_id,
    );
    let probe_agent = l.text(
        "SELECT agent_id FROM agent_session_requests WHERE id=$1",
        &probe_id,
    );
    crate::sessions::stop(
        &mut db,
        &probe_agent,
        &probe_srv,
        "2026-01-01T00:01:00.000Z",
    )
    .unwrap();
    l.say("ok");
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&probe_id) == "cancelled"
    });
    let other_id = if probe_id == retry { &sib } else { &retry };
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(other_id) == "completed"
    });

    // C. Probe ends as not_returned -> probe released, scope STAYS paused, another run can probe.
    l.say("API error: rate limit reached");
    let p2 = l.add("bot", "a", 10);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let p2_retry = l.retry_of(&p2);
    let sib2 = l.add("bot2", "b", 11);
    let sib3 = l.add("bot2", "c", 12);
    l.say("not_returned");
    l.pass_time(30);
    l.tick(&mut worker);
    // One ran as probe (sib2), the others waited.
    assert_eq!(worker.active.len(), 1);
    wait_until(Duration::from_secs(5), || {
        worker.active[0].turn.is_finished()
    });
    // Set next runs to hold before collecting sib2's not_returned result.
    l.say("hold");
    l.release.store(false, Ordering::SeqCst);
    l.tick(&mut worker);
    // Scope is STILL paused (wait already expired), probe was released -> next drain lets
    // exactly ONE probe run, while the remaining sibling still waits!
    assert_eq!(worker.active.len(), 1);
    let waiting_count = [&p2_retry, &sib3]
        .iter()
        .filter(|id| l.status(id) == "pending")
        .count();
    assert_eq!(waiting_count, 1);
    l.release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(5), || {
        l.tick(&mut worker);
        l.status(&p2_retry) == "completed" && l.status(&sib3) == "completed"
    });
    let _ = sib2;
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn failures_retry_table_and_token_usage_on_failed_runs() {
    let l = Limits::new("retry_tokens");
    let mut worker = l.worker();

    // 1. Context too large: 0 retries, fails at once, reports tokens onto task.
    l.set_usage(Some(json!({"input": 100, "output": 20})));
    l.say("prompt is too long: context_length_exceeded");
    let ctx = l.add("bot", "a", 1);
    l.tick(&mut worker);
    l.settle(&mut worker);
    assert_eq!(l.status(&ctx), "failed");
    assert_eq!(l.retry_of(&ctx), "");
    let tokens_a: String =
        l.h.ws()
            .query_one("SELECT tokens_actual_json FROM tasks WHERE id='a'", &[])
            .unwrap()
            .get(0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&tokens_a).unwrap(),
        json!({"input": 100, "output": 20})
    );

    // 2. not_returned: retries once after 30s, gives up on attempt 1 with exact message,
    //    local error_message is NULL, tokens accumulate across both attempts.
    l.set_usage(Some(json!({"input": 50, "output": 10})));
    l.say("not_returned");
    let nr0 = l.add("bot", "b", 2);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let nr1 = l.retry_of(&nr0);
    assert_ne!(nr1, "");
    l.pass_time(30);
    l.tick(&mut worker);
    l.settle(&mut worker);
    assert_eq!(l.status(&nr1), "failed");
    assert_eq!(l.retry_of(&nr1), "");
    assert_eq!(
        l.text(
            "SELECT error_message FROM agent_session_requests WHERE id=$1",
            &nr1
        ),
        ""
    );
    let nr_srv = l.text(
        "SELECT server_session_id FROM agent_session_requests WHERE id=$1",
        &nr1,
    );
    let nr_reason: String =
        l.h.ws()
            .query_one(
                "SELECT failure_reason FROM agent_sessions WHERE id=$1",
                &[&nr_srv],
            )
            .unwrap()
            .get(0);
    assert_eq!(nr_reason, "It ran but did not finish. I stopped retrying.");
    let tokens_b: String =
        l.h.ws()
            .query_one("SELECT tokens_actual_json FROM tasks WHERE id='b'", &[])
            .unwrap()
            .get(0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&tokens_b).unwrap(),
        json!({"input": 100, "output": 20})
    );

    // 3. Different server 500 errors: 3 tries total (attempt 0 -> 1 -> 2 give up),
    //    tokens accumulate from all 3 failed attempts.
    l.set_usage(Some(json!({"input": 10, "output": 5})));
    l.say("server error 500 attempt 0");
    let e0 = l.add("bot", "c", 3);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let e1 = l.retry_of(&e0);
    assert_ne!(e1, "");
    l.say("server error 500 attempt 1");
    l.pass_time(30);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let e2 = l.retry_of(&e1);
    assert_ne!(e2, "");
    l.say("server error 500 attempt 2");
    l.pass_time(120);
    l.tick(&mut worker);
    l.settle(&mut worker);
    assert_eq!(l.status(&e2), "failed");
    assert_eq!(l.retry_of(&e2), "");
    let tokens_c: String =
        l.h.ws()
            .query_one("SELECT tokens_actual_json FROM tasks WHERE id='c'", &[])
            .unwrap()
            .get(0);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&tokens_c).unwrap(),
        json!({"input": 30, "output": 15})
    );

    // 4. Empty error message: does NOT trigger same-error-twice (retries 3 times),
    //    server failure_reason is "unknown reason".
    l.set_usage(None);
    l.say("");
    let m0 = l.add("bot", "d", 4);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let m1 = l.retry_of(&m0);
    assert_ne!(m1, "");
    l.pass_time(30);
    l.tick(&mut worker);
    l.settle(&mut worker);
    let m2 = l.retry_of(&m1);
    assert_ne!(m2, "");
    l.pass_time(120);
    l.tick(&mut worker);
    l.settle(&mut worker);
    assert_eq!(l.status(&m2), "failed");
    assert_eq!(l.retry_of(&m2), "");
    let m_srv = l.text(
        "SELECT server_session_id FROM agent_session_requests WHERE id=$1",
        &m2,
    );
    let m_reason: String =
        l.h.ws()
            .query_one(
                "SELECT failure_reason FROM agent_sessions WHERE id=$1",
                &[&m_srv],
            )
            .unwrap()
            .get(0);
    assert_eq!(m_reason, "unknown reason");

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn all_pre_start_refusals_match_old_app() {
    let l = Limits::new("refusals_all");
    let mut worker = l.worker();
    let mut db = l.h.local();

    // 1. Deactivated agent -> failed, TargetAgentNotRunnableError, session_id NULL, server ended/failed.
    let deact = queue::enqueue(
        &mut db,
        &json!({
            "sourceKind":"task","sourceId":"a","taskId":"a","defaultAgentId":"bot",
            "streamId":"task:a","sourceCorrelation":{"taskId":"a"},
            "agentConfig":{"kind":"ai","status":"retired"}
        }),
        "ref-deact",
        "2026-01-01T00:00:01.000Z",
    )
    .unwrap();

    // 2. Unwritable space -> failed, Error, session_id NULL, server ended/failed.
    let blocker = l.h.spaces.path().join("blocker-file");
    std::fs::write(&blocker, "x").unwrap();
    db.execute(
        "UPDATE agent_run_config SET space_path=$1 WHERE agent_user_id='bot2'",
        &[&blocker.to_str().unwrap()],
    )
    .unwrap();
    let bad_space = l.add("bot2", "b", 2);

    // 3. No available harness (unpinned, empty pool) -> failed, NoAvailableHarnessError.
    db.execute(
        "UPDATE agent_run_config SET harness_type=NULL WHERE agent_user_id='bot3'",
        &[],
    )
    .unwrap();
    let no_avail = l.add("bot3", "c", 3);

    // 4. Missing key (agent moved away) -> cancelled, no server session.
    db.execute(
        "UPDATE agent_runner_keys SET moved_away=1 WHERE agent_id='bot4'",
        &[],
    )
    .unwrap();
    let no_key = l.add("bot4", "d", 4);

    worker.pool = crate::pool::Pool::new(&[], None);
    l.tick(&mut worker);

    for (id, code, needle) in [
        (
            &deact,
            "TargetAgentNotRunnableError",
            "not a runnable AI agent",
        ),
        (&bad_space, "Error", "os error"),
        (
            &no_avail,
            "NoAvailableHarnessError",
            "no harness adapters are registered",
        ),
    ] {
        assert_eq!(l.status(id), "failed");
        assert_eq!(
            l.text(
                "SELECT error_code FROM agent_session_requests WHERE id=$1",
                id
            ),
            code
        );
        assert_eq!(
            l.text(
                "SELECT session_id FROM agent_session_requests WHERE id=$1",
                id
            ),
            ""
        );
        let srv = l.text(
            "SELECT server_session_id FROM agent_session_requests WHERE id=$1",
            id,
        );
        let row =
            l.h.ws()
                .query_one(
                    "SELECT state, outcome, failure_reason FROM agent_sessions WHERE id=$1",
                    &[&srv],
                )
                .unwrap();
        assert_eq!(row.get::<_, &str>(0), "ended");
        assert_eq!(row.get::<_, &str>(1), "failed");
        assert!(row.get::<_, &str>(2).contains(needle));
    }

    assert_eq!(l.status(&no_key), "cancelled");
    assert_eq!(
        l.h.ws()
            .query_one(
                "SELECT count(*) FROM agent_sessions WHERE agent_id='bot4'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn failed_report_sweep_recovers_and_idle_seconds_tracks_due_work() {
    let l = Limits::new("k13_worker");
    let mut worker = l.worker();
    let mut db = l.h.local();

    // Idle with nothing pending -> sleeps full 30s.
    assert_eq!(worker.idle_seconds().unwrap(), 30);

    // Queue a report and point flush at a server returning 503 so delivery fails.
    hyperidle_storage::reports::persist_pending_report(
        &mut db,
        "rep-retry-sess",
        "bot",
        r#"{"state":"running","taskId":"a"}"#,
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let bad_addr = listener.local_addr().unwrap();
    let bad_server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let body = r#"{"error":"Unavailable"}"#;
        let resp = format!(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
    });
    let saved_addr = worker.addr.clone();
    worker.addr = bad_addr.into();
    worker.flush().unwrap();
    bad_server.join().unwrap();
    worker.addr = saved_addr;

    let queued = hyperidle_storage::reports::load_pending_reports(&mut db).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].attempt_count, 1);
    // idle_seconds schedules wakeup for the retry backoff (~5s, well under 30s).
    let wait = worker.idle_seconds().unwrap();
    assert!(
        (1..=10).contains(&wait),
        "expected retry wait <=10s, got {wait}"
    );

    // Make the report due: next tick retries and delivers it to the real server.
    db.execute(
        "UPDATE pending_session_reports SET next_retry_at='2020-01-01T00:00:00.000Z'",
        &[],
    )
    .unwrap();
    assert_eq!(worker.idle_seconds().unwrap(), 1);
    l.tick(&mut worker);
    assert!(
        hyperidle_storage::reports::load_pending_reports(&mut db)
            .unwrap()
            .is_empty()
    );
    let state: String =
        l.h.ws()
            .query_one(
                "SELECT state FROM agent_sessions WHERE id='rep-retry-sess'",
                &[],
            )
            .unwrap()
            .get(0);
    assert_eq!(state, "running");

    // While a turn is active, idle_seconds is always 1s.
    l.say("hold");
    l.add("bot", "a", 1);
    l.tick(&mut worker);
    assert_eq!(worker.idle_seconds().unwrap(), 1);
    l.release.store(true, Ordering::SeqCst);
    l.settle(&mut worker);
    worker.shutdown().unwrap();
}
