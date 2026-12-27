use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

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
    let question_ok = r#"{"ok":true,"data":{"message":{"id":"m","threadId":"t","senderId":"a","authorName":"Ada","createdAt":"now","redactedAt":null,"resolvedAt":null,"truncated":false,"type":"questionnaire","payload":{"title":"T","question":"Q","options":["A"]}}}}"#;
    let responses: [(&str, u16, &str); 7] = [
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
        ("/api/reads/read_message", 200, question_ok),
    ];
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            for (path, status, body) in responses {
                serve(&listener, path, status, body);
            }
        });
        for _ in 0..4 {
            assert_eq!(read_message(&link, "t", "m"), Err(Failure::Unexpected));
        }
        assert_eq!(read_message(&link, "t", "m"), Err(Failure::Unavailable));
        assert_eq!(read_message(&link, "t", "m"), Err(Failure::TooLarge));
        assert!(matches!(
            read_message(&link, "t", "m").unwrap().content,
            Content::Questionnaire { .. }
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
