//! A run that is spoken to while it works, waits for its answer and is reminded to hand in, with
//! a stand-in for each program.
use super::*;
use crate::returns::{Gate, NotReturned};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use tokio::sync::{mpsc, oneshot};

struct Running {
    dir: hyperidle_domain::temp::TempDir,
    input: mpsc::UnboundedSender<Input>,
    gate: Gate,
    cancel: CancellationToken,
    open: Arc<AtomicBool>,
    native: oneshot::Receiver<String>,
    turn: JoinHandle<io::Result<Turn>>,
}

async fn start(program: Program, gate: Gate, body: &str) -> Running {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let script = write_script(dir.path(), "program", body);
    let bridge = Bridge::open(
        Counter {
            calls: Arc::new(AtomicUsize::new(0)),
        },
        Some(gate.clone()),
    )
    .await
    .unwrap();
    let (input, inbox) = mpsc::unbounded_channel();
    let (started, native) = oneshot::channel();
    let open = Arc::new(AtomicBool::new(false));
    let steer = Steer {
        gate: gate.clone(),
        inbox,
        open: open.clone(),
        started: Some(started),
        quit: Default::default(),
    };
    let cancel = CancellationToken::new();
    let (space, stopping) = (dir.path().to_owned(), cancel.clone());
    let turn = tokio::spawn(async move {
        let run = Run {
            program,
            space: &space,
            bridge: &bridge,
            agent: &Default::default(),
        };
        let result = run.steered(&script, "hi", None, stopping, steer).await;
        bridge.stop().await;
        result
    });
    Running {
        dir,
        input,
        gate,
        cancel,
        open,
        native,
        turn,
    }
}

