//! How a program is started and heard, with a stand-in for each.
use super::*;

async fn bridge() -> Bridge {
    Bridge::start(Counter {
        calls: Arc::new(AtomicUsize::new(0)),
    })
    .await
    .unwrap()
}

/// Runs one turn of a stand-in program.
async fn turn(
    program: Program,
    agent: &Agent,
    space: &Path,
    body: &str,
    resume: Option<&str>,
) -> io::Result<Turn> {
    let script = write_script(space, "program", body);
    let bridge = bridge().await;
    let run = Run {
        program,
        space,
        bridge: &bridge,
        agent,
    };
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        run.turn_with_binary(&script, "hi", resume, CancellationToken::new()),
    )
    .await
    .expect("turn hung");
    bridge.stop().await;
    result
}

fn failure(result: io::Result<Turn>) -> String {
    result.expect_err("the turn should fail").to_string()
}

const RESULT: &str =
    r#"printf '{"type":"result","is_error":false,"session_id":"s1","result":"ok"}\n'"#;

/// A Codex that answers the handshake, then does `then` once the turn has started.
fn codex(dir: &Path, then: &str) -> String {
    format!(
        r#"printf '%s\n' "$@" > '{args}'
: > '{rpc}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{rpc}'
  case "$line" in
    *'"method":"initialize"'*) echo '{{"id":1,"result":{{}}}}' ;;
    *'"method":"thread/'*) echo '{{"id":2,"result":{{"thread":{{"id":"thr"}}}}}}' ;;
    *'"method":"turn/start"'*)
      echo '{{"id":3,"result":{{"turn":{{"id":"t1"}}}}}}'
      {then}
      ;;
  esac
done"#,
        args = dir.join("args").display(),
        rpc = dir.join("rpc").display(),
    )
}
const DONE: &str = r#"echo '{"method":"turn/completed","params":{"threadId":"thr","turn":{"id":"t1","status":"completed"}}}'"#;

fn lines(path: PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn configured(space: &Path, model: &str, options: &str) -> Agent {
    Agent {
        model: model.into(),
        options: Some(options.into()),
        ..plain(space)
    }
}

#[tokio::test]
async fn claude_gets_the_old_rights_model_and_effort() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let log = dir.path().join("args");
    let cwd = dir.path().join("cwd");
    let body = format!(
        "pwd -P > '{}'\nprintf '%s\\n' \"$@\" > '{}'\n{RESULT}",
        cwd.display(),
        log.display()
    );
    for effort in ["low", "max"] {
        let options = json!({"variant":"unused","effort":effort}).to_string();
        turn(
            Program::Claude,
            &configured(dir.path(), "opus", &options),
            dir.path(),
            &body,
            None,
        )
        .await
        .unwrap();
        let args = lines(log.clone());
        assert_eq!(after(&args, "--effort"), Some(effort));
        assert!(!args.iter().any(|arg| arg == "unused"));
    }
    let agent = configured(dir.path(), "opus", r#"{"effort":"high","variant":"max"}"#);
    for resume in [None, Some("s0")] {
        turn(Program::Claude, &agent, dir.path(), &body, resume)
            .await
            .unwrap();
        assert_eq!(
            PathBuf::from(std::fs::read_to_string(&cwd).unwrap().trim()),
            std::fs::canonicalize(dir.path()).unwrap()
        );
        let args = lines(log.clone());
        assert_eq!(after(&args, "--permission-mode"), Some("bypassPermissions"));
        assert_eq!(after(&args, "--model"), Some("opus"));
        assert_eq!(after(&args, "--effort"), Some("high"));
        for gone in ["--allowedTools", "--setting-sources", "--settings", "max"] {
            assert!(!args.iter().any(|a| a == gone), "{gone}: {args:?}");
        }
        assert_eq!(after(&args, "--resume"), resume);
        let named = after(&args, "--session-id");
        assert_eq!(named.is_some(), resume.is_none(), "{args:?}");
        if let Some(id) = named {
            assert_eq!((id.len(), id.matches('-').count()), (36, 4));
        }
    }
}

#[tokio::test]
async fn unusable_settings_leave_the_invocation_alone() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let log = dir.path().join("args");
    let body = format!("printf '%s\\n' \"$@\" > '{}'\n{RESULT}", log.display());
    for options in [
        r#"{"variant":"max"}"#,
        r#"{"effort":"ludicrous"}"#,
        r#"{"effort":3}"#,
        "{}",
        "[1]",
        "no",
    ] {
        turn(
            Program::Claude,
            &configured(dir.path(), "", options),
            dir.path(),
            &body,
            None,
        )
        .await
        .unwrap();
        let args = lines(log.clone());
        assert!(!args.iter().any(|a| a == "--effort" || a == "--model"));
    }
}

