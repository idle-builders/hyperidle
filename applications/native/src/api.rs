use crate::local::{Connection, Endpoint, json};
use crate::transport::{Client, Request};
use hyperidle_http::BlockingResponse;
use serde_json::Value;
use std::time::Duration;

pub const SIGNED_OUT: &str = "Signed out. Open Workspaces to sign in again.";
pub const OFFLINE: &str = "Workspace unavailable. Reconnecting…";
pub const BAD_START: &str = "Give your name and your company's name.";
pub const STARTED: &str = "HyperIdle has already started here.";
pub const OTHER_PERSON: &str = "Workspace identity changed. Sign in again.";
const INVALID: &str = "Unexpected workspace response. Checking again…";

fn send<'a>(
    client: &'a Client,
    link: &Connection,
    request: Request,
) -> Result<BlockingResponse<'a>, &'static str> {
    let request = request
        .header("X-API-Key", &link.key)
        .timeout(Duration::from_secs(5));
    client.send(&request).map_err(|_| OFFLINE)
}

/// What a status other than the expected one says.
fn refused(link: &Connection, status: u16) -> &'static str {
    match status {
        401 if matches!(link.endpoint, Endpoint::Joined { .. }) => SIGNED_OUT,
        401 | 403 => "Workspace access denied. Checking again…",
        _ => OFFLINE,
    }
}

fn read(response: BlockingResponse) -> Result<Value, &'static str> {
    let data = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| INVALID)?;
    json(std::str::from_utf8(&data).map_err(|_| INVALID)?).ok_or(INVALID)
}

/// Whether the workspace answers, and as whom.
pub fn health(client: &Client, link: &Connection) -> Result<String, &'static str> {
    let url = format!("{}/api/health/auth", link.endpoint);
    let response = send(client, link, Request::get(url))?;
    match response.status() {
        200 => {}
        status => return Err(refused(link, status)),
    }
    let data = read(response)?;
    if data.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(INVALID);
    }
    let user = data.get("userId").and_then(Value::as_str);
    if let Endpoint::Joined { person, .. } = &link.endpoint
        && (person.is_empty() || user != Some(person.as_str()))
    {
        return Err(OTHER_PERSON);
    }
    user.map(str::to_owned).ok_or(INVALID)
}

