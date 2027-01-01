use super::*;
use crate::local::Endpoint;
use crate::work::tests::serve;
use hyperidle_http::{request_head, websocket::Reader};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

/// The server's side of a socket, for a test that waits.
struct Peer<S = TcpStream> {
    stream: S,
    /// The path and query the client asked for.
    target: String,
    key: Vec<u8>,
    reader: Reader,
    input: Vec<u8>,
}

impl<S: Read + Write> Peer<S> {
    fn accept(mut stream: S) -> Option<Self> {
        let mut input = Vec::new();
        let (head, length) = loop {
            if let Some(found) = request_head(&input).ok()? {
                break found;
            }
            let mut piece = [0; 1024];
            let length = stream.read(&mut piece).ok().filter(|n| *n > 0)?;
            input.extend_from_slice(&piece[..length]);
        };
        stream
            .write_all(websocket::answer(&head)?.as_bytes())
            .ok()?;
        input.drain(..length);
        Some(Self {
            stream,
            key: head.headers.get("x-api-key").unwrap_or_default().to_vec(),
            target: head.target,
            reader: Reader::new(true),
            input,
        })
    }

    fn read(&mut self) -> io::Result<Message> {
        loop {
            let (used, message) = self.reader.read(&self.input).map_err(io::Error::other)?;
            self.input.drain(..used);
            if let Some(message) = message {
                return Ok(message);
            }
            if used == 0 {
                let mut piece = [0; 16 * 1024];
                let length = self.stream.read(&mut piece)?;
                if length == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.input.extend_from_slice(&piece[..length]);
            }
        }
    }

    fn send(&mut self, message: Message) -> io::Result<()> {
        let mut frame = Vec::new();
        websocket::write(&mut frame, &message, None);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }
}

/// A real server: it accepts the socket, or refuses it with the next status of `refusals`.
struct Server {
    link: Connection,
    peers: Receiver<Peer>,
    refusals: Arc<Mutex<Vec<u16>>>,
    asked: Arc<AtomicUsize>,
}

fn server() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "studio".into(),
        boot: "b".into(),
        endpoint: Endpoint::Local(listener.local_addr().unwrap().port()),
        key: "key".into(),
    };
    let (out, peers) = mpsc::channel();
    let refusals = Arc::new(Mutex::new(Vec::<u16>::new()));
    let asked = Arc::new(AtomicUsize::new(0));
    let (answers, count) = (refusals.clone(), asked.clone());
    serve(listener, move |mut stream| {
        count.fetch_add(1, Ordering::SeqCst);
        let refusal = {
            let mut answers = answers.lock().unwrap();
            (!answers.is_empty()).then(|| answers.remove(0))
        };
        if let Some(status) = refusal {
            crate::people::tests::read_http_request(&mut stream);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        } else if let Some(ws) = Peer::accept(stream) {
            let _ = out.send(ws);
        }
    });
    Server {
        link,
        peers,
        refusals,
        asked,
    }
}

impl Server {
    fn who(&self) -> Who {
        Some((self.link.clone(), "ada".into()))
    }
    fn peer(&self) -> Peer {
        let peer = self.peers.recv_timeout(Duration::from_secs(3)).unwrap();
        peer.stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        peer
    }
}

