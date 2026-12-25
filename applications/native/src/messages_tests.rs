use super::*;
use crate::{
    app::Session,
    draft::{Record, new_key},
    local::Connection,
    reader::{Page, Reader},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use rune_http::{ClientConfig, ProxyConfig};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

fn no_proxy_client() -> Client {
    Client::with_config(ClientConfig::new().proxy(ProxyConfig::None))
}

fn session_on(port: u16) -> Session {
    Session {
        link: Connection {
            workspace: "w".into(),
            boot: "b".into(),
            endpoint: crate::local::Endpoint::Local(port),
            key: "test-key".into(),
        },
        user: "person".into(),
    }
}

fn read_row(id: &str, text: &str, extra_payload: &str) -> String {
    let extra = if extra_payload.is_empty() {
        String::new()
    } else {
        format!(",{extra_payload}")
    };
    format!(
        r#"{{"id":"{id}","threadId":"thread","senderId":"person","authorName":"Person","createdAt":"2026-01-01T00:00:00Z","resolvedAt":null,"redactedAt":null,"truncated":false,"version":"v-{text}","type":"plain","payload":{{"text":"{text}"{extra}}}}}"#
    )
}

fn save_ack(id: &str, text: &str, extra_payload: &str) -> String {
    let extra = if extra_payload.is_empty() {
        String::new()
    } else {
        format!(",{extra_payload}")
    };
    format!(
        r#"{{"ok":true,"data":{{"message":{{"id":"{id}","threadId":"thread","senderId":"person","type":"plain","clientKey":"k1","resolvedAt":null,"deletedAt":null,"redactedAt":null,"createdAt":"2026-01-01T00:00:00Z","payload":{{"text":"{text}"{extra}}}}},"thread":{{"id":"thread","deletedAt":null}}}}}}"#
    )
}

fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let request_line = line.trim_end().to_owned();
    let mut length = 0;
    let mut authed = false;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        authed |= line.eq_ignore_ascii_case("X-API-Key: test-key\r\n");
    }
    assert!(authed, "missing X-API-Key header");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (request_line, String::from_utf8(body).unwrap())
}

fn write_http(stream: &mut std::net::TcpStream, status: u16, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn run_script(
    responses: Vec<(&'static str, Option<(u16, String)>)>,
    call: impl FnOnce(Session) -> Outcome,
) -> (Outcome, usize) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let server = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        for (expected_path, reply) in responses {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("expected request for {expected_path}: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let (line, sent) = read_http_request(&mut stream);
            if expected_path.ends_with("send_message") {
                assert!(sent.contains(r#""version":"v-"#), "{sent}");
            }
            assert_eq!(line, format!("POST {expected_path} HTTP/1.1"));
            if let Some((status, body)) = reply {
                write_http(&mut stream, status, &body);
            } else {
                drop(stream);
            }
        }
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "unexpected extra HTTP request"
        );
    });
    let outcome = call(session_on(port));
    server.join().unwrap();
    (outcome, hits.load(Ordering::SeqCst))
}

fn test_state(
    profile: std::path::PathBuf,
    session: Session,
    commands: Sender<Command>,
    rows_json: &str,
) -> State {
    let page = Page::parse(
        json(&format!(
            r#"{{"thread":{{"id":"thread","computedTitle":"Thread"}},"rows":[{rows_json}]}}"#
        ))
        .unwrap(),
        "thread",
    )
    .unwrap();
    let mut state = State {
        look: Default::default(),
        lost: false,
        profile,
        status: Ok(session),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: Some(commands),
        updates: None,
        reader: Reader::test_thread_with(page),
        find: Default::default(),
        conversation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        composer: Default::default(),
        messages: Default::default(),
        navigation: Default::default(),
        delivery: None,
    };
    state.open_composer("thread");
    state
}

fn focused_key(rt: &Runtime<State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused && !el.exiting)
        .and_then(|el| el.key)
}

fn element_text(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
        .and_then(|el| el.text)
}

fn has_element(rt: &Runtime<State>, key: &str) -> bool {
    rt.elements()
        .into_iter()
        .any(|el| el.key.as_deref() == Some(key) && !el.exiting)
}

