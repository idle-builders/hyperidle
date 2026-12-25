use super::*;
use rmcp::{tool, tool_router};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::io::AsyncReadExt;

#[derive(Clone)]
struct Counter {
    calls: Arc<AtomicUsize>,
}

#[tool_router(server_handler)]
impl Counter {
    #[tool(description = "Increment and return a test counter")]
    fn bump(&self) -> String {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        format!("COUNT-{n}")
    }
}

fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).unwrap();
    path
}

async fn http_request(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> io::Result<(u16, String, String)> {
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).await?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await?;
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((status, head.to_string(), resp_body.to_string()))
}

fn header_value(headers: &str, name: &str) -> Option<String> {
    let needle = name.to_ascii_lowercase();
    headers.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().to_ascii_lowercase() == needle {
            Some(v.trim().to_string())
        } else {
            None
        }
    })
}

fn wait_group_dead(pid: i32) -> bool {
    for _ in 0..100 {
        if unsafe { libc::kill(-pid, 0) } < 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    false
}

#[tokio::test]
async fn cancellation_stops_helpers_even_when_the_parent_exits() {
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        r#"sh -c 'trap "" TERM; echo ready; exec sleep 20' & wait"#,
    ])
    .stdout(Stdio::piped())
    .process_group(0)
    .kill_on_drop(true);
    let mut group = Group::new(cmd.spawn().unwrap());
    let pid = group.0.id().unwrap() as i32;
    let mut reader = BufReader::new(group.0.stdout.take().unwrap()).lines();
    assert_eq!(reader.next_line().await.unwrap().as_deref(), Some("ready"));
    group.stop().await;
    assert!(
        wait_group_dead(pid),
        "A program helper survived cancellation"
    );
}

#[tokio::test]
async fn stop_escalates_to_sigkill_when_leader_ignores_sigterm() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", r#"trap "" TERM; echo ready; exec sleep 20"#])
        .stdout(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut group = Group::new(cmd.spawn().unwrap());
    let pid = group.0.id().unwrap() as i32;
    let mut reader = BufReader::new(group.0.stdout.take().unwrap()).lines();
    assert_eq!(reader.next_line().await.unwrap().as_deref(), Some("ready"));
    group.stop_with_grace(Duration::from_millis(50)).await;
    assert!(wait_group_dead(pid), "Leader ignored SIGTERM and survived");
    assert!(group.0.id().is_none(), "Leader should be reaped");
}

#[tokio::test]
async fn rejects_invalid_resume_ids_before_spawning() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("spawned");
    let script = write_script(
        dir.path(),
        "fake-bin",
        &format!("touch '{}'", marker.display()),
    );
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();

    for program in [Program::Claude, Program::Codex] {
        let run = Run {
            program,
            space: dir.path(),
            bridge: &bridge,
        };
        for bad in [
            "",
            " ",
            "--dangerously-skip-permissions",
            "-p",
            "a b",
            "a/b",
            "a\nb",
        ] {
            let err = run
                .turn_with_binary(&script, "hi", Some(bad), CancellationToken::new())
                .await
                .err()
                .unwrap_or_else(|| panic!("expected invalid resume id {bad:?} to fail"));
            assert_eq!(
                err.kind(),
                io::ErrorKind::InvalidInput,
                "resume id {bad:?} should return InvalidInput, got: {err}"
            );
        }
    }
    assert!(!marker.exists(), "invalid resume id must not spawn binary");
    assert!(
        !dir.path().join(".codex-owner").exists(),
        "invalid resume id must not create .codex-owner"
    );
    bridge.stop().await;
}

#[tokio::test]
async fn precancelled_turn_does_not_spawn_or_touch_space() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("spawned");
    let script = write_script(
        dir.path(),
        "fake-bin",
        &format!("touch '{}'\nsleep 10", marker.display()),
    );
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();

    for program in [Program::Claude, Program::Codex] {
        let run = Run {
            program,
            space: dir.path(),
            bridge: &bridge,
        };
        let err = run
            .turn_with_binary(&script, "hi", None, cancel.clone())
            .await
            .err()
            .expect("pre-cancelled turn must fail");
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }
    assert!(!marker.exists(), "pre-cancelled turn must not spawn");
    assert!(
        !dir.path().join(".codex-owner").exists(),
        "pre-cancelled turn must not create .codex-owner"
    );
    bridge.stop().await;
}