#[tokio::test]
async fn codex_gets_model_and_effort_on_a_fresh_start_and_a_resume() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    for (options, effort) in [
        (
            r#"{"model_reasoning_effort":"something-new","effort":"low"}"#,
            "something-new",
        ),
        (r#"{"model_reasoning_effort":"xhigh"}"#, "xhigh"),
        (r#"{"model_reasoning_effort":3.0}"#, "3"),
        (r#"{"model_reasoning_effort":true}"#, "true"),
    ] {
        let agent = configured(dir.path(), "gpt-x", options);
        for (resume, method) in [(None, "thread/start"), (Some("thr"), "thread/resume")] {
            turn(
                Program::Codex,
                &agent,
                dir.path(),
                &codex(dir.path(), DONE),
                resume,
            )
            .await
            .unwrap();
            let args = lines(dir.path().join("args"));
            assert_eq!(
                args[args.len() - 4..],
                [
                    "app-server",
                    "--stdio",
                    "-c",
                    &format!("model_reasoning_effort={effort}")
                ]
            );
            let rpc: Vec<Value> = lines(dir.path().join("rpc"))
                .iter()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            let sent: Vec<&str> = rpc.iter().map(|m| m["method"].as_str().unwrap()).collect();
            assert_eq!(sent, ["initialize", method, "turn/start"]);
            assert_eq!(rpc[1]["params"]["model"], "gpt-x");
            assert_eq!(rpc[1]["params"]["approvalPolicy"], "never");
            assert_eq!(rpc[1]["params"]["sandbox"], "workspace-write");
            assert_eq!(rpc[2]["params"]["approvalPolicy"], "never");
        }
    }
    turn(
        Program::Codex,
        &plain(dir.path()),
        dir.path(),
        &codex(dir.path(), DONE),
        None,
    )
    .await
    .unwrap();
    assert!(lines(dir.path().join("args")).ends_with(&["app-server".into(), "--stdio".into()]));
    assert!(!lines(dir.path().join("rpc"))[1].contains("\"model\""));
}

#[tokio::test]
async fn codex_questions_are_approved() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let answer = dir.path().join("answer");
    let then = format!(
        r#"echo '{{"id":99,"method":"item/commandExecution/requestApproval","params":{{}}}}'
      IFS= read -r reply; printf '%s' "$reply" > '{}'
      {DONE}"#,
        answer.display()
    );
    turn(
        Program::Codex,
        &plain(dir.path()),
        dir.path(),
        &codex(dir.path(), &then),
        None,
    )
    .await
    .unwrap();
    let reply: Value = serde_json::from_str(&std::fs::read_to_string(answer).unwrap()).unwrap();
    assert_eq!(reply, json!({"id":99,"result":{"outcome":"approve"}}));
}

#[tokio::test]
async fn broken_lines_are_skipped() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let noise = r#"printf 'not json {{{\n5\n[]\n"text"\n\377\n{"type":"mystery"}\n'"#;
    let claude = turn(
        Program::Claude,
        &plain(dir.path()),
        dir.path(),
        &format!("{noise}\n{RESULT}"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(claude.text, "ok");
    let spoken = codex(dir.path(), &format!("{noise}\n      {DONE}"));
    turn(
        Program::Codex,
        &plain(dir.path()),
        dir.path(),
        &spoken,
        None,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn only_is_error_makes_a_claude_result_a_failure() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let turn = |body: &'static str| {
        let space = dir.path();
        async move { turn(Program::Claude, &plain(space), space, body, None).await }
    };
    let done = turn(
        r#"printf '{"type":"result","subtype":"error_max_turns","is_error":false,"session_id":"s1"}\n'"#,
    )
    .await
    .unwrap();
    assert_eq!((done.id.as_str(), done.text.as_str()), ("s1", ""));
    assert_eq!(
        failure(turn(r#"printf '{"type":"result","is_error":true}\n'"#).await),
        "Claude run failed"
    );
    // No result and no complaint: the old app did not call that a failure.
    let silent = turn("read line; exit 3").await.unwrap();
    assert_eq!((silent.id.len(), silent.text.as_str()), (36, ""));
}

#[tokio::test]
async fn claude_stderr_fails_the_turn_and_says_why() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let body = format!("echo 'API Error: rate_limit_error' >&2\necho >&2\n{RESULT}");
    let result = turn(Program::Claude, &plain(dir.path()), dir.path(), &body, None).await;
    assert_eq!(failure(result), "API Error: rate_limit_error");

    let body = r#"printf '{"type":"result","is_error":true,"result":"Not logged in"}\n'
echo 'and more' >&2"#;
    let result = turn(Program::Claude, &plain(dir.path()), dir.path(), body, None).await;
    assert_eq!(failure(result), "Not logged in\nand more");

    // A program that complains and then hangs is stopped.
    let started = std::time::Instant::now();
    let body = "echo 'fetch failed' >&2\nsleep 60";
    let result = turn(Program::Claude, &plain(dir.path()), dir.path(), body, None).await;
    assert_eq!(failure(result), "fetch failed");
    assert!(started.elapsed() < Duration::from_secs(10));

    // No trailing newline and invalid UTF-8 on stderr still surface cleanly on exit.
    let body = format!("printf 'bad \\377 tail' >&2\n{RESULT}");
    let said = failure(turn(Program::Claude, &plain(dir.path()), dir.path(), &body, None).await);
    assert_eq!(said, "bad \u{fffd} tail");

    // A helper holding stdout and stderr open does not hang or outlive a finished turn.
    let pgid_file = dir.path().join("helper-pgid");
    let body = format!(
        "echo $$ > '{}'\n(trap '' TERM; exec sleep 60) &\n{RESULT}",
        pgid_file.display()
    );
    let done = turn(Program::Claude, &plain(dir.path()), dir.path(), &body, None)
        .await
        .unwrap();
    assert_eq!(done.text, "ok");
    let pgid: i32 = std::fs::read_to_string(&pgid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_group_dead(pgid));
}

#[tokio::test]
async fn endless_stderr_neither_blocks_the_program_nor_grows() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let body = codex(
        dir.path(),
        &format!(
            "head -c 4000000 /dev/zero | tr '\\0' x >&2\n      printf '\\n401 Unauthorized\\n' >&2\n      echo done > '{}'\n      exit 1",
            dir.path().join("wrote").display()
        ),
    );
    let said = failure(turn(Program::Codex, &plain(dir.path()), dir.path(), &body, None).await);
    assert!(dir.path().join("wrote").exists());
    assert!(said.ends_with("\n401 Unauthorized"), "{}", said.len());
    assert!(said.len() <= STDERR_KEPT);
}

#[tokio::test]
async fn codex_quotes_stderr_only_when_it_ends_badly() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let noisy = "for n in 1 2 3 4 5 6 7; do echo \"  line $n  \" >&2; echo >&2; done";
    let run = |then: String| {
        let body = codex(dir.path(), &then);
        let space = dir.path();
        async move { turn(Program::Codex, &plain(space), space, &body, None).await }
    };
    run(format!("{noisy}\n      {DONE}")).await.unwrap();
    assert_eq!(
        failure(run(format!("{noisy}\n      exit 2")).await),
        "line 3\nline 4\nline 5\nline 6\nline 7"
    );
    run(format!("{noisy}\n      exit 0")).await.unwrap();
    run("exit 2".into()).await.unwrap();

    // A helper holding stdout and stderr open must not hang Codex on crash or outlive it.
    let pgid_file = dir.path().join("codex-pgid");
    let crash_with_helper = format!(
        "echo $$ > '{}'\n      (trap '' TERM; exec sleep 60) &\n      echo '401 Unauthorized' >&2\n      exit 1",
        pgid_file.display()
    );
    assert_eq!(failure(run(crash_with_helper).await), "401 Unauthorized");
    let pgid: i32 = std::fs::read_to_string(&pgid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_group_dead(pgid));
}

#[tokio::test]
async fn codex_errors_read_as_they_did() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let run = |body: String| {
        let space = dir.path();
        async move { turn(Program::Codex, &plain(space), space, &body, None).await }
    };
    let exits = "read line; echo 'not signed in' >&2; exit 7".to_string();
    assert_eq!(
        failure(run(exits).await),
        "codex app-server exited (code: 7)"
    );
    let refuses = r#"read line; echo '{"id":1,"error":{"message":"bad model"}}'; sleep 5"#;
    assert_eq!(failure(run(refuses.into()).await), "bad model");
    // Every reported error counts, and the program need not finish the turn.
    let started = std::time::Instant::now();
    let report = r#"echo '{"method":"error","params":{"willRetry":true,"error":{"message":"again"}}}'
      echo '{"method":"error","params":{"error":{"message":"omitted willRetry"}}}'
      echo '{"method":"error","params":{"willRetry":false,"error":{"message":"failed to connect"}}}'
      echo '{"method":"error","params":{"willRetry":false,"error":{"message":"401 Unauthorized"}}}'"#;
    assert_eq!(
        failure(run(codex(dir.path(), report)).await),
        "failed to connect\n401 Unauthorized"
    );
    assert!(started.elapsed() < Duration::from_secs(10));

    // A turn that ends as failed without a prior method:"error" surfaces its reason or a fallback.
    let failed_with_msg = r#"echo '{"method":"turn/completed","params":{"threadId":"thr","turn":{"id":"t1","status":"failed","error":{"message":"context_length_exceeded"}}}}'"#;
    assert_eq!(
        failure(run(codex(dir.path(), failed_with_msg)).await),
        "context_length_exceeded"
    );
    let failed_silent = r#"echo '{"method":"turn/completed","params":{"threadId":"thr","turn":{"id":"t1","status":"failed"}}}'"#;
    assert_eq!(
        failure(run(codex(dir.path(), failed_silent)).await),
        "Codex turn failed"
    );
}