#[test]
fn own_plain_whitelist_allows_mentions_and_refuses_lossy_or_foreign_rows() {
    let plain = json(&read_row("m", "hello", "")).unwrap();
    assert!(preview_editable(&plain, "person"));
    assert!(!preview_editable(&plain, "other"));
    assert!(!preview_editable(&plain, ""));
    let snap = parse_editable_message(&plain, "thread", "m", "person").unwrap();
    assert_eq!(snap.text, "hello");
    assert_eq!(snap.version, "v-hello");
    let unversioned =
        json(&read_row("m", "hello", "").replace(r#""version":"v-hello","#, "")).unwrap();
    assert!(matches!(
        parse_editable_message(&unversioned, "thread", "m", "person"),
        Err(ParseFailure::Unexpected)
    ));

    // Own plain message with markdown format + mention refs is editable; preview can be truncated.
    let mention_ref = r#""format":"markdown","refs":[{"kind":"mention","identityId":"a1","displayName":"Ada","sourceText":"@Ada"}]"#;
    let with_mentions = json(&read_row("m", "Hi @Ada", mention_ref)).unwrap();
    assert!(preview_editable(&with_mentions, "person"));
    let truncated_preview = json(&read_row("m", "long...", "").replace("false", "true")).unwrap();
    assert!(preview_editable(&truncated_preview, "person"));
    assert!(matches!(
        parse_editable_message(&truncated_preview, "thread", "m", "person"),
        Err(ParseFailure::Unexpected)
    ));
    let mention_snap = parse_editable_message(&with_mentions, "thread", "m", "person").unwrap();
    assert_eq!(mention_snap.text, "Hi @Ada");

    // Every lossy or unsupported payload field must be refused.
    for extra in [
        r#""format":"html""#,
        r#""huddle":"h1""#,
        r#""anchor":{"quote":"x"}"#,
        r#""change":{"from":"a","to":"b"}"#,
        r#""toolCalls":[]"#,
        r#""notice":{"kind":"provider_error"}"#,
        r#""refs":[{"kind":"document","id":"d1"}]"#,
        r#""refs":[{"kind":"mention","identityId":"","displayName":"Ada","sourceText":"@Ada"}]"#,
        r#""redacted":true"#,
        r#""unknownField":1"#,
    ] {
        let row = json(&read_row("m", "hello", extra)).unwrap();
        assert!(!preview_editable(&row, "person"), "preview allowed {extra}");
        assert!(
            matches!(
                parse_editable_message(&row, "thread", "m", "person"),
                Err(ParseFailure::Uneditable)
            ),
            "parse allowed {extra}"
        );
    }

    // Non-plain, redacted, deleted, or resolved rows must be refused.
    for mutated in [
        read_row("m", "hello", "").replace(r#""type":"plain""#, r#""type":"review""#),
        read_row("m", "hello", "").replace(
            r#""redactedAt":null"#,
            r#""redactedAt":"2026-01-02T00:00:00Z""#,
        ),
        read_row("m", "hello", "").replace(
            r#""resolvedAt":null"#,
            r#""resolvedAt":"2026-01-02T00:00:00Z""#,
        ),
        read_row("m", "hello", "").replace(
            r#""resolvedAt":null"#,
            r#""deletedAt":"2026-01-02T00:00:00Z","resolvedAt":null"#,
        ),
    ] {
        let row = json(&mutated).unwrap();
        assert!(!preview_editable(&row, "person"));
        assert!(matches!(
            parse_editable_message(&row, "thread", "m", "person"),
            Err(ParseFailure::Uneditable)
        ));
    }
}

#[test]
fn save_accepts_server_stamps_and_a_changed_message_comes_back_with_the_newer_text() {
    let client = no_proxy_client();
    let mention_extra =
        r#""refs":[{"kind":"mention","identityId":"a1","displayName":"Ada","sourceText":"@Ada"}]"#;
    let loaded_body = format!(
        r#"{{"ok":true,"data":{{"message":{}}}}}"#,
        read_row("m", "Hi @Ada", mention_extra)
    );
    let (loaded, hits) = run_script(
        vec![("/api/reads/read_message", Some((200, loaded_body.clone())))],
        |session| {
            Request::Load {
                thread: "thread".into(),
                id: "m".into(),
            }
            .run(&client, &session, || true)
        },
    );
    assert_eq!(hits, 1);
    let Outcome::Loaded(snapshot) = loaded else {
        panic!("expected loaded snapshot, got {loaded:?}");
    };

    // Happy path: save returns server-stamped mention refs + live huddle.
    let saved_body = save_ack(
        "m",
        "Hi @Ada updated",
        r#""huddle":"h-live","refs":[{"kind":"mention","identityId":"a1","displayName":"Ada","sourceText":"@Ada"}]"#,
    );
    let (saved, hits) = run_script(
        vec![("/api/actions/send_message", Some((200, saved_body)))],
        |session| {
            Request::Save {
                original: snapshot.clone(),
                text: "Hi @Ada updated".into(),
            }
            .run(&client, &session, || true)
        },
    );
    assert_eq!(saved, Outcome::Saved);
    assert_eq!(hits, 1);

    // The server refused a changed message: the save reads it again and never writes twice.
    let row = |text: &str, extra: &str| {
        format!(
            r#"{{"ok":true,"data":{{"message":{}}}}}"#,
            read_row("m", text, extra)
        )
    };
    let newer = parse_editable_message(
        &json(&read_row("m", "edited elsewhere", mention_extra)).unwrap(),
        "thread",
        "m",
        "person",
    )
    .unwrap();
    for (status, body, expected) in [
        (
            200,
            row("edited elsewhere", mention_extra),
            Outcome::Conflict(newer),
        ),
        (200, row("new", ""), Outcome::Saved),
        (
            200,
            row("Hi @Ada", r#""anchor":{"quote":"x"}"#),
            Outcome::Uneditable,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"message_too_large","message":"big"}]}"#.into(),
            Outcome::Uneditable,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"not_found","message":"gone"}]}"#.into(),
            Outcome::NotFound,
        ),
        (401, "{}".into(), Outcome::AuthChanged),
        (500, "{}".into(), Outcome::PreflightFailed),
    ] {
        let (outcome, hits) = run_script(
            vec![
                (
                    "/api/actions/send_message",
                    Some((
                        422,
                        r#"{"ok":false,"problems":[{"code":"message_changed","message":"no"}]}"#
                            .into(),
                    )),
                ),
                ("/api/reads/read_message", Some((status, body))),
            ],
            |session| {
                Request::Save {
                    original: snapshot.clone(),
                    text: "new".into(),
                }
                .run(&client, &session, || true)
            },
        );
        assert_eq!(outcome, expected);
        assert_eq!(hits, 2);
    }

    // A changed connection never writes.
    let (outcome, hits) = run_script(vec![], |session| {
        Request::Save {
            original: snapshot.clone(),
            text: "new".into(),
        }
        .run(&client, &session, || false)
    });
    assert_eq!(outcome, Outcome::AuthChanged);
    assert_eq!(hits, 0);

    // Verified failing AFTER send_message becomes ambiguous save (Unknown), never Saved.
    let checks = AtomicUsize::new(0);
    let (outcome, hits) = run_script(
        vec![(
            "/api/actions/send_message",
            Some((200, save_ack("m", "new", ""))),
        )],
        |session| {
            Request::Save {
                original: snapshot.clone(),
                text: "new".into(),
            }
            .run(&client, &session, || {
                checks.fetch_add(1, Ordering::SeqCst) == 0
            })
        },
    );
    assert_eq!(outcome, Outcome::Unknown);
    assert_eq!(hits, 1);

    // Invalid text refuses locally with zero HTTP requests.
    let (outcome, hits) = run_script(vec![], |session| {
        Request::Save {
            original: snapshot.clone(),
            text: "   \n\t ".into(),
        }
        .run(&client, &session, || true)
    });
    assert_eq!(outcome, Outcome::Refused("Check the message text."));
    assert_eq!(hits, 0);
}

