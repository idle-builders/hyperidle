use crate::CancellationToken;
use crate::Server;
use hyperidle_http::{Blocking, ClientRequest};
use hyperidle_pg::blocking::{Client, Error};
use hyperidle_storage::reports::*;
use serde_json::Value;
use std::{collections::HashSet, time::Duration};

/// Matches the TS `reportDoor` request timeout (`AbortSignal.timeout(5_000)`).
const REPORT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY_BYTES: usize = 1024 * 1024;
const FLUSH_LOCK_KEY: i32 = 106_514;

fn build_http(timeout: Duration) -> Blocking {
    crate::server::http(timeout)
}

fn send_report(http: &Blocking, addr: impl Into<Server>, key: &str, body: &Value) -> bool {
    let addr = addr.into();
    if !addr.allowed() {
        return false;
    }
    let request = ClientRequest::action(&addr.0, "actions/edit_session", key, body);
    let response = match http.open(&request) {
        Ok(response) => response,
        Err(err) => {
            hyperidle_domain::log::error(
                "runner",
                "edit_session report failed",
                serde_json::json!({
                    "sessionId": body["id"],
                    "state": body["state"],
                    "errorMessage": err.to_string(),
                }),
            );
            return false;
        }
    };
    let status = response.status();
    if !matches!(status, 200 | 403 | 422) {
        hyperidle_domain::log::error(
            "runner",
            "edit_session report failed",
            serde_json::json!({
                "sessionId": body["id"],
                "state": body["state"],
                "status": status,
            }),
        );
        return false;
    }
    let Ok(bytes) = response.read_to_end_limited(MAX_REPLY_BYTES) else {
        return false;
    };
    let Ok(reply) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    match (status, reply["ok"].as_bool()) {
        (200, Some(true)) => true,
        (403 | 422, Some(false)) if reply["problems"].is_array() => {
            hyperidle_domain::log::warn(
                "runner",
                "edit_session report permanently refused; dropping",
                serde_json::json!({"status": status}),
            );
            true
        }
        _ => false,
    }
}

struct AdvisoryLockGuard<'a> {
    db: &'a mut Client,
    locked: bool,
}

impl<'a> AdvisoryLockGuard<'a> {
    fn try_acquire(db: &'a mut Client) -> Result<Option<Self>, Error> {
        let acquired = db
            .query_one(
                "SELECT pg_try_advisory_lock($1, COALESCE(hashtext(current_schema()), 0))",
                &[&FLUSH_LOCK_KEY],
            )?
            .try_get::<_, bool>(0)?;
        Ok(acquired.then(|| Self { db, locked: true }))
    }

    fn release(mut self) -> Result<(), Error> {
        self.locked = false;
        self.db.query_one(
            "SELECT pg_advisory_unlock($1, COALESCE(hashtext(current_schema()), 0))",
            &[&FLUSH_LOCK_KEY],
        )?;
        Ok(())
    }
}

impl Drop for AdvisoryLockGuard<'_> {
    fn drop(&mut self) {
        if self.locked {
            let _ = self.db.execute(
                "SELECT pg_advisory_unlock($1, COALESCE(hashtext(current_schema()), 0))",
                &[&FLUSH_LOCK_KEY],
            );
        }
    }
}

/// Delivers in the queue's order. A report that stays holds back the later ones of its session.
fn deliver(
    db: &mut Client,
    addr: Server,
    rows: &[PendingSessionReport],
    now: &str,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    let http = build_http(REPORT_TIMEOUT);
    let mut blocked_sessions = HashSet::new();
    for row in rows {
        if cancel.is_cancelled() {
            break;
        }
        let session = row.session_id.as_str();
        if blocked_sessions.contains(session) {
            continue;
        }
        if row.next_retry_at.as_str() > now {
            blocked_sessions.insert(session);
            continue;
        }
        let key = db
            .query_opt(
                "SELECT agent_key FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
                &[&row.agent_id],
            )?
            .map(|found| found.try_get::<_, String>(0))
            .transpose()?;
        let Some(key) = key.filter(|key| !key.trim().is_empty()) else {
            blocked_sessions.insert(session);
            continue;
        };
        if let Ok(Value::Object(mut body)) = serde_json::from_str(&row.payload_json) {
            body.remove("agentId");
            body.remove("sessionId");
            body.insert("id".into(), Value::String(row.session_id.clone()));
            body.insert("reportId".into(), Value::String(row.report_id.clone()));
            if send_report(&http, addr.clone(), &key, &Value::Object(body)) {
                delete_pending_report(db, row.sequence)?;
                continue;
            }
        }
        record_pending_report_failure(db, row.sequence, row.attempt_count, now)?;
        blocked_sessions.insert(session);
    }
    Ok(())
}