#[tokio::test]
async fn dropping_turn_future_kills_leader_and_sigterm_ignoring_helper() {
    let dir = tempfile::tempdir().unwrap();
    let pgid_file = dir.path().join("pgid");
    let script = write_script(
        dir.path(),
        "fake-claude",
        &format!(
            r#"
read _line
sh -c 'trap "" TERM; exec sleep 30' &
echo "$$" > '{}'
sleep 30
"#,
            pgid_file.display()
        ),
    );
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };

    let mut fut = Box::pin(run.turn_with_binary(&script, "hello", None, CancellationToken::new()));
    let pgid = tokio::select! {
        res = &mut fut => panic!("turn finished unexpectedly: {}", res.err().map(|e| e.to_string()).unwrap_or_else(|| "Ok".into())),
        pgid = async {
            loop {
                if let Ok(raw) = std::fs::read_to_string(&pgid_file) {
                    if let Ok(p) = raw.trim().parse::<i32>() {
                        return p;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        } => pgid,
    };
    assert!(unsafe { libc::kill(-pgid, 0) } == 0);
    drop(fut);
    assert!(
        wait_group_dead(pgid),
        "dropping turn future leaked child or SIGTERM-ignoring helper"
    );
    bridge.stop().await;
}

#[tokio::test]
async fn cancelling_turn_stops_leader_and_sigterm_ignoring_helper() {
    let dir = tempfile::tempdir().unwrap();
    let pgid_file = dir.path().join("pgid");
    let script = write_script(
        dir.path(),
        "fake-claude",
        &format!(
            r#"
read _line
sh -c 'trap "" TERM; exec sleep 30' &
echo "$$" > '{}'
sleep 30
"#,
            pgid_file.display()
        ),
    );
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    let pgid_path = pgid_file.clone();
    let canceller = tokio::spawn(async move {
        loop {
            if let Ok(raw) = std::fs::read_to_string(&pgid_path) {
                if let Ok(p) = raw.trim().parse::<i32>() {
                    cancel_trigger.cancel();
                    return p;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let err = run
        .turn_with_binary(&script, "hello", None, cancel)
        .await
        .err()
        .expect("cancelled turn must fail");
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    let pgid = canceller.await.unwrap();
    assert!(
        wait_group_dead(pgid),
        "cancelling turn leaked child or SIGTERM-ignoring helper"
    );
    bridge.stop().await;
}

#[tokio::test]
async fn claude_fresh_resumed_blank_lines_and_env_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let args_log = dir.path().join("args.log");
    let env_log = dir.path().join("env.log");
    let script = write_script(
        dir.path(),
        "fake-claude",
        &format!(
            r#"
printf '%s\n' "$@" > '{}'
env > '{}'
IFS= read -r line
printf '\n'
printf '   \n'
printf '{{"type":"system","subtype":"init","session_id":"sess-42"}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"session_id":"sess-42","result":"OK:%s"}}\n' "$(printf '%s' "$line" | sed 's/"/\\"/g')"
"#,
            args_log.display(),
            env_log.display()
        ),
    );
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };

    let first = run
        .turn_with_binary(&script, "first", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(first.id, "sess-42");
    assert!(first.text.contains("first"));

    let args = std::fs::read_to_string(&args_log).unwrap();
    assert!(args.contains("--strict-mcp-config"));
    for allowed in [
        "Read(./knowledge/**)",
        "Edit(./knowledge/**)",
        "Write(./knowledge/**)",
        "Read(./context/**)",
        "Read(./work/**)",
        "Write(./work/**)",
    ] {
        assert!(args.contains(allowed), "{allowed}");
    }
    assert!(args.contains("--setting-sources"));
    assert!(args.contains(&bridge.url));
    assert!(args.contains(&bridge.token));
    assert!(!args.contains("--resume"));

    let env_text = std::fs::read_to_string(&env_log).unwrap();
    if std::env::var_os("LOGNAME").is_some() {
        assert!(
            env_text.lines().any(|l| l.starts_with("LOGNAME=")),
            "LOGNAME must be forwarded on macOS for Keychain auth; env:\n{env_text}"
        );
    }

    let resumed = run
        .turn_with_binary(&script, "second", Some("sess-42"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(resumed.id, "sess-42");
    let args2 = std::fs::read_to_string(&args_log).unwrap();
    let lines: Vec<&str> = args2.lines().collect();
    let resume_pos = lines.iter().position(|&l| l == "--resume").unwrap();
    assert_eq!(lines.get(resume_pos + 1), Some(&"sess-42"));

    bridge.stop().await;
}

#[tokio::test]
async fn claude_rejects_bad_session_id_and_surfaces_error_messages() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };

    let bad_id_script = write_script(
        dir.path(),
        "bad-id",
        r#"read _line; printf '{"type":"result","is_error":false,"session_id":"-evil","result":"ok"}\n'"#,
    );
    let err = run
        .turn_with_binary(&bad_id_script, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("flag-like session_id must be rejected");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    let is_error_script = write_script(
        dir.path(),
        "is-error",
        r#"read _line; printf '{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}\n'"#,
    );
    let err = run
        .turn_with_binary(&is_error_script, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("is_error must fail");
    assert!(
        err.to_string().contains("Not logged in"),
        "expected Claude error detail, got: {err}"
    );

    let subtype_err_script = write_script(
        dir.path(),
        "subtype-err",
        r#"read _line; printf '{"type":"result","subtype":"error_max_turns","is_error":false,"session_id":"s1","result":"Max turns reached"}\n'"#,
    );
    let err = run
        .turn_with_binary(&subtype_err_script, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("error_* subtype must fail");
    assert!(
        err.to_string().contains("Max turns reached"),
        "expected subtype error detail, got: {err}"
    );

    bridge.stop().await;
}

#[tokio::test]
async fn codex_handles_early_notifications_resume_server_requests_and_stale_auth_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path().join("space with \"quote\"");
    std::fs::create_dir_all(&space).unwrap();
    // Pre-create a stale auth.json symlink pointing elsewhere to verify atomic replacement.
    let codex_owner = space.join(".codex-owner");
    std::fs::create_dir_all(&codex_owner).unwrap();
    std::os::unix::fs::symlink(
        "/nonexistent/stale-auth.json",
        codex_owner.join("auth.json"),
    )
    .unwrap();

    let args_log = dir.path().join("codex-args.log");
    let rpc_log = dir.path().join("codex-rpc.log");
    let script = write_script(
        dir.path(),
        "fake-codex",
        &format!(
            r#"
printf '%s\n' "$@" > '{}'
: > '{}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{}'
  case "$line" in
    *'"method":"initialize"'*)
      printf '\n'
      printf '{{"id":1,"result":{{"userAgent":"codex/fake"}}}}\n'
      ;;
    *'"method":"thread/start"'*)
      printf '{{"id":2,"result":{{"thread":{{"id":"thr_1"}}}}}}\n'
      ;;
    *'"method":"thread/resume"'*)
      printf '{{"id":2,"result":{{"thread":{{"id":"thr_1"}}}}}}\n'
      ;;
    *'"method":"turn/start"'*)
      # Send a server-initiated request first to ensure the runner replies instead of deadlocking.
      printf '{{"id":99,"method":"item/commandExecution/requestApproval","params":{{}}}}\n'
      IFS= read -r reply
      printf '%s\n' "$reply" >> '{}'
      case "$reply" in
        *'"id":99'*'"error"'*|*'"error"'*'"id":99'*) ;;
        *) exit 42 ;;
      esac
      # Emit notifications BEFORE the turn/start response to verify buffering!
      printf '{{"method":"item/completed","params":{{"threadId":"thr_1","turnId":"turn_1","item":{{"type":"agentMessage","text":"EARLY_OK"}}}}}}\n'
      printf '{{"method":"turn/completed","params":{{"threadId":"thr_1","turn":{{"id":"turn_1","status":"completed"}}}}}}\n'
      printf '{{"id":3,"result":{{"turn":{{"id":"turn_1"}}}}}}\n'
      ;;
  esac
done
"#,
            args_log.display(),
            rpc_log.display(),
            rpc_log.display(),
            rpc_log.display(),
        ),
    );

    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Codex,
        space: &space,
        bridge: &bridge,
    };

    let first = tokio::time::timeout(
        Duration::from_secs(5),
        run.turn_with_binary(&script, "hello", None, CancellationToken::new()),
    )
    .await
    .expect("codex fresh turn timed out (deadlock or dropped notification)")
    .unwrap();
    assert_eq!(first.id, "thr_1");
    assert_eq!(first.text, "EARLY_OK");

    let args = std::fs::read_to_string(&args_log).unwrap();
    assert!(
        args.contains("approvals_reviewer=\"user\""),
        "missing approvals_reviewer:\n{args}"
    );
    assert!(
        args.contains("projects={"),
        "missing projects trust config:\n{args}"
    );
    assert!(
        args.contains(r#"\"quote\""#),
        "space path must be TOML-escaped:\n{args}"
    );

    let rpc = std::fs::read_to_string(&rpc_log).unwrap();
    assert!(
        rpc.contains(r#""ephemeral":false"#),
        "thread/start must set ephemeral:false:\n{rpc}"
    );

    let resumed = tokio::time::timeout(
        Duration::from_secs(5),
        run.turn_with_binary(&script, "again", Some("thr_1"), CancellationToken::new()),
    )
    .await
    .expect("codex resumed turn timed out")
    .unwrap();
    assert_eq!(resumed.id, "thr_1");
    assert_eq!(resumed.text, "EARLY_OK");
    let rpc2 = std::fs::read_to_string(&rpc_log).unwrap();
    assert!(
        rpc2.contains(r#""excludeTurns":true"#),
        "thread/resume must set excludeTurns:true:\n{rpc2}"
    );

    bridge.stop().await;
}

#[tokio::test]
async fn codex_surfaces_rpc_errors_mismatched_resume_and_error_notifications() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Codex,
        space: dir.path(),
        bridge: &bridge,
    };

    // 1. JSON-RPC error with result:null must fail with the error message.
    let rpc_err_script = write_script(
        dir.path(),
        "codex-rpc-err",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/resume"'*) printf '{"id":2,"result":null,"error":{"code":-32600,"message":"thread not found"}}\n' ;;
  esac
done
"#,
    );
    let err = run
        .turn_with_binary(
            &rpc_err_script,
            "hi",
            Some("thr_missing"),
            CancellationToken::new(),
        )
        .await
        .err()
        .expect("rpc error must fail");
    assert!(
        err.to_string().contains("thread not found"),
        "expected rpc error message, got: {err}"
    );

    // 2. Resuming returning a different thread id must fail.
    let mismatch_script = write_script(
        dir.path(),
        "codex-mismatch",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/resume"'*) printf '{"id":2,"result":{"thread":{"id":"thr_other"}}}\n' ;;
  esac
done
"#,
    );
    let err = run
        .turn_with_binary(
            &mismatch_script,
            "hi",
            Some("thr_expected"),
            CancellationToken::new(),
        )
        .await
        .err()
        .expect("mismatched resumed thread id must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // 3. Non-retried method:"error" notification surfaces the real API error message.
    let api_err_script = write_script(
        dir.path(),
        "codex-api-err",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/start"'*) printf '{"id":2,"result":{"thread":{"id":"thr_1"}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{"id":3,"result":{"turn":{"id":"turn_1"}}}\n'
      printf '{"method":"error","params":{"threadId":"thr_1","turnId":"turn_1","willRetry":false,"error":{"message":"model not supported"}}}\n'
      printf '{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","status":"failed"}}}\n'
      ;;
  esac
done
"#,
    );
    let err = run
        .turn_with_binary(&api_err_script, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("failed codex turn must error");
    assert!(
        err.to_string().contains("model not supported"),
        "expected API error message, got: {err}"
    );

    // 4. Delta-only stream fallback when item/completed is absent.
    let delta_script = write_script(
        dir.path(),
        "codex-delta",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/start"'*) printf '{"id":2,"result":{"thread":{"id":"thr_1"}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{"id":3,"result":{"turn":{"id":"turn_1"}}}\n'
      for n in 12 12 24; do
        printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_1","turnId":"turn_1","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2},"total":{"totalTokens":%s}}}}\n' "$n"
      done
      printf '{"method":"item/agentMessage/delta","params":{"threadId":"thr_1","turnId":"turn_1","delta":"HEL"}}\n'
      printf '{"method":"item/agentMessage/delta","params":{"threadId":"thr_1","turnId":"turn_1","delta":"LO"}}\n'
      printf '{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","status":"completed"}}}\n'
      ;;
  esac
done
"#,
    );
    let turn = run
        .turn_with_binary(&delta_script, "hi", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(turn.text, "HELLO");
    assert_eq!(turn.usage, Some(json!({"input":20,"output":4})));

    bridge.stop().await;
}

#[tokio::test]
async fn bridge_isolates_tokens_supports_resumed_clients_and_stops_cleanly() {
    let calls1 = Arc::new(AtomicUsize::new(0));
    let calls2 = Arc::new(AtomicUsize::new(0));
    let b1 = Bridge::start(Counter {
        calls: calls1.clone(),
    })
    .await
    .unwrap();
    let b2 = Bridge::start(Counter {
        calls: calls2.clone(),
    })
    .await
    .unwrap();
    assert_ne!(b1.url, b2.url);
    assert_ne!(b1.token, b2.token);

    let rest = b1.url.strip_prefix("http://").unwrap();
    let (addr, path) = rest.split_once('/').unwrap();
    let addr = addr.to_string();
    let path = format!("/{path}");

    // Wrong token path is rejected with 404.
    let (status, _, _) = http_request(
        &addr,
        "POST",
        "/api/mcp/wrong-token",
        &[("Content-Type", "application/json")],
        "{}",
    )
    .await
    .unwrap();
    assert_eq!(status, 404);

    // Two sequential clients (simulating fresh + resumed turns) initialize and invoke tool on b1.
    for expected in [1usize, 2usize] {
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0" }
            }
        })
        .to_string();
        let (status, headers, _) = http_request(
            &addr,
            "POST",
            &path,
            &[
                ("Content-Type", "application/json"),
                ("Accept", "application/json, text/event-stream"),
            ],
            &init_body,
        )
        .await
        .unwrap();
        assert_eq!(status, 200, "initialize failed: {headers}");
        let sid = header_value(&headers, "mcp-session-id")
            .expect("stateful session must return mcp-session-id");

        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
        let (status, _, _) = http_request(
            &addr,
            "POST",
            &path,
            &[
                ("Content-Type", "application/json"),
                ("Accept", "application/json, text/event-stream"),
                ("mcp-session-id", &sid),
            ],
            &notif,
        )
        .await
        .unwrap();
        assert!(
            status == 200 || status == 202,
            "initialized status: {status}"
        );

        let call_body = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "bump", "arguments": {} }
        })
        .to_string();
        let (status, _, body) = http_request(
            &addr,
            "POST",
            &path,
            &[
                ("Content-Type", "application/json"),
                ("Accept", "application/json, text/event-stream"),
                ("mcp-session-id", &sid),
            ],
            &call_body,
        )
        .await
        .unwrap();
        assert_eq!(status, 200);
        assert!(
            body.contains(&format!("COUNT-{expected}")),
            "expected COUNT-{expected} in body: {body}"
        );
    }
    assert_eq!(calls1.load(Ordering::SeqCst), 2);
    assert_eq!(calls2.load(Ordering::SeqCst), 0);

    // Open a long-lived SSE GET stream on b1 and ensure stop() terminates promptly (not hitting 3s timeout).
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "sse-client", "version": "1.0" }
        }
    })
    .to_string();
    let (status, headers, _) = http_request(
        &addr,
        "POST",
        &path,
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        &init_body,
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    let sse_sid = header_value(&headers, "mcp-session-id").unwrap();
    let mut sse_stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
    sse_stream
        .write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nmcp-session-id: {sse_sid}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut sse_head = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), sse_stream.read(&mut sse_head))
        .await
        .expect("SSE stream did not respond")
        .unwrap();
    assert!(
        std::str::from_utf8(&sse_head[..n])
            .unwrap()
            .starts_with("HTTP/1.1 200"),
        "expected SSE 200 response"
    );

    // Stop b1 -> closes active SSE stream promptly without hitting the 3s abort fallback.
    tokio::time::timeout(Duration::from_secs(2), b1.stop())
        .await
        .expect("Bridge::stop must close active SSE streams promptly");
    drop(sse_stream);
    let after_stop = tokio::time::timeout(
        Duration::from_millis(250),
        http_request(
            &addr,
            "POST",
            &path,
            &[("Content-Type", "application/json")],
            "{}",
        ),
    )
    .await;
    match after_stop {
        Err(_) | Ok(Err(_)) => {}
        Ok(Ok((status, _, _))) => assert_eq!(
            status, 404,
            "stopped bridge must not serve its token path anymore"
        ),
    }
    assert_eq!(calls1.load(Ordering::SeqCst), 2);

    // Drop b2 without calling stop -> bridge shuts down and stops serving its token path.
    let rest2 = b2.url.strip_prefix("http://").unwrap().to_string();
    let (addr2, path2) = rest2.split_once('/').unwrap();
    let path2 = format!("/{path2}");
    drop(b2);
    let mut stopped = false;
    for _ in 0..50 {
        match tokio::time::timeout(
            Duration::from_millis(100),
            http_request(
                addr2,
                "POST",
                &path2,
                &[("Content-Type", "application/json")],
                "{}",
            ),
        )
        .await
        {
            Err(_) | Ok(Err(_)) => {
                stopped = true;
                break;
            }
            Ok(Ok((404, _, _))) => {
                stopped = true;
                break;
            }
            Ok(Ok(_)) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
    assert!(stopped, "dropped bridge must stop serving");
}

#[test]
fn owner_codex_home_and_atomic_auth_symlink_edge_cases() {
    // Empty CODEX_HOME falls back to HOME/.codex.
    let resolved = resolve_owner_codex_home(
        Some(OsString::from("")),
        Some(OsString::from("/tmp/owner-home")),
    )
    .unwrap();
    assert_eq!(resolved, PathBuf::from("/tmp/owner-home/.codex"));

    // Relative CODEX_HOME resolves to an absolute path so symlink isn't relative to .codex-owner.
    let rel = resolve_owner_codex_home(Some(OsString::from("relative-codex")), None).unwrap();
    assert!(rel.is_absolute(), "owner home must be absolute: {rel:?}");
    assert!(rel.ends_with("relative-codex"));

    // Missing/empty CODEX_HOME and HOME returns NotFound instead of creating a broken relative symlink.
    let err = resolve_owner_codex_home(None, Some(OsString::from(""))).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);

    // Replaces regular file and stale symlink atomically, and survives concurrent calls.
    let dir = tempfile::tempdir().unwrap();
    let owner_dir = dir.path().join(".codex-owner");
    std::fs::create_dir_all(&owner_dir).unwrap();
    std::fs::write(owner_dir.join("auth.json"), "stale-file").unwrap();

    let target = PathBuf::from("/tmp/real-codex-home");
    link_owner_auth(&owner_dir, &target).unwrap();
    assert_eq!(
        std::fs::read_link(owner_dir.join("auth.json")).unwrap(),
        target.join("auth.json")
    );

    // Concurrent calls on the same space do not fail with AlreadyExists.
    let target2 = PathBuf::from("/tmp/real-codex-home-2");
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            let d = owner_dir.clone();
            let t = target2.clone();
            handles.push(scope.spawn(move || link_owner_auth(&d, &t)));
        }
        for h in handles {
            h.join().unwrap().unwrap();
        }
    });
    assert_eq!(
        std::fs::read_link(owner_dir.join("auth.json")).unwrap(),
        target2.join("auth.json")
    );

    // TOML escaping covers quotes, backslashes, and control characters.
    assert_eq!(
        escape_toml_string("a\\b\"c\nd\te\u{0001}\u{007f}"),
        r#"a\\b\"c\nd\te\u0001\u007f"#
    );
}

