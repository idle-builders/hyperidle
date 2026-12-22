use rune_http::{Client, Request};
use rune_json::{ParseOptions, Value};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub(super) enum Receipt {
    Sent,
    Denied,
    Refused(&'static str),
    Uncertain,
}

pub(super) fn send(
    client: &Client,
    port: u16,
    id: &str,
    key: &str,
    draft: &str,
    client_key: &str,
) -> Receipt {
    let body = Value::Object(vec![
        ("threadId".into(), Value::from(id)),
        ("text".into(), Value::from(draft)),
        ("clientKey".into(), Value::from(client_key)),
    ]);
    let request = Request::post(format!("http://127.0.0.1:{port}/api/actions/send_message"))
        .header("X-API-Key", key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let Ok(response) = client.send(&request) else {
        return Receipt::Uncertain;
    };
    let status = response.status();
    match status {
        401 | 403 => return Receipt::Denied,
        200 | 422 => {}
        _ => return Receipt::Uncertain,
    }
    let options = ParseOptions::default().reject_duplicate_keys(true);
    let root = response
        .read_to_end_limited(8 * 1024 * 1024)
        .ok()
        .and_then(|bytes| {
            rune_json::parse_owned_with(std::str::from_utf8(&bytes).ok()?, options).ok()
        });
    let Some(root) = root else {
        return Receipt::Uncertain;
    };
    let ok = root.get("ok").and_then(Value::as_bool);
    match (status, ok) {
        (200, Some(true)) if matches_send(&root, id, client_key) == Some(true) => Receipt::Sent,
        (422, Some(false)) => refusal(&root).unwrap_or(Receipt::Uncertain),
        _ => Receipt::Uncertain,
    }
}

fn matches_send(root: &Value, id: &str, client_key: &str) -> Option<bool> {
    let data = root.get("data")?;
    let (message, thread) = (data.get("message")?, data.get("thread")?);
    Some(
        message.get("threadId").and_then(Value::as_str) == Some(id)
            && message.get("clientKey").and_then(Value::as_str) == Some(client_key)
            && thread.get("id").and_then(Value::as_str) == Some(id)
            && thread.get("deletedAt") == Some(&Value::Null),
    )
}

fn refusal(root: &Value) -> Option<Receipt> {
    let problems = root.get("problems")?.as_array()?;
    let codes = problems
        .iter()
        .filter_map(|problem| problem.get("code")?.as_str())
        .filter(|code| !code.trim().is_empty());
    let denied = |code| matches!(code, "not_found" | "not_a_member" | "thread_deleted");
    if codes.clone().any(denied) {
        return Some(Receipt::Denied);
    }
    if codes.clone().count() != problems.len() {
        return None;
    }
    Some(Receipt::Refused(match codes.into_iter().next()? {
        "text_too_long" => "Message is too long.",
        "idempotency_conflict" => "Message conflicted with an earlier send.",
        _ => "Server refused the message.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_http::{ClientConfig, ProxyConfig};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    const ACK: &str = r#"{"ok":true,"data":{"message":{"threadId":"t","clientKey":"rune:123"},"thread":{"id":"t","deletedAt":null}}}"#;
    fn exchange(status: &str, extra: &str, length: usize, body: &str) -> Receipt {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        thread::scope(|scope| {
            let draft = "first\n\"second\"";
            let result = scope.spawn(|| send(&client, port, "t", "test-key", draft, "rune:123"));
            let (mut stream, _) = listener.accept().unwrap();
            let timeout = Some(Duration::from_secs(2));
            stream.set_read_timeout(timeout).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 1024];
            let expected = br#"{"threadId":"t","text":"first\n\"second\"","clientKey":"rune:123"}"#;
            while !raw.ends_with(expected) {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0 && raw.len() < 4096);
                raw.extend_from_slice(&buf[..n]);
            }
            let raw = String::from_utf8(raw).unwrap();
            assert!(raw.starts_with("POST /api/actions/send_message HTTP/1.1\r\n"));
            assert!(raw.contains("X-API-Key: test-key\r\n"));
            if !status.is_empty() {
                write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Length: {length}\r\nConnection: close\r\n\r\n{body}").unwrap();
                drop(stream);
            }
            result.join().unwrap()
        })
    }

    #[test]
    fn malformed_problems_do_not_unlock_a_retry() {
        let root =
            rune_json::parse_owned_with(r#"{"problems":[{"code":" "}]}"#, ParseOptions::default())
                .unwrap();
        assert_eq!(refusal(&root), None);
    }

    #[test]
    fn retry_preserves_the_request_and_requires_a_matching_ack() {
        let lost = exchange("200 OK", "", ACK.len() + 1, ACK);
        assert_eq!(lost, Receipt::Uncertain);
        assert_eq!(exchange("200 OK", "", ACK.len(), ACK), Receipt::Sent);
        for body in [
            ACK.replace("rune:123", "rune:other"),
            ACK.replace("threadId\":\"t", "threadId\":\"other"),
            ACK.replace("id\":\"t", "id\":\"other"),
            ACK.replace("null", "\"today\""),
            ACK.replace("true", "false,\"ok\":true"),
        ] {
            let receipt = exchange("200 OK", "", body.len(), &body);
            assert_eq!(receipt, Receipt::Uncertain);
        }
    }
    #[test]
    fn outcomes_follow_http_status_and_valid_problem_codes() {
        for status in ["401 Unauthorized", "403 Forbidden"] {
            assert_eq!(exchange(status, "", 0, ""), Receipt::Denied);
        }
        let denials = ["not_found", "not_a_member", "thread_deleted"];
        let refusals = ["text_too_long", "idempotency_conflict"];
        for code in denials.into_iter().chain(refusals) {
            let body = format!(r#"{{"ok":false,"problems":[{{"code":"{code}"}}]}}"#);
            let receipt = exchange("422 Unprocessable Entity", "", body.len(), &body);
            if refusals.contains(&code) {
                assert!(matches!(receipt, Receipt::Refused(_)));
            } else {
                assert_eq!(receipt, Receipt::Denied);
            }
        }
        let oversize = format!("{ACK}{}", " ".repeat(8 * 1024 * 1024 + 1 - ACK.len()));
        for (status, length, body) in [
            ("422 Unprocessable Entity", 1, "{"),
            ("500 Internal Server Error", ACK.len(), ACK),
            ("200 OK", oversize.len(), &oversize),
            ("", 0, ""),
        ] {
            assert_eq!(exchange(status, "", length, body), Receipt::Uncertain);
        }
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let address = target.local_addr().unwrap();
        let location = format!("Location: http://{address}/other\r\n");
        assert_eq!(exchange("302 Found", &location, 0, ""), Receipt::Uncertain);
        let error = target.accept().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    }
}
