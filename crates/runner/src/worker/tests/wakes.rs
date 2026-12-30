//! What a look finds after a wake, and without one.
use super::*;

/// One run of `bot` that lasts until it is cancelled.
fn open(h: &Harness, addr: SocketAddr) -> Worker {
    Worker::open_with(
        &h.local,
        addr,
        "person-key",
        h.spaces.path(),
        |req: TurnRequest| async move {
            req.cancel.cancelled().await;
            Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
        },
    )
    .unwrap()
}

fn woken(h: &Harness, worker: &Worker, within: Duration) -> bool {
    let ready = worker.wakeup();
    h._rt
        .block_on(async { tokio::time::timeout(within, ready.notified()).await.is_ok() })
}

/// The first look and every look its sockets ask for as they connect.
fn settle(h: &Harness, worker: &mut Worker, at: Instant) {
    worker.tick_at(at).unwrap();
    wait_until(Duration::from_secs(10), || {
        h.ws()
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id IN ('bot','bot2') AND read_at IS NULL",
                &[],
            )
            .unwrap()
            .get::<_, i64>(0)
            == 0
    });
    while woken(h, worker, Duration::from_millis(500)) {
        worker.tick_at(at).unwrap();
    }
}

fn started(name: &str) -> (Harness, Worker, Instant) {
    let h = Harness::new(name);
    h.seed_basic_workspace();
    let mut worker = open(&h, h.addr);
    let at = Instant::now();
    settle(&h, &mut worker, at);
    (h, worker, at)
}

/// Stops a session through the server, which leaves the agent a row and wakes its socket.
fn stop(addr: SocketAddr, remote: &str, agent: &str, session: &str) {
    Client::connect(remote, NoTls)
        .unwrap()
        .execute(
            "INSERT INTO agent_sessions(id,agent_id,state,started_at) VALUES($1,$2,'running','2025')",
            &[&session, &agent],
        )
        .unwrap();
    post(
        format!("http://{addr}/api/actions/stop_session"),
        "person-key",
        &json!({"id":session}),
    );
}

/// A row nobody is woken for.
fn lost(h: &Harness, agent: &str, id: &str) {
    h.ws()
        .execute(
            "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
             VALUES($1,$2,'stop',$1,$1,'2026-01-01T00:00:00.000Z')",
            &[&id, &agent],
        )
        .unwrap();
}

