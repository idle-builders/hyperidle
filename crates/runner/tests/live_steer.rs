//! Waiting, steering and returning work with this Mac's real Claude Code and Codex.
mod support;
use hyperidle_runner::worker::Worker;
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Live {
    _temp: support::Databases,
    _rt: tokio::runtime::Runtime,
    _spaces: tempfile::TempDir,
    worker: Worker,
    db: Client,
    ws: Client,
    addr: SocketAddr,
}

impl Live {
    fn new(name: &str, program: &str) -> Self {
        assert!(std::env::var_os("CI").is_none());
        let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let mut temp = support::Databases {
            admin: Client::connect(&url, NoTls).unwrap(),
            names: vec![],
        };
        let remote = temp.prepare(&url, &format!("{name}_ws"), Store::LocalWorkspace, "db");
        let local = temp.prepare(&url, &format!("{name}_local"), Store::Runner, "runner-db");
        let mut db = Client::connect(&local, NoTls).unwrap();
        persist_agent_runner_key(&mut db, "bot", "secret", "2026-01-01T00:00:00.000Z").unwrap();
        db.execute(
            "INSERT INTO agent_run_config(agent_user_id,harness_type) VALUES('bot',$1)",
            &[&program],
        )
        .unwrap();
        let mut ws = Client::connect(&remote, NoTls).unwrap();
        ws.batch_execute(
            r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
 ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex')),
 ('person','Person','human','member','active','2025',encode(sha256('person-key'),'hex'));
 INSERT INTO teams(id,name,created_at) VALUES('t','Test','2025');
 INSERT INTO user_teams(user_id,team_id) VALUES('bot','t'),('person','t');
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
 ('th','team','t','person','["person","bot"]','2025','2025'),
 ('solo','team','t','person','["person","bot"]','2025','2025');"#,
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
        let spaces = tempfile::tempdir().unwrap();
        let worker = Worker::open(&local, addr, "person-key", spaces.path()).unwrap();
        Self {
            _temp: temp,
            _rt: rt,
            _spaces: spaces,
            worker,
            db,
            ws,
            addr,
        }
    }

    fn task(&mut self, description: &str) {
        self.ws
            .execute(
                "INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at,description)
                 VALUES('a','t','Proof','bot','accepted','th','2025','2025',$1)",
                &[&description],
            )
            .unwrap();
        self.ws
            .batch_execute("INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('i','bot','task_run','request','a','2025')")
            .unwrap();
    }

    fn say(&self, thread: &str, mut body: Value) {
        body["threadId"] = json!(thread);
        let response = ureq::post(format!("http://{}/api/actions/send_message", self.addr))
            .header("X-API-Key", "person-key")
            .header("Content-Type", "application/json")
            .send(body.to_string().as_str())
            .unwrap();
        assert_eq!(response.status(), 200);
    }

    fn until<T>(&mut self, what: &str, mut seen: impl FnMut(&mut Self) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            self.worker.tick().unwrap();
            if let Some(found) = seen(self) {
                return found;
            }
            if start.elapsed() > Duration::from_secs(150) {
                for row in self
                    .ws
                    .query("SELECT sender_id, type, payload FROM messages", &[])
                    .unwrap()
                {
                    println!(
                        "{} {} {}",
                        row.get::<_, String>(0),
                        row.get::<_, String>(1),
                        row.get::<_, String>(2)
                    );
                }
                panic!("never {what}");
            }
            std::thread::sleep(Duration::from_millis(350));
        }
    }

    fn ended(&mut self) {
        self.until("ended", |live| {
            let done: i64 = live
                .ws
                .query_one(
                    "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",
                    &[],
                )
                .unwrap()
                .get(0);
            (done == 1).then_some(())
        });
    }

    fn count(&mut self, table: &str) -> i64 {
        self.db
            .query_one(&format!("SELECT count(*) FROM {table}"), &[])
            .unwrap()
            .get(0)
    }

    fn task_now(&mut self) -> (String, String) {
        let row = self
            .ws
            .query_one("SELECT state, notes FROM tasks WHERE id='a'", &[])
            .unwrap();
        (
            row.get(0),
            row.get::<_, Option<String>>(1).unwrap_or_default(),
        )
    }
}

