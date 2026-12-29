use super::*;
use crate::local::Endpoint;
use crate::work::tests::{read_http, serve};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);

/// A real server whose test answers each request when it likes. Dropping one unanswered
/// closes its connection.
struct Server {
    link: Connection,
    requests: Receiver<(String, String, TcpStream)>,
}

impl Server {
    fn new() -> Self {
        Self::with("b", "person-key")
    }

    fn with(boot: &str, key: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send, requests) = mpsc::channel();
        serve(listener, move |mut socket| {
            socket.set_read_timeout(Some(LIMIT)).unwrap();
            let request = read_http(&mut socket);
            let (head, body) = request.split_once("\r\n\r\n").unwrap();
            let _ = send.send((head.to_owned(), body.to_owned(), socket));
        });
        let link = Connection {
            workspace: "w".into(),
            boot: boot.into(),
            endpoint: Endpoint::Local(port),
            key: key.into(),
        };
        Self { link, requests }
    }

    fn next(&self) -> (String, String, TcpStream) {
        self.requests.recv_timeout(LIMIT).expect("a request")
    }
}

fn reply(mut to: TcpStream, status: &str, body: &str) {
    write!(
        to,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

struct Window {
    wake: Waker,
    woken: Receiver<()>,
}

impl Window {
    fn new() -> Self {
        let (send, woken) = mpsc::channel();
        let wake: Waker = Arc::new(move || {
            let _ = send.send(());
        });
        Self { wake, woken }
    }

    fn load(&self, server: &Server) -> Load {
        Load::new(
            &server.link,
            "search_tasks",
            "{}",
            &["tasks"],
            self.wake.clone(),
        )
    }

    /// Waits to be woken, then takes the answer.
    fn answer(&self, load: &mut Load) {
        self.woken.recv_timeout(LIMIT).expect("woken");
        assert!(load.poll());
    }

    /// Waits until only this window and `loaders` still hold the waker: the reads have ended.
    fn ended(&self, loaders: usize) {
        let until = Instant::now() + LIMIT;
        while Arc::strong_count(&self.wake) > 1 + loaders {
            assert!(Instant::now() < until, "a read did not end");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn data(load: &Load) -> Option<String> {
    load.data().map(Value::to_string)
}

const ONE: &str = r#"{"ok":true,"data":[1]}"#;
const TWO: &str = r#"{"ok":true,"data":[2]}"#;

fn loaded(server: &Server, window: &Window) -> Load {
    let mut load = window.load(server);
    reply(server.next().2, "200 OK", ONE);
    window.answer(&mut load);
    load
}

#[test]
fn a_read_asks_the_action_with_the_persons_key_and_json_input() {
    let (server, window) = (Server::new(), Window::new());
    let id = "thr-42";
    let mut load = Load::new(
        &server.link,
        "open_thread",
        format!(r#"{{"id":"{id}"}}"#),
        &[&format!("thread:{id}")],
        window.wake.clone(),
    );
    let (head, body, socket) = server.next();
    assert!(head.starts_with("POST /api/actions/open_thread "), "{head}");
    assert_eq!(
        crate::transport::header(&head, "x-api-key"),
        Some("person-key")
    );
    assert_eq!(
        crate::transport::header(&head, "content-type"),
        Some("application/json")
    );
    assert_eq!(body, r#"{"id":"thr-42"}"#);
    assert!(!load.poll());
    reply(socket, "200 OK", ONE);
    window.answer(&mut load);
    assert_eq!(data(&load).as_deref(), Some("[1]"));
}

#[test]
fn every_refusal_shape_keeps_data_and_gives_the_same_words_as_the_old_app() {
    let (server, window) = (Server::new(), Window::new());
    let mut load = loaded(&server, &window);
    for (status, body, expected) in [
        (
            "422 Unprocessable Entity",
            r#"{"ok":false,"problems":[{"code":"a","message":"First."},{"code":"b","message":"Second."}]}"#,
            "First.",
        ),
        (
            "422 Unprocessable Entity",
            r#"{"ok":false,"problems":[]}"#,
            "The server did not answer.",
        ),
        (
            "401 Unauthorized",
            r#"{"error":"Missing or invalid API key","code":"UNAUTHORIZED"}"#,
            "Missing or invalid API key",
        ),
        ("500 Internal Server Error", "{}", "Internal Server Error"),
    ] {
        load.reload();
        reply(server.next().2, status, body);
        window.answer(&mut load);
        assert_eq!(load.problem(), Some(expected));
        assert_eq!(data(&load).as_deref(), Some("[1]"));
    }
    load.reload();
    reply(server.next().2, "200 OK", TWO);
    window.answer(&mut load);
    assert_eq!(load.problem(), None);
    assert_eq!(data(&load).as_deref(), Some("[2]"));
}

#[test]
fn html_empty_body_and_no_connection_leave_everything_as_it_was() {
    let (server, window) = (Server::new(), Window::new());
    let mut load = loaded(&server, &window);
    for reply_body in [
        Some(("502 Bad Gateway", "<html><body>Bad Gateway</body></html>")),
        Some(("500 Internal Server Error", "")),
        None,
    ] {
        load.reload();
        let socket = server.next().2;
        if let Some((status, body)) = reply_body {
            reply(socket, status, body);
        } else {
            drop(socket);
        }
        window.ended(1);
        assert!(!load.poll());
        assert_eq!(data(&load).as_deref(), Some("[1]"));
        assert_eq!(load.problem(), None);
    }

    // Connection refused on a closed port also leaves everything unchanged.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = closed.local_addr().unwrap().port();
    drop(closed);
    let mut dead = Load::new(
        &Connection {
            endpoint: Endpoint::Local(dead_port),
            ..server.link.clone()
        },
        "search_tasks",
        "{}",
        &["tasks"],
        window.wake.clone(),
    );
    window.ended(2);
    assert!(!dead.poll());
    assert_eq!(dead.data(), None);
    assert_eq!(dead.problem(), None);
}

#[test]
fn reconnecting_keeps_data_reads_from_the_new_server_and_ignores_the_old_one() {
    let (first, second, window) = (Server::new(), Server::with("b2", "new-key"), Window::new());
    let mut load = loaded(&first, &window);

    // Same link does nothing.
    load.reconnect(&first.link);
    assert!(first.requests.try_recv().is_err());

    // Start a read on the old server, then switch to the restarted workspace.
    load.reload();
    let old_socket = first.next().2;
    load.reconnect(&second.link);
    assert_eq!(data(&load).as_deref(), Some("[1]"));

    let (head, body, new_socket) = second.next();
    assert!(
        head.starts_with("POST /api/actions/search_tasks "),
        "{head}"
    );
    assert_eq!(
        crate::transport::header(&head, "x-api-key"),
        Some("new-key")
    );
    assert_eq!(body, "{}");
    reply(new_socket, "200 OK", TWO);
    window.answer(&mut load);
    assert_eq!(data(&load).as_deref(), Some("[2]"));

    // Late answer from the old server is discarded.
    reply(old_socket, "200 OK", ONE);
    window.ended(1);
    assert!(!load.poll());
    assert_eq!(data(&load).as_deref(), Some("[2]"));
}

#[test]
fn an_older_answer_never_lands_after_a_newer_one() {
    let (server, window) = (Server::new(), Window::new());
    let mut load = window.load(&server);
    let older = server.next().2;
    load.reload();
    reply(server.next().2, "200 OK", TWO);
    window.answer(&mut load);
    reply(older, "200 OK", ONE);
    window.ended(1);
    assert!(!load.poll());
    assert_eq!(data(&load).as_deref(), Some("[2]"));
}

#[test]
fn reads_run_side_by_side_and_only_their_topics_reload_them() {
    let (server, window) = (Server::new(), Window::new());
    let mut first = window.load(&server);
    let mut second = window.load(&server);
    // Both are asked before either is answered.
    let (a, b) = (server.next().2, server.next().2);
    reply(a, "200 OK", ONE);
    reply(b, "200 OK", ONE);
    window.ended(2);
    assert!(first.poll() && second.poll());
    first.changed("documents");
    first.changed("tasks");
    assert!(!first.poll());
    reply(server.next().2, "200 OK", TWO);
    window.ended(2);
    assert!(first.poll());
    assert_eq!(data(&first).as_deref(), Some("[2]"));
    assert!(server.requests.try_recv().is_err());
}

#[test]
fn changes_during_a_read_make_one_more_read_after_it_even_a_failed_one() {
    let (server, window) = (Server::new(), Window::new());
    let mut load = window.load(&server);
    for (answer, left) in [(Some(ONE), "[1]"), (None, "[1]")] {
        let running = server.next().2;
        load.changed("tasks");
        load.changed("tasks");
        assert!(!load.poll(), "nothing has answered");
        assert!(server.requests.try_recv().is_err(), "a second read");
        match answer {
            Some(body) => reply(running, "200 OK", body),
            None => drop(running),
        }
        window.woken.recv_timeout(LIMIT).expect("woken");
        assert_eq!(load.poll(), answer.is_some());
        assert_eq!(data(&load).as_deref(), Some(left));
        assert!(load.pending());
    }
    reply(server.next().2, "200 OK", TWO);
    window.answer(&mut load);
    assert_eq!(data(&load).as_deref(), Some("[2]"));
    assert!(!load.pending());
}

#[test]
fn a_dropped_loader_takes_no_late_answer() {
    let (server, window) = (Server::new(), Window::new());
    let load = window.load(&server);
    let socket = server.next().2;
    drop(load);
    reply(socket, "200 OK", ONE);
    window.ended(0);
    assert!(window.woken.try_recv().is_err());
}
