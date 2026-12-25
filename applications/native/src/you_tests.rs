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

fn review_json(id: &str, resolved: Option<&str>, reviewer: Option<&str>) -> String {
    let resolved = resolved.map_or("null".into(), |r| format!(r#""{r}""#));
    let reviewer = reviewer.map_or("null".into(), |r| format!(r#""{r}""#));
    format!(
        r#"{{"ok":true,"data":{{"resolution":{{"authorName":"Bob","summary":"Approved"}},"message":{{"id":"{id}","threadId":"t","senderId":"author","authorName":"Author","createdAt":"2026-01-01T00:00:00Z","resolvedAt":{resolved},"redactedAt":null,"truncated":false,"type":"review","payload":{{"title":"Trial email","reasoning":["Added date"],"changed":["Day 10"],"previousReviewId":null,"reviewer":{reviewer},"taskId":"k","parts":[{{"kind":"text","id":"copy","label":"Email","title":"Reminder","body":"Billing starts on day 10."}}]}}}}}}}}"#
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
            evidence: String::new(),
            stage: None,
            flags: Vec::new(),
            context: TaskContext::Loaded(vec!["Trial".into()]),
            title: "Draft".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: Some("prior".into()),
            reviewer: None,
            task_id: Some("task".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("current".into()),
            },
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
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
    // Historical navigation or wrong designated reviewer blocks verdicts.
    assert!(!eligible_for(&detail, "person", &Decision::Approve, true));
    let Content::Review(review) = &mut detail.content else {
        unreachable!()
    };
    review.reviewer = Some("other-person".into());
    assert!(!eligible(&detail, "person", &Decision::Approve));
    assert!(!eligible(
        &detail,
        "person",
        &Decision::Reject("Not mine".into())
    ));
    let Content::Review(review) = &mut detail.content else {
        unreachable!()
    };
    review.reviewer = Some("person".into());
    assert!(eligible(&detail, "person", &Decision::Approve));
    // Unavailable task criteria blocks verdict even when round id matches.
    let Content::Review(review) = &mut detail.content else {
        unreachable!()
    };
    review.context = TaskContext::Unavailable;
    assert!(!eligible(&detail, "person", &Decision::Approve));
    let Content::Review(review) = &mut detail.content else {
        unreachable!()
    };
    review.context = TaskContext::Loaded(vec!["Trial".into()]);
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
        Action::Send(Arc::new(shown), Decision::Option("Day 7".into()), false),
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
                    r#"{{"ok":true,"data":{{"task":{{"id":"k","title":"Trial","state":"review","reviewMessageId":"{round}","doneWhen":[],"reasons":[]}}}}}}"#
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
        Action::Send(Arc::clone(&shown), Decision::Approve, false),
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
        Action::Send(shown, Decision::Approve, false),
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
            evidence: String::new(),
            stage: None,
            flags: Vec::new(),
            context: TaskContext::Loaded(vec!["Trial".into()]),
            title: "Round 1".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r1".into()),
            },
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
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
            evidence: String::new(),
            stage: None,
            flags: Vec::new(),
            context: TaskContext::Loaded(vec!["Trial".into()]),
            title: "Round 1".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r2".into()),
            },
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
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
            evidence: String::new(),
            stage: None,
            flags: Vec::new(),
            context: TaskContext::Loaded(vec!["Trial".into()]),
            title: "Round 2".into(),
            reasoning: vec![],
            changed: vec![],
            previous_review_id: Some("r1".into()),
            reviewer: None,
            task_id: Some("k".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("r3".into()),
            },
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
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

#[test]
fn native_review_displays_complete_parts_and_earlier_round_link() {
    let (tx, _rx) = mpsc::channel();
    let mut state = state_for(std::env::temp_dir(), test_session(1), tx);
    state.you.card = Some(Arc::new(Detail {
        thread_id: "t".into(),
        message_id: "m".into(),
        sender_id: "author".into(),
        author_name: "Ada".into(),
        created_at: "now".into(),
        resolved_at: None,
        resolution: None,
        content: Content::Review(asks::Review {
            evidence: String::new(),
            title: "Batch".into(),
            stage: Some("Final".into()),
            reasoning: vec!["Keep context".into()],
            changed: vec![],
            flags: vec![asks::Flag {
                id: "f".into(),
                part: "p".into(),
                label: "Replies".into(),
                says: "Check tone".into(),
                spot: None,
            }],
            context: TaskContext::Loaded(vec!["Works · check · met · Test passed".into()]),
            previous_review_id: Some("old".into()),
            reviewer: None,
            task_id: Some("task".into()),
            task_round: TaskRound::Linked {
                review_message_id: Some("m".into()),
            },
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: true,
                page: Some("<b>private markup</b>".into()),
                id: "p".into(),
                label: "Items".into(),
                title: "Replies".into(),
                subject: None,
                to: None,
                body: "First\nHello".into(),
            }]),
        }),
    }));
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    let words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    for expected in [
        "Final",
        "First\nHello",
        "Open preview",
        "Comment on element",
        "Works · check · met · Test passed",
        "Flagged on Replies: Check tone",
        "Reply to flag",
        "Open conversation",
        "Previous version",
        "Approve this version",
    ] {
        assert!(
            words.iter().any(|text| text == expected),
            "missing {expected}: {words:?}"
        );
    }

    assert!(
        !words
            .iter()
            .any(|text| text.contains("private markup") || text.contains("<b>"))
    );
    assert!(eligible(
        rt.state.you.card.as_ref().unwrap(),
        "person",
        &Decision::Approve
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn preview_callback_blocks_stale_account_navigation_and_revision_changes() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(1), cmd_tx);
    state.you.open = true;

    let make_card = |html: &str, rev: &str| Detail {
        thread_id: "t".into(),
        message_id: rev.into(),
        sender_id: "author".into(),
        author_name: "Ada".into(),
        created_at: "now".into(),
        resolved_at: None,
        resolution: None,
        content: Content::Review(asks::Review {
            evidence: String::new(),
            title: "Embedded".into(),
            stage: None,
            reasoning: vec!["Inspect".into()],
            changed: vec![],
            flags: vec![],
            context: TaskContext::None,
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: None,
            task_round: TaskRound::Standalone,
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: true,
                page: Some(html.into()),
                id: "p".into(),
                label: "Page".into(),
                title: "Demo".into(),
                subject: None,
                to: None,
                body: String::new(),
            }]),
        }),
    };

    state.set_you_card(Some(make_card("<h1>v1</h1>", "m1")));
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);

    // Raw HTML never leaks into the native Rune text tree.
    let words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    assert!(words.iter().any(|w| w == "Open preview"));
    assert!(!words.iter().any(|w| w.contains("<h1>") || w.contains("v1")));

    // Click saved button coordinates directly without re-rendering first so the stale closure
    // captured from the previous view frame executes when the frame flushes.
    let (px, py) = rt.find("review-preview-p").expect("preview button");
    let click_stale_preview = |rt: &mut Runtime<State>, x: f32, y: f32| {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    };

    // 1. Account user change -> stale callback must NOT fire, and re-render hides Open preview.
    rt.state.status = Ok(Session {
        user: "other-person".into(),
        ..test_session(1)
    });
    click_stale_preview(&mut rt, px, py);
    assert_eq!(
        rt.state.you.notice, None,
        "callback fired after user change"
    );
    rt.update(|_, _| {});
    rt.frame(1. / 60.);
    assert!(rt.find("review-preview-p").is_none());

    // Restore valid frame before each stale-closure check.
    let reset_live_button = |rt: &mut Runtime<State>| -> (f32, f32) {
        rt.update(|s, _| {
            s.status = Ok(test_session(1));
            s.navigation.destination = crate::navigation::Destination::Home;
        });
        rt.frame(1. / 60.);
        rt.find("review-preview-p").expect("preview button")
    };

    // 2. Workspace change -> stale callback must NOT fire.
    let (px, py) = reset_live_button(&mut rt);
    let mut other_ws = test_session(1);
    other_ws.link.workspace = "other-ws".into();
    rt.state.status = Ok(other_ws);
    click_stale_preview(&mut rt, px, py);
    assert_eq!(
        rt.state.you.notice, None,
        "callback fired after workspace change"
    );

    // 3. Unbound session (empty user) -> stale callback must NOT fire.
    let (px, py) = reset_live_button(&mut rt);
    rt.state.status = Ok(Session {
        user: String::new(),
        ..test_session(1)
    });
    click_stale_preview(&mut rt, px, py);
    assert_eq!(
        rt.state.you.notice, None,
        "callback fired under unbound session"
    );

    // 4. Navigated away from Home -> stale callback must NOT fire.
    let (px, py) = reset_live_button(&mut rt);
    rt.state.navigation.destination = crate::navigation::Destination::Work;
    click_stale_preview(&mut rt, px, py);
    assert_eq!(
        rt.state.you.notice, None,
        "callback fired while away from Home"
    );

    // 5. Card revision change -> replaces Arc, invalidates Weak<Detail>, stale callback ignored.
    let (px, py) = reset_live_button(&mut rt);
    rt.state.set_you_card(Some(make_card("<h1>v2</h1>", "m1")));
    click_stale_preview(&mut rt, px, py);
    assert_eq!(
        rt.state.you.notice, None,
        "callback fired after revision change"
    );

    // 6. suspend_you on account change clears card & invalidates stale callback.
    let (px, py) = reset_live_button(&mut rt);
    rt.state.suspend_you(&Ok(Session {
        user: "other-person".into(),
        ..test_session(1)
    }));
    click_stale_preview(&mut rt, px, py);
    assert!(rt.state.you.card.is_none());
    assert_eq!(rt.state.you.notice, None);

    // 7. Direct preview_html resolution succeeds only for the exact live card/session/screen.
    rt.state.status = Ok(test_session(1));
    rt.state.you.open = true;
    rt.state.navigation.destination = crate::navigation::Destination::Home;
    rt.state
        .set_you_card(Some(make_card("<h1>live</h1>", "m2")));
    let live_weak = Arc::downgrade(rt.state.you.card.as_ref().unwrap());
    assert_eq!(
        rt.state.preview_html(&live_weak, "ws", "person", "p"),
        Some("<h1>live</h1>")
    );
    assert_eq!(
        rt.state.preview_html(&live_weak, "ws", "person", "missing"),
        None
    );
    assert_eq!(
        rt.state.preview_html(&live_weak, "other-ws", "person", "p"),
        None
    );
    assert_eq!(
        rt.state.preview_html(&live_weak, "ws", "other-person", "p"),
        None
    );
    rt.state.you.open = false;
    assert_eq!(rt.state.preview_html(&live_weak, "ws", "person", "p"), None);
    rt.state.you.open = true;
    // Unchanged refresh preserves Arc identity; revision change replaces it and invalidates Weak.
    rt.state
        .set_you_card(Some(make_card("<h1>live</h1>", "m2")));
    assert_eq!(
        rt.state.preview_html(&live_weak, "ws", "person", "p"),
        Some("<h1>live</h1>")
    );
    rt.state
        .set_you_card(Some(make_card("<h1>revised</h1>", "m2")));
    assert_eq!(rt.state.preview_html(&live_weak, "ws", "person", "p"), None);

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn embedded_preview_and_image_reviews_check_historical_before_send() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let send_count = Arc::new(Mutex::new(0usize));
    let s_srv = send_count.clone();
    let (port, handle) = serve(move |path, _| {
        match path {
        "/api/reads/read_message" => Some((
            200,
            r#"{"ok":true,"data":{"message":{"id":"r1","threadId":"t","senderId":"author","authorName":"Ada","createdAt":"2026-01-01T00:00:00Z","resolvedAt":null,"redactedAt":null,"truncated":false,"type":"review","payload":{"title":"Landing","reasoning":["Inspect"],"reviewer":"person","parts":[{"kind":"preview","id":"p1","label":"Page","title":"Hero","url":"data:text/html,%3Ch1%3ESecret%3C/h1%3E"},{"kind":"image","id":"i1","label":"Shot","title":"Mobile","alt":"Hero alt","url":"data:image/png;base64,iVBORw0KGgo="}]}}}}"#.into(),
        )),
        "/api/actions/send_message" => {
            *s_srv.lock().unwrap() += 1;
            Some((200, r#"{"ok":true,"data":{}}"#.into()))
        }
        _ => None,
    }
    });

    let session = test_session(port);
    let client = test_client();
    let Output::Card {
        card: Some(card), ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected embedded review card");
    };
    assert!(eligible(&card, "person", &Decision::Approve));
    assert!(eligible(
        &card,
        "person",
        &Decision::Reject("No thanks".into())
    ));
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::new(card), Decision::Approve, true),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected stale outcome");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(*send_count.lock().unwrap(), 0);

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn pending_retry_reconciles_and_blocks_resend_on_stale_or_changed_evidence() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let mode = Arc::new(Mutex::new("drop_initial"));
    let send_count = Arc::new(Mutex::new(0usize));
    let saved_key = Arc::new(Mutex::new(None::<String>));
    let (m_srv, s_srv, k_srv) = (mode.clone(), send_count.clone(), saved_key.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            let v = json(body).unwrap();
            if let Some(key) = v.get("clientKey").and_then(Value::as_str) {
                assert_eq!(Some(key), k_srv.lock().unwrap().as_deref());
                return match *m_srv.lock().unwrap() {
                    "already_landed" => Some((
                        200,
                        format!(
                            r#"{{"ok":true,"data":{{"message":{{"id":"v1","threadId":"t","senderId":"person","authorName":"Me","createdAt":"2026-01-01T00:00:01Z","clientKey":"{key}","type":"verdict","redactedAt":null,"truncated":false,"payload":{{"decision":"approve","resolvesMessageId":"r1","verdictEffect":"current"}}}}}}}}"#
                        ),
                    )),
                    _ => Some((200, r#"{"ok":true,"data":{"message":null}}"#.into())),
                };
            }
            let resolved =
                (*m_srv.lock().unwrap() == "already_landed").then_some("2026-01-01T00:00:01Z");
            Some((200, review_json("r1", resolved, Some("person"))))
        }
        "/api/actions/open_task" => {
            let (round, done_state) = match *m_srv.lock().unwrap() {
                "criteria_changed" => ("r1", "failed"),
                "superseded" => ("r2", "met"),
                _ => ("r1", "met"),
            };
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"task":{{"id":"k","title":"Trial","state":"review","reviewMessageId":"{round}","doneWhen":[{{"id":"d1","what":"Tests","by":"check","state":"{done_state}","how":"ci"}}],"reasons":[]}}}}}}"#
                ),
            ))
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
            None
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

    // 1. Initial approve drops reply -> pending record remains on disk.
    let Output::Card {
        record, outcome, ..
    } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::clone(&shown), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected card");
    };
    assert_eq!(outcome, Some(Outcome::Unknown));
    assert!(record.as_ref().is_some_and(|r| r.key.is_some()));
    assert_eq!(*send_count.lock().unwrap(), 1);

    // 2. Criteria changed on the task -> Retry reconciles read-only, does NOT call send_message.
    *mode.lock().unwrap() = "criteria_changed";
    let Output::Card {
        card: Some(updated),
        record,
        outcome,
        ..
    } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Retry(Arc::clone(&shown), false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected stale retry");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(*send_count.lock().unwrap(), 1);
    assert!(record.as_ref().is_some_and(|r| r.key.is_some()));
    assert_ne!(updated, *shown);

    // 3. Round superseded -> Retry reconciles read-only, does NOT call send_message, UI hides Retry.
    *mode.lock().unwrap() = "superseded";
    let Output::Card {
        card: Some(superseded),
        record,
        outcome,
        ..
    } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Retry(Arc::new(updated), false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected stale retry on superseded round");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert_eq!(*send_count.lock().unwrap(), 1);
    let pending_rec = record.unwrap();
    let (tx, _rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(port), tx);
    state.you.card = Some(Arc::new(superseded));
    state.you.pending = Some(pending_from_record(&pending_rec));
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    let words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    assert!(!words.iter().any(|w| w == "Retry same reply"));
    assert!(words.iter().any(|w| w == "Check delivery"));
    assert!(words.iter().any(|w| w == "Discard local reply"));

    // 4. If the original send actually landed before the card became stale, Retry recovers Sent read-only.
    *mode.lock().unwrap() = "already_landed";
    let Output::Card {
        record, outcome, ..
    } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Retry(Arc::clone(&shown), false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap()
    else {
        panic!("expected reconciled sent");
    };
    assert_eq!(*send_count.lock().unwrap(), 1);
    assert!(matches!(
        outcome,
        Some(Outcome::Sent {
            effect: Some(Effect::Current),
            ..
        })
    ));
    assert!(record.is_none());

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn eligible_pending_retry_sends_same_key_and_access_or_missing_criteria_block_send() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let scenario = Arc::new(Mutex::new("eligible_drop"));
    let send_keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let (sc_srv, keys_srv) = (scenario.clone(), send_keys.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            let sc = *sc_srv.lock().unwrap();
            let reviewer = if sc == "wrong_reviewer" {
                Some("other-person")
            } else {
                Some("person")
            };
            Some((200, review_json("r1", None, reviewer)))
        }
        "/api/actions/open_task" => {
            let sc = *sc_srv.lock().unwrap();
            if sc == "missing_criteria" {
                Some((
                    200,
                    r#"{"ok":true,"data":{"task":{"id":"k","state":"review","reviewMessageId":"r1"}}}"#
                        .into(),
                ))
            } else {
                Some((
                    200,
                    r#"{"ok":true,"data":{"task":{"id":"k","title":"Trial","state":"review","reviewMessageId":"r1","doneWhen":[{"id":"d1","what":"Checks","by":"check","state":"met","how":"ci"}],"reasons":[]}}}"#
                        .into(),
                ))
            }
        }
        "/api/actions/send_message" => {
            let key = json(body)
                .unwrap()
                .get("clientKey")
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned();
            keys_srv.lock().unwrap().push(key.clone());
            if *sc_srv.lock().unwrap() == "eligible_drop" {
                None
            } else {
                Some((
                    200,
                    format!(
                        r#"{{"ok":true,"data":{{"message":{{"id":"v1","threadId":"t","senderId":"person","clientKey":"{key}","type":"verdict","deletedAt":null,"redactedAt":null,"payload":{{"decision":"approve","resolvesMessageId":"r1","verdictEffect":"current"}}}},"verdictEffect":"current","thread":{{"id":"t","deletedAt":null}}}}}}"#
                    ),
                ))
            }
        }
        _ => None,
    });

    let session = test_session(port);
    let client = test_client();

    // 1. Wrong designated reviewer cannot send and does not hit send_message.
    *scenario.lock().unwrap() = "wrong_reviewer";
    let Output::Card {
        card: Some(wrong_card),
        ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected wrong reviewer card");
    };
    assert!(!eligible(&wrong_card, "person", &Decision::Approve));
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::new(wrong_card), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected stale for wrong reviewer");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert!(send_keys.lock().unwrap().is_empty());

    // 2. Missing task criteria marks TaskContext::Unavailable and blocks send_message.
    *scenario.lock().unwrap() = "missing_criteria";
    let Output::Card {
        card: Some(no_criteria),
        ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected missing criteria card");
    };
    assert!(!no_criteria.has_current_review_material());
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::new(no_criteria), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected stale for missing criteria");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert!(send_keys.lock().unwrap().is_empty());

    // 3. Unchanged, eligible pending approval retries with the exact same clientKey and succeeds.
    *scenario.lock().unwrap() = "eligible_drop";
    let Output::Card {
        card: Some(shown), ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected eligible card");
    };
    let shown = Arc::new(shown);
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::clone(&shown), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected unknown send");
    };
    assert_eq!(outcome, Some(Outcome::Unknown));

    *scenario.lock().unwrap() = "eligible_ok";
    let Output::Card {
        record, outcome, ..
    } = Request::Card(("t".into(), "r1".into()), Action::Retry(shown, false))
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected retried card");
    };
    assert!(matches!(
        outcome,
        Some(Outcome::Sent {
            effect: Some(Effect::Current),
            ..
        })
    ));
    assert!(record.is_none());
    let keys = send_keys.lock().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn historical_navigation_blocks_standalone_earlier_round_and_returns_to_newer() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(1), cmd_tx);
    state.you.open = true;
    let standalone = |id: &str, prev: Option<&str>| Detail {
        thread_id: "t".into(),
        message_id: id.into(),
        sender_id: "author".into(),
        author_name: "Ada".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: None,
        content: Content::Review(asks::Review {
            evidence: String::new(),
            title: format!("Review {id}"),
            stage: None,
            reasoning: vec!["Check".into()],
            changed: vec![],
            flags: vec![],
            previous_review_id: prev.map(Into::into),
            reviewer: Some("person".into()),
            task_id: None,
            task_round: TaskRound::Standalone,
            context: TaskContext::None,
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
                id: "p".into(),
                label: "Email".into(),
                title: "Copy".into(),
                subject: None,
                to: None,
                body: format!("Body {id}"),
            }]),
        }),
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );

    // Open round 2 (standalone, current) -> Approve shown.
    rt.update(|s, tx| s.open_card(("t".into(), "r2".into()), tx));
    let Command::You(_, Request::Card(addr, Action::Open), reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected r2 open");
    };
    assert_eq!(addr, ("t".into(), "r2".into()));
    reply
        .send(Ok(Output::Card {
            card: Some(standalone("r2", Some("r1"))),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    rt.frame(1. / 60.);
    let words = |rt: &Runtime<State>| -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|el| !el.exiting)
            .filter_map(|el| el.text)
            .collect()
    };
    assert!(words(&rt).iter().any(|w| w == "Approve this version"));
    assert!(words(&rt).iter().any(|w| w == "Previous version"));

    // Navigate to previous version r1 -> Approve hidden, Next version shown, send blocked.
    rt.update(|s, tx| s.open_previous_card(("t".into(), "r1".into()), tx));
    let Command::You(_, Request::Card(addr, Action::Open), reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected r1 open");
    };
    assert_eq!(addr, ("t".into(), "r1".into()));
    reply
        .send(Ok(Output::Card {
            card: Some(standalone("r1", None)),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    rt.frame(1. / 60.);
    let r1_words = words(&rt);
    assert!(!r1_words.iter().any(|w| w == "Approve this version"));
    assert!(r1_words.iter().any(|w| w == "Next version"));
    assert!(
        r1_words
            .iter()
            .any(|w| w == "Earlier version — verdicts apply only to the current round.")
    );
    rt.update(|s, _| s.send_you(Decision::Approve));
    assert!(cmd_rx.try_recv().is_err());

    // Navigate back to r2 via Next version -> Approve restored.
    rt.update(|s, tx| s.open_next_card(tx));
    let Command::You(_, Request::Card(addr, Action::Open), reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected r2 reopen");
    };
    assert_eq!(addr, ("t".into(), "r2".into()));
    reply
        .send(Ok(Output::Card {
            card: Some(standalone("r2", Some("r1"))),
            record: None,
            resolution: None,
            outcome: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    rt.frame(1. / 60.);
    assert!(words(&rt).iter().any(|w| w == "Approve this version"));
    assert!(!words(&rt).iter().any(|w| w == "Next version"));

    fs::remove_dir_all(profile).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn element_comment_replays_same_key_and_rechecks_card() {
    let dir = tempfile::tempdir().unwrap();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mode = Arc::new(Mutex::new("drop_first"));
    let (recorded, m_srv) = (writes.clone(), mode.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            let input = json(body).unwrap();
            if let Some(key) = input.get("clientKey").and_then(Value::as_str) {
                if *m_srv.lock().unwrap() == "resolved_landed" {
                    return Some((
                        200,
                        format!(
                            r#"{{"ok":true,"data":{{"message":{{"id":"comment","type":"plain","threadId":"t","senderId":"person","clientKey":"{key}","redactedAt":null,"truncated":false,"payload":{{"anchor":{{"id":"{key}","review":"r","part":"p","label":"Save","spot":{{"kind":"element","selector":"button"}}}},"text":"Change button"}}}}}}}}"#
                        ),
                    ));
                }
                return Some((200, r#"{"ok":true,"data":{"message":null}}"#.into()));
            }
            let resolved = matches!(
                *m_srv.lock().unwrap(),
                "resolved_landed" | "resolved_unlanded"
            )
            .then_some(r#""2026-01-01T00:00:02Z""#)
            .unwrap_or("null");
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"resolution":{{"authorName":"Bob","summary":"Approved"}},"message":{{"id":"r","threadId":"t","senderId":"author","authorName":"Ada","createdAt":"now","resolvedAt":{resolved},"redactedAt":null,"truncated":false,"type":"review","payload":{{"title":"Check","reasoning":[],"parts":[{{"kind":"preview","label":"Page","title":"Demo","id":"p","url":"data:text/html,%3Cbutton%3ESave%3C/button%3E"}}]}}}}}}}}"#
                ),
            ))
        }
        "/api/actions/send_message" => {
            let mut rows = recorded.lock().unwrap();
            rows.push(body.to_string());
            if rows.len() == 1 {
                return None;
            }
            let input = json(body).unwrap();
            let anchor = input.get("anchor").unwrap();
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"thread":{{"id":"t","deletedAt":null}},"message":{{"id":"comment","type":"plain","threadId":"t","senderId":"person","clientKey":"key-12345","deletedAt":null,"redactedAt":null,"payload":{{"anchor":{anchor},"text":"Change button"}}}}}}}}"#
                ),
            ))
        }
        _ => panic!("unexpected path {path}"),
    });
    let session = test_session(port);
    let card = Arc::new(asks::read_message(&session.link, "t", "r").unwrap());
    let pin = crate::send::Pin {
        key: "key-12345".into(),
        review: "r".into(),
        part: "p".into(),
        point: crate::send::Point::Element {
            label: "Save".into(),
            selector: "button".into(),
        },
        text: "Change button".into(),
    };
    let send = |pin, retry, historical| {
        Request::Card(
            ("t".into(), "r".into()),
            Action::Comment(card.clone(), pin, retry, historical),
        )
        .run(dir.path(), &session, &test_client(), || true)
        .unwrap()
    };
    // 1. First attempt drops reply -> Unknown.
    assert!(matches!(
        send(pin.clone(), false, false),
        Output::Comment {
            receipt: Some(crate::send::Receipt::Unknown),
            ..
        }
    ));
    // 2. Retry on unchanged card sends exact same key & payload -> Sent.
    assert!(matches!(
        send(pin.clone(), true, false),
        Output::Comment {
            receipt: Some(crate::send::Receipt::Sent),
            ..
        }
    ));
    // 3. Historical send or missing part never calls send_message and reloads card as stale (receipt: None).
    assert!(matches!(
        send(pin.clone(), false, true),
        Output::Comment {
            receipt: None,
            card: Some(_),
            ..
        }
    ));
    let mut bad_part = pin.clone();
    bad_part.part = "missing".into();
    assert!(matches!(
        send(bad_part, false, false),
        Output::Comment {
            receipt: None,
            card: Some(_),
            ..
        }
    ));
    // 4. Card resolved after attempt 1 landed -> retry recovers Sent via read-only lookup without resending!
    *mode.lock().unwrap() = "resolved_landed";
    assert!(matches!(
        send(pin.clone(), true, false),
        Output::Comment {
            receipt: Some(crate::send::Receipt::Sent),
            card: Some(updated),
            ..
        } if updated.resolved_at.is_some()
    ));
    // 5. Card resolved and attempt 1 did NOT land -> retry does NOT resend, returns stale with resolved card!
    *mode.lock().unwrap() = "resolved_unlanded";
    assert!(matches!(
        send(pin.clone(), true, false),
        Output::Comment {
            receipt: None,
            card: Some(updated),
            resolution: Some(_),
        } if updated.resolved_at.is_some()
    ));
    // 6. First send on resolved card -> never sends, returns stale with resolved card!
    assert!(matches!(
        send(pin, false, false),
        Output::Comment {
            receipt: None,
            card: Some(updated),
            ..
        } if updated.resolved_at.is_some()
    ));
    stop_server(port, handle);
    let rows = writes.lock().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], rows[1]);
}