#[tokio::test]
async fn a_cancelled_turn_stays_cancelled_despite_output_on_exit() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let ready = dir.path().join("ready");
    let bridge = bridge().await;
    let agent = plain(dir.path());

    for (program, body) in [
        (
            Program::Claude,
            format!(
                r#"trap 'echo "Not logged in" >&2; exit 1' TERM
touch '{}'
while :; do sleep 1; done"#,
                ready.display()
            ),
        ),
        (
            Program::Codex,
            codex(
                dir.path(),
                &format!(
                    r#"trap 'echo "401 Unauthorized" >&2; exit 1' TERM
      touch '{}'
      while :; do sleep 1; done"#,
                    ready.display()
                ),
            ),
        ),
    ] {
        let _ = std::fs::remove_file(&ready);
        let script = write_script(dir.path(), "cancel-noisy", &body);
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let flag = ready.clone();
        let stopper = tokio::spawn(async move {
            while !flag.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            trigger.cancel();
        });
        let run = Run {
            program,
            space: dir.path(),
            bridge: &bridge,
            agent: &agent,
        };
        let err = tokio::time::timeout(
            Duration::from_secs(10),
            run.turn_with_binary(&script, "hi", None, cancel),
        )
        .await
        .expect("cancel hung")
        .unwrap_err();
        stopper.await.unwrap();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted, "{err}");
    }
    bridge.stop().await;
}

