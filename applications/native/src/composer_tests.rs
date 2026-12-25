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
        conversation::{Member, Output, Request},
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
            endpoint: crate::local::Endpoint::Local(1),
            key: "key".into(),
        },
        user: "person".into(),
    };
    let scope = session.scope("thread");
    let (commands, requests) = mpsc::channel();
    let mut state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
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
        messages: Default::default(),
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
    runtime.paste("again @Ad");
    runtime.frame(1. / 60.);
    runtime.update(|state, tx| assert!(state.poll_mentions(tx)));
    let Command::Conversation(_, Request::SearchMentions(query), reply) =
        requests.try_recv().unwrap()
    else {
        panic!("expected an agent search");
    };
    assert_eq!(query, "Ad");
    reply
        .send(Ok(Output::Members(vec![
            Member::test_agent("ada-one", "Ada", "ada-one"),
            Member::test_agent("ada-two", "Ada", "ada-two"),
        ])))
        .ok()
        .unwrap();
    runtime.update(|state, tx| assert!(state.poll_mentions(tx)));
    runtime.frame(1. / 60.);
    for key in [Key::Down, Key::Enter] {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        runtime.key(event.clone());
        runtime.key_up(event);
    }
    runtime.paste("next @Ad");
    runtime.frame(1. / 60.);
    let escape = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    runtime.key(escape.clone());
    runtime.key_up(escape);
    runtime.frame(1. / 60.);
    runtime.update(|state, tx| {
        state.poll_mentions(tx);
    });
    assert!(requests.try_recv().is_err());
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.paste("last");
    for _ in 0..10 {
        runtime.frame(1. / 60.);
    }
    let draft = scope.load(&profile).unwrap().unwrap();
    assert_eq!(draft.text, "Hello 🦀\nagain @ada-two next @Ad\nlast");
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
    assert_eq!(unrelated.load(&profile).unwrap(), Some(draft.clone()));
    runtime.state.suspend_composer(&Err(crate::api::OFFLINE));
    let mut reconnected = runtime.state.status.clone().unwrap();
    reconnected.link.boot = "boot-2".into();
    runtime.state.suspend_composer(&Ok(reconnected));
    runtime.state.save_edit();
    assert_eq!(
        unrelated.load(&profile).unwrap().unwrap().text,
        format!("{}!", draft.text)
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

#[test]
fn mention_search_replaces_only_the_query_and_keeps_the_caret() {
    use super::composer::{insert_mention, mention_query};
    use rune::TextEdit;

    let mut edit = TextEdit::new("🦀 first\n@Ada Lo\nlast");
    edit.set_caret("🦀 first\n@Ada Lo".len());
    let (at, query) = mention_query(&edit).unwrap();
    assert_eq!(query, "Ada Lo");
    insert_mention(&mut edit, at, "agent-id");
    assert_eq!(edit.text, "🦀 first\n@agent-id \nlast");
    assert_eq!(edit.focus, "🦀 first\n@agent-id ".len());
    assert!(mention_query(&TextEdit::new("mail@Ada")).is_none());
}

#[test]
fn mention_before_existing_space_preserves_word_spacing() {
    let mut edit = rune::TextEdit::new("Check @a now");
    edit.set_caret("Check @a".len());
    super::composer::insert_mention(&mut edit, 6, "Mira");
    assert_eq!(edit.text, "Check @Mira now");
    assert_eq!(edit.focus, "Check @Mira ".len());
}

#[test]
fn mentions_display_and_insert_names_handle_stale_replies_escape_and_cursor() {
    use crate::{
        State,
        app::{Command, Session},
        conversation::{Member, Output, Request},
        draft::new_key,
        local::Connection,
        reader::Reader,
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};
    use std::{fs, sync::mpsc};

    let profile = std::env::temp_dir().join(new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let session = Session {
        link: Connection {
            workspace: "workspace".into(),
            boot: "boot".into(),
            endpoint: crate::local::Endpoint::Local(1),
            key: "key".into(),
        },
        user: "person".into(),
    };
    let scope = session.scope("thread");
    let (commands, requests) = mpsc::channel();
    let mut state = State {
        look: Default::default(),
        lost: false,
        navigation: Default::default(),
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
        messages: Default::default(),
        delivery: None,
    };
    state.open_composer("thread");
    let mut runtime = Runtime::new(
        state,
        |state, _| col().w_full().h_full().child(super::composer::view(state)),
        (720., 580.),
        Env::new(false, 2.),
    );
    let key = |k: Key| KeyEvent {
        key: k,
        mods: Mods::default(),
    };
    let rendered_text = |rt: &Runtime<State>, element_key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(element_key) && !el.exiting)
            .and_then(|el| el.text)
    };

    runtime.frame(1. / 60.);
    runtime.update(|_, tx| tx.focus("message-draft", false));
    runtime.frame(1. / 60.);

    runtime.paste("hello");
    let select_all = KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    };
    runtime.key(select_all.clone());
    runtime.key_up(select_all.clone());
    let bold = KeyEvent {
        key: Key::Command('b'),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    };
    runtime.key(bold.clone());
    runtime.key_up(bold);
    runtime.frame(1. / 60.);
    assert_eq!(scope.load(&profile).unwrap().unwrap().text, "**hello**");
    // Chained italic keeps selection inside bold markers.
    let italic = KeyEvent {
        key: Key::Command('i'),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    };
    runtime.key(italic.clone());
    runtime.key_up(italic);
    runtime.frame(1. / 60.);
    assert_eq!(scope.load(&profile).unwrap().unwrap().text, "***hello***");
    // Undo reverts italic in one step and persists; redo restores it.
    let undo = KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    };
    let redo = KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            logo: true,
            shift: true,
            ..Mods::default()
        },
    };
    runtime.key(undo.clone());
    runtime.key_up(undo.clone());
    runtime.frame(1. / 60.);
    assert_eq!(scope.load(&profile).unwrap().unwrap().text, "**hello**");
    runtime.key(redo.clone());
    runtime.key_up(redo);
    runtime.frame(1. / 60.);
    assert_eq!(scope.load(&profile).unwrap().unwrap().text, "***hello***");
    // Extra modifiers and Ctrl-B (macOS Emacs left-caret) do not trigger format shortcuts.
    for ignored in [
        KeyEvent {
            key: Key::Command('b'),
            mods: Mods {
                cmd: true,
                logo: true,
                shift: true,
                ..Mods::default()
            },
        },
        KeyEvent {
            key: Key::Text("b".into()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        },
    ] {
        runtime.key(ignored.clone());
        runtime.key_up(ignored);
        runtime.frame(1. / 60.);
        assert_eq!(scope.load(&profile).unwrap().unwrap().text, "***hello***");
    }
    // Cmd+K wraps selected text into a link and places the caret inside (https://|).
    let link = KeyEvent {
        key: Key::Command('k'),
        mods: Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        },
    };
    runtime.key(select_all.clone());
    runtime.key_up(select_all.clone());
    runtime.key(link.clone());
    runtime.key_up(link);
    runtime.paste("example.com");
    runtime.frame(1. / 60.);
    assert_eq!(
        scope.load(&profile).unwrap().unwrap().text,
        "[***hello***](https://example.com)"
    );
    runtime.key(select_all.clone());
    runtime.key_up(select_all);
    runtime.key(key(Key::Backspace));
    runtime.key_up(key(Key::Backspace));

    // 1. Stale/late reply: type @M (request 1), edit to @Mi before reply 1 arrives.
    runtime.paste("Hi @M");
    runtime.frame(1. / 60.);
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    let Command::Conversation(_, Request::SearchMentions(q1), reply1) =
        requests.try_recv().unwrap()
    else {
        panic!("expected search for M");
    };
    assert_eq!(q1, "M");

    runtime.paste("i");
    runtime.frame(1. / 60.);
    runtime.update(|s, tx| {
        s.poll_mentions(tx);
    });
    assert!(requests.try_recv().is_err());

    // Late reply for "M" is discarded; fresh search for "Mi" starts immediately.
    reply1
        .send(Ok(Output::Members(vec![Member::test_agent(
            "maya-id", "Maya", "Maya",
        )])))
        .unwrap();
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    runtime.frame(1. / 60.);
    assert_eq!(rendered_text(&runtime, "agent-mention-maya-id"), None);
    assert_eq!(
        rendered_text(&runtime, "agent-mention-status").as_deref(),
        Some("Searching mentions…")
    );
    let Command::Conversation(_, Request::SearchMentions(q2), reply2) =
        requests.try_recv().unwrap()
    else {
        panic!("expected follow-up search for Mi");
    };
    assert_eq!(q2, "Mi");

    // 2. Unambiguous Mira displays @Mira (never its 36-char UUID) and inserts @Mira.
    let mira_uuid = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
    reply2
        .send(Ok(Output::Members(vec![Member::test_agent(
            mira_uuid, "Mira", "Mira",
        )])))
        .unwrap();
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    runtime.frame(1. / 60.);
    let shown = rendered_text(&runtime, &format!("agent-mention-{mira_uuid}")).unwrap();
    assert_eq!(shown, "› @Mira");
    assert!(!shown.contains(mira_uuid));

    runtime.key(key(Key::Tab));
    runtime.key_up(key(Key::Tab));
    runtime.frame(1. / 60.);
    assert_eq!(scope.load(&profile).unwrap().unwrap().text, "Hi @Mira ");

    // 3. Ambiguous Ada shows Name (@id), Up wraps around, and Enter inserts @id.
    runtime.paste("cc @Ad");
    runtime.frame(1. / 60.);
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    let Command::Conversation(_, Request::SearchMentions(q3), reply3) =
        requests.try_recv().unwrap()
    else {
        panic!("expected search for Ad");
    };
    assert_eq!(q3, "Ad");
    reply3
        .send(Ok(Output::Members(vec![
            Member::test_agent("ada-one", "Ada", "ada-one"),
            Member::test_agent("ada-two", "Ada", "ada-two"),
        ])))
        .unwrap();
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    runtime.frame(1. / 60.);
    assert_eq!(
        rendered_text(&runtime, "agent-mention-ada-one").as_deref(),
        Some("› Ada (@ada-one)")
    );
    assert_eq!(
        rendered_text(&runtime, "agent-mention-ada-two").as_deref(),
        Some("  Ada (@ada-two)")
    );
    runtime.key(key(Key::Up));
    runtime.key_up(key(Key::Up));
    runtime.frame(1. / 60.);
    assert_eq!(
        rendered_text(&runtime, "agent-mention-ada-two").as_deref(),
        Some("› Ada (@ada-two)")
    );
    runtime.key(key(Key::Enter));
    runtime.key_up(key(Key::Enter));
    runtime.frame(1. / 60.);
    assert_eq!(
        scope.load(&profile).unwrap().unwrap().text,
        "Hi @Mira cc @ada-two "
    );

    // 4. Escape dismisses an in-flight mention and discards its late reply; Enter then adds newline.
    runtime.paste("@Mi");
    runtime.frame(1. / 60.);
    runtime.update(|s, tx| assert!(s.poll_mentions(tx)));
    let Command::Conversation(_, Request::SearchMentions(_), reply4) = requests.try_recv().unwrap()
    else {
        panic!("expected search for Mi");
    };
    runtime.key(key(Key::Escape));
    runtime.key_up(key(Key::Escape));
    reply4
        .send(Ok(Output::Members(vec![Member::test_agent(
            mira_uuid, "Mira", "Mira",
        )])))
        .unwrap();
    runtime.update(|s, tx| {
        s.poll_mentions(tx);
    });
    runtime.frame(1. / 60.);
    assert_eq!(
        rendered_text(&runtime, &format!("agent-mention-{mira_uuid}")),
        None
    );
    runtime.key(key(Key::Enter));
    runtime.key_up(key(Key::Enter));
    runtime.frame(1. / 60.);
    assert_eq!(
        scope.load(&profile).unwrap().unwrap().text,
        "Hi @Mira cc @ada-two @Mi\n"
    );

    // 5. Cursor / selection / double-space boundaries.
    let mut selected = TextEdit::new("@Mira");
    selected.set_selection(1, 5);
    assert!(super::composer::mention_query(&selected).is_none());
    assert!(super::composer::mention_query(&TextEdit::new("@Ada  ")).is_none());
    assert!(super::composer::mention_query(&TextEdit::new("@ Ada")).is_none());

    // 6. Toolbar buttons fit in viewport, persist, restore focus to message-draft, and Mention opens picker mid-word.
    let elements = runtime.elements();
    for kind in ["mention", "link", "bold", "italic", "list", "quote", "code"] {
        let rect = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(&format!("format-{kind}")))
            .expect("format button mounted")
            .rect;
        assert!(
            rect[2] > 0. && rect[0] + rect[2] <= 720.,
            "format-{kind} overflows viewport: {rect:?}"
        );
    }
    let click = |rt: &mut Runtime<State>, element_key: &str| {
        let rect = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(element_key))
            .unwrap()
            .rect;
        let (x, y) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    };
    runtime.paste("word");
    runtime.frame(1. / 60.);
    click(&mut runtime, "format-mention");
    let focused = runtime
        .elements()
        .into_iter()
        .find(|el| el.focused && !el.exiting)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("message-draft"));
    assert!(
        scope
            .load(&profile)
            .unwrap()
            .unwrap()
            .text
            .ends_with("word @")
    );
    runtime.update(|s, tx| {
        s.poll_mentions(tx);
    });
    runtime.frame(1. / 60.);
    assert_eq!(
        rendered_text(&runtime, "agent-mention-status").as_deref(),
        Some("Type a name or program.")
    );

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn markdown_formats_preserve_selection_and_surrounding_text() {
    use super::composer::{format_text, insert_mention};
    use rune::TextEdit;

    for (kind, expected, expected_range) in [
        ("bold", "Hi **世界**!", (5, 11)),
        ("italic", "Hi *世界*!", (4, 10)),
        ("link", "Hi [世界](https://)!", (20, 20)),
        ("code", "Hi `世界`!", (4, 10)),
    ] {
        let mut edit = TextEdit::new("Hi 世界!");
        edit.set_selection(3, 9);
        assert!(format_text(&mut edit, kind));
        assert_eq!(edit.text, expected);
        assert_eq!(edit.range(), expected_range);
        // Undo restores original text and exact selection; redo restores formatted state and range.
        edit.undo();
        assert_eq!(edit.text, "Hi 世界!");
        assert_eq!(edit.range(), (3, 9));
        edit.redo();
        assert_eq!(edit.text, expected);
        assert_eq!(edit.range(), expected_range);
    }

    // Empty-selection formatting places caret inside delimiters and round-trips through undo/redo.
    for (kind, expected, caret) in [
        ("bold", "****", 2),
        ("italic", "**", 1),
        ("link", "[](https://)", 1),
        ("code", "``", 1),
        ("list", "- ", 2),
        ("quote", "> ", 2),
        ("mention", "@", 1),
    ] {
        let mut edit = TextEdit::default();
        assert!(format_text(&mut edit, kind));
        assert_eq!(edit.text, expected);
        assert_eq!(edit.range(), (caret, caret));
        edit.undo();
        assert_eq!(edit.text, "");
        assert_eq!(edit.range(), (0, 0));
        edit.redo();
        assert_eq!(edit.text, expected);
        assert_eq!(edit.range(), (caret, caret));
    }

    // Multiline list/quote prefix line starts even when caret is mid-line or selection is partial.
    for (kind, prefix) in [("list", "- "), ("quote", "> ")] {
        let mut full = TextEdit::new("one\ntwo");
        full.set_selection(0, 7);
        assert!(format_text(&mut full, kind));
        assert_eq!(full.text, format!("{prefix}one\n{prefix}two"));

        let mut mid = TextEdit::new("first\nsecond");
        mid.set_caret("first\nsecond".len());
        assert!(format_text(&mut mid, kind));
        assert_eq!(mid.text, format!("first\n{prefix}second"));
        assert_eq!(mid.range(), (mid.text.len(), mid.text.len()));
        mid.undo();
        assert_eq!(mid.text, "first\nsecond");
        assert_eq!(mid.range(), ("first\nsecond".len(), "first\nsecond".len()));

        let mut partial = TextEdit::new("foo bar\nbaz qux");
        partial.set_selection(4, 11);
        assert!(format_text(&mut partial, kind));
        assert_eq!(partial.text, format!("{prefix}foo bar\n{prefix}baz qux"));

        let mut trailing_nl = TextEdit::new("one\ntwo");
        trailing_nl.set_selection(0, 4);
        assert!(format_text(&mut trailing_nl, kind));
        assert_eq!(trailing_nl.text, format!("{prefix}one\ntwo"));
    }

    // Multiline code fences cleanly both standalone and mid-line, preserving inner selection.
    let mut fenced = TextEdit::new("a\nb");
    fenced.set_selection(0, 3);
    assert!(format_text(&mut fenced, "code"));
    assert_eq!(fenced.text, "```\na\nb\n```");
    assert_eq!(fenced.selected(), "a\nb");

    let mut mid_fenced = TextEdit::new("hi a\nb bye");
    mid_fenced.set_selection(3, 6);
    assert!(format_text(&mut mid_fenced, "code"));
    assert_eq!(mid_fenced.text, "hi \n```\na\nb\n```\n bye");
    assert_eq!(mid_fenced.selected(), "a\nb");

    // Mention button adds leading space mid-word and undo restores original caret.
    let mut mention = TextEdit::new("Hello");
    mention.set_caret(5);
    assert!(format_text(&mut mention, "mention"));
    assert_eq!(mention.text, "Hello @");
    assert_eq!(mention.range(), (7, 7));

    let mut pick = TextEdit::new("Hi @Ad");
    pick.set_caret(6);
    insert_mention(&mut pick, 3, "Ada");
    assert_eq!(pick.text, "Hi @Ada ");
    assert_eq!(pick.range(), (8, 8));
    pick.undo();
    assert_eq!(pick.text, "Hi @Ad");
    assert_eq!(pick.range(), (6, 6));
    pick.redo();
    assert_eq!(pick.text, "Hi @Ada ");
    assert_eq!(pick.range(), (8, 8));

    // IME preedit blocks formatting without mutating text or undo history.
    let mut composing = TextEdit::new("hello");
    composing.set_caret(5);
    composing.ime(&rune::Ime::Preedit("a".into(), Some((0, 1)), Vec::new()));
    assert!(!format_text(&mut composing, "bold"));
    assert_eq!(composing.text, "hello");
}
