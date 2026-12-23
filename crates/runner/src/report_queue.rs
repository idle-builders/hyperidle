use std::collections::HashSet;

use hyperidle_storage::reports::PendingSessionReport;
use serde_json::Value;

pub trait Delivery {
    type Error;

    fn stopping(&self) -> bool;
    fn key_for(&mut self, agent: &str) -> Result<Option<String>, Self::Error>;
    fn send(&mut self, key: &str, body: &Value) -> bool;
    fn remove(&mut self, sequence: i32) -> Result<(), Self::Error>;
    fn failure(&mut self, sequence: i32, attempt_count: i32) -> Result<(), Self::Error>;
}

/// Delivers reports in the supplied queue order, blocking later reports for a stalled session.
pub fn deliver<D: Delivery>(
    rows: &[PendingSessionReport],
    now: &str,
    delivery: &mut D,
) -> Result<(), D::Error> {
    let mut blocked_sessions = HashSet::new();
    for row in rows {
        if delivery.stopping() {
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
        let Some(key) = delivery
            .key_for(&row.agent_id)?
            .filter(|key| !key.trim().is_empty())
        else {
            blocked_sessions.insert(session);
            continue;
        };

        if let Ok(Value::Object(mut body)) = serde_json::from_str(&row.payload_json) {
            body.remove("agentId");
            body.remove("sessionId");
            body.insert("id".into(), Value::String(row.session_id.clone()));
            body.insert("reportId".into(), Value::String(row.report_id.clone()));
            if delivery.send(&key, &Value::Object(body)) {
                delivery.remove(row.sequence)?;
                continue;
            }
        }
        delivery.failure(row.sequence, row.attempt_count)?;
        blocked_sessions.insert(session);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[derive(Default)]
    struct Recorder {
        events: Vec<Value>,
        stop_immediately: bool,
        stop_after_remove: bool,
        remove_error: bool,
        key_error: bool,
    }

    impl Delivery for Recorder {
        type Error = &'static str;

        fn stopping(&self) -> bool {
            self.stop_immediately || (self.stop_after_remove && !self.events.is_empty())
        }

        fn key_for(&mut self, agent: &str) -> Result<Option<String>, Self::Error> {
            if self.key_error {
                return Err("key");
            }
            Ok((agent != "missing").then(|| agent.to_owned()))
        }

        fn send(&mut self, key: &str, body: &Value) -> bool {
            self.events.push(json!(["send", key, body]));
            body["state"] != "fail"
        }

        fn remove(&mut self, sequence: i32) -> Result<(), Self::Error> {
            self.events.push(json!(["remove", sequence]));
            if self.remove_error {
                Err("remove")
            } else {
                Ok(())
            }
        }

        fn failure(&mut self, sequence: i32, attempt_count: i32) -> Result<(), Self::Error> {
            self.events
                .push(json!(["failure", sequence, attempt_count]));
            Ok(())
        }
    }

    const NOW: &str = "2026-01-01T00:00:00.000Z";

    fn row(sequence: i32, session: &str, payload: &str) -> PendingSessionReport {
        PendingSessionReport {
            sequence,
            report_id: format!("report-{sequence}"),
            session_id: session.into(),
            agent_id: "agent".into(),
            payload_json: payload.into(),
            created_at: NOW.into(),
            next_retry_at: NOW.into(),
            attempt_count: 2,
        }
    }

    #[test]
    fn holds_only_the_sessions_that_cannot_advance() {
        let mut rows = [
            row(1, "future", "{}"),
            row(2, "no-key", "{}"),
            row(3, "failed", r#"{"state":"fail"}"#),
            row(4, "future", "{}"),
            row(5, "no-key", "{}"),
            row(6, "failed", "{}"),
            row(7, "ready", r#"{"state":"done"}"#),
            row(8, "ready", "{}"),
        ];
        rows[0].next_retry_at = "2026-01-02T00:00:00.000Z".into();
        rows[1].agent_id = "missing".into();
        let mut recorder = Recorder::default();
        deliver(&rows, NOW, &mut recorder).unwrap();
        assert_eq!(
            recorder.events,
            [
                json!(["send", "agent", {"id":"failed","reportId":"report-3","state":"fail"}]),
                json!(["failure", 3, 2]),
                json!(["send", "agent", {"id":"ready","reportId":"report-7","state":"done"}]),
                json!(["remove", 7]),
                json!(["send", "agent", {"id":"ready","reportId":"report-8"}]),
                json!(["remove", 8]),
            ]
        );
    }

    #[test]
    fn retries_bad_payloads_and_uses_stored_identity() {
        let rows = [
            row(1, "bad-json", "{"),
            row(2, "bad-json", "{}"),
            row(3, "array", "[]"),
            row(4, "array", "{}"),
            row(
                5,
                "ready",
                r#"{"id":"wrong","reportId":"wrong","agentId":"wrong","sessionId":"wrong","state":"done"}"#,
            ),
        ];
        let mut recorder = Recorder::default();
        deliver(&rows, NOW, &mut recorder).unwrap();
        assert_eq!(
            recorder.events,
            [
                json!(["failure", 1, 2]),
                json!(["failure", 3, 2]),
                json!(["send", "agent", {"id":"ready","reportId":"report-5","state":"done"}]),
                json!(["remove", 5]),
            ]
        );
    }

    #[test]
    fn skips_whitespace_only_key_without_recording_failure() {
        struct WhitespaceKey(Vec<Value>);
        impl Delivery for WhitespaceKey {
            type Error = &'static str;
            fn stopping(&self) -> bool {
                false
            }
            fn key_for(&mut self, agent: &str) -> Result<Option<String>, Self::Error> {
                Ok(match agent {
                    "blank" => Some("   \t ".into()),
                    _ => Some("valid-key".into()),
                })
            }
            fn send(&mut self, key: &str, body: &Value) -> bool {
                self.0.push(json!(["send", key, body]));
                true
            }
            fn remove(&mut self, sequence: i32) -> Result<(), Self::Error> {
                self.0.push(json!(["remove", sequence]));
                Ok(())
            }
            fn failure(&mut self, sequence: i32, attempt_count: i32) -> Result<(), Self::Error> {
                self.0.push(json!(["failure", sequence, attempt_count]));
                Ok(())
            }
        }
        let mut rows = [
            row(1, "blank-session", "{}"),
            row(2, "blank-session", "{}"),
            row(3, "ok-session", "{}"),
        ];
        rows[0].agent_id = "blank".into();
        let mut recorder = WhitespaceKey(vec![]);
        deliver(&rows, NOW, &mut recorder).unwrap();
        assert_eq!(
            recorder.0,
            [
                json!(["send", "valid-key", {"id":"ok-session","reportId":"report-3"}]),
                json!(["remove", 3]),
            ]
        );
    }

    #[test]
    fn stops_before_the_next_row_and_propagates_remove_errors() {
        let rows = [row(1, "first", "{}"), row(2, "second", "{}")];
        let mut recorder = Recorder {
            stop_after_remove: true,
            ..Recorder::default()
        };
        deliver(&rows, NOW, &mut recorder).unwrap();
        assert_eq!(recorder.events.len(), 2);

        let mut recorder = Recorder {
            remove_error: true,
            ..Recorder::default()
        };
        assert_eq!(deliver(&rows, NOW, &mut recorder), Err("remove"));
        assert_eq!(recorder.events.len(), 2);

        let mut recorder = Recorder {
            stop_immediately: true,
            ..Recorder::default()
        };
        deliver(&rows, NOW, &mut recorder).unwrap();
        assert!(recorder.events.is_empty());

        let mut recorder = Recorder {
            key_error: true,
            ..Recorder::default()
        };
        assert_eq!(deliver(&rows, NOW, &mut recorder), Err("key"));
        assert!(recorder.events.is_empty());
    }
}
