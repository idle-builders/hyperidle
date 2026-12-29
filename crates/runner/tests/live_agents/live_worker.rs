use crate::support;
use hyperidle_runner::worker::Worker;
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use std::sync::Arc;
use std::time::{Duration, Instant};
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn assigned_work() {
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
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES ('th','team','t','bot','["bot"]','2025','2025');
 INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at,notes) VALUES('a','t','Proof','bot','accepted','th','2025','2025','hello');
 INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('i','bot','task_run','request','a','2025');
 INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('person','Person','human','member','active','2025',encode(sha256('person-key'),'hex'));
 UPDATE tasks SET description='Use only HyperIdle MCP edit_task with id a, appendNote equal to PROOF-1 and state done. Do not access files or run shell commands. Then reply done.';"#).unwrap();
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
    let mut worker = Worker::open(&local, addr, "person-key", spaces.path()).unwrap();
    assert!(Worker::open(&local, addr, "person-key", spaces.path()).is_err());
    let mut previous = (0i64, 0i64);
    for (n, program) in [(1, "claude-code"), (2, "codex")] {
        db.execute("INSERT INTO agent_run_config(agent_user_id,harness_type) VALUES('bot',$1) ON CONFLICT(agent_user_id) DO UPDATE SET harness_type=excluded.harness_type",&[&program]).unwrap();
        if n == 2 {
            ws.batch_execute("UPDATE tasks SET state='accepted',notes=NULL,description=replace(description,'PROOF-1','PROOF-2');INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('ii','bot','task_run','request2','a','2026');").unwrap();
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(115) {
            worker.tick().unwrap();
            if ws.query_one("SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",&[]).unwrap().get::<_,i64>(0)==n{break}
            std::thread::sleep(Duration::from_millis(350));
        }
        let totals=ws.query_one("SELECT (tokens_actual_json::jsonb->>'input')::bigint,(tokens_actual_json::jsonb->>'output')::bigint FROM tasks WHERE id='a'",&[]).unwrap();
        let current = (totals.get::<_, i64>(0), totals.get::<_, i64>(1));
        assert!(
            current.0 > previous.0 && current.1 > previous.1,
            "{program} usage missing"
        );
        previous = current;
        let notes = ws
            .query_one("SELECT notes FROM tasks WHERE id='a'", &[])
            .unwrap()
            .get::<_, Option<String>>(0)
            .unwrap_or_default();
        assert!(
            notes.contains(&format!("PROOF-{n}")),
            "{program} did not append its proof"
        );
        let state: String = ws
            .query_one("SELECT state FROM tasks WHERE id='a'", &[])
            .unwrap()
            .get(0);
        assert_eq!(state, "done", "{program} did not hand over its task");
        assert_eq!(
            db.query_one(
                "SELECT count(*) FROM sessions WHERE harness_session_id IS NOT NULL",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
            n
        );
        assert_eq!(
            ws.query_one(
                "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
            n
        );
    }

    ws.batch_execute("INSERT INTO user_teams(user_id,team_id) VALUES('person','t');
        UPDATE tasks SET state='accepted',description='Do not call any tools. Write a detailed story about a forest, at least 1000 words.'").unwrap();
    for operation in ["stop", "move"] {
        ws.execute("INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES($1,'bot','task_run',$1,'a','2026')",&[&operation]).unwrap();
        worker.tick().unwrap();
        let id: String = ws
            .query_one("SELECT id FROM agent_sessions WHERE state='running'", &[])
            .unwrap()
            .get(0);
        std::thread::sleep(Duration::from_millis(500));
        if operation == "stop" {
            let response = ureq::post(format!("http://{addr}/api/actions/stop_session"))
                .header("X-API-Key", "person-key")
                .header("Content-Type", "application/json")
                .send(serde_json::json!({"id":id}).to_string().as_str())
                .unwrap();
            assert_eq!(response.status(), 200);
        } else {
            ws.batch_execute(
                "UPDATE users SET key_hash=encode(sha256('elsewhere'),'hex') WHERE id='bot'",
            )
            .unwrap();
        }
        let start = Instant::now();
        loop {
            worker.tick().unwrap();
            if db
                .query_one("SELECT state FROM sessions WHERE id=$1", &[&id])
                .unwrap()
                .get::<_, &str>(0)
                == "stopped"
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(12));
            std::thread::sleep(Duration::from_millis(100));
        }
        if operation == "stop" {
            assert_eq!(
                ws.query_one("SELECT outcome FROM agent_sessions WHERE id=$1", &[&id])
                    .unwrap()
                    .get::<_, &str>(0),
                "stopped"
            );
        } else {
            assert!(load_held_agent_runner_keys(&mut db).unwrap().is_empty());
            assert_eq!(
                db.query_one(
                    "SELECT count(*) FROM pending_session_reports WHERE session_id=$1",
                    &[&id]
                )
                .unwrap()
                .get::<_, i64>(0),
                0
            );
        }
    }
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL and a signed-in Claude Code"]
fn linked_folders() {
    assert!(std::env::var_os("CI").is_none());
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "linked_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "linked_local", Store::Runner, "runner-db");
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(cwd)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    // The program reads the person's git config, so the repositories answer for themselves.
    let [project, idle] = ["project", "idle"].map(|name| {
        let repo = root.join(name);
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@test.invalid"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            git(&repo, &["config", key, value]);
        }
        std::fs::write(repo.join("README.md"), "start\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "start"]);
        repo
    });
    std::fs::write(project.join("uncommitted.txt"), "the person's own\n").unwrap();
    let main = git(&project, &["rev-parse", "main"]);
    let notes = root.join("notes");
    std::fs::create_dir(&notes).unwrap();
    let space = root.join("Bot");
    std::fs::create_dir(&space).unwrap();
    for target in [&project, &idle, &notes] {
        std::os::unix::fs::symlink(target, space.join(target.file_name().unwrap())).unwrap();
    }

    let mut db = Client::connect(&local, NoTls).unwrap();
    persist_agent_runner_key(&mut db, "bot", "secret", "2026-01-01T00:00:00.000Z").unwrap();
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id,space_path) VALUES('bot',$1)",
        &[&space.to_str().unwrap()],
    )
    .unwrap();
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    ws.batch_execute(r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex')),('person','Person','human','member','active','2025',encode(sha256('person-key'),'hex'));
 INSERT INTO teams(id,name,created_at) VALUES('t','Test','2025');
 INSERT INTO user_teams(user_id,team_id) VALUES('bot','t');
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES ('th','team','t','bot','["bot"]','2025','2025');
 INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at,description) VALUES('a','t','Proof','bot','accepted','th','2025','2025','In your working folder: append the line "hello" to project/README.md and commit it in project with the message "live". Create notes/done.txt containing "ok". Run "git -C project status --short --branch" and append its output with the HyperIdle MCP tool edit_task, id a, appendNote. Do nothing else. Then reply done.');
 INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES('i','bot','task_run','request','a','2025');"#).unwrap();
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
    let mut worker = Worker::open(&local, addr, "person-key", &root).unwrap();
    let copy = space.join("tasks/a/project");
    let start = Instant::now();
    let mut during = None;
    while ws
        .query_one(
            "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0)
        == 0
    {
        assert!(start.elapsed() < Duration::from_secs(180));
        worker.tick().unwrap();
        if during.is_none() && copy.join(".git").is_file() {
            assert_eq!(
                std::fs::read_link(space.join("tasks/a/notes")).unwrap(),
                notes
            );
            during = Some(git(&project, &["worktree", "list"]));
        }
        std::thread::sleep(Duration::from_millis(350));
    }
    println!("worktrees during the run: {}", during.unwrap());
    println!(
        "task state after the run: {}",
        ws.query_one("SELECT state FROM tasks WHERE id='a'", &[])
            .unwrap()
            .get::<_, String>(0)
    );
    let branch = "agent/Bot/tasks/a";
    println!(
        "note: {}",
        ws.query_one("SELECT notes FROM tasks WHERE id='a'", &[])
            .unwrap()
            .get::<_, Option<String>>(0)
            .unwrap_or_default()
    );
    println!(
        "branch: {}",
        git(&project, &["log", "--oneline", "--stat", branch])
    );
    assert_eq!(
        git(&project, &["show", &format!("{branch}:README.md")]),
        "start\nhello\n"
    );
    assert_eq!(
        std::fs::read_to_string(notes.join("done.txt"))
            .unwrap()
            .trim(),
        "ok"
    );

    ws.batch_execute("UPDATE tasks SET state='done' WHERE id='a'")
        .unwrap();
    let start = Instant::now();
    while copy.exists() || space.join("tasks/a/idle").exists() {
        assert!(start.elapsed() < Duration::from_secs(90));
        worker.tick().unwrap();
        std::thread::sleep(Duration::from_millis(500));
    }
    worker.shutdown().unwrap();
    println!("worktrees after: {}", git(&project, &["worktree", "list"]));
    println!("project branches: {}", git(&project, &["branch", "-v"]));
    println!("idle branches: {}", git(&idle, &["branch", "-v"]));
    assert_eq!(git(&project, &["rev-parse", "main"]), main);
    assert_eq!(
        git(&project, &["status", "--porcelain"]),
        "?? uncommitted.txt\n"
    );
    assert_eq!(
        git(&idle, &["branch", "--format=%(refname:short)"]),
        "main\n"
    );
}