fn topics(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn heard(peer: &mut Peer) -> String {
    match peer.read().unwrap() {
        Message::Text(text) => text,
        other => panic!("not text: {other:?}"),
    }
}

/// One wait of the socket, given up soon when nothing arrives.
fn tick(socket: &mut Socket, now: Instant) -> Vec<Event> {
    let mut events = Vec::new();
    let soon = async { sleep(Duration::from_millis(50)).await };
    socket.tick(|| now, soon, &mut |_, e| events.push(e));
    events
}

/// Ticks until something is said.
fn told(socket: &mut Socket, now: Instant) -> Vec<Event> {
    for _ in 0..60 {
        let events = tick(socket, now);
        if !events.is_empty() {
            return events;
        }
    }
    panic!("nothing was said");
}

/// Answers the subscriptions of one connection.
fn answer(peer: &mut Peer, names: &[&str]) {
    for name in names {
        assert_eq!(heard(peer), sub("subscribe", name));
        peer.send(Message::Text(sub("subscribed", name))).unwrap();
    }
}

fn listening(server: &Server, names: &[&str]) -> Socket {
    let mut socket = Socket::default();
    let mut noop = |_, _| {};
    socket.apply(Order::Who(1, server.who()), &mut noop);
    socket.apply(Order::Topics(topics(names)), &mut noop);
    socket
}

fn sub(kind: &str, topic: &str) -> String {
    format!(r#"{{"topic":"{topic}","type":"{kind}"}}"#)
}

#[test]
fn invalid_frames_are_ignored_and_the_next_update_is_told() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(
        (peer.target.as_str(), &peer.key[..]),
        ("/api/ws", &b"key"[..])
    );
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    for frame in [
        "null",
        "{{",
        r#"{"type":"update","topic":""}"#,
        r#"{"type":"signal","from":"","huddleId":"h"}"#,
        r#"{"type":"subscribed","topic":"tasks"}"#,
        r#"{"type":"update","topic":"tasks"}"#,
    ] {
        peer.send(Message::Text(frame.into())).unwrap();
    }
    assert_eq!(told(&mut socket, now), [Event::Changed("tasks".into())]);
    for (frame, at) in [
        (r#""version":2,"at":7"#, Some((2, 7))),
        (r#""version":null"#, None),
    ] {
        let frame = format!(r#"{{"type":"cursor","document":"d","user":"ben",{frame}}}"#);
        peer.send(Message::Text(frame)).unwrap();
        let (document, user) = ("d".into(), "ben".into());
        assert_eq!(
            told(&mut socket, now),
            [Event::Cursor { document, user, at }]
        );
    }
    peer.send(Message::Text(
        r#"{"type":"signal","from":"ben","huddleId":"h","data":{"a":1}}"#.into(),
    ))
    .unwrap();
    assert_eq!(
        told(&mut socket, now),
        [Event::Signal {
            from: "ben".into(),
            huddle: "h".into(),
            data: serde_json::json!({"a":1})
        }]
    );
}

#[test]
fn topics_are_subscribed_and_left_by_difference() {
    let server = server();
    let mut socket = listening(&server, &["tasks", "thread:a"]);
    let now = Instant::now();
    tick(&mut socket, now);
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    assert_eq!(heard(&mut peer), sub("subscribe", "thread:a"));
    socket.apply(
        Order::Topics(topics(&["tasks", "thread:b"])),
        &mut |_, _| {},
    );
    tick(&mut socket, now);
    assert_eq!(heard(&mut peer), sub("subscribe", "thread:b"));
    assert_eq!(heard(&mut peer), sub("unsubscribe", "thread:a"));
    assert_eq!(server.asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_dropped_socket_is_retried_later_and_later_then_reads_everything_again() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let mut now = Instant::now();
    tick(&mut socket, now);
    drop(server.peer());
    assert_eq!(told(&mut socket, now), [Event::Dropped]);
    // Every further try fails.
    server
        .refusals
        .lock()
        .unwrap()
        .extend([401, 503, 200, 400, 500, 401]);
    for (tries, wait) in [1, 2, 4, 8, 15, 15].into_iter().enumerate() {
        assert_eq!(socket.retry, Some(now + Duration::from_secs(wait)));
        assert!(tick(&mut socket, now + Duration::from_millis(wait * 1000 - 1)).is_empty());
        assert_eq!(server.asked.load(Ordering::SeqCst), tries + 1);
        now += Duration::from_secs(wait);
        assert!(tick(&mut socket, now).is_empty());
        assert_eq!(server.asked.load(Ordering::SeqCst), tries + 2);
    }
    now += Duration::from_secs(15);
    assert!(tick(&mut socket, now).is_empty());
    answer(&mut server.peer(), &["tasks"]);
    assert_eq!(told(&mut socket, now), [Event::Again]);
}

#[test]
fn what_was_missed_is_read_again_only_once_every_subscription_is_answered() {
    let server = server();
    let mut socket = listening(&server, &["tasks", "thread:a"]);
    let mut now = Instant::now();
    tick(&mut socket, now);
    drop(server.peer());
    assert_eq!(told(&mut socket, now), [Event::Dropped]);
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    assert_eq!(heard(&mut peer), sub("subscribe", "thread:a"));
    assert!(tick(&mut socket, now).is_empty());
    socket.apply(
        Order::Topics(topics(&["tasks", "thread:b"])),
        &mut |_, _| {},
    );
    assert!(tick(&mut socket, now).is_empty());
    assert_eq!(heard(&mut peer), sub("subscribe", "thread:b"));
    assert_eq!(heard(&mut peer), sub("unsubscribe", "thread:a"));
    peer.send(Message::Text(sub("forbidden", "thread:a")))
        .unwrap();
    assert!(tick(&mut socket, now).is_empty());
    peer.send(Message::Text(sub("subscribed", "thread:b")))
        .unwrap();
    assert_eq!(told(&mut socket, now), [Event::Again]);

    // A connection that lasted is retried soon. A server that never answers is a dead connection,
    // and the reading is still owed.
    // The laptop sleeps until the peer has already gone.
    now += WAIT;
    drop(peer);
    assert_eq!(told(&mut socket, now), [Event::Dropped]);
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    let mut silent = server.peer();
    assert!(tick(&mut socket, now + WAIT - Duration::from_millis(1)).is_empty());
    assert_eq!(tick(&mut socket, now + WAIT), [Event::Dropped]);
    drop(silent.read());
    now += WAIT + Duration::from_secs(15);
    assert!(tick(&mut socket, now).is_empty());
    answer(&mut server.peer(), &["tasks", "thread:b"]);
    assert_eq!(told(&mut socket, now), [Event::Again]);
}

#[test]
fn leaving_every_topic_closes_cancels_the_retry_and_starts_afresh() {
    let server = server();
    server.refusals.lock().unwrap().push(503);
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    tick(&mut socket, now);
    assert!(socket.retry.is_some());
    socket.apply(Order::Topics(topics(&[])), &mut |_, _| {});
    tick(&mut socket, now);
    assert!(socket.retry.is_none());
    // A new listener does not wait for the old retry, and is no reconnect.
    socket.apply(Order::Topics(topics(&["tasks"])), &mut |_, _| {});
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    socket.apply(Order::Topics(topics(&[])), &mut |_, _| {});
    tick(&mut socket, now);
    assert!(matches!(peer.read().unwrap(), Message::Close(_)));
    socket.apply(Order::Topics(topics(&["tasks"])), &mut |_, _| {});
    assert!(tick(&mut socket, now).is_empty());
}

#[test]
fn reconnect_nudge_that_unsubscribes_last_listener_resets_fresh_connection() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let mut now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    drop(server.peer());
    assert_eq!(told(&mut socket, now), [Event::Dropped]);
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    let mut second = server.peer();
    answer(&mut second, &["tasks"]);
    assert_eq!(told(&mut socket, now), [Event::Again]);
    // The reconnect nudge unsubscribes the last listener, closing the socket.
    socket.apply(Order::Topics(topics(&[])), &mut |_, _| {});
    tick(&mut socket, now);
    assert!(matches!(second.read().unwrap(), Message::Close(_)));
    // A later fresh listener must NOT receive a spurious reconnect nudge on initial open.
    socket.apply(Order::Topics(topics(&["tasks"])), &mut |_, _| {});
    assert!(tick(&mut socket, now).is_empty());
    assert_eq!(heard(&mut server.peer()), sub("subscribe", "tasks"));
}

#[test]
fn another_person_gets_a_new_socket_and_nothing_from_the_old_one() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    tick(&mut socket, now);
    let mut old = server.peer();
    socket.apply(
        Order::Who(2, Some((server.link.clone(), "ben".into()))),
        &mut |_, _| {},
    );
    let _ = old.send(Message::Text(r#"{"type":"update","topic":"tasks"}"#.into()));
    assert!(tick(&mut socket, now).is_empty());
    let mut new = server.peer();
    assert_eq!(heard(&mut new), sub("subscribe", "tasks"));
    new.send(Message::Text(r#"{"type":"update","topic":"users"}"#.into()))
        .unwrap();
    assert_eq!(told(&mut socket, now), [Event::Changed("users".into())]);

    // Buffered events in Live from the former person's epoch are discarded on person switch.
    let (orders, _inbox) = unbounded_channel();
    let (out, events) = mpsc::channel();
    let mut live = Live {
        orders,
        events,
        who: None,
        topics: BTreeSet::new(),
        huddle: None,
        epoch: 0,
    };
    live.show(server.who(), topics(&["tasks"]));
    let ada_epoch = live.epoch;
    out.send((ada_epoch, Event::Changed("thread:ada-secret".into())))
        .unwrap();
    live.show(
        Some((server.link.clone(), "ben".into())),
        topics(&["tasks"]),
    );
    let ben_epoch = live.epoch;
    assert_ne!(ada_epoch, ben_epoch);
    out.send((ben_epoch, Event::Changed("users".into())))
        .unwrap();
    assert_eq!(live.next(), Some(Event::Changed("users".into())));
    assert_eq!(live.next(), None);
}

#[test]
fn a_restarted_workspace_is_connected_at_once_and_read_again() {
    let first = server();
    let mut socket = listening(&first, &["tasks"]);
    let now = Instant::now();
    tick(&mut socket, now);
    drop(first.peer());
    told(&mut socket, now);
    let mut second = server();
    second.link.key = "new-key".into();
    second.link.boot = "b2".into();
    socket.apply(Order::Who(1, second.who()), &mut |_, _| {});
    // Subscribes BEFORE emitting Again.
    assert!(tick(&mut socket, now).is_empty());
    answer(&mut second.peer(), &["tasks"]);
    assert_eq!(told(&mut socket, now), [Event::Again]);
}

#[test]
fn half_open_connection_drops_after_ping_without_pong() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let mut now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));

    peer.send(Message::Text(sub("subscribed", "tasks")))
        .unwrap();
    assert!(tick(&mut socket, now).is_empty());
    // Silence shorter than PING keeps the socket open.
    now += Duration::from_secs(29);
    assert!(tick(&mut socket, now).is_empty());
    assert!(socket.pinged.is_none());

    // At PING, a Ping frame goes out; the silent peer never answers it (half-open).
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    assert!(socket.pinged.is_some());
    assert!(matches!(peer.read().unwrap(), Message::Ping(_)));

    // Before PONG expires, still waiting.
    now += Duration::from_secs(7);
    assert!(tick(&mut socket, now).is_empty());

    // At PONG, the half-open socket is dropped and scheduled for retry.
    now += Duration::from_secs(1);
    assert_eq!(tick(&mut socket, now), [Event::Dropped]);
    assert!(socket.ws.is_none());
    assert!(socket.retry.is_some());
    drop(peer);

    // Next retry connects cleanly and reads everything again.
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    answer(&mut server.peer(), &["tasks"]);
    assert_eq!(told(&mut socket, now), [Event::Again]);
}

#[test]
fn secure_wss_through_tls_proxy_rejects_untrusted_and_accepts_trusted_cert() {
    let (ca, tls_cfg) = crate::transport::tls_server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let link = Connection {
        workspace: "studio".into(),
        boot: "b".into(),
        endpoint: Endpoint::Joined {
            base: format!("https://{addr}/company"),
            person: "ada".into(),
        },
        key: "key".into(),
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let accept_tls = || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tls_cfg.accept(tcp)
        };
        // 1. Untrusted client fails TLS handshake.
        assert!(accept_tls().is_err());

        // 2. Trusted client upgrades GET /company/api/ws over wss://.
        let mut ws = Peer::accept(accept_tls().unwrap()).unwrap();
        assert_eq!(ws.target, "/company/api/ws");
        assert_eq!(
            ws.read().unwrap(),
            Message::Text(sub("subscribe", "documents"))
        );
        // Longer than one wait of the test, so a TLS read is given up before the frame arrives.
        thread::sleep(Duration::from_millis(80));
        let big = format!(
            r#"{{"type":"update","topic":"documents","data":"{}"}}"#,
            "y".repeat(128 * 1024)
        );
        ws.send(Message::Text(big)).unwrap();
        let _ = ready_rx.recv_timeout(Duration::from_secs(3));
    });

    // Untrusted default socket refuses self-signed cert.
    let mut untrusted = Socket::default();
    let mut noop = |_, _| {};
    untrusted.apply(Order::Who(1, Some((link.clone(), "ada".into()))), &mut noop);
    untrusted.apply(Order::Topics(topics(&["documents"])), &mut noop);
    let now = Instant::now();
    assert!(tick(&mut untrusted, now).is_empty());
    assert!(untrusted.ws.is_none());

    // Socket trusting the proxy's self-signed root connects over wss:// and receives updates.
    let tls = native_tls::TlsConnector::builder()
        .add_root_certificate(native_tls::Certificate::from_pem(ca).unwrap())
        .build()
        .unwrap();
    let mut trusted = Socket {
        client: Client::new(Config {
            timeout: Some(WAIT),
            tls: Some(tls),
            ..Config::default()
        }),
        ..Socket::default()
    };
    trusted.apply(Order::Who(1, Some((link, "ada".into()))), &mut noop);
    trusted.apply(Order::Topics(topics(&["documents"])), &mut noop);
    assert!(tick(&mut trusted, now).is_empty());
    assert!(trusted.ws.is_some());
    assert_eq!(
        told(&mut trusted, now),
        [Event::Changed("documents".into())]
    );
    let _ = ready_tx.send(());
    server.join().unwrap();
}

#[test]
fn only_a_difference_is_ordered() {
    let (orders, mut inbox) = unbounded_channel();
    let (_out, events) = mpsc::channel();
    let mut live = Live {
        orders,
        events,
        who: None,
        topics: BTreeSet::new(),
        huddle: None,
        epoch: 0,
    };
    let who = server().who();
    live.show(who.clone(), topics(&["tasks"]));
    live.show(who, topics(&["tasks"]));
    assert_eq!(std::iter::from_fn(|| inbox.try_recv().ok()).count(), 2);
}

#[test]
fn topics_per_screen_match_what_each_screen_shows() {
    use crate::navigation::Destination;
    let mut state = crate::initial(std::env::temp_dir());
    let session = crate::app::Session {
        link: server().link,
        user: "ada".into(),
    };
    assert!(state.topics().is_empty(), "signed out has no topics");
    state.status = Ok(session);

    // 1. No conversation open: the sidebar's topics are its own.
    assert_eq!(state.topics(), topics(&["tasks", "users"]));

    // 2. Open conversation thread: what was made there is listened for too.
    state.reader.thread = Some("t1".into());
    let open = topics(&["thread:t1", "tasks", "users", "documents"]);
    assert_eq!(state.topics(), open);

    // 3. Find overlay over open thread keeps underlying topics (including users)
    state.find.active = true;
    assert_eq!(state.topics(), open);
    state.find.active = false;

    // 4. A task opened from Work
    state.navigation.destination = Destination::Work;

    // 5. Work task detail and task part (with root ancestor)
    state.open_work_task(
        "root-1".into(),
        Some("part-2".into()),
        &mut Default::default(),
    );
    assert_eq!(
        state.topics(),
        topics(&["task:part-2", "task:root-1", "users", "sessions:running"])
    );

    // 7. A team's page
    state.navigation.destination = Destination::Team;
    assert_eq!(
        state.topics(),
        topics(&["users", "tasks", "sessions:running", "conversations"])
    );

    // 9. A plugin's page and Workflows
    state.navigation.destination = Destination::Plugin;
    assert_eq!(state.topics(), topics(&["users"]));
    state.navigation.destination = Destination::Plugin;
    assert_eq!(state.topics(), topics(&["users"]));

    // 10. Knowledge list and open document
    state.open_destination(Destination::Knowledge, &mut Default::default());
    assert_eq!(state.topics(), topics(&[]));
    state.open_knowledge_document("doc-1".into(), &mut Default::default());
    assert_eq!(
        state.topics(),
        topics(&["documents", "document:doc-1", "users", "conversations"])
    );
}

#[test]
fn person_change_and_sign_out_clear_all_former_state_and_topics() {
    use rune::{Env, Runtime};
    let srv = server();
    let ada = crate::app::Session {
        link: srv.link.clone(),
        user: "ada".into(),
    };
    let ben = crate::app::Session {
        link: srv.link.clone(),
        user: "ben".into(),
    };
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (upd_tx, upd_rx) = mpsc::channel();
    let mut state = crate::initial(std::env::temp_dir());
    state.status = Ok(ada);
    state.commands = Some(cmd_tx);
    state.updates = Some(upd_rx);
    state.reader.thread = Some("ada-private-thread".into());
    state.find.active = true;
    state.find.set_test_query("secret query");
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));

    // 1. Transient offline keeps Ada's open screen and topics.
    upd_tx
        .send((Err(crate::api::OFFLINE), None, false, None))
        .unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), Some("ada-private-thread"));
    assert!(rt.state.topics().contains("thread:ada-private-thread"));

    // 2. Sign-out wipes Ada's thread, Find query, and topics immediately.
    upd_tx
        .send((Err(crate::api::SIGNED_OUT), None, false, None))
        .unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), None);
    assert!(!rt.state.find.active);
    assert!(rt.state.find.query().is_empty());
    assert!(rt.state.topics().is_empty());

    // 3. Ben signing in after Ada signed out never subscribes to or reads Ada's thread.
    while cmd_rx.try_recv().is_ok() {}
    upd_tx.send((Ok(ben), None, false, None)).unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), None);
    assert!(!rt.state.topics().contains("thread:ada-private-thread"));
}

