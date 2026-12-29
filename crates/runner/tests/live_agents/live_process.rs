use crate::support;
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read},
    net::SocketAddr,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const START_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

struct Process {
    name: &'static str,
    child: Child,
    stopped: bool,
    stderr: Option<mpsc::Receiver<String>>,
}

impl Process {
    fn start(name: &'static str, command: &mut Command) -> (Self, String) {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HYPERIDLE_API_KEY", "test-deployment")
            .spawn()
            .unwrap_or_else(|err| panic!("failed to spawn {name}: {err}"));
        let stdout = child.stdout.take().expect("piped stdout");
        let mut stderr = child.stderr.take().expect("piped stderr");

        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let result = reader.read_line(&mut line).map(|_| line);
            let _ = ready_tx.send(result);
            let _ = io::copy(&mut reader, &mut io::sink());
        });

        let (err_tx, err_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = stderr.read_to_string(&mut buf);
            let _ = err_tx.send(buf);
        });

        let mut process = Self {
            name,
            child,
            stopped: false,
            stderr: Some(err_rx),
        };

        let line = match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => {
                process.terminate();
                let stderr = process.drain_stderr();
                panic!("failed reading {name} readiness: {err}; stderr:\n{stderr}");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                process.terminate();
                let stderr = process.drain_stderr();
                panic!(
                    "{name} did not report readiness within {}s; stderr:\n{stderr}",
                    START_TIMEOUT.as_secs()
                );
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                process.terminate();
                let stderr = process.drain_stderr();
                panic!("{name} stdout reader disconnected before readiness; stderr:\n{stderr}");
            }
        };

        let ready = line.trim().to_owned();
        if ready.is_empty() {
            let status = process.child.try_wait().ok().flatten();
            process.terminate();
            let stderr = process.drain_stderr();
            panic!(
                "{name} closed stdout before reporting readiness (status={status:?}); stderr:\n{stderr}"
            );
        }
        (process, ready)
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Holds this process and every program it started still, as sleep does.
    /// `asleep` runs at both ends, so work by anything that escaped the freeze fails the test.
    fn freeze(&self, time: Duration, mut asleep: impl FnMut()) {
        struct Frozen(Vec<i32>);
        impl Drop for Frozen {
            fn drop(&mut self) {
                for pid in &self.0 {
                    unsafe { libc::kill(*pid, libc::SIGCONT) };
                }
            }
        }
        let root = i32::try_from(self.pid()).unwrap();
        assert_eq!(unsafe { libc::kill(root, libc::SIGSTOP) }, 0);
        let mut frozen = Frozen(vec![root]);
        // Children keep forking until they are stopped, so look again until nothing is new.
        loop {
            // Signals land asynchronously. Let the last ones settle before looking.
            std::thread::sleep(Duration::from_millis(100));
            let parents: Vec<_> = frozen.0.iter().map(i32::to_string).collect();
            let found = Command::new("pgrep")
                .args(["-P", &parents.join(",")])
                .output()
                .unwrap();
            assert!(matches!(found.status.code(), Some(0 | 1)), "pgrep failed");
            let known = frozen.0.len();
            for pid in String::from_utf8(found.stdout).unwrap().lines() {
                let pid = pid.parse().unwrap();
                if frozen.0.contains(&pid) {
                    continue;
                }
                if unsafe { libc::kill(pid, libc::SIGSTOP) } == 0 {
                    frozen.0.push(pid);
                } else {
                    let error = io::Error::last_os_error();
                    assert_eq!(error.raw_os_error(), Some(libc::ESRCH), "{error}");
                }
            }
            if frozen.0.len() == known {
                break;
            }
        }
        let list: Vec<_> = frozen.0.iter().map(i32::to_string).collect();
        let states = Command::new("ps")
            .args(["-o", "stat=", "-p", &list.join(",")])
            .output()
            .unwrap();
        let states = String::from_utf8(states.stdout).unwrap();
        assert!(
            states.lines().count() > 1 && states.lines().all(|s| s.trim().starts_with('T')),
            "{} and its program must all be stopped: {states:?}",
            self.name
        );
        asleep();
        std::thread::sleep(time);
        asleep();
    }

    fn drain_stderr(&mut self) -> String {
        self.stderr
            .take()
            .and_then(|rx| rx.recv_timeout(STDERR_DRAIN_TIMEOUT).ok())
            .unwrap_or_default()
    }

    fn assert_running(&mut self) {
        if self.stopped {
            panic!("{} is already stopped", self.name);
        }
        match self.child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => {
                self.stopped = true;
                let stderr = self.drain_stderr();
                panic!(
                    "{} exited unexpectedly with {status}; stderr:\n{stderr}",
                    self.name
                );
            }
            Err(err) => {
                self.terminate();
                let stderr = self.drain_stderr();
                panic!(
                    "failed polling {} status: {err}; stderr:\n{stderr}",
                    self.name
                );
            }
        }
    }

    fn stop(&mut self) {
        assert!(!self.stopped, "{} was already stopped", self.name);
        match self.child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => {
                self.stopped = true;
                let stderr = self.drain_stderr();
                panic!(
                    "{} already exited before SIGTERM ({status}); stderr:\n{stderr}",
                    self.name
                );
            }
            Err(err) => {
                self.terminate();
                let stderr = self.drain_stderr();
                panic!(
                    "failed polling {} before SIGTERM: {err}; stderr:\n{stderr}",
                    self.name
                );
            }
        }

        let pid = i32::try_from(self.child.id())
            .ok()
            .filter(|&pid| pid > 0)
            .unwrap_or_else(|| panic!("invalid pid for {}", self.name));
        let rc = unsafe { libc::kill(pid, libc::SIGTERM) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                self.terminate();
                let stderr = self.drain_stderr();
                panic!(
                    "failed sending SIGTERM to {}: {err}; stderr:\n{stderr}",
                    self.name
                );
            }
        }

        let start = Instant::now();
        while start.elapsed() < STOP_TIMEOUT {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.stopped = true;
                    let stderr = self.drain_stderr();
                    assert!(
                        status.success(),
                        "{} exited with {status} after SIGTERM; stderr:\n{stderr}",
                        self.name
                    );
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(err) => {
                    self.terminate();
                    let stderr = self.drain_stderr();
                    panic!(
                        "failed waiting for {} after SIGTERM: {err}; stderr:\n{stderr}",
                        self.name
                    );
                }
            }
        }

        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stopped = true;
        let stderr = self.drain_stderr();
        panic!(
            "{} did not exit within {}s after SIGTERM; stderr:\n{stderr}",
            self.name,
            STOP_TIMEOUT.as_secs()
        );
    }

    fn terminate(&mut self) {
        if self.stopped {
            return;
        }
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            self.stopped = true;
            return;
        }
        if let Ok(pid) = i32::try_from(self.child.id())
            && pid > 0
        {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
        let start = Instant::now();
        while start.elapsed() < STOP_TIMEOUT {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    self.stopped = true;
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stopped = true;
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn until<T>(
    label: &str,
    seconds: u64,
    server: &mut Process,
    worker: &mut Process,
    mut check: impl FnMut() -> Option<T>,
) -> T {
    let start = Instant::now();
    loop {
        server.assert_running();
        worker.assert_running();
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(seconds),
            "timed out after {seconds}s waiting for {label}"
        );
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
#[ignore = "local signed-in Claude Code and separate server binary only"]
fn claude() {
    real_process_handoff("claude-code");
}

#[test]
#[ignore = "local signed-in Codex and separate server binary only"]
fn codex() {
    real_process_handoff("codex");
}

fn real_process_handoff(program: &str) {
    assert!(
        std::env::var_os("CI").is_none(),
        "live_process is local-only and must never run in CI"
    );
    let url = std::env::var("HYPERIDLE_TEST_PG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .expect("HYPERIDLE_TEST_PG must be set for disposable PostgreSQL");
    let server_bin = std::env::var("HYPERIDLE_TEST_SERVER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .expect("HYPERIDLE_TEST_SERVER must point to the hyperidle-server binary");

    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "process_ws", Store::LocalWorkspace, "db");
    let local = temp.prepare(&url, "process_local", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    let spaces = hyperidle_domain::temp::TempDir::new().unwrap();

    let (mut server, raw_addr) = Process::start(
        "hyperidle-server",
        Command::new(&server_bin)
            .arg("--loopback")
            .env("PORT", "0")
            .env("DATABASE_URL", &remote)
            .env_remove("HYPERIDLE_VERSION")
            .env_remove("HYPERIDLE_BUNDLED_PLUGINS_DIR")
            .env_remove("HYPERIDLE_INSTALLED_PLUGINS_DIR"),
    );
    let addr: SocketAddr = raw_addr
        .parse()
        .unwrap_or_else(|err| panic!("invalid server address {raw_addr:?}: {err}"));
    assert!(
        addr.ip().is_loopback() && addr.port() != 0,
        "expected loopback server address with nonzero port, got {addr}"
    );

    let http = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .new_agent();
    let api = |path: &str, input: Value| -> Value {
        let mut reply = http
            .post(format!("http://{addr}/api/{path}"))
            .header("X-API-Key", "test-deployment")
            .header("Content-Type", "application/json")
            .send(input.to_string().as_str())
            .unwrap_or_else(|err| panic!("POST /api/{path} transport error: {err}"));
        let status = reply.status().as_u16();
        let bytes = reply
            .body_mut()
            .read_to_vec()
            .unwrap_or_else(|err| panic!("POST /api/{path} body read error: {err}"));
        let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|err| {
            panic!(
                "POST /api/{path} returned non-JSON ({status}): {err}; body={:?}",
                String::from_utf8_lossy(&bytes)
            )
        });
        assert_eq!(status, 200, "POST /api/{path} failed ({status}): {body}");
        if path.starts_with("actions/") {
            assert_eq!(body["ok"], true, "POST /api/{path} returned not ok: {body}");
        }
        body
    };

    let started = api("start", json!({"name":"Ada","company":"Studio"}));
    assert!(
        started["threadId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "start did not return threadId: {started}"
    );
    let bot = api(
        "actions/edit_user",
        json!({"name":"Writer","kind":"ai","teams":["Studio"]}),
    )["data"]["user"]["id"]
        .as_str()
        .expect("edit_user did not return user id")
        .to_owned();
    let team: String = ws
        .query_one("SELECT id FROM teams WHERE name='Studio'", &[])
        .unwrap()
        .get(0);

    let launch = || {
        let (process, ready) = Process::start(
            "hyperidle-runner",
            Command::new(env!("CARGO_BIN_EXE_hyperidle-runner"))
                .env("DATABASE_URL", &local)
                .env("HYPERIDLE_SPACES_DIR", spaces.path())
                .env("HYPERIDLE_SERVER_URL", format!("http://{addr}"))
                .env_remove("HYPERIDLE_PARENT_FD"),
        );
        assert_eq!(
            ready, "ready",
            "unexpected runner readiness line: {ready:?}"
        );
        process
    };

    let mut worker = launch();
    until(
        "agent runner key claim",
        15,
        &mut server,
        &mut worker,
        || {
            db.query_opt(
                "SELECT FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
                &[&bot],
            )
            .unwrap()
            .map(|_| ())
        },
    );

    let assign = |text: &str| {
        api(
            "actions/edit_task",
            json!({
                "title": "Proof",
                "description": text,
                "ownerAgentId": bot,
                "teamId": team,
                "state": "accepted",
            }),
        )["data"]["task"]["id"]
            .as_str()
            .expect("edit_task did not return task id")
            .to_owned()
    };

    let mut completed = Vec::new();
    for sleeps in [false, true] {
        db.execute(
            "INSERT INTO agent_run_config(agent_user_id,harness_type) VALUES($1,$2)
             ON CONFLICT(agent_user_id) DO UPDATE SET harness_type=excluded.harness_type",
            &[&bot, &program],
        )
        .unwrap();
        let worker_pid = worker.pid();
        let marker = format!("confirmed-{program}-{sleeps}");
        let id = assign(&format!(
            "Use only HyperIdle MCP edit_task with this task's ID and appendNote equal to {marker}. Do not access files or run shell commands. Then reply done."
        ));
        if sleeps {
            // Longer than two of the runner's 30 s ping intervals.
            until("turn to start", 30, &mut server, &mut worker, || {
                db.query_opt(
                    "SELECT FROM sessions WHERE task_id=$1 AND state='active'",
                    &[&id],
                )
                .unwrap()?;
                let started = Command::new("pgrep")
                    .args(["-P", &worker_pid.to_string()])
                    .output()
                    .unwrap();
                started.status.success().then_some(())
            });
            let mut unfinished = || {
                let notes: Option<String> = ws
                    .query_one(
                        "SELECT notes FROM tasks WHERE id=$1 AND state<>'done'",
                        &[&id],
                    )
                    .unwrap()
                    .get(0);
                assert!(!notes.unwrap_or_default().contains(&marker));
            };
            worker.freeze(Duration::from_secs(65), &mut unfinished);
        }
        until(
            &format!("{program} task completion"),
            120,
            &mut server,
            &mut worker,
            || {
                let row = ws
                    .query_opt(
                        "SELECT state, outcome, failure_reason FROM agent_sessions WHERE task_id=$1",
                        &[&id],
                    )
                    .unwrap()?;
                let state: String = row.get(0);
                if state != "ended" {
                    return None;
                }
                let outcome: Option<String> = row.get(1);
                let failure: Option<String> = row.get(2);
                assert_eq!(
                    outcome.as_deref(),
                    Some("completed"),
                    "{program} task {id} ended unexpectedly (outcome={outcome:?}, failure={failure:?})"
                );
                Some(())
            },
        );

        let row = ws
            .query_one(
                "SELECT notes, tokens_actual_json FROM tasks WHERE id=$1 AND state='done'",
                &[&id],
            )
            .unwrap();
        let notes = row.get::<_, Option<String>>(0).unwrap_or_default();
        assert!(
            notes.contains(&marker),
            "{program} task {id} missing expected note marker {marker:?}; notes={notes:?}"
        );
        assert_eq!(
            notes.matches(&marker).count(),
            1,
            "{program} task {id} ran twice; notes={notes:?}"
        );
        // A retry reuses the server session, so only local rows show a second attempt.
        for table in ["sessions", "agent_session_requests"] {
            let rows: i64 = db
                .query_one(
                    &format!("SELECT count(*) FROM {table} WHERE task_id=$1"),
                    &[&id],
                )
                .unwrap()
                .get(0);
            assert_eq!(rows, 1, "{program} task {id} has extra {table}");
        }
        let raw_usage: Option<String> = row.get(1);
        let counts: Value = serde_json::from_str(
            raw_usage
                .as_deref()
                .unwrap_or_else(|| panic!("{program}: no usage recorded for completed task {id}")),
        )
        .unwrap_or_else(|err| panic!("{program}: invalid usage JSON {raw_usage:?}: {err}"));
        assert!(
            counts["input"].as_u64().is_some_and(|n| n > 0)
                && counts["output"].as_u64().is_some_and(|n| n > 0),
            "{program}: expected positive input and output usage, got {counts}"
        );

        let local_session: String = db
            .query_one(
                "SELECT harness_session_id FROM sessions
                 WHERE task_id=$1 AND state='done' AND outcome='completed'",
                &[&id],
            )
            .unwrap_or_else(|err| {
                panic!("{program}: missing completed local session for {id}: {err}")
            })
            .get::<_, Option<String>>(0)
            .unwrap_or_default();
        assert!(
            !local_session.is_empty(),
            "{program}: completed local session missing harness_session_id"
        );
        completed.push((id, marker, counts));

        let old_pid = worker.pid();
        worker.stop();
        assert_eq!(
            db.query_one("SELECT count(*) FROM pending_session_reports", &[])
                .unwrap()
                .get::<_, i64>(0),
            0,
            "{program}: pending reports remained after clean worker stop"
        );
        worker = launch();
        assert_ne!(
            worker.pid(),
            old_pid,
            "restarted worker must have a distinct pid"
        );
    }

    let stop_task = assign("Do not call tools. Write a 2000 word story about hiking.");
    let session = until(
        "stop-target session running",
        20,
        &mut server,
        &mut worker,
        || {
            let row = ws
                .query_opt(
                    "SELECT id, state, outcome, failure_reason FROM agent_sessions WHERE task_id=$1",
                    &[&stop_task],
                )
                .unwrap()?;
            let id: String = row.get(0);
            let state: String = row.get(1);
            match state.as_str() {
                "running" => Some(id),
                "ended" => {
                    let outcome: Option<String> = row.get(2);
                    let failure: Option<String> = row.get(3);
                    panic!(
                        "stop-target session {id} ended before stop_session was sent (outcome={outcome:?}, failure={failure:?})"
                    );
                }
                _ => None,
            }
        },
    );

    api("actions/stop_session", json!({"id": session}));
    until(
        "stop-target session stopped",
        30,
        &mut server,
        &mut worker,
        || {
            let row = ws
                .query_opt(
                    "SELECT state, outcome, failure_reason FROM agent_sessions WHERE id=$1",
                    &[&session],
                )
                .unwrap()?;
            let state: String = row.get(0);
            if state != "ended" {
                return None;
            }
            let outcome: Option<String> = row.get(1);
            let failure: Option<String> = row.get(2);
            assert_eq!(
                outcome.as_deref(),
                Some("stopped"),
                "stop-target session {session} ended with wrong outcome={outcome:?}, failure={failure:?}"
            );
            Some(())
        },
    );

    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM sessions WHERE task_id=$1 AND state='stopped' AND outcome='stopped'",
            &[&stop_task],
        )
        .unwrap()
        .get::<_, i64>(0),
        1,
        "expected stopped local session for stop-target task"
    );

    worker.stop();
    server.stop();

    assert_eq!(
        db.query_one("SELECT count(*) FROM pending_session_reports", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        db.query_one("SELECT count(*) FROM sessions WHERE state='active'", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        db.query_one(
            "SELECT count(DISTINCT harness_session_id) FROM sessions
             WHERE state='done' AND outcome='completed' AND harness_session_id IS NOT NULL AND harness_session_id <> ''",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
            &[&bot],
        )
        .unwrap()
        .get::<_, i64>(0),
        1
    );
    assert_eq!(
        ws.query_one("SELECT count(*) FROM agent_sessions", &[])
            .unwrap()
            .get::<_, i64>(0),
        3
    );
    assert_eq!(
        ws.query_one(
            "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='completed'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    assert_eq!(
        ws.query_one(
            "SELECT count(*) FROM agent_sessions WHERE state='ended' AND outcome='stopped'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0),
        1
    );

    // Durable check after restarts and full worker + server shutdown: usage and notes persist unchanged.
    for (id, marker, expected_counts) in completed {
        let row = ws
            .query_one(
                "SELECT notes, tokens_actual_json FROM tasks WHERE id=$1 AND state='done'",
                &[&id],
            )
            .unwrap();
        let notes = row.get::<_, Option<String>>(0).unwrap_or_default();
        assert!(
            notes.contains(&marker),
            "durable notes missing {marker:?} for task {id}; notes={notes:?}"
        );
        let raw_usage: String = row
            .get::<_, Option<String>>(1)
            .unwrap_or_else(|| panic!("durable usage missing for task {id}"));
        let actual_counts: Value = serde_json::from_str(&raw_usage).unwrap();
        assert_eq!(
            actual_counts, expected_counts,
            "usage changed across restart/shutdown for task {id}"
        );
    }
}
