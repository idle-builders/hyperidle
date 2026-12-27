use crate::{
    app::Session,
    local::json,
    navigation::{self, Request},
    reader::{object, string},
};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::time::Duration;

const UNCERTAIN: &str = "Runner update uncertain. Search people to check current state.";
const REFUSED: &str = "Default runner update refused.";
const NOT_IN_TEAM: &str = "Only a member of this team can change its default runner.";
const PERSON_ONLY: &str = "Default runner must be a person.";
const ACCESS: &str = "Access denied. Check your workspace session.";
const BAD_RUNNER: &str = "Unexpected runner response.";

fn post_action(
    c: &Client,
    s: &Session,
    act: &str,
    body: Value,
    m: [&'static str; 3],
) -> navigation::Result<Value> {
    let url = format!("{}/api/actions/{act}", s.link.endpoint);
    let req = HttpRequest::post(url)
        .header("X-API-Key", &s.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let res = crate::transport::send(c, &req).map_err(|_| m[1])?;
    let st = res.status();
    if matches!(st, 401 | 403) {
        return Err(ACCESS);
    }
    matches!(st, 200 | 422).then_some(()).ok_or(m[1])?;
    let b = res.read_to_end_limited(8 << 20).map_err(|_| m[2])?;
    let d = std::str::from_utf8(&b).ok().and_then(json).ok_or(m[2])?;
    match (st, d.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => d.get("data").cloned().ok_or(m[2]),
        (422, Some(false)) => {
            let ps = d
                .get("problems")
                .and_then(Value::as_array)
                .filter(|p| !p.is_empty())
                .ok_or(m[2])?;
            let has = |k| ps.iter().any(|p| string(p, "code") == Some(k));
            Err(if has("no_person") {
                ACCESS
            } else if has("not_in_team") {
                NOT_IN_TEAM
            } else if has("person_only") {
                PERSON_ONLY
            } else {
                m[0]
            })
        }
        _ => Err(m[2]),
    }
}

pub fn runner_payload(person: &str, team: &str) -> Value {
    object([("id", person.into()), ("defaultRunnerFor", team.into())])
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunnerUpdated(pub String, pub String);
pub struct Set(pub String, pub String);

impl Request for Set {
    type Output = RunnerUpdated;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, c: &Client, s: &Session) -> navigation::Result<RunnerUpdated> {
        let (p, t) = (self.0.trim(), self.1.trim());
        (!p.is_empty() && !t.is_empty())
            .then_some(())
            .ok_or(REFUSED)?;
        let d = post_action(
            c,
            s,
            "edit_user",
            runner_payload(p, t),
            [REFUSED, UNCERTAIN, BAD_RUNNER],
        )?;
        let u = d.get("user").ok_or(BAD_RUNNER)?;
        let ts = u.get("teams").and_then(Value::as_array).ok_or(BAD_RUNNER)?;
        let ok = string(u, "id") == Some(p)
            && string(u, "kind") == Some("human")
            && ts
                .iter()
                .any(|x| string(x, "id") == Some(t) && string(x, "defaultRunnerId") == Some(p));
        ok.then(|| RunnerUpdated(t.into(), p.into()))
            .ok_or(BAD_RUNNER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Connection;
    use std::io::{Read, Write};

    #[test]
    fn runner_wire_contract() {
        assert_eq!(runner_payload("ada", "t1").as_object().unwrap().len(), 2);
        let ln = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let ok_u = r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","teams":[{"id":"t1","name":"H","defaultRunnerId":"ada"}]}}}"#;
            let bad_u = r#"{"ok":true,"data":{"user":{"id":"x","kind":"human","teams":[{"id":"t1","defaultRunnerId":"ada"}]}}}"#;
            let nt = r#"{"ok":false,"problems":[{"code":"not_in_team","message":"No"}]}"#;
            let po = r#"{"ok":false,"problems":[{"code":"person_only","message":"No"}]}"#;
            let eu = ("edit_user", r#"{"id":"ada","defaultRunnerFor":"t1"}"#);
            for ((path, want), st, body) in [
                (eu, "200 OK", ok_u),
                (eu, "200 OK", bad_u),
                (eu, "422 Unprocessable Entity", nt),
                (eu, "422 Unprocessable Entity", po),
                (eu, "403 Forbidden", ""),
                (eu, "500 Internal Server Error", ""),
            ] {
                let (mut s, mut buf, mut tmp) = (ln.accept().unwrap().0, Vec::new(), [0; 4096]);
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") || !buf.ends_with(want.as_bytes()) {
                    let n = s.read(&mut tmp).unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                }
                let r = String::from_utf8_lossy(&buf);
                assert!(
                    r.starts_with(&format!("POST /api/actions/{path} "))
                        && r.to_lowercase().contains("x-api-key: secret")
                );
                let resp = format!(
                    "HTTP/1.1 {st}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).unwrap();
            }
        });
        let link = Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "secret".into(),
        };
        let s = Session {
            link,
            user: "ada".into(),
        };
        let c =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let run = |p: &str| Set(p.into(), "t1".into()).run(&c, &s);
        assert_eq!(run("ada"), Ok(RunnerUpdated("t1".into(), "ada".into())));
        for (p, e) in [
            ("ada", BAD_RUNNER),
            ("ada", NOT_IN_TEAM),
            ("ada", PERSON_ONLY),
            ("ada", ACCESS),
            ("ada", UNCERTAIN),
            (" ", REFUSED),
        ] {
            assert_eq!(run(p), Err(e));
        }
        srv.join().unwrap();
    }
}
