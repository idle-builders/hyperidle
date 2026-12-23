use super::*;
use crate::local::Connection;
use rune_http::{ClientConfig, ProxyConfig};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

#[test]
fn lost_ack_recovers_exact_historical_verdict_without_resending() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let session = Session {
        link: Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(listener.local_addr().unwrap().port()),
            key: "test-key".into(),
        },
        user: "u".into(),
    };
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let decision = Decision::Reject("Name billing day 🦀".into());
    let target = Target::new(&profile, &session, "t", "../round");
    let other = Target::new(&profile, &session, "t", "../other");
    target.save_draft(&decision).unwrap();
    other.save_draft(&Decision::Approve).unwrap();

    thread::scope(|scope| {
        let server = scope.spawn(|| {
            let sent = exchange(&listener, "/api/actions/send_message", None);
            let pending = target.load().unwrap().unwrap();
            let key = pending.key.unwrap();
            assert_eq!(sent, pending.text);
            assert_eq!(json(&sent).unwrap().get("clientKey"), Some(&Value::from(key.as_str())));
            let mut payload = json(&sent).unwrap().get("verdict").unwrap().as_object().unwrap().to_vec();
            payload.push(("verdictEffect".into(), "historical".into()));
            let response = format!(
                r#"{{"ok":true,"data":{{"message":{{"id":"m","threadId":"t","senderId":"u","clientKey":"{key}","type":"verdict","redactedAt":null,"truncated":false,"payload":{}}}}}}}"#,
                Value::Object(payload)
            );
            let wrong = response.replace("../round", "../other");
            for (status, body) in [(401, ""), (200, wrong.as_str()), (200, response.as_str())] {
                let lookup = exchange(&listener, "/api/reads/read_message", Some((status, body)));
                assert_eq!(lookup, format!(r#"{{"threadId":"t","clientKey":"{key}"}}"#));
            }
            let sent = exchange(&listener, "/api/actions/send_message", None);
            assert_eq!(sent, other.load().unwrap().unwrap().text);
            let denied = r#"{"ok":false,"problems":[{"code":"not_a_member"}]}"#;
            let retried = exchange(&listener, "/api/actions/send_message", Some((422, denied)));
            assert_eq!(retried, sent);
        });
        assert_eq!(target.send(&client).unwrap(), Outcome::Unknown);
        assert!(target.save_draft(&Decision::Approve).is_err());
        assert_eq!(target.reconcile(&client).unwrap(), Outcome::Authentication);
        assert_eq!(target.reconcile(&client).unwrap(), Outcome::Unknown);
        assert_eq!(
            target.reconcile(&client).unwrap(),
            Outcome::Sent {
                message_id: "m".into(),
                effect: Some(Effect::Historical)
            }
        );
        assert_eq!(other.send(&client).unwrap(), Outcome::Unknown);
        assert_eq!(other.retry(&client).unwrap(), Outcome::Denied);
        server.join().unwrap();
    });
    assert!(target.load().unwrap().is_none());
    assert!(other.load().unwrap().is_none());
    other
        .save_draft(&Decision::Text("🦀".repeat(1025)))
        .unwrap();
    assert_eq!(
        other.send(&client).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert!(other.load().unwrap().unwrap().key.is_none());
    other.save_draft(&Decision::Option("Day 7".into())).unwrap();
    assert!(
        other
            .load()
            .unwrap()
            .unwrap()
            .text
            .contains(r#""option":"Day 7""#)
    );
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn dropped_verdict_recovers_via_replay_and_distinguishes_offline_from_denial() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = closed.local_addr().unwrap().port();
    drop(closed);
    let offline = Session {
        link: Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(dead_port),
            key: "test-key".into(),
        },
        user: "u".into(),
    };
    let offline_target = Target::new(&profile, &offline, "t", "r1");
    offline_target.save_draft(&Decision::Approve).unwrap();
    assert_eq!(offline_target.send(&client).unwrap(), Outcome::Unknown);
    let pending_key = offline_target.load().unwrap().unwrap().key.unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let session = Session {
        link: Connection {
            endpoint: crate::local::Endpoint::Local(listener.local_addr().unwrap().port()),
            ..offline.link
        },
        user: "u".into(),
    };
    let target = Target::new(&profile, &session, "t", "r1");
    let missing_target = Target::new(&profile, &session, "t", "r2");
    let denied_target = Target::new(&profile, &session, "t", "r3");
    missing_target.save_draft(&Decision::Approve).unwrap();
    denied_target.save_draft(&Decision::Approve).unwrap();

    thread::scope(|scope| {
        let server = scope.spawn(|| {
            // 1. Reconcile finds nothing yet (message: null), keeps key; wrong-type redacted stays Unknown.
            let lookup = exchange(
                &listener,
                "/api/reads/read_message",
                Some((200, r#"{"ok":true,"data":{"message":null}}"#)),
            );
            assert_eq!(
                lookup,
                format!(r#"{{"threadId":"t","clientKey":"{pending_key}"}}"#)
            );
            let wrong_type = format!(
                r#"{{"ok":true,"data":{{"message":{{"id":"x","threadId":"t","senderId":"u","clientKey":"{pending_key}","type":"plain","redactedAt":"later","truncated":false,"payload":{{"redacted":true}}}}}}}}"#
            );
            exchange(&listener, "/api/reads/read_message", Some((200, &wrong_type)));

            // 2. Retry replays exact verdict against send_message envelope with verdictEffect.
            let replay_body = format!(
                r#"{{"ok":true,"data":{{"message":{{"id":"v1","threadId":"t","senderId":"u","clientKey":"{pending_key}","type":"verdict","deletedAt":null,"redactedAt":null,"payload":{{"decision":"approve","resolvesMessageId":"r1","verdictEffect":"current"}}}},"verdictEffect":"current","thread":{{"id":"t","deletedAt":null}}}}}}"#
            );
            let retried = exchange(
                &listener,
                "/api/actions/send_message",
                Some((200, &replay_body)),
            );
            assert_eq!(
                json(&retried).unwrap().get("clientKey"),
                Some(&Value::from(pending_key.as_str()))
            );

            // 3. send_message 422 not_found -> lookup 422 message_too_large stays Unknown (keeps key),
            //    then retry 422 not_found -> lookup message: null is Stale (clears).
            let not_found = r#"{"ok":false,"problems":[{"code":"not_found"}]}"#;
            let too_large = r#"{"ok":false,"problems":[{"code":"message_too_large"}]}"#;
            exchange(&listener, "/api/actions/send_message", Some((422, not_found)));
            exchange(&listener, "/api/reads/read_message", Some((422, too_large)));
            exchange(&listener, "/api/actions/send_message", Some((422, not_found)));
            exchange(
                &listener,
                "/api/reads/read_message",
                Some((200, r#"{"ok":true,"data":{"message":null}}"#)),
            );

            // 4. send_message 422 not_found -> lookup 422 not_found is Denied (clears).
            exchange(&listener, "/api/actions/send_message", Some((422, not_found)));
            exchange(&listener, "/api/reads/read_message", Some((422, not_found)));
        });
        assert_eq!(target.reconcile(&client).unwrap(), Outcome::Unknown);
        assert_eq!(target.reconcile(&client).unwrap(), Outcome::Unknown);
        assert_eq!(
            target.load().unwrap().unwrap().key.as_deref(),
            Some(pending_key.as_str())
        );
        assert_eq!(
            target.retry(&client).unwrap(),
            Outcome::Sent {
                message_id: "v1".into(),
                effect: Some(Effect::Current),
            }
        );
        assert!(target.load().unwrap().is_none());

        assert_eq!(missing_target.send(&client).unwrap(), Outcome::Unknown);
        let key_after_large = missing_target.load().unwrap().unwrap().key.unwrap();
        assert!(!key_after_large.is_empty());
        assert_eq!(missing_target.retry(&client).unwrap(), Outcome::Stale);
        assert!(missing_target.load().unwrap().is_none());

        assert_eq!(denied_target.send(&client).unwrap(), Outcome::Denied);
        assert!(denied_target.load().unwrap().is_none());
        server.join().unwrap();
    });
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn key_scope_isolation_and_stale_completion_protection() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let session = |workspace: &str, user: &str| Session {
        link: Connection {
            workspace: workspace.into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "test-key".into(),
        },
        user: user.into(),
    };
    let s1 = session("w1", "u1");
    let s2 = session("w1", "u2");
    let s3 = session("w2", "u1");
    let unbound = session("w1", "");

    // Tuple boundary (thread="ab", target="c") != (thread="a", target="bc"), plus user/workspace isolation.
    let ab_c = Target::new(&profile, &s1, "ab", "c");
    let a_bc = Target::new(&profile, &s1, "a", "bc");
    let other_user = Target::new(&profile, &s2, "ab", "c");
    let other_ws = Target::new(&profile, &s3, "ab", "c");
    ab_c.save_draft(&Decision::Option("One".into())).unwrap();
    a_bc.save_draft(&Decision::Option("Two".into())).unwrap();
    other_user.save_draft(&Decision::Approve).unwrap();
    other_ws
        .save_draft(&Decision::Reject("Other ws".into()))
        .unwrap();
    assert!(ab_c.load().unwrap().unwrap().text.contains(r#""One""#));
    assert!(a_bc.load().unwrap().unwrap().text.contains(r#""Two""#));
    assert!(
        other_user
            .load()
            .unwrap()
            .unwrap()
            .text
            .contains(r#""approve""#)
    );
    assert!(
        other_ws
            .load()
            .unwrap()
            .unwrap()
            .text
            .contains(r#""Other ws""#)
    );

    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let unbound_target = Target::new(&profile, &unbound, "ab", "c");
    assert_eq!(
        unbound_target.reconcile(&client).unwrap(),
        Outcome::Authentication
    );
    assert_eq!(
        unbound_target.retry(&client).unwrap(),
        Outcome::Authentication
    );

    // A late completion for an old key must never clobber a newer draft saved after discard.
    let target = Target::new(&profile, &s1, "t", "r");
    target.save_draft(&Decision::Approve).unwrap();
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            let sent = exchange(&listener, "/api/actions/send_message", None);
            let key = json(&sent)
                .unwrap()
                .get("clientKey")
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            // While reconcile is in flight, simulate discarding the old pending send and saving a new draft.
            listener.set_nonblocking(false).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut req = vec![0; length];
            reader.read_exact(&mut req).unwrap();
            target.discard().unwrap();
            target
                .save_draft(&Decision::Reject("Newer draft".into()))
                .unwrap();
            let body = format!(
                r#"{{"ok":true,"data":{{"message":{{"id":"v","threadId":"t","senderId":"u1","clientKey":"{key}","type":"verdict","redactedAt":null,"truncated":false,"payload":{{"decision":"approve","resolvesMessageId":"r","verdictEffect":"standalone"}}}}}}}}"#
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        assert_eq!(target.send(&client).unwrap(), Outcome::Unknown);
        assert_eq!(
            target.reconcile(&client).unwrap(),
            Outcome::Sent {
                message_id: "v".into(),
                effect: Some(Effect::Standalone),
            }
        );
        server.join().unwrap();
    });
    let preserved = target.load().unwrap().unwrap();
    assert!(preserved.key.is_none());
    assert!(preserved.text.contains("Newer draft"));
    std::fs::remove_dir_all(profile).unwrap();
}

fn exchange(listener: &TcpListener, path: &str, response: Option<(u16, &str)>) -> String {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
                if error.kind() == ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("Expected {path}: {error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
    let mut length = 0;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut request = vec![0; length];
    reader.read_exact(&mut request).unwrap();
    if let Some((status, body)) = response {
        write!(
            stream,
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    String::from_utf8(request).unwrap()
}