#[tokio::test]
async fn each_login_has_its_own_folder_in_the_agents_space() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let working = dir.path().join("tasks/one");
    std::fs::create_dir_all(&working).unwrap();
    let env = dir.path().join("env");
    let body = format!("env > '{}'\n{RESULT}", env.display());
    for (own, program, name, folder) in [
        (false, Program::Claude, "CLAUDE_CONFIG_DIR", None),
        (true, Program::Claude, "CLAUDE_CONFIG_DIR", Some(".claude")),
        (false, Program::Codex, "CODEX_HOME", Some(".codex-owner")),
        (true, Program::Codex, "CODEX_HOME", Some(".codex")),
    ] {
        let agent = Agent {
            own_login: own,
            ..plain(dir.path())
        };
        let body = match program {
            Program::Claude => body.clone(),
            Program::Codex => format!("env > '{}'\n{}", env.display(), codex(dir.path(), DONE)),
        };
        turn(program, &agent, &working, &body, None).await.unwrap();
        let prefix = format!("{name}=");
        let set = lines(env.clone())
            .iter()
            .find_map(|l| l.strip_prefix(&prefix).map(PathBuf::from));
        assert_eq!(set, folder.map(|f| dir.path().join(f)));
        if let Some(f) = folder {
            let mode = std::fs::metadata(dir.path().join(f))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "{f} must not be readable by other users");
        }
        assert_eq!(
            folder.is_some_and(|f| dir.path().join(f).join("auth.json").is_symlink()),
            folder == Some(".codex-owner")
        );
    }
}

