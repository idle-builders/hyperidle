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
    let ReviewMaterial::Text(parts) = &review.material else {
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
    let current = json(r#"{"task":{"id":"k","state":"review","reviewMessageId":"m"}}"#).unwrap();
    review.task_round = task_round(&current, "k").unwrap();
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
        port: dead_port,
        key: "k".into(),
    };
    assert_eq!(read_message(&dead, "t", "m"), Err(Failure::Unexpected));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        port: listener.local_addr().unwrap().port(),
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
