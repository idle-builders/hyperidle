use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::time::Duration;

pub const OFFLINE: &str = "Workspace unavailable. Reconnecting…";
pub const BAD_START: &str = "Check your name and company name, then try again.";
const INVALID: &str = "Unexpected workspace response. Checking again…";

pub fn request(
    client: &Client,
    link: &Connection,
    start: Option<(&str, &str)>,
) -> Result<String, &'static str> {
    let base = format!("http://127.0.0.1:{}", link.port);
    let request = match start {
        Some((name, company)) => Request::post(format!("{base}/api/start"))
            .header("Content-Type", "application/json")
            .body(
                Value::Object(vec![
                    ("name".into(), name.into()),
                    ("company".into(), company.into()),
                ])
                .to_string()
                .into_bytes(),
            ),
        None => Request::get(format!("{base}/api/health/auth")),
    };
    let response = client
        .send(
            &request
                .header("X-API-Key", &link.key)
                .timeout(Duration::from_secs(5)),
        )
        .map_err(|_| OFFLINE)?;
    match response.status() {
        200 => {}
        400 if start.is_some() => return Err(BAD_START),
        401 | 403 => return Err("Workspace access denied. Checking again…"),
        _ => return Err(OFFLINE),
    }
    let data = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| INVALID)?;
    let data = json(std::str::from_utf8(&data).map_err(|_| INVALID)?).ok_or(INVALID)?;
    if start.is_none() && data.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(INVALID);
    }
    let field = if start.is_some() {
        "threadId"
    } else {
        "userId"
    };
    data.get(field)
        .and_then(Value::as_str)
        .filter(|id| start.is_none() || !id.is_empty())
        .map(str::to_owned)
        .ok_or(INVALID)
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

    fn serve_once(status: &str, headers: &str, body: &str) -> (u16, thread::JoinHandle<String>) {
        let reply = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = stream.write_all(reply.as_bytes());
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        (port, handle)
    }

    fn link(port: u16) -> Connection {
        Connection {
            workspace: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
            boot: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
            port,
            key: "k".into(),
        }
    }

    #[test]
    fn decodes_health_and_start_and_refuses_bad_responses() {
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        for (status, headers, body, start, expected) in [
            (
                "200 OK",
                "",
                r#"{"status":"ok","userId":""}"#,
                None,
                Ok(String::new()),
            ),
            (
                "200 OK",
                "",
                r#"{"status":"ok","userId":"u-ada"}"#,
                None,
                Ok("u-ada".into()),
            ),
            ("200 OK", "", r#"{"userId":""}"#, None, Err(INVALID)),
            (
                "200 OK",
                "",
                r#"{"status":"ok","userId":"a","userId":"b"}"#,
                None,
                Err(INVALID),
            ),
            (
                "302 Found",
                "Location: http://127.0.0.1:1/\r\n",
                "",
                None,
                Err(OFFLINE),
            ),
            (
                "401 Unauthorized",
                "",
                "",
                None,
                Err("Workspace access denied. Checking again…"),
            ),
            (
                "200 OK",
                "",
                r#"{"threadId":"t-1"}"#,
                Some(("Ada", "Studio")),
                Ok("t-1".into()),
            ),
            (
                "400 Bad Request",
                "",
                "",
                Some(("Ada", "Studio")),
                Err(BAD_START),
            ),
            (
                "409 Conflict",
                "",
                "",
                Some(("Ada", "Studio")),
                Err(OFFLINE),
            ),
            (
                "500 Internal Server Error",
                "",
                "",
                Some(("Ada", "Studio")),
                Err(OFFLINE),
            ),
            (
                "200 OK",
                "",
                r#"{"threadId":""}"#,
                Some(("Ada", "Studio")),
                Err(INVALID),
            ),
        ] {
            let (port, handle) = serve_once(status, headers, body);
            assert_eq!(request(&client, &link(port), start), expected);
            let raw = handle.join().unwrap();
            assert!(raw.contains("X-API-Key: k\r\n"));
        }
    }
}
