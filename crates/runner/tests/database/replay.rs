use crate::support;
use hyperidle_runner::CancellationToken;
use hyperidle_runner::delivery::flush;
use hyperidle_storage::{Store, keys::*, reports::*};
use postgres::{Client, NoTls};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use support::Databases;

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let mut header_end = None;
    let mut content_len = 0usize;
    loop {
        let n = stream.read(&mut chunk).unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let headers = String::from_utf8_lossy(&buf[..pos]);
            for line in headers.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn spawn_scripted_http(
    responses: Vec<(&'static str, &'static str)>,
) -> (SocketAddr, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let mut seen = Vec::new();
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            seen.push(read_http_request(&mut stream));
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
        seen
    });
    (addr, handle)
}
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn interrupted_ack() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "local", Store::Runner, "runner-db");
    let remote = temp.prepare(&url, "remote", Store::LocalWorkspace, "db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    ws.batch_execute(r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('bot','Bot','ai','agent','active','2025',encode(sha256('secret'),'hex'));
 INSERT INTO teams(id,name,created_at) VALUES('t','Test','2025');
 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES ('th','team','t','bot','["bot"]','2025','2025');
 INSERT INTO tasks(id,team_id,title,state,thread_id,created_at,updated_at) VALUES('a','t','Proof','accepted','th','2025','2025');"#).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let addr = runtime.block_on(async {
        let (db, driver) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(driver);
        let app = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { hyperidle_server::serve(listener, app).await });
        addr
    });
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();
    for payload in [
        r#"{"state":"running","taskId":"a","tokensJson":"{\"fast\":4}"}"#,
        r#"{"state":"ended","taskId":"a","tokensJson":"{\"fast\":7}"}"#,
    ] {
        persist_pending_report(&mut runner, "session", "bot", payload, now).unwrap();
    }
    let initial = load_pending_reports(&mut runner).unwrap();
    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    assert_eq!(initial, load_pending_reports(&mut runner).unwrap());
    persist_agent_runner_key(&mut runner, "bot", "wrong", now).unwrap();
    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    let queued = load_pending_reports(&mut runner).unwrap();
    assert_eq!((queued[0].attempt_count, queued[1].attempt_count), (1, 0));
    persist_agent_runner_key(&mut runner, "bot", "secret", now).unwrap();
    assert!(!release_agent_runner_key(&mut runner, "bot", "secret").unwrap());
    runner.batch_execute("CREATE FUNCTION deny_ack() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'interrupted'; END $$; CREATE TRIGGER deny BEFORE DELETE ON pending_session_reports FOR EACH ROW EXECUTE FUNCTION deny_ack()").unwrap();
    let later = "2026-01-01T00:00:05.000Z";
    assert!(flush(&mut runner, addr, |_| Ok(later.into()), &cancel).is_err());
    drop(runner);
    let check = |ws: &mut Client, state: &str, usage: i32, count: usize| {
        let row=ws.query_one("SELECT s.state,s.received_report_ids::text[],(t.tokens_actual_json::jsonb->>'fast')::int FROM agent_sessions s JOIN tasks t ON t.id=s.task_id WHERE s.id='session'",&[]).unwrap();
        assert_eq!(row.get::<_, &str>(0), state);
        assert_eq!(
            row.get::<_, Vec<String>>(1),
            initial[..count]
                .iter()
                .map(|r| r.report_id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(row.get::<_, i32>(2), usage);
    };
    check(&mut ws, "running", 4, 1);
    let mut runner = Client::connect(&local, NoTls).unwrap();
    runner
        .batch_execute("DROP TRIGGER deny ON pending_session_reports")
        .unwrap();
    flush(&mut runner, addr, |_| Ok(later.into()), &cancel).unwrap();
    check(&mut ws, "ended", 11, 2);
    assert!(load_pending_reports(&mut runner).unwrap().is_empty());
    // The first report comes due during the load. One queued after the load waits for the next sweep.
    let due = "2026-12-17T10:00:01.000Z";
    let payload = r#"{"state":"running","taskId":"a"}"#;
    persist_pending_report(&mut runner, "due", "bot", payload, due).unwrap();
    flush(
        &mut runner,
        addr,
        |db| {
            persist_pending_report(db, "next", "bot", payload, due)?;
            Ok(due.into())
        },
        &cancel,
    )
    .unwrap();
    let pending = load_pending_reports(&mut runner).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].session_id, "next");
    flush(&mut runner, addr, |_| Ok(due.into()), &cancel).unwrap();
    assert!(load_pending_reports(&mut runner).unwrap().is_empty());
    assert!(release_agent_runner_key(&mut runner, "bot", "secret").unwrap());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn local_only_and_redirect_guard() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "local_only", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();
    persist_agent_runner_key(&mut runner, "bot", "secret-key", now).unwrap();
    persist_pending_report(&mut runner, "s1", "bot", r#"{"state":"running"}"#, now).unwrap();

    // Non-loopback addresses are rejected without modifying queue state.
    for addr in [
        SocketAddr::from(([192, 0, 2, 1], 3001)),
        SocketAddr::from(([0, 0, 0, 0], 3001)),
    ] {
        flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    }
    let queued = load_pending_reports(&mut runner).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].attempt_count, 0);

    // A loopback redirect must not be followed (never leaks X-API-Key to redirect target).
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let target_addr = target.local_addr().unwrap();

    let redirector = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirector_addr = redirector.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = redirector.accept().unwrap();
        let _ = read_http_request(&mut stream);
        let resp = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.flush().unwrap();
    });

    flush(&mut runner, redirector_addr, |_| Ok(now.into()), &cancel).unwrap();
    handle.join().unwrap();
    assert!(matches!(
        target.accept(),
        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
    let queued = load_pending_reports(&mut runner).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].attempt_count, 1);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn permanent_refusal_and_ack_validation() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "ack", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();
    persist_agent_runner_key(&mut runner, "bot", "secret", now).unwrap();

    // 1: 422 ActionResult refusal (with problems) -> dropped
    // 2: 403 ActionResult refusal (with problems) -> dropped
    // 3: 403 without problems array -> NOT a valid ActionResult refusal, must retry
    // 4: 400 validation error -> must retry (matches TS core-door.ts)
    // 5: 503 unavailable -> must retry
    // 6: 200 with ok:true -> acked
    for s in ["s-422", "s-403-ok", "s-403-bare", "s-400", "s-503", "s-200"] {
        persist_pending_report(&mut runner, s, "bot", r#"{"state":"running"}"#, now).unwrap();
    }
    let (addr, server) = spawn_scripted_http(vec![
        (
            "422 Unprocessable Entity",
            r#"{"ok":false,"problems":[{"code":"forbidden","message":"not yours"}]}"#,
        ),
        (
            "403 Forbidden",
            r#"{"ok":false,"problems":[{"code":"no_person","message":"no person"}]}"#,
        ),
        ("403 Forbidden", r#"{"ok":false}"#),
        (
            "400 Bad Request",
            r#"{"error":"Validation failed","code":"VALIDATION_ERROR"}"#,
        ),
        ("503 Service Unavailable", r#"{"error":"Unavailable"}"#),
        ("200 OK", r#"{"ok":true,"data":{"id":"s-200"}}"#),
    ]);

    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    let seen = server.join().unwrap();
    assert_eq!(seen.len(), 6);

    let remaining: Vec<(String, i32)> = load_pending_reports(&mut runner)
        .unwrap()
        .into_iter()
        .map(|r| (r.session_id, r.attempt_count))
        .collect();
    assert_eq!(
        remaining,
        vec![
            ("s-403-bare".into(), 1),
            ("s-400".into(), 1),
            ("s-503".into(), 1),
        ]
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn cancellation_stops_between_reports() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "cancel", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    persist_agent_runner_key(&mut runner, "bot", "secret", now).unwrap();
    persist_pending_report(&mut runner, "s1", "bot", r#"{"state":"running"}"#, now).unwrap();
    persist_pending_report(&mut runner, "s2", "bot", r#"{"state":"running"}"#, now).unwrap();

    // Pre-cancelled token sends nothing and leaves queue untouched.
    let pre_cancel = CancellationToken::new();
    pre_cancel.cancel();
    let unused = TcpListener::bind("127.0.0.1:0").unwrap();
    unused.set_nonblocking(true).unwrap();
    flush(
        &mut runner,
        unused.local_addr().unwrap(),
        |_| Ok(now.into()),
        &pre_cancel,
    )
    .unwrap();
    assert!(matches!(
        unused.accept(),
        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
    assert_eq!(load_pending_reports(&mut runner).unwrap().len(), 2);

    // Cancelling while row 1 is in flight still acknowledges row 1 and skips row 2.
    let cancel = CancellationToken::new();
    let cancel_in_server = cancel.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        cancel_in_server.cancel();
        let body = r#"{"ok":true,"data":{}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.flush().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(
            listener.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    });

    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    handle.join().unwrap();
    let remaining = load_pending_reports(&mut runner).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].session_id, "s2");
    assert_eq!(remaining[0].attempt_count, 0);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn key_handling_moved_away_and_mid_flush_revocation() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "keys", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let mut peer = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();

    persist_agent_runner_key(&mut runner, "active", "active-key", now).unwrap();
    persist_agent_runner_key(&mut runner, "away-before", "away-key", now).unwrap();
    mark_agent_runner_key_moved_away(&mut runner, "away-before", "away-key", now).unwrap();
    persist_agent_runner_key(&mut runner, "away-mid", "mid-key", now).unwrap();
    persist_agent_runner_key(&mut runner, "blank", "   ", now).unwrap();

    persist_pending_report(
        &mut runner,
        "s-away-before",
        "away-before",
        r#"{"state":"running"}"#,
        now,
    )
    .unwrap();
    persist_pending_report(
        &mut runner,
        "s-blank",
        "blank",
        r#"{"state":"running"}"#,
        now,
    )
    .unwrap();
    persist_pending_report(
        &mut runner,
        "s-active",
        "active",
        r#"{"state":"running"}"#,
        now,
    )
    .unwrap();
    persist_pending_report(
        &mut runner,
        "s-away-mid",
        "away-mid",
        r#"{"state":"running"}"#,
        now,
    )
    .unwrap();

    // While s-active is in flight, mark away-mid moved_away on another DB connection.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx_seen, rx_seen) = mpsc::channel();
    let (tx_go, rx_go) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let req = read_http_request(&mut stream);
        tx_seen.send(req).unwrap();
        rx_go.recv().unwrap();
        let body = r#"{"ok":true,"data":{}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.flush().unwrap();
        listener.set_nonblocking(true).unwrap();
        // No second request may arrive for away-mid, away-before, or blank.
        thread::sleep(Duration::from_millis(50));
        assert!(
            matches!(listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "expected no HTTP request for moved-away or blank keys"
        );
    });

    let local_for_flush = local.clone();
    let cancel_for_flush = cancel.clone();
    let flusher = thread::spawn(move || {
        let mut conn = Client::connect(&local_for_flush, NoTls).unwrap();
        flush(&mut conn, addr, |_| Ok(now.into()), &cancel_for_flush).unwrap();
    });

    let req = rx_seen.recv().unwrap();
    assert!(req.contains("s-active"));
    mark_agent_runner_key_moved_away(&mut peer, "away-mid", "mid-key", now).unwrap();
    tx_go.send(()).unwrap();

    flusher.join().unwrap();
    handle.join().unwrap();

    let remaining: Vec<(String, i32)> = load_pending_reports(&mut runner)
        .unwrap()
        .into_iter()
        .map(|r| (r.session_id, r.attempt_count))
        .collect();
    assert_eq!(
        remaining,
        vec![
            ("s-away-before".into(), 0),
            ("s-blank".into(), 0),
            ("s-away-mid".into(), 0),
        ]
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn concurrency_advisory_lock_skips_overlap_and_releases_after_error() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "conc", Store::Runner, "runner-db");
    let mut runner1 = Client::connect(&local, NoTls).unwrap();
    let mut runner2 = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();

    persist_agent_runner_key(&mut runner1, "bot", "secret", now).unwrap();
    persist_pending_report(&mut runner1, "s1", "bot", r#"{"state":"running"}"#, now).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx_in_flight, rx_in_flight) = mpsc::channel();
    let (tx_release, rx_release) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        tx_in_flight.send(()).unwrap();
        rx_release.recv().unwrap();
        let body = r#"{"ok":true,"data":{}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
        stream.flush().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(matches!(
            listener.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    });

    let local1 = local.clone();
    let cancel1 = cancel.clone();
    let t1 = thread::spawn(move || {
        let mut conn = Client::connect(&local1, NoTls).unwrap();
        flush(&mut conn, addr, |_| Ok(now.into()), &cancel1).unwrap();
    });

    rx_in_flight.recv().unwrap();
    // Concurrent flush on runner2 must skip immediately without sending a duplicate.
    flush(&mut runner2, addr, |_| Ok(now.into()), &cancel).unwrap();
    tx_release.send(()).unwrap();
    t1.join().unwrap();
    server.join().unwrap();
    assert!(load_pending_reports(&mut runner2).unwrap().is_empty());

    // After a DB error during flush, the advisory lock must be released even while runner1 stays open.
    persist_pending_report(&mut runner1, "s2", "bot", r#"{"state":"running"}"#, now).unwrap();
    runner1
        .batch_execute(
            "CREATE FUNCTION deny_ack_conc() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$;
             CREATE TRIGGER deny_conc BEFORE DELETE ON pending_session_reports FOR EACH ROW EXECUTE FUNCTION deny_ack_conc();",
        )
        .unwrap();
    let (addr2, server2) = spawn_scripted_http(vec![
        ("200 OK", r#"{"ok":true,"data":{}}"#),
        ("200 OK", r#"{"ok":true,"data":{}}"#),
    ]);
    let err = flush(&mut runner1, addr2, |_| Ok(now.into()), &cancel).unwrap_err();
    assert_eq!(err.as_db_error().map(|e| e.message()), Some("boom"));
    // Keep runner1 alive! runner2 must be able to acquire the lock and flush once trigger is dropped.
    runner2
        .batch_execute("DROP TRIGGER deny_conc ON pending_session_reports")
        .unwrap();
    flush(&mut runner2, addr2, |_| Ok(now.into()), &cancel).unwrap();
    server2.join().unwrap();
    assert!(load_pending_reports(&mut runner1).unwrap().is_empty());

    // If unlock also fails (e.g. inside an aborted transaction), flush preserves the original error.
    persist_pending_report(&mut runner1, "s3", "bot", r#"{"state":"running"}"#, now).unwrap();
    runner1
        .batch_execute(
            "CREATE TRIGGER deny_conc2 BEFORE DELETE ON pending_session_reports FOR EACH ROW EXECUTE FUNCTION deny_ack_conc();",
        )
        .unwrap();
    let (addr3, server3) = spawn_scripted_http(vec![("200 OK", r#"{"ok":true,"data":{}}"#)]);
    runner1.batch_execute("BEGIN").unwrap();
    let err = flush(&mut runner1, addr3, |_| Ok(now.into()), &cancel).unwrap_err();
    assert_eq!(err.as_db_error().map(|e| e.message()), Some("boom"));
    runner1.batch_execute("ROLLBACK").unwrap();
    runner1
        .batch_execute("SELECT pg_advisory_unlock(106514, COALESCE(hashtext(current_schema()), 0))")
        .unwrap();
    server3.join().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn request_timeout_matches_five_seconds() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "timeout", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();
    persist_agent_runner_key(&mut runner, "bot", "secret", now).unwrap();
    persist_pending_report(&mut runner, "s-hang", "bot", r#"{"state":"running"}"#, now).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx_done, rx_done) = mpsc::channel();
    let holder = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut stream);
        // Hold the socket open until the client times out.
        let _ = rx_done.recv_timeout(Duration::from_secs(12));
    });

    let started = Instant::now();
    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    let elapsed = started.elapsed();
    let _ = tx_done.send(());
    holder.join().unwrap();

    assert!(
        elapsed >= Duration::from_secs(4) && elapsed < Duration::from_secs(7),
        "expected ~5s timeout matching TS reportDoor, got {elapsed:?}"
    );
    let queued = load_pending_reports(&mut runner).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].attempt_count, 1);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_report_that_cannot_go_holds_back_only_its_own_session() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "held", Store::Runner, "runner-db");
    let mut runner = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    let cancel = CancellationToken::new();
    persist_agent_runner_key(&mut runner, "bot", "secret", now).unwrap();
    persist_agent_runner_key(&mut runner, "blank", "  ", now).unwrap();
    let forged = r#"{"id":"x","reportId":"x","agentId":"x","sessionId":"x","state":"running"}"#;
    for (session, agent, payload, due) in [
        ("later", "bot", "{}", "2026-01-02T00:00:00.000Z"),
        ("later", "bot", "{}", now),
        ("no-key", "nobody", "{}", now),
        ("blank-key", "blank", "{}", now),
        ("bad-json", "bot", "{", now),
        ("bad-json", "bot", "{}", now),
        ("array", "bot", "[]", now),
        ("ready", "bot", forged, now),
        ("ready", "bot", "{}", now),
    ] {
        persist_pending_report(&mut runner, session, agent, payload, due).unwrap();
    }
    let ready: Vec<String> = load_pending_reports(&mut runner)
        .unwrap()
        .into_iter()
        .filter(|r| r.session_id == "ready")
        .map(|r| r.report_id)
        .collect();
    let ok = ("200 OK", r#"{"ok":true,"data":{}}"#);
    let (addr, server) = spawn_scripted_http(vec![ok, ok]);
    flush(&mut runner, addr, |_| Ok(now.into()), &cancel).unwrap();
    let sent = server.join().unwrap();
    for (request, report) in sent.iter().zip(&ready) {
        let body = request.split_once("\r\n\r\n").unwrap().1;
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            (&body["id"], &body["reportId"]),
            (&"ready".into(), &report.as_str().into())
        );
        assert!(body.get("agentId").is_none() && body.get("sessionId").is_none());
    }
    let left: Vec<(String, i32)> = load_pending_reports(&mut runner)
        .unwrap()
        .into_iter()
        .map(|r| (r.session_id, r.attempt_count))
        .collect();
    let want = [
        ("later", 0),
        ("later", 0),
        ("no-key", 0),
        ("blank-key", 0),
        ("bad-json", 1),
        ("bad-json", 0),
        ("array", 1),
    ];
    assert_eq!(left, want.map(|(s, n)| (s.to_owned(), n)));

    // A key that cannot be read ends the sweep, with the queue as it was.
    runner
        .batch_execute("ALTER TABLE agent_runner_keys RENAME TO gone")
        .unwrap();
    let later = "2026-01-03T00:00:00.000Z";
    assert!(flush(&mut runner, addr, |_| Ok(later.into()), &cancel).is_err());
    assert_eq!(load_pending_reports(&mut runner).unwrap().len(), 7);
}