#[test]
fn save_distinguishes_ambiguous_outcomes_from_definitive_refusals_and_denial() {
    let client = no_proxy_client();
    let original = parse_editable_message(
        &json(&read_row("m", "hello", "")).unwrap(),
        "thread",
        "m",
        "person",
    )
    .unwrap();
    // Ambiguous outcomes (dropped connection, 500, malformed 200, mismatched ack, duplicate ok).
    for reply in [
        None,
        Some((500, "{}".into())),
        Some((200, "not-json".into())),
        Some((200, save_ack("m", "wrong-text", ""))),
        Some((
            200,
            save_ack("m", "edited", r#""anchor":{"quote":"unexpected"}"#),
        )),
        Some((
            200,
            save_ack("m", "edited", "").replace(r#""ok":true"#, r#""ok":false,"ok":true"#),
        )),
    ] {
        let (outcome, hits) = run_script(vec![("/api/actions/send_message", reply)], |session| {
            Request::Save {
                original: original.clone(),
                text: "edited".into(),
            }
            .run(&client, &session, || true)
        });
        assert_eq!(outcome, Outcome::Unknown);
        assert_eq!(hits, 1);
    }

    // Definitive refusals and access denial from send_message.
    for (status, body, expected) in [
        (
            422,
            r#"{"ok":false,"problems":[{"code":"not_a_member","message":"no"}]}"#.into(),
            Outcome::ThreadDenied,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"thread_deleted","message":"no"}]}"#.into(),
            Outcome::ThreadDenied,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"not_found","message":"no"}]}"#.into(),
            Outcome::NotFound,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"not_your_message","message":"no"}]}"#.into(),
            Outcome::Uneditable,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"message_immutable","message":"no"}]}"#.into(),
            Outcome::Uneditable,
        ),
        // Someone resolved it meanwhile: the edit is saved all the same.
        (
            200,
            save_ack("m", "edited", "").replace(
                r#""resolvedAt":null"#,
                r#""resolvedAt":"2026-01-01T00:00:00Z""#,
            ),
            Outcome::Saved,
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"text_too_long","message":"no"}]}"#.into(),
            Outcome::Refused("Message is too long."),
        ),
        (
            400,
            r#"{"error":"Validation failed","code":"VALIDATION_ERROR"}"#.into(),
            Outcome::Refused("Check the message text."),
        ),
        (
            422,
            r#"{"ok":false,"problems":[{"code":"no_person","message":"unbound"}]}"#.into(),
            Outcome::AuthChanged,
        ),
        (
            200,
            save_ack("m", "edited", "").replace(
                r#""thread":{"id":"thread","deletedAt":null}"#,
                r#""thread":{"id":"thread","deletedAt":"2026-01-01T00:00:00Z"}"#,
            ),
            Outcome::ThreadDenied,
        ),
    ] {
        let (outcome, hits) = run_script(
            vec![("/api/actions/send_message", Some((status, body)))],
            |session| {
                Request::Save {
                    original: original.clone(),
                    text: "edited".into(),
                }
                .run(&client, &session, || true)
            },
        );
        assert_eq!(outcome, expected);
        assert_eq!(hits, 1);
    }
}

