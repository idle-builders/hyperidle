use crate::support;
use hyperidle_runner::worker::Worker;
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use std::sync::Arc;
use std::time::{Duration, Instant};
#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Claude Code"]
fn claude() {
    resume_filed_question("claude-code");
}
#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Codex"]
fn codex() {
    resume_filed_question("codex");
}
fn until(worker: &mut Worker, mut seen: impl FnMut() -> bool) {
    let start = Instant::now();
    loop {
        worker.tick().unwrap();
        if seen() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(100));
        std::thread::sleep(Duration::from_millis(300));
    }
}
fn resume_filed_question(program: &str) {
    assert!(std::env::var_os("CI").is_none());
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
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES ('th','team','t','bot','["bot","person"]','2025','2025');
 INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at,notes) VALUES('a','t','Proof','bot','accepted','th','2025','2025','hello');
 INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('i','bot','task_run','request','a','2025');
 INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('person','Person','human','member','active','2025',encode(sha256('person-key'),'hex'));
 UPDATE tasks SET description='First call only hyperidle send_message with threadId th and questionnaire {title: Choice, question: Which?, options: [A,B]}. Then stop. When you get the answer, use hyperidle edit_task id a with appendNote equal to RESUMED followed by the selected option, and state done. Never access files or run shell commands.';"#).unwrap();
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
    let spaces = hyperidle_domain::temp::TempDir::new().unwrap();
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,harness_type) VALUES('bot',$1)",
        &[&program],
    )
    .unwrap();
    // It asks and waits; the runner stops under it.
    let mut worker = Worker::open(&local, addr, "person-key", spaces.path()).unwrap();
    until(&mut worker, || {
        db.query_opt(
            "SELECT FROM review_sessions r JOIN sessions s ON s.id=r.session_id
             WHERE s.harness_session_id IS NOT NULL",
            &[],
        )
        .unwrap()
        .is_some()
    });
    worker.shutdown().unwrap();
    let q: String = db
        .query_one("SELECT review_message_id FROM review_sessions", &[])
        .unwrap()
        .get(0);
    let input = serde_json::json!({"threadId":"th","answer":{"resolvesMessageId":q,"option":"B"}});
    let response = ureq::post(format!("http://{addr}/api/actions/send_message"))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(input.to_string().as_str())
        .unwrap();
    assert_eq!(response.status(), 200);
    // The answer resumes the same program session.
    let mut worker = Worker::open(&local, addr, "person-key", spaces.path()).unwrap();
    until(&mut worker, || {
        ws.query_one(
            "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0)
            == 1
    });
    worker.shutdown().unwrap();
    let notes: String = ws
        .query_one("SELECT notes FROM tasks WHERE id='a'", &[])
        .unwrap()
        .get(0);
    assert!(notes.contains("RESUMED") && notes.contains("B"));
    assert_eq!(
        db.query_one(
            "SELECT count(distinct harness_session_id) FROM sessions",
            &[]
        )
        .unwrap()
        .get::<_, i64>(0),
        1
    );
    assert_eq!(db.query_one("SELECT count(*) FROM agent_session_requests WHERE source_kind='review_resume' AND status='completed'",&[]).unwrap().get::<_,i64>(0),1);
}
