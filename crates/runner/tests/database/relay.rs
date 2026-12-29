use crate::support;
use hyperidle_runner::inbox::pickup;
use hyperidle_runner::queue;
use hyperidle_runner::sessions::{ResultOfTurn, admit, settle};
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

const NOW: &str = "2026-01-01T00:00:00.000Z";
const LATER: &str = "2026-01-01T01:00:00.000Z";

struct Harness {
    _temp: support::Databases,
    _rt: tokio::runtime::Runtime,
    db: Client,
    ws: Client,
    addr: SocketAddr,
}

impl Harness {
    fn new() -> Self {
        let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let mut temp = support::Databases {
            admin: Client::connect(&url, NoTls).unwrap(),
            names: vec![],
        };
        let remote = temp.prepare(&url, "ws", Store::LocalWorkspace, "db");
        let local = temp.prepare(&url, "local", Store::Runner, "runner-db");
        let mut db = Client::connect(&local, NoTls).unwrap();
        persist_agent_runner_key(&mut db, "bot", "secret", NOW).unwrap();
        let mut ws = Client::connect(&remote, NoTls).unwrap();
        ws.batch_execute(
            r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
 ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex')),
 ('other','Other','ai','agent','active','2025',encode(sha256('other-secret'),'hex')),
 ('person','Person','human','member','active','2025',encode(sha256('person-key'),'hex'));
 INSERT INTO teams(id,name,created_at) VALUES ('t','Test','2025'), ('t2','OtherTeam','2025');
 INSERT INTO user_teams(user_id,team_id) VALUES ('bot','t'), ('other','t'), ('other','t2'), ('person','t'), ('person','t2');
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
 VALUES ('th','team','t','bot','["bot","person"]','2025','2025');"#,
        )
        .unwrap();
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
        Self {
            _temp: temp,
            _rt: rt,
            db,
            ws,
            addr,
        }
    }

