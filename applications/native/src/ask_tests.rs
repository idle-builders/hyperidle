use crate::{
    State,
    app::{Command, IDENTITY_CHANGED, Session, Status},
    conversation::{Failure, Member, Output, Request},
    draft::{Record, new_key},
    local::{Connection, json},
    reader::{Output as ReaderOutput, Page, Query, Window},
    send::{Receipt, deliver},
};
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, TextEdit};
use rune_http::{Client, ClientConfig, ProxyConfig};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::{fs::DirBuilderExt, net::UnixListener},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread,
    time::Duration,
};

fn session(workspace: &str, user: &str, boot: &str) -> Session {
    Session {
        link: Connection {
            workspace: workspace.into(),
            boot: boot.into(),
            endpoint: crate::local::Endpoint::Local(1),
            key: "k".into(),
        },
        user: user.into(),
    }
}

fn state_with(profile: PathBuf, status: Status, commands: Sender<Command>) -> State {
    State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
        messages: Default::default(),
        profile,
        status,
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: Some(commands),
        reader: Default::default(),
        find: Default::default(),
        conversation: Default::default(),
        tasks: Default::default(),
        you: Default::default(),
        composer: Default::default(),
        delivery: None,
        updates: None,
    }
}

fn focused_key(rt: &Runtime<State>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|el| el.focused && !el.exiting)
        .and_then(|el| el.key)
}

fn has_key(rt: &Runtime<State>, key: &str) -> bool {
    rt.elements()
        .into_iter()
        .any(|el| el.key.as_deref() == Some(key) && !el.exiting)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key) && !el.exiting)
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect;
    let x = rect[0] + rect[2] / 2.;
    let y = rect[1] + rect[3] / 2.;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1. / 60.);
}

fn serve_once(status: &str, body: &str) -> (u16, thread::JoinHandle<String>) {
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let mut bytes = Vec::new();
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        stream.write_all(reply.as_bytes()).unwrap();
        String::from_utf8(bytes).unwrap()
    });
    (port, handle)
}

