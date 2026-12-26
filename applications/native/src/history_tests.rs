use super::*;

fn serve_action<R>(
    action: &'static str,
    expected_body: &'static str,
    reply: Option<(&'static str, &str)>,
    run: impl FnOnce(&Connection) -> R,
) -> R {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    let reply = reply.map(|(s, b)| (s, b.to_owned()));
    let reply_sent = reply.is_some();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Local(listener.local_addr().unwrap().port()),
        key: "test-key".into(),
    };
    let server = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (mut hdr, mut byte) = (String::new(), [0]);
        while !hdr.ends_with("\r\n\r\n") {
            sock.read_exact(&mut byte).unwrap();
            hdr.push(char::from(byte[0]));
        }
        assert!(hdr.starts_with(&format!("POST /api/actions/{action} ")));
        assert!(hdr.contains("X-API-Key: test-key\r\n"));
        let len: usize = hdr
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("Content-Length")
                    .then(|| v.trim().parse().unwrap())
            })
            .unwrap();
        let mut body = vec![0; len];
        sock.read_exact(&mut body).unwrap();
        assert_eq!(
            json(std::str::from_utf8(&body).unwrap()),
            json(expected_body)
        );
        if let Some((status, resp)) = reply {
            let _ = write!(
                sock,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                resp.len()
            );
        }
        drop(sock);
        listener.set_nonblocking(true).unwrap();
        listener
    });
    let result = run(&link);
    let listener = server.join().unwrap();
    // Only a lost reply is asked for again.
    assert_eq!(listener.accept().is_err(), reply_sent);
    result
}

#[test]
fn history_search_enforces_its_task_bounds_and_auth() {
    let unused = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Local(1),
        key: "k".into(),
    };
    assert_eq!(load(&unused, " "), Err(Failure::InvalidInput));
    let rows = serve_action("search_sessions", r#"{"taskId":"task","limit":40}"#, Some(("200 OK", r#"{"ok":true,"data":[{"id":"s1","taskId":"task","threadId":"thread","state":"ended","outcome":"failed","failureReason":"Timed out"}]}"#)), |l| load(l, "task")).unwrap();
    assert_eq!(
        (
            rows.len(),
            rows[0].outcome.as_deref(),
            rows[0].failure_reason.as_deref()
        ),
        (1, Some("failed"), Some("Timed out"))
    );

    let over = (0..=LIMIT)
        .map(|i| {
            format!(r#"{{"id":"s{i}","taskId":"task","state":"ended","outcome":"completed"}}"#)
        })
        .collect::<Vec<_>>()
        .join(",");
    for bad in [
        r#"{"ok":true,"data":[{"id":"s","taskId":"other","state":"running"}]}"#.into(),
        r#"{"ok":true,"data":[{"id":" ","taskId":"task","state":"running"}]}"#.into(),
        r#"{"ok":true,"data":[{"id":"s","taskId":"task","state":"ended","outcome":"bogus"}]}"#.into(),
        r#"{"ok":true,"data":[{"id":"dup","taskId":"task","state":"running"},{"id":"dup","taskId":"task","state":"ended"}]}"#.into(),
        format!(r#"{{"ok":true,"data":[{over}]}}"#),
    ] {
        assert_eq!(serve_action("search_sessions", r#"{"taskId":"task","limit":40}"#, Some(("200 OK", &bad)), |l| load(l, "task")), Err(Failure::InvalidResponse), "{bad}");
    }
    assert_eq!(
        serve_action(
            "search_sessions",
            r#"{"taskId":"task","limit":40}"#,
            Some(("401 Unauthorized", "")),
            |l| load(l, "task")
        ),
        Err(Failure::Unavailable)
    );
}

#[test]
fn stop_uses_the_authenticated_wire_contract_once() {
    let unused = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: crate::local::Endpoint::Local(1),
        key: "k".into(),
    };
    assert_eq!(stop(&unused, " "), Err(Failure::InvalidInput));
    for (reply, want) in [
        (Some(("200 OK", r#"{"ok":true,"data":null}"#)), Ok(())),
        (
            Some(("200 OK", r#"{"ok":true,"data":{}}"#)),
            Err(Failure::Unknown),
        ),
        (None, Err(Failure::Unknown)),
        (
            Some((
                "422 Unprocessable Entity",
                r#"{"ok":false,"problems":[{"code":"forbidden","message":"No"}]}"#,
            )),
            Err(Failure::Rejected),
        ),
        (Some(("401 Unauthorized", "")), Err(Failure::Unavailable)),
    ] {
        assert_eq!(
            serve_action("stop_session", r#"{"id":"sess-1"}"#, reply, |l| {
                stop(l, "sess-1")
            }),
            want
        );
    }
}

#[test]
fn history_uses_the_tls_connector_and_refuses_redirects_under_a_path_prefix() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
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
                            "did not dial the TLS server (missing TlsConnector)"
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
        // Public load() uses system TLS and rejects self-signed cert after dialing.
        assert!(accept().read(&mut [0]).is_err());
        // Trusted root succeeds over HTTPS with path prefix and X-API-Key.
        let mut stream = accept();
        let sent = crate::transport::read_post(&mut stream);
        assert!(sent.starts_with("POST /studio/api/actions/search_sessions "));
        assert!(sent.to_ascii_lowercase().contains("x-api-key: person-key"));
        let body = r#"{"ok":true,"data":[]}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        stream.flush().unwrap();
    });
    assert_eq!(load(&tls_link, "task"), Err(Failure::Unavailable));
    let trusted = crate::transport::client_with_root(&der);
    assert_eq!(load_with(&trusted, &tls_link, "task"), Ok(vec![]));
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
        assert!(req.starts_with("POST /studio/api/actions/search_sessions "));
        write!(
            s,
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    assert_eq!(load(&redir_link, "task"), Err(Failure::Unavailable));
    handle.join().unwrap();
    assert!(matches!(
        target.accept(),
        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
    ));
}