#[tokio::test]
async fn relative_space_resolves_to_absolute_codex_home_and_cwd() {
    // Create a tempdir inside current_dir so we can pass a genuinely relative Path to Run.
    let cwd = std::env::current_dir().unwrap();
    let dir = tempfile::tempdir_in(&cwd).unwrap();
    let rel_space = dir.path().strip_prefix(&cwd).unwrap();
    assert!(rel_space.is_relative());

    let env_log = dir.path().join("codex-env.log");
    let rpc_log = dir.path().join("codex-rpc.log");
    let script = write_script(
        dir.path(),
        "fake-codex-rel",
        &format!(
            r#"
printf '%s\n' "$CODEX_HOME" > '{}'
: > '{}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{}'
  case "$line" in
    *'"method":"initialize"'*) printf '{{"id":1,"result":{{}}}}\n' ;;
    *'"method":"thread/start"'*) printf '{{"id":2,"result":{{"thread":{{"id":"thr_rel"}}}}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{{"id":3,"result":{{"turn":{{"id":"turn_rel"}}}}}}\n'
      printf '{{"method":"item/completed","params":{{"threadId":"thr_rel","turnId":"turn_rel","item":{{"type":"agentMessage","text":"REL_OK"}}}}}}\n'
      printf '{{"method":"turn/completed","params":{{"threadId":"thr_rel","turn":{{"id":"turn_rel","status":"completed"}}}}}}\n'
      ;;
  esac
done
"#,
            env_log.display(),
            rpc_log.display(),
            rpc_log.display(),
        ),
    );

    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Codex,
        space: rel_space,
        bridge: &bridge,
    };

    let turn = run
        .turn_with_binary(&script, "hello", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(turn.text, "REL_OK");

    let codex_home = std::fs::read_to_string(&env_log).unwrap();
    let codex_home_path = Path::new(codex_home.trim());
    assert!(
        codex_home_path.is_absolute(),
        "CODEX_HOME must be absolute, got: {codex_home}"
    );
    assert_eq!(codex_home_path, dir.path().join(".codex-owner"));

    let rpc = std::fs::read_to_string(&rpc_log).unwrap();
    let expected_cwd = json!(dir.path().to_str().unwrap()).to_string();
    assert!(
        rpc.contains(&format!(r#""cwd":{expected_cwd}"#)),
        "thread/start cwd must be absolute:\n{rpc}"
    );

    bridge.stop().await;
}

#[tokio::test]
async fn rejects_non_object_json_output_and_tolerates_fast_exit_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };

    let non_obj = write_script(dir.path(), "non-obj", r#"read _line; printf '123\n'"#);
    let err = run
        .turn_with_binary(&non_obj, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("non-object JSON must fail");
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // Exits immediately after emitting an error result without waiting for stdin EOF.
    let fast_exit = write_script(
        dir.path(),
        "fast-exit",
        r#"printf '{"type":"result","is_error":true,"result":"Fast failure"}\n'; exit 1"#,
    );
    let err = run
        .turn_with_binary(&fast_exit, "hi", None, CancellationToken::new())
        .await
        .err()
        .expect("fast-exit error must fail");
    assert!(
        err.to_string().contains("Fast failure") || err.kind() == io::ErrorKind::BrokenPipe,
        "unexpected error: {err}"
    );

    bridge.stop().await;
}

#[test]
fn normalizes_program_usage() {
    assert_eq!(usage(&json!({}), false), None);
    assert_eq!(usage(&json!(null), false), None);
    assert_eq!(usage(&json!("bad"), true), None);
    assert_eq!(
        usage(
            &json!({"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":99}),
            false
        ),
        None
    );
    assert_eq!(
        usage(
            &json!({"input_tokens":-5,"output_tokens":"4","cache_read_input_tokens":true}),
            false
        ),
        None
    );
    assert_eq!(
        usage(
            &json!({"input_tokens":0,"output_tokens":4,"cache_read_input_tokens":12,"cache_creation_input_tokens":0}),
            false
        ),
        Some(json!({"input":0,"output":4,"cachedInput":12}))
    );
    assert_eq!(
        usage(
            &json!({"input_tokens":3,"output_tokens":4,"cache_read_input_tokens":2,"cache_creation_input_tokens":6}),
            false
        ),
        Some(json!({"input":3,"output":4,"cachedInput":2,"cacheCreationInput":6}))
    );
    assert_eq!(
        usage(
            &json!({"inputTokens":10,"outputTokens":1,"cachedInputTokens":8,"cacheWriteInputTokens":5,"reasoningOutputTokens":7}),
            true
        ),
        Some(json!({"input":10,"output":1,"cachedInput":8,"cacheCreationInput":5}))
    );
}

#[tokio::test]
async fn claude_usage_fresh_resumed_and_malformed() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
    };

    // Fresh vs resumed: counts come only from the result line (never assistant usage),
    // and resumed turns report only their own turn counts.
    let claude_usage = write_script(
        dir.path(),
        "fake-claude-usage",
        r#"
read _line
resumed=0
for arg in "$@"; do
  if [ "$arg" = "--resume" ]; then resumed=1; fi
done
printf '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"draft"}],"usage":{"input_tokens":999,"output_tokens":999}}}\n'
if [ "$resumed" -eq 0 ]; then
  printf '{"type":"result","subtype":"success","is_error":false,"session_id":"sess-u1","result":"fresh","usage":{"input_tokens":11,"output_tokens":7,"cache_read_input_tokens":120,"cache_creation_input_tokens":30}}\n'
else
  printf '{"type":"result","subtype":"success","is_error":false,"session_id":"sess-u1","result":"resumed","usage":{"input_tokens":0,"output_tokens":9,"cache_read_input_tokens":500,"cache_creation_input_tokens":0}}\n'
fi
"#,
    );
    let fresh = run
        .turn_with_binary(&claude_usage, "one", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        fresh.usage,
        Some(json!({"input":11,"output":7,"cachedInput":120,"cacheCreationInput":30}))
    );
    let resumed = run
        .turn_with_binary(
            &claude_usage,
            "two",
            Some(&fresh.id),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        resumed.usage,
        Some(json!({"input":0,"output":9,"cachedInput":500}))
    );

    // Malformed usage payloads must not fail the turn.
    let malformed = write_script(
        dir.path(),
        "fake-claude-malformed-usage",
        r#"read _line; printf '{"type":"result","subtype":"success","is_error":false,"session_id":"sess-u2","result":"ok","usage":{"input_tokens":-1,"output_tokens":"bad","cache_read_input_tokens":50}}\n'"#,
    );
    let bad = run
        .turn_with_binary(&malformed, "bad", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(bad.usage, None);

    bridge.stop().await;
}

#[tokio::test]
async fn codex_usage_handles_resumed_baseline_repeated_and_malformed_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    let run = Run {
        program: Program::Codex,
        space: dir.path(),
        bridge: &bridge,
    };

    // 1. Interleaved malformed total + stale lower totalTokens + malformed last must not double-count or suppress valid steps.
    let interleaved = write_script(
        dir.path(),
        "codex-interleaved",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/start"'*) printf '{"id":2,"result":{"thread":{"id":"thr_i"}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{"id":3,"result":{"turn":{"id":"turn_i"}}}\n'
      # Wrong thread and wrong turn must be ignored completely.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_other","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":99,"outputTokens":99},"total":{"totalTokens":999}}}}\n'
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_other","tokenUsage":{"last":{"inputTokens":88,"outputTokens":88},"total":{"totalTokens":888}}}}\n'
      # Malformed last at totalTokens=12 must NOT poison dedup for the real step at totalTokens=12.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":"bad","total":{"totalTokens":12}}}}\n'
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2,"cachedInputTokens":4,"cacheWriteInputTokens":1},"total":{"totalTokens":12,"inputTokens":10,"outputTokens":2}}}}\n'
      # Interleaved event with malformed total must NOT wipe previous_total=12.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":5,"outputTokens":1,"cachedInputTokens":2},"total":"bad"}}}\n'
      # Repeated snapshot of totalTokens=12 after malformed total must still be skipped.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2,"cachedInputTokens":4,"cacheWriteInputTokens":1},"total":{"totalTokens":12,"inputTokens":10,"outputTokens":2}}}}\n'
      # Next real step advances totalTokens to 25, followed by stale/regressed totalTokens=12.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":8,"outputTokens":3},"total":{"totalTokens":25,"inputTokens":23,"outputTokens":6}}}}\n'
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_i","turnId":"turn_i","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2},"total":{"totalTokens":12,"inputTokens":10,"outputTokens":2}}}}\n'
      printf '{"method":"item/completed","params":{"threadId":"thr_i","turnId":"turn_i","item":{"type":"agentMessage","text":"OK"}}}\n'
      printf '{"method":"turn/completed","params":{"threadId":"thr_i","turn":{"id":"turn_i","status":"completed"}}}\n'
      ;;
  esac