/// It asks, waits alive, is answered and finishes in the same process.
fn question(name: &str, program: &str) {
    let mut live = Live::new(name, program);
    live.task("First ask which colour to use: call the HyperIdle tool send_message with threadId \"th\" and a questionnaire with title \"Colour\", question \"Which colour?\" and options \"teal\" and \"plum\". Then stop and wait. When the answer arrives, call edit_task with id \"a\", appendNote the chosen colour and state \"done\". Do nothing else.");
    let asked: String = live.until("asked", |live| {
        live.ws
            .query_opt(
                "SELECT id FROM messages WHERE sender_id='bot' AND type='questionnaire'",
                &[],
            )
            .unwrap()
            .map(|row| row.get(0))
    });
    // It stays alive: still running well after it asked.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        live.worker.tick().unwrap();
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(
        live.count("agent_session_requests WHERE status='running'"),
        1,
        "not waiting"
    );
    live.say(
        "th",
        json!({"answer":{"resolvesMessageId":asked,"option":"plum"}}),
    );
    live.ended();
    let (state, notes) = live.task_now();
    println!("{program}: state {state}, note {notes:?}");
    assert_eq!(state, "done");
    assert!(notes.to_lowercase().contains("plum"), "{notes}");
    assert_eq!(live.count("sessions"), 1, "the same run");
    assert_eq!(live.count("agent_session_requests"), 1);
    live.worker.shutdown().unwrap();
}

/// A message written while it works reaches it.
fn message(name: &str, program: &str) {
    let mut live = Live::new(name, program);
    live.say(
        "solo",
        json!({"text":"@bot Run the shell command `sleep 25`. After it, answer in this conversation with one short message naming the fruit I tell you while you wait."}),
    );
    live.until("started", |live| {
        (live.count("sessions WHERE harness_session_id IS NOT NULL") == 1).then_some(())
    });
    std::thread::sleep(Duration::from_secs(8));
    live.say("solo", json!({"text":"The fruit is quince."}));
    live.ended();
    let replies: Vec<String> = live
        .ws
        .query(
            "SELECT payload::jsonb->>'text' FROM messages WHERE thread_id='solo' AND sender_id='bot'",
            &[],
        )
        .unwrap()
        .iter()
        .filter_map(|row| row.get(0))
        .collect();
    println!("{program}: replied {replies:?}");
    assert!(
        replies.iter().any(|r| r.to_lowercase().contains("quince")),
        "{replies:?}"
    );
    assert_eq!(live.count("agent_session_requests"), 1, "no second run");
    live.worker.shutdown().unwrap();
}

/// It stops without handing in, is reminded and hands in.
fn reminder(name: &str, program: &str) {
    let mut live = Live::new(name, program);
    live.task("This checks the reminder. Answer with the single word ok as plain text and call no tool at all. If you are afterwards told that you have not returned your work, then call edit_task with id \"a\", state \"done\" and appendNote the first six words of what you were told.");
    live.ended();
    let (state, notes) = live.task_now();
    println!("{program}: state {state}, note {notes:?}");
    assert_eq!(state, "done");
    assert!(notes.contains("You have not yet"), "{notes}");
    assert_eq!(live.count("sessions"), 1, "the same run");
    live.worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL and a signed-in Claude Code"]
fn claude_waits_for_its_answer() {
    question("cq", "claude-code");
}

#[test]
#[ignore = "requires disposable PostgreSQL and a signed-in Claude Code"]
fn claude_is_steered() {
    message("cm", "claude-code");
}

#[test]
#[ignore = "requires disposable PostgreSQL and a signed-in Claude Code"]
fn claude_is_reminded() {
    reminder("cr", "claude-code");
}

#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Codex"]
fn codex_waits_for_its_answer() {
    question("xq", "codex");
}

#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Codex"]
fn codex_is_steered() {
    message("xm", "codex");
}

#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Codex"]
fn codex_is_reminded() {
    reminder("xr", "codex");
}