/// Flush on a dedicated blocking connection. Each acknowledgment commits independently.
pub fn flush(
    db: &mut Client,
    addr: impl Into<Server>,
    clock: impl FnOnce(&mut Client) -> Result<String, Error>,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    let addr = addr.into();
    if cancel.is_cancelled() || !addr.allowed() {
        return Ok(());
    }
    let Some(lock) = AdvisoryLockGuard::try_acquire(db)? else {
        return Ok(());
    };
    let result = (|| {
        let rows = load_pending_reports(lock.db)?;
        if rows.is_empty() {
            return Ok(());
        }
        // A retry can come due while the queue loads.
        let now = clock(lock.db)?;
        deliver(lock.db, addr, &rows, &now, cancel)
    })();
    let unlock = lock.release();
    result.and(unlock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpListener},
        sync::mpsc,
        thread,
        time::Instant,
    };

    fn serve_once(
        status: &'static str,
        body: &'static str,
    ) -> (SocketAddr, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });
        (addr, handle)
    }

    #[test]
    fn report_timeout_matches_ts_five_seconds() {
        assert_eq!(REPORT_TIMEOUT, Duration::from_secs(5));
    }

    #[test]
    fn send_report_rejects_non_loopback_and_enforces_timeout() {
        let http = build_http(Duration::from_millis(150));
        assert!(!send_report(
            &http,
            SocketAddr::from(([192, 0, 2, 1], 3001)),
            "secret",
            &json!({"id":"s","reportId":"r","state":"running"}),
        ));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let holder = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = rx.recv_timeout(Duration::from_secs(2));
        });
        let started = Instant::now();
        let ok = send_report(
            &http,
            addr,
            "secret",
            &json!({"id":"s","reportId":"r","state":"running"}),
        );
        let elapsed = started.elapsed();
        let _ = tx.send(());
        holder.join().unwrap();
        assert!(!ok);
        assert!(
            elapsed < Duration::from_secs(1),
            "timed out too slowly: {elapsed:?}"
        );
    }

    #[test]
    fn send_report_validates_ack_and_permanent_refusal_envelopes() {
        let http = build_http(Duration::from_secs(2));
        let body = json!({"id":"s","reportId":"r","state":"running"});

        let cases = [
            ("200 OK", r#"{"ok":true,"data":{}}"#, true),
            ("200 OK", r#"{"ok":false,"problems":[]}"#, false),
            ("200 OK", r#"{"status":"ok"}"#, false),
            ("200 OK", "not-json", false),
            (
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"forbidden","message":"no"}]}"#,
                true,
            ),
            (
                "403 Forbidden",
                r#"{"ok":false,"problems":[{"code":"no_person","message":"no"}]}"#,
                true,
            ),
            ("403 Forbidden", r#"{"ok":false}"#, false),
            ("422 Unprocessable Entity", r#"{"ok":false}"#, false),
            ("403 Forbidden", r#"{"error":"Forbidden"}"#, false),
            ("422 Unprocessable Entity", r#"{"ok":true}"#, false),
            ("400 Bad Request", r#"{"error":"Validation failed"}"#, false),
            ("401 Unauthorized", r#"{"error":"Unauthorized"}"#, false),
            (
                "503 Service Unavailable",
                r#"{"error":"Unavailable"}"#,
                false,
            ),
        ];

        for (status, payload, expected) in cases {
            let (addr, server) = serve_once(status, payload);
            assert_eq!(
                send_report(&http, addr, "secret", &body),
                expected,
                "unexpected result for {status} {payload}"
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn send_report_rejects_invalid_header_key_without_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let http = build_http(Duration::from_secs(2));
        assert!(!send_report(
            &http,
            addr,
            "bad\r\nkey",
            &json!({"id":"s","reportId":"r","state":"running"}),
        ));
        assert!(matches!(
            listener.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    }
}