/// Starts a workspace on this Mac for its first person, and gives their first conversation.
pub fn start(
    client: &Client,
    link: &Connection,
    name: &str,
    company: &str,
) -> Result<String, &'static str> {
    if matches!(link.endpoint, Endpoint::Joined { .. }) {
        return Err(INVALID);
    }
    let body = crate::reader::object([("name", name.into()), ("company", company.into())]);
    let url = format!("{}/api/start", link.endpoint);
    let response = send(client, link, Request::post(url).json(body))?;
    match response.status() {
        200 => {}
        400 => return Err(BAD_START),
        409 => return Err(STARTED),
        status => return Err(refused(link, status)),
    }
    let data = read(response)?;
    let thread = data.get("threadId").and_then(Value::as_str);
    let thread = thread.filter(|id| !id.is_empty());
    thread.map(str::to_owned).ok_or(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            let mut bytes = Vec::new();
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8(bytes).unwrap()
        });
        (port, handle)
    }

    fn link(port: u16) -> Connection {
        Connection {
            workspace: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
            boot: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "k".into(),
        }
    }

    #[test]
    fn joined_reads_and_writes_stay_under_the_workspace_and_check_the_person() {
        let client = crate::transport::client();
        for who in ["ada", "other", ""] {
            let (port, server) = serve_once(
                "200 OK",
                "",
                &format!(r#"{{"status":"ok","userId":"{who}"}}"#),
            );
            let mut c = link(port);
            c.endpoint = crate::local::Endpoint::Joined {
                base: format!("http://127.0.0.1:{port}/studio"),
                person: "ada".into(),
            };
            assert_eq!(health(&client, &c).is_ok(), who == "ada");
            let sent = server.join().unwrap();
            assert!(sent.starts_with("GET /studio/api/health/auth "));
            assert!(sent.to_ascii_lowercase().contains("x-api-key: k"));
            assert!(start(&client, &c, "name", "company").is_err());
        }
        let (port, server) = serve_once(
            "200 OK",
            "",
            r#"{"ok":true,"data":{"thread":{"id":"new"}}}"#,
        );
        let mut c = link(port);
        c.endpoint = crate::local::Endpoint::Joined {
            base: format!("http://127.0.0.1:{port}/studio"),
            person: "ada".into(),
        };
        let made = crate::conversation::new::adjust_thread(&client, &c, r#"{"title":"Plans"}"#);
        assert!(matches!(made, crate::conversation::new::Adjusted::Done(_)));
        assert!(
            server
                .join()
                .unwrap()
                .starts_with("POST /studio/api/actions/adjust_thread ")
        );
    }

    #[test]
    fn joined_rejects_empty_person_and_never_follows_redirects() {
        let client = crate::transport::client();
        let (port, server) = serve_once("200 OK", "", r#"{"status":"ok","userId":""}"#);
        let mut c = link(port);
        c.endpoint = crate::local::Endpoint::Joined {
            base: format!("http://127.0.0.1:{port}/studio"),
            person: String::new(),
        };
        assert_eq!(
            health(&client, &c),
            Err("Workspace identity changed. Sign in again.")
        );
        server.join().unwrap();

        let (port, server) = serve_once("401 Unauthorized", "", "{}");
        let mut denied = link(port);
        denied.endpoint = crate::local::Endpoint::Joined {
            base: format!("http://127.0.0.1:{port}"),
            person: "ada".into(),
        };
        assert_eq!(
            health(&client, &denied),
            Err("Signed out. Open Workspaces to sign in again.")
        );
        server.join().unwrap();

        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_addr = target.local_addr().unwrap();
        let (port, server) = serve_once(
            "307 Temporary Redirect",
            &format!("Location: http://{target_addr}/steal\r\n"),
            "",
        );
        let mut c = link(port);
        c.endpoint = crate::local::Endpoint::Joined {
            base: format!("http://127.0.0.1:{port}/studio"),
            person: "ada".into(),
        };
        assert_eq!(health(&client, &c), Err(OFFLINE));
        let sent = server.join().unwrap();
        assert!(sent.starts_with("GET /studio/api/health/auth "));
        assert!(matches!(
            target.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    }

    #[test]
    fn find_gets_the_hits_with_the_workspace_key() {
        use crate::reader::Failure;

        let client = crate::transport::client();
        let search = |port| crate::find::load(&client, &link(port), "Day 7 & %!*");
        let body = r#"{"conversations":[{"id":"t","title":"Trial","snippet":"Day 7","team":null,"at":"2030-01-07T09:00:00Z"}],"work":[],"documents":[],"apps":[]}"#;
        let (port, server) = serve_once("200 OK", "", body);
        assert_eq!(search(port).map(|hits| hits.len()), Ok(1));
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /api/search?q=Day%207%20%26%20%25!* "));
        assert!(request.contains("X-API-Key: k\r\n"));

        let (port, server) = serve_once("403 Forbidden", "", body);
        assert_eq!(search(port), Err(Failure::Other));
        server.join().unwrap();
    }

    #[test]
    fn decodes_health_and_start_and_refuses_bad_responses() {
        let client = crate::transport::client();
        for (status, headers, body, form, expected) in [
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
                Err(STARTED),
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
            let link = link(port);
            let got = match form {
                None => health(&client, &link),
                Some((name, company)) => start(&client, &link, name, company),
            };
            assert_eq!(got, expected);
            let raw = handle.join().unwrap();
            assert!(raw.contains("X-API-Key: k\r\n"));
        }
    }
}