impl Running {
    /// Whether the program took it.
    async fn say(&self, text: &str, answer: bool) -> bool {
        let (reply, taken) = std::sync::mpsc::channel();
        let input = Input {
            text: text.into(),
            answer,
            reply,
        };
        if self.input.send(input).is_err() {
            return false;
        }
        tokio::task::spawn_blocking(move || taken.recv_timeout(Duration::from_secs(10)))
            .await
            .unwrap()
            == Ok(true)
    }
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
    async fn until(&self, name: &str, text: &str) {
        for _ in 0..500 {
            if self.read(name).contains(text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never saw {text:?} in {name}: {}", self.read(name));
    }
    async fn still_running(&self) -> bool {
        tokio::time::sleep(Duration::from_millis(700)).await;
        !self.turn.is_finished()
    }
    async fn end(self) -> io::Result<Turn> {
        tokio::time::timeout(Duration::from_secs(20), self.turn)
            .await
            .expect("turn hung")
            .unwrap()
    }
}

fn task() -> Gate {
    Gate::new(Some("t"), true, "a")
}
fn conversation() -> Gate {
    Gate::new(None, true, "a")
}
fn hand_in(gate: &Gate) {
    gate.observe("edit_task", &json!({"id":"t","state":"done"}));
    gate.observe("send_message", &json!({"text":"done"}));
}
fn ask(gate: &Gate) {
    gate.observe("send_message", &json!({"questionnaire":{}}));
}
fn not_returned(result: io::Result<Turn>) -> NotReturned {
    *result
        .expect_err("the run did not hand in")
        .into_inner()
        .expect("typed")
        .downcast::<NotReturned>()
        .expect("not returned")
}
fn lines(log: &str) -> Vec<Value> {
    log.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A Claude Code that answers each line it is given with what `then` prints for its number `$n`,
/// and notes when its input ends.
fn claude(then: &str) -> String {
    format!(
        r#"printf '%s\n' "$@" > args
: > in
result() {{ printf '{{"type":"result","is_error":false,"session_id":"sess","result":"%s","usage":{{"input_tokens":10,"output_tokens":1}}}}\n' "$1"; }}
n=0
while IFS= read -r line; do
  n=$((n+1))
  printf '%s\n' "$line" >> in
  {then}
done
echo eof > eof"#
    )
}

#[tokio::test]
async fn claude_gets_its_messages_as_lines_and_its_input_ends_with_the_result() {
    let gate = conversation();
    hand_in(&gate);
    // The result comes only once the second message is in.
    let run = start(
        Program::Claude,
        gate,
        &claude(r#"if [ $n = 2 ]; then result one; result two; fi"#),
    )
    .await;
    run.until("in", "hi").await;
    assert!(run.say("and this", false).await, "delivered mid-run");
    run.until("eof", "eof").await;
    let sent = lines(&run.read("in"));
    let line = |text| json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}});
    assert_eq!(sent, [line("hi"), line("and this")]);
    for arg in ["--input-format", "--replay-user-messages", "--settings"] {
        assert!(run.read("args").contains(arg), "{arg}");
    }
    assert!(
        run.read(".claude/settings.json")
            .contains("return-check.sh")
    );
    let turn = run.end().await.unwrap();
    assert_eq!((turn.id.as_str(), turn.text.as_str()), ("sess", "two"));
    assert_eq!(
        turn.usage.map(crate::Usage::json),
        Some(json!({"input":20,"output":2}))
    );
}

#[tokio::test]
async fn a_waiting_claude_stays_open_takes_the_answer_and_then_has_to_hand_in() {
    let gate = task();
    ask(&gate);
    let mut run = start(Program::Claude, gate, &claude(r#"result "turn $n""#)).await;
    assert_eq!((&mut run.native).await.unwrap().len(), 36);
    assert!(run.still_running().await, "it waits for the answer");
    assert!(run.read("eof").is_empty());
    assert!(run.open.load(Ordering::Acquire));

    // A message leaves a question open: the program reads it and keeps waiting.
    assert!(run.say("by the way", false).await);
    assert!(run.still_running().await);

    assert!(run.say("A human answered", true).await);
    assert!(!run.gate.waiting());
    run.until("eof", "eof").await;
    let answered = run.read("in");
    assert!(answered.contains("A human answered"), "{answered}");
    // It never handed in, and the wait is over.
    let failed = not_returned(run.end().await);
    assert_eq!(
        failed.usage.map(crate::Usage::json),
        Some(json!({"input":30,"output":3}))
    );
}

#[tokio::test]
async fn nothing_reaches_a_claude_that_is_closing() {
    let gate = conversation();
    hand_in(&gate);
    let run = start(
        Program::Claude,
        gate,
        r#"IFS= read -r line
printf '{"type":"result","session_id":"s","result":"ok"}\n'
cat > /dev/null
: > closed
sleep 1"#,
    )
    .await;
    for _ in 0..500 {
        if run.dir.path().join("closed").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!run.say("too late", false).await);
    assert!(!run.open.load(Ordering::Acquire));
    run.end().await.unwrap();

    // A child that exits early (closing stdin before emitting a result) refuses deliver cleanly.
    let gate = conversation();
    hand_in(&gate);
    let gone = start(Program::Claude, gate, "IFS= read -r _\nexit 0").await;
    // The run has to see that the program left, however long leaving takes.
    for _ in 0..500 {
        if gone.turn.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!gone.say("after exit", false).await);
    gone.end().await.unwrap();
}

#[tokio::test]
async fn claude_is_reminded_by_its_hook_twice_and_then_ends_not_returned() {
    // Stops the way Claude Code does: only once the hook lets it.
    let run = start(
        Program::Claude,
        task(),
        &claude(
            r#": > reminders
  while ! .claude/return-check.sh 2>> reminders; do echo >> reminders; done
  result stopped"#,
        ),
    )
    .await;
    run.until("eof", "eof").await;
    let said = run.read("reminders");
    assert_eq!(
        said.matches("You have not yet returned your work").count(),
        2
    );
    assert_eq!(
        said.matches("mcp__hyperidle__edit_task").count(),
        2,
        "{said}"
    );
    not_returned(run.end().await);
}

#[tokio::test]
async fn a_waiting_run_is_let_stop_by_the_hook() {
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Claude,
        gate,
        &claude(
            r#".claude/return-check.sh 2> reminders && echo let >> reminders
  result asked"#,
        ),
    )
    .await;
    run.until("reminders", "let").await;
    assert_eq!(run.read("reminders").trim(), "let");
    run.cancel.cancel();
    assert_eq!(
        run.end().await.unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

#[tokio::test]
async fn the_return_route_wants_the_exact_bearer_and_answers_with_the_reminder_or_nothing() {
    let gate = conversation();
    let bridge = Bridge::open(
        Counter {
            calls: Arc::new(AtomicUsize::new(0)),
        },
        Some(gate),
    )
    .await
    .unwrap();
    let url = bridge.url.strip_prefix("http://").unwrap();
    let (addr, path) = url.split_once('/').unwrap();
    let path = format!("/{path}/return-status");
    let token = bridge.token.clone();
    let bearer = format!("Bearer {token}");
    let post = async |sent: &str| {
        http_request(addr, "POST", &path, &[("Authorization", sent)], "{}")
            .await
            .unwrap()
    };
    let bad_bearers = [
        String::new(),
        "Bearer nope".into(),
        token.clone(),
        format!("Basic {token}"),
        format!("Bearer prefix-{token}"),
        format!("Bearer {token}-suffix"),
        format!("bearer {token}"),
    ];
    for wrong in &bad_bearers {
        assert_eq!(post(wrong).await.0, 401);
    }
    // Twice: as the hook itself asks, whose curl is told no key on its command line.
    let space = hyperidle_domain::temp::TempDir::new().unwrap();
    returns::install_hook(space.path(), &bridge.url, &bearer).unwrap();
    let curl = "printf '%s\\n' \"$@\" >args\nexec /usr/bin/curl \"$@\"";
    write_script(space.path(), "curl", curl);
    std::fs::write(space.path().join(".curlrc"), "verbose\n").unwrap();
    let hook = async |trace: bool| {
        let mut cmd = Command::new(".claude/return-check.sh");
        cmd.env("CURL_HOME", space.path())
            .current_dir(space.path())
            .env("PATH", format!("{}:/usr/bin:/bin", space.path().display()));
        if trace {
            cmd.env("SHELLOPTS", "xtrace:verbose");
        }
        let run = cmd.output().await.unwrap();
        (run.status.code(), String::from_utf8(run.stderr).unwrap())
    };
    for trace in [false, true] {
        let (code, said) = hook(trace).await;
        assert_eq!(code, Some(2));
        assert!(!said.contains(&token));
        assert!(said.contains("mcp__hyperidle__send_message"), "{said}");
    }
    let args = std::fs::read_to_string(space.path().join("args")).unwrap();
    assert!(args.contains(&bridge.url) && !args.contains(&token));
    let (status, _, body) = post(&bearer).await;
    assert_eq!((status, body.as_str()), (200, ""));
    // A failed request is not a reminder. The runner still checks the gate at turn end.
    write_script(space.path(), "curl", "cat >&2; exit 7");
    let (code, said) = hook(false).await;
    assert_eq!(code, Some(0));
    assert!(said.is_empty());
    // Evil Host, evil Origin, and duplicate Authorization headers are rejected on return-status.
    for raw in [
        format!(
            "POST {path} HTTP/1.1\r\nHost: evil.test\r\nAuthorization: {bearer}\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
        format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.test\r\nAuthorization: {bearer}\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
        format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {bearer}\r\nAuthorization: Bearer wrong\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    ] {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(
            reply.starts_with("HTTP/1.1 403") || reply.starts_with("HTTP/1.1 401"),
            "{raw:?} => {reply}"
        );
    }
    let addr = addr.to_owned();
    bridge.stop().await;
    assert!(
        http_request(&addr, "POST", &path, &[("Authorization", &bearer)], "{}")
            .await
            .is_err()
    );
}

/// A Codex that runs `on_turn` for each turn `$n` and `on_steer` for each steering message. A
/// turn ends with `finish`.
fn codex(on_turn: &str, on_steer: &str) -> String {
    format!(
        r#": > rpc
n=0
total=0
finish() {{
  total=$((total+11))
  printf '{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thr","turnId":"t%s","tokenUsage":{{"last":{{"inputTokens":10,"outputTokens":1}},"total":{{"totalTokens":%s}}}}}}}}\n' $n $total
  printf '{{"method":"turn/completed","params":{{"threadId":"thr","turn":{{"id":"t%s","status":"completed"}}}}}}\n' $n
}}
while IFS= read -r line; do
  printf '%s\n' "$line" >> rpc
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) echo "{{\"id\":$id,\"result\":{{}}}}" ;;
    *'"method":"thread/'*) echo "{{\"id\":$id,\"result\":{{\"thread\":{{\"id\":\"thr\"}}}}}}" ;;
    *'"method":"turn/start"'*)
      n=$((n+1))
      {on_turn}
      ;;
    *'"method":"turn/steer"'*)
      {on_steer}
      ;;
  esac
done"#
    )
}
const STARTED: &str = r#"echo "{\"id\":$id,\"result\":{\"turn\":{\"id\":\"t$n\"}}}""#;

/// What each `turn/start` and `turn/steer` carried.
fn asked(run: &Running, method: &str) -> Vec<Value> {
    lines(&run.read("rpc"))
        .into_iter()
        .filter(|v| v["method"] == method)
        .map(|v| v["params"].clone())
        .collect()
}

#[tokio::test]
async fn codex_is_steered_while_its_turn_runs() {
    let gate = conversation();
    hand_in(&gate);
    let run = start(
        Program::Codex,
        gate,
        &codex(
            STARTED,
            r#"case "$line" in
        *refuse*) echo "{\"id\":$id,\"error\":{\"message\":\"no\"}}" ;;
        *) echo "{\"id\":$id,\"result\":{}}"; finish ;;
      esac"#,
        ),
    )
    .await;
    run.until("rpc", "turn/start").await;
    for _ in 0..500 {
        if run.open.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!run.say("refuse me", false).await, "the program said no");
    assert!(run.say("steer me", false).await);
    assert_eq!(
        asked(&run, "turn/steer")[1],
        json!({"threadId":"thr","expectedTurnId":"t1","input":[{"type":"text","text":"steer me"}]})
    );
    assert_eq!(
        run.end().await.unwrap().usage.map(crate::Usage::json),
        Some(json!({"input":10,"output":1}))
    );
}