#[test]
fn a_failed_signal_drops_the_socket_once_even_with_more_orders_waiting() {
    let (stream, peer) = tokio::io::duplex(1);
    drop(peer);
    let mut socket = Socket::default();
    socket.ws = Some(WebSocket::new(Box::new(stream), vec![], false));
    let mut events = Vec::new();
    for _ in 0..2 {
        socket.apply(Order::Send("signal".into()), &mut |_, event| {
            events.push(event)
        });
    }
    assert_eq!(events, [Event::Dropped]);
}

#[test]
fn the_wait_begins_when_connecting_has_failed() {
    let server = server();
    server.refusals.lock().unwrap().push(503);
    let mut socket = listening(&server, &["tasks"]);
    let failed = Instant::now() + WAIT;
    let mut times = [failed - WAIT, failed].into_iter();
    socket.tick(|| times.next().unwrap(), async {}, &mut |_, _| {});
    assert_eq!(socket.retry, Some(failed + Duration::from_secs(1)));
}

#[test]
fn a_silent_first_subscription_is_retried() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    assert_eq!(tick(&mut socket, now + WAIT), [Event::Dropped]);
    let next = now + WAIT + Duration::from_secs(1);
    assert!(tick(&mut socket, next).is_empty());
    let mut retry = server.peer();
    assert_eq!(heard(&mut retry), sub("subscribe", "tasks"));
    assert_eq!(tick(&mut socket, next + WAIT), [Event::Dropped]);
    assert_eq!(socket.retry, Some(next + WAIT + Duration::from_secs(2)));
}

