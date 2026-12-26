use super::*;
use crate::local::Endpoint;
use std::{
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

type Peer = WebSocket<TcpStream>;

/// A real server: it answers the token request from `tokens`, then accepts (or refuses) the socket.
struct Server {
    link: Connection,
    peers: Receiver<Peer>,
    tokens: Arc<Mutex<Vec<(u16, &'static str)>>>,
    refuse_ws: Arc<AtomicUsize>,
    asked: Arc<AtomicUsize>,
    ws_hits: Arc<AtomicUsize>,
}

const GOOD: &str = r#"{"token":"ticket"}"#;

fn server() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "studio".into(),
        boot: "b".into(),
        endpoint: Endpoint::Local(listener.local_addr().unwrap().port()),
        key: "key".into(),
    };
    let (out, peers) = mpsc::channel();
    let tokens = Arc::new(Mutex::new(Vec::<(u16, &'static str)>::new()));
    let refuse_ws = Arc::new(AtomicUsize::new(0));
    let asked = Arc::new(AtomicUsize::new(0));
    let ws_hits = Arc::new(AtomicUsize::new(0));
    let (answers, refuse, count, hits) = (
        tokens.clone(),
        refuse_ws.clone(),
        asked.clone(),
        ws_hits.clone(),
    );
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut start = [0; 4];
            if stream.peek(&mut start).is_err() {
                continue;
            }
            if &start == b"POST" {
                let mut stream = stream;
                crate::people::tests::read_http_request(&mut stream);
                count.fetch_add(1, Ordering::SeqCst);
                let (status, body) = {
                    let mut answers = answers.lock().unwrap();
                    if answers.is_empty() {
                        (200, GOOD)
                    } else {
                        answers.remove(0)
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            } else {
                hits.fetch_add(1, Ordering::SeqCst);
                if refuse
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok()
                {
                    let mut stream = stream;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                } else if let Ok(ws) = tungstenite::accept(stream) {
                    let _ = out.send(ws);
                }
            }
        }
    });
    Server {
        link,
        peers,
        tokens,
        refuse_ws,
        asked,
        ws_hits,
    }
}

impl Server {
    fn who(&self) -> Who {
        Some((self.link.clone(), "ada".into()))
    }
    fn peer(&self) -> Peer {
        let peer = self.peers.recv_timeout(Duration::from_secs(3)).unwrap();
        peer.get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        peer
    }
}

fn topics(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn heard(peer: &mut Peer) -> String {
    peer.read().unwrap().into_text().unwrap().to_string()
}

fn tick(socket: &mut Socket, now: Instant) -> Vec<Event> {
    let mut events = Vec::new();
    socket.tick(now, &mut |_, e| events.push(e));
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

fn listening(server: &Server, names: &[&str]) -> Socket {
    let mut socket = Socket::default();
    let mut noop = |_, _| {};
    socket.apply(Order::Who(1, server.who()), &mut noop);
    socket.apply(Order::Topics(topics(names)), &mut noop);
    socket
}

fn sub(kind: &str, topic: &str) -> String {
    format!(r#"{{"type":"{kind}","topic":"{topic}"}}"#)
}

#[test]
fn invalid_frames_are_ignored_and_the_next_update_is_told() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));
    for frame in [
        "null",
        "{{",
        r#"{"type":"update","topic":""}"#,
        r#"{"type":"signal","from":"","huddleId":"h"}"#,
        r#"{"type":"subscribed","topic":"tasks"}"#,
        r#"{"type":"update","topic":"tasks"}"#,
    ] {
        peer.send(Message::text(frame)).unwrap();
    }
    assert_eq!(told(&mut socket, now), [Event::Changed("tasks".into())]);
    peer.send(Message::text(
        r#"{"type":"signal","from":"ben","huddleId":"h","data":{"a":1}}"#,
    ))
    .unwrap();
    assert_eq!(
        told(&mut socket, now),
        [Event::Signal {
            from: "ben".into(),
            huddle: "h".into(),
            data: r#"{"a":1}"#.into()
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
    // Every further try fails: refused token (401, 503), bad JSON, non-string token, expired WS token.
    server.tokens.lock().unwrap().extend([
        (401, r#"{"error":"nope"}"#),
        (503, ""),
        (200, "{"),
        (200, r#"{"token":{}}"#),
        (200, "{}"),
        (200, GOOD), // WS upgrade refuses this expired token
    ]);
    server.refuse_ws.store(1, Ordering::SeqCst);
    for (tries, wait) in [1, 2, 4, 8, 15, 15].into_iter().enumerate() {
        assert_eq!(socket.retry, Some(now + Duration::from_secs(wait)));
        assert!(tick(&mut socket, now + Duration::from_millis(wait * 1000 - 1)).is_empty());
        assert_eq!(server.asked.load(Ordering::SeqCst), tries + 1);
        now += Duration::from_secs(wait);
        assert!(tick(&mut socket, now).is_empty());
        assert_eq!(server.asked.load(Ordering::SeqCst), tries + 2);
    }
    now += Duration::from_secs(15);
    assert_eq!(tick(&mut socket, now), [Event::Again]);
    assert_eq!(heard(&mut server.peer()), sub("subscribe", "tasks"));
}

#[test]
fn leaving_every_topic_closes_cancels_the_retry_and_starts_afresh() {
    let server = server();
    server.tokens.lock().unwrap().push((503, ""));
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
    assert!(peer.read().unwrap().is_close());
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
    assert_eq!(tick(&mut socket, now), [Event::Again]);
    let mut second = server.peer();
    assert_eq!(heard(&mut second), sub("subscribe", "tasks"));
    // The reconnect nudge unsubscribes the last listener, closing the socket.
    socket.apply(Order::Topics(topics(&[])), &mut |_, _| {});
    tick(&mut socket, now);
    assert!(second.read().unwrap().is_close());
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
    let _ = old.send(Message::text(r#"{"type":"update","topic":"tasks"}"#));
    assert!(tick(&mut socket, now).is_empty());
    let mut new = server.peer();
    assert_eq!(heard(&mut new), sub("subscribe", "tasks"));
    new.send(Message::text(r#"{"type":"update","topic":"users"}"#))
        .unwrap();
    assert_eq!(told(&mut socket, now), [Event::Changed("users".into())]);

    // Buffered events in Live from the former person's epoch are discarded on person switch.
    let (orders, _inbox) = mpsc::channel();
    let (out, events) = mpsc::channel();
    let mut live = Live {
        orders,
        events,
        who: None,
        topics: BTreeSet::new(),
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
    assert_eq!(tick(&mut socket, now), [Event::Again]);
    assert_eq!(heard(&mut second.peer()), sub("subscribe", "tasks"));
}

#[test]
fn half_open_connection_drops_after_ping_without_pong() {
    let server = server();
    let mut socket = listening(&server, &["tasks"]);
    let mut now = Instant::now();
    assert!(tick(&mut socket, now).is_empty());
    let mut peer = server.peer();
    assert_eq!(heard(&mut peer), sub("subscribe", "tasks"));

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
    assert_eq!(tick(&mut socket, now), [Event::Again]);
    assert_eq!(heard(&mut server.peer()), sub("subscribe", "tasks"));
}

#[test]
fn secure_wss_through_tls_proxy_rejects_untrusted_and_accepts_trusted_cert() {
    let (der, tls_cfg) = crate::transport::tls_server();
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
            rustls::StreamOwned::new(rustls::ServerConnection::new(tls_cfg.clone()).unwrap(), tcp)
        };
        // 1. Untrusted client fails TLS handshake on ws-token POST.
        assert!(accept_tls().read(&mut [0]).is_err());

        // 2. Trusted client requests POST /company/api/auth/ws-token.
        let mut http = accept_tls();
        let req = crate::transport::read_post(&mut http);
        assert!(req.starts_with("POST /company/api/auth/ws-token "));
        write!(
            http,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{GOOD}",
            GOOD.len()
        )
        .unwrap();
        http.flush().unwrap();
        drop(http);

        // 3. Trusted client upgrades GET /company/api/ws?token=ticket over wss://.
        let ws_stream = accept_tls();
        let mut path = String::new();
        let mut ws = tungstenite::accept_hdr(
            ws_stream,
            |req: &tungstenite::handshake::server::Request,
             resp: tungstenite::handshake::server::Response| {
                path = req.uri().to_string();
                Ok(resp)
            },
        )
        .unwrap();
        assert_eq!(path, "/company/api/ws?token=ticket");
        assert_eq!(
            ws.read().unwrap().into_text().unwrap().to_string(),
            sub("subscribe", "documents")
        );
        // Wait > READ (50ms) so the client experiences a real TLS read timeout before our frame.
        thread::sleep(Duration::from_millis(80));
        let big = format!(
            r#"{{"type":"update","topic":"documents","data":"{}"}}"#,
            "y".repeat(128 * 1024)
        );
        ws.send(Message::text(big)).unwrap();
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
        .add_root_certificate(native_tls::Certificate::from_der(&der).unwrap())
        .build()
        .unwrap();
    let mut trusted = Socket {
        client: crate::transport::client_with_root(&der),
        tls: Some(tls),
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
    let (orders, inbox) = mpsc::channel();
    let (_out, events) = mpsc::channel();
    let mut live = Live {
        orders,
        events,
        who: None,
        topics: BTreeSet::new(),
        epoch: 0,
    };
    let who = server().who();
    live.show(who.clone(), topics(&["tasks"]));
    live.show(who, topics(&["tasks"]));
    assert_eq!(inbox.try_iter().count(), 2);
}

#[test]
fn topics_per_screen_match_what_each_screen_shows() {
    use crate::{
        asks::{Content, Detail, Review, ReviewMaterial, TaskContext, TaskRound},
        navigation::Destination,
    };
    let mut state = crate::initial(std::env::temp_dir());
    let session = crate::app::Session {
        link: server().link,
        user: "ada".into(),
    };
    assert!(state.topics().is_empty(), "signed out has no topics");
    state.status = Ok(session);

    // 1. Conversations list
    assert_eq!(state.topics(), topics(&["conversations", "tasks", "users"]));

    // 2. Open conversation thread
    state.reader.thread = Some("t1".into());
    assert_eq!(state.topics(), topics(&["thread:t1", "tasks", "users"]));

    // 3. Find overlay over open thread keeps underlying topics (including users)
    state.find.active = true;
    assert_eq!(state.topics(), topics(&["thread:t1", "tasks", "users"]));
    state.find.active = false;

    // 4. Your own page (You list)
    state.you.open = true;
    assert_eq!(
        state.topics(),
        topics(&["users", "conversations", "tasks", "user:ada"])
    );

    // 5. Open review linked to a task
    state.you.set_test_card(
        ("t1".into(), "m1".into()),
        Detail {
            thread_id: "t1".into(),
            message_id: "m1".into(),
            sender_id: "bot".into(),
            author_name: "Bot".into(),
            created_at: "2030-01-01T00:00:00Z".into(),
            resolved_at: None,
            resolution: None,
            content: Content::Review(Review {
                evidence: "e".into(),
                title: "Check".into(),
                stage: None,
                reasoning: vec![],
                changed: vec![],
                flags: vec![],
                previous_review_id: None,
                reviewer: None,
                task_id: Some("k9".into()),
                task_round: TaskRound::Standalone,
                context: TaskContext::None,
                material: ReviewMaterial::Unsupported,
            }),
        },
    );
    assert_eq!(state.topics(), topics(&["users", "thread:t1", "task:k9"]));
    state.you.open = false;

    // 6. Work list
    state.navigation.destination = Destination::Work;
    assert_eq!(state.topics(), topics(&["tasks", "users", "user:ada"]));

    // 7. Work task detail and task part (with root ancestor)
    state
        .navigation
        .work
        .set_test_task("part-2", Some("root-1"), "th-w");
    assert_eq!(
        state.topics(),
        topics(&["task:part-2", "task:root-1", "users", "thread:th-w"])
    );

    // 8. Inbox
    state.navigation.destination = Destination::Inbox;
    assert_eq!(state.topics(), topics(&["user:ada"]));

    // 9. People list vs person detail (no extra tasks on list; no sessions/conversations/user on detail)
    state.navigation.destination = Destination::People;
    assert_eq!(state.topics(), topics(&["users"]));
    state.navigation.people.set_test_selected("ben");
    assert_eq!(state.topics(), topics(&["users", "tasks", "documents"]));

    // 10. Plugins and Workflows
    state.navigation.destination = Destination::Plugins;
    assert_eq!(state.topics(), topics(&["users"]));
    state.navigation.destination = Destination::Workflows;
    assert_eq!(state.topics(), topics(&["users"]));

    // 11. Knowledge list and open document
    state.navigation.destination = Destination::Knowledge;
    assert_eq!(state.topics(), topics(&["documents"]));
    state.navigation.knowledge.set_test_opened("doc-1");
    assert_eq!(
        state.topics(),
        topics(&["documents", "document:doc-1", "users"])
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
    state.reader.document_discussion = true;
    state.find.active = true;
    state.find.set_test_query("secret query");
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));

    // 1. Transient offline keeps Ada's open screen and topics.
    upd_tx
        .send((Err(crate::api::OFFLINE), None, false))
        .unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), Some("ada-private-thread"));
    assert!(rt.state.topics().contains("thread:ada-private-thread"));

    // 2. Sign-out wipes Ada's thread, Find query, and topics immediately.
    upd_tx
        .send((Err(crate::api::SIGNED_OUT), None, false))
        .unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), None);
    assert!(!rt.state.find.active);
    assert!(rt.state.find.ask_initial_text().is_empty());
    assert!(rt.state.topics().is_empty());

    // 3. Ben signing in after Ada signed out never subscribes to or reads Ada's thread.
    while cmd_rx.try_recv().is_ok() {}
    upd_tx.send((Ok(ben), None, false)).unwrap();
    rt.update(|s, tx| {
        crate::poll(s, 0., tx);
    });
    assert_eq!(rt.state.reader.thread_id(), None);
    assert!(!rt.state.topics().contains("thread:ada-private-thread"));
    for cmd in cmd_rx.try_iter() {
        if let crate::app::Command::Read(_, crate::reader::Query::Window(id, _), _) = cmd {
            assert_ne!(id, "ada-private-thread");
        }
    }
}