    fn send(&mut self, key: &str, thread: &str, mut body: Value) -> String {
        body["threadId"] = json!(thread);
        let mut reply = ureq::post(format!("http://{}/api/actions/send_message", self.addr))
            .header("X-API-Key", key)
            .header("Content-Type", "application/json")
            .send(body.to_string().as_str())
            .unwrap();
        let text = reply.body_mut().read_to_string().unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["ok"], true, "send_message failed: {text}");
        v["data"]["message"]["id"].as_str().unwrap().to_owned()
    }

    fn unread_count(&mut self, user: &str) -> i64 {
        self.ws
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id=$1 AND read_at IS NULL",
                &[&user],
            )
            .unwrap()
            .get(0)
    }

    fn request_count(&mut self, agent: &str) -> i64 {
        self.db
            .query_one(
                "SELECT count(*) FROM agent_session_requests WHERE agent_id=$1",
                &[&agent],
            )
            .unwrap()
            .get(0)
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn conversation_receipts() {
    let mut h = Harness::new();
    let message = h.send("person-key", "th", json!({"text":"first turn"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row = h
        .db
        .query_one(
            "SELECT source_id,payload_json FROM agent_session_requests WHERE stream_id='thread:th' AND status='pending'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), message);
    let v: Value = serde_json::from_str(row.get(1)).unwrap();
    assert!(v["transcript"].to_string().contains("first turn"));
    let lease = queue::claim(&mut h.db, "worker", NOW, 15000, &[], &[])
        .unwrap()
        .unwrap();
    let local_id = admit(&mut h.db, &lease, "default", "folder", NOW)
        .unwrap()
        .unwrap();
    let q = h.send(
        "secret",
        "th",
        json!({"questionnaire":{"title":"Ready?","question":"What now?","options":["Yes","No"]}}),
    );
    h.db.execute(
        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES('r',$1,$2,'2025')",
        &[&q, &local_id],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"answer":{"resolvesMessageId":q,"option":"Yes"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        0
    );
    settle(
        &mut h.db,
        &lease.id,
        &local_id,
        ResultOfTurn::Completed {
            program_id: "provider",
            tokens: None,
        },
        None,
        NOW,
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let body: String = h
        .db
        .query_one(
            "SELECT payload_json FROM agent_session_requests WHERE status='pending' AND source_kind='review_resume'",
            &[],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["resume"]["harnessSessionId"], "provider");
    assert_eq!(v["resume"]["answer"]["option"], "Yes");
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        0
    );
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();
    let hidden = h.send(
        "person-key",
        "th",
        json!({"text":"arrived before redaction"}),
    );
    h.ws.execute(
        "UPDATE messages SET redacted_at='2026' WHERE id=$1",
        &[&hidden],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.request_count("bot"), 3);
    let body: String =
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE source_id=$1",
            &[&hidden],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(
        v["resume"]["answer"]["text"]
            .as_str()
            .unwrap()
            .ends_with("wrote in the conversation: arrived before redaction")
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn message_edits_redaction_and_withdrawn_review() {
    let mut h = Harness::new();
    // Seed a done resumable session in th so plain messages resume with the words they arrived with.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
         VALUES('s-prev','bot','default','2025','done','assistant',$1,'prov-1','/snap/1')",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();

    // Edit plain message before pickup: resumed answer carries the words it arrived with (old app parity).
    let m1 = h.send("person-key", "th", json!({"text":"arrived wording"}));
    h.send(
        "person-key",
        "th",
        json!({"messageId": m1, "text": "edited wording"}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let body: String =
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE source_id=$1",
            &[&m1],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["resume"]["harnessSessionId"], "prov-1");
    assert!(
        v["resume"]["answer"]["text"]
            .as_str()
            .unwrap()
            .contains("arrived wording")
    );
    assert!(!body.contains("edited wording"));
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // A message that arrives as an app is heard as the text it arrived with.
    let m2 = h.send(
        "person-key",
        "th",
        json!({"text":"<p>app-html</p>", "format": "html"}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let body: String =
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE source_id=$1",
            &[&m2],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["resume"]["harnessSessionId"], "prov-1");
    assert!(
        v["resume"]["answer"]["text"]
            .as_str()
            .unwrap()
            .ends_with("wrote in the conversation: <p>app-html</p>")
    );
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // A verdict on a review redacted before pickup still queues from row.change.after (old app parity).
    let r = h.send(
        "secret",
        "th",
        json!({"review":{"title":"Plan","reasoning":[]}}),
    );
    let v_id = h.send(
        "person-key",
        "th",
        json!({"verdict":{"resolvesMessageId":r,"decision":"approve","note":"ok"}}),
    );
    h.ws.execute(
        "UPDATE messages SET payload='{\"redacted\":true,\"title\":\"secret\"}' WHERE id=$1",
        &[&r],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.request_count("bot"), 3);
    assert_eq!(h.unread_count("bot"), 0);
    let _ = v_id;
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn resume_linkage_and_task_handoff_fallback() {
    let mut h = Harness::new();
    h.ws.batch_execute(
        r#"INSERT INTO tasks(id,team_id,owner_agent_id,title,state,thread_id,notes,done_when,created_at,updated_at)
           VALUES ('T-1','t','bot','Owned task','in_progress','th','Important notes','[{"label":"ok","state":"met","by":"review"}]','2025','2025'),
                  ('T-other-team','t2','bot','Foreign team task','in_progress','th','Foreign notes','[]','2025','2025');"#,
    )
    .unwrap();

    // 1. Empty sandbox_snapshot ("") must NOT resume a conversation message.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,task_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
         VALUES('s-empty-snap','bot','T-1','default','2025-01-02','done','task',$1,'prov-empty','')",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();
    let m1 = h.send("person-key", "th", json!({"text":"check empty sandbox"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row = h
        .db
        .query_one(
            "SELECT source_kind,stream_id,payload_json FROM agent_session_requests WHERE source_id=$1",
            &[&m1],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "assistant");
    assert_eq!(row.get::<_, &str>(1), "thread:th");
    let v: Value = serde_json::from_str(row.get(2)).unwrap();
    assert!(v.get("resume").is_none());
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 2. Valid sandbox_snapshot resumes owned workable task as source_kind='task'.
    h.db.execute(
        "UPDATE sessions SET sandbox_snapshot='/snap/t1' WHERE id='s-empty-snap'",
        &[],
    )
    .unwrap();
    let m2 = h.send("person-key", "th", json!({"text":"keep going"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row = h
        .db
        .query_one(
            "SELECT source_kind,stream_id,task_id,payload_json FROM agent_session_requests WHERE status='pending'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "task");
    assert_eq!(row.get::<_, &str>(1), "task:T-1");
    assert_eq!(row.get::<_, Option<&str>>(2), Some("T-1"));
    let v: Value = serde_json::from_str(row.get(3)).unwrap();
    assert_eq!(v["resume"]["harnessSessionId"], "prov-empty");
    // It still says which conversation it was called from.
    assert_eq!(v["callingThreadId"], "th");
    // A resumed task run keeps the folder it has: no context is baked again.
    assert!(v.get("contextBundle").is_none());
    assert!(v.get("transcript").is_none());
    let _ = m2;
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 3. Unresumable linked questionnaire session (crashed, no harness_session_id, task_id='T-1')
    //    falls back to a plain turn in the thread, which carries no task context.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,task_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
         VALUES('s-crashed','bot','T-1','default','2025-01-03','crashed','task',$1,NULL,NULL)",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();
    let q = h.send(
        "secret",
        "th",
        json!({"questionnaire":{"title":"Which?","question":"A or B?","options":["A","B"]}}),
    );
    h.db.execute(
        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES('rs-q',$1,'s-crashed','2025')",
        &[&q],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"answer":{"resolvesMessageId":q,"option":"A"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row =
        h.db.query_one(
            "SELECT source_kind,payload_json FROM agent_session_requests WHERE status='pending'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "assistant");
    let v: Value = serde_json::from_str(row.get(1)).unwrap();
    assert!(v.get("contextBundle").is_none());
    assert!(v["transcript"].to_string().contains("They picked"));
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 4. A review resume carries the answer alone: no team and no task context.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,task_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
         VALUES('s-foreign','bot','T-other-team','default','2025-01-04','done','task',$1,'prov-foreign',NULL)",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();
    let q_foreign = h.send(
        "secret",
        "th",
        json!({"questionnaire":{"title":"Foreign?","question":"Proceed?","options":["Yes"]}}),
    );
    h.db.execute(
        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES('rs-f',$1,'s-foreign','2025')",
        &[&q_foreign],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"answer":{"resolvesMessageId":q_foreign,"option":"Yes"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row =
        h.db.query_one(
            "SELECT team_id,payload_json FROM agent_session_requests WHERE status='pending'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, Option<&str>>(0), None);
    let v: Value = serde_json::from_str(row.get(1)).unwrap();
    assert!(v.get("contextBundle").is_none());
    assert!(v.get("transcript").is_none());
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 5. After task handoff to 'other', bot's message falls back to fresh assistant with shareRepoOf
    //    and NO resume; an approved review with no resumable session closes the task when in_progress
    //    and all doneWhen lines are met (matching old inbox-work.ts, which does not check ownerAgentId)
    //    and carries no task contextBundle.
    h.ws.execute(
        "UPDATE tasks SET owner_agent_id='other' WHERE id='T-1'",
        &[],
    )
    .unwrap();
    let m3 = h.send("person-key", "th", json!({"text":"after handoff"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let row = h
        .db
        .query_one(
            "SELECT source_kind,stream_id,payload_json FROM agent_session_requests WHERE source_id=$1",
            &[&m3],
        )
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), "assistant");
    assert_eq!(row.get::<_, &str>(1), "thread:th");
    let v: Value = serde_json::from_str(row.get(2)).unwrap();
    assert!(v.get("resume").is_none());
    assert!(v.get("contextBundle").is_none());
    assert_eq!(v["shareRepoOf"], json!({"taskId":"T-1","agentId":"other"}));
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    let r_handoff = h.send(
        "secret",
        "th",
        json!({"review":{"title":"Old owner review","reasoning":[],"taskId":"T-1"}}),
    );
    h.send(
        "person-key",
        "th",
        json!({"verdict":{"resolvesMessageId":r_handoff,"decision":"approve"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let state: String =
        h.ws.query_one("SELECT state FROM tasks WHERE id='T-1'", &[])
            .unwrap()
            .get(0);
    assert_eq!(state, "done");
    let body: String =
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE status='pending'",
            &[],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v.get("contextBundle").is_none());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn busy_holds_defer_active_backoff_and_collisions() {
    let mut h = Harness::new();
    h.ws.batch_execute(
        r#"INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
           VALUES ('th2','team','t','bot','["bot","person"]','2025','2025');
           INSERT INTO tasks(id,team_id,owner_agent_id,title,state,thread_id,done_when,created_at,updated_at)
           VALUES ('T-close','t','bot','Closable','in_progress','th','[{"label":"ok","state":"met","by":"review"}]','2025','2025');"#,
    )
    .unwrap();

    // 1. Active linked review session WITHOUT callingThreadId in payload_json still defers until settled.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,model_tier,started_at,state,source_kind,source_correlation_json)
         VALUES('s-active-other','bot','default','2025','active','task','{}')",
        &[],
    )
    .unwrap();
    let q = h.send(
        "secret",
        "th",
        json!({"questionnaire":{"title":"Wait?","question":"Hold on?","options":["Yes"]}}),
    );
    h.db.execute(
        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES('rs-act',$1,'s-active-other','2025')",
        &[&q],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"answer":{"resolvesMessageId":q,"option":"Yes"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        0
    );
    assert_eq!(h.request_count("bot"), 0);

    // Once settled with harness_session_id, pickup resumes it cleanly.
    h.db.execute(
        "UPDATE sessions SET state='done',harness_session_id='prov-after-active' WHERE id='s-active-other'",
        &[],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let body: String =
        h.db.query_one(
            "SELECT payload_json FROM agent_session_requests WHERE source_kind='review_resume'",
            &[],
        )
        .unwrap()
        .get(0);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["resume"]["harnessSessionId"], "prov-after-active");
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 2. Pending request on thread:th holds back an approved review_answered BEFORE calling edit_task(done).
    h.db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,created_at,updated_at)
         VALUES('req-pending','assistant','m0','thread:th','bot','conversation','{}','{}','k-pend','pending',$1,$1)",
        &[&NOW],
    )
    .unwrap();
    let r = h.send(
        "secret",
        "th",
        json!({"review":{"title":"Ready to close","reasoning":[],"taskId":"T-close"}}),
    );
    h.send(
        "person-key",
        "th",
        json!({"verdict":{"resolvesMessageId":r,"decision":"approve"}}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        0
    );
    let state: String =
        h.ws.query_one("SELECT state FROM tasks WHERE id='T-close'", &[])
            .unwrap()
            .get(0);
    assert_eq!(
        state, "in_progress",
        "edit_task(done) must not fire while thread:th is busy"
    );

    // 3. Another thread (th2) is NOT blocked while th is busy.
    h.send("person-key", "th2", json!({"text":"parallel thread"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );

    // 4. Putting req-pending into future retry backoff unblocks thread:th!
    h.db.execute(
        "UPDATE agent_session_requests SET retry_after=$1 WHERE id='req-pending'",
        &[&LATER],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let state: String =
        h.ws.query_one("SELECT state FROM tasks WHERE id='T-close'", &[])
            .unwrap()
            .get(0);
    assert_eq!(state, "done");
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 5. Local handoff collision: another agent ('other') live on task:T-handoff holds back bot's task resume,
    //    whereas 'other' live on thread:th does NOT block bot's fresh message on thread:th.
    h.db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,session_id,created_at,updated_at)
         VALUES('req-other-thread','assistant','m-other','thread:th','other','conversation',$2,'{}','k-other-th','running','sess-other-th',$1,$1)",
        &[&NOW, &json!({"callingThreadId":"th"}).to_string()],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"text":"other agent on thread does not block bot"}),
    );
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    h.db.execute(
        "UPDATE agent_session_requests SET status='completed' WHERE agent_id='bot'",
        &[],
    )
    .unwrap();

    h.ws.execute(
        "INSERT INTO tasks(id,team_id,owner_agent_id,title,state,thread_id,done_when,created_at,updated_at)
         VALUES ('T-handoff','t','bot','Handoff','in_progress','th','[]','2025','2025')",
        &[],
    )
    .unwrap();
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,task_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
         VALUES('s-handoff','bot','T-handoff','default','2026','done','task',$1,'prov-h','/snap/h')",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();
    h.db.execute(
        "INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,task_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,created_at,updated_at)
         VALUES('req-other-task','task','T-handoff','task:T-handoff','other','T-handoff','task','{}','{}','k-other','pending',$1,$1)",
        &[&NOW],
    )
    .unwrap();
    h.send("person-key", "th", json!({"text":"resume during handoff"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        0
    );
    // Complete other's task run -> bot can now enqueue its task resume.
    h.db.execute(
        "UPDATE agent_session_requests SET status='completed' WHERE id='req-other-task'",
        &[],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 6. Two unread messages in the same thread in one pickup admit only the first.
    h.send("person-key", "th2", json!({"text":"msg-a"}));
    h.send("person-key", "th2", json!({"text":"msg-b"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.unread_count("bot"), 1);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn ack_replay_and_retry_idempotency() {
    let mut h = Harness::new();

    // 1. Message ack replay while its own request is already RUNNING must ack immediately (not deadlock or duplicate).
    h.send("person-key", "th", json!({"text":"replay while running"}));
    let inbox_id: String =
        h.ws.query_one(
            "SELECT id FROM inbox WHERE user_id='bot' AND read_at IS NULL",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let lease = queue::claim(&mut h.db, "worker", NOW, 15000, &[], &[])
        .unwrap()
        .unwrap();
    let local_id = admit(&mut h.db, &lease, "default", "folder", NOW)
        .unwrap()
        .unwrap();
    // Simulate failed edit_user ack by resetting read_at = NULL.
    h.ws.execute("UPDATE inbox SET read_at=NULL WHERE id=$1", &[&inbox_id])
        .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.unread_count("bot"), 0);
    assert_eq!(h.request_count("bot"), 1);

    // 2. Retry settlement: original request fails, retry row sits in future backoff;
    //    ack-replaying original inbox row does not duplicate, and a new message is NOT blocked.
    settle(
        &mut h.db,
        &lease.id,
        &local_id,
        ResultOfTurn::Retry {
            after: LATER,
            error: "transient",
            remember: false,
            tokens: None,
        },
        None,
        NOW,
    )
    .unwrap();
    h.ws.execute("UPDATE inbox SET read_at=NULL WHERE id=$1", &[&inbox_id])
        .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.request_count("bot"), 2); // original failed + retry pending

    h.send("person-key", "th", json!({"text":"after retry backoff"}));
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.request_count("bot"), 3);
    h.db.execute("UPDATE agent_session_requests SET status='completed'", &[])
        .unwrap();

    // 3. review_answered ack replay: even if review_sessions link is removed after review-verdict:{r}
    //    was already enqueued (and while it is running), replay acks without enqueueing a fallback turn.
    h.db.execute(
        "INSERT INTO sessions(id,agent_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id)
         VALUES('s-rev','bot','default','2025','done','assistant',$1,'prov-rev')",
        &[&json!({"threadId":"th"}).to_string()],
    )
    .unwrap();
    let q = h.send(
        "secret",
        "th",
        json!({"questionnaire":{"title":"Replay?","question":"Once?","options":["Yes"]}}),
    );
    h.db.execute(
        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES('rs-rep',$1,'s-rev','2025')",
        &[&q],
    )
    .unwrap();
    h.send(
        "person-key",
        "th",
        json!({"answer":{"resolvesMessageId":q,"option":"Yes"}}),
    );
    let rev_inbox_id: String =
        h.ws.query_one(
            "SELECT id FROM inbox WHERE user_id='bot' AND read_at IS NULL",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    let lease2 = queue::claim(&mut h.db, "worker", NOW, 15000, &[], &[])
        .unwrap()
        .unwrap();
    let _local2 = admit(&mut h.db, &lease2, "default", "folder", NOW)
        .unwrap()
        .unwrap();
    // Remove review_sessions link and reset inbox read_at to simulate failed ack + changed prior lookup.
    h.db.execute("DELETE FROM review_sessions WHERE id='rs-rep'", &[])
        .unwrap();
    h.ws.execute(
        "UPDATE inbox SET read_at=NULL WHERE id=$1",
        &[&rev_inbox_id],
    )
    .unwrap();
    assert_eq!(
        pickup(&mut h.db, h.addr, "bot", NOW, &mut Default::default()).unwrap(),
        1
    );
    assert_eq!(h.unread_count("bot"), 0);
    assert_eq!(h.request_count("bot"), 4);
}
