//! What this Mac's real Claude Code and Codex write is on the server before their run ends.
#[allow(dead_code)]
#[path = "support/live.rs"]
mod live;
mod support;
use live::Live;

/// It writes a new document and edits one it was given, then keeps working.
fn saving(name: &str, program: &str) {
    let mut live = Live::new(name, program);
    live.ws
        .batch_execute(
            "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
             VALUES('guide','team','t','Team Guide','Line one.','markdown','active',1,'ordinary','person','2025','2025')",
        )
        .unwrap();
    live.task("Do these steps in this order with your file tools. First create the file knowledge/live-note.md containing the single line: made while running. Second, open the file in knowledge/ whose name starts with Team_Guide and add the line: edited while running. Third, run the shell command `sleep 45` and wait for it to finish. Last, call edit_task with id \"a\" and state \"done\". Do nothing else.");
    let state = live.until("saved", |live| {
        let note = live
            .ws
            .query_opt("SELECT body FROM documents WHERE title='live note'", &[])
            .unwrap()
            .map(|row| row.get::<_, String>(0));
        let guide: String = live
            .ws
            .query_one("SELECT body FROM documents WHERE id='guide'", &[])
            .unwrap()
            .get(0);
        (note.is_some_and(|body| body.contains("made while running"))
            && guide.contains("edited while running"))
        .then(|| live.task_now().0)
    });
    println!("{program}: both saved while the task was {state:?}");
    assert_ne!(state, "done");
    assert_eq!(
        live.count("sessions WHERE state='active'"),
        1,
        "the run had ended"
    );
    live.ended();
    assert_eq!(live.task_now().0, "done");
    let documents: i64 = live
        .ws
        .query_one("SELECT count(*) FROM documents", &[])
        .unwrap()
        .get(0);
    assert_eq!(documents, 2);
    live.worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL and a signed-in Claude Code"]
fn claude_is_saved_while_it_works() {
    saving("cw", "claude-code");
}

#[test]
#[ignore = "requires disposable PostgreSQL and local signed-in Codex"]
fn codex_is_saved_while_it_works() {
    saving("xw", "codex");
}
