use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

#[test]
fn unsupported_evidence_is_explicit() {
    let text_part =
        r#"{"kind":"text","id":"p","label":"Email","title":"Reminder","body":"Day 10"}"#;
    for raw in [
        r#"{}"#,
        r#"{"parts":null}"#,
        r#"{"parts":[]}"#,
        r#"{"parts":[{"kind":"html","body":"<script>private</script>"}]}"#,
        r#"{"parts":[{"kind":"preview","id":"p","label":"Page","title":"Home","url":"https://example.com"}]}"#,
        r#"{"parts":[{"kind":"code","id":"p","label":"Diff","title":"Fix","files":[]}]}"#,
        r#"{"parts":[{"kind":"image","id":"p","label":"Shot","title":"UI","url":"https://example.com/a.png"}]}"#,
        r#"{"parts":[{"kind":"numbers","id":"p","label":"KPI","title":"Q1","figures":[]}]}"#,
        r#"{"parts":[{"kind":"items","id":"p","label":"Batch","title":"Replies","items":[]}]}"#,
        &format!(
            r#"{{"parts":[{text_part},{{"kind":"image","id":"i","label":"Shot","title":"UI","url":"https://example.com/a.png"}}]}}"#
        ),
        r#"{"parts":[{"kind":"text","id":"p","label":"Email","title":"Reminder","format":"html","body":"<b>x</b>"}]}"#,
        r#"{"parts":[{"kind":"text","id":"p","label":"Email","title":"Reminder","url":"https://example.com","body":"Day 10"}]}"#,
        &format!(r#"{{"producedItemId":"doc-1","parts":[{text_part}]}}"#),
    ] {
        let payload = json(raw).unwrap();
        assert_eq!(
            review_material(&payload),
            Some(ReviewMaterial::Unsupported),
            "{raw}"
        );
    }
    let empty_body = json(
        r#"{"parts":[{"kind":"text","id":"p","label":"Email","title":"Reminder","body":""}]}"#,
    )
    .unwrap();
    assert_eq!(review_material(&empty_body), None);
}

#[test]
fn reads_exact_review_and_checks_current_round() {
    let response = json(r#"{"message":{"id":"m","threadId":"t","senderId":"a","authorName":"Ada",
        "createdAt":"now","redactedAt":null,"resolvedAt":null,"truncated":false,"type":"review",
        "payload":{"title":"Revised","reasoning":["Use the billing date"],"changed":["Added day 10"],
        "previousReviewId":"old","reviewer":"u","taskId":"k","parts":[
        {"kind":"text","id":"p","label":"Email","title":"Reminder","body":"Billing starts on day 10."}]}}}"#).unwrap();
    assert!(detail(&response, "t", "old").is_none());
    assert!(
        detail(
            &json(
                &response
                    .to_string()
                    .replace(r#""previousReviewId":"old""#, r#""previousReviewId":"m""#)
            )
            .unwrap(),
            "t",
            "m",
        )
        .is_none()
    );
    assert!(
        detail(
            &json(
                &response
                    .to_string()
                    .replace(r#""previousReviewId":"old""#, r#""previousReviewId":"""#)
            )
            .unwrap(),
            "t",
            "m",
        )
        .is_none()
    );
    assert!(
        detail(
            &json(
                &response
                    .to_string()
                    .replace(r#""changed":["Added day 10"]"#, r#""changed":null"#)
            )
            .unwrap(),
            "t",
            "m",
        )
        .is_some()
    );
    let mut result = detail(&response, "t", "m").unwrap();
    assert!(!result.has_current_review_material());
    assert_eq!(result.author_name, "Ada");
    let Content::Review(review) = &mut result.content else {
        panic!("expected review");
    };
    assert_eq!(review.reasoning, ["Use the billing date"]);
    assert_eq!(review.changed, ["Added day 10"]);
    assert_eq!(review.previous_review_id.as_deref(), Some("old"));
    assert_eq!(review.reviewer.as_deref(), Some("u"));
    let ReviewMaterial::Parts(parts) = &review.material else {
        panic!("expected text material");
    };
    assert_eq!(parts[0].body, "Billing starts on day 10.");

    // Missing state or non-review state never marks a linked round current.
    assert_eq!(
        task_round(
            &json(r#"{"task":{"id":"k","reviewMessageId":"m"}}"#).unwrap(),
            "k"
        ),
        None
    );
    let active_other =
        json(r#"{"task":{"id":"k","state":"review","reviewMessageId":"newer"}}"#).unwrap();
    review.task_round = task_round(&active_other, "k").unwrap();
    assert_eq!(
        review.task_round,
        TaskRound::Linked {
            review_message_id: Some("newer".into())
        }
    );
    assert!(!result.has_current_review_material());

    let Content::Review(review) = &mut result.content else {
        panic!("expected review");
    };
    let moved_on =
        json(r#"{"task":{"id":"k","state":"in_progress","reviewMessageId":"m"}}"#).unwrap();
    review.task_round = task_round(&moved_on, "k").unwrap();
    assert_eq!(
        review.task_round,
        TaskRound::Linked {
            review_message_id: None
        }
    );
    assert!(!result.has_current_review_material());

    let Content::Review(review) = &mut result.content else {
        panic!("expected review");
    };
    let current = json(r#"{"task":{"id":"k","title":"Trial","state":"review","reviewMessageId":"m","doneWhen":[],"reasons":[]}}"#).unwrap();
    review.task_round = task_round(&current, "k").unwrap();
    // Linked review without loaded task criteria cannot be approved.
    assert!(!result.has_current_review_material());
    let Content::Review(review) = &mut result.content else {
        panic!("expected review");
    };
    review.context = TaskContext::Loaded(task_context(&current, "k").unwrap());
    assert!(result.has_current_review_material());
    result.resolved_at = Some("later".into());
    assert!(!result.has_current_review_material());
}

#[test]
fn reads_request_cursor_and_resolved_question() {
    let data = json(
        r#"{"items":[{"threadId":"t","messageId":"q","senderId":"a","title":"When",
        "taskId":null,"kind":"questionnaire","createdAt":"now"}],
        "next":{"createdAt":"now","messageId":"q"}}"#,
    )
    .unwrap();
    let page = page(&data, 20).unwrap();
    assert_eq!(page.next, Some(page.items[0].cursor.clone()));
    assert_eq!(page.items[0].kind, Kind::Questionnaire);
    let raw = r#"{"message":{"id":"q","threadId":"t","senderId":"a","authorName":"Ada",
        "createdAt":"now","resolvedAt":"later","redactedAt":null,"truncated":false,
        "type":"questionnaire","payload":{"title":"When","question":"Pick a day?",
        "options":["Day 7","Day 9"]}}}"#;
    assert!(detail(&json(&raw.replace("false", "true")).unwrap(), "t", "q").is_none());
    let redacted = detail(
        &json(&raw.replace(r#""redactedAt":null"#, r#""redactedAt":"later""#)).unwrap(),
        "t",
        "q",
    )
    .unwrap();
    assert_eq!(redacted.content, Content::Unavailable);
    let result = detail(&json(raw).unwrap(), "t", "q").unwrap();
    assert_eq!(result.resolved_at.as_deref(), Some("later"));
    assert_eq!(
        result.content,
        Content::Questionnaire {
            title: "When".into(),
            question: "Pick a day?".into(),
            options: vec!["Day 7".into(), "Day 9".into()],
        }
    );
}

#[test]
fn http_distinguishes_offline_and_auth_from_denial() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = closed.local_addr().unwrap().port();
    drop(closed);
    let dead = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Local(dead_port),
        key: "k".into(),
    };
    assert_eq!(read_message(&dead, "t", "m"), Err(Failure::Unexpected));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        endpoint: crate::local::Endpoint::Local(listener.local_addr().unwrap().port()),
        ..dead
    };
    let review_ok = r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","senderId":"a","authorName":"Ada","createdAt":"now","redactedAt":null,"resolvedAt":null,"truncated":false,"type":"review","payload":{"title":"T","reasoning":["R"],"taskId":"k","parts":[{"kind":"text","id":"p","label":"Email","title":"Subj","body":"Body"}]}}}}"#;
    let responses: [(&str, u16, &str); 9] = [
        ("/api/reads/read_message", 401, ""),
        (
            "/api/reads/read_message",
            403,
            r#"{"ok":false,"problems":[{"code":"no_person"}]}"#,
        ),
        ("/api/reads/read_message", 404, ""),
        ("/api/reads/read_message", 500, ""),
        (
            "/api/reads/read_message",
            422,
            r#"{"ok":false,"problems":[{"code":"not_found"}]}"#,
        ),
        (
            "/api/reads/read_message",
            422,
            r#"{"ok":false,"problems":[{"code":"message_too_large"}]}"#,
        ),
        ("/api/reads/read_message", 200, review_ok),
        ("/api/actions/open_task", 500, ""),
        ("/api/reads/read_message", 200, review_ok),
    ];
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            for (path, status, body) in responses {
                serve(&listener, path, status, body);
            }
            serve(
                &listener,
                "/api/actions/open_task",
                200,
                r#"{"ok":true,"data":{"task":{"id":"k","state":"review","reviewMessageId":"newer"}}}"#,
            );
        });
        for _ in 0..4 {
            assert_eq!(read_message(&link, "t", "m"), Err(Failure::Unexpected));
        }
        assert_eq!(read_message(&link, "t", "m"), Err(Failure::Unavailable));
        assert_eq!(read_message(&link, "t", "m"), Err(Failure::TooLarge));
        let offline_task = read_message(&link, "t", "m").unwrap();
        assert!(!offline_task.has_current_review_material());
        assert!(matches!(
            offline_task.content,
            Content::Review(Review {
                task_round: TaskRound::Unavailable,
                ..
            })
        ));
        let stale_task = read_message(&link, "t", "m").unwrap();
        assert!(!stale_task.has_current_review_material());
        assert!(matches!(
            stale_task.content,
            Content::Review(Review {
                task_round: TaskRound::Linked {
                    review_message_id: Some(ref id),
                },
                ..
            }) if id == "newer"
        ));
        server.join().unwrap();
    });
}

