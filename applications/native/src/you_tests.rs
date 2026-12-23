use super::*;
use crate::{draft::new_key, local::Connection};
use rune::{Env, Runtime, col};
use rune_http::{ClientConfig, ProxyConfig};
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
            port,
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

fn review_json(id: &str, resolved: Option<&str>, reviewer: Option<&str>) -> String {
    let resolved = resolved.map_or("null".into(), |r| format!(r#""{r}""#));
    let reviewer = reviewer.map_or("null".into(), |r| format!(r#""{r}""#));
    format!(
        r#"{{"ok":true,"data":{{"resolution":{{"authorName":"Bob","summary":"Approved"}},"message":{{"id":"{id}","threadId":"t","senderId":"author","authorName":"Author","createdAt":"2026-01-01T00:00:00Z","resolvedAt":{resolved},"redactedAt":null,"truncated":false,"type":"review","payload":{{"title":"Trial email","reasoning":["Added date"],"changed":["Day 10"],"previousReviewId":null,"reviewer":{reviewer},"taskId":"k","parts":[{{"kind":"text","id":"copy","label":"Email","title":"Reminder","body":"Billing starts on day 10."}}]}}}}}}}}"#
    )
}

fn state_for(profile: std::path::PathBuf, session: Session, commands: Sender<Command>) -> State {
    State {
        navigation: Default::default(),
        profile,
        status: Ok(session),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: Some(commands),
        reader: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        find: Default::default(),
        conversation: Default::default(),
        composer: Default::default(),
        messages: Default::default(),
        delivery: None,
        updates: None,
    }
}

#[test]
fn exact_option_and_unresolved_target_required() {
    let mut detail = Detail {
        thread_id: "thread".into(),
        message_id: "first".into(),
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
    };
    assert!(eligible(
        &detail,
        "person",
        &Decision::Option("Day 7".into())
    ));
    assert!(!eligible(
        &detail,
        "person",
        &Decision::Option("day 7".into())
    ));
    assert!(!eligible(
        &detail,
        "asker",
        &Decision::Option("Day 7".into())
    ));
    assert!(eligible(
        &detail,
        "person",
        &Decision::Text("🦀".repeat(1024))
    ));
    assert!(!eligible(
        &detail,
        "person",
        &Decision::Text(format!("{}a", "🦀".repeat(1024)))
    ));
    detail.resolved_at = Some("now".into());
    assert!(!eligible(
        &detail,
        "person",
        &Decision::Text("Tomorrow".into())
    ));
}

#[test]
fn verdict_requires_current_readable_material_and_a_rejection_reason() {
    let mut detail = Detail {
        thread_id: "thread".into(),
        message_id: "current".into(),
        sender_id: "author".into(),
        author_name: "Author".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: None,
        content: Content::Review(asks::Review {
            title: "Draft".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: Some("prior".into()),
            reviewer: None,
            task_id: Some("task".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("current".into()),
            },
            material: ReviewMaterial::Text(vec![asks::TextPart {
                id: "part".into(),
                label: "Draft".into(),
                title: "Copy".into(),
                subject: None,
                to: None,
                body: "Exact reviewed text".into(),
            }]),
        }),
    };
    assert!(eligible(&detail, "person", &Decision::Approve));
    assert!(!eligible(&detail, "person", &Decision::Reject(" ".into())));
    assert!(eligible(
        &detail,
        "person",
        &Decision::Reject("Explain the delay".into())
    ));
    detail.message_id = "prior".into();
    assert!(!eligible(&detail, "person", &Decision::Approve));
    detail.message_id = "current".into();
    let Content::Review(review) = &mut detail.content else {
        unreachable!()
    };
    review.material = ReviewMaterial::Unsupported;
    assert!(!eligible(&detail, "person", &Decision::Approve));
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
        Action::Send(Arc::new(shown), Decision::Option("Day 7".into())),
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
fn competing_decision_reloads_who_acted_and_changed_revision_blocks_send() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let phase = Arc::new(Mutex::new(0u8));
    let send_count = Arc::new(Mutex::new(0usize));
    let (p_srv, s_srv) = (phase.clone(), send_count.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            let v = json(body).unwrap();
            match v.get("messageId").and_then(Value::as_str) {
                Some("r1") => {
                    let resolved = (*p_srv.lock().unwrap() >= 2).then_some("2026-01-01T00:00:02Z");
                    Some((200, review_json("r1", resolved, Some("person"))))
                }
                _ => None,
            }
        }
        "/api/actions/open_task" => {
            let round = if *p_srv.lock().unwrap() == 1 {
                "r2"
            } else {
                "r1"
            };
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"task":{{"id":"k","state":"review","reviewMessageId":"{round}"}}}}}}"#
                ),
            ))
        }
        "/api/actions/send_message" => {
            *s_srv.lock().unwrap() += 1;
            *p_srv.lock().unwrap() = 2;
            Some((
                422,
                r#"{"ok":false,"problems":[{"code":"verdict_race","message":"Already resolved"}]}"#
                    .into(),
            ))
        }

        _ => None,
    });

    let session = test_session(port);
    let client = test_client();
    let Output::Card {
        card: Some(shown), ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected review");
    };
    let shown = Arc::new(shown);

    // 1. Newer review round arrives before send -> Stale without sending
    *phase.lock().unwrap() = 1;
    let Output::Card { card, outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::clone(&shown), Decision::Approve),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected stale");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(*send_count.lock().unwrap(), 0);
    assert!(!card.unwrap().has_current_review_material());

    // 2. Competing human wins verdict_race during send -> reloads exact winner
    *phase.lock().unwrap() = 0;
    let Output::Card {
        card,
        resolution,
        outcome,
        ..
    } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(shown, Decision::Approve),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected race card");
    };
    assert_eq!(*send_count.lock().unwrap(), 1);
    assert_eq!(outcome, Some(Outcome::Stale));
    assert!(card.as_ref().unwrap().resolved_at.is_some());
    assert_eq!(
        resolution,
        Some(Resolution {
            author_name: "Bob".into(),
            summary: "Approved".into()
        })
    );

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn refresh_while_visible_preserves_dirty_edit_and_ignores_stale_replies() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let session = test_session(1);
    let mut state = state_for(profile.clone(), session, cmd_tx);
    state.open_you();
    let Command::You(_, Request::List(None), initial_reply) = cmd_rx.try_recv().unwrap() else {
        panic!("expected initial list");
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 580.),
        Env::new(false, 2.),
    );

    // Complete initial list
    initial_reply
        .send(Ok(Output::List(
            Page {
                items: vec![],
                next: None,
            },
            vec![],
        )))
        .unwrap();
    rt.update(|s, tx| {
        assert!(s.poll_you(tx));
        assert!(!s.poll_reader(tx)); // reader does not poll while You is open
    });
    assert!(cmd_rx.try_recv().is_err());

    // Open card r1
    rt.update(|s, tx| s.open_card(("t".into(), "r1".into()), tx));
    let Command::You(_, Request::Card(addr, Action::Open), open_reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected card open");
    };
    assert_eq!(addr, ("t".into(), "r1".into()));
    let r1 = Detail {
        thread_id: "t".into(),
        message_id: "r1".into(),
        sender_id: "author".into(),
        author_name: "Author".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: None,
        content: Content::Review(asks::Review {
            title: "Round 1".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r1".into()),
            },
            material: ReviewMaterial::Text(vec![asks::TextPart {
                id: "p".into(),
                label: "Email".into(),
                title: "Draft".into(),
                subject: None,
                to: None,
                body: "Body".into(),
            }]),
        }),
    };
    open_reply
        .send(Ok(Output::Card {
            card: Some(r1),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    rt.state.you.edit = TextEdit::new("Dirty draft");

    // Force timer due -> schedules periodic Action::Refresh while visible
    rt.state.you.next = Some(Instant::now() - Duration::from_secs(1));
    rt.update(|s, tx| {
        s.poll_you(tx);
    });
    let Command::You(_, Request::Card(addr, Action::Refresh), refresh_reply) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected periodic refresh");
    };
    assert_eq!(addr, ("t".into(), "r1".into()));

    // Background refresh updates card without clobbering dirty edit
    let mut r1_superseded = Detail {
        thread_id: "t".into(),
        message_id: "r1".into(),
        sender_id: "author".into(),
        author_name: "Author".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: None,
        content: Content::Review(asks::Review {
            title: "Round 1".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r2".into()),
            },
            material: ReviewMaterial::Text(vec![asks::TextPart {
                id: "p".into(),
                label: "Email".into(),
                title: "Draft".into(),
                subject: None,
                to: None,
                body: "Body".into(),
            }]),
        }),
    };
    refresh_reply
        .send(Ok(Output::Card {
            card: Some(r1_superseded),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    assert_eq!(rt.state.you.edit.text, "Dirty draft");
    assert!(
        !rt.state
            .you
            .card
            .as_ref()
            .unwrap()
            .has_current_review_material()
    );

    // Start another refresh on r1, then navigate to r2 before the old refresh returns
    rt.state.you.next = Some(Instant::now() - Duration::from_secs(1));
    rt.update(|s, tx| {
        s.poll_you(tx);
    });
    let Command::You(_, Request::Card(_, Action::Refresh), stale_refresh) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected second refresh");
    };
    rt.update(|s, tx| s.open_card(("t".into(), "r2".into()), tx));
    let Command::You(_, Request::Card(saved_addr, Action::Save(Decision::Reject(saved))), _) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected dirty draft flush before navigation");
    };
    assert_eq!(saved_addr, ("t".into(), "r1".into()));
    assert_eq!(saved, "Dirty draft");
    let Command::You(_, Request::Card(addr, Action::Open), r2_reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected r2 open");
    };
    assert_eq!(addr, ("t".into(), "r2".into()));
    // Late stale reply for r1 arrives after route changed (receiver was dropped on open_card)
    assert!(stale_refresh.send(Err(Problem::Read)).is_err());

    // Historical verdict notice & no forced navigation
    r1_superseded = Detail {
        thread_id: "t".into(),
        message_id: "r2".into(),
        sender_id: "author".into(),
        author_name: "Author".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: Some("later".into()),
        content: Content::Review(asks::Review {
            title: "Round 2".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: Some("r1".into()),
            reviewer: None,
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r3".into()),
            },
            material: ReviewMaterial::Text(vec![asks::TextPart {
                id: "p".into(),
                label: "Email".into(),
                title: "Draft".into(),
                subject: None,
                to: None,
                body: "Body 2".into(),
            }]),
        }),
    };
    r2_reply
        .send(Ok(Output::Card {
            card: Some(r1_superseded),
            record: None,
            resolution: None,
            outcome: Some(Outcome::Sent {
                message_id: "v2".into(),
                effect: Some(Effect::Historical),
            }),
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("Reply saved on an earlier version")
    );
    assert_eq!(rt.state.you.address, Some(("t".into(), "r2".into())));

    fs::remove_dir_all(profile).unwrap();
}
