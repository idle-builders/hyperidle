//! What people are told, and what the runner stops trying.
use super::*;

type Seen = Arc<Mutex<Vec<String>>>;

const PAUSED: &str = "An agent is paused — ";
const NO_PROGRAM: &str =
    "An agent is paused — No agent program is signed in. Install Claude Code and sign in to it.";

/// Collects the notifications a worker would show on this Mac.
fn listen(worker: &mut Worker) -> Seen {
    let seen: Seen = Arc::default();
    let heard = seen.clone();
    worker.desktop = Arc::new(move |text| heard.lock().unwrap().push(text.into()));
    seen
}

fn take(seen: &Seen) -> Vec<String> {
    std::mem::take(&mut *seen.lock().unwrap())
}

/// What the agents wrote in the conversation: text and client key.
fn posted(h: &Harness, worker: &mut Worker) -> Vec<(String, String)> {
    worker.finish_notices();
    h.ws()
        .query(
            "SELECT payload::jsonb->>'text', client_key FROM messages
             WHERE thread_id='th' AND sender_id LIKE 'bot%' ORDER BY created_at, id",
            &[],
        )
        .unwrap()
        .iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect()
}

/// A turn asked for in the conversation `th`.
fn ask(l: &Limits, agent: &str, source: &str, second: u8) -> String {
    enqueue(
        &mut l.h.local(),
        &json!({"sourceKind":"assistant","sourceId":source,"defaultAgentId":agent,
                "streamId":"thread:th","callingThreadId":"th",
                "sourceCorrelation":{"threadId":"th"}}),
        &format!("{agent}-{source}"),
        &format!("2026-01-01T00:00:{second:02}.000Z"),
    )
    .unwrap()
}