fn serve(listener: &TcpListener, path: &str, status: u16, body: &str) {
    let (mut stream, _) = listener.accept().unwrap();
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
    write!(
        stream,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

#[test]
fn structured_material_is_complete() {
    let payload = json(r#"{"parts":[{"kind":"items","id":"p","label":"Batch","title":"Replies","items":[{"id":"i","title":"First","body":"Hello"}]}]}"#).unwrap();
    let material = review_material(&payload).unwrap();
    assert!(matches!(material, ReviewMaterial::Parts(_)));

    // Mixed text + structured parts preserve every part.
    let mixed = json(r#"{"parts":[
        {"kind":"text","id":"t1","label":"Email","title":"Notice","to":"ada@example.com","subject":"Day 10","body":"Billing starts on day 10."},
        {"kind":"code","id":"c1","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"same","n":1,"text":""},{"op":"add","n":2,"text":"new"}]}]}]},
        {"kind":"numbers","id":"n1","label":"KPI","title":"Q1","figures":[{"label":"Revenue","value":"$12k"}]},
        {"kind":"items","id":"i1","label":"Batch","title":"Replies","items":[{"id":"x","title":"One","body":""}]}
    ]}"#).unwrap();
    let ReviewMaterial::Parts(parts) = review_material(&mixed).unwrap() else {
        panic!("expected complete mixed parts");
    };
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0].to.as_deref(), Some("ada@example.com"));
    assert_eq!(parts[0].subject.as_deref(), Some("Day 10"));
    assert_eq!(parts[0].body, "Billing starts on day 10.");
    assert_eq!(parts[1].body, "a.rs\n--- hunk ---\n1   \n2 + new");
    assert_eq!(parts[2].body, "Revenue: $12k");
    assert_eq!(parts[3].body, "One");
}

#[test]
fn schema_violations_flags_and_unknown_fields_never_silently_approve() {
    let text_part =
        r#"{"kind":"text","id":"p","label":"Email","title":"Reminder","body":"Day 10"}"#;
    // Flags on a text-only review remain visible.
    let flagged = json(&format!(
        r#"{{"parts":[{text_part}],"flags":[{{"id":"f1","part":"p","label":"Day 10","spot":{{"kind":"range","start":0,"end":6}},"says":"Guessed without asking"}}]}}"#
    ))
    .unwrap();
    assert!(matches!(
        review_material(&flagged),
        Some(ReviewMaterial::Parts(_))
    ));
    let empty_flags = json(&format!(r#"{{"parts":[{text_part}],"flags":[]}}"#)).unwrap();
    assert!(matches!(
        review_material(&empty_flags),
        Some(ReviewMaterial::Parts(_))
    ));

    // >12 parts, unknown top-level field, duplicate part IDs, malformed flags, or invalid structured fields are Unsupported.
    let thirteen: Vec<_> = (0..13)
        .map(|i| {
            format!(
                r#"{{"kind":"text","id":"p{i}","label":"Email","title":"T","body":"Body {i}"}}"#
            )
        })
        .collect();
    for raw in [
        format!(r#"{{"parts":[{}]}}"#, thirteen.join(",")),
        format!(r#"{{"parts":[{text_part}],"unknownField":true}}"#),
        format!(r#"{{"parts":[{text_part},{text_part}]}}"#),
        format!(r#"{{"parts":[{text_part}],"stage":""}}"#),
        format!(
            r#"{{"parts":[{text_part}],"flags":[{{"id":"f1","part":"missing","label":"L","says":"S"}}]}}"#
        ),
        format!(
            r#"{{"parts":[{text_part}],"flags":[{{"id":"f1","part":"p","label":"L","spot":{{"kind":"line","file":"a.rs","line":1}},"says":"S"}}]}}"#
        ),
        r#"{"parts":[{"kind":"text","id":"t","label":"Email","title":"T","body":""},{"kind":"items","id":"i","label":"Batch","title":"R","items":[{"id":"x","title":"One","body":"Hi"}]}]}"#.into(),
        r#"{"parts":[{"kind":"items","id":"p","label":"Batch","title":"R","items":[{"title":"Missing id","body":"Hi"}]}]}"#.into(),
        r#"{"parts":[{"kind":"items","id":"p","label":"Batch","title":"R","items":[{"id":"x","title":"One","body":"Hi","extra":1}]}]}"#.into(),
        r#"{"parts":[{"kind":"numbers","id":"p","label":"KPI","title":"Q1","figures":[{"label":"","value":"12"}]}]}"#.into(),
        r#"{"parts":[{"kind":"code","id":"p","label":"Diff","title":"Fix","files":[{"path":"a.rs","extra":1,"hunks":[{"lines":[{"op":"add","n":1,"text":"x"}]}]}]}]}"#.into(),
        r#"{"parts":[{"kind":"code","id":"p","label":"Diff","title":"Fix","files":[{"path":"","hunks":[{"lines":[{"op":"add","n":1,"text":"x"}]}]}]}]}"#.into(),
    ] {
        assert_eq!(
            review_material(&json(&raw).unwrap()),
            Some(ReviewMaterial::Unsupported),
            "{raw}"
        );
    }
}

#[test]
fn structured_parts_keep_diff_numbers_and_item_content() {
    for (raw, expected) in [
        (
            r#"{"kind":"code","id":"p","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"del","n":2,"text":"old"},{"op":"add","n":2,"text":"new"}]}]}]}"#,
            "a.rs\n--- hunk ---\n2 - old\n2 + new",
        ),
        (
            r#"{"kind":"numbers","id":"p","label":"KPI","title":"Q1","figures":[{"label":"Sales","value":"12","change":"+2","good":true},{"label":"Margin","value":"40%","good":false},{"label":"Count","value":"7"}]}"#,
            "Sales: 12 +2 (good)\nMargin: 40% (bad)\nCount: 7",
        ),
        (
            r#"{"kind":"items","id":"p","label":"Batch","title":"Replies","items":[{"id":"i","title":"First","body":"Hello"}]}"#,
            "First\nHello",
        ),
    ] {
        assert_eq!(display_part(&json(raw).unwrap()).unwrap().body, expected);
    }
}

#[test]
fn task_context_retains_criteria_and_reasons_and_rejects_bad_schema() {
    let data = json(r#"{"task":{"id":"k","title":"Ship","doneWhen":[{"id":"d1","what":"Works","by":"check","state":"met","how":"Test passed"}],"reasons":[{"id":"r1","what":"Reuse","kind":"decision","state":"waiting","why":"Needs input"},{"id":"r2","what":"Latency","kind":"assumption","state":"held","why":null}]}}"#).unwrap();
    let lines = task_context(&data, "k").unwrap();
    assert_eq!(
        lines,
        vec![
            "Ship",
            "Done when",
            "Works · check · met · Test passed",
            "Decisions and assumptions",
            "Reuse · decision · waiting · Needs input",
            "Latency · assumption · held",
        ]
    );
    // Wrong task id rejected.
    assert!(task_context(&data, "other").is_none());
    // Empty lists omit empty headings.
    let empty = json(r#"{"task":{"id":"k","title":"Ship","doneWhen":[],"reasons":[]}}"#).unwrap();
    assert_eq!(task_context(&empty, "k").unwrap(), vec!["Ship"]);
    // Invalid doneWhen / reason enum states or mismatched decision/assumption state rejected.
    for bad in [
        r#"{"task":{"id":"k","title":"Ship","doneWhen":[{"id":"d1","what":"Works","by":"bot","state":"met","how":null}],"reasons":[]}}"#,
        r#"{"task":{"id":"k","title":"Ship","doneWhen":[{"id":"d1","what":"","by":"check","state":"met","how":null}],"reasons":[]}}"#,
        r#"{"task":{"id":"k","title":"Ship","doneWhen":[],"reasons":[{"id":"r1","what":"Reuse","kind":"decision","state":"broke","why":null}]}}"#,
        r#"{"task":{"id":"k","title":"Ship","doneWhen":[],"reasons":[{"id":"r1","what":"Reuse","kind":"assumption","state":"made","why":null}]}}"#,
        r#"{"task":{"id":"k","title":"Ship","doneWhen":[{"what":"Missing id","by":"check","state":"met","how":null}],"reasons":[]}}"#,
    ] {
        assert!(task_context(&json(bad).unwrap(), "k").is_none(), "{bad}");
    }
}

#[test]
fn asks_uses_tls_connector_and_refuses_redirects_under_path_prefix() {
    let (der, tls) = crate::transport::tls_server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let tls_link = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Joined {
            base: format!("https://{addr}/studio"),
            person: "ada".into(),
        },
        key: "person-key".into(),
    };
    let server = std::thread::spawn(move || {
        let accept = || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let tcp = loop {
                match listener.accept() {
                    Ok((tcp, _)) => break tcp,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "asks did not dial TLS server (missing TlsConnector)"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            tcp.set_nonblocking(false).unwrap();
            tcp.set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            rustls::StreamOwned::new(rustls::ServerConnection::new(tls.clone()).unwrap(), tcp)
        };
        // Public list_requests uses system TLS and rejects self-signed cert after dialing.
        assert!(accept().read(&mut [0]).is_err());
        // Trusted root succeeds over HTTPS with path prefix and X-API-Key.
        let mut stream = accept();
        let sent = crate::transport::read_post(&mut stream);
        assert!(sent.starts_with("POST /studio/api/reads/list_requests "));
        assert!(sent.to_ascii_lowercase().contains("x-api-key: person-key"));
        let body = r#"{"ok":true,"data":{"items":[],"more":false}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        stream.flush().unwrap();
    });
    assert_eq!(list_requests(&tls_link, 10, None), Err(Failure::Unexpected));
    let trusted = crate::transport::client_with_root(&der);
    assert!(post_with(&trusted, &tls_link, "/api/reads/list_requests", object([])).is_ok());
    server.join().unwrap();

    // Redirect under path prefix must not follow Location or leak X-API-Key.
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let target_addr = target.local_addr().unwrap();
    let redirector = TcpListener::bind("127.0.0.1:0").unwrap();
    let redir_link = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Joined {
            base: format!("http://{}/studio", redirector.local_addr().unwrap()),
            person: "ada".into(),
        },
        key: "person-key".into(),
    };
    let handle = std::thread::spawn(move || {
        let (mut s, _) = redirector.accept().unwrap();
        let req = crate::transport::read_post(&mut s);
        assert!(req.starts_with("POST /studio/api/reads/list_requests "));
        write!(
            s,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    assert_eq!(
        list_requests(&redir_link, 10, None),
        Err(Failure::Unexpected)
    );
    handle.join().unwrap();
    assert!(matches!(
        target.accept(),
        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn embedded_material_checks_identity_and_never_displays_raw_html() {
    let raw = r#"{"parts":[{"kind":"preview","id":"p","label":"Page","title":"Demo","url":"data:text/html,%3Ch1%3EHello%3C/h1%3E"},{"kind":"image","id":"i","label":"Image","title":"Quick look","alt":"Sizes","url":"data:image/png;base64,iVBORw0KGgo="}]}"#;
    let Some(ReviewMaterial::Parts(parts)) = review_material(&json(raw).unwrap()) else {
        panic!("expected embedded preview")
    };
    assert_eq!(parts[0].page.as_deref(), Some("<h1>Hello</h1>"));
    assert!(parts[0].body.is_empty());
    assert!(parts[1].page.as_deref().unwrap().contains("<img"));
    assert_eq!(parts[1].body, "Sizes");

    // Mixed text + embedded parts preserve flags and exact targets.
    let mixed = json(
        r##"{"message":{"id":"m","threadId":"t","senderId":"a","authorName":"Ada","createdAt":"now",
        "redactedAt":null,"resolvedAt":null,"truncated":false,"type":"review",
        "payload":{"title":"Landing","reasoning":["Check layout"],"parts":[
            {"kind":"text","id":"t1","label":"Copy","title":"Note","body":"Plain copy"},
            {"kind":"preview","id":"p1","label":"Page","title":"Hero","url":"data:text/html;charset=utf-8;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg=="},
            {"kind":"image","id":"i1","label":"Shot","title":"Mobile","alt":"Hero shot","url":"data:image/png;base64,iVBORw0KGgo="}
        ],"flags":[
            {"id":"f1","part":"p1","label":"CTA","spot":{"kind":"element","selector":"#cta"},"says":"Check contrast"},
            {"id":"f2","part":"i1","label":"Logo","spot":{"kind":"region","x":0.1,"y":0.1,"w":0.2,"h":0.2},"says":"Check crop"}
        ]}}}"##,
    )
    .unwrap();
    let parsed = detail(&mixed, "t", "m").unwrap();
    assert!(parsed.has_current_review_material());
    let moved = json(&mixed.to_string().replace("#cta", "#different")).unwrap();
    assert_ne!(parsed, detail(&moved, "t", "m").unwrap());
    let Content::Review(review) = parsed.content else {
        panic!("expected review");
    };
    assert_eq!(review.flags.len(), 2);
    let ReviewMaterial::Parts(parts) = review.material else {
        panic!("expected complete review material");
    };
    assert_eq!(parts[0].page, None);
    assert_eq!(parts[0].body, "Plain copy");
    assert_eq!(parts[1].page.as_deref(), Some("<script>alert(1)</script>"));
    assert!(parts[1].body.is_empty());
    assert!(parts[2].page.as_deref().unwrap().contains("<img"));
    assert_eq!(parts[2].body, "Hero shot");

    // UTF-16 length caps, disallowed keys, non-UTF-8 charsets, and remote URLs are Unsupported.
    let long_alt = "🦀".repeat(257); // 257 chars, 514 UTF-16 code units (> 512)
    let long_preview_url = format!("data:text/html,{}", "🦀".repeat(100_000)); // > 200_000 UTF-16 units
    for bad in [
        format!(
            r#"{{"parts":[{{"kind":"image","id":"i","label":"Shot","title":"UI","alt":"{long_alt}","url":"data:image/png;base64,AA=="}}]}}"#
        ),
        format!(
            r#"{{"parts":[{{"kind":"preview","id":"p","label":"Page","title":"Hero","url":"{long_preview_url}"}}]}}"#
        ),
        r#"{"parts":[{"kind":"preview","id":"p","label":"Page","title":"Hero","alt":"no","url":"data:text/html,hi"}]}"#.into(),
        r#"{"parts":[{"kind":"preview","id":"p","label":"Page","title":"Hero","url":"data:text/html;charset=latin1,hi"}]}"#.into(),
        r#"{"parts":[{"kind":"preview","id":"p","label":"Page","title":"Hero","url":"data:text/html,hi"},{"kind":"image","id":"i","label":"Shot","title":"Remote","url":"https://example.com/a.png"}]}"#.into(),
    ] {
        assert_eq!(
            review_material(&json(&bad).unwrap()),
            Some(ReviewMaterial::Unsupported),
            "{bad}"
        );
    }
}

#[test]
fn flag_targets_must_exist_in_their_parts_and_evidence_is_key_order_independent() {
    let valid_payload = r##"{
        "title":"Release",
        "reasoning":["Check every part"],
        "parts":[
            {"kind":"preview","id":"p1","label":"Page","title":"Hero","url":"data:text/html,%3Ch1%3Ev1%3C/h1%3E"},
            {"kind":"image","id":"i1","label":"Shot","title":"Mobile","alt":"Hero","url":"data:image/png;base64,iVBORw0KGgo="},
            {"kind":"code","id":"c1","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"del","n":2,"text":"old"},{"op":"add","n":2,"text":"new"},{"op":"same","n":3,"text":"keep"}]}]}]},
            {"kind":"numbers","id":"n1","label":"KPI","title":"Q1","figures":[{"label":"Revenue","value":"$12k"},{"label":"Margin","value":"40%"}]},
            {"kind":"text","id":"t1","label":"Copy","title":"Note","body":"Hi 🦀"},
            {"kind":"items","id":"it1","label":"Batch","title":"Replies","items":[{"id":"x1","title":"One","body":"A"},{"id":"x2","title":"Two","body":"B"}]}
        ],
        "flags":[
            {"id":"f1","part":"p1","label":"CTA","spot":{"kind":"element","selector":"#cta"},"says":"Contrast"},
            {"id":"f2","part":"i1","label":"Logo","spot":{"kind":"region","x":0.1,"y":0.2,"w":0.3,"h":0.4},"says":"Crop"},
            {"id":"f3","part":"c1","label":"Old line","spot":{"kind":"line","file":"a.rs","line":2,"removed":true},"says":"Removed"},
            {"id":"f4","part":"c1","label":"New line","spot":{"kind":"line","file":"a.rs","line":2,"removed":false},"says":"Added"},
            {"id":"f5","part":"n1","label":"Rev","spot":{"kind":"figure","label":"Revenue"},"says":"Verify"},
            {"id":"f6","part":"t1","label":"Emoji","spot":{"kind":"range","start":0,"end":5},"says":"Tone"},
            {"id":"f7","part":"it1","label":"Item","spot":{"kind":"item","item":"x1"},"says":"Check"}
        ]
    }"##;
    let wrap = |payload: &str| {
        json(&format!(
            r#"{{"message":{{"id":"m","threadId":"t","senderId":"a","authorName":"Ada","createdAt":"now","redactedAt":null,"resolvedAt":null,"truncated":false,"type":"review","payload":{payload}}}}}"#
        ))
        .unwrap()
    };

    let parsed = detail(&wrap(valid_payload), "t", "m").unwrap();
    assert!(parsed.has_current_review_material());

    // Reordered keys and explicit null optional fields represent the exact same evidence.
    let reordered_payload = r##"{
        "stage":null,
        "flags":[
            {"says":"Contrast","spot":{"selector":"#cta","kind":"element"},"label":"CTA","part":"p1","id":"f1"},
            {"says":"Crop","spot":{"h":0.4,"w":0.3,"y":0.2,"x":0.1,"kind":"region"},"label":"Logo","part":"i1","id":"f2"},
            {"says":"Removed","spot":{"removed":true,"line":2,"file":"a.rs","kind":"line"},"label":"Old line","part":"c1","id":"f3"},
            {"says":"Added","spot":{"removed":false,"line":2,"file":"a.rs","kind":"line"},"label":"New line","part":"c1","id":"f4"},
            {"says":"Verify","spot":{"label":"Revenue","kind":"figure"},"label":"Rev","part":"n1","id":"f5"},
            {"says":"Tone","spot":{"end":5,"start":0,"kind":"range"},"label":"Emoji","part":"t1","id":"f6"},
            {"says":"Check","spot":{"item":"x1","kind":"item"},"label":"Item","part":"it1","id":"f7"}
        ],
        "reasoning":["Check every part"],
        "parts":[
            {"url":"data:text/html,%3Ch1%3Ev1%3C/h1%3E","title":"Hero","label":"Page","id":"p1","kind":"preview"},
            {"url":"data:image/png;base64,iVBORw0KGgo=","alt":"Hero","title":"Mobile","label":"Shot","id":"i1","kind":"image"},
            {"files":[{"hunks":[{"lines":[{"text":"old","n":2,"op":"del"},{"text":"new","n":2,"op":"add"},{"text":"keep","n":3,"op":"same"}]}],"path":"a.rs"}],"title":"Fix","label":"Diff","id":"c1","kind":"code"},
            {"figures":[{"value":"$12k","label":"Revenue"},{"value":"40%","label":"Margin"}],"title":"Q1","label":"KPI","id":"n1","kind":"numbers"},
            {"body":"Hi 🦀","title":"Note","label":"Copy","id":"t1","kind":"text"},
            {"items":[{"body":"A","title":"One","id":"x1"},{"body":"B","title":"Two","id":"x2"}],"title":"Replies","label":"Batch","id":"it1","kind":"items"}
        ],
        "title":"Release"
    }"##;
    assert_eq!(parsed, detail(&wrap(reordered_payload), "t", "m").unwrap());

    // Any real target change changes evidence identity even when display lines stay identical.
    for changed in [
        valid_payload.replace(r#""line":2,"removed":false"#, r#""line":3,"removed":false"#),
        valid_payload.replace(r#""line":2,"removed":false"#, r#""line":2,"removed":true"#),
        valid_payload.replace(
            r#"{"kind":"figure","label":"Revenue"}"#,
            r#"{"kind":"figure","label":"Margin"}"#,
        ),
        valid_payload.replace(r#""start":0,"end":5"#, r#""start":1,"end":5"#),
        valid_payload.replace(r#""item":"x1""#, r#""item":"x2""#),
        valid_payload.replace(r#""x":0.1"#, r#""x":0.2"#),
        valid_payload.replace(r##""selector":"#cta""##, r##""selector":"#hero""##),
    ] {
        let other = detail(&wrap(&changed), "t", "m").unwrap();
        assert!(other.has_current_review_material(), "{changed}");
        assert_ne!(parsed, other, "{changed}");
    }

    // Invalid flag targets must be refused as Unsupported.
    let long_selector = "a".repeat(513);
    for bad in [
        // Missing code file
        r#"{"parts":[{"kind":"code","id":"c","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"x"}]}]}]}],"flags":[{"id":"f","part":"c","label":"L","spot":{"kind":"line","file":"missing.rs","line":1},"says":"S"}]}"#.into(),
        // Missing code line number
        r#"{"parts":[{"kind":"code","id":"c","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"x"}]}]}]}],"flags":[{"id":"f","part":"c","label":"L","spot":{"kind":"line","file":"a.rs","line":99},"says":"S"}]}"#.into(),
        // removed:true on an added line
        r#"{"parts":[{"kind":"code","id":"c","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"x"}]}]}]}],"flags":[{"id":"f","part":"c","label":"L","spot":{"kind":"line","file":"a.rs","line":1,"removed":true},"says":"S"}]}"#.into(),
        // removed omitted/false on a deleted-only line
        r#"{"parts":[{"kind":"code","id":"c","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"del","n":1,"text":"x"}]}]}]}],"flags":[{"id":"f","part":"c","label":"L","spot":{"kind":"line","file":"a.rs","line":1},"says":"S"}]}"#.into(),
        // Missing figure label
        r#"{"parts":[{"kind":"numbers","id":"n","label":"KPI","title":"Q1","figures":[{"label":"Revenue","value":"$12k"}]}],"flags":[{"id":"f","part":"n","label":"L","spot":{"kind":"figure","label":"Missing"},"says":"S"}]}"#.into(),
        // Text range past UTF-16 length ("Hi 🦀" is 5 UTF-16 code units)
        r#"{"parts":[{"kind":"text","id":"t","label":"Copy","title":"Note","body":"Hi 🦀"}],"flags":[{"id":"f","part":"t","label":"L","spot":{"kind":"range","start":0,"end":6},"says":"S"}]}"#.into(),
        // Missing item id
        r#"{"parts":[{"kind":"items","id":"i","label":"Batch","title":"Replies","items":[{"id":"x1","title":"One","body":"A"}]}],"flags":[{"id":"f","part":"i","label":"L","spot":{"kind":"item","item":"missing"},"says":"S"}]}"#.into(),
        // Selector over 512 UTF-16 code units
        format!(
            r#"{{"parts":[{{"kind":"preview","id":"p","label":"Page","title":"Hero","url":"data:text/html,hi"}}],"flags":[{{"id":"f","part":"p","label":"L","spot":{{"kind":"element","selector":"{long_selector}"}},"says":"S"}}]}}"#
        ),
    ] {
        assert_eq!(
            review_material(&json(&bad).unwrap()),
            Some(ReviewMaterial::Unsupported),
            "{bad}"
        );
    }
}