done
"#,
    );
    let turn = run
        .turn_with_binary(&interleaved, "hi", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        turn.usage,
        Some(json!({"input":23,"output":6,"cachedInput":6,"cacheCreationInput":1}))
    );

    // 2. Repeated snapshot when total lacks totalTokens (only inputTokens/outputTokens present) must still deduplicate.
    let no_total_tokens = write_script(
        dir.path(),
        "codex-no-total-tokens",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/start"'*) printf '{"id":2,"result":{"thread":{"id":"thr_nt"}}}\n' ;;
    *'"method":"turn/start"'*)
      printf '{"id":3,"result":{"turn":{"id":"turn_nt"}}}\n'
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_nt","turnId":"turn_nt","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2},"total":{"inputTokens":10,"outputTokens":2}}}}\n'
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_nt","turnId":"turn_nt","tokenUsage":{"last":{"inputTokens":10,"outputTokens":2},"total":{"inputTokens":10,"outputTokens":2}}}}\n'
      printf '{"method":"item/completed","params":{"threadId":"thr_nt","turnId":"turn_nt","item":{"type":"agentMessage","text":"OK"}}}\n'
      printf '{"method":"turn/completed","params":{"threadId":"thr_nt","turn":{"id":"turn_nt","status":"completed"}}}\n'
      ;;
  esac
