use super::*;

#[test]
fn create_sends_once_and_marks_lost_reply_unknown() {
    use std::{io::Read, net::TcpListener, thread};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "workspace".into(),
        boot: "boot".into(),
        port: listener.local_addr().unwrap().port(),
        key: "test-key".into(),
    };
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut data = String::new();
        let mut byte = [0];
        while !data.ends_with("\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            data.push(char::from(byte[0]));
        }
        assert!(data.starts_with("POST /api/actions/edit_task "));
        assert!(data.contains("X-API-Key: test-key\r\n"));
        let size = data
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("Content-Length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; size];
        socket.read_exact(&mut body).unwrap();
        let body = json(std::str::from_utf8(&body).unwrap()).unwrap();
        assert_eq!(field(&body, "threadId"), Some("thread"));
        assert_eq!(field(&body, "state"), Some("accepted"));
        assert_eq!(field(&body, "program"), Some("codex"));
        assert_eq!(field(&body, "description"), Some("Write email"));
        assert_eq!(body.get("startRun").and_then(Value::as_bool), Some(true));
        let line = &body.get("doneWhen").unwrap().as_array().unwrap()[0];
        assert_eq!(field(line, "what"), Some("Names billing day"));
        drop(socket);
        listener.set_nonblocking(true).unwrap();
        (listener,)
    });
    let result = create(
        &link,
        NewTask {
            thread_id: "thread",
            team_id: "team",
            program: Program::Codex,
            title: "Trial",
            brief: "Write email",
            criterion: "Names billing day",
        },
    );
    let (listener,) = server.join().unwrap();
    assert_eq!(result, Err(Failure::Unknown));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn runner_is_the_source_of_program_readiness() {
    let profile = std::path::Path::new("/tmp").join(crate::draft::new_key().unwrap());
    std::fs::create_dir_all(profile.join("runner")).unwrap();
    let socket =
        std::os::unix::net::UnixListener::bind(profile.join("runner/runner.sock")).unwrap();
    let server = std::thread::spawn(move || {
        use std::io::Write;
        let (mut client, _) = socket.accept().unwrap();
        client
            .write_all(br#"{"codex":"unauthenticated","claude":"ready"}"#)
            .unwrap();
    });
    let (programs, notice) = local_programs(&profile);
    assert_eq!(programs, vec![Program::Claude]);
    assert!(notice.unwrap().contains("codex login"));
    server.join().unwrap();
    std::fs::remove_dir_all(profile).unwrap();
}

#[test]
fn unauthorized_response_is_unavailable_not_field_rejection() {
    use std::{io::Write, net::TcpListener, thread};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        port: listener.local_addr().unwrap().port(),
        key: "k".into(),
    };
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = s.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    });
    assert_eq!(list(&link, "t"), Err(Failure::Unavailable));
    server.join().unwrap();
}

#[test]
fn document_summary_decodes_real_shape_bounds_markdown_and_withholds_html() {
    let real = json(
        r#"{
            "id":"2b436e12-4b7f-4023-9054-35dacdd563bc",
            "scopeKind":"team",
            "scopeId":"team-7111fa87-0d1d-4a61-9c09-b3006ec972e3",
            "title":"Trial wording",
            "body":"No other message content",
            "format":"markdown",
            "status":"proposed",
            "version":1,
            "slot":"ordinary",
            "parentKind":"thread",
            "parentId":"fa8e6a06-034f-485b-b5a0-9c6f7052161d",
            "position":0,
            "confidence":null,
            "meta":null,
            "readCount":0,
            "lastReadAt":null,
            "sessionUseCount":0,
            "lastUsedAt":null,
            "updatedBy":"20c0b9ec-457b-4965-93fc-ce57b78a2a22",
            "createdAt":"2026-12-23T10:31:36.071Z",
            "updatedAt":"2026-12-23T10:31:36.071Z",
            "discipline":null,
            "icon":null,
            "as":"artifact"
        }"#,
    )
    .unwrap();
    let thread_id = "fa8e6a06-034f-485b-b5a0-9c6f7052161d";
    let summary = document(&real, thread_id, false).unwrap();
    assert_eq!(summary.id, "2b436e12-4b7f-4023-9054-35dacdd563bc");
    assert_eq!(summary.title, "Trial wording");
    assert_eq!(summary.format, "markdown");
    assert_eq!(summary.status, "proposed");
    assert_eq!(summary.body, None);
    assert!(!summary.truncated);

    let inspected = document(&real, thread_id, true).unwrap();
    assert_eq!(inspected.body.as_deref(), Some("No other message content"));
    assert!(!inspected.truncated);

    // Scope and schema checks reject non-thread, wrong-thread, non-artifact, or malformed rows.
    assert_eq!(document(&real, "other-thread", true), None);
    for invalid in [
        r#"{"id":"d","title":"T","parentKind":"document","parentId":"t","format":"markdown","body":"x","status":"proposed","as":"document"}"#,
        r#"{"id":"d","title":"T","parentKind":"task","parentId":"t","format":"markdown","body":"x","status":"proposed","as":"artifact"}"#,
        r#"{"id":"d","title":"T","parentKind":null,"parentId":null,"format":"markdown","body":"x","status":"proposed","as":"document"}"#,
        r#"{"id":"d","title":"T","parentKind":"thread","parentId":"t","format":"markdown","body":"x","status":"proposed","as":"document"}"#,
        r#"{"id":"","title":"T","parentKind":"thread","parentId":"t","format":"markdown","body":"x","status":"proposed","as":"artifact"}"#,
        r#"{"id":"d","title":" ","parentKind":"thread","parentId":"t","format":"markdown","body":"x","status":"proposed","as":"artifact"}"#,
        r#"{"id":"d","title":"T","parentKind":"thread","parentId":"t","format":"markdown","body":"x","status":"unknown","as":"artifact"}"#,
    ] {
        assert_eq!(
            document(&json(invalid).unwrap(), "t", true),
            None,
            "{invalid}"
        );
    }

    // Raw HTML and unknown formats never expose body content.
    let html = json(
        r#"{"id":"doc","title":"Page","parentKind":"thread","parentId":"thread","format":"html","body":"<script>secret</script>","status":"proposed","as":"artifact"}"#,
    )
    .unwrap();
    let html_doc = document(&html, "thread", true).unwrap();
    assert_eq!(html_doc.body, None);
    assert!(!html_doc.truncated);

    // Oversized markdown bodies are bounded on a UTF-8 char boundary.
    let big = "é".repeat(MAX_DOCUMENT_BODY_CHARS + 5);
    let oversized = json(&format!(
        r#"{{"id":"big","title":"Big","parentKind":"thread","parentId":"thread","format":"markdown","body":"{big}","status":"active","as":"artifact"}}"#
    ))
    .unwrap();
    let bounded = document(&oversized, "thread", true).unwrap();
    assert!(bounded.truncated);
    assert_eq!(
        bounded.body.as_deref().unwrap().chars().count(),
        MAX_DOCUMENT_BODY_CHARS
    );
}

