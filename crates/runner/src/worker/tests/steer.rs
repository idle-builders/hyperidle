//! What reaches a run while it is going, and what waits for the next one.
use super::*;

#[derive(Clone, Default)]
struct Program {
    /// What it was sent, and whether as an answer.
    heard: Arc<Mutex<Vec<(String, bool)>>>,
    refuse: Arc<AtomicBool>,
    /// Looks at nothing it is sent.
    deaf: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
}

impl Program {
    fn heard(&self) -> Vec<(String, bool)> {
        self.heard.lock().unwrap().clone()
    }

    /// A worker whose runs stay open, listening, until released.
    fn worker(&self, h: &Harness) -> Worker {
        let program = self.clone();
        Worker::open_with(
            &h.local,
            h.addr,
            "person-key",
            h.spaces.path(),
            move |req: TurnRequest| {
                let program = program.clone();
                async move {
                    let mut steer = req.steer;
                    steer.open.store(true, Ordering::Release);
                    if let Some(started) = steer.started.take() {
                        let _ = started.send("native-1".into());
                    }
                    // Ends on cancel too, so a failed assert does not hang the worker's drop.
                    while !program.release.load(Ordering::SeqCst) && !req.cancel.is_cancelled() {
                        while !program.deaf.load(Ordering::SeqCst)
                            && let Ok(input) = steer.inbox.try_recv()
                        {
                            let take = !program.refuse.load(Ordering::SeqCst);
                            if take {
                                program
                                    .heard
                                    .lock()
                                    .unwrap()
                                    .push((input.text, input.answer));
                            }
                            let _ = input.reply.send(take);
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Ok(Turn {
                        usage: None,
                        id: "native-1".into(),
                        text: "done".into(),
                    })
                }
            },
        )
        .unwrap()
    }
}

fn say(h: &Harness, key: &str, mut body: serde_json::Value) -> String {
    body["threadId"] = json!("solo");
    let mut reply = ureq::post(format!("http://{}/api/actions/send_message", h.addr))
        .header("X-API-Key", key)
        .header("Content-Type", "application/json")
        .send(body.to_string().as_str())
        .unwrap();
    let text = reply.body_mut().read_to_string().unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["ok"], true, "{text}");
    v["data"]["message"]["id"].as_str().unwrap().to_owned()
}

fn unread(h: &Harness) -> i64 {
    h.ws()
        .query_one(
            "SELECT count(*) FROM inbox WHERE user_id='bot' AND read_at IS NULL",
            &[],
        )
        .unwrap()
        .get(0)
}

fn count(h: &Harness, sql: &str) -> i64 {
    h.local().query_one(sql, &[]).unwrap().get(0)
}

const REQUESTS: &str = "SELECT count(*) FROM agent_session_requests";

/// A run of `bot` going in the conversation `solo`.
fn going(name: &str) -> (Harness, Program, Worker) {
    let h = Harness::new(name);
    h.seed_basic_workspace();
    h.ws()
        .batch_execute(
            "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
             VALUES ('solo','team','t','person','[\"person\",\"bot\"]','2025','2025')",
        )
        .unwrap();
    let program = Program::default();
    let mut worker = program.worker(&h);
    say(&h, "person-key", json!({"text":"first"}));
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        // Its native id is kept at once, for a run that has to be resumed.
        count(
            &h,
            "SELECT count(*) FROM sessions WHERE harness_session_id='native-1' AND state='active'",
        ) == 1
    });
    (h, program, worker)
}

/// Ticks until `done`. One pass waits only so long for a program to take a row; the next looks again.
fn tick_until(worker: &mut Worker, mut done: impl FnMut() -> bool) {
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        done()
    });
}