done
"#,
    );
    let turn = run
        .turn_with_binary(&no_total_tokens, "hi", None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(turn.usage, Some(json!({"input":10,"output":2})));

    // 3. Resumed turn: thread/resume replays prior turn total (120); if turn_2 re-emits that stale
    // snapshot before the new step, only turn_2's own step is counted.
    let resumed_codex = write_script(
        dir.path(),
        "codex-resumed-usage",
        r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":1,"result":{}}\n' ;;
    *'"method":"thread/resume"'*)
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_r","turnId":"turn_1","tokenUsage":{"last":{"inputTokens":100,"outputTokens":20},"total":{"totalTokens":120,"inputTokens":100,"outputTokens":20}}}}\n'
      printf '{"id":2,"result":{"thread":{"id":"thr_r"}}}\n'
      ;;
    *'"method":"turn/start"'*)
      printf '{"id":3,"result":{"turn":{"id":"turn_2"}}}\n'
      # Replayed pre-turn baseline with the new turnId must be skipped.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_r","turnId":"turn_2","tokenUsage":{"last":{"inputTokens":100,"outputTokens":20},"total":{"totalTokens":120,"inputTokens":100,"outputTokens":20}}}}\n'
      # Malformed events must be ignored safely.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_r","turnId":"turn_2","tokenUsage":null}}\n'
      # Genuine resumed-turn step.
      printf '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_r","turnId":"turn_2","tokenUsage":{"last":{"inputTokens":30,"outputTokens":5,"cachedInputTokens":12},"total":{"totalTokens":155,"inputTokens":130,"outputTokens":25}}}}\n'
      printf '{"method":"item/completed","params":{"threadId":"thr_r","turnId":"turn_2","item":{"type":"agentMessage","text":"RESUMED_OK"}}}\n'
      printf '{"method":"turn/completed","params":{"threadId":"thr_r","turn":{"id":"turn_2","status":"completed"}}}\n'
      ;;
  esac