#[test]
fn keyboard_independent_draft_cancel_ambiguous_save_and_stale_lifecycle() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let session = session_on(1);
    let scope = session.scope("thread");
    let composer_draft = Record {
        text: "Independent composer draft".into(),
        key: None,
    };
    scope.save(&profile, &composer_draft).unwrap();

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let rows = format!(
        "{},{}",
        read_row("m1", "First message", ""),
        read_row("m2", "Second message", "")
    );
    let state = test_state(profile.clone(), session.clone(), cmd_tx, &rows);
    let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
    rt.frame(1. / 60.);
    // Verify composer loaded its independent draft.
    assert_eq!(scope.load(&profile).unwrap(), Some(composer_draft.clone()));
    assert!(has_element(&rt, "edit-m1"));
    assert!(has_element(&rt, "message-draft"));

    // 1. Open edit on m1 -> sends Load -> cancel while loading drops stale Load reply & restores focus.
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    rt.frame(1. / 60.);
    assert_eq!(focused_key(&rt).as_deref(), Some("cancel-message-edit"));
    let Command::Message(_, Request::Load { thread, id }, load_reply_stale) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected Load");
    };
    assert_eq!((thread.as_str(), id.as_str()), ("thread", "m1"));

    // Escape cancels loading and returns focus to edit-m1 without touching composer draft.
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(1. / 60.);
    assert!(!rt.state.messages.is_open());
    assert_eq!(focused_key(&rt).as_deref(), Some("edit-m1"));
    assert_eq!(scope.load(&profile).unwrap(), Some(composer_draft.clone()));

    // Open m2; deliver stale m1 reply first -> ignored; then deliver m2 snapshot -> focuses message-edit.
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m2".into(), tx));
    let Command::Message(_, Request::Load { id, .. }, load_reply_m2) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected Load m2");
    };
    assert_eq!(id, "m2");
    let snap_m1 = parse_editable_message(
        &json(&read_row("m1", "First message", "")).unwrap(),
        "thread",
        "m1",
        "person",
    )
    .unwrap();
    let snap_m2 = parse_editable_message(
        &json(&read_row("m2", "Second message", "")).unwrap(),
        "thread",
        "m2",
        "person",
    )
    .unwrap();
    let _ = load_reply_stale.send(Outcome::Loaded(snap_m1));
    rt.update(|s, tx| {
        s.poll_message_edit(tx);
    });
    assert!(matches!(
        rt.state.messages.active.as_ref().unwrap().stage,
        Stage::Loading
    ));
    load_reply_m2.send(Outcome::Loaded(snap_m2)).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert_eq!(focused_key(&rt).as_deref(), Some("message-edit"));

    // 2. Keyboard inside editor: Enter adds newline, Tab moves focus (no tab inserted!), IME blocks Escape.
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.paste("line two");
    rt.frame(1. / 60.);
    let tab = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    rt.key(tab.clone());
    rt.key_up(tab);
    rt.frame(1. / 60.);
    assert_eq!(focused_key(&rt).as_deref(), Some("save-message-edit"));
    // Re-focus editor and verify IME preedit guards Escape and Cmd+Enter.
    rt.update(|s, tx| {
        tx.focus("message-edit", false);
        if let Some(Active {
            stage: Stage::Editing { edit, .. },
            ..
        }) = &mut s.messages.active
        {
            assert!(!edit.text.contains('\t'));
            assert!(edit.text.contains("\nline two"));
            let _ = edit.ime(&rune::Ime::Preedit(
                "kanji".into(),
                Some((0, 5)),
                Vec::new(),
            ));
        }
    });
    rt.frame(1. / 60.);
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(1. / 60.);
    assert!(rt.state.messages.is_open(), "Escape must not cancel IME");
    let cmd_enter = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    };
    rt.key(cmd_enter.clone());
    rt.key_up(cmd_enter.clone());
    rt.frame(1. / 60.);
    assert!(cmd_rx.try_recv().is_err(), "Cmd+Enter blocked during IME");

    // Clear IME preedit; host reconnect with same (workspace, user) and new boot preserves draft!
    rt.update(|s, _| {
        if let Some(Active {
            stage: Stage::Editing { edit, .. },
            ..
        }) = &mut s.messages.active
        {
            edit.cancel_composition();
        }
    });
    rt.state.suspend_message_edit(&Err(crate::api::OFFLINE));
    let mut reconnected = session.clone();
    reconnected.link.boot = "b-2".into();
    rt.state.suspend_message_edit(&Ok(reconnected.clone()));
    rt.state.status = Ok(reconnected.clone());
    rt.frame(1. / 60.);
    assert!(has_element(&rt, "message-edit"));

    // 3. Cmd+Enter submits save; Escape is REFUSED while saving!
    rt.update(|_, tx| tx.focus("message-edit", false));
    rt.frame(1. / 60.);
    rt.key(cmd_enter.clone());
    rt.key_up(cmd_enter.clone());
    rt.frame(1. / 60.);
    let Command::Message(sent_session, Request::Save { original, text }, save_reply) =
        cmd_rx.try_recv().unwrap()
    else {
        panic!("expected Save");
    };
    assert_eq!(sent_session.link.boot, "b-2");
    assert_eq!(original.id, "m2");
    assert!(text.contains("line two"));
    assert!(rt.state.messages.is_saving());
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(1. / 60.);
    assert!(
        rt.state.messages.is_saving(),
        "Escape must not cancel an in-flight save"
    );

    // 4. Ambiguous save locks editor into Stage::Uncertain: no re-save, preserves text, focuses Cancel, triggers refresh.
    save_reply.send(Outcome::Unknown).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert!(!has_element(&rt, "save-message-edit"));
    assert!(!has_element(&rt, "message-edit"));
    assert_eq!(
        element_text(&rt, "message-edit-notice").as_deref(),
        Some(UNCONFIRMED)
    );
    assert!(
        element_text(&rt, "message-edit-readonly")
            .unwrap()
            .contains("line two")
    );
    assert_eq!(focused_key(&rt).as_deref(), Some("cancel-message-edit"));
    // Blind save and opening another edit are both blocked while uncertain.
    rt.update(|s, tx| {
        s.save_message_edit();
        s.open_message_edit("thread".into(), "m1".into(), tx);
    });
    assert!(cmd_rx.try_recv().is_err());

    // Cancel dismisses Uncertain, restores focus to edit-m2, and leaves independent composer draft intact!
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(1. / 60.);
    assert!(!rt.state.messages.is_open());
    assert_eq!(focused_key(&rt).as_deref(), Some("edit-m2"));
    assert_eq!(scope.load(&profile).unwrap(), Some(composer_draft.clone()));

    // 5. NotFound on save blocks edit without deleting the thread's independent composer draft.
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    let Command::Message(_, Request::Load { .. }, load_m1) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Load m1");
    };
    load_m1
        .send(Outcome::Loaded(
            parse_editable_message(
                &json(&read_row("m1", "First message", "")).unwrap(),
                "thread",
                "m1",
                "person",
            )
            .unwrap(),
        ))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    rt.update(|s, _| s.save_message_edit());
    let Command::Message(_, Request::Save { .. }, save_nf) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Save m1");
    };
    save_nf.send(Outcome::NotFound).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert!(!has_element(&rt, "save-message-edit"));
    assert_eq!(
        element_text(&rt, "message-edit-notice").as_deref(),
        Some("Message unavailable.")
    );
    assert_eq!(
        scope.load(&profile).unwrap(),
        Some(composer_draft.clone()),
        "NotFound on one message must not delete independent thread draft"
    );

    // 6. Html/uneditable message refused on Load (even when preview looked plain), and
    //    blank/oversized edit disables Save edit and blocks Cmd+Enter; valid Saved closes
    //    editor, restores focus, and leaves independent composer draft intact.
    rt.key(esc.clone());
    rt.key_up(esc.clone());
    rt.frame(1. / 60.);
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    let Command::Message(_, Request::Load { .. }, load_html) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Load");
    };
    load_html.send(Outcome::Uneditable).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert!(!has_element(&rt, "message-edit"));
    assert_eq!(
        element_text(&rt, "message-edit-notice").as_deref(),
        Some("This message cannot be edited.")
    );
    assert_eq!(focused_key(&rt).as_deref(), Some("cancel-message-edit"));

    // Open m1 normally, check blank & >16384 UTF-16 block save, then save cleanly.
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    let Command::Message(_, Request::Load { .. }, load_ok) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Load");
    };
    load_ok
        .send(Outcome::Loaded(
            parse_editable_message(
                &json(&read_row("m1", "First message", "")).unwrap(),
                "thread",
                "m1",
                "person",
            )
            .unwrap(),
        ))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    for invalid in ["   \n\t", &"🦀".repeat(8193)] {
        rt.update(|s, _| {
            if let Some(Active {
                stage: Stage::Editing { edit, .. },
                ..
            }) = &mut s.messages.active
            {
                *edit = TextEdit::new(invalid);
            }
        });
        rt.frame(1. / 60.);
        assert!(!rt.state.can_save_message_edit());
        rt.update(|s, _| s.save_message_edit());
        assert!(cmd_rx.try_recv().is_err());
    }
    rt.update(|s, _| {
        if let Some(Active {
            stage: Stage::Editing { edit, .. },
            ..
        }) = &mut s.messages.active
        {
            *edit = TextEdit::new("Updated first message");
        }
    });
    rt.frame(1. / 60.);
    assert!(rt.state.can_save_message_edit());
    rt.update(|s, _| s.save_message_edit());
    let Command::Message(_, Request::Save { text, .. }, save_ok) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected Save");
    };
    assert_eq!(text, "Updated first message");
    // Changed elsewhere meanwhile: both texts stay visible, and saving again answers the newer one.
    let newer = parse_editable_message(
        &json(&read_row("m1", "Newer text", "")).unwrap(),
        "thread",
        "m1",
        "person",
    )
    .unwrap();
    save_ok.send(Outcome::Conflict(newer)).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert_eq!(
        element_text(&rt, "message-edit-current").as_deref(),
        Some("Newer text")
    );
    assert_eq!(
        element_text(&rt, "message-edit-notice").as_deref(),
        Some(CONFLICT)
    );
    assert_eq!(focused_key(&rt).as_deref(), Some("message-edit"));
    rt.update(|s, _| s.save_message_edit());
    let Command::Message(_, Request::Save { original, text }, save_ok) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected Save");
    };
    assert_eq!(original.version, "v-Newer text");
    assert_eq!(text, "Updated first message");
    // Changed again, and the newest text cannot be loaded: the older one is no longer shown.
    let mut save_ok = save_ok;
    for failure in [Outcome::PreflightFailed, Outcome::AuthChanged] {
        if let Some(Active {
            stage: Stage::Editing { conflict, .. },
            ..
        }) = &mut rt.state.messages.active
        {
            *conflict = true;
        }
        save_ok.send(failure).unwrap();
        rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
        rt.frame(1. / 60.);
        assert!(!has_element(&rt, "message-edit-current"));
        assert!(has_element(&rt, "message-edit"));
        rt.update(|s, _| s.save_message_edit());
        let Command::Message(_, Request::Save { text, .. }, next) = cmd_rx.try_recv().unwrap()
        else {
            panic!("expected Save");
        };
        assert_eq!(text, "Updated first message");
        save_ok = next;
    }
    save_ok.send(Outcome::Saved).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.frame(1. / 60.);
    assert!(!rt.state.messages.is_open());
    assert_eq!(focused_key(&rt).as_deref(), Some("edit-m1"));
    assert_eq!(scope.load(&profile).unwrap(), Some(composer_draft.clone()));

    // 7. Identity change wipes open edit cleanly.
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    let _ = cmd_rx.try_recv().unwrap();
    rt.state.suspend_message_edit(&Err(IDENTITY_CHANGED));
    assert!(!rt.state.messages.is_open());

    // 8. ThreadDenied on save revokes thread and clears draft.
    rt.state.status = Ok(reconnected);
    rt.update(|s, tx| s.open_message_edit("thread".into(), "m1".into(), tx));
    let Command::Message(_, Request::Load { .. }, load_again) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Load");
    };
    load_again
        .send(Outcome::Loaded(
            parse_editable_message(
                &json(&read_row("m1", "First message", "")).unwrap(),
                "thread",
                "m1",
                "person",
            )
            .unwrap(),
        ))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    rt.update(|s, _| s.save_message_edit());
    let Command::Message(_, Request::Save { .. }, save_denied) = cmd_rx.try_recv().unwrap() else {
        panic!("expected Save");
    };
    save_denied.send(Outcome::ThreadDenied).unwrap();
    rt.update(|s, tx| assert!(s.poll_message_edit(tx)));
    assert!(!rt.state.messages.is_open());
    assert!(!rt.state.reader.is_thread("thread"));
    assert_eq!(scope.load(&profile).unwrap(), None);

    fs::remove_dir_all(profile).unwrap();
}
