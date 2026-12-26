//! Waiting, steering and returning work with this Mac's real Claude Code and Codex.
#[path = "support/live.rs"]
mod live;
mod support;
use live::Live;
use serde_json::json;
use std::time::{Duration, Instant};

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