done
"#,
    );
    let turn = run
        .turn_with_binary(
            &resumed_codex,
            "next",
            Some("thr_r"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(turn.text, "RESUMED_OK");
    assert_eq!(
        turn.usage,
        Some(json!({"input":30,"output":5,"cachedInput":12}))
    );

    bridge.stop().await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn finder_path() {
    const SYSTEM: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
    // Isolate HOME and PATH from concurrent tests.
    if std::env::var_os("FINDER_PATH_TEST").is_none() {
        let home = tempfile::tempdir().unwrap();
        let local = home.path().join(".local/bin");
        std::fs::create_dir_all(&local).unwrap();
        write_script(&local, "child-tool", r#"echo "$PATH""#);
        for name in ["fake-claude", "fake-codex"] {
            write_script(&local, name, "echo local; child-tool");
            write_script(home.path(), name, "echo inherited; child-tool");
        }
        for (source, path) in [
            ("local", SYSTEM.to_owned()),
            ("inherited", format!("{}:{SYSTEM}", home.path().display())),
        ] {
            let done = home.path().join(format!("{source}.done"));
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", path)
                .env("FINDER_PATH_TEST", source)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "child test {source} failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
            assert!(
                stdout.contains("1 passed;") && done.exists(),
                "child test {source} did not run:\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );
        }
        return;
    }
    let home = std::env::var("HOME").unwrap();
    let path = std::env::var("PATH").unwrap();
    let source = std::env::var("FINDER_PATH_TEST").unwrap();
    let bridge = Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap();
    for (program, name) in [
        (Program::Claude, "fake-claude"),
        (Program::Codex, "fake-codex"),
    ] {
        let run = Run {
            program,
            space: Path::new(&home),
            bridge: &bridge,
        };
        let output = run
            .command_with_binary(Path::new(name), run.space, None)
            .unwrap()
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{name} failed: {:?}",
            output.status
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{source}\n{path}:{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin\n")
        );
    }
    bridge.stop().await;
    std::fs::write(Path::new(&home).join(format!("{source}.done")), "ok").unwrap();
}

#[tokio::test]
async fn program_ends_when_the_runner_is_gone() {
    // The helper ignores TERM, like a stuck tool would.
    let mut program = tokio::process::Command::new("/bin/sh")
        .args(["-c", "(trap '' TERM; sleep 60) & echo $!; wait"])
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(program.stdout.take().unwrap()).lines();
    let helper: i32 = lines.next_line().await.unwrap().unwrap().parse().unwrap();
    let mut guard = guard(program.id().unwrap()).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(program.try_wait().unwrap().is_none(), "guard acted early");

    // The kernel closes the runner's end of this pipe however the runner dies.
    drop(guard.stdin.take());
    tokio::time::timeout(Duration::from_secs(10), async {
        program.wait().await.unwrap();
        while unsafe { libc::kill(helper, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("program outlived the runner");
}