/// Runs this test again in its own process, with only the given environment.
fn alone(env: &[(&str, &std::ffi::OsStr)]) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env_clear()
        .env("ALONE", "1")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && out.contains("1 passed;"),
        "{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn programs_get_the_old_environment_and_no_secrets() {
    if std::env::var_os("ALONE").is_none() {
        let home = hyperidle_domain::temp::TempDir::new().unwrap();
        let mut env: Vec<(&str, &std::ffi::OsStr)> = [
            "PATH",
            "LANG",
            "USER",
            "LOGNAME",
            "DATABASE_URL",
            "HYPERIDLE_API_KEY",
            "HYPERIDLE_SERVER_URL",
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
        ]
        .map(|n| (n, "/usr/bin:/bin".as_ref()))
        .to_vec();
        env.push(("HOME", home.path().as_os_str()));
        env.push(("TMPDIR", "/tmp".as_ref()));
        env.push(("CODEX_HOME", "".as_ref()));
        return alone(&env);
    }
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let env = dir.path().join("env");
    let dump = format!("env > '{}'", env.display());
    let names = || {
        let mut names: Vec<String> = lines(env.clone())
            .iter()
            .filter_map(|l| l.split_once('=').map(|(n, _)| n.to_owned()))
            // The shell that stands in for the program adds these itself.
            .filter(|n| !["PWD", "SHLVL", "_", "OLDPWD"].contains(&n.as_str()))
            .collect();
        names.sort();
        names
    };
    let agent = plain(dir.path());
    turn(
        Program::Claude,
        &agent,
        dir.path(),
        &format!("{dump}\n{RESULT}"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(names(), ["HOME", "LANG", "LOGNAME", "PATH", "USER"]);
    let body = format!("{dump}\n{}", codex(dir.path(), DONE));
    turn(Program::Codex, &agent, dir.path(), &body, None)
        .await
        .unwrap();
    assert_eq!(
        names(),
        ["CODEX_HOME", "HOME", "HYPERIDLE_MCP_TOKEN", "LANG", "PATH"]
    );
    // An empty CODEX_HOME is taken as it is, as before.
    assert_eq!(
        std::fs::read_link(dir.path().join(".codex-owner/auth.json")).unwrap(),
        Path::new("auth.json")
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn programs_are_found_on_the_login_shells_path() {
    if std::env::var_os("ALONE").is_none() {
        let home = hyperidle_domain::temp::TempDir::new().unwrap();
        let tools = home.path().join("shell tools");
        std::fs::create_dir_all(&tools).unwrap();
        write_script(&tools, "claude", r#"echo "$PATH""#);
        let shell = write_script(
            home.path(),
            "login-shell",
            &format!(
                "export PATH=\"{}:$PATH\"\n/bin/sh -c \"$2\"",
                tools.display()
            ),
        );
        return alone(&[
            ("HOME", home.path().as_os_str()),
            ("SHELL", shell.as_os_str()),
            ("PATH", "/usr/bin:/bin".as_ref()),
        ]);
    }
    crate::shell_path::enrich();
    let home = std::env::var("HOME").unwrap();
    let bridge = bridge().await;
    let agent = plain(Path::new(&home));
    let run = Run {
        program: Program::Claude,
        space: Path::new(&home),
        bridge: &bridge,
        agent: &agent,
    };
    let private = hyperidle_domain::temp::TempDir::new().unwrap();
    let output = run
        .command_with_binary(Path::new("claude"), run.space, None, "s1", private.path())
        .unwrap()
        .output()
        .await
        .unwrap();
    let path = String::from_utf8(output.stdout).unwrap();
    assert!(
        path.starts_with(&format!("{home}/shell tools:/usr/bin:/bin")),
        "{path}"
    );
    bridge.stop().await;
}

#[tokio::test]
async fn failed_turns_keep_their_token_usage() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let agent = plain(dir.path());
    let claude_err = turn(
        Program::Claude,
        &agent,
        dir.path(),
        r#"IFS= read -r _
printf '%s\n' '{"type":"result","is_error":true,"session_id":"s1","result":"rate limit","usage":{"input_tokens":12,"output_tokens":4}}'"#,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(claude_err.to_string(), "rate limit");
    assert_eq!(
        crate::error_usage(&claude_err).map(crate::Usage::json),
        Some(serde_json::json!({"input": 12, "output": 4}))
    );

    let codex_body = codex(
        dir.path(),
        r#"printf '%s\n' '{"method":"thread/tokenUsage/updated","params":{"threadId":"thr","turnId":"t1","tokenUsage":{"total":{"inputTokens":20,"outputTokens":7},"last":{"inputTokens":20,"outputTokens":7}}}}'
printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thr","turn":{"id":"t1","status":"failed","error":{"message":"failed to connect"}}}}'"#,
    );
    let codex_err = turn(Program::Codex, &agent, dir.path(), &codex_body, None)
        .await
        .unwrap_err();
    assert_eq!(codex_err.to_string(), "failed to connect");
    assert_eq!(
        crate::error_usage(&codex_err).map(crate::Usage::json),
        Some(serde_json::json!({"input": 20, "output": 7}))
    );
}

#[tokio::test]
async fn a_stopped_program_gets_the_old_time_to_end_and_less_when_the_runner_quits() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let ready = dir.path().join("ready");
    let script = write_script(
        dir.path(),
        "stubborn",
        &format!(
            "trap '' TERM\ntouch '{}'\nwhile :; do sleep 1; done",
            ready.display()
        ),
    );
    let bridge = bridge().await;
    let agent = plain(dir.path());
    for (program, quit_after, least, most) in [
        (Program::Claude, None, 5_000, 8_000),
        (Program::Codex, None, 3_000, 5_000),
        (Program::Claude, Some(0), 1_500, 2_900),
        // Quitting while a 5 s stop is already running shortens it to the remaining QUIT_GRACE,
        // and kills immediately once QUIT_GRACE has already elapsed.
        (Program::Claude, Some(400), 1_500, 2_900),
        (Program::Claude, Some(1_600), 1_550, 2_800),
    ] {
        let _ = std::fs::remove_file(&ready);
        let (cancel, quit) = (CancellationToken::new(), CancellationToken::new());
        let (input, inbox) = tokio::sync::mpsc::unbounded_channel::<Input>();
        let steer = Steer {
            gate: crate::returns::Gate::new(None, false, "a"),
            inbox,
            open: Default::default(),
            started: None,
            quit: quit.clone(),
        };
        let run = Run {
            program,
            space: dir.path(),
            bridge: &bridge,
            agent: &agent,
        };
        let stop = async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if quit_after == Some(0) {
                quit.cancel();
            }
            cancel.cancel();
            let started = std::time::Instant::now();
            if let Some(delay) = quit_after.filter(|&d| d > 0) {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                quit.cancel();
            }
            started
        };
        let (result, stopped) = tokio::join!(
            run.steered(&script, "hi", None, cancel.clone(), steer),
            stop
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let took = stopped.elapsed().as_millis();
        assert!(
            (least..most).contains(&took),
            "{program:?} {quit_after:?}: {took}ms"
        );
        drop(input);
    }

    // A program that ends by itself does not wait for stop_grace.
    for (program, body) in [
        (Program::Claude, RESULT.to_owned()),
        (Program::Codex, codex(dir.path(), DONE)),
    ] {
        let started = std::time::Instant::now();
        turn(program, &agent, dir.path(), &body, None)
            .await
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{program:?} self-exit waited {:?}",
            started.elapsed()
        );
    }
    bridge.stop().await;
}

#[tokio::test]
async fn a_program_that_is_not_there_is_named() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let bridge = bridge().await;
    let run = Run {
        program: Program::Claude,
        space: dir.path(),
        bridge: &bridge,
        agent: &plain(dir.path()),
    };
    let gone = run
        .turn_with_binary(&dir.path().join("claude"), "hi", None, Default::default())
        .await;
    assert_eq!(
        failure(gone),
        "CliHarnessAdapter: binary not found — 'claude' is not installed or not on PATH"
    );
    bridge.stop().await;
}