#[test]
fn document_search_is_authenticated_thread_scoped_and_bounded() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn run_once(
        status: &'static str,
        response_body: String,
        selected: Option<&str>,
    ) -> Result<Vec<Document>, Failure> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = Connection {
            workspace: "w".into(),
            boot: "b".into(),
            port: listener.local_addr().unwrap().port(),
            key: "test-key".into(),
        };
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = String::new();
            let mut byte = [0];
            while !header.ends_with("\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                header.push(char::from(byte[0]));
            }
            assert!(header.starts_with("POST /api/actions/search_documents "));
            assert!(header.contains("X-API-Key: test-key\r\n"));
            let size = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("Content-Length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            let mut body = vec![0; size];
            socket.read_exact(&mut body).unwrap();
            assert_eq!(
                json(std::str::from_utf8(&body).unwrap()),
                json(r#"{"parent":{"kind":"thread","id":"thread"},"limit":20}"#)
            );
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            )
            .unwrap();
        });
        let result = documents(&link, "thread", selected);
        server.join().unwrap();
        result
    }

    // Blank thread fails locally before any network request.
    let unused_link = Connection {
        workspace: "w".into(),
        boot: "b".into(),
        port: 1,
        key: "test-key".into(),
    };
    assert_eq!(
        documents(&unused_link, "   ", None),
        Err(Failure::InvalidInput)
    );

    // Normal authenticated response returns only the inspected markdown body.
    let ok_body = r#"{"ok":true,"data":[{"id":"doc","title":"Note","parentKind":"thread","parentId":"thread","format":"markdown","body":"Visible","status":"proposed","as":"artifact"},{"id":"app","title":"App","parentKind":"thread","parentId":"thread","format":"html","body":"<html>secret</html>","status":"active","as":"artifact"}]}"#;
    let result = run_once("200 OK", ok_body.into(), Some("doc")).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].body.as_deref(), Some("Visible"));
    assert_eq!(result[1].body, None);

    // Auth failures map to Unavailable.
    assert_eq!(
        run_once("401 Unauthorized", String::new(), None),
        Err(Failure::Unavailable)
    );
    assert_eq!(
        run_once("403 Forbidden", String::new(), None),
        Err(Failure::Unavailable)
    );

    // Exceeding the 20-row bound is rejected.
    let too_many = (0..=DOCUMENT_LIMIT)
        .map(|i| {
            format!(
                r#"{{"id":"d{i}","title":"Doc {i}","parentKind":"thread","parentId":"thread","format":"markdown","body":"b","status":"proposed","as":"artifact"}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(
        run_once(
            "200 OK",
            format!(r#"{{"ok":true,"data":[{too_many}]}}"#),
            None
        ),
        Err(Failure::InvalidResponse)
    );

    // Duplicate IDs and out-of-scope rows are rejected.
    let duplicate = r#"{"ok":true,"data":[{"id":"dup","title":"A","parentKind":"thread","parentId":"thread","format":"markdown","body":"1","status":"proposed","as":"artifact"},{"id":"dup","title":"B","parentKind":"thread","parentId":"thread","format":"markdown","body":"2","status":"proposed","as":"artifact"}]}"#;
    assert_eq!(
        run_once("200 OK", duplicate.into(), Some("dup")),
        Err(Failure::InvalidResponse)
    );
    let leaked = r#"{"ok":true,"data":[{"id":"other","title":"Secret","parentKind":"thread","parentId":"other-thread","format":"markdown","body":"x","status":"proposed","as":"artifact"}]}"#;
    assert_eq!(
        run_once("200 OK", leaked.into(), None),
        Err(Failure::InvalidResponse)
    );
}
