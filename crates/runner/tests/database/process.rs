use crate::support;
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use std::{
    io::{BufRead, BufReader},
    os::fd::AsRawFd,
    os::unix::{net::UnixStream, process::CommandExt},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

fn runner() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hyperidle-runner"));
    c.env_clear()
        .env("HYPERIDLE_API_KEY", "never-print-this")
        .env("HYPERIDLE_SPACES_DIR", "unused")
        .env(
            "DATABASE_URL",
            "host=external.invalid password=never-print-this",
        )
        .env("HYPERIDLE_SERVER_URL", "http://127.0.0.1:1");
    c
}
#[cfg(target_os = "macos")]
#[test]
fn a_starting_runner_asks_the_login_shell_once_and_tells_it_no_secrets() {
    use std::os::unix::fs::PermissionsExt;
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let shell = dir.path().join("login-shell");
    let log = dir.path().join("env");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\necho asked >> '{log}'\nenv >> '{log}'\n",
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    let out = runner()
        .env("SHELL", &shell)
        .env(
            "DATABASE_URL",
            "host=127.0.0.1 port=1 user=nobody password=never-print-this",
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    let seen = std::fs::read_to_string(log).unwrap();
    assert_eq!(seen.matches("asked").count(), 1, "{seen}");
    for secret in ["never-print-this", "DATABASE_URL", "HYPERIDLE_"] {
        assert!(!seen.contains(secret), "{seen}");
    }
}
#[test]
fn invalid_config() {
    let out = runner()
        .env("HYPERIDLE_SERVER_URL", "https://workspace.example/team")
        .env("DATABASE_URL", "host=external.invalid")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("Expected local DATABASE_URL"));
    for unsafe_url in [
        "https://me:key@workspace.example",
        "https://example.org:0",
        "https://work\nspace.example",
        " https://workspace.example ",
        "https://example.org?query",
        "https://example.org#fragment",
    ] {
        let out = runner()
            .env("HYPERIDLE_SERVER_URL", unsafe_url)
            .env("DATABASE_URL", "host=external.invalid")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stderr).contains("HYPERIDLE_SERVER_URL"));
    }

    for (name, value) in [
        ("HYPERIDLE_PARENT_FD", "5"),
        ("HYPERIDLE_CONTROL", "bogus"),
        ("HYPERIDLE_CONTROL", "stdin"),
        ("HYPERIDLE_API_KEY", " "),
        ("HYPERIDLE_SERVER_URL", "ftp://example.org:1234"),
        (
            "DATABASE_URL",
            "host=external.invalid password=never-print-this",
        ),
    ] {
        let out = runner().env(name, value).output().unwrap();
        assert!(!out.status.success());
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(msg.contains(name), "{msg}");
        assert!(!msg.contains("never-print-this"));
    }

    // Valid FD3 + HYPERIDLE_CONTROL=stdin with a non-datagram stdin (UnixStream) must be rejected.
    let (_parent, child) = UnixStream::pair().unwrap();
    let (_bad_peer, bad_stdin) = UnixStream::pair().unwrap();
    let fd = child.as_raw_fd();
    let mut cmd = runner();
    cmd.env("HYPERIDLE_PARENT_FD", "3")
        .env("HYPERIDLE_CONTROL", "stdin")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(bad_stdin)));
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    let msg = String::from_utf8_lossy(&out.stderr);
    assert!(msg.contains("HYPERIDLE_CONTROL"), "{msg}");
    assert!(!msg.contains("never-print-this"));
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn parent_and_signal_shutdown() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "local", Store::Runner, "runner-db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr=rt.block_on(async{
let (db,driver)=tokio_postgres::connect(&remote,NoTls).await.unwrap();
tokio::spawn(driver);
db.batch_execute("INSERT INTO users(id,name,role,kind,status,created_at,key_hash) VALUES('me','Me','member','human','active','2025',encode(sha256('never-print-this'),'hex'))").await.unwrap();
let app=hyperidle_server::router(hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),"deployment","1").unwrap();
let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
let addr=listener.local_addr().unwrap();tokio::spawn(async move{axum::serve(listener,app).await.unwrap()});addr
});
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    for sig in [0, libc::SIGTERM, libc::SIGINT] {
        let (parent, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut cmd = runner();
        cmd.env("HYPERIDLE_PARENT_FD", "3")
            .env("DATABASE_URL", &local)
            .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
            .env("HYPERIDLE_SPACES_DIR", dir.path())
            .stdout(Stdio::piped());
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut process = cmd.spawn().unwrap();
        drop(child);
        let mut reply = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut reply)
            .unwrap();
        assert_eq!(reply, "ready\n");
        let start = Instant::now();
        let _held = if sig == 0 {
            drop(parent);
            None
        } else {
            unsafe {
                libc::kill(process.id() as _, sig);
            }
            Some(parent)
        };
        while process.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                process.kill().unwrap();
                process.wait().unwrap();
                panic!("did not stop")
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(process.wait().unwrap().success());
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn live_presence_wake_and_clean_stop() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "proc_live_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "proc_live_local", Store::Runner, "runner-db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let (db, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            r#"INSERT INTO users(id,name,role,kind,status,created_at,key_hash,owner_user_id,run) VALUES
               ('me','Me','founder','human','active','2025',encode(sha256('never-print-this'),'hex'),NULL,false),
               ('bot','Bot','agent','ai','active','2025',encode(sha256('bot-secret'),'hex'),NULL,false),
               ('owned-run','Codex for Me','agent','ai','active','2025',NULL,'me',true),
               ('sam','Sam','member','human','active','2025',NULL,NULL,false),
               ('sam-run','Codex for Sam','agent','ai','active','2025',NULL,'sam',true),
               ('retired','Ā? 北','agent','ai','retired','2025',NULL,'sam',false),
               ('other-run','Claude for Me','agent','ai','active','2025',NULL,'me',true);
               INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025');
               INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
               ('me','t',true),('bot','t',false);"#,
        )
        .await
        .unwrap();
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
    let mut local_db = Client::connect(&local, NoTls).unwrap();
    hyperidle_storage::keys::persist_agent_runner_key(
        &mut local_db,
        "bot",
        "bot-secret",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let mut ws_db = Client::connect(&remote, NoTls).unwrap();

    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let (parent, child) = UnixStream::pair().unwrap();
    let fd = child.as_raw_fd();
    let mut cmd = runner();
    cmd.env("HYPERIDLE_PARENT_FD", "3")
        .env("DATABASE_URL", &local)
        .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
        .env("HYPERIDLE_SPACES_DIR", dir.path())
        .stdout(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let (control, channel) = std::os::unix::net::UnixDatagram::pair().unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    cmd.stdin(Stdio::from(std::os::fd::OwnedFd::from(channel)))
        .env("HYPERIDLE_CONTROL", "stdin");
    let mut process = cmd.spawn().unwrap();
    drop(child);
    let mut reply = String::new();
    BufReader::new(process.stdout.take().unwrap())
        .read_line(&mut reply)
        .unwrap();
    assert_eq!(reply, "ready\n");

    let post = |path: &str, body: serde_json::Value| -> serde_json::Value {
        let mut resp = ureq::post(format!("http://{addr}/api/{path}"))
            .header("X-API-Key", "never-print-this")
            .header("Content-Type", "application/json")
            .send(body.to_string().as_str())
            .unwrap();
        assert_eq!(resp.status(), 200);
        serde_json::from_slice::<serde_json::Value>(&resp.body_mut().read_to_vec().unwrap())
            .unwrap()["data"]
            .clone()
    };
    let online = |id: &str| {
        post("actions/search_users", serde_json::json!({"ids":[id]}))[0]["runnerConnected"] == true
    };
    let wait_until = |timeout: Duration, mut pred: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !pred() {
            assert!(start.elapsed() < timeout, "timed out waiting for condition");
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // Both direct agent presence (bot) and person runner=1 presence (owned-run) come online.
    wait_until(
        Duration::from_secs(3),
        Box::new(|| online("bot") && online("owned-run")),
    );

    // Live inbox wake in the real binary must process stop_session well under the 30s fallback timer.
    ws_db
        .execute(
            "INSERT INTO agent_sessions(id,agent_id,state,started_at) VALUES('proc-sess','bot','running','2025')",
            &[],
        )
        .unwrap();
    post(
        "actions/stop_session",
        serde_json::json!({"id":"proc-sess"}),
    );
    let wake_start = Instant::now();
    wait_until(
        Duration::from_secs(3),
        Box::new(|| {
            ws_db
                .query_one(
                    "SELECT read_at IS NOT NULL FROM inbox WHERE object_id='proc-sess'",
                    &[],
                )
                .unwrap()
                .get::<_, bool>(0)
        }),
    );
    assert!(wake_start.elapsed() < Duration::from_secs(3));

    let request = |kind: &str, id: &str| {
        control
            .send(
                serde_json::json!({"type":kind,"reqId":id,"agentId":"bot"})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        let mut buf = [0; 4096];
        let n = control.recv(&mut buf).unwrap();
        let text = std::str::from_utf8(&buf[..n]).unwrap();
        assert!(!text.contains("never-print-this"));
        assert!(!text.contains("bot-secret"));
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(v["reqId"], id);
        assert_eq!(v.as_object().unwrap().len(), 4);
        assert_eq!(v["type"], "state");
        (
            v["held"].as_bool().unwrap(),
            v["movedAway"].as_bool().unwrap(),
        )
    };
    let send_control = |payload: serde_json::Value| {
        control.send(payload.to_string().as_bytes()).unwrap();
        let mut buf = [0; 8192];
        let n = control.recv(&mut buf).unwrap();
        serde_json::from_slice::<serde_json::Value>(&buf[..n]).unwrap()
    };
    let source = hyperidle_domain::temp::TempDir::new().unwrap();
    let folder = |kind: &str| {
        let v = send_control(
            serde_json::json!({"type":kind,"reqId":"link","agentId":"bot","path":source.path(),"name":"Project"}),
        );
        assert_eq!(v["reqId"], "link");
        v
    };
    // Read-only and rejected folder requests must not persist space_path or create directories.
    assert_eq!(folder("folder_list")["data"], serde_json::json!([]));
    assert_eq!(
        folder("folder_remove")["data"],
        serde_json::json!({"ok": false, "code": "NOT_FOUND"})
    );
    assert_eq!(
        send_control(
            serde_json::json!({"type":"folder_add","reqId":"bad-name","agentId":"bot","path":source.path(),"name":"TASKS"})
        )["data"],
        serde_json::json!({"ok": false, "code": "RESERVED_NAME"})
    );
    assert_eq!(
        local_db
            .query_one(
                "SELECT count(*) FROM agent_run_config WHERE agent_user_id='bot'",
                &[],
            )
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // A program's run has folders too, in the folder both programs of one person share.
    let run = |kind: &str, agent: &str| {
        send_control(serde_json::json!(
            {"type":kind,"reqId":"run","agentId":agent,"path":source.path(),"name":"Shared"}
        ))["data"]
            .clone()
    };
    assert_eq!(run("folder_list", "owned-run"), serde_json::json!([]));
    assert_eq!(run("folder_add", "owned-run")["ok"], true);
    assert_eq!(
        std::fs::read_link(dir.path().join("Claude-for-Me/Shared")).unwrap(),
        source.path()
    );
    assert_eq!(run("folder_list", "other-run")[0]["name"], "Shared");
    assert_eq!(run("folder_remove", "other-run")["ok"], true);
    assert_eq!(run("folder_list", "owned-run"), serde_json::json!([]));
    assert!(run("folder_add", "me").is_null());
    assert!(!dir.path().join("Me").exists());
    for (id, space) in [("sam-run", "Claude-for-Sam"), ("retired", "Ā-北")] {
        assert_eq!(run("folder_add", id)["ok"], true, "{id}");
        assert!(dir.path().join(space).join("Shared").is_symlink());
        assert_eq!(run("folder_remove", id)["ok"], true);
    }
    // Someone the server does not know has no folders.
    assert_eq!(run("folder_list", "nobody"), serde_json::json!([]));
    assert_eq!(
        run("folder_add", "nobody"),
        serde_json::json!({"ok":false,"code":"AGENT_NOT_FOUND"})
    );

    assert_eq!(folder("folder_add")["data"]["ok"], true);
    assert_eq!(folder("folder_list")["data"][0]["name"], "Project");
    let base: String = local_db
        .query_one(
            "SELECT space_path FROM agent_run_config WHERE agent_user_id='bot'",
            &[],
        )
        .unwrap()
        .get(0);
    let link = std::path::Path::new(&base).join("Project");
    assert_eq!(std::fs::read_link(&link).unwrap(), source.path());
    // A reply beyond the host's receive limit must fail promptly without truncating JSON.
    for i in 0..160 {
        std::os::unix::fs::symlink(
            "/missing".repeat(105),
            std::path::Path::new(&base).join(format!("broken-{i}")),
        )
        .unwrap();
    }
    assert_eq!(
        send_control(serde_json::json!({"type":"folder_list","reqId":"oversized","agentId":"bot"})),
        serde_json::json!({"type":"error","reqId":"oversized"})
    );
    assert_eq!(request("state", "first"), (true, false));
    Client::connect(&remote, NoTls)
        .unwrap()
        .execute(
            "UPDATE users SET key_hash=encode(sha256('another-device'),'hex') WHERE id='bot'",
            &[],
        )
        .unwrap();
    // Unknown control types must fail before owner.check() runs.
    let unknown = send_control(serde_json::json!({"type":"unknown","reqId":"bad","agentId":"bot"}));
    assert_eq!(unknown, serde_json::json!({"type":"error","reqId":"bad"}));
    assert_eq!(
        local_db
            .query_one(
                "SELECT moved_away FROM agent_runner_keys WHERE agent_id='bot'",
                &[],
            )
            .unwrap()
            .get::<_, i32>(0),
        0
    );
    // Linked folders are this computer's own files, so they still answer after another computer
    // takes the agent. The next question about it drops the live presence.
    assert_eq!(folder("folder_add")["data"]["code"], "CONFLICT");
    assert_eq!(request("state", "lost"), (false, true));
    wait_until(Duration::from_secs(3), Box::new(|| !online("bot")));
    assert!(link.is_symlink());
    assert_eq!(request("take", "move"), (true, false));
    let key_hash = || -> String {
        Client::connect(&remote, NoTls)
            .unwrap()
            .query_one("SELECT key_hash FROM users WHERE id='bot'", &[])
            .unwrap()
            .get(0)
    };
    let moved_hash = key_hash();
    // Repeated take while already held must not rotate the key again.
    assert_eq!(request("take", "move-again"), (true, false));
    assert_eq!(moved_hash, key_hash());
    assert_eq!(request("state", "recheck"), (true, false));
    // Empty datagram must not exit the runner or break subsequent control calls.
    control.send(&[]).unwrap();
    let mut err_buf = [0; 4096];
    let err_n = control.recv(&mut err_buf).unwrap();
    let err_val: serde_json::Value = serde_json::from_slice(&err_buf[..err_n]).unwrap();
    assert_eq!(err_val, serde_json::json!({"type":"error"}));
    assert_eq!(request("state", "after-empty"), (true, false));
    assert_eq!(folder("folder_remove")["data"]["ok"], true);
    assert!(!link.is_symlink());
    assert!(source.path().is_dir());
    // Parent EOF cleanly stops the binary and releases both presence sockets.
    drop(parent);
    let stop_start = Instant::now();
    while process.try_wait().unwrap().is_none() {
        if stop_start.elapsed() > Duration::from_secs(5) {
            process.kill().unwrap();
            process.wait().unwrap();
            panic!("did not stop");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(process.wait().unwrap().success());
    wait_until(
        Duration::from_secs(3),
        Box::new(|| !online("bot") && !online("owned-run")),
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn lost_services_count_as_a_crash_and_a_closed_pipe_as_a_stop() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "lost_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "lost_local", Store::Runner, "runner-db");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let (db, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            r#"INSERT INTO users(id,name,role,kind,status,created_at,key_hash) VALUES
               ('me','Me','founder','human','active','2025',encode(sha256('never-print-this'),'hex')),
               ('bot','Bot','agent','ai','active','2025',encode(sha256('bot-secret'),'hex'));
               INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025');
               INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
               ('me','t',true),('bot','t',false);"#,
        )
        .await
        .unwrap();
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
    let mut db = Client::connect(&local, NoTls).unwrap();
    hyperidle_storage::keys::persist_agent_runner_key(
        &mut db,
        "bot",
        "bot-secret",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    // An agent program that never answers.
    let bin = hyperidle_domain::temp::TempDir::new().unwrap();
    let claude = bin.path().join("claude");
    std::fs::write(&claude, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();

    for lost in [true, false] {
        db.batch_execute("DELETE FROM sessions; DELETE FROM agent_session_requests")
            .unwrap();
        hyperidle_runner::queue::enqueue(
            &mut db,
            &serde_json::json!({"sourceKind":"task","sourceId":"a","streamId":"task:a","taskId":"a","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a"},"agentConfig":{"kind":"ai","status":"active"}}),
            &format!("lost-{lost}"),
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        let (parent, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut cmd = runner();
        cmd.env("HYPERIDLE_PARENT_FD", "3")
            .env("DATABASE_URL", &local)
            .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
            .env("HYPERIDLE_SPACES_DIR", dir.path())
            .env("HOME", bin.path())
            // A login shell would put the real programs first.
            .env("SHELL", "/usr/bin/false")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
            .stdout(Stdio::null());
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut process = cmd.spawn().unwrap();
        drop(child);
        let start = Instant::now();
        while db
            .query("SELECT FROM sessions WHERE state='active'", &[])
            .unwrap()
            .is_empty()
        {
            if start.elapsed() > Duration::from_secs(10) {
                process.kill().unwrap();
                process.wait().unwrap();
                panic!("turn did not start")
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut parent = Some(parent);
        if lost {
            assert_eq!(unsafe { libc::kill(process.id() as _, libc::SIGUSR1) }, 0);
        } else {
            parent.take();
        }
        let start = Instant::now();
        while process.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                process.kill().unwrap();
                process.wait().unwrap();
                panic!("did not stop")
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(process.wait().unwrap().success(), !lost);
        let first = db
            .query_one(
                "SELECT status,termination_reason FROM agent_session_requests
                 WHERE idempotency_key=$1",
                &[&format!("lost-{lost}")],
            )
            .unwrap();
        let state = (first.get::<_, &str>(0), first.get::<_, Option<&str>>(1));
        // Recovery counts a try only for work still marked running without a reason.
        let expected = if lost {
            ("running", None)
        } else {
            ("failed", Some("shutdown"))
        };
        assert_eq!(state, expected);
    }
}

/// A runner that does not fit the server says so once and ends for good, before any agent runs.
/// Stopping it (SIGTERM, closed parent pipe, or SIGUSR1) does not wait for the server's answer.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_outdated_runner_ends_before_any_work() {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "outdated", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    hyperidle_storage::keys::persist_agent_runner_key(
        &mut db,
        "bot",
        "bot-secret",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let bin = hyperidle_domain::temp::TempDir::new().unwrap();
    let ran = bin.path().join("ran");
    let claude = bin.path().join("claude");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\necho ran >> '{}'\nexec sleep 60\n",
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();

    // 0 = mismatched 2.0.0 reply, 1 = SIGTERM, 2 = closed parent pipe, 3 = SIGUSR1.
    for case in 0..4 {
        db.batch_execute(
            "DELETE FROM pending_session_reports; DELETE FROM sessions; DELETE FROM agent_session_requests",
        )
        .unwrap();
        hyperidle_storage::reports::persist_pending_report(
            &mut db,
            "old-sess",
            "bot",
            r#"{"state":"ended","outcome":"completed"}"#,
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        hyperidle_runner::queue::enqueue(
            &mut db,
            &serde_json::json!({"sourceKind":"task","sourceId":"a","streamId":"task:a","taskId":"a","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a"},"agentConfig":{"kind":"ai","status":"active"}}),
            &format!("outdated-{case}"),
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (parent, child) = UnixStream::pair().unwrap();
        let fd = child.as_raw_fd();
        let mut cmd = runner();
        cmd.env("HYPERIDLE_PARENT_FD", "3")
            .env("DATABASE_URL", &local)
            .env(
                "HYPERIDLE_SERVER_URL",
                format!("http://{}", listener.local_addr().unwrap()),
            )
            .env("HYPERIDLE_SPACES_DIR", dir.path())
            .env("HYPERIDLE_VERSION", "1.4.0")
            .env("HOME", bin.path())
            // A login shell would put the real programs first.
            .env("SHELL", "/usr/bin/false")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let process = cmd.spawn().unwrap();
        drop(child);
        let mut asked = BufReader::new(listener.accept().unwrap().0);
        let mut line = String::new();
        asked.read_line(&mut line).unwrap();
        assert_eq!(line, "GET /api/health HTTP/1.1\r\n");
        let started = Instant::now();
        let _parent = match case {
            0 => {
                let body = r#"{"status":"ok","version":"2.0.0"}"#;
                let length = body.len();
                write!(
                    asked.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{body}"
                )
                .unwrap();
                Some(parent)
            }
            1 => {
                unsafe { libc::kill(process.id() as _, libc::SIGTERM) };
                Some(parent)
            }
            2 => {
                drop(parent);
                None
            }
            _ => {
                unsafe { libc::kill(process.id() as _, libc::SIGUSR1) };
                Some(parent)
            }
        };
        let out = process.wait_with_output().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "case={case}");
        let code = [78, 0, 0, 1][case];
        assert_eq!(out.status.code(), Some(code), "case={case}");
        let words =
            "Please update HyperIdle to work with this server. (runner: 1.4.0, server: 2.0.0)";
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            said.matches(words).count(),
            usize::from(case == 0),
            "{said}"
        );
        // No agent ran and nothing else was asked of the server.
        assert!(
            !ran.exists(),
            "agent started before version check (case={case})"
        );
        let _ = asked.read_to_end(&mut Vec::new());
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err());
    }
}

/// While the version check is still in flight, no agent starts, control requests (folders and
/// take) are still answered, and once the server fits, the waiting tick runs immediately.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn version_check_holds_work_answers_control_and_ticks_at_once() {
    use std::os::unix::fs::PermissionsExt;
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "vcheck_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "vcheck_local", Store::Runner, "runner-db");
    let (health_seen_tx, health_seen_rx) = std::sync::mpsc::channel();
    let (release_health_tx, release_health_rx) = tokio::sync::oneshot::channel::<()>();
    let release = Arc::new(tokio::sync::Mutex::new(Some(release_health_rx)));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let (db, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            r#"INSERT INTO users(id,name,role,kind,status,created_at,key_hash) VALUES
               ('me','Me','founder','human','active','2025',encode(sha256('never-print-this'),'hex')),
               ('bot','Bot','agent','ai','active','2025',encode(sha256('bot-secret'),'hex'));
               INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025');
               INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
               ('me','t',true),('bot','t',false);"#,
        )
        .await
        .unwrap();
        let inner = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment",
            "1.9.0",
        )
        .unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Some(health_seen_tx)));
        let app = axum::Router::new()
            .route(
                "/api/health",
                axum::routing::get({
                    let release = release.clone();
                    let seen = seen.clone();
                    move || {
                        let release = release.clone();
                        let seen = seen.clone();
                        async move {
                            if let Some(tx) = seen.lock().unwrap().take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release.lock().await.take() {
                                let _ = rx.await;
                            }
                            axum::Json(serde_json::json!({"status": "ok", "version": "1.9.0"}))
                        }
                    }
                }),
            )
            .fallback_service(inner);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    });

    let mut db = Client::connect(&local, NoTls).unwrap();
    hyperidle_storage::keys::persist_agent_runner_key(
        &mut db,
        "bot",
        "bot-secret",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    hyperidle_runner::queue::enqueue(
        &mut db,
        &serde_json::json!({"sourceKind":"task","sourceId":"a","streamId":"task:a","taskId":"a","defaultAgentId":"bot","sourceCorrelation":{"taskId":"a"},"agentConfig":{"kind":"ai","status":"active"}}),
        "vcheck-work",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let bin = hyperidle_domain::temp::TempDir::new().unwrap();
    let ran = bin.path().join("ran");
    let claude = bin.path().join("claude");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\necho ran >> '{}'\nexec sleep 60\n",
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();

    let (parent, child) = UnixStream::pair().unwrap();
    let fd = child.as_raw_fd();
    let (control, channel) = std::os::unix::net::UnixDatagram::pair().unwrap();
    control
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let mut cmd = runner();
    cmd.env("HYPERIDLE_PARENT_FD", "3")
        .env("HYPERIDLE_CONTROL", "stdin")
        .env("DATABASE_URL", &local)
        .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
        .env("HYPERIDLE_SPACES_DIR", dir.path())
        .env("HYPERIDLE_VERSION", "1.4.0")
        .env("HOME", bin.path())
        // A login shell would put the real programs first.
        .env("SHELL", "/usr/bin/false")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(channel)))
        .stdout(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut process = cmd.spawn().unwrap();
    drop(child);
    let mut reply = String::new();
    BufReader::new(process.stdout.take().unwrap())
        .read_line(&mut reply)
        .unwrap();
    assert_eq!(reply, "ready\n");

    // Wait until /api/health is actually in flight.
    health_seen_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("runner did not ask /api/health");

    // While /api/health is held open, folder and take control requests still answer immediately.
    let send_control = |payload: serde_json::Value| {
        control.send(payload.to_string().as_bytes()).unwrap();
        let mut buf = [0; 4096];
        let n = control.recv(&mut buf).unwrap();
        serde_json::from_slice::<serde_json::Value>(&buf[..n]).unwrap()
    };
    let folders =
        send_control(serde_json::json!({"type":"folder_list","reqId":"f1","agentId":"bot"}));
    assert_eq!(
        folders,
        serde_json::json!({"type":"folders","reqId":"f1","data":[]})
    );
    let take = send_control(serde_json::json!({"type":"take","reqId":"t1","agentId":"bot"}));
    assert_eq!(
        take,
        serde_json::json!({"type":"state","reqId":"t1","held":true,"movedAway":false})
    );

    // Still no agent has started before the version check finishes.
    std::thread::sleep(Duration::from_millis(250));
    assert!(!ran.exists(), "agent started before version check finished");
    assert!(
        db.query("SELECT FROM sessions", &[]).unwrap().is_empty(),
        "session admitted before version check finished"
    );

    // Release /api/health: the waiting tick must run immediately (far under 30s).
    let released = Instant::now();
    release_health_tx.send(()).unwrap();
    while !ran.exists() {
        assert!(
            released.elapsed() < Duration::from_secs(4),
            "waiting tick did not run immediately after version check"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    drop(parent);
    let stop_start = Instant::now();
    while process.try_wait().unwrap().is_none() {
        if stop_start.elapsed() > Duration::from_secs(10) {
            process.kill().unwrap();
            process.wait().unwrap();
            panic!("runner did not stop");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(process.wait().unwrap().success());
}