#[cfg(target_os = "macos")]
#[test]
fn pin_view_and_reload_preserve_uncertain_notice_and_block_stale_callbacks() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(1), cmd_tx);
    state.you.open = true;
    state.you.address = Some(("t".into(), "r1".into()));
    let make_card = |resolved: Option<&str>| Detail {
        thread_id: "t".into(),
        message_id: "r1".into(),
        sender_id: "author".into(),
        author_name: "Ada".into(),
        created_at: "now".into(),
        resolved_at: resolved.map(Into::into),
        resolution: resolved.map(|_| Resolution {
            author_name: "Bob".into(),
            summary: "Approved".into(),
        }),
        content: Content::Review(asks::Review {
            evidence: String::new(),
            title: "Embedded".into(),
            stage: None,
            reasoning: vec![],
            changed: vec![],
            flags: vec![],
            context: TaskContext::None,
            previous_review_id: None,
            reviewer: None,
            task_id: None,
            task_round: TaskRound::Standalone,
            material: ReviewMaterial::Parts(vec![
                asks::TextPart {
                    interactive: true,
                    page: Some("<button>First</button>".into()),
                    id: "p1".into(),
                    label: "Page 1".into(),
                    title: "Demo 1".into(),
                    subject: None,
                    to: None,
                    body: String::new(),
                },
                asks::TextPart {
                    interactive: false,
                    page: Some("<img src=\"data:image/png;base64,AA==\">".into()),
                    id: "img1".into(),
                    label: "Shot".into(),
                    title: "Image".into(),
                    subject: None,
                    to: None,
                    body: String::new(),
                },
            ]),
        }),
    };
    state.set_you_card(Some(make_card(None)));
    // Unbound session must hide Comment on element.
    state.status = Ok(Session {
        user: String::new(),
        ..test_session(1)
    });
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    assert!(rt.find("pin-p1").is_none());
    assert!(rt.find("pin-img1").is_none());

    // Mismatched card_owner must hide Comment on element.
    rt.update(|s, _| {
        s.status = Ok(Session {
            user: "other".into(),
            ..test_session(1)
        });
    });
    rt.frame(1. / 60.);
    assert!(rt.find("pin-p1").is_none());

    // Restore valid session, stage a selected element comment, test stale pin-send/pin-cancel guards.
    rt.update(|s, _| {
        s.status = Ok(test_session(1));
        s.you
            .annotations
            .set_test_selection("p1", "button", "First", "Fix label");
    });
    rt.frame(1. / 60.);
    let (sx, sy) = rt.find("pin-send").expect("send pin button");
    let (cx, cy) = rt.find("pin-cancel").expect("cancel pin button");

    // Stale pin-send and pin-cancel after account change must be ignored!
    rt.state.status = Ok(Session {
        user: "other".into(),
        ..test_session(1)
    });
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1. / 60.);
    assert!(cmd_rx.try_recv().is_err());
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1. / 60.);
    assert!(rt.state.you.annotations.pending_key().is_none());

    // Restore valid session and send cleanly -> sending=true!
    rt.update(|s, _| s.status = Ok(test_session(1)));
    rt.frame(1. / 60.);
    let (sx, sy) = rt.find("pin-send").expect("send pin button");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1. / 60.);
    assert!(
        rt.state.you.sending,
        "Action::Comment must mark sending=true"
    );
    let Command::You(_, Request::Card(_, Action::Comment(_, pin1, retry1, hist1)), reply1) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected first pin comment");
    };
    assert!(!retry1);
    assert!(!hist1);
    assert_eq!(
        rt.state.you.annotations.pending_key(),
        Some(pin1.key.as_str())
    );

    // A restart can happen before the worker reports delivery.
    let restore = |session, card| {
        let (tx, rx) = mpsc::channel();
        let mut fresh = state_for(profile.clone(), session, tx);
        fresh.you.open = true;
        fresh.you.address = Some(("t".into(), "r1".into()));
        fresh.set_you_card(Some(card));
        assert!(rx.try_recv().is_err());
        fresh.you.annotations.pending_key().map(str::to_owned)
    };
    assert_eq!(
        restore(test_session(1), make_card(None)),
        Some(pin1.key.clone())
    );
    let mut changed = make_card(None);
    if let Content::Review(review) = &mut changed.content {
        review.evidence = "new".into();
    }
    assert_eq!(restore(test_session(1), changed), None);
    assert_eq!(restore(test_session(1), make_card(Some("now"))), None);
    let mut other = test_session(1);
    other.user = "another".into();
    assert_eq!(restore(other, make_card(None)), None);
    let mut other = test_session(1);
    other.link.workspace = "another".into();
    assert_eq!(restore(other, make_card(None)), None);

    // Drop delivery -> Unknown.
    reply1
        .send(Ok(Output::Comment {
            receipt: Some(crate::send::Receipt::Unknown),
            card: None,
            resolution: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("Delivery uncertain. Retry sends the same comment.")
    );

    // Duplicate-safe reload (manual Refresh / Action::Open) with unchanged card preserves pending key AND notice!
    rt.update(|s, tx| {
        s.accept_you(
            Ok(Output::Card {
                card: Some(make_card(None)),
                record: None,
                resolution: None,
                outcome: None,
            }),
            false,
            tx,
        );
    });
    assert_eq!(
        rt.state.you.annotations.pending_key(),
        Some(pin1.key.as_str())
    );
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("Delivery uncertain. Retry sends the same comment.")
    );

    // Retry sends EXACT SAME key with retry=true!
    rt.frame(1. / 60.);
    let (sx, sy) = rt.find("pin-send").expect("retry pin button");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1. / 60.);
    let Command::You(_, Request::Card(_, Action::Comment(_, pin2, retry2, _)), reply2) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected retry pin comment");
    };
    assert!(retry2);
    assert_eq!(pin2.key, pin1.key);
    reply2
        .send(Ok(Output::Comment {
            receipt: Some(crate::send::Receipt::Unknown),
            card: None,
            resolution: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));

    // Canceling an uncertain comment clears pending and replaces the stale uncertain notice.
    rt.frame(1. / 60.);
    let (cx, cy) = rt.find("pin-cancel").expect("cancel pin button");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1. / 60.);
    assert!(rt.state.you.annotations.pending_key().is_none());
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("Comment canceled. An earlier attempt may already have arrived.")
    );

    assert_eq!(restore(test_session(1), make_card(None)), None);

    // Background refresh replacing card while a comment is pending updates notice instead of leaving stale retry notice.
    rt.update(|s, _| {
        s.you
            .annotations
            .set_test_selection("p1", "button", "First", "Fix label");
    });
    rt.frame(1. / 60.);
    let (sx, sy) = rt.find("pin-send").expect("send pin button");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1. / 60.);
    let Command::You(_, Request::Card(_, Action::Comment(..)), reply3) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected pin send");
    };
    reply3
        .send(Ok(Output::Comment {
            receipt: Some(crate::send::Receipt::Unknown),
            card: None,
            resolution: None,
        }))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_you(tx)));
    rt.update(|s, tx| {
        s.accept_you(
            Ok(Output::Card {
                card: Some(make_card(Some("2026-01-01T00:00:02Z"))),
                record: None,
                resolution: Some(Resolution {
                    author_name: "Bob".into(),
                    summary: "Approved".into(),
                }),
                outcome: None,
            }),
            true,
            tx,
        );
    });
    assert!(rt.state.you.annotations.pending_key().is_none());
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("This request changed. Your earlier comment may already have arrived.")
    );

    // follow_element targeting a non-preview ("image") part reports unavailable, and Err(Problem::Read) clears follow_element.
    rt.update(|s, tx| {
        s.follow_element(("t".into(), "r1".into()), "img1".into(), "img".into(), tx);
        assert!(s.you.follow_element.is_some());
        s.accept_you(
            Ok(Output::Card {
                card: Some(make_card(None)),
                record: None,
                resolution: None,
                outcome: None,
            }),
            false,
            tx,
        );
        assert!(s.you.follow_element.is_none());
        assert!(s.you.preview.is_none());
        assert_eq!(
            s.you.notice.as_deref(),
            Some("This preview is unavailable.")
        );

        s.follow_element(("t".into(), "r1".into()), "p1".into(), "button".into(), tx);
        assert!(s.you.follow_element.is_some());
        s.accept_you(Err(Problem::Read), false, tx);
        assert!(
            s.you.follow_element.is_none(),
            "failed open left stale follow_element armed"
        );
    });

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn supported_multipart_reviews_send_verdicts_without_preview_click_and_refuse_changed_or_bad_targets()
 {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    DirBuilder::new().mode(0o700).create(&profile).unwrap();
    let scenario = Arc::new(Mutex::new("current"));
    let sent_bodies = Arc::new(Mutex::new(Vec::<String>::new()));
    let (sc_srv, sent_srv) = (scenario.clone(), sent_bodies.clone());
    let (port, handle) = serve(move |path, body| match path {
        "/api/reads/read_message" => {
            let sc = *sc_srv.lock().unwrap();
            let payload = match sc {
                "reordered" => {
                    r##"{"flags":[{"says":"Contrast","spot":{"selector":"#cta","kind":"element"},"label":"CTA","part":"p1","id":"f1"}],"reasoning":["Inspect"],"reviewer":"person","parts":[{"url":"data:text/html,%3Ch1%3Ev1%3C/h1%3E","title":"Hero","label":"Page","id":"p1","kind":"preview"},{"url":"data:image/png;base64,iVBORw0KGgo=","alt":"Hero","title":"Mobile","label":"Shot","id":"i1","kind":"image"},{"files":[{"hunks":[{"lines":[{"text":"new","n":1,"op":"add"}]}],"path":"a.rs"}],"title":"Fix","label":"Diff","id":"c1","kind":"code"}],"title":"Landing"}"##
                }
                "changed_flag" => {
                    r##"{"title":"Landing","reasoning":["Inspect"],"reviewer":"person","parts":[{"kind":"preview","id":"p1","label":"Page","title":"Hero","url":"data:text/html,%3Ch1%3Ev1%3C/h1%3E"},{"kind":"image","id":"i1","label":"Shot","title":"Mobile","alt":"Hero","url":"data:image/png;base64,iVBORw0KGgo="},{"kind":"code","id":"c1","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"new"}]}]}]}],"flags":[{"id":"f1","part":"p1","label":"CTA","spot":{"kind":"element","selector":"#other"},"says":"Contrast"}]}"##
                }
                "bad_target" => {
                    r##"{"title":"Landing","reasoning":["Inspect"],"reviewer":"person","parts":[{"kind":"code","id":"c1","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"new"}]}]}]}],"flags":[{"id":"f1","part":"c1","label":"Line","spot":{"kind":"line","file":"a.rs","line":99},"says":"Missing"}]}"##
                }
                _ => {
                    r##"{"title":"Landing","reasoning":["Inspect"],"reviewer":"person","parts":[{"kind":"preview","id":"p1","label":"Page","title":"Hero","url":"data:text/html,%3Ch1%3Ev1%3C/h1%3E"},{"kind":"image","id":"i1","label":"Shot","title":"Mobile","alt":"Hero","url":"data:image/png;base64,iVBORw0KGgo="},{"kind":"code","id":"c1","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"new"}]}]}]}],"flags":[{"id":"f1","part":"p1","label":"CTA","spot":{"kind":"element","selector":"#cta"},"says":"Contrast"}]}"##
                }
            };
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"message":{{"id":"r1","threadId":"t","senderId":"author","authorName":"Ada","createdAt":"2026-01-01T00:00:00Z","resolvedAt":null,"redactedAt":null,"truncated":false,"type":"review","payload":{payload}}}}}}}"#
                ),
            ))
        }
        "/api/actions/send_message" => {
            sent_srv.lock().unwrap().push(body.to_owned());
            let parsed = json(body).unwrap();
            let key = parsed.get("clientKey").unwrap().as_str().unwrap();
            let mut verdict = parsed.get("verdict").unwrap().as_object().unwrap().to_vec();
            verdict.push(("verdictEffect".into(), "standalone".into()));
            Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"message":{{"id":"v1","threadId":"t","senderId":"person","clientKey":"{key}","type":"verdict","deletedAt":null,"redactedAt":null,"payload":{}}},"verdictEffect":"standalone","thread":{{"id":"t","deletedAt":null}}}}}}"#,
                    Value::Object(verdict)
                ),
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
        panic!("expected multipart review");
    };
    let shown = Arc::new(shown);

    // 1. Changed flag target between Open and Send refuses without calling send_message.
    *scenario.lock().unwrap() = "changed_flag";
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::clone(&shown), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected stale on changed flag");
    };
    assert_eq!(outcome, Some(Outcome::Stale));
    assert!(sent_bodies.lock().unwrap().is_empty());

    // 2. Same logical evidence with reordered JSON keys allows Approve without opening preview.
    *scenario.lock().unwrap() = "reordered";
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(Arc::clone(&shown), Decision::Approve, false),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected approve sent");
    };
    assert!(matches!(
        outcome,
        Some(Outcome::Sent {
            effect: Some(Effect::Standalone),
            ..
        })
    ));
    assert_eq!(sent_bodies.lock().unwrap().len(), 1);

    // 3. Explicit Reject with reason also succeeds without opening preview.
    let Output::Card { outcome, .. } = Request::Card(
        ("t".into(), "r1".into()),
        Action::Send(
            Arc::clone(&shown),
            Decision::Reject("Tighten spacing".into()),
            false,
        ),
    )
    .run(&profile, &session, &client, || true)
    .unwrap() else {
        panic!("expected reject sent");
    };
    assert!(matches!(outcome, Some(Outcome::Sent { .. })));
    assert_eq!(sent_bodies.lock().unwrap().len(), 2);

    // 4. Broken flag target renders Unsupported notice, hides verdict buttons, and blocks Send.
    *scenario.lock().unwrap() = "bad_target";
    let Output::Card {
        card: Some(bad_card),
        ..
    } = Request::Card(("t".into(), "r1".into()), Action::Open)
        .run(&profile, &session, &client, || true)
        .unwrap()
    else {
        panic!("expected unsupported card");
    };
    assert!(!bad_card.has_current_review_material());
    let (tx, _rx) = mpsc::channel();
    let mut state = state_for(profile.clone(), test_session(port), tx);
    state.set_you_card(Some(bad_card));
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    let words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    assert!(words.iter().any(|w| w
        == "This review has material that can’t be shown. Ask the author for an embedded copy."));
    assert!(!words.iter().any(|w| w == "Approve this version"));
    assert!(!words.iter().any(|w| w == "Reject this version"));

    stop_server(port, handle);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn workspace_mismatch_hides_and_blocks_verdict_controls() {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut state = state_for(std::env::temp_dir(), test_session(1), cmd_tx);
    state.you.open = true;
    state.you.address = Some(("t".into(), "r1".into()));
    state.set_you_card(Some(Detail {
        thread_id: "t".into(),
        message_id: "r1".into(),
        sender_id: "author".into(),
        author_name: "Ada".into(),
        created_at: "now".into(),
        resolution: None,
        resolved_at: None,
        content: Content::Review(asks::Review {
            evidence: String::new(),
            title: "Check".into(),
            stage: None,
            reasoning: vec!["Verify".into()],
            changed: vec![],
            flags: vec![],
            previous_review_id: None,
            reviewer: Some("person".into()),
            task_id: None,
            task_round: TaskRound::Standalone,
            context: TaskContext::None,
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: false,
                page: None,
                id: "p".into(),
                label: "Copy".into(),
                title: "Draft".into(),
                subject: None,
                to: None,
                body: "Body".into(),
            }]),
        }),
    }));

    // Switch workspace while keeping the same user ID -> verdict controls must hide & send must block.
    let mut other_ws = test_session(1);
    other_ws.link.workspace = "other-ws".into();
    state.status = Ok(other_ws);
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 1200.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    let words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    assert!(!words.iter().any(|w| w == "Approve this version"));
    assert!(!words.iter().any(|w| w == "Reject this version"));
    rt.update(|s, _| s.send_you(Decision::Approve));
    assert!(cmd_rx.try_recv().is_err());

    // Pending retry is also hidden and blocked under workspace mismatch.
    rt.update(|s, _| {
        s.you.pending = Some(Pending {
            label: "Approve".into(),
            decision: Some(Decision::Approve),
        });
    });
    rt.frame(1. / 60.);
    let retry_words: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect();
    assert!(!retry_words.iter().any(|w| w == "Retry same reply"));
    rt.update(|s, _| s.retry_you());
    assert!(cmd_rx.try_recv().is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn flag_reply_keeps_author_target_and_retries_same_message() {
    for (part, spot) in [
        (
            r#"{"kind":"text","id":"p","label":"Copy","title":"Note","body":"Hi 🦀"}"#,
            r#"{"kind":"range","start":0,"end":5}"#,
        ),
        (
            r#"{"kind":"code","id":"p","label":"Diff","title":"Fix","files":[{"path":"a.rs","hunks":[{"lines":[{"op":"add","n":1,"text":"new"}]}]}]}"#,
            r#"{"kind":"line","file":"a.rs","line":1,"removed":false}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let recorded = writes.clone();
        let (port, handle) = serve(move |path, body| match path {
            "/api/reads/read_message" if body.contains("clientKey") => {
                Some((200, r#"{"ok":true,"data":{"message":null}}"#.into()))
            }
            "/api/reads/read_message" => Some((
                200,
                format!(
                    r#"{{"ok":true,"data":{{"message":{{"id":"r","threadId":"t","senderId":"author","authorName":"Ada","createdAt":"now","resolvedAt":null,"redactedAt":null,"truncated":false,"type":"review","payload":{{"title":"Check","reasoning":[],"parts":[{part}],"flags":[{{"part":"p","id":"original","label":"Here","spot":{spot},"says":"Check"}}]}}}}}}}}"#
                ),
            )),
            "/api/actions/send_message" => {
                let mut rows = recorded.lock().unwrap();
                rows.push(body.to_string());
                if rows.len() == 1 {
                    return None;
                }
                let input = json(body).unwrap();
                let anchor = input.get("anchor").unwrap();
                Some((
                    200,
                    format!(
                        r#"{{"ok":true,"data":{{"thread":{{"id":"t","deletedAt":null}},"message":{{"id":"comment","type":"plain","threadId":"t","senderId":"person","clientKey":"key-12345","deletedAt":null,"redactedAt":null,"payload":{{"anchor":{anchor},"text":"Change button"}}}}}}}}"#
                    ),
                ))
            }
            _ => panic!("unexpected path {path}"),
        });
        let session = test_session(port);
        let card = Arc::new(asks::read_message(&session.link, "t", "r").unwrap());
        let Content::Review(review) = &card.content else {
            panic!()
        };
        let pin = crate::send::Pin {
            key: "key-12345".into(),
            review: "r".into(),
            part: "p".into(),
            point: crate::send::Point::Flag(review.flags[0].clone()),
            text: "Change button".into(),
        };
        let send = |pin, retry, historical| {
            Request::Card(
                ("t".into(), "r".into()),
                Action::Comment(card.clone(), pin, retry, historical),
            )
            .run(dir.path(), &session, &test_client(), || true)
            .unwrap()
        };
        // 1. First attempt drops reply -> Unknown.
        assert!(matches!(
            send(pin.clone(), false, false),
            Output::Comment {
                receipt: Some(crate::send::Receipt::Unknown),
                ..
            }
        ));
        // 2. Retry on unchanged card sends exact same key & payload -> Sent.
        assert!(matches!(
            send(pin.clone(), true, false),
            Output::Comment {
                receipt: Some(crate::send::Receipt::Sent),
                ..
            }
        ));
        // A review that changed after it was shown, or lost its round, takes no flag reply.
        let mut old = asks::read_message(&session.link, "t", "r").unwrap();
        let Content::Review(review) = &mut old.content else {
            panic!()
        };
        review.evidence.push(' ');
        assert!(matches!(
            Request::Card(
                ("t".into(), "r".into()),
                Action::Comment(Arc::new(old), pin.clone(), false, false),
            )
            .run(dir.path(), &session, &test_client(), || true)
            .unwrap(),
            Output::Comment { receipt: None, .. }
        ));
        let mut linked = asks::read_message(&session.link, "t", "r").unwrap();
        for (current, allowed) in [("r", true), ("r2", false)] {
            let Content::Review(review) = &mut linked.content else {
                panic!()
            };
            review.task_id = Some("task".into());
            review.context = TaskContext::Loaded(vec![]);
            review.task_round = TaskRound::Linked {
                review_message_id: Some(current.into()),
            };
            assert_eq!(pins::allowed_point(&linked, "p", Some(&pin.point)), allowed);
        }
        let mut changed = pin;
        if let crate::send::Point::Flag(f) = &mut changed.point {
            f.id = "other".into()
        }
        assert!(matches!(
            send(changed, false, false),
            Output::Comment { receipt: None, .. }
        ));
        stop_server(port, handle);
        let rows = writes.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], rows[1]);
        let request = json(&rows[0]).unwrap();
        assert_eq!(
            request.get("clientKey").and_then(Value::as_str),
            Some("key-12345")
        );
        let anchor = request.get("anchor").unwrap();
        assert_eq!(anchor.get("id").and_then(Value::as_str), Some("original"));
        assert_eq!(anchor.get("review").and_then(Value::as_str), Some("r"));
        assert_eq!(
            anchor.get("spot").unwrap(),
            &asks::canonical(&json(spot).unwrap())
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn flag_reply_and_conversation_clicks_keep_target_key_and_verdict_note() {
    let profile = tempfile::tempdir().unwrap();
    let posts = Arc::new(Mutex::new(Vec::new()));
    let recorded = posts.clone();
    let (port, handle) = serve(move |path, body| {
        match path {
        "/api/reads/read_message" => Some((
            200,
            r#"{"ok":true,"data":{"message":{"id":"r","threadId":"t","senderId":"author","authorName":"Ada","createdAt":"now","resolvedAt":null,"redactedAt":null,"truncated":false,"type":"review","payload":{"title":"Check","reasoning":[],"parts":[{"kind":"text","id":"p","label":"Copy","title":"Note","body":"Hi there"}],"flags":[{"id":"f1","part":"p","label":"Start","spot":{"kind":"range","start":0,"end":2},"says":"Tone"},{"id":"f2","part":"p","label":"End","says":"Length"}]}}}}"#.into(),
        )),
        "/api/reads/read_thread_window" => {
            assert_eq!(json(body).unwrap().get("around").and_then(Value::as_str), Some("r"));
            Some((
                200,
                r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"Thread"},"rows":[{"id":"r","threadId":"t","createdAt":"now","type":"review","payload":{"title":"Check"}}]}}"#.into(),
            ))
        }
        "/api/actions/send_message" => {
            recorded.lock().unwrap().push(body.to_owned());
            None
        }
        _ => panic!("unexpected path {path}"),
    }
    });
    let session = test_session(port);
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let mut rt = Runtime::new(
        state_for(profile.path().into(), session.clone(), cmd_tx),
        |s, _| {
            let base = col().w_full().h_full();
            if s.you.open {
                view(s, base)
            } else {
                crate::reader::view(s, base)
            }
        },
        (720., 1600.),
        Env::new(false, 2.),
    );
    // Runs every queued command the way the app worker does, then lets the screen take the replies.
    let work = |rt: &mut Runtime<State>| {
        let mut reads = Vec::new();
        while let Ok(command) = cmd_rx.try_recv() {
            match command {
                Command::You(session, request, reply) => {
                    let _ =
                        reply.send(request.run(profile.path(), &session, &test_client(), || true));
                }
                Command::Read(session, query, reply) => {
                    let _ = reply.send(query.load(&test_client(), &session.link));
                    reads.push(query);
                }
                _ => panic!("unexpected command"),
            }
        }
        rt.update(|s, tx| {
            s.poll_you(tx);
            s.poll_reader(tx);
        });
        rt.frame(1. / 60.);
        reads
    };
    let click = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    };
    let write = |rt: &mut Runtime<State>, value: &str| {
        rt.ime(rune::Ime::Commit(value.into()));
        rt.frame(1. / 60.);
    };
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    };

    rt.update(|s, tx| s.open_card(("t".into(), "r".into()), tx));
    work(&mut rt);
    click(&mut rt, "request-input");
    write(&mut rt, "Needs work");
    assert_eq!(rt.state.you.edit.text, "Needs work");

    // The conversation opens at this review, and its timeline leads back to the unsent note.
    click(&mut rt, "review-conversation");
    assert!(!rt.state.you.open);
    let reads = work(&mut rt);
    assert_eq!(
        reads,
        [crate::reader::Query::Window(
            "t".into(),
            crate::reader::Window::Match("r".into())
        )]
    );
    assert_eq!(focused(&rt).as_deref(), Some("recent"));
    click(&mut rt, "open-request-r");
    assert!(rt.state.you.open);
    work(&mut rt);
    assert_eq!(rt.state.you.edit.text, "Needs work");

    // Two flags share a part; the clicked one is the target.
    click(&mut rt, "flag-reply-f1");
    assert_eq!(focused(&rt).as_deref(), Some("pin-text"));
    write(&mut rt, "Why?");
    rt.update(|s, tx| s.close_you(tx));
    rt.update(|s, tx| s.open_card(("t".into(), "r".into()), tx));
    work(&mut rt);
    assert!(rt.find("pin-text").is_some());
    assert!(posts.lock().unwrap().is_empty());
    click(&mut rt, "review-conversation");
    assert!(!rt.state.you.open);
    work(&mut rt);
    click(&mut rt, "open-request-r");
    work(&mut rt);
    assert!(rt.state.you.open);
    click(&mut rt, "pin-send");
    work(&mut rt);
    let key = rt.state.you.annotations.pending_key().unwrap().to_owned();

    rt.update(|s, tx| s.close_you(tx));
    rt.update(|s, tx| s.open_card(("t".into(), "r".into()), tx));
    work(&mut rt);
    assert_eq!(posts.lock().unwrap().len(), 1);
    click(&mut rt, "review-conversation");
    assert!(!rt.state.you.open);
    work(&mut rt);
    click(&mut rt, "open-request-r");
    work(&mut rt);
    assert!(rt.state.you.open);
    assert_eq!(rt.state.you.annotations.pending_key(), Some(key.as_str()));
    click(&mut rt, "pin-send");
    work(&mut rt);

    let sent = posts.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
    let body = json(&sent[0]).unwrap();
    assert_eq!(body.get("text").and_then(Value::as_str), Some("Why?"));
    assert!(body.get("verdict").is_none());
    assert_eq!(
        body.get("clientKey").and_then(Value::as_str),
        Some(key.as_str())
    );
    assert_eq!(
        asks::canonical(body.get("anchor").unwrap()),
        asks::canonical(
            &json(r#"{"id":"f1","review":"r","part":"p","label":"Start","spot":{"kind":"range","start":0,"end":2}}"#).unwrap()
        )
    );
    assert_eq!(rt.state.you.edit.text, "Needs work");
    rt.update(|s, tx| s.received_pin(Some(crate::send::Receipt::Sent), None, None, tx));
    rt.update(|s, tx| s.close_you(tx));
    rt.update(|s, tx| s.open_card(("t".into(), "r".into()), tx));
    work(&mut rt);
    assert!(rt.find("pin-text").is_none());
    assert_eq!(rt.state.you.edit.text, "Needs work");
    drop(sent);
    stop_server(port, handle);
}

#[cfg(target_os = "macos")]
#[test]
fn saved_comment_survives_reload_but_not_denial_and_never_loses_its_key() {
    use crate::send::Receipt;
    let profile = tempfile::tempdir().unwrap();
    let make_card = |author: &str| Detail {
        thread_id: "t".into(),
        message_id: "r".into(),
        sender_id: "author".into(),
        author_name: author.into(),
        created_at: "now".into(),
        resolved_at: None,
        resolution: None,
        content: Content::Review(asks::Review {
            evidence: "same".into(),
            title: "Embedded".into(),
            stage: None,
            reasoning: vec![],
            changed: vec![],
            flags: vec![],
            context: TaskContext::None,
            previous_review_id: None,
            reviewer: None,
            task_id: None,
            task_round: TaskRound::Standalone,
            material: ReviewMaterial::Parts(vec![asks::TextPart {
                interactive: true,
                page: Some("<button>First</button>".into()),
                id: "p".into(),
                label: "Page".into(),
                title: "Demo".into(),
                subject: None,
                to: None,
                body: String::new(),
            }]),
        }),
    };
    let loaded = |author: &str| {
        Ok(Output::Card {
            card: Some(make_card(author)),
            record: None,
            resolution: None,
            outcome: None,
        })
    };
    // Each app stands for a restart on the same profile.
    let app = || {
        let (tx, rx) = mpsc::channel();
        let mut state = state_for(profile.path().into(), test_session(1), tx);
        state.you.open = true;
        state.you.address = Some(("t".into(), "r".into()));
        let mut rt = Box::new(Runtime::new(
            state,
            |s: &State, _: &mut _| view(s, col().w_full().h_full()),
            (720., 1200.),
            Env::new(false, 2.),
        ));
        rt.frame(1. / 60.);
        (rt, rx)
    };
    let send = |rt: &mut Runtime<State>, rx: &Receiver<Command>| {
        rt.frame(1. / 60.);
        let (x, y) = rt.find("pin-send").expect("send");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        loop {
            match rx.try_recv().expect("comment request") {
                Command::You(_, Request::Card(_, Action::Comment(_, pin, retry, _)), reply) => {
                    break (pin, retry, reply);
                }
                _ => continue,
            }
        }
    };
    let answer = |rt: &mut Runtime<State>, reply: Reply, receipt, card| {
        reply
            .send(Ok(Output::Comment {
                receipt,
                card,
                resolution: None,
            }))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_you(tx)));
        rt.frame(1. / 60.);
    };
    let type_comment = |rt: &mut Runtime<State>, text: &str| {
        rt.update(|s, tx| {
            s.you
                .annotations
                .set_test_selection("p", "button", "First", text);
            s.poll_you(tx);
        });
    };
    let shown = |rt: &mut Runtime<State>| {
        rt.frame(1. / 60.);
        rt.find("pin-text").is_some()
    };

    // Deleting all the text forgets the saved comment.
    let (mut rt, _rx) = app();
    rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
    type_comment(&mut rt, "Draft");
    let (mut again, _rx2) = app();
    again.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
    assert!(shown(&mut again));
    assert!(again.state.you.annotations.pending_key().is_none());
    again.update(|s, _| s.you.annotations.clear_test_text());
    again.update(|s, tx| {
        s.poll_you(tx);
    });
    let (mut rt, rx) = app();
    rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
    assert!(!shown(&mut rt));

    // The card moved on around identical evidence: the uncertain comment stays, with its key.
    type_comment(&mut rt, "Fix label");
    let (first, retry, reply) = send(&mut rt, &rx);
    assert!(!retry);
    answer(&mut rt, reply, Some(Receipt::Unknown), None);
    let (_, retry, reply) = send(&mut rt, &rx);
    assert!(retry);
    answer(&mut rt, reply, None, Some(make_card("Ada Renamed")));
    assert_eq!(
        rt.state.you.annotations.pending_key(),
        Some(first.key.as_str())
    );

    // First load after a restart fails, then a background read succeeds: retry must be usable.
    let (mut rt, rx) = app();
    rt.update(|s, tx| {
        s.accept_you(Err(Problem::Read), false, tx);
        s.accept_you(loaded("Ada"), true, tx);
    });
    let (again, retry, reply) = send(&mut rt, &rx);
    assert!(retry);
    assert_eq!(again, first);

    // The server denies the comment: it is gone after reopening too.
    answer(&mut rt, reply, Some(Receipt::Denied), None);
    assert!(!shown(&mut rt));
    let (mut rt, _rx) = app();
    rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
    assert!(!shown(&mut rt));

    // The review is denied, with the comment on screen or before it was ever shown again.
    for on_screen in [true, false] {
        let (mut rt, _rx) = app();
        rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
        type_comment(&mut rt, "Secret");
        let (mut denied, _rx2) = app();
        let target = if on_screen { &mut rt } else { &mut denied };
        target.update(|s, tx| {
            s.accept_you(Ok(Output::Denied(("t".into(), "r".into()))), true, tx);
        });
        let (mut rt, _rx) = app();
        rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
        assert!(!shown(&mut rt), "denied comment restored ({on_screen})");
    }

    // A save failure is shown, then goes away once saving works.
    let (mut rt, _rx) = app();
    rt.update(|s, tx| s.accept_you(loaded("Ada"), false, tx));
    let dir = profile.path().join("review-comments");
    fs::remove_dir_all(&dir).unwrap();
    fs::write(&dir, b"file").unwrap();
    type_comment(&mut rt, "Keep");
    assert_eq!(
        rt.state.you.notice.as_deref(),
        Some("Couldn’t save comment.")
    );
    fs::remove_file(&dir).unwrap();
    rt.update(|s, tx| {
        s.poll_you(tx);
    });
    assert_eq!(rt.state.you.notice, None);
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
        rt.update(|s, tx| s.open_card(addr.clone(), tx));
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
        // Closing the lid can lock the screen first, so the review is suspended twice.
        for event in [ScreenLocked, WillSleep] {
            rt.update(|s, tx| crate::power(s, event, tx));
            assert!(matches!(requests.try_recv(), Ok(Command::Visible(false))));
            assert!(rt.state.you.card.is_none());
        }
        rt.update(|s, tx| crate::power(s, DidWake { user: false }, tx));
        assert!(requests.try_recv().is_err());
        rt.update(|s, tx| crate::power(s, DidWake { user: true }, tx));
        assert!(matches!(requests.try_recv(), Ok(Command::Visible(true))));
        session.link.boot = "restart".into();
        match change {
            "account" => session.user = "new".into(),
            "workspace" => session.link.workspace = "new".into(),
            _ => {}
        }
        updates.send((Ok(session), None, false)).unwrap();
        rt.update(|s, tx| {
            crate::poll(s, 0., tx);
        });
        match requests.try_recv().unwrap() {
            Command::You(_, Request::Card(a, Action::Open), _) if change == "same" => {
                assert_eq!(a, addr)
            }
            Command::You(_, Request::List(None), _) if change != "same" => {
                assert!(rt.state.you.address.is_none())
            }
            _ => panic!("wrong resume target for {change}"),
        }
        assert!(requests.try_recv().is_err());
    }
}