#[test]
fn find_ask_agent_end_to_end_closes_find_persists_recovers_lost_ack_and_preserves_existing_draft() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let s1 = session("ws-1", "u-1", "b-1");
    let existing_scope = s1.scope("existing-thread");
    let existing_draft = Record {
        text: "Keep existing draft".into(),
        key: None,
    };
    existing_scope.save(&profile, &existing_draft).unwrap();

    let (commands, requests) = mpsc::channel();
    let mut rt = Runtime::new(
        state_with(profile.clone(), Ok(s1.clone()), commands),
        crate::view,
        (720., 580.),
        Env::new(false, 2.),
    );

    // Open Find, type a question, and launch Ask from Find.
    rt.update(|s, tx| s.show_find(tx));
    rt.frame(1. / 60.);
    let _ = requests.try_recv(); // initial Recent
    rt.paste("What changed?");
    rt.frame(1. / 60.);
    click(&mut rt, "ask-from-find");

    assert!(rt.state.conversation.open);
    assert_eq!(focused_key(&rt).as_deref(), Some("ask-question"));
    assert_eq!(
        rt.state.conversation.question.as_ref().unwrap().text,
        "What changed?"
    );

    // Ask issues SearchAsk (not generic Search) and displays named agent.
    let Command::Conversation(_, Request::SearchAsk(initial), search_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected SearchAsk");
    };
    assert_eq!(initial, "");
    search_reply
        .send(Ok(Output::Members(vec![
            Member::test_agent("agent-1", "Mira", "Mira"),
            Member::program("claude"),
        ])))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);
    click(&mut rt, "add-member-agent-1");
    assert_eq!(focused_key(&rt).as_deref(), Some("create-conversation"));
    click(&mut rt, "create-conversation");

    let Command::Conversation(_, Request::CreateAsk(target, title, _), create_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected CreateAsk");
    };
    assert_eq!(target.as_deref(), Some("agent-1"));
    assert_eq!(title, "What changed?");
    // Cancel while creating is ignored and emits no extra requests.
    rt.update(|s, tx| s.cancel_conversation(tx));
    assert!(rt.state.conversation.open);
    assert!(requests.try_recv().is_err());

    create_reply
        .send(Ok(Output::Created("ask-thread".into())))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);

    // Find closes so the new thread is shown, and the question is already persisted before load.
    assert!(!rt.state.find.active);
    assert!(!has_key(&rt, "find-query"));
    assert!(rt.state.reader.is_thread("ask-thread"));
    let ask_scope = s1.scope("ask-thread");
    assert_eq!(
        ask_scope.load(&profile).unwrap(),
        Some(Record {
            text: "What changed?".into(),
            key: None,
        })
    );

    // Thread window finishes loading -> submits durable send_message with clientKey.
    let Command::Read(_, Query::Window(id, Window::Latest), page_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected thread window read");
    };
    assert_eq!(id, "ask-thread");
    let page = Page::parse(
        json(r#"{"thread":{"id":"ask-thread","computedTitle":"What changed?"},"rows":[]}"#)
            .unwrap(),
        &id,
    )
    .unwrap();
    page_reply.send(Ok(ReaderOutput::Page(page))).unwrap();
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    rt.frame(1. / 60.);

    let Command::Deliver(_, scope, record, false, send_reply) = requests.try_recv().unwrap() else {
        panic!("expected send_message delivery");
    };
    assert_eq!(scope, ask_scope);
    assert_eq!(record.text, "What changed?");
    assert!(record.key.is_some());
    assert!(requests.try_recv().is_err());

    // Lost ack -> automatic read-only lookup with same clientKey -> Sent clears disk draft.
    send_reply.send(Receipt::Unknown).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    let Command::Deliver(_, lookup_scope, lookup_record, true, lookup_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected read-only lookup");
    };
    assert_eq!(lookup_scope, ask_scope);
    assert_eq!(lookup_record, record);
    lookup_reply.send(Receipt::Sent).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    rt.frame(1. / 60.);
    rt.update(|s, tx| {
        s.poll_reader(tx);
    });

    // Follow-up window refresh after send never duplicates the question.
    let Command::Read(_, Query::Window(refresh_id, Window::Latest | Window::Follow), refresh_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected refresh window read");
    };
    assert_eq!(refresh_id, "ask-thread");
    let refreshed = Page::parse(
        json(r#"{"thread":{"id":"ask-thread","computedTitle":"What changed?"},"rows":[]}"#)
            .unwrap(),
        &refresh_id,
    )
    .unwrap();
    refresh_reply
        .send(Ok(ReaderOutput::Page(refreshed)))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    assert!(requests.try_recv().is_err());

    assert_eq!(ask_scope.load(&profile).unwrap(), None);
    assert_eq!(existing_scope.load(&profile).unwrap(), Some(existing_draft));
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn find_ask_program_omits_members_prefixes_mention_enforces_limit_and_recovers_across_restart() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let s1 = session("ws-1", "u-1", "b-1");
    let (commands, requests) = mpsc::channel();
    let mut rt = Runtime::new(
        state_with(profile.clone(), Ok(s1.clone()), commands),
        crate::view,
        (720., 580.),
        Env::new(false, 2.),
    );

    rt.update(|s, tx| s.show_find(tx));
    rt.frame(1. / 60.);
    let _ = requests.try_recv();
    click(&mut rt, "ask-from-find");
    let Command::Conversation(_, Request::SearchAsk(_), search_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected SearchAsk");
    };
    search_reply
        .send(Ok(Output::Members(vec![
            Member::test_agent("agent-1", "Mira", "Mira"),
            Member::program("claude"),
            Member::program("codex"),
        ])))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);

    // Length check accounts for "@claude\n\n" prefix (9 UTF-16 units).
    let long = "a".repeat(16_380);
    rt.update(|s, _| s.conversation.question = Some(TextEdit::new(long)));
    rt.frame(1. / 60.);
    click(&mut rt, "add-member-program:claude");
    click(&mut rt, "create-conversation");
    assert!(
        requests.try_recv().is_err(),
        "oversized program question must be blocked before adjust_thread"
    );

    // Replace with valid question and switch to @claude (single-select replaces previous choice).
    click(&mut rt, "add-member-agent-1");
    click(&mut rt, "add-member-program:claude");
    rt.update(|s, _| s.conversation.question = Some(TextEdit::new("Summarize release")));
    rt.frame(1. / 60.);
    click(&mut rt, "create-conversation");

    let Command::Conversation(_, Request::CreateAsk(target, title, _), create_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected CreateAsk for program");
    };
    assert_eq!(target, None, "program ask must omit members");
    assert_eq!(title, "Summarize release");

    create_reply
        .send(Ok(Output::Created("program-thread".into())))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);

    // Simulate crash/restart BEFORE thread window loads: fresh State recovers draft from disk.
    let (restart_cmd, _restart_rx) = mpsc::channel();
    let mut restarted = state_with(profile.clone(), Ok(s1.clone()), restart_cmd);
    restarted.open_composer("program-thread");
    assert_eq!(
        restarted.composer.draft_text(),
        "@claude\n\nSummarize release"
    );

    // Continue original window: loads page, sends "@claude\n\nSummarize release" with clientKey.
    let Command::Read(_, Query::Window(id, Window::Latest), page_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected window read");
    };
    let page = Page::parse(
        json(r#"{"thread":{"id":"program-thread","computedTitle":"Summarize release"},"rows":[]}"#)
            .unwrap(),
        &id,
    )
    .unwrap();
    page_reply.send(Ok(ReaderOutput::Page(page))).unwrap();
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    rt.frame(1. / 60.);

    let Command::Deliver(_, scope, record, false, send_reply) = requests.try_recv().unwrap() else {
        panic!("expected program send_message");
    };
    assert_eq!(scope, s1.scope("program-thread"));
    assert_eq!(record.text, "@claude\n\nSummarize release");
    let key = record.key.clone().unwrap();

    // Lost ack + absent lookup -> Retry reuses the exact same clientKey.
    send_reply.send(Receipt::Unknown).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    let Command::Deliver(_, _, lookup_record, true, lookup_reply) = requests.try_recv().unwrap()
    else {
        panic!("expected lookup");
    };
    assert_eq!(lookup_record.key.as_deref(), Some(key.as_str()));
    lookup_reply.send(Receipt::Unknown).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    rt.frame(1. / 60.);

    click(&mut rt, "retry-message");
    let Command::Deliver(_, _, retry_record, false, retry_reply) = requests.try_recv().unwrap()
    else {
        panic!("expected retry delivery");
    };
    assert_eq!(retry_record.key.as_deref(), Some(key.as_str()));
    assert_eq!(retry_record.text, "@claude\n\nSummarize release");
    retry_reply.send(Receipt::Sent).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    assert_eq!(s1.scope("program-thread").load(&profile).unwrap(), None);

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn cancel_ask_and_unknown_create_restore_focus_preserve_query_and_handle_ime() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let s1 = session("ws-1", "u-1", "b-1");
    let (commands, requests) = mpsc::channel();
    let mut rt = Runtime::new(
        state_with(profile.clone(), Ok(s1), commands),
        crate::view,
        (720., 580.),
        Env::new(false, 2.),
    );

    rt.update(|s, tx| s.show_find(tx));
    rt.frame(1. / 60.);
    let _ = requests.try_recv();
    rt.paste("Draft search");
    rt.frame(1. / 60.);
    rt.update(|s, tx| s.open_ask(tx));
    rt.frame(1. / 60.);
    let _ = requests.try_recv();

    // IME preedit in ask-question blocks Escape from closing Ask.
    rt.ime(Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
    rt.frame(1. / 60.);
    assert!(rt.state.conversation.preediting());
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(escape.clone());
    rt.key_up(escape.clone());
    rt.frame(1. / 60.);
    assert!(rt.state.conversation.open);

    // After IME commit, Escape closes Ask, restores focus to ask-from-find, and keeps Find text.
    rt.ime(Ime::Commit("あ".into()));
    rt.frame(1. / 60.);
    rt.key(escape.clone());
    rt.key_up(escape);
    rt.frame(1. / 60.);
    assert!(!rt.state.conversation.open);
    assert!(rt.state.find.active);
    assert_eq!(focused_key(&rt).as_deref(), Some("ask-from-find"));
    assert_eq!(rt.state.find.ask_initial_text(), "Draft search");

    // Uncertain create locks out duplicates, preserves readable question, and focuses Cancel.
    click(&mut rt, "ask-from-find");
    let Command::Conversation(_, Request::SearchAsk(_), search_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected SearchAsk");
    };
    search_reply
        .send(Ok(Output::Members(vec![Member::program("codex")])))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);
    click(&mut rt, "add-member-program:codex");
    click(&mut rt, "create-conversation");
    let Command::Conversation(_, Request::CreateAsk(None, _, _), create_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected CreateAsk");
    };
    create_reply.send(Err(Failure::Unknown)).unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.frame(1. / 60.);
    assert_eq!(focused_key(&rt).as_deref(), Some("retry-conversation"));
    assert!(!has_key(&rt, "create-conversation"));
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.text.as_deref() == Some("Draft search") && !el.exiting),
        "question text should stay readable after unknown creation"
    );
    click(&mut rt, "cancel-conversation");
    assert!(!rt.state.conversation.open);
    assert!(rt.state.find.active);
    assert_eq!(focused_key(&rt).as_deref(), Some("ask-from-find"));
    assert!(requests.try_recv().is_err());

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn ask_preserves_existing_target_draft_and_clears_on_navigation_denial_or_identity_change() {
    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let s1 = session("ws-1", "u-1", "b-1");
    let colliding_scope = s1.scope("colliding-thread");
    let existing = Record {
        text: "Existing unsent draft".into(),
        key: None,
    };
    colliding_scope.save(&profile, &existing).unwrap();

    let (commands, requests) = mpsc::channel();
    let mut rt = Runtime::new(
        state_with(profile.clone(), Ok(s1.clone()), commands),
        crate::view,
        (720., 580.),
        Env::new(false, 2.),
    );

    // 1. Existing draft on colliding thread ID survives untouched and is never auto-sent.
    rt.update(|s, tx| s.show_find(tx));
    let _ = requests.try_recv();
    rt.update(|s, tx| s.open_ask(tx));
    let Command::Conversation(_, Request::SearchAsk(_), search_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected SearchAsk");
    };
    search_reply
        .send(Ok(Output::Members(vec![Member::test_agent(
            "agent-1", "Mira", "Mira",
        )])))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    rt.update(|s, _| s.conversation.question = Some(TextEdit::new("Existing unsent draft")));
    rt.frame(1. / 60.);
    click(&mut rt, "add-member-agent-1");
    click(&mut rt, "create-conversation");
    let Command::Conversation(_, Request::CreateAsk(Some(_), _, _), create_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected CreateAsk");
    };
    create_reply
        .send(Ok(Output::Created("colliding-thread".into())))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_conversation(tx)));
    let Command::Read(_, Query::Window(id, Window::Latest), page_reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected window read");
    };
    let page = Page::parse(
        json(r#"{"thread":{"id":"colliding-thread","computedTitle":"Existing"},"rows":[]}"#)
            .unwrap(),
        &id,
    )
    .unwrap();
    page_reply.send(Ok(ReaderOutput::Page(page))).unwrap();
    rt.update(|s, tx| assert!(s.poll_reader(tx)));
    assert!(requests.try_recv().is_err());
    assert_eq!(colliding_scope.load(&profile).unwrap(), Some(existing));

    // 2. Transient offline + reconnect for same identity keeps pending ask; nav/denial/identity clears it.
    let pending = (s1.scope("t-pending"), "Q".into());
    rt.state.find.ask = Some(pending.clone());
    rt.state.suspend_conversation(&Err(crate::api::OFFLINE));
    assert_eq!(rt.state.find.ask, Some(pending.clone()));
    let reconnected = session("ws-1", "u-1", "b-2");
    rt.state.suspend_conversation(&Ok(reconnected));
    assert_eq!(rt.state.find.ask, Some(pending.clone()));

    rt.state.navigate(Query::Recent);
    assert!(rt.state.find.ask.is_none());

    rt.state.find.ask = Some(pending.clone());
    rt.state.thread_denied(true);
    assert!(rt.state.find.ask.is_none());

    rt.state.find.ask = Some(pending.clone());
    rt.state.suspend_conversation(&Err(IDENTITY_CHANGED));
    assert!(rt.state.find.ask.is_none());

    rt.state.find.ask = Some(pending);
    rt.state
        .suspend_conversation(&Ok(session("ws-1", "u-2", "b-2")));
    assert!(rt.state.find.ask.is_none());

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn ask_wire_contract_programs_shadowing_create_send_and_auth_safety() {
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let link = |port| Connection {
        workspace: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
        boot: "5da661a5-412b-4ce3-b486-d8ca0bfba719".into(),
        endpoint: crate::local::Endpoint::Local(port),
        key: "ask-key".into(),
    };

    // 1. SearchAsk on fresh workspace with only human + live run still offers @claude & @codex.
    let (port, server) = serve_once(
        "200 OK",
        r#"{"ok":true,"data":[
            {"id":"me","name":"Founder","kind":"human","role":"owner","status":"active"},
            {"id":"run-1","name":"Claude","kind":"ai","role":"member","status":"active","run":true,"program":"claude"},
            {"id":"sys-1","name":"Codex","kind":"ai","role":"system","status":"active"}
        ]}"#,
    );
    let Ok(Output::Members(members)) =
        Request::SearchAsk(String::new()).run(&client, &link(port), "me")
    else {
        panic!("expected SearchAsk output");
    };
    let raw = server.join().unwrap();
    assert!(raw.starts_with("POST /api/actions/search_users "));
    assert!(raw.contains("X-API-Key: ask-key\r\n"));
    assert!(raw.ends_with("{}"));
    assert_eq!(
        members
            .iter()
            .map(|m| (m.id.as_str(), m.program))
            .collect::<Vec<_>>(),
        vec![
            ("program:claude", Some("claude")),
            ("program:codex", Some("codex"))
        ]
    );

    // 2. SearchAsk sorts owned agents oldest-first, skips retired/humans, and hides shadowed program.
    let (port, server) = serve_once(
        "200 OK",
        r#"{"ok":true,"data":[
            {"id":"b2","name":"Beta","kind":"ai","status":"active","ownerUserId":"me","createdAt":"2026-06-01T00:00:00Z"},
            {"id":"b1","name":"Alpha","kind":"ai","status":"active","ownerUserId":"me","createdAt":"2026-01-01T00:00:00Z"},
            {"id":"shared","name":"Claude","kind":"ai","status":"active","ownerUserId":"other","createdAt":"2025-01-01T00:00:00Z"},
            {"id":"retired","name":"Old","kind":"ai","status":"retired","ownerUserId":"me","createdAt":"2024-01-01T00:00:00Z"},
            {"id":"h1","name":"Pat","kind":"human","status":"active"}
        ]}"#,
    );
    let Ok(Output::Members(ordered)) =
        Request::SearchAsk(String::new()).run(&client, &link(port), "me")
    else {
        panic!("expected SearchAsk output");
    };
    server.join().unwrap();
    assert_eq!(
        ordered.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["b1", "b2", "shared", "program:codex"]
    );

    // 3. CreateAsk for named agent sends members:[id] + title; for program omits members completely.
    let (port, server) = serve_once(
        "200 OK",
        r#"{"ok":true,"data":{"thread":{"id":"t-agent"}}}"#,
    );
    assert_eq!(
        crate::conversation::create_ask(&client, &link(port), Some("b1"), "What changed?"),
        Ok("t-agent".into())
    );
    let raw = server.join().unwrap();
    assert!(raw.starts_with("POST /api/actions/adjust_thread "));
    assert!(raw.contains("X-API-Key: ask-key\r\n"));
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    assert_eq!(
        json(body),
        json(r#"{"members":["b1"],"title":"What changed?"}"#)
    );

    let (port, server) = serve_once(
        "200 OK",
        r#"{"ok":true,"data":{"thread":{"id":"t-program"}}}"#,
    );
    assert_eq!(
        crate::conversation::create_ask(&client, &link(port), None, "What changed?"),
        Ok("t-program".into())
    );
    let raw = server.join().unwrap();
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    assert_eq!(json(body), json(r#"{"title":"What changed?"}"#));
    assert!(!body.contains("members"));

    // 4. send_message for program ask sends @claude\n\n<question> + clientKey and accepts MentionRef ack.
    let ack = r#"{"ok":true,"data":{"message":{"id":"m1","threadId":"t-program","senderId":"me","clientKey":"rune:ask1","type":"plain","redactedAt":null,"deletedAt":null,"payload":{"text":"@claude\n\nWhat changed?","refs":[{"kind":"mention","identityId":"run-uuid-1","displayName":"Claude","sourceText":"@claude"}]}},"thread":{"id":"t-program","deletedAt":null}}}"#;
    let (port, server) = serve_once("200 OK", ack);
    assert_eq!(
        deliver(
            &client,
            &link(port),
            "me",
            "t-program",
            "rune:ask1",
            "@claude\n\nWhat changed?",
            false,
        ),
        Receipt::Sent
    );
    let raw = server.join().unwrap();
    assert!(raw.starts_with("POST /api/actions/send_message "));
    assert!(raw.contains("X-API-Key: ask-key\r\n"));
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    assert_eq!(
        json(body),
        json(
            r#"{"threadId":"t-program","clientKey":"rune:ask1","text":"@claude\n\nWhat changed?"}"#
        )
    );

    // 5. Auth and refusal statuses return Unavailable (not created); 500/malformed return Unknown.
    for (status, body, expected) in [
        ("401 Unauthorized", "", Err(Failure::Unavailable)),
        ("403 Forbidden", "", Err(Failure::Unavailable)),
        (
            "400 Bad Request",
            r#"{"code":"VALIDATION_ERROR"}"#,
            Err(Failure::Unavailable),
        ),
        (
            "422 Unprocessable Content",
            r#"{"ok":false,"problems":[{"code":"no_person","message":"unbound"}]}"#,
            Err(Failure::Unavailable),
        ),
        ("500 Internal Server Error", "", Err(Failure::Unknown)),
        (
            "200 OK",
            r#"{"ok":true,"data":{"thread":{"id":""}}}"#,
            Err(Failure::Unknown),
        ),
    ] {
        let (port, server) = serve_once(status, body);
        assert_eq!(
            crate::conversation::create_ask(&client, &link(port), None, "Q"),
            expected,
            "status={status}"
        );
        server.join().unwrap();
    }
}

#[test]
fn worker_create_ask_blocks_mid_request_identity_change_and_keeps_401_unavailable() {
    const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
    let profile = std::env::temp_dir().join(format!("hi-ask-{}", std::process::id()));
    let _ = fs::remove_dir_all(&profile);
    fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
    fs::write(profile.join("workspace-id"), ID).unwrap();
    fs::write(profile.join("key"), "test-key").unwrap();
    let _host = UnixListener::bind(profile.join("host.sock")).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    fs::write(
        profile.join("connection.json"),
        format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":{port}}}"#),
    )
    .unwrap();

    let user = Arc::new(Mutex::new("u-ada".to_owned()));
    let mode = Arc::new(Mutex::new("401"));
    let (u_srv, m_srv) = (user.clone(), mode.clone());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let req = crate::people::tests::read_http_request(&mut stream);
            let (status, body) = if req.starts_with("GET /api/health/auth") {
                (
                    "200 OK",
                    format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap()),
                )
            } else if req.starts_with("POST /api/actions/adjust_thread") {
                match *m_srv.lock().unwrap() {
                    "401" => ("401 Unauthorized", String::new()),
                    "swap_after_create" => {
                        *u_srv.lock().unwrap() = "u-other".into();
                        (
                            "200 OK",
                            r#"{"ok":true,"data":{"thread":{"id":"created-on-old"}}}"#.into(),
                        )
                    }
                    _ => ("500 Internal Server Error", String::new()),
                }
            } else {
                ("404 Not Found", String::new())
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (upd_tx, upd_rx) = mpsc::channel();
    let worker = {
        let p = profile.clone();
        thread::spawn(move || crate::app::run(p, cmd_rx, upd_tx, || {}))
    };

    let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let s1 = status.expect("connected session");

    // 401 from adjust_thread returns Unavailable (not created).
    let (reply_tx, reply_rx) = mpsc::channel();
    cmd_tx
        .send(Command::Conversation(
            s1.clone(),
            Request::CreateAsk(None, "Q".into(), Default::default()),
            reply_tx,
        ))
        .unwrap();
    assert_eq!(
        reply_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        Err(Failure::Unavailable)
    );
    let _ = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();

    // Identity swap after 200 adjust_thread returns Unknown (never opens thread on wrong session).
    *mode.lock().unwrap() = "swap_after_create";
    let (reply_tx, reply_rx) = mpsc::channel();
    cmd_tx
        .send(Command::Conversation(
            s1,
            Request::CreateAsk(None, "Q".into(), Default::default()),
            reply_tx,
        ))
        .unwrap();
    assert_eq!(
        reply_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        Err(Failure::Unknown)
    );

    drop(cmd_tx);
    drop(upd_rx);
    worker.join().unwrap();
    let _ = fs::remove_dir_all(profile);
}
