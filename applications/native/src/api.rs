use crate::local::{Connection, json};
use rune_http::{Client, Request};
use rune_json::Value;
use std::time::Duration;

pub const SIGNED_OUT: &str = "Signed out. Open Workspaces to sign in again.";
pub const OFFLINE: &str = "Workspace unavailable. Reconnecting…";
pub const BAD_START: &str = "Check your name and company name, then try again.";
const INVALID: &str = "Unexpected workspace response. Checking again…";

pub fn request(
    client: &Client,
    link: &Connection,
    start: Option<(&str, &str)>,
) -> Result<String, &'static str> {
    let base = &link.endpoint;
    if start.is_some() && matches!(base, crate::local::Endpoint::Joined { .. }) {
        return Err(INVALID);
    }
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
        401 if matches!(base, crate::local::Endpoint::Joined { .. }) => return Err(SIGNED_OUT),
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
    if let crate::local::Endpoint::Joined { person, .. } = base
        && (person.is_empty()
            || data.get("userId").and_then(Value::as_str) != Some(person.as_str()))
    {
        return Err("Workspace identity changed. Sign in again.");
    }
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
            assert_eq!(request(&client, &c, None).is_ok(), who == "ada");
            let sent = server.join().unwrap();
            assert!(sent.starts_with("GET /studio/api/health/auth "));
            assert!(sent.to_ascii_lowercase().contains("x-api-key: k"));
            assert!(request(&client, &c, Some(("name", "company"))).is_err());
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
        assert!(crate::conversation::create(&client, &c, vec!["p".into()], "Plans", None).is_ok());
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
            request(&client, &c, None),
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
            request(&client, &denied, None),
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
        assert_eq!(request(&client, &c, None), Err(OFFLINE));
        let sent = server.join().unwrap();
        assert!(sent.starts_with("GET /studio/api/health/auth "));
        assert!(matches!(
            target.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    }

    #[test]
    fn team_conversation_uses_host_and_checks_reply() {
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        for host in ["studio", "wrong"] {
            let body = if host == "studio" {
                r#"{"ok":true,"data":{"thread":{"id":"t","hostKind":"team","hostId":"studio"}}}"#
            } else {
                r#"{"ok":true,"data":{"thread":{"id":"t","hostKind":"team","hostId":"wrong"}}}"#
            };
            let (port, server) = serve_once("200 OK", "", body);
            let result =
                crate::conversation::create(&client, &link(port), vec![], "", Some("studio"));
            assert_eq!(result.is_ok(), host == "studio");
            let raw = server.join().unwrap();
            let sent = json(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(
                sent.get("host"),
                json(r#"{"kind":"team","id":"studio"}"#).as_ref()
            );
            assert!(sent.get("members").is_none());
        }
    }

    #[test]
    fn create_conversation_posts_members_and_uses_nested_thread_id() {
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let (port, server) = serve_once(
            "200 OK",
            "",
            r#"{"ok":true,"data":{"thread":{"id":"new"}}}"#,
        );
        let result = crate::conversation::create(
            &client,
            &link(port),
            vec!["person".into(), "agent".into()],
            "  Plans  ",
            None,
        );
        assert_eq!(result, Ok("new".into()));
        let raw = server.join().unwrap();
        assert!(raw.starts_with("POST /api/actions/adjust_thread "));
        assert!(raw.contains("X-API-Key: k\r\n"));
        let (_, body) = raw.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            json(body),
            json(r#"{"members":["person","agent"],"title":"Plans"}"#)
        );
    }

    #[test]
    fn conversation_search_returns_named_people_and_agents_except_self() {
        use crate::conversation::{Output, Request as ConversationRequest};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let (port, server) = serve_once(
            "200 OK",
            "",
            r#"{"ok":true,"data":[{"id":"self","name":"Me","kind":"human","status":"active"},{"id":"p","name":"Pat","kind":"human","status":"active"},{"id":"p","name":"Pat Duplicate","kind":"human","status":"active"},{"id":"a","name":"Pat Bot","kind":"ai","status":"active"},{"id":"ret","name":"Old Bot","kind":"ai","status":"retired"},{"id":"sys","name":"HyperIdle","kind":"ai","role":"system","status":"active"},{"id":"run1","name":"Claude Run","kind":"ai","run":true,"status":"active"},{"id":"blank","name":" ","kind":"ai","status":"active"}]}"#,
        );
        let result = ConversationRequest::Search(" Pat ".into()).run(&client, &link(port), "self");
        assert!(matches!(result, Ok(Output::Members(members)) if members.len() == 2));
        let raw = server.join().unwrap();
        assert!(raw.starts_with("POST /api/actions/search_users "));
        assert!(raw.ends_with(r#"{"name":"Pat"}"#));

        let (port, server) = serve_once("200 OK", "", r#"{"ok":true,"data":[]}"#);
        assert!(matches!(
            ConversationRequest::Search("   ".into()).run(&client, &link(port), "self"),
            Ok(Output::Members(members)) if members.is_empty()
        ));
        let raw = server.join().unwrap();
        assert!(raw.ends_with("{}"));
    }

    #[test]
    fn mention_search_uses_unambiguous_names_and_falls_back_to_ids_when_ambiguous() {
        use crate::conversation::{MENTION_SEARCH_LIMIT, Output, Request};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        // Unambiguous names use @Name; collisions with humans, self, retired, other agents,
        // another user's id, or padded/unsafe names fall back to @id. System and run rows
        // do not create name collisions (matching mention-resolver.ts).
        let (port, server) = serve_once(
            "200 OK",
            "",
            r#"{"ok":true,"data":[
                {"id":"5da661a5-412b-4ce3-b486-d8ca0bfba719","name":"Mira","kind":"ai","status":"active"},
                {"id":"5da661a5-412b-4ce3-b486-d8ca0bfba719","name":"Mira","kind":"ai","status":"active"},
                {"id":"sys-mira","name":"Mira","kind":"ai","role":"system","status":"active"},
                {"id":"run-mira","name":"Mira","kind":"ai","run":true,"status":"active"},
                {"id":"human-pat","name":"Pat","kind":"human","status":"active"},
                {"id":"agent-pat","name":"pat","kind":"ai","status":"active"},
                {"id":"self","name":"Sam","kind":"human","status":"active"},
                {"id":"agent-sam","name":"Sam","kind":"ai","status":"active"},
                {"id":"retired-old","name":"Old","kind":"ai","status":"retired"},
                {"id":"agent-old","name":"Old","kind":"ai","status":"active"},
                {"id":"agent-ada-1","name":"Ada","kind":"ai","status":"active"},
                {"id":"agent-ada-2","name":"ada","kind":"ai","status":"active"},
                {"id":"nova","name":"Nova Prime","kind":"human","status":"active"},
                {"id":"agent-nova","name":"Nova","kind":"ai","status":"active"},
                {"id":"agent-padded","name":" Padded ","kind":"ai","status":"active"}
            ]}"#,
        );
        let Ok(Output::Members(members)) =
            Request::SearchMentions("a".into()).run(&client, &link(port), "self")
        else {
            panic!("expected agent mention results");
        };
        let raw = server.join().unwrap();
        assert!(raw.starts_with("POST /api/actions/search_users "));
        assert!(
            raw.ends_with(&format!(r#"{{"name":"a","limit":{MENTION_SEARCH_LIMIT}}}"#)),
            "{raw}"
        );
        assert!(!raw.contains(r#""kind""#), "{raw}");

        let by_id = |id: &str| members.iter().find(|m| m.id == id).unwrap();
        assert_eq!(members.len(), 8);
        assert_eq!(
            by_id("5da661a5-412b-4ce3-b486-d8ca0bfba719").mention_handle(),
            "Mira"
        );
        assert_eq!(
            by_id("5da661a5-412b-4ce3-b486-d8ca0bfba719").mention_label(),
            "@Mira"
        );
        for (id, expected_label) in [
            ("agent-pat", "pat (@agent-pat)"),
            ("agent-sam", "Sam (@agent-sam)"),
            ("agent-old", "Old (@agent-old)"),
            ("agent-ada-1", "Ada (@agent-ada-1)"),
            ("agent-ada-2", "ada (@agent-ada-2)"),
            ("human-pat", "Pat (@human-pat)"),
        ] {
            assert_eq!(by_id(id).mention_handle(), id);
            assert_eq!(by_id(id).mention_label(), expected_label);
        }

        assert_eq!(by_id("nova").mention_handle(), "Nova Prime");
        assert_eq!(by_id("nova").mention_label(), "@Nova Prime");

        // Verify id-collision and padded-name fallback explicitly without hitting the 8-item cap.
        let (port, server) = serve_once(
            "200 OK",
            "",
            r#"{"ok":true,"data":[
                {"id":"nova","name":"Nova Prime","kind":"human","status":"active"},
                {"id":"agent-nova","name":"Nova","kind":"ai","status":"active"},
                {"id":"human-padded","name":" Padded ","kind":"human","status":"active"}
            ]}"#,
        );
        let Ok(Output::Members(edge)) =
            Request::SearchMentions("a".into()).run(&client, &link(port), "self")
        else {
            panic!("expected edge mention results");
        };
        server.join().unwrap();
        let edge_by_id = |id: &str| edge.iter().find(|m| m.id == id).unwrap();
        assert_eq!(edge_by_id("nova").mention_handle(), "Nova Prime");
        assert_eq!(edge_by_id("agent-nova").mention_handle(), "agent-nova");
        assert_eq!(
            edge_by_id("agent-nova").mention_label(),
            "Nova (@agent-nova)"
        );
        assert_eq!(edge_by_id("human-padded").mention_handle(), "human-padded");
        assert_eq!(
            edge_by_id("human-padded").mention_label(),
            "Padded (@human-padded)"
        );

        // Capped search (rows.len() == MENTION_SEARCH_LIMIT) falls back to @id for every agent
        // and ranks exact -> prefix -> contains before capping displayed options to 8.
        let mut capped_rows = vec![
            r#"{"id":"u-contains","name":"Admira","kind":"ai","status":"active"}"#.to_owned(),
            r#"{"id":"u-prefix","name":"Mira Bot","kind":"ai","status":"active"}"#.to_owned(),
            r#"{"id":"u-exact","name":"Mira","kind":"ai","status":"active"}"#.to_owned(),
        ];
        for i in 0..(MENTION_SEARCH_LIMIT - 3) {
            capped_rows.push(format!(
                r#"{{"id":"u-extra-{i}","name":"Extra {i}","kind":"ai","status":"active"}}"#
            ));
        }
        let body = format!(r#"{{"ok":true,"data":[{}]}}"#, capped_rows.join(","));
        let (port, server) = serve_once("200 OK", "", &body);
        let Ok(Output::Members(capped)) =
            Request::SearchMentions("mira".into()).run(&client, &link(port), "self")
        else {
            panic!("expected capped agent mention results");
        };
        server.join().unwrap();
        assert_eq!(capped.len(), 8);
        assert_eq!(capped[0].id, "u-exact");
        assert_eq!(capped[1].id, "u-prefix");
        assert_eq!(capped[2].id, "u-contains");
        assert!(capped.iter().all(|m| m.mention_handle() == m.id));
    }

    #[test]
    fn program_mentions_offer_supported_aliases_and_respect_name_collisions() {
        use crate::conversation::{MENTION_SEARCH_LIMIT, Output, Request};
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        for (query, rows, expected_handles, expected_labels, expected_search) in [
            ("cod", "[]", vec!["codex"], vec!["@codex (Program)"], "cod"),
            (
                "claude/sol",
                "[]",
                vec!["claude/sol"],
                vec!["@claude/sol (Program)"],
                "claude",
            ),
            ("codex/", "[]", vec![], vec![], "codex"),
            ("other", "[]", vec![], vec![], "other"),
            (
                "codex",
                r#"[{"id":"person","name":"Codex","kind":"human"}]"#,
                vec!["Codex"],
                vec!["@Codex"],
                "codex",
            ),
            (
                "claude/sol",
                r#"[{"id":"person","name":"Claude","kind":"human"}]"#,
                vec!["Claude"],
                vec!["@Claude"],
                "claude",
            ),
            (
                "claude/sol",
                r#"[{"id":"person","name":"Jean-Claude","kind":"human"}]"#,
                vec!["claude/sol"],
                vec!["@claude/sol (Program)"],
                "claude",
            ),
            (
                "claude/sol",
                r#"[{"id":"person","name":"Claude/Sol","kind":"human"}]"#,
                vec!["Claude/Sol"],
                vec!["@Claude/Sol"],
                "claude",
            ),
            (
                "claude/sol",
                r#"[{"id":"self","name":"Claude","kind":"human"}]"#,
                vec![],
                vec![],
                "claude",
            ),
            (
                "claude/sol",
                r#"[{"id":"ret","name":"Claude","kind":"ai","status":"retired"}]"#,
                vec![],
                vec![],
                "claude",
            ),
            (
                "claude",
                r#"[{"id":"sys","name":"Claude","kind":"ai","role":"system"},{"id":"run-1","name":"Claude","kind":"ai","run":true}]"#,
                vec!["claude"],
                vec!["@claude (Program)"],
                "claude",
            ),
            (
                "claude",
                r#"[{"id":"claude","name":"Claude Run","kind":"ai","run":true}]"#,
                vec![],
                vec![],
                "claude",
            ),
            ("/foo", "[]", vec![], vec![], "/foo"),
            (
                "dev/ops",
                r#"[{"id":"u1","name":"Dev/Ops","kind":"human"}]"#,
                vec!["Dev/Ops"],
                vec!["@Dev/Ops"],
                "dev/ops",
            ),
        ] {
            let body = format!(r#"{{"ok":true,"data":{rows}}}"#);
            let (port, server) = serve_once("200 OK", "", &body);
            let Ok(Output::Members(members)) =
                Request::SearchMentions(query.into()).run(&client, &link(port), "self")
            else {
                panic!("expected mentions")
            };
            assert_eq!(
                members
                    .iter()
                    .map(|m| m.mention_handle())
                    .collect::<Vec<_>>(),
                expected_handles,
                "handles for query {query:?}"
            );
            assert_eq!(
                members
                    .iter()
                    .map(|m| m.mention_label())
                    .collect::<Vec<_>>(),
                expected_labels,
                "labels for query {query:?}"
            );
            let raw = server.join().unwrap();
            assert!(
                raw.ends_with(&format!(r#"{{"name":"{expected_search}","limit":50}}"#)),
                "unexpected request for {query:?}: {raw}"
            );
        }

        // Exact @codex outranks 8 prefix-only users and is never truncated away.
        let prefix_rows: Vec<String> = (0..8)
            .map(|i| format!(r#"{{"id":"u-{i}","name":"Codex Helper {i}","kind":"human"}}"#))
            .collect();
        let body = format!(r#"{{"ok":true,"data":[{}]}}"#, prefix_rows.join(","));
        let (port, server) = serve_once("200 OK", "", &body);
        let Ok(Output::Members(ranked)) =
            Request::SearchMentions("codex".into()).run(&client, &link(port), "self")
        else {
            panic!("expected ranked mentions");
        };
        server.join().unwrap();
        assert_eq!(ranked.len(), 8);
        assert_eq!(ranked[0].mention_handle(), "codex");
        assert_eq!(ranked[0].mention_label(), "@codex (Program)");

        // Capped search suppresses programs to avoid shadowing an unseen user.
        let capped_rows: Vec<String> = (0..MENTION_SEARCH_LIMIT)
            .map(|i| format!(r#"{{"id":"u-{i}","name":"Codex Helper {i}","kind":"human"}}"#))
            .collect();
        let body = format!(r#"{{"ok":true,"data":[{}]}}"#, capped_rows.join(","));
        let (port, server) = serve_once("200 OK", "", &body);
        let Ok(Output::Members(capped)) =
            Request::SearchMentions("codex".into()).run(&client, &link(port), "self")
        else {
            panic!("expected capped mentions");
        };
        server.join().unwrap();
        assert!(capped.iter().all(|m| !m.id.starts_with("program:")));
    }

    #[test]
    fn malformed_create_reply_is_unknown_and_blank_title_is_omitted() {
        use crate::conversation::{Failure, create};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let (port, server) = serve_once("200 OK", "", r#"{"ok":true,"data":{"thread":{"id":""}}}"#);
        assert_eq!(
            create(&client, &link(port), vec!["p".into()], " ", None),
            Err(Failure::Unknown)
        );
        let raw = server.join().unwrap();
        assert!(raw.ends_with(r#"{"members":["p"]}"#));

        // Pre-send contract checks fail locally without hitting the server.
        assert_eq!(
            create(&client, &link(1), vec![], "Plans", None),
            Err(Failure::Unavailable)
        );
        assert_eq!(
            create(&client, &link(1), vec!["p".into()], &"a".repeat(513), None),
            Err(Failure::Unavailable)
        );
    }

    #[test]
    fn reader_uses_authenticated_discovery_window_and_detail_routes() {
        use crate::reader::{Failure, Output, Query, Window};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        for (query, path, payload, body, status) in [
            (
                Query::Recent,
                "actions/search_threads",
                r#""mine":true"#,
                r#"{"ok":true,"data":[{"id":"t","computedTitle":"Title","pinned":false,"position":0,"resolvedAt":null,"lastActiveAt":"now","need":null}]}"#,
                "200 OK",
            ),
            (
                Query::Window("t".into(), Window::Latest),
                "reads/read_thread_window",
                r#""limit":40"#,
                r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"Title"},"rows":[],"older":null,"newer":null,"headMessageId":null}}"#,
                "200 OK",
            ),
            (
                Query::Detail("t".into(), "m".into()),
                "reads/read_message",
                r#""messageId":"m""#,
                r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","type":"plain","payload":{"text":"Exact <text>"}}}}"#,
                "200 OK",
            ),
            (
                Query::Detail("t".into(), "m".into()),
                "reads/read_message",
                r#""messageId":"m""#,
                r#"{"ok":false,"problems":[{"code":"not_found","message":"Not found"}]}"#,
                "422 Unprocessable Content",
            ),
        ] {
            let (port, handle) = serve_once(status, "", body);
            let result = query.load(&client, &link(port));
            let raw = handle.join().unwrap();
            assert!(raw.starts_with(&format!("POST /api/{path} ")));
            assert!(raw.contains("X-API-Key: k\r\n"));
            assert!(raw.contains(payload), "{raw}");
            match query {
                Query::Archive(..) | Query::Find(..) | Query::Position(..) => unreachable!(),
                Query::Recent => assert_eq!(
                    result,
                    crate::ordering::parse(crate::local::json(r#"[{"id":"t","computedTitle":"Title","pinned":false,"position":0,"resolvedAt":null,"lastActiveAt":"now"}]"#).unwrap()).map(Output::Recent)
                ),
                Query::Window(..) => assert!(matches!(result, Ok(Output::Page(_)))),
                Query::Detail(..) if status.starts_with("200") => {
                    assert_eq!(result, Ok(Output::Detail("Exact <text>".into(),None)))
                }
                Query::Detail(..) => assert_eq!(result, Err(Failure::Denied)),
            }
        }
    }

    #[test]
    fn detail_route_respects_redaction_access_html_and_structured_contracts() {
        use crate::reader::{Failure, Output, Query};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        for (status, body, expected) in [
            (
                "200 OK",
                r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","type":"huddle","payload":{"startedAt":"2026-10-20T10:00:00.000Z","endedAt":"2026-10-20T10:12:00.000Z","people":[{"id":"u1","joinedAt":"2026-10-20T10:00:00.000Z","leftAt":"2026-10-20T10:12:00.000Z"}]}}}}"#,
                Ok(Output::Detail("Huddle · 12m".into(), None)),
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","type":"review","payload":{"title":"Ship","reasoning":["Names day 10"],"description":"Ignored"}}}}"#,
                Ok(Output::Detail("Ship\nNames day 10".into(), None)),
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","type":"plain","payload":{"format":"html","text":"<b>Secret</b>"}}}}"#,
                Ok(Output::App("<b>Secret</b>".into())),
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","type":"plain","payload":{"redacted":true,"text":"Secret"}}}}"#,
                Err(Failure::Denied),
            ),
            (
                "422 Unprocessable Content",
                r#"{"ok":false,"problems":[{"code":"message_too_large","message":"Too large"}]}"#,
                Err(Failure::TooLarge),
            ),
            ("403 Forbidden", "", Err(Failure::Other)),
        ] {
            let (port, handle) = serve_once(status, "", body);
            let result = Query::Detail("t".into(), "m".into()).load(&client, &link(port));
            let raw = handle.join().unwrap();
            assert!(raw.starts_with("POST /api/reads/read_message "));
            assert_eq!(result, expected);
        }
    }

    #[test]
    fn find_get_and_anchored_window_use_visible_answer() {
        use crate::reader::{Failure, Output, Query, Window, display};

        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let search = Query::Find("Day 7 & %".into());
        let body = r#"{"conversations":[{"id":"t","title":"Trial","snippet":"Day 7","matchedMessageId":"answer"},{"id":"s","title":"Day 7","snippet":"Day 7","matchedMessageId":null}],"work":[],"documents":[],"apps":[]}"#;
        let (port, server) = serve_once("200 OK", "", body);
        let Ok(Output::Found(hits)) = search.load(&client, &link(port)) else {
            panic!("expected conversation hits");
        };
        assert_eq!(
            hits[0].window(),
            Query::Window("t".into(), Window::Match("answer".into()))
        );
        assert_eq!(hits[1].window(), Query::Window("s".into(), Window::Latest));
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /api/search?q=Day%207%20%26%20%25 "));
        assert!(request.contains("X-API-Key: k\r\n"));

        let (port, server) = serve_once("403 Forbidden", "", body);
        assert_eq!(search.load(&client, &link(port)), Err(Failure::Denied));
        server.join().unwrap();

        let body = r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"Trial"},"rows":[{"id":"answer","threadId":"t","createdAt":"now","type":"answer","payload":{"text":"Day 7"}}]}}"#;
        let anchored = hits[0].window();
        let (port, server) = serve_once("200 OK", "", body);
        let Ok(Output::Page(page)) = anchored.load(&client, &link(port)) else {
            panic!("expected a window containing the answer");
        };
        assert_eq!(display(&page.rows[0]), "Day 7");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/reads/read_thread_window "));
        assert!(request.contains(r#""around":"answer""#));

        let (port, server) = serve_once(
            "200 OK",
            "",
            &body.replace(r#""text":"Day 7""#, r#""redacted":true"#),
        );
        assert_eq!(anchored.load(&client, &link(port)), Err(Failure::Anchor));
        server.join().unwrap();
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
