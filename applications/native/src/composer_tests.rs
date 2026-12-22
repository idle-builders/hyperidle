use super::composer::valid_text;

#[test]
fn message_limit_counts_utf16_and_rejects_whitespace() {
    assert!(!valid_text(" \n\t\u{2003}"));
    assert!(valid_text(&"🦀".repeat(8192)));
    assert!(!valid_text(&format!("{}a", "🦀".repeat(8192))));
}

#[test]
fn editor_persists_before_send_and_recovers_with_the_same_key() {
    use crate::{
        State,
        app::{Command, Session},
        draft::new_key,
        local::Connection,
        reader::Reader,
        send::Receipt,
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};
    use std::{fs, sync::mpsc};

    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let session = Session {
        link: Connection {
            workspace: "workspace".into(),
            boot: "boot".into(),
            port: 1,
            key: "key".into(),
        },
        user: "person".into(),
    };
    let scope = session.scope("thread");
    let (commands, requests) = mpsc::channel();
    let mut state = State {
        tasks: Default::default(),
        you: Default::default(),
        profile: profile.clone(),
        status: Ok(session),
        notice: None,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: Some(commands),
        updates: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader::test_thread(),
        composer: Default::default(),
        delivery: None,
    };
    state.open_composer("thread");
    let mut runtime = Runtime::new(
        state,
        |state, _| col().w_full().h_full().child(super::composer::view(state)),
        (720., 580.),
        Env::new(false, 2.),
    );
    for _ in 0..10 {
        runtime.frame(1. / 60.);
    }
    runtime.update(|_, tx| tx.focus("message-draft", false));
    runtime.frame(1. / 60.);
    runtime.paste("Hello 🦀");
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    runtime.key(enter.clone());
    runtime.key_up(enter);
    runtime.paste("again");
    for _ in 0..10 {
        runtime.frame(1. / 60.);
    }
    let draft = scope.load(&profile).unwrap().unwrap();
    assert_eq!(draft.text, "Hello 🦀\nagain");
    assert!(draft.key.is_none());
    let send = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    };
    runtime.key(send.clone());
    runtime.paste("late");
    runtime.key_up(send.clone());
    runtime.key(send.clone());
    for _ in 0..10 {
        runtime.frame(1. / 60.);
    }
    let Command::Deliver(_, sent_scope, record, false, reply) = requests.try_recv().unwrap() else {
        panic!("expected a send");
    };
    assert_eq!(sent_scope, scope);
    assert_eq!(record.text, draft.text);
    assert!(record.key.is_some());
    assert_eq!(scope.load(&profile).unwrap(), Some(record.clone()));
    assert!(requests.try_recv().is_err());

    reply
        .send(Receipt::Refused("Message conflicted with an earlier send."))
        .unwrap();
    runtime.update(|state, tx| {
        state.poll_delivery(tx);
    });
    assert_eq!(scope.load(&profile).unwrap(), Some(draft.clone()));
    assert!(requests.try_recv().is_err());
    runtime.frame(1. / 60.);
    runtime.key_up(send.clone());
    runtime.key(send);
    runtime.frame(1. / 60.);
    let Command::Deliver(_, _, fresh, false, reply) = requests.try_recv().unwrap() else {
        panic!("expected a fresh send")
    };
    assert_ne!(fresh.key, record.key);
    let record = fresh;
    reply.send(Receipt::Unknown).unwrap();
    runtime.update(|state, tx| {
        state.poll_delivery(tx);
    });
    let Command::Deliver(_, lookup_scope, lookup_record, true, reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected a read-only lookup");
    };
    assert_eq!((lookup_scope, lookup_record), (scope.clone(), record));
    let unrelated = crate::draft::Scope {
        thread: "other".into(),
        ..scope.clone()
    };
    unrelated.save(&profile, &draft).unwrap();
    runtime.update(|state, _| state.open_composer("other"));
    reply.send(Receipt::Sent).unwrap();
    runtime.update(|state, tx| {
        state.poll_delivery(tx);
    });
    assert_eq!(scope.load(&profile).unwrap(), None);
    assert_eq!(unrelated.load(&profile).unwrap(), Some(draft.clone()));
    runtime.frame(1. / 60.);
    runtime.update(|_, tx| tx.focus("message-draft", false));
    runtime.frame(1. / 60.);
    let blocked = profile.join("file");
    fs::write(&blocked, b"x").unwrap();
    runtime.state.profile = blocked;
    runtime.paste("!");
    runtime.frame(1. / 60.);
    runtime.state.profile = profile.clone();
    assert_eq!(unrelated.load(&profile).unwrap(), Some(draft));
    runtime.state.suspend_composer(&Err(crate::api::OFFLINE));
    let mut reconnected = runtime.state.status.clone().unwrap();
    reconnected.link.boot = "boot-2".into();
    runtime.state.suspend_composer(&Ok(reconnected));
    runtime.state.save_edit();
    assert_eq!(
        unrelated.load(&profile).unwrap().unwrap().text,
        "Hello 🦀\nagain!"
    );
    runtime.state.suspend_composer(&Err(
        "Workspace identity changed. Close and reopen this window to reconnect.",
    ));
    unrelated.clear(&profile).unwrap();
    runtime.state.save_edit();
    assert_eq!(unrelated.load(&profile).unwrap(), None);
    let attempt = runtime
        .state
        .status
        .as_ref()
        .unwrap()
        .scope("task-creation:thread");
    attempt
        .save(
            &profile,
            &crate::draft::Record {
                text: "Private brief".into(),
                key: None,
            },
        )
        .unwrap();
    runtime.state.thread_denied(true);
    assert!(attempt.load(&profile).unwrap().is_none());
    fs::remove_dir_all(profile).unwrap();
}