#[tokio::test]
async fn a_waiting_codex_keeps_its_thread_and_the_answer_starts_a_turn() {
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Codex,
        gate,
        &codex(&format!("{STARTED}\n      finish"), ""),
    )
    .await;
    run.until("rpc", "turn/start").await;
    assert!(run.still_running().await);
    assert_eq!(
        asked(&run, "turn/start").len(),
        1,
        "not forced while it waits"
    );

    assert!(run.say("A human answered", true).await);
    // The wait is over, so it is reminded again, twice.
    let failed = not_returned(run.end().await);
    assert_eq!(
        failed.usage.map(crate::Usage::json),
        Some(json!({"input":40,"output":4}))
    );
}

#[tokio::test]
async fn codex_is_reminded_in_the_same_process_and_handing_in_ends_it() {
    let run = start(
        Program::Codex,
        task(),
        &codex(
            &format!("{STARTED}\n      if [ $n = 2 ]; then while [ ! -e handed ]; do sleep 0.05; done; fi\n      finish"),
            "",
        ),
    )
    .await;
    run.until("rpc", "mcp__hyperidle__edit_task").await;
    hand_in(&run.gate);
    std::fs::write(run.dir.path().join("handed"), "").unwrap();
    assert_eq!(
        asked(&run, "turn/start")[1],
        json!({"threadId":"thr","approvalPolicy":"never","input":[{"type":"text","text":
            task().push("mcp__hyperidle__").unwrap()}]})
    );
    let turn = run.end().await.unwrap();
    assert_eq!(
        turn.usage.map(crate::Usage::json),
        Some(json!({"input":20,"output":2}))
    );
}

