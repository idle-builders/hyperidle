use crate::{
    app::Session,
    local::json,
    navigation::{self, Request},
    reader::{object, string},
};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::{collections::HashSet, time::Duration};

const UNCERTAIN: &str = "Runner update uncertain. Search people to check current state.";
const REFUSED: &str = "Default runner update refused.";
const NOT_IN_TEAM: &str = "Only a member of this team can change its default runner.";
const PERSON_ONLY: &str = "Default runner must be a person.";
const ACCESS: &str = "Access denied. Check your workspace session.";
const BAD_RUNNER: &str = "Unexpected runner response.";
const NO_ROUTINES: &str = "Agent routines unavailable. Try again.";
const UNCONFIRMED: &str = "Routine not confirmed. Open routines to check current state.";
const BAD_ROUTINES: &str = "Unexpected routines response.";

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

fn non_empty<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    string(v, k).map(str::trim).filter(|s| !s.is_empty())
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

#[derive(Debug, PartialEq, Eq)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub paused: bool,
    pub triggers: String,
    pub prompts: Vec<String>,
}
pub struct Routines(pub String, pub Option<(String, bool)>);

/// This agent's workflows as they are now.
fn agent_routines(c: &Client, s: &Session, agent: &str) -> navigation::Result<Vec<Routine>> {
    let body = object([("agentId", agent.into())]);
    let d = post_action(
        c,
        s,
        "search_workflows",
        body,
        [NO_ROUTINES, NO_ROUTINES, BAD_ROUTINES],
    )?;
    let rows = d.as_array().ok_or(BAD_ROUTINES)?;
    let (mut seen, mut lines) = (HashSet::new(), Vec::new());
    for row in rows {
        let id = non_empty(row, "id").ok_or(BAD_ROUTINES)?;
        let name = non_empty(row, "name").ok_or(BAD_ROUTINES)?;
        let paused = row
            .get("paused")
            .and_then(Value::as_bool)
            .ok_or(BAD_ROUTINES)?;
        let steps = row
            .get("steps")
            .and_then(Value::as_array)
            .ok_or(BAD_ROUTINES)?;
        seen.insert(id).then_some(()).ok_or(BAD_ROUTINES)?;
        let mut tr = Vec::new();
        let mut prompts = Vec::new();
        for st in steps {
            let who = st.get("who").ok_or(BAD_ROUTINES)?;
            if string(who, "type") == Some("agent") && string(who, "agentId") == Some(agent) {
                let t = non_empty(st, "event")
                    .map(|e| format!("Trigger: {e}"))
                    .or_else(|| non_empty(st, "schedule").map(|x| format!("Schedule: {x}")))
                    .unwrap_or_else(|| "Manual".into());
                tr.push(t);
                if let Some(doc) = non_empty(st, "documentId") {
                    prompts.push(doc.into());
                }
            }
        }
        (!tr.is_empty()).then_some(()).ok_or(BAD_ROUTINES)?;
        lines.push(Routine {
            id: id.into(),
            name: name.into(),
            paused,
            triggers: tr.join(", "),
            prompts,
        });
    }
    Ok(lines)
}

impl Request for Routines {
    type Output = (String, Vec<Routine>);
    fn writes(&self) -> bool {
        self.1.is_some()
    }
    fn run(self, c: &Client, s: &Session) -> navigation::Result<Self::Output> {
        let agent = self.0.trim();
        (!agent.is_empty()).then_some(()).ok_or(NO_ROUTINES)?;
        let mut rows = agent_routines(c, s, agent)?;
        if let Some((id, paused)) = &self.1 {
            // The page may be old: only change a workflow this agent still works in.
            if !rows.iter().any(|r| r.id == *id) {
                return Err(UNCONFIRMED);
            }
            crate::routines::set_paused(c, s, id, *paused).map_err(|_| UNCONFIRMED)?;
            rows = agent_routines(c, s, agent)?;
            if !rows.iter().any(|r| r.id == *id && r.paused == *paused) {
                return Err(UNCONFIRMED);
            }
        }
        Ok((agent.into(), rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Connection;
    use std::io::{Read, Write};

    #[test]
    fn runner_and_routines_wire_contracts() {
        assert_eq!(runner_payload("ada", "t1").as_object().unwrap().len(), 2);
        let ln = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let ok_u = r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","teams":[{"id":"t1","name":"H","defaultRunnerId":"ada"}]}}}"#;
            let bad_u = r#"{"ok":true,"data":{"user":{"id":"x","kind":"human","teams":[{"id":"t1","defaultRunnerId":"ada"}]}}}"#;
            let nt = r#"{"ok":false,"problems":[{"code":"not_in_team","message":"No"}]}"#;
            let po = r#"{"ok":false,"problems":[{"code":"person_only","message":"No"}]}"#;
            let wfs = r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"mira"},"schedule":"0 9 * * *"}]},{"id":"w2","name":"Watch","paused":true,"steps":[{"id":"s2","who":{"type":"agent","agentId":"mira"},"event":"task.changed"}]}]}"#;
            let bad_w = r#"{"ok":true,"data":[{"id":"w1","name":"X","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"other"}}]}]}"#;
            let eu = ("edit_user", r#"{"id":"ada","defaultRunnerFor":"t1"}"#);
            let sw = ("search_workflows", r#"{"agentId":"mira"}"#);
            for ((path, want), st, body) in [
                (eu, "200 OK", ok_u),
                (eu, "200 OK", bad_u),
                (eu, "422 Unprocessable Entity", nt),
                (eu, "422 Unprocessable Entity", po),
                (eu, "403 Forbidden", ""),
                (eu, "500 Internal Server Error", ""),
                (sw, "200 OK", wfs),
                (sw, "200 OK", r#"{"ok":true,"data":[]}"#),
                (sw, "200 OK", bad_w),
                (sw, "401 Unauthorized", ""),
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
        let rt = |a: &str| Routines(a.into(), None).run(&c, &s);
        let (agent, rows) = rt("mira").unwrap();
        assert_eq!(agent, "mira");
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (&*rows[0].name, rows[0].paused, &*rows[0].triggers),
            ("Daily", false, "Schedule: 0 9 * * *")
        );
        assert_eq!(
            (&*rows[1].name, rows[1].paused, &*rows[1].triggers),
            ("Watch", true, "Trigger: task.changed")
        );
        assert!(rt("mira").unwrap().1.is_empty());
        for (a, e) in [("mira", BAD_ROUTINES), ("mira", ACCESS), (" ", NO_ROUTINES)] {
            assert_eq!(rt(a), Err(e));
        }
        srv.join().unwrap();
    }
}