#[test]
fn a_misbehaving_server_is_left_and_retried_more_slowly() {
    let srv = server();
    let mut socket = listening(&srv, &["tasks", "thread:a"]);
    let mut now = Instant::now();
    // Initial open
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = srv.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    assert_eq!(heard(&mut peer), sub("subscribe", "thread:a"));

    // Hostile server sends 2 bogus "subscribed" frames for OTHER topics / missing topic!
    peer.send(Message::Text(
        r#"{"type":"subscribed","topic":"bogus"}"#.into(),
    ))
    .unwrap();
    peer.send(Message::Text(r#"{"type":"subscribed"}"#.into()))
        .unwrap();
    // Tick twice to read both bogus answers.
    let _ = tick(&mut socket, now);
    let _ = tick(&mut socket, now);
    // Neither "tasks" nor "thread:a" was answered: after WAIT, socket MUST drop!
    now += WAIT;
    assert_eq!(
        tick(&mut socket, now),
        [Event::Dropped],
        "bogus 'subscribed' for wrong/missing topic must not satisfy pending subscriptions"
    );
    drop(peer);

    // Reconnect: hostile server sends TWO "subscribed" for "tasks" and NEVER answers "thread:a"!
    now += Duration::from_secs(1);
    assert!(tick(&mut socket, now).is_empty());
    let mut peer2 = srv.peer();
    assert_eq!(heard(&mut peer2), sub("subscribe", "tasks"));
    assert_eq!(heard(&mut peer2), sub("subscribe", "thread:a"));
    peer2
        .send(Message::Text(sub("subscribed", "tasks")))
        .unwrap();
    peer2
        .send(Message::Text(sub("subscribed", "tasks")))
        .unwrap();
    let _ = tick(&mut socket, now);
    let _ = tick(&mut socket, now);
    // Duplicate answer for "tasks" must NOT clear "thread:a" or emit Again!
    now += WAIT;
    assert_eq!(
        tick(&mut socket, now),
        [Event::Dropped],
        "duplicate 'subscribed' for one topic must not satisfy another pending topic"
    );
    drop(peer2);

    // Reconnect: hostile server sends an oversized 4 MiB text frame -> must drop, not buffer 64 MiB!
    now += Duration::from_secs(15);
    assert!(tick(&mut socket, now).is_empty());
    let mut peer3 = srv.peer();
    assert_eq!(heard(&mut peer3), sub("subscribe", "tasks"));
    assert_eq!(heard(&mut peer3), sub("subscribe", "thread:a"));
    peer3
        .send(Message::Text(sub("subscribed", "tasks")))
        .unwrap();
    peer3
        .send(Message::Text(sub("subscribed", "thread:a")))
        .unwrap();
    assert_eq!(told(&mut socket, now), [Event::Again]);
    let huge = format!(r#"{{"type":"update","topic":"{}"}}"#, "x".repeat(4 << 20));
    let writer = thread::spawn(move || {
        let _ = peer3.send(Message::Text(huge));
    });
    assert_eq!(
        told(&mut socket, now),
        [Event::Dropped],
        "oversized 4 MiB frame from hostile server must drop socket"
    );
    let _ = writer.join();

    // Immediate subscribe+close storm from a hostile server must back off, not spin at 1s.
    let storm_srv = server();
    let mut storm = listening(&storm_srv, &["tasks"]);
    let mut t = Instant::now();
    for expected_wait in [1u64, 2, 4, 8, 15] {
        assert!(tick(&mut storm, t).is_empty());
        let mut p = storm_srv.peer();
        assert_eq!(heard(&mut p), sub("subscribe", "tasks"));
        p.send(Message::Text(sub("subscribed", "tasks"))).unwrap();
        drop(p);
        let events = told(&mut storm, t);
        // Either Again then Dropped, or Dropped directly.
        if !events.contains(&Event::Dropped) {
            assert_eq!(told(&mut storm, t), [Event::Dropped]);
        }
        assert_eq!(
            storm.retry,
            Some(t + Duration::from_secs(expected_wait)),
            "hostile immediate subscribe+close storm must back off to {expected_wait}s"
        );
        t += Duration::from_secs(expected_wait);
    }
}

#[test]
fn the_call_is_stated_on_joining_and_on_every_new_connection_and_a_quit_says_goodbye() {
    let server = server();
    let mut live = Live::start(|| {});
    live.show(server.who(), topics(&["tasks"]));
    let in_call = |id: &str| format!(r#"{{"huddleId":{id},"type":"huddle"}}"#);
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    live.huddle(Some("h1".into()));
    assert_eq!(heard(&mut peer), in_call(r#""h1""#));
    drop(peer);
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    assert_eq!(heard(&mut peer), in_call(r#""h1""#));
    live.huddle(None);
    assert_eq!(heard(&mut peer), in_call("null"));
    live.huddle(Some("h2".into()));
    assert_eq!(heard(&mut peer), in_call(r#""h2""#));
    live.goodbye();
    assert_eq!(heard(&mut peer), in_call("null"));
    assert!(
        server
            .peers
            .recv_timeout(Duration::from_millis(250))
            .is_err()
    );
    assert!(matches!(peer.read().unwrap(), Message::Close(_)));
}

#[test]
fn a_change_of_person_leaves_the_call_and_reconnecting_does_not() {
    let server = server();
    let mut live = Live::start(|| {});
    live.show(server.who(), topics(&["tasks"]));
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    live.huddle(Some("h1".into()));
    heard(&mut peer);
    live.order(Order::Reconnect);
    assert!(matches!(peer.read().unwrap(), Message::Close(_)));
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    heard(&mut peer);
    let mut other = server.who();
    other.as_mut().unwrap().1 = "bob".into();
    live.show(other, topics(&["tasks"]));
    assert_eq!(heard(&mut peer), r#"{"huddleId":null,"type":"huddle"}"#);
    assert!(matches!(peer.read().unwrap(), Message::Close(_)));
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    live.order(Order::Send("next".into()));
    assert_eq!(heard(&mut peer), "next");
}

#[test]
fn coalesced_leave_and_rejoin_still_restates_the_huddle() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    tick(&mut socket, now);
    let mut peer = server.peer();
    answer(&mut peer, &["tasks"]);
    socket.apply(Order::Huddle(Some("h1".into())), &mut |_, _| {});
    tick(&mut socket, now);
    assert_eq!(heard(&mut peer), r#"{"huddleId":"h1","type":"huddle"}"#);
    socket.apply(Order::Huddle(None), &mut |_, _| {});
    socket.apply(Order::Huddle(Some("h1".into())), &mut |_, _| {});
    tick(&mut socket, now);
    assert_eq!(heard(&mut peer), r#"{"huddleId":"h1","type":"huddle"}"#);
}

#[test]
fn sending_subscriptions_does_not_extend_the_answer_deadline() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let start = Instant::now();
    let mut times = [start, start].into_iter();
    // Dial finishes at start. Writing the subscriptions takes the whole wait.
    let mut events = Vec::new();
    let order = async { sleep(Duration::from_millis(100)).await };
    let ordered = socket.tick(
        || times.next().unwrap_or(start + WAIT),
        order,
        &mut |_, event| events.push(event),
    );
    assert_eq!(events, [Event::Dropped]);
    assert!(ordered.is_none(), "the deadline was due before the order");
}

#[test]
fn quitting_with_orders_queued_does_not_open_another_socket() {
    let server = server();
    let (send, inbox) = unbounded_channel();
    send.send(Order::Who(1, server.who())).unwrap();
    send.send(Order::Topics(topics(&["tasks"]))).unwrap();
    drop(send);
    run(inbox, |_, _| {});
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
}
