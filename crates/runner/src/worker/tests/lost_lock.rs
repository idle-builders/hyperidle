//! The connection holding the profile lock is lost while its runner lives on, and a second
//! runner starts.
use super::*;

/// Ends the database session that holds the profile lock, as a lost connection would.
fn lose_lock(local: &str) {
    let mut db = Client::connect(local, NoTls).unwrap();
    let holder = "SELECT pid FROM pg_locks WHERE locktype='advisory' AND classid=106517
                  AND database=(SELECT oid FROM pg_database WHERE datname=current_database())";
    let lost = db
        .execute(
            &format!("SELECT pg_terminate_backend(pid) FROM ({holder}) h"),
            &[],
        )
        .unwrap();
    assert_eq!(lost, 1);
    wait_until(Duration::from_secs(5), || {
        db.query(holder, &[]).unwrap().is_empty()
    });
}

/// A runner whose agent works until it is stopped.
fn open(h: &Harness, launched: &Arc<AtomicUsize>, stopped: &Arc<AtomicUsize>) -> Worker {
    let (launched, stopped) = (launched.clone(), stopped.clone());
    Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let (launched, stopped) = (launched.clone(), stopped.clone());
            async move {
                launched.fetch_add(1, Ordering::SeqCst);
                req.cancel.cancelled().await;
                stopped.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::new(io::ErrorKind::Interrupted, "Turn cancelled"))
            }
        },
    )
    .unwrap()
}

fn queue_task(db: &mut Client) -> String {
    enqueue(
        db,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "run-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap()
}

/// What the server holds of the agent's runs: how each ended and how many reports it applied.
fn on_server(h: &Harness) -> Vec<(String, Option<String>, i32)> {
    server_runs(&mut h.ws())
}

fn server_runs(db: &mut Client) -> Vec<(String, Option<String>, i32)> {
    db.query(
        "SELECT state, outcome, cardinality(received_report_ids)
             FROM agent_sessions WHERE agent_id='bot'",
        &[],
    )
    .unwrap()
    .iter()
    .map(|row| (row.get(0), row.get(1), row.get(2)))
    .collect()
}

fn pending(db: &mut Client) -> usize {
    db.query("SELECT FROM pending_session_reports", &[])
        .unwrap()
        .len()
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_second_runner_does_not_start_a_run_the_first_still_has() {
    let h = Harness::new("lost_running");
    h.seed_basic_workspace();
    let mut db = h.local();
    let [first, first_stopped, second, second_stopped] =
        [(); 4].map(|_| Arc::new(AtomicUsize::new(0)));
    // The first runner's report of the start cannot leave yet.
    h.broken.lock().unwrap().push("/api/actions/edit_session");
    let mut one = open(&h, &first, &first_stopped);
    let request = queue_task(&mut db);
    one.tick().unwrap();
    wait_until(Duration::from_secs(3), || first.load(Ordering::SeqCst) == 1);
    assert_eq!(pending(&mut db), 1);

    lose_lock(&h.local);
    let mut two = open(&h, &second, &second_stopped);
    h.broken.lock().unwrap().clear();
    // The failed send put the report off for a few seconds.
    db.execute(
        "UPDATE pending_session_reports SET next_retry_at=created_at",
        &[],
    )
    .unwrap();
    two.tick().unwrap();
    two.tick().unwrap();

    // The first notices at its next look and sends nothing; its agent works until it is dropped.
    assert!(matches!(one.tick(), Err(Error::Database)));
    assert_eq!(first_stopped.load(Ordering::SeqCst), 0);
    drop(one);
    assert_eq!(first_stopped.load(Ordering::SeqCst), 1);
    two.tick().unwrap();

    assert_eq!(second.load(Ordering::SeqCst), 0);
    let row = db
        .query_one(
            "SELECT status, error_code FROM agent_session_requests WHERE id=$1",
            &[&request],
        )
        .unwrap();
    assert_eq!(row.get::<_, String>(0), "failed");
    assert_eq!(row.get::<_, String>(1), "RUNTIME_LOST");
    assert_eq!(pending(&mut db), 0);
    // The start and the end, each applied once, to one session.
    assert_eq!(on_server(&h), [("ended".into(), Some("failed".into()), 2)]);
    two.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_report_sent_again_by_the_second_runner_counts_once() {
    let h = Harness::new("lost_report");
    h.seed_basic_workspace();
    let mut db = h.local();
    let [first, first_stopped, second, second_stopped] =
        [(); 4].map(|_| Arc::new(AtomicUsize::new(0)));
    let mut one = open(&h, &first, &first_stopped);
    queue_task(&mut db);
    let local = h.local.clone();
    *h.applied.lock().unwrap() = Some(Box::new(move || lose_lock(&local)));

    // The server has the report; the first cannot take it off its list any more.
    assert!(one.tick().is_err());
    assert_eq!(pending(&mut db), 1);
    assert_eq!(on_server(&h), [("running".into(), None, 1)]);
    let mut two = open(&h, &second, &second_stopped);
    // At the second runner's first reply the start must still be the only receipt.
    let (sent, received) = std::sync::mpsc::channel();
    let remote = h.remote.clone();
    *h.applied.lock().unwrap() = Some(Box::new(move || {
        let mut db = Client::connect(&remote, NoTls).unwrap();
        sent.send(server_runs(&mut db)).unwrap();
    }));
    two.tick().unwrap();
    assert_eq!(received.try_recv().unwrap(), [("running".into(), None, 1)]);
    drop(one);

    assert_eq!(second.load(Ordering::SeqCst), 0);
    assert_eq!(pending(&mut db), 0);
    assert_eq!(on_server(&h), [("ended".into(), Some("failed".into()), 2)]);
    two.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_claim_taken_over_cannot_be_started_by_the_first_runner() {
    let h = Harness::new("lost_claim");
    let mut db = h.local();
    queue_task(&mut db);
    // Renewal checks the database clock. Keep the old lease live so only its token rules it out.
    let now = "9998-01-01T00:00:00.000Z";
    let claim = |db: &mut Client| {
        queue::claim(db, "runner", now, 30_000, &[], &[])
            .unwrap()
            .unwrap()
    };
    // The first runner has taken the request and not yet started it.
    let old = claim(&mut db);
    // The second puts it back as it starts, and takes it.
    crate::sessions::recover(&mut db, now).unwrap();
    let new = claim(&mut db);

    assert!(!queue::renew(&mut db, &old, 30_000).unwrap());
    let admit = |db: &mut Client, lease| {
        crate::sessions::admit(db, lease, "default", "folder", now).unwrap()
    };
    assert!(admit(&mut db, &old).is_none());
    assert!(admit(&mut db, &new).is_some());
}