fn finish(program: &Program, worker: &mut Worker) {
    program.release.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        worker.active.is_empty()
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_message_goes_into_the_running_run_and_is_then_read() {
    let (h, program, mut worker) = going("steer_message");
    say(&h, "person-key", json!({"text":"also this"}));
    tick_until(&mut worker, || unread(&h) == 0);
    assert_eq!(
        program.heard(),
        [(
            "Person (@person) wrote in the conversation: also this".to_owned(),
            false
        )]
    );
    assert_eq!(unread(&h), 0);
    assert_eq!(count(&h, REQUESTS), 1, "no second run");
    finish(&program, &mut worker);
    worker.tick().unwrap();
    assert_eq!(count(&h, REQUESTS), 1, "not handled twice");
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_message_the_run_does_not_take_waits_and_resumes_it_later() {
    let (h, program, mut worker) = going("steer_refused");
    program.refuse.store(true, Ordering::SeqCst);
    say(&h, "person-key", json!({"text":"later then"}));
    worker.tick().unwrap();
    assert_eq!(unread(&h), 1);
    assert_eq!(count(&h, REQUESTS), 1);
    finish(&program, &mut worker);
    program.release.store(false, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        count(&h, REQUESTS) == 2
    });
    assert_eq!(
        count(
            &h,
            "SELECT count(*) FROM agent_session_requests
             WHERE payload_json::jsonb#>>'{resume,harnessSessionId}'='native-1'
               AND payload_json LIKE '%wrote in the conversation: later then%'",
        ),
        1
    );
    assert_eq!(unread(&h), 0);
    finish(&program, &mut worker);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_run_being_stopped_takes_nothing() {
    let (h, program, mut worker) = going("steer_stopping");
    h.local()
        .execute(
            "UPDATE agent_session_requests SET termination_reason='user_done'",
            &[],
        )
        .unwrap();
    say(&h, "person-key", json!({"text":"too late"}));
    worker.tick().unwrap();
    assert_eq!(program.heard(), []);
    assert_eq!(unread(&h), 1);
    finish(&program, &mut worker);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_message_taken_is_not_sent_again_while_its_read_mark_cannot_be_saved() {
    let (h, program, mut worker) = going("steer_unmarked");
    h.broken.lock().unwrap().push("/api/actions/edit_user");
    say(&h, "person-key", json!({"text":"once"}));
    for _ in 0..3 {
        let _ = worker.tick();
    }
    assert_eq!(program.heard().len(), 1);
    assert_eq!(unread(&h), 1);
    h.broken.lock().unwrap().clear();
    wait_until(Duration::from_secs(10), || {
        let _ = worker.tick();
        unread(&h) == 0
    });
    assert_eq!(program.heard().len(), 1);
    finish(&program, &mut worker);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_slow_program_gets_each_message_once_and_in_order() {
    let (h, program, mut worker) = going("steer_slow");
    program.deaf.store(true, Ordering::SeqCst);
    say(&h, "person-key", json!({"text":"one"}));
    say(&h, "person-key", json!({"text":"two"}));
    worker.tick().unwrap();
    worker.tick().unwrap();
    assert_eq!(unread(&h), 2);
    program.deaf.store(false, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        unread(&h) == 0
    });
    let heard = program.heard();
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[0].0.ends_with("one") && heard[1].0.ends_with("two"));
    assert_eq!(count(&h, REQUESTS), 1);

    // What it never took goes to the next run.
    program.deaf.store(true, Ordering::SeqCst);
    say(&h, "person-key", json!({"text":"three"}));
    worker.tick().unwrap();
    finish(&program, &mut worker);
    program.release.store(false, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        count(&h, REQUESTS) == 2
    });
    assert_eq!(program.heard().len(), 2);
    finish(&program, &mut worker);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_answer_goes_into_the_run_that_asked() {
    let (h, program, mut worker) = going("steer_answer");
    let asked = say(
        &h,
        "bot-key",
        json!({"questionnaire":{"title":"Ready?","question":"Which?","options":["Yes","No"]}}),
    );
    h.local()
        .execute(
            "INSERT INTO review_sessions(id,review_message_id,session_id,created_at)
             SELECT 'r',$1,id,'2025' FROM sessions",
            &[&asked],
        )
        .unwrap();
    say(
        &h,
        "person-key",
        json!({"answer":{"resolvesMessageId":asked,"option":"Yes"}}),
    );
    tick_until(&mut worker, || unread(&h) == 0);
    let heard = program.heard();
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].1, "as an answer");
    assert!(heard[0].0.contains("Yes"), "{}", heard[0].0);
    assert_eq!(unread(&h), 0);
    assert_eq!(count(&h, REQUESTS), 1);
    finish(&program, &mut worker);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn two_live_runs_in_one_conversation_route_to_the_newest_then_fall_back_when_it_ends() {
    let h = Harness::new("steer_two_runs");
    h.seed_basic_workspace();
    h.ws()
        .batch_execute(
            "INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at)
             VALUES ('task-a','t','First','bot','accepted','th','2025','2025'),
                    ('task-b','t','Second','bot','accepted','th','2025','2025');
             INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ('i-a','bot','task_run','req-a','task-a','2025')",
        )
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::<(usize, String)>::new()));
    let releases = [
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    ];
    let count_started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut worker = {
        let seen = seen.clone();
        let releases = releases.clone();
        let count_started = count_started.clone();
        Worker::open_with(
            &h.local,
            h.addr,
            "person-key",
            h.spaces.path(),
            move |req: TurnRequest| {
                let idx = count_started.fetch_add(1, Ordering::SeqCst);
                let seen = seen.clone();
                let release = releases[idx].clone();
                async move {
                    let mut steer = req.steer;
                    steer.open.store(true, Ordering::Release);
                    if let Some(started) = steer.started.take() {
                        let _ = started.send(format!("native-{idx}"));
                    }
                    while !release.load(Ordering::SeqCst) && !req.cancel.is_cancelled() {
                        while let Ok(input) = steer.inbox.try_recv() {
                            seen.lock().unwrap().push((idx, input.text));
                            let _ = input.reply.send(true);
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Ok(Turn {
                        usage: None,
                        id: format!("native-{idx}"),
                        text: "done".into(),
                    })
                }
            },
        )
        .unwrap()
    };
    // One run at a time: two rows waiting together are started in either order, and so number
    // the runs either way.
    let going = |worker: &mut Worker, n| {
        wait_until(Duration::from_secs(10), || {
            worker.tick().unwrap();
            count_started.load(Ordering::SeqCst) == n
                && worker.active.len() == n
                && worker.active.iter().all(|a| a.open.load(Ordering::Acquire))
        });
    };
    going(&mut worker, 1);
    h.ws()
        .execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ('i-b','bot','task_run','req-b','task-b','2025')",
            &[],
        )
        .unwrap();
    going(&mut worker, 2);
    // Both runs share callingThreadId = "th": message goes to the newest (index 1).
    let mut body = json!({"text": "@bot to newest", "threadId": "th"});
    let _ = ureq::post(format!("http://{}/api/actions/send_message", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(body.to_string().as_str())
        .unwrap();
    tick_until(&mut worker, || !seen.lock().unwrap().is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap()[0].0, 1);

    // End the newer run; even before collect runs, the next message goes to the older run (index 0).
    releases[1].store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.active[1].turn.is_finished()
    });
    body["text"] = json!("@bot to older");
    let _ = ureq::post(format!("http://{}/api/actions/send_message", h.addr))
        .header("X-API-Key", "person-key")
        .header("Content-Type", "application/json")
        .send(body.to_string().as_str())
        .unwrap();
    tick_until(&mut worker, || seen.lock().unwrap().len() > 1);
    let got = seen.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].0, 0);
    assert!(got[1].1.contains("to older"));

    releases[0].store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        worker.active.is_empty()
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn handoff_ends_waiting_run_completed_and_native_id_is_not_overwritten() {
    let h = Harness::new("steer_handoff_and_id");
    h.seed_basic_workspace();
    h.ws()
        .batch_execute(
            "INSERT INTO tasks(id,team_id,title,owner_agent_id,state,thread_id,created_at,updated_at)
             VALUES ('task-h','t','Hand','bot','accepted','th','2025','2025');
             INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ('i-h','bot','task_run','request','task-h','2025')",
        )
        .unwrap();
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        |req: TurnRequest| async move {
            let mut steer = req.steer;
            steer
                .gate
                .observe("send_message", &json!({"questionnaire":{}}));
            steer.open.store(true, Ordering::Release);
            if let Some(started) = steer.started.take() {
                let _ = started.send("initial-id".into());
            }
            req.cancel.cancelled().await;
            Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
        },
    )
    .unwrap();
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        count(
            &h,
            "SELECT count(*) FROM sessions WHERE harness_session_id='initial-id' AND state='active'",
        ) == 1
    });
    // Hand the task over (owner cleared) and send task_stop.
    h.ws()
        .batch_execute(
            "UPDATE tasks SET owner_agent_id=NULL WHERE id='task-h';
             INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ('i-stop','bot','task_stop','handoff','task-h','2025')",
        )
        .unwrap();
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        worker.active.is_empty()
    });
    assert_eq!(
        count(
            &h,
            "SELECT count(*) FROM sessions WHERE state='done' AND outcome='completed' AND harness_session_id='initial-id'",
        ),
        1
    );
    worker.shutdown().unwrap();

    // A run that completes with a different final id keeps that final id, never overwritten by started.
    let h2 = Harness::new("steer_final_id_wins");
    h2.seed_basic_workspace();
    h2.ws()
        .batch_execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES ('i-f','bot','task_run','req-f','task-1','2025')",
        )
        .unwrap();
    let mut w2 = Worker::open_with(
        &h2.local,
        h2.addr,
        "person-key",
        h2.spaces.path(),
        |req: TurnRequest| async move {
            let mut steer = req.steer;
            if let Some(started) = steer.started.take() {
                let _ = started.send("initial-id".into());
            }
            Ok(Turn {
                usage: None,
                id: "final-id".into(),
                text: "done".into(),
            })
        },
    )
    .unwrap();
    wait_until(Duration::from_secs(10), || {
        w2.tick().unwrap();
        count(&h2, "SELECT count(*) FROM sessions WHERE state='done'") == 1
    });
    assert_eq!(
        count(
            &h2,
            "SELECT count(*) FROM sessions WHERE state='done' AND harness_session_id='final-id'",
        ),
        1
    );
    w2.shutdown().unwrap();
}