fn unread(h: &Harness, agent: &str) -> i64 {
    h.ws()
        .query_one(
            "SELECT count(*) FROM inbox WHERE user_id=$1 AND read_at IS NULL",
            &[&agent],
        )
        .unwrap()
        .get(0)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn each_agent_a_wake_was_for_is_served_also_when_wakes_merge() {
    let (h, mut worker, at) = started("wake_agents");
    stop(h.addr, &h.remote, "bot", "one");
    assert!(woken(&h, &worker, Duration::from_secs(5)));
    worker.tick_at(at).unwrap();
    assert_eq!(unread(&h, "bot"), 0);

    while woken(&h, &worker, Duration::from_millis(300)) {
        worker.tick_at(at).unwrap();
    }
    stop(h.addr, &h.remote, "bot", "two");
    stop(h.addr, &h.remote, "bot2", "three");
    // Both arrive before the one look.
    std::thread::sleep(Duration::from_millis(500));
    assert!(woken(&h, &worker, Duration::from_secs(5)));
    worker.tick_at(at).unwrap();
    assert_eq!((unread(&h, "bot"), unread(&h, "bot2")), (0, 0));
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_wake_that_arrives_during_a_look_is_served_by_the_next() {
    let (h, mut worker, at) = started("wake_during");
    let (addr, remote) = (h.addr, h.remote.clone());
    stop(addr, &remote, "bot", "one");
    assert!(woken(&h, &worker, Duration::from_secs(5)));
    // Runs as the look marks the first row read.
    *h.applied.lock().unwrap() = Some(Box::new(move || stop(addr, &remote, "bot", "two")));
    worker.tick_at(at).unwrap();
    wait_until(Duration::from_secs(10), || {
        if woken(&h, &worker, Duration::from_millis(100)) {
            worker.tick_at(at).unwrap();
        }
        unread(&h, "bot") == 0
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_lost_wake_is_found_after_30_seconds_however_many_other_wakes_came() {
    let (h, mut worker, at) = started("wake_lost");
    lost(&h, "bot2", "unheard");
    for (after, session) in [(10, "one"), (20, "two")] {
        stop(h.addr, &h.remote, "bot", session);
        assert!(woken(&h, &worker, Duration::from_secs(5)));
        worker.tick_at(at + Duration::from_secs(after)).unwrap();
    }
    worker.tick_at(at + Duration::from_secs(30)).unwrap();
    assert_eq!(unread(&h, "bot2"), 0);
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn what_arrived_while_a_socket_was_down_is_found_when_it_connects_again() {
    let h = Harness::new("wake_reconnect");
    h.seed_basic_workspace();
    // Stands between the runner and the server, so that its connections can be cut.
    let lines: Arc<Mutex<Vec<tokio::task::AbortHandle>>> = Arc::default();
    let held = lines.clone();
    let server = h.addr;
    let proxy = h._rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let line = tokio::spawn(async move {
                    let mut to = tokio::net::TcpStream::connect(server).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                });
                held.lock().unwrap().push(line.abort_handle());
            }
        });
        addr
    });
    let mut worker = open(&h, proxy);
    let at = Instant::now();
    settle(&h, &mut worker, at);
    lost(&h, "bot2", "unheard");
    for line in lines.lock().unwrap().drain(..) {
        line.abort();
    }
    wait_until(Duration::from_secs(10), || {
        if woken(&h, &worker, Duration::from_millis(100)) {
            let _ = worker.tick_at(at);
        }
        unread(&h, "bot2") == 0
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_running_agents_lost_wake_and_lost_key_are_found_by_the_next_look() {
    let (h, mut worker, at) = started("wake_running");
    enqueue(
        &mut h.local(),
        &json!({"sourceKind":"task","sourceId":"task-1","taskId":"task-1","defaultAgentId":"bot",
                "streamId":"task:task-1","sourceCorrelation":{"taskId":"task-1"}}),
        "run",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    worker.tick_at(at).unwrap();
    assert_eq!(worker.active.len(), 1);
    assert_eq!(worker.idle_seconds().unwrap(), 1);
    lost(&h, "bot", "unheard");
    worker.tick_at(at).unwrap();
    assert_eq!(unread(&h, "bot"), 0);

    h.ws()
        .execute("UPDATE users SET key_hash='moved' WHERE id='bot'", &[])
        .unwrap();
    worker.tick_at(at).unwrap();
    assert!(worker.active.iter().all(|a| a.cancel.is_cancelled()));
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_partial_second_until_the_full_look_is_not_rounded_up() {
    let h = Harness::new("wake_deadline");
    h.seed_basic_workspace();
    let mut worker = open(&h, h.addr);
    worker
        .tick_at(Instant::now() - Duration::from_millis(29_750))
        .unwrap();
    assert!(worker.idle_wait().unwrap() <= Duration::from_millis(250));
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_program_started_on_a_task_or_named_in_a_message_is_held_at_once() {
    let (h, mut worker, at) = started("wake_new_run");
    let started = [
        (
            "edit_task",
            json!({"title":"Launch","teamId":"t","startRun":true,"state":"accepted","program":"codex"}),
        ),
        (
            "send_message",
            json!({"threadId":"th","text":"@claude look"}),
        ),
    ];
    for (held, (action, input)) in (1..).zip(started) {
        post(
            format!("http://{}/api/actions/{action}", h.addr),
            "person-key",
            &input,
        );
        wait_until(Duration::from_secs(10), || {
            if woken(&h, &worker, Duration::from_millis(100)) {
                worker.tick_at(at).unwrap();
            }
            h.ws()
                .query_one(
                    "SELECT count(*) FROM users WHERE run AND key_hash IS NOT NULL",
                    &[],
                )
                .unwrap()
                .get::<_, i64>(0)
                == held
        });
    }
    worker.shutdown().unwrap();
}