#[tokio::test]
async fn an_answer_codex_refuses_is_not_taken_and_the_run_still_waits() {
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Codex,
        gate,
        &codex(
            &format!(
                r#"if [ $n = 1 ]; then {STARTED}; finish; else echo "{{\"id\":$id,\"error\":{{\"message\":\"no\"}}}}"; fi"#
            ),
            "",
        ),
    )
    .await;
    run.until("rpc", "turn/start").await;
    assert!(run.still_running().await);
    assert!(!run.say("answer", true).await);
    assert!(run.gate.waiting());
    assert!(run.still_running().await);
    run.cancel.cancel();
    assert_eq!(
        run.end().await.unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

#[tokio::test]
async fn a_codex_that_exits_while_it_waits_is_finished() {
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Codex,
        gate,
        &codex(&format!("{STARTED}\n      finish\n      exit 0"), ""),
    )
    .await;
    assert!(!run.dir.path().join(".claude").exists());
    assert!(!run.dir.path().join(".codex/hooks.json").exists());
    run.end().await.unwrap();
}

#[tokio::test]
async fn large_claude_input_never_deadlocks_stdout_and_stop_still_works() {
    let gate = conversation();
    hand_in(&gate);
    // Reads first prompt, writes >200 KB to stdout BEFORE reading the second stdin line.
    let run = start(
        Program::Claude,
        gate,
        r#"IFS= read -r _
: > ready
awk 'BEGIN { for (i=0; i<3000; i++) printf "{\"type\":\"system\",\"pad\":\"%080d\"}\n", i }'
IFS= read -r second
printf '%s\n' "$second" > got.tmp && mv got.tmp got
printf '{"type":"result","is_error":false,"session_id":"s","result":"done"}\n'"#,
    )
    .await;
    for _ in 0..500 {
        if run.dir.path().join("ready").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let big = "x".repeat(200_000);
    assert!(run.say(&big, false).await);
    run.until("got", "xxxx").await;
    assert!(run.read("got").len() > 200_000);
    let turn = run.end().await.unwrap();
    assert_eq!(turn.text, "done");

    // Stop still works even when Claude stops reading stdin completely.
    let gate = task();
    ask(&gate);
    let stuck = start(
        Program::Claude,
        gate,
        r#"IFS= read -r _
: > stuck
sleep 60"#,
    )
    .await;
    for _ in 0..500 {
        if stuck.dir.path().join("stuck").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(stuck.say(&big, false).await);
    stuck.cancel.cancel();
    assert_eq!(
        stuck.end().await.unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
}

#[tokio::test]
async fn claude_failed_result_while_waiting_ends_with_error_and_second_turn_wait_succeeds() {
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Claude,
        gate,
        r#"IFS= read -r _
printf '{"type":"result","is_error":true,"session_id":"s","result":"rate limit","usage":{"input_tokens":7,"output_tokens":2}}\n'
cat > /dev/null"#,
    )
    .await;
    let err = run.end().await.unwrap_err();
    assert!(err.to_string().contains("rate limit"), "{err}");
    assert_eq!(
        crate::error_usage(&err).map(crate::Usage::json),
        Some(json!({"input":7,"output":2}))
    );

    // Not waiting on turn 1 -> message delivered -> result 1 closes stdin -> turn 2 asks -> Ok.
    let gate = task();
    let run = start(
        Program::Claude,
        gate.clone(),
        &claude(
            r#"if [ $n = 1 ]; then
    while [ ! -e sent ]; do sleep 0.02; done
    result first
  else
    while [ ! -e asked ]; do sleep 0.02; done
    result second
  fi"#,
        ),
    )
    .await;
    run.until("in", "hi").await;
    assert!(run.say("now ask", false).await);
    std::fs::write(run.dir.path().join("sent"), "").unwrap();
    run.until("in", "now ask").await;
    // Only once the first result is heard does the input end.
    while run.open.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    ask(&gate);
    std::fs::write(run.dir.path().join("asked"), "").unwrap();
    let turn = run.end().await.unwrap();
    assert_eq!(turn.text, "second");
}

#[tokio::test]
async fn codex_steer_refused_after_turn_completed_restores_wait_and_reminder_takes_message() {
    // Turn 1 asks, then answer arrives as turn/steer right before turn/completed, and Codex
    // sends turn/completed BEFORE the error reply to turn/steer. Waiting must be restored so
    // the run stays held instead of forcing a reminder.
    let gate = task();
    ask(&gate);
    let run = start(
        Program::Codex,
        gate.clone(),
        &codex(
            STARTED,
            r#"finish; echo "{\"id\":$id,\"error\":{\"message\":\"turn completed\"}}""#,
        ),
    )
    .await;
    run.until("rpc", "turn/start").await;
    for _ in 0..500 {
        if run.open.load(Ordering::Acquire) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!run.say("answer raced", true).await);
    assert!(run.gate.waiting(), "wait must be restored");
    assert!(run.still_running().await, "must stay held, not exit");
    assert_eq!(asked(&run, "turn/start").len(), 1, "no bogus reminder");
    run.cancel.cancel();
    let err = run.end().await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert_eq!(
        crate::error_usage(&err).map(crate::Usage::json),
        Some(json!({"input":10,"output":1})),
        "stop while held preserves usage"
    );

    // Message arriving while a reminder turn starts is steered into that reminder turn.
    let gate = task();
    let run = start(
        Program::Codex,
        gate.clone(),
        &codex(
            &format!(
                r#"if [ $n = 1 ]; then {STARTED}; finish; else : > starting_reminder; while [ ! -e release_reminder ]; do sleep 0.02; done; {STARTED}; fi"#
            ),
            r#"echo "{\"id\":$id,\"result\":{}}"; : > steered_reminder; finish"#,
        ),
    )
    .await;
    for _ in 0..500 {
        if run.dir.path().join("starting_reminder").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let say_task = {
        let input = run.input.clone();
        tokio::spawn(async move {
            let (reply, taken) = std::sync::mpsc::channel();
            input
                .send(Input {
                    text: "during reminder".into(),
                    answer: false,
                    reply,
                })
                .unwrap();
            tokio::task::spawn_blocking(move || taken.recv_timeout(Duration::from_secs(5)))
                .await
                .unwrap()
                == Ok(true)
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    hand_in(&gate);
    std::fs::write(run.dir.path().join("release_reminder"), "").unwrap();
    assert!(say_task.await.unwrap(), "message steered into reminder");
    assert_eq!(asked(&run, "turn/steer")[0]["expectedTurnId"], "t2");
    run.end().await.unwrap();
}

#[tokio::test]
async fn codex_keeps_earlier_text_on_empty_turn_and_usage_on_failed_turn() {
    let gate = task();
    let run = start(
        Program::Codex,
        gate.clone(),
        &codex(
            &format!(
                r#"{STARTED}
      if [ $n = 1 ]; then
        printf '{{"method":"item/completed","params":{{"threadId":"thr","turnId":"t1","item":{{"type":"agentMessage","text":"first words"}}}}}}\n'
        finish
      else
        while [ ! -e ok ]; do sleep 0.02; done
        finish
      fi"#
            ),
            "",
        ),
    )
    .await;
    run.until("rpc", "mcp__hyperidle__edit_task").await;
    hand_in(&gate);
    std::fs::write(run.dir.path().join("ok"), "").unwrap();
    let turn = run.end().await.unwrap();
    assert_eq!(turn.text, "first words");
    assert_eq!(
        turn.usage.map(crate::Usage::json),
        Some(json!({"input":20,"output":2}))
    );

    // Failed second turn keeps usage accumulated across turns.
    let run = start(
        Program::Codex,
        task(),
        &codex(
            &format!(
                r#"{STARTED}
      if [ $n = 1 ]; then
        finish
      else
        total=$((total+11))
        printf '{{"method":"thread/tokenUsage/updated","params":{{"threadId":"thr","turnId":"t2","tokenUsage":{{"last":{{"inputTokens":10,"outputTokens":1}},"total":{{"totalTokens":%s}}}}}}}}\n' $total
        printf '{{"method":"turn/completed","params":{{"threadId":"thr","turn":{{"id":"t2","status":"failed","error":{{"message":"boom"}}}}}}}}\n'
      fi"#
            ),
            "",
        ),
    )
    .await;
    let err = run.end().await.unwrap_err();
    assert!(err.to_string().contains("boom"), "{err}");
    assert_eq!(
        crate::error_usage(&err).map(crate::Usage::json),
        Some(json!({"input":20,"output":2}))
    );
}