/// Runs the request to its end, then the try after it, if any.
fn run(l: &Limits, worker: &mut Worker) {
    l.tick(worker);
    l.settle(worker);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_run_that_is_over_for_good_is_told_in_its_conversation_once() {
    let l = Limits::new("finish");
    let mut worker = l.worker();
    l.say("prompt is too long");
    // A task shows its failed run itself: the log is all.
    l.add("bot2", "b", 1);
    run(&l, &mut worker);
    assert_eq!(posted(&l.h, &mut worker), []);

    ask(&l, "bot", "m1", 2);
    run(&l, &mut worker);
    let note = (
        "Bot could not finish. prompt is too long".to_owned(),
        "rfp:m1:bot".to_owned(),
    );
    assert_eq!(posted(&l.h, &mut worker), [note]);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_same_error_twice_is_told_after_the_second_try() {
    let l = Limits::new("finish_twice");
    let mut worker = l.worker();
    l.say("boom");
    ask(&l, "bot", "m1", 1);
    run(&l, &mut worker);
    assert_eq!(posted(&l.h, &mut worker), [], "it is tried again first");
    l.pass_time(31);
    run(&l, &mut worker);
    assert_eq!(
        posted(&l.h, &mut worker),
        [("Bot could not finish. boom".into(), "rfp:m1:bot".into())]
    );
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_agent_pause_is_told_in_the_conversation_once_per_pause() {
    let l = Limits::new("agent_pause");
    let mut worker = l.worker();
    let seen = listen(&mut worker);
    let model = "The 'bad' model is not supported when using Codex";
    l.say(model);
    ask(&l, "bot", "m1", 1);
    run(&l, &mut worker);
    let note = (
        format!("Bot could not finish. {model}"),
        "rfp:m1:bot".into(),
    );
    assert_eq!(posted(&l.h, &mut worker), std::slice::from_ref(&note));
    // An hour later it fails the same way: still the same pause.
    l.pass_time(3601);
    run(&l, &mut worker);
    assert_eq!(posted(&l.h, &mut worker), [note]);
    assert_eq!(take(&seen), Vec::<String>::new());
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn account_trouble_is_shown_on_this_mac_once_per_pause() {
    let l = Limits::new("account_note");
    let mut worker = l.worker();
    let seen = listen(&mut worker);
    let out = "Not logged in · Please run /login";

    // Limits and an unreachable provider say nothing at once; nor does a run that did not return.
    for (said, second) in [
        ("rate limit", 1),
        ("failed to connect", 2),
        ("not_returned", 3),
    ] {
        l.say(said);
        ask(&l, "bot3", &format!("quiet{second}"), second);
        run(&l, &mut worker);
        assert_eq!(take(&seen), Vec::<String>::new(), "{said}");
        // Lifts the pause. A network one, now over two minutes old, may be shown first.
        l.pass_time(3600);
        l.h.local()
            .execute("DELETE FROM agent_session_requests", &[])
            .unwrap();
        l.say("ok");
        ask(&l, "bot3", &format!("clear{second}"), second + 10);
        run(&l, &mut worker);
        take(&seen);
    }

    l.say(out);
    ask(&l, "bot", "m1", 20);
    run(&l, &mut worker);
    assert_eq!(take(&seen), [format!("{PAUSED}{out}")]);
    l.pass_time(31);
    run(&l, &mut worker);
    assert_eq!(take(&seen), Vec::<String>::new(), "the same pause");
    l.say("ok");
    l.pass_time(3600);
    run(&l, &mut worker);
    l.say(out);
    ask(&l, "bot", "m2", 21);
    run(&l, &mut worker);
    assert_eq!(take(&seen), [format!("{PAUSED}{out}")], "a new pause");
    assert_eq!(posted(&l.h, &mut worker), []);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_network_away_for_two_minutes_is_shown_once_even_with_the_server_gone() {
    let server = "The server is unreachable. Agent runs are paused and will resume when the connection is restored.";
    let provider = "The AI provider is unreachable. Agent runs are paused and will resume when the provider is restored.";
    for (name, said, text) in [
        ("net_server", "connect ECONNREFUSED", server),
        ("net_provider", "failed to connect", provider),
    ] {
        let l = Limits::new(name);
        let mut worker = l.worker();
        let seen = listen(&mut worker);
        l.say(said);
        ask(&l, "bot", "m1", 1);
        run(&l, &mut worker);
        l.pass_time(100);
        l.tick(&mut worker);
        l.settle(&mut worker);
        assert_eq!(take(&seen), Vec::<String>::new());
        l.h.stop_server();
        l.pass_time(30);
        let now = *l.clock.lock().unwrap();
        assert!(worker.tick_at(now).is_err());
        assert_eq!(take(&seen), [format!("{PAUSED}{text}")], "{name}");
        assert!(worker.tick_at(now).is_err());
        assert_eq!(take(&seen), Vec::<String>::new());
        let _ = worker.shutdown();
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn no_signed_in_program_is_told_once_per_agent_until_a_run_of_it_goes_well() {
    let l = Limits::new("unsigned");
    let mut worker = l.worker();
    let seen = listen(&mut worker);
    let claude = || crate::pool::Pool::new(&[crate::Program::Claude], None);
    let both = || crate::pool::Pool::new(&[crate::Program::Claude, crate::Program::Codex], None);
    worker.pool = claude();
    ask(&l, "bot3", "m1", 1);
    l.tick(&mut worker);
    ask(&l, "bot3", "m2", 2);
    l.tick(&mut worker);
    assert_eq!(take(&seen), [NO_PROGRAM]);
    let notes = posted(&l.h, &mut worker);
    assert_eq!(notes.len(), 2);
    assert!(notes[0].0.starts_with(
        "Bot3 could not start. No registered adapter matches harness type 'codex' — "
    ));
    assert_eq!(notes[0].1, "raf:m1:bot3");

    worker.pool = both();
    ask(&l, "bot3", "m3", 3);
    run(&l, &mut worker);
    worker.pool = claude();
    ask(&l, "bot3", "m4", 4);
    l.tick(&mut worker);
    assert_eq!(take(&seen), [NO_PROGRAM]);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_run_that_cannot_start_says_why_where_a_person_reads() {
    let l = Limits::new("start_note");
    let mut worker = l.worker();
    let seen = listen(&mut worker);
    let off = |source: &str, thread: &str| {
        queue::enqueue(
            &mut l.h.local(),
            &json!({"sourceKind":"assistant","sourceId":source,"defaultAgentId":"bot",
                    "streamId":format!("thread:{thread}"),"callingThreadId":thread,
                    "sourceCorrelation":{"threadId":thread},
                    "agentConfig":{"kind":"ai","status":"retired"}}),
            source,
            "2026-01-01T00:00:01.000Z",
        )
        .unwrap();
    };
    l.h.ws()
        .batch_execute(
            "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
             VALUES ('agents','team','t','bot','[\"bot\",\"bot2\"]','2025','2025')",
        )
        .unwrap();
    off("m1", "th");
    off("m2", "agents");
    l.tick(&mut worker);
    assert_eq!(
        posted(&l.h, &mut worker),
        [(
            "Bot could not start. It is switched off right now.".into(),
            "raf:m1:bot".into()
        )]
    );
    let among_agents: i64 =
        l.h.ws()
            .query_one(
                "SELECT count(*) FROM messages WHERE thread_id='agents'",
                &[],
            )
            .unwrap()
            .get(0);
    assert_eq!(among_agents, 0, "nobody to tell");
    assert_eq!(take(&seen), Vec::<String>::new());
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_linked_folder_that_cannot_be_attached_is_told_as_not_started() {
    use crate::mounts::tests::{repo, sh};
    crate::mounts::tests::isolate();
    let l = Limits::new("attach_note");
    let root = std::fs::canonicalize(l.h.spaces.path()).unwrap();
    let project = repo(&root.join("project"));
    let branch = "agent/bot/conversations/th";
    sh(
        &project,
        &["worktree", "add", "-q", "-b", branch, "../blocking"],
    );
    std::fs::create_dir(root.join("bot")).unwrap();
    std::os::unix::fs::symlink(&project, root.join("bot/project")).unwrap();
    l.h.local()
        .execute(
            "UPDATE agent_run_config SET space_path=$1 WHERE agent_user_id='bot'",
            &[&root.join("bot").to_str().unwrap()],
        )
        .unwrap();
    let mut worker = l.worker();
    ask(&l, "bot", "m1", 1);
    run(&l, &mut worker);
    assert_eq!(
        posted(&l.h, &mut worker),
        [(
            format!(
                "Bot could not start. Could not attach repo 'project' to this run. The branch '{branch}' is already checked out elsewhere."
            ),
            "raf:m1:bot".into()
        )]
    );
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn shutdown_waits_for_the_notices_on_their_way() {
    let l = Limits::new("drain_notes");
    let mut worker = l.worker();
    let sent = Arc::new(AtomicBool::new(false));
    let done = sent.clone();
    worker.post_notice(move || {
        std::thread::sleep(Duration::from_millis(200));
        done.store(true, Ordering::SeqCst);
    });
    worker.shutdown().unwrap();
    assert!(sent.load(Ordering::SeqCst));
}

/// One unread inbox row for the bot.
fn row(h: &Harness, id: &str, reason: &str, object: &str) {
    h.ws()
        .execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ($1,'bot',$2,$1,$3,'2026-01-01T00:00:00.000Z')",
            &[&id, &reason, &object],
        )
        .unwrap();
}

/// A row for something a person wrote in the conversation `th`.
fn message_row(h: &Harness, id: &str) {
    row(h, id, "message", "th");
    let after = json!({"messageId":"m1","type":"plain","payload":{"text":"hi"}}).to_string();
    h.ws()
        .execute(
            "INSERT INTO changes(id,object,object_id,kind,actor,\"after\",at)
             VALUES ($1,'thread','th','changed','person',$2,'2026-01-01T00:00:00.000Z')",
            &[&id, &after],
        )
        .unwrap();
    h.ws()
        .execute("UPDATE inbox SET change_id=$1 WHERE id=$1", &[&id])
        .unwrap();
}

fn unread(h: &Harness) -> Vec<String> {
    h.ws()
        .query(
            "SELECT id FROM inbox WHERE user_id='bot' AND read_at IS NULL ORDER BY id",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

fn gave_up_notes(h: &Harness, worker: &mut Worker) -> usize {
    posted(h, worker)
        .iter()
        .filter(|(text, _)| text == "I couldn't pick this up after several tries.")
        .count()
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_row_that_keeps_failing_is_given_up_after_three_tries_and_the_rest_go_on() {
    let h = Harness::new("give_up_row");
    h.seed_basic_workspace();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        |_: TurnRequest| async {
            std::future::pending::<()>().await;
            unreachable!()
        },
    )
    .unwrap();
    message_row(&h, "r1");
    row(&h, "r2", "task_stop", "task-1");
    h.broken.lock().unwrap().push("/api/actions/open_thread");
    for tries in 1..3 {
        let _ = worker.tick();
        assert_eq!(unread(&h), ["r1"], "try {tries}; the later row went on");
    }
    assert_eq!(gave_up_notes(&h, &mut worker), 0);
    let _ = worker.tick();
    assert_eq!(unread(&h), Vec::<String>::new());
    assert_eq!(gave_up_notes(&h, &mut worker), 1);
    let _ = worker.shutdown();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_task_row_given_up_is_told_in_the_tasks_conversation() {
    let h = Harness::new("give_up_task");
    h.seed_basic_workspace();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    row(&h, "r1", "task_run", "task-1");
    h.broken
        .lock()
        .unwrap()
        .push("/api/actions/search_documents");
    for _ in 0..3 {
        let _ = worker.tick();
    }
    assert_eq!(unread(&h), Vec::<String>::new());
    assert_eq!(gave_up_notes(&h, &mut worker), 1);
    let _ = worker.shutdown();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_restart_or_a_row_that_must_wait_counts_no_failure() {
    let h = Harness::new("give_up_reset");
    h.seed_basic_workspace();
    message_row(&h, "r1");
    // A paused task: its row waits.
    h.ws()
        .batch_execute(r#"UPDATE tasks SET paused='hold' WHERE id='task-1'"#)
        .unwrap();
    row(&h, "r2", "task_run", "task-1");
    h.broken.lock().unwrap().push("/api/actions/open_thread");
    let open = || Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    for _ in 0..2 {
        let mut worker = open();
        let _ = worker.tick();
        let _ = worker.tick();
        let _ = worker.shutdown();
    }
    assert_eq!(unread(&h), ["r1", "r2"], "the count starts again");
    let mut worker = open();
    for _ in 0..5 {
        let _ = worker.tick();
    }
    assert_eq!(unread(&h), ["r2"], "waiting is not failing");
    let _ = worker.shutdown();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_retired_program_run_stops_its_work_and_gives_its_key_back() {
    let h = Harness::new("retired_run");
    h.seed_basic_workspace();
    h.ws()
        .batch_execute(
            "UPDATE users SET run=true, status='retired' WHERE id='bot';
             UPDATE tasks SET state='done' WHERE id='task-1'",
        )
        .unwrap();
    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    message_row(&h, "r1");
    row(&h, "r2", "stop", "srv-1");
    row(&h, "r3", "task_stop", "task-1");
    // A report still to be sent keeps the key.
    h.broken.lock().unwrap().push("/api/actions/edit_session");
    hyperidle_storage::reports::persist_pending_report(
        &mut h.local(),
        "final",
        "bot",
        r#"{"state":"ended","outcome":"completed"}"#,
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let held = || {
        let keys = load_held_agent_runner_keys(&mut h.local()).unwrap();
        keys.iter().any(|k| k.agent_id == "bot")
    };
    wait_until(Duration::from_secs(10), || {
        let _ = worker.tick();
        unread(&h).is_empty()
    });
    assert!(held(), "its report has not gone out");
    let queued: i64 = h
        .local()
        .query_one("SELECT count(*) FROM agent_session_requests", &[])
        .unwrap()
        .get(0);
    assert_eq!(queued, 0, "a retired run takes no new turn");

    h.broken.lock().unwrap().clear();
    h.local()
        .execute(
            "UPDATE pending_session_reports SET next_retry_at='2000-01-01T00:00:00.000Z'",
            &[],
        )
        .unwrap();
    wait_until(Duration::from_secs(5), || {
        let _ = worker.tick();
        !held()
    });
    assert!(worker.owner.cancellation("bot").is_none());
    assert!(
        !worker.live.has("user:bot"),
        "live connection must close immediately on release"
    );
    assert_eq!(worker.idle_seconds().unwrap(), 30);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn failed_admission_posts_one_notice_across_runner_restart_and_client_key_dedup() {
    let l = Limits::new("restart_once");
    let http = crate::ownership::client();
    let sent = crate::ownership::post(
        &http,
        &l.h.addr.into(),
        "person-key",
        "actions/send_message",
        json!({"threadId": "th", "text": "hello @bot"}),
    )
    .unwrap();
    let msg_id = sent["message"]["id"].as_str().unwrap().to_owned();

    let mut worker = l.worker();
    worker.pool = crate::pool::Pool::new(&[], None);
    l.tick(&mut worker);
    let first = posted(&l.h, &mut worker);
    assert_eq!(first.len(), 1);
    assert!(first[0].0.starts_with("Bot could not start. "));
    assert_eq!(first[0].1, format!("raf:{msg_id}:bot"));
    worker.shutdown().unwrap();

    // Restarted runner re-drains: row was marked read, so still one notice.
    let mut restarted = l.worker();
    restarted.pool = crate::pool::Pool::new(&[], None);
    l.tick(&mut restarted);
    assert_eq!(posted(&l.h, &mut restarted), first);

    // Sending the exact same raf: and rfp: client keys again across restarts produces one message each.
    crate::notices::could_not_start(
        &l.h.addr.into(),
        "bot-key",
        "bot",
        "th",
        &msg_id,
        "Could not select a harness",
    );
    crate::notices::could_not_finish(&l.h.addr.into(), "bot-key", "bot", "th", "s1", "boom");
    restarted.shutdown().unwrap();

    let mut third = l.worker();
    crate::notices::could_not_finish(&l.h.addr.into(), "bot-key", "bot", "th", "s1", "boom");
    let all = posted(&l.h, &mut third);
    assert_eq!(
        all.iter()
            .filter(|(_, k)| k == &format!("raf:{msg_id}:bot"))
            .count(),
        1
    );
    assert_eq!(all.iter().filter(|(_, k)| k == "rfp:s1:bot").count(), 1);
    third.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn could_not_finish_truncates_covers_not_returned_and_stays_quiet_on_stop_or_handin() {
    let l = Limits::new("finish_cases");
    let mut worker = l.worker();

    // not_returned: silent on first try, exact notice on second try.
    l.say("not_returned");
    ask(&l, "bot", "m_nr", 1);
    run(&l, &mut worker);
    assert_eq!(posted(&l.h, &mut worker), []);
    l.pass_time(31);
    run(&l, &mut worker);
    assert_eq!(
        posted(&l.h, &mut worker),
        [(
            "Bot could not finish. It ran but did not finish. I stopped retrying.".into(),
            "rfp:m_nr:bot".into()
        )]
    );

    // Long context-too-large error is cut at 120 UTF-16 units plus ellipsis.
    let long = format!("prompt is too long: {}", "x".repeat(140));
    l.say(&long);
    ask(&l, "bot", "m_long", 2);
    run(&l, &mut worker);
    let expected = format!("Bot could not finish. {}…", &long[..120]);
    assert!(
        posted(&l.h, &mut worker)
            .iter()
            .any(|(text, key)| text == &expected && key == "rfp:m_long:bot")
    );

    // Stopped by a person: nothing posted.
    l.say("hold");
    l.release.store(false, Ordering::SeqCst);
    let stop_req = ask(&l, "bot", "m_stop", 3);
    l.tick(&mut worker);
    let srv = l.text(
        "SELECT coalesce(nullif(server_session_id,''), session_id) FROM agent_session_requests WHERE id=$1",
        &stop_req,
    );
    crate::sessions::stop(&mut l.h.local(), "bot", &srv, "2026-01-01T00:01:00.000Z").unwrap();
    l.settle(&mut worker);
    assert!(
        !posted(&l.h, &mut worker)
            .iter()
            .any(|(_, key)| key == "rfp:m_stop:bot")
    );
    worker.shutdown().unwrap();

    // Handed in (gate satisfied before program error): nothing posted.
    let local = l.h.local.clone();
    let mut handin = Worker::open_with(
        &l.h.local,
        l.h.addr,
        "person-key",
        l.h.spaces.path(),
        move |req: TurnRequest| {
            let local = local.clone();
            async move {
                let (db, io) = tokio_postgres::connect(&local, NoTls).await.unwrap();
                tokio::spawn(io);
                db.batch_execute("UPDATE sessions SET outcome='completed' WHERE state='active'")
                    .await
                    .unwrap();
                req.steer
                    .gate
                    .observe("send_message", &json!({"threadId": "th", "text": "done"}));
                Err(io::Error::other("prompt is too long"))
            }
        },
    )
    .unwrap();
    ask(&l, "bot", "m_handin", 4);
    run(&l, &mut handin);
    assert!(
        !posted(&l.h, &mut handin)
            .iter()
            .any(|(_, key)| key == "rfp:m_handin:bot")
    );
    handin.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn inbox_http_statuses_review_thread_and_mark_read_when_notice_fails() {
    let h = Harness::new("inbox_statuses");
    h.seed_basic_workspace();
    // Add a second thread for review_answered give-up targeting change.objectId.
    h.ws()
        .batch_execute(
            "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
             VALUES ('th-rev','team','t','person','[\"person\",\"bot\"]','2025','2025')",
        )
        .unwrap();

    // 1. review_answered given up after 3 tries posts to change.objectId even when objectId is the review message id.
    row(&h, "rev1", "review_answered", "review-msg-9");
    let after =
        json!({"messageId":"v1","type":"verdict","payload":{"decision":"approve"}}).to_string();
    h.ws()
        .execute(
            "INSERT INTO changes(id,object,object_id,kind,actor,\"after\",at)
             VALUES ('rev1','thread','th-rev','changed','person',$1,'2026-01-01T00:00:00.000Z')",
            &[&after],
        )
        .unwrap();
    h.ws()
        .execute("UPDATE inbox SET change_id='rev1' WHERE id='rev1'", &[])
        .unwrap();

    let mut worker = Worker::open(&h.local, h.addr, "person-key", h.spaces.path()).unwrap();
    h.broken.lock().unwrap().push("/api/actions/open_thread");
    for _ in 0..3 {
        let _ = worker.tick();
    }
    assert_eq!(unread(&h), Vec::<String>::new());
    worker.finish_notices();
    let rev_notes: Vec<String> = h
        .ws()
        .query(
            "SELECT payload::jsonb->>'text' FROM messages WHERE thread_id='th-rev' AND sender_id='bot'",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(rev_notes, ["I couldn't pick this up after several tries."]);

    // 2. Even if send_message fails (503), the given-up row is still marked read.
    message_row(&h, "r_fail_notice");
    // Written past the server, which would have woken the runner.
    worker.full_at = None;
    h.broken.lock().unwrap().push("/api/actions/send_message");
    for _ in 0..3 {
        let _ = worker.tick();
    }
    assert_eq!(unread(&h), Vec::<String>::new());
    worker.finish_notices();
    h.broken.lock().unwrap().clear();

    // 3. HTTP 400 counts towards 3 tries; HTTP 403 marks read immediately without counting.
    let status = Arc::new(std::sync::atomic::AtomicU16::new(400));
    let status_srv = status.clone();
    let read_ids = Arc::new(Mutex::new(Vec::<String>::new()));
    let read_srv = read_ids.clone();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mock_addr = rt.block_on(async {
        use axum::{Json, routing::post};
        let app = axum::Router::new()
            .route(
                "/api/actions/open_user",
                post({
                    let read_srv = read_srv.clone();
                    move || {
                        let read = read_srv.lock().unwrap().clone();
                        let rows: Vec<_> = ["row-400", "row-403"]
                            .into_iter()
                            .filter(|id| !read.iter().any(|r| r == id))
                            .map(|id| json!({"id": id, "reason": "task_run", "objectId": "t1"}))
                            .collect();
                        async move {
                            Json(json!({
                                "ok": true,
                                "data": {
                                    "user": {"id": "bot", "kind": "ai", "role": "agent", "status": "active", "name": "Bot", "teams": []},
                                    "inbox": rows
                                }
                            }))
                        }
                    }
                }),
            )
            .route(
                "/api/actions/open_task",
                post({
                    let status_srv = status_srv.clone();
                    move || {
                        let code = status_srv.load(Ordering::SeqCst);
                        async move {
                            (
                                axum::http::StatusCode::from_u16(code).unwrap(),
                                Json(json!({"ok": false, "problems": [{"code": "denied", "message": "no"}]})),
                            )
                        }
                    }
                }),
            )
            .route(
                "/api/actions/edit_user",
                post(move |Json(body): Json<serde_json::Value>| {
                    let read_srv = read_srv.clone();
                    async move {
                        if let Some(ids) = body["inbox"]["read"].as_array() {
                            let mut guard = read_srv.lock().unwrap();
                            for id in ids.iter().filter_map(|v| v.as_str()) {
                                guard.push(id.to_owned());
                            }
                        }
                        Json(json!({"ok": true, "data": {}}))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    });
    let mut mem = crate::inbox::Memory::default();
    let mut local = h.local();
    // On 400: neither row is read after 2 tries; on try 3 both give up.
    assert_eq!(
        crate::inbox::pickup(
            &mut local,
            mock_addr,
            "bot",
            "2026-01-01T00:00:00.000Z",
            &mut mem
        )
        .unwrap(),
        0
    );
    assert_eq!(
        crate::inbox::pickup(
            &mut local,
            mock_addr,
            "bot",
            "2026-01-01T00:00:00.000Z",
            &mut mem
        )
        .unwrap(),
        0
    );
    assert!(mem.gave_up.is_empty());
    // Switch to 403: marks read immediately with NO give-up notice.
    status.store(403, Ordering::SeqCst);
    assert_eq!(
        crate::inbox::pickup(
            &mut local,
            mock_addr,
            "bot",
            "2026-01-01T00:00:00.000Z",
            &mut mem
        )
        .unwrap(),
        2
    );
    assert!(
        mem.gave_up.is_empty(),
        "403 must not trigger give-up notice"
    );
    // Reset read list and verify 400 gives up on try 3.
    read_ids.lock().unwrap().clear();
    status.store(400, Ordering::SeqCst);
    for expected in [0, 0, 2] {
        assert_eq!(
            crate::inbox::pickup(
                &mut local,
                mock_addr,
                "bot",
                "2026-01-01T00:00:00.000Z",
                &mut mem
            )
            .unwrap(),
            expected
        );
    }
    assert_eq!(mem.gave_up.len(), 2, "400 must count towards 3 and give up");

    // 4. 401 during pickup marks agent moved-away without counting towards 3.
    message_row(&h, "r_401");
    h.ws()
        .execute(
            "UPDATE users SET key_hash=encode(sha256('stolen-elsewhere'),'hex') WHERE id='bot'",
            &[],
        )
        .unwrap();
    // As above: the server would have closed the socket.
    worker.full_at = None;
    worker.tick().unwrap();
    assert!(worker.owner.cancellation("bot").is_none());
    assert!(!worker.live.has("user:bot"));
    assert_eq!(unread(&h), ["r_401"]);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn retired_program_run_per_program_and_while_active_releases_after_work_and_closes_live() {
    for (program, expected_harness) in [("claude", "claude-code"), ("codex", "codex")] {
        let h = Harness::new(&format!("retired_{program}"));
        h.seed_basic_workspace();
        let run_id = format!("run-{program}");
        let run_name = format!(
            "{} for Person",
            if program == "codex" {
                "Codex"
            } else {
                "Claude"
            }
        );
        h.ws()
            .execute(
                "INSERT INTO users(id,name,kind,role,status,owner_user_id,run,program,created_at)
                 VALUES ($1,$2,'ai','agent','active','person',true,$3,'2025')",
                &[&run_id, &run_name, &program],
            )
            .unwrap();
        h.ws()
            .execute(
                "INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES ($1,'t',false)",
                &[&run_id],
            )
            .unwrap();
        h.ws()
            .execute(
                "UPDATE tasks SET owner_agent_id=$1 WHERE id='task-1'",
                &[&run_id],
            )
            .unwrap();
        h.ws()
            .execute(
                "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
                 VALUES ('run-start',$1,'task_run','run-start','task-1','2026-01-01T00:00:00.000Z')",
                &[&run_id],
            )
            .unwrap();

        let entered = Arc::new(AtomicBool::new(false));
        let entered_r = entered.clone();
        let mut worker = Worker::open_with(
            &h.local,
            h.addr,
            "person-key",
            h.spaces.path(),
            move |req: TurnRequest| {
                let entered = entered_r.clone();
                async move {
                    entered.store(true, Ordering::SeqCst);
                    req.cancel.cancelled().await;
                    Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
                }
            },
        )
        .unwrap();

        // Worker discovers & claims the program run, picks up task_run, and launches it.
        worker.tick().unwrap();
        wait_until(Duration::from_secs(3), || entered.load(Ordering::SeqCst));
        assert!(worker.live.has(&format!("user:{run_id}")));
        let cfg = h
            .local()
            .query_one(
                "SELECT harness_type, space_path FROM agent_run_config WHERE agent_user_id=$1",
                &[&run_id],
            )
            .unwrap();
        assert_eq!(
            cfg.get::<_, Option<String>>(0).as_deref(),
            Some(expected_harness)
        );
        assert!(
            cfg.get::<_, Option<String>>(1)
                .unwrap_or_default()
                .ends_with("Claude-for-Person")
        );

        // Retire the run WHILE it is actively working, and send an ignored message + task_stop.
        h.ws()
            .execute("UPDATE users SET status='retired' WHERE id=$1", &[&run_id])
            .unwrap();
        h.ws()
            .execute("UPDATE tasks SET state='done' WHERE id='task-1'", &[])
            .unwrap();
        h.ws()
            .execute(
                "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
                 ('ret-msg',$1,'message','ret-msg','th','2026-01-01T00:01:00.000Z'),
                 ('ret-stop',$1,'task_stop','ret-stop','task-1','2026-01-01T00:01:01.000Z')",
                &[&run_id],
            )
            .unwrap();

        // Hold back report delivery so we also verify idle_seconds does NOT stay stuck at 1.
        h.broken.lock().unwrap().push("/api/actions/edit_session");
        let held = || {
            load_held_agent_runner_keys(&mut h.local())
                .unwrap()
                .iter()
                .any(|k| k.agent_id == run_id)
        };
        wait_until(Duration::from_secs(5), || {
            let _ = worker.tick();
            worker.active.is_empty()
        });
        assert!(held(), "{program}: report still waiting must keep key");
        // Put report retry 25s in the future and confirm idle_seconds does NOT spin at 1s!
        h.local()
            .execute(
                "UPDATE pending_session_reports SET next_retry_at=to_char((clock_timestamp() + interval '25 seconds') AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
                &[],
            )
            .unwrap();
        let _ = worker.tick();
        assert!(
            worker.idle_seconds().unwrap() > 1,
            "{program}: waiting retired run must not spin idle_seconds at 1"
        );

        // Allow final report delivery -> cleanup runs -> key released and WS closed immediately!
        h.broken.lock().unwrap().clear();
        h.local()
            .execute(
                "UPDATE pending_session_reports SET next_retry_at='2000-01-01T00:00:00.000Z'",
                &[],
            )
            .unwrap();
        wait_until(Duration::from_secs(5), || {
            let _ = worker.tick();
            !held()
        });
        assert!(worker.owner.cancellation(&run_id).is_none());
        assert!(
            !worker.live.has(&format!("user:{run_id}")),
            "{program}: live connection must close after release"
        );
        assert_eq!(worker.idle_seconds().unwrap(), 30);
        worker.shutdown().unwrap();
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn drop_does_not_hang_on_slow_notice() {
    let l = Limits::new("drop_notice");
    let mut worker = l.worker();
    let release = Arc::new(AtomicBool::new(false));
    let keep = release.clone();
    worker.post_notice(move || {
        while !keep.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let start = Instant::now();
    drop(worker);
    let elapsed = start.elapsed();
    release.store(true, Ordering::SeqCst);
    assert!(
        elapsed < Duration::from_secs(1),
        "Drop waited {elapsed:?} for a slow notice"
    );
}
