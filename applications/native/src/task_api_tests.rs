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
