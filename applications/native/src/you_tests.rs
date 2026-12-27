use super::*;
use crate::{draft::new_key, local::Connection};
use rune::{Env, Runtime, TextEdit, col};
use rune_http::{ClientConfig, ProxyConfig};
use std::time::Duration;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::Mutex,
    thread,
};

fn test_session(port: u16) -> Session {
    Session {
        link: Connection {
            workspace: "ws".into(),
            boot: "boot".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "test-key".into(),
        },
        user: "person".into(),
    }
}

fn test_client() -> Client {
    Client::with_config(ClientConfig::new().proxy(ProxyConfig::None))
}

fn serve<F>(mut handler: F) -> (u16, thread::JoinHandle<()>)
where
    F: FnMut(&str, &str) -> Option<(u16, String)> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
            if path == "/__stop" {
                break;
            }
            let mut length = 0;
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).into_owned();
            if let Some((status, resp)) = handler(&path, &body) {
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                    resp.len()
                );
            }
        }
    });
    (port, handle)
}

fn stop_server(port: u16, handle: thread::JoinHandle<()>) {
    if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
        let _ = write!(s, "POST /__stop HTTP/1.1\r\nContent-Length: 0\r\n\r\n");
    }
    handle.join().unwrap();
}

fn question_json(id: &str, resolved: Option<&str>) -> String {
    let resolved = resolved.map_or("null".into(), |r| format!(r#""{r}""#));
    format!(
        r#"{{"ok":true,"data":{{"resolution":{{"authorName":"Ada","summary":"Answered: Day 7"}},"message":{{"id":"{id}","threadId":"t","senderId":"asker","authorName":"Asker","createdAt":"2026-01-01T00:00:00Z","resolvedAt":{resolved},"redactedAt":null,"truncated":false,"type":"questionnaire","payload":{{"title":"Schedule","question":"When?","options":["Day 7","Day 9"]}}}}}}}}"#
    )
}

fn state_for(profile: std::path::PathBuf, session: Session, commands: Sender<Command>) -> State {
    State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        profile,
        status: Ok(session),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: Some(commands),
        reader: Default::default(),
        you: Default::default(),
        find: Default::default(),
        conversation: Default::default(),
        composer: Default::default(),
        deliveries: Vec::new(),
        updates: None,
        live: None,
        sidebar: None,
        wake: None,
        huddle: Default::default(),
        pane: None,
        moment: None,
    }
}

#[test]
fn pending_recovery_reconciles_without_resending_and_prunes() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let saved_key = Arc::new(Mutex::new(None::<String>));
    let resolved = Arc::new(Mutex::new(false));
    let send_count = Arc::new(Mutex::new(0usize));
    let (k_srv, r_srv, s_srv) = (saved_key.clone(), resolved.clone(), send_count.clone());
    let (port, handle) = serve(move |path, body| {
        match path {
            "/api/reads/list_requests" => {
                Some((200, r#"{"ok":true,"data":{"items":[],"next":null}}"#.into()))
            }
            "/api/actions/send_message" => {
                *s_srv.lock().unwrap() += 1;
                let key = json(body)
                    .unwrap()
                    .get("clientKey")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned();
                *k_srv.lock().unwrap() = Some(key);
                *r_srv.lock().unwrap() = true;
                None // Drop reply after server accepted
            }
            "/api/reads/read_message" => {
                let v = json(body).unwrap();
                if let Some(key) = v.get("clientKey").and_then(Value::as_str) {
                    assert_eq!(Some(key), k_srv.lock().unwrap().as_deref());
                    return Some((
                        200,
                        format!(
                            r#"{{"ok":true,"data":{{"message":{{"id":"a1","threadId":"t","senderId":"person","authorName":"Ada","createdAt":"2026-01-01T00:00:01Z","clientKey":"{key}","type":"answer","redactedAt":null,"truncated":false,"payload":{{"resolvesMessageId":"q1","option":"Day 7"}}}}}}}}"#
                        ),
                    ));
                }

                let r = *r_srv.lock().unwrap();
                Some((
                    200,
                    question_json("q1", r.then_some("2026-01-01T00:00:01Z")),
                ))
            }

            _ => None,
        }
    });

    let session = test_session(port);
    let client = test_client();
    let Output::Card {
        card: Some(shown), ..
    } = Request::Card(("t".into(), "q1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected card");
    };
    let Output::Card {
        record, outcome, ..
    } = Request::Card(
        ("t".into(), "q1".into()),
        Action::Send(Arc::new(shown), "Day 7".into()),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected card");
    };
    assert_eq!(outcome, Some(Outcome::Unknown));
    assert!(record.as_ref().is_some_and(|r| r.key.is_some()));

    // List recovers pending reply even though server list_requests is empty
    let Output::List(_, pending) = Request::List(None)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected list");
    };
    assert_eq!(pending, vec![("t".into(), "q1".into())]);

    // Reopening reconciles read-only without resending, clears record, and prunes recovery
    let Output::Card {
        card,
        record,
        resolution,
        outcome,
    } = Request::Card(("t".into(), "q1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected card");
    };
    assert_eq!(*send_count.lock().unwrap(), 1);
    assert!(matches!(outcome, Some(Outcome::Sent { .. })));
    assert!(record.is_none());
    assert!(card.unwrap().resolved_at.is_some());
    assert_eq!(
        resolution,
        Some(Resolution {
            author_name: "Ada".into(),
            summary: "Answered: Day 7".into()
        })
    );
    let Output::List(_, pending) = Request::List(None)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected list");
    };
    assert!(pending.is_empty());

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn power_resume_reopens_only_the_same_person_and_workspace_review() {
    use rune::PowerEvent::*;
    for change in ["same", "account", "workspace"] {
        let (commands, requests) = mpsc::channel();
        let (updates, replies) = mpsc::channel();
        let mut session = test_session(1);
        let mut state = state_for(
            std::env::temp_dir().join(new_key().unwrap()),
            session.clone(),
            commands,
        );
        state.updates = Some(replies);
        let mut rt = Runtime::new(
            state,
            |s, _| view(s, col().w_full().h_full()),
            (720., 580.),
            Env::new(false, 2.),
        );
        let addr = ("t".to_owned(), "r1".to_owned());
        rt.update(|s, tx| {
            s.you.open = true;
            s.open_question(addr.clone(), tx)
        });
        let Command::You(_, Request::Card(_, Action::Open), old) = requests.try_recv().unwrap()
        else {
            panic!()
        };
        old.send(Ok(Output::Card {
            card: Some(Detail {
                thread_id: "t".into(),
                message_id: "r1".into(),
                sender_id: "asker".into(),
                author_name: "Asker".into(),
                created_at: "now".into(),
                resolution: None,
                resolved_at: None,
                content: Content::Questionnaire {
                    title: "Schedule".into(),
                    question: "When?".into(),
                    options: vec!["Day 7".into()],
                },
            }),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
        rt.update(|s, tx| assert!(s.poll_you(tx)));
        assert!(rt.state.you.card.is_some());
        // Locked and asleep, the review stays as it was.
        for event in [ScreenLocked, WillSleep] {
            rt.update(|s, tx| crate::power(s, event, tx));
            assert!(requests.try_recv().is_err());
            assert!(rt.state.you.card.is_some());
        }
        rt.update(|s, tx| crate::power(s, DidWake { user: false }, tx));
        assert!(requests.try_recv().is_err());
        rt.update(|s, tx| crate::power(s, DidWake { user: true }, tx));
        assert!(matches!(requests.try_recv(), Ok(Command::Check)));
        session.link.boot = "restart".into();
        match change {
            "account" => session.user = "new".into(),
            "workspace" => session.link.workspace = "new".into(),
            _ => {}
        }
        updates.send((Ok(session), None, false, None)).unwrap();
        rt.update(|s, tx| {
            crate::poll(s, 0., tx);
        });
        // A restarted workspace leaves it; anyone else gets their own list.
        if change == "same" {
            assert!(rt.state.you.card.is_some());
            assert_eq!(rt.state.you.address, Some(addr.clone()));
        } else {
            assert!(rt.state.you.address.is_none());
            assert!(matches!(
                requests.try_recv(),
                Ok(Command::You(_, Request::List(None), _))
            ));
        }
        assert!(requests.try_recv().is_err());
    }
}

fn question(id: &str, resolved_at: Option<&str>) -> Detail {
    Detail {
        thread_id: "t".into(),
        message_id: id.into(),
        sender_id: "asker".into(),
        author_name: "Asker".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: resolved_at.map(str::to_owned),
        content: Content::Questionnaire {
            title: "Schedule".into(),
            question: "When?".into(),
            options: vec!["Day 7".into(), "Day 9".into()],
        },
    }
}

fn words(rt: &mut Runtime<State>) -> Vec<String> {
    rt.frame(1. / 60.);
    rt.elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect()
}

#[test]
fn exact_option_and_unresolved_target_required() {
    let detail = question("q1", None);
    assert!(eligible(&detail, "person", "Day 7"));
    assert!(!eligible(&detail, "person", "day 7"));
    assert!(!eligible(&detail, "asker", "Day 7"));
    assert!(!eligible(&detail, "", "Day 7"));
    assert!(!eligible(&question("q1", Some("now")), "person", "Day 7"));
}

#[test]
fn competing_answer_reloads_who_acted_and_a_changed_card_blocks_send() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let resolved = Arc::new(Mutex::new(false));
    let send_count = Arc::new(Mutex::new(0usize));
    let (r_srv, s_srv) = (resolved.clone(), send_count.clone());
    let (port, handle) = serve(move |path, _| match path {
        "/api/reads/read_message" => {
            let r = *r_srv.lock().unwrap();
            Some((
                200,
                question_json("q1", r.then_some("2026-01-01T00:00:02Z")),
            ))
        }
        "/api/actions/send_message" => {
            *s_srv.lock().unwrap() += 1;
            *r_srv.lock().unwrap() = true;
            Some((
                422,
                r#"{"ok":false,"problems":[{"code":"already_answered","message":"Already answered"}]}"#
                    .into(),
            ))
        }
        _ => None,
    });
    let session = test_session(port);
    let client = test_client();
    let run = |action| {
        Request::Card(("t".into(), "q1".into()), action)
            .run(&profile, &session, &client, || true)
            .unwrap()
    };
    let Output::Card {
        card: Some(shown), ..
    } = run(Action::Open)
    else {
        panic!("expected question");
    };
    let shown = Arc::new(shown);

    // Answered elsewhere before the send: nothing is sent.
    *resolved.lock().unwrap() = true;
    let Output::Card { outcome, .. } = run(Action::Send(Arc::clone(&shown), "Day 7".into())) else {
        panic!("expected stale");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(*send_count.lock().unwrap(), 0);

    // Someone else wins while it is being sent: the winner is read.
    *resolved.lock().unwrap() = false;
    let Output::Card {
        card,
        resolution,
        outcome,
        ..
    } = run(Action::Send(shown, "Day 7".into()))
    else {
        panic!("expected race");
    };
    assert_eq!(*send_count.lock().unwrap(), 1);
    assert_eq!(outcome, Some(Outcome::Refused("already_answered".into())));
    assert!(card.unwrap().resolved_at.is_some());
    assert_eq!(resolution.unwrap().author_name, "Ada");

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn unsent_answer_retries_with_the_same_key_and_never_after_the_question_changed() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let mode = Arc::new(Mutex::new("drop"));
    let keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let (m_srv, k_srv) = (mode.clone(), keys.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            if json(body).unwrap().get("clientKey").is_some() {
                return Some((200, r#"{"ok":true,"data":{"message":null}}"#.into()));
            }
            let resolved = (*m_srv.lock().unwrap() == "changed").then_some("2026-01-01T00:00:01Z");
            Some((200, question_json("q1", resolved)))
        }
        "/api/actions/send_message" => {
            let key = json(body)
                .unwrap()
                .get("clientKey")
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            k_srv.lock().unwrap().push(key.clone());
            if *m_srv.lock().unwrap() == "drop" {
                return None;
            }
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"message":{{"id":"a1","threadId":"t","senderId":"person","clientKey":"{key}","type":"answer","deletedAt":null,"redactedAt":null,"payload":{{"resolvesMessageId":"q1","option":"Day 7"}}}},"thread":{{"id":"t","deletedAt":null}}}}}}"#
                ),
            ))
        }
        _ => None,
    });
    let session = test_session(port);
    let client = test_client();
    let run = |action| {
        Request::Card(("t".into(), "q1".into()), action)
            .run(&profile, &session, &client, || true)
            .unwrap()
    };
    let Output::Card {
        card: Some(shown), ..
    } = run(Action::Open)
    else {
        panic!("expected question");
    };
    let shown = Arc::new(shown);
    let Output::Card {
        record, outcome, ..
    } = run(Action::Send(Arc::clone(&shown), "Day 7".into()))
    else {
        panic!("expected card");
    };
    assert_eq!(outcome, Some(Outcome::Unknown));
    assert!(record.is_some_and(|r| r.key.is_some()));

    // Changed since it was shown: only a read, and no Retry button.
    *mode.lock().unwrap() = "changed";
    let Output::Card {
        card: Some(changed),
        record,
        outcome,
        ..
    } = run(Action::Retry(Arc::clone(&shown)))
    else {
        panic!("expected stale retry");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(keys.lock().unwrap().len(), 1);
    let (tx, _rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(port), tx);
    state.you.open = true;
    state.you.address = Some(("t".into(), "q1".into()));
    state.you.card = Some(Arc::new(changed));
    state.you.pending = Some(pending_from_record(&record.unwrap()));
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    let shown_words = words(&mut rt);
    assert!(!shown_words.iter().any(|w| w == "Retry same reply"));
    assert!(shown_words.iter().any(|w| w == "Check delivery"));
    assert!(shown_words.iter().any(|w| w == "Discard local reply"));

    // Unchanged: the same key goes out again.
    *mode.lock().unwrap() = "up";
    let Output::Card {
        record, outcome, ..
    } = run(Action::Retry(shown))
    else {
        panic!("expected retried card");
    };
    assert!(matches!(outcome, Some(Outcome::Sent { .. })));
    assert!(record.is_none());
    let keys = keys.lock().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn refresh_while_visible_updates_the_question_and_ignores_stale_replies() {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let state = state_for(std::env::temp_dir(), test_session(1), cmd_tx);
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 580.),
        Env::new(false, 2.),
    );
    rt.state.you.open = true;
    rt.update(|s, tx| s.open_question(("t".into(), "q1".into()), tx));
    let Command::You(_, Request::Card(_, Action::Open), reply) = cmd_rx.try_recv().unwrap() else {
        panic!("expected card open");
    };
    let card = |card| Output::Card {
        card: Some(card),
        record: None,
        resolution: None,
        outcome: None,
    };
    reply.send(Ok(card(question("q1", None)))).unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));

    rt.state.you.current = false;
    rt.update(|s, tx| {
        s.poll_you(tx);
    });
    let Command::You(_, Request::Card(_, Action::Refresh), refresh) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected periodic refresh");
    };
    refresh
        .send(Ok(card(question("q1", Some("later")))))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    assert!(rt.state.you.card.as_ref().unwrap().resolved_at.is_some());

    // A reply for the question left behind has nowhere to arrive.
    rt.state.you.current = false;
    rt.update(|s, tx| {
        s.poll_you(tx);
    });
    let Command::You(_, Request::Card(_, Action::Refresh), stale) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected second refresh");
    };
    rt.update(|s, tx| s.open_question(("t".into(), "q2".into()), tx));
    assert!(stale.send(Err(Problem::Read)).is_err());
    assert_eq!(rt.state.you.address, Some(("t".into(), "q2".into())));
}

#[test]
fn workspace_mismatch_blocks_an_answer_and_its_retry() {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut state = state_for(std::env::temp_dir(), test_session(1), cmd_tx);
    state.you.open = true;
    state.you.address = Some(("t".into(), "q1".into()));
    state.set_you_card(Some(question("q1", None)));
    let mut other = test_session(1);
    other.link.workspace = "other-ws".into();
    state.status = Ok(other);
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    assert!(!words(&mut rt).iter().any(|w| w == "Day 7"));
    rt.update(|s, _| s.send_you("Day 7".into()));
    assert!(cmd_rx.try_recv().is_err());
    rt.update(|s, _| {
        s.you.pending = Some(Pending {
            label: "Day 7".into(),
            choice: Some("Day 7".into()),
        });
    });
    assert!(!words(&mut rt).iter().any(|w| w == "Retry same reply"));
    rt.update(|s, _| s.retry_you());
    assert!(cmd_rx.try_recv().is_err());
}
