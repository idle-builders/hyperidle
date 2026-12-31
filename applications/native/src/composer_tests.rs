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
    use rune::{Env, Key, KeyEvent, Mods, Runtime, col};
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
        status: Ok(session),
        commands: Some(commands),
        reader: Reader::test_thread(),
        moment: None,
        ..crate::initial(profile.clone())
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
    // Blank text: Send is off, and Return neither sends nor adds a line.
    let off = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("send-message") && el.disabled)
    };
    assert!(off(&runtime));
    let plain = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    runtime.paste(" ");
    runtime.key(plain.clone());
    runtime.key_up(plain);
    runtime.frame(1. / 60.);
    assert!(off(&runtime));
    assert_eq!(runtime.state.composer.draft_text(), " ");
    let back = KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    };
    runtime.key(back.clone());
    runtime.key_up(back);
    assert!(requests.try_recv().is_err());
    runtime.paste("Hello 🦀");
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    runtime.key(enter.clone());
    runtime.key_up(enter);
    runtime.paste("again @Ad");
    runtime.frame(1. / 60.);
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    runtime.paste("last");
    for _ in 0..10 {
        runtime.frame(1. / 60.);
    }
    let draft = scope.load(&profile).unwrap().unwrap();
    assert_eq!(draft.text, "Hello 🦀\nagain @Ad\nlast");
    assert!(draft.key.is_none());
    let send = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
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
        .send(Receipt::Refused(
            "Message conflicted with an earlier send.".into(),
        ))
        .unwrap();
    runtime.update(|state, tx| {
        state.poll_delivery(tx);
    });
    // What was typed while it was on its way stays with it.
    let mut draft = draft;
    draft.text.push_str("late");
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
    unrelated
        .save(&profile, &draft.text, draft.key.as_deref())
        .unwrap();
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
    runtime.state.save_edit();
    assert_eq!(
        unrelated.load(&profile).unwrap().unwrap().text,
        format!("{}!", draft.text)
    );
    runtime.state.suspend_composer();
    unrelated.clear(&profile).unwrap();
    runtime.state.save_edit();
    assert_eq!(unrelated.load(&profile).unwrap(), None);
    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn send_trims_text_keeps_draft_and_safe_repeat_clears_and_keeps_focus_and_ignores_ime_return() {
    use crate::{
        State,
        app::{Command, Session},
        draft::{Record, new_key},
        local::Connection,
        reader::Reader,
        send::Receipt,
    };
    use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, col};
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
        status: Ok(session),
        commands: Some(commands),
        reader: Reader::test_thread(),
        moment: None,
        ..crate::initial(profile.clone())
    };
    state.open_composer("thread");
    let mut rt = Runtime::new(
        state,
        |state, _| col().w_full().h_full().child(super::composer::view(state)),
        (720., 580.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    rt.update(|_, tx| tx.focus("message-draft", false));
    rt.frame(1. / 60.);

    // 1. Untrimmed draft is persisted while editing; Return during IME preedit does not send.
    rt.paste("  Hello 🦀\nagain  \n");
    rt.frame(1. / 60.);
    let raw_draft = Record {
        text: "  Hello 🦀\nagain  \n".into(),
        key: None,
    };
    assert_eq!(scope.load(&profile).unwrap(), Some(raw_draft.clone()));
    rt.ime(Ime::Preedit("に".into(), Some((0, 3)), Vec::new()));
    rt.frame(1. / 60.);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter.clone());
    rt.frame(1. / 60.);
    assert!(
        requests.try_recv().is_err(),
        "IME composing Return must not send"
    );
    rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(1. / 60.);

    // 2. Return sends trimmed text and saves trimmed text with clientKey on disk.
    rt.key(enter.clone());
    rt.key_up(enter.clone());
    rt.frame(1. / 60.);
    let Command::Deliver(_, _, sent, false, reply) = requests.try_recv().unwrap() else {
        panic!("expected a send");
    };
    assert_eq!(sent.text, "Hello 🦀\nagain");
    assert!(sent.key.is_some());
    assert_eq!(scope.load(&profile).unwrap(), Some(sent.clone()));

    // 3. Refusal restores the untrimmed draft in the box and on disk.
    reply
        .send(Receipt::Refused("Server refused the message.".into()))
        .unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    rt.frame(1. / 60.);
    assert_eq!(rt.state.composer.draft_text(), raw_draft.text);
    assert_eq!(scope.load(&profile).unwrap(), Some(raw_draft));

    // 4. Re-sending trims again, Unknown triggers read-only lookup with the same trimmed record,
    //    and Sent clears the box while keeping focus on message-draft.
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(1. / 60.);
    let Command::Deliver(_, _, retry, false, reply) = requests.try_recv().unwrap() else {
        panic!("expected a retry send");
    };
    assert_eq!(retry.text, "Hello 🦀\nagain");
    reply.send(Receipt::Unknown).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    let Command::Deliver(_, _, lookup, true, reply) = requests.try_recv().unwrap() else {
        panic!("expected a read-only lookup");
    };
    assert_eq!(lookup, retry);
    reply.send(Receipt::Sent).unwrap();
    rt.update(|s, tx| assert!(s.poll_delivery(tx)));
    rt.frame(1. / 60.);
    assert_eq!(rt.state.composer.draft_text(), "");
    assert_eq!(scope.load(&profile).unwrap(), None);
    let focused = rt
        .elements()
        .into_iter()
        .find(|el| el.focused && !el.exiting)
        .and_then(|el| el.key);
    assert_eq!(focused.as_deref(), Some("message-draft"));

    fs::remove_dir_all(profile).unwrap();
}

mod box_and_picker {
    //! The box in the conversation, as a person uses it: thread.spec.ts and Composer.tsx.

    use crate::{design::theme, navigation::refresh_tests::Live, route::Route};
    use rune::{Key, KeyEvent, Mods};
    use std::{fs, path::PathBuf, time::Instant};

    const PEOPLE: &str = r#"[
        {"id":"a1","name":"Builder","kind":"ai","ownerUserId":"u","discipline":"Engineering","status":"active"},
        {"id":"a2","name":"Designer","kind":"ai","ownerUserId":"maya","discipline":"Design","status":"active"},
        {"id":"a3","name":"Facilitation","kind":"ai","status":"active"},
        {"id":"u","name":"Finn Olsen","kind":"human","status":"active"},
        {"id":"h1","name":"Ivy","kind":"human","status":"active"},
        {"id":"h2","name":"Jon","kind":"human","status":"active"},
        {"id":"h3","name":"Kim","kind":"human","status":"active"},
        {"id":"maya","name":"Maya Chen","kind":"human","discipline":"Support","status":"active"},
        {"id":"old","name":"Old Hand","kind":"human","status":"inactive"},
        {"id":"r","name":"Retired","kind":"ai","status":"retired"},
        {"id":"run","name":"Claude for Finn","kind":"ai","run":true,"status":"active"}
    ]"#;
    const THREAD: &str = r#"{"thread":{"id":"t","computedTitle":"Rollout"},"messages":[]}"#;
    const EVERYONE: [&str; 10] = [
        "a1",
        "a2",
        "a3",
        "h1",
        "h2",
        "h3",
        "maya",
        "old",
        "program:claude",
        "program:codex",
    ];

    struct Desk {
        live: Live,
        profile: PathBuf,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.profile);
        }
    }

    impl Desk {
        fn open() -> Self {
            let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
            fs::create_dir(&profile).unwrap();
            let mut live = Live::new();
            live.rt.state.profile = profile.clone();
            live.answer("search_users", PEOPLE);
            live.answer("open_thread", THREAD);
            live.rt.update(|s, tx| {
                s.sync_sidebar();
                s.go(Route::conversation("t"), tx);
            });
            let mut boxed = Self { live, profile };
            boxed.until("the conversation", |live| {
                live.rt.find("message-draft").is_some()
                    && live
                        .rt
                        .state
                        .sidebar
                        .as_ref()
                        .is_some_and(|s| s.data.people().is_some())
            });
            boxed.live.focus("message-draft");
            boxed
        }

        fn until(&mut self, what: &str, done: impl Fn(&Live) -> bool) {
            let asked = Instant::now();
            loop {
                // No read is under way at the end, so none can arrive under the next key.
                let quiet = crate::load::quiet();
                self.live.work();
                self.live.poll();
                if quiet && crate::load::quiet() && done(&self.live) {
                    break;
                }
                assert!(asked.elapsed().as_secs() < 10, "never: {what}");
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            self.live.poll();
        }

        fn type_in(&mut self, words: &str) {
            self.live.rt.paste(words);
            self.live.poll();
        }

        fn hit_with(&mut self, key: Key, mods: Mods) {
            let event = KeyEvent { key, mods };
            self.live.rt.key(event.clone());
            self.live.rt.key_up(event);
            self.live.poll();
        }

        fn hit(&mut self, key: Key) {
            self.hit_with(key, Mods::default());
        }

        fn shift_return(&mut self) {
            self.hit_with(
                Key::Enter,
                Mods {
                    shift: true,
                    ..Mods::default()
                },
            );
        }

        fn delete(&mut self, times: usize) {
            for _ in 0..times {
                self.hit(Key::Backspace);
            }
        }

        fn words(&self) -> String {
            self.live.rt.state.composer.draft_text().to_owned()
        }

        fn has(&self, key: &str) -> bool {
            self.live
                .rt
                .elements()
                .into_iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(key))
        }

        fn off(&self, key: &str) -> bool {
            self.live
                .rt
                .elements()
                .into_iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(key) && e.disabled)
        }

        /// The ids the picker offers, top to bottom, the chosen one starred.
        fn offered(&self) -> Vec<String> {
            let mut rows: Vec<_> = self
                .live
                .rt
                .elements()
                .into_iter()
                .filter(|e| !e.exiting && e.role == "option")
                .collect();
            rows.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
            rows.iter()
                .map(|e| {
                    let id = e.key.as_deref().unwrap().strip_prefix("mention-").unwrap();
                    let chosen = if e.fill == theme().accent_soft {
                        "*"
                    } else {
                        ""
                    };
                    format!("{chosen}{id}")
                })
                .collect()
        }

        fn ids(&self) -> Vec<String> {
            self.offered()
                .into_iter()
                .map(|id| id.trim_start_matches('*').to_owned())
                .collect()
        }

        fn delivered(&mut self) -> Vec<String> {
            self.live.work();
            self.live
                .sent()
                .into_iter()
                .filter(|r| r.starts_with("send_message "))
                .collect()
        }
    }

    #[test]
    fn a_bare_at_offers_everyone_over_the_box_with_what_they_do() {
        let mut b = Desk::open();
        b.type_in("Thanks @");
        assert_eq!(b.ids(), EVERYONE, "no cap, no self, no retired, no run");
        assert_eq!(b.offered()[0], "*a1");
        for words in [
            "Hand to",
            "agents and people, same list",
            "BU",
            "Builder",
            "Your agent · Engineering",
            "idle",
            "Maya's agent · Design",
            "Agent",
            "MC",
            "Person · Support",
            "away",
            "CL",
            "claude",
            "Starts a new Claude run",
            "CX",
            "↑↓",
            " choose",
            " hand off",
            "esc",
            " keep it",
        ] {
            assert!(b.live.shows(words), "{words}: {:?}", b.live.shown());
        }
        let y = |key: &str| b.live.rt.find(key).unwrap().1;
        assert!(y("picker") < y("composer-box"), "above the box");
    }

    #[test]
    fn arrows_go_round_and_return_and_tab_put_the_name_at_the_caret() {
        let mut b = Desk::open();
        b.type_in("@");
        b.hit(Key::Up);
        assert_eq!(b.offered().last().unwrap(), "*program:codex");
        b.hit(Key::Down);
        b.hit(Key::Down);
        assert_eq!(b.offered()[1], "*a2");
        b.hit(Key::Enter);
        assert_eq!(b.words(), "@Designer ");
        assert!(!b.has("picker"));
        assert!(b.delivered().is_empty(), "Return picked, it did not send");
        b.type_in("and @fac");
        b.hit(Key::Tab);
        assert_eq!(b.words(), "@Designer and @Facilitation ");
        assert_eq!(b.live.focused().as_deref(), Some("message-draft"));
        b.type_in("x");
        assert_eq!(b.words(), "@Designer and @Facilitation x");
    }

    #[test]
    fn what_follows_the_caret_stays_as_it_is() {
        let mut b = Desk::open();
        b.type_in("Check @ma now");
        for _ in 0.." now".len() {
            b.hit(Key::Left);
        }
        assert_eq!(b.ids(), ["maya"]);
        b.hit(Key::Enter);
        // Composer.tsx leaves the space that was there beside the one it writes.
        assert_eq!(b.words(), "Check @Maya Chen  now");
        b.type_in("!");
        assert_eq!(b.words(), "Check @Maya Chen ! now");
    }

    #[test]
    fn a_click_picks_and_the_box_keeps_the_keyboard() {
        let mut b = Desk::open();
        b.type_in("hi @i");
        b.live.click("mention-h1");
        assert_eq!(b.words(), "hi @Ivy ");
        assert_eq!(b.live.focused().as_deref(), Some("message-draft"));
        assert!(!b.has("picker"));
    }

    #[test]
    fn a_message_is_written_with_the_picker_and_sent_with_return() {
        let mut b = Desk::open();
        b.type_in("Thanks @");
        assert!(b.has("picker"));
        b.hit(Key::Escape);
        assert!(!b.has("picker"));
        b.type_in("Ma");
        assert!(!b.has("picker"), "esc closed it for that @");
        b.delete(3);
        b.type_in("@Ma");
        assert_eq!(b.ids(), ["maya"]);
        b.hit(Key::Enter);
        assert_eq!(b.words(), "Thanks @Maya Chen ");
        b.type_in("I will read it today.");
        b.live.answer("send_message", "null");
        b.hit(Key::Enter);
        let sent = b.delivered();
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].contains(r#""text":"Thanks @Maya Chen I will read it today.""#),
            "{sent:?}"
        );
    }

    #[test]
    fn shift_return_starts_a_line_and_the_picker_follows_the_caret() {
        let mut b = Desk::open();
        b.type_in("one");
        b.shift_return();
        b.type_in("@bu");
        assert_eq!(b.words(), "one\n@bu");
        assert_eq!(b.ids(), ["a1"]);
        b.hit(Key::Left);
        b.hit(Key::Left);
        b.hit(Key::Left);
        assert!(!b.has("picker"), "the caret left the @");
        b.hit(Key::Right);
        assert!(b.has("picker"));
    }

    #[test]
    fn the_picker_is_opened_by_the_bar_and_nothing_matching_closes_it() {
        let mut b = Desk::open();
        b.type_in("word");
        b.live.click("format-mention");
        b.live.poll();
        assert_eq!(b.words(), "word @");
        assert_eq!(b.ids().len(), 10);
        assert_eq!(b.live.focused().as_deref(), Some("message-draft"));
        b.type_in("zzz");
        assert!(!b.has("picker"));
        assert!(!b.live.shows("No matching people, agents, or programs."));
    }

    #[test]
    fn another_place_names_its_box_and_opens_with_everyone() {
        let mut b = Desk::open();
        b.live.rt.update(|s, tx| s.new_conversation(tx));
        b.live.poll();
        b.live.focus("message-draft");
        for words in ["Bring in", " bring in", " close"] {
            assert!(b.live.shows(words), "{words}");
        }
        b.hit(Key::Escape);
        assert!(!b.has("picker"));
        b.live.rt.update(|s, tx| {
            s.suspend_composer();
            s.open_new_conversation(tx);
        });
        b.live.poll();
        b.live.focus("message-draft");
        // Bold leaves `opening` on and puts the caret after `**`, so picking adds a leading space.
        b.live.click("format-bold");
        b.live.poll();
        assert_eq!(b.words(), "****");
        b.hit(Key::Enter);
        assert_eq!(b.words(), "** @Builder **", "a space before the name");
        assert!(!b.has("picker"));
    }

    #[test]
    fn a_message_on_its_way_leaves_the_box_as_it_was_but_for_send() {
        let mut b = Desk::open();
        b.type_in("  Hold on  ");
        assert!(!b.off("send-message"));
        b.hit(Key::Enter);
        assert!(b.off("send-message"));
        assert!(b.has("composer-box") && b.has("format-bar"));
        for gone in ["Sending…", "Checking delivery…", "retry-message"] {
            assert!(!b.has(gone) && !b.live.shows(gone), "{gone}");
        }
        // It can still be written in, and a second Return sends nothing.
        b.type_in("and more");
        b.hit(Key::Enter);
        b.live.answer(
            "send_message",
            r#"={"ok":false,"problems":[{"code":"thread_closed","message":"The thread is closed."}]}"#,
        );
        b.until("the refusal", |live| live.shows("The thread is closed."));
        assert_eq!(b.words(), "  Hold on  and more");
        assert_eq!(b.delivered().len(), 1);
        assert!(b.delivered()[0].contains(r#""text":"Hold on""#));
        let y = |key: &str| b.live.rt.find(key).unwrap().1;
        assert!(y("thread-problem") < y("composer"));
        assert!(!b.off("send-message"));
    }

    #[test]
    fn send_is_off_for_blank_and_no_length_is_refused_here() {
        let mut b = Desk::open();
        assert!(b.off("send-message"));
        b.type_in(" \u{feff}\u{2003} ");
        assert!(b.off("send-message"));
        b.type_in(&"a".repeat(20_000));
        assert!(!b.off("send-message"));
        assert!(!b.live.shows("Message is too long."));
    }

    /// A key as the recorder names it: `Alt+Shift+ArrowLeft`, `Meta+z`.
    fn chord(name: &str) -> (Key, Mods) {
        let mut mods = Mods::default();
        let mut parts: Vec<&str> = name.split('+').collect();
        let last = parts.pop().unwrap();
        for part in parts {
            match part {
                "Meta" => mods.cmd = true,
                "Alt" => mods.alt = true,
                "Control" => mods.ctrl = true,
                "Shift" => mods.shift = true,
                other => panic!("{other}"),
            }
        }
        let key = match last {
            "ArrowLeft" => Key::Left,
            "ArrowRight" => Key::Right,
            "ArrowUp" => Key::Up,
            "ArrowDown" => Key::Down,
            "Home" => Key::Home,
            "End" => Key::End,
            "Backspace" => Key::Backspace,
            "Delete" => Key::Delete,
            "Enter" => Key::Enter,
            "Escape" => Key::Escape,
            "Tab" => Key::Tab,
            text => Key::Text(text.to_owned()),
        };
        (key, mods)
    }

    #[test]
    fn copy_and_cut_take_only_the_selected_words() {
        let mut desk = Desk::open();
        desk.type_in("first\néà あい");
        let mut press = |name| {
            let (key, mods) = chord(name);
            desk.hit_with(key, mods);
            if name.starts_with("Meta") {
                assert_eq!(desk.live.rt.take_copy_request().as_deref(), Some("あい"));
            }
            desk.words()
        };
        press("Alt+Shift+ArrowLeft");
        assert_eq!(press("Meta+c"), "first\néà あい");
        assert_eq!(press("Meta+x"), "first\néà ");
    }

    #[test]
    fn undo_goes_back_a_run_of_typing_at_a_time_and_redo_follows() {
        let cmd = Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        };
        let cmd_shift = Mods { shift: true, ..cmd };
        let mut b = Desk::open();
        let typed = |b: &mut Desk, words: &str| {
            for c in words.chars() {
                b.hit(Key::Text(c.to_string()));
            }
        };
        let z = || Key::Text("z".into());
        typed(&mut b, "one");
        b.live
            .rt
            .update(|s, _| s.composer.age_change(std::time::Duration::from_secs(1)));
        typed(&mut b, " two");
        b.delete(2);
        typed(&mut b, "ee");
        b.shift_return();
        typed(&mut b, "x");
        // Composed text after a deletion, as Japanese input sends it: no key arrives.
        b.delete(1);
        b.live
            .rt
            .ime(rune::Ime::Preedit("にほ".into(), None, Vec::new()));
        b.live.poll();
        b.live
            .rt
            .ime(rune::Ime::Preedit(String::new(), None, Vec::new()));
        b.live.rt.ime(rune::Ime::Commit("日本".into()));
        b.live.poll();
        let whole = "one tee\n日本";
        let steps = [
            whole,
            "one tee\n",
            "one tee\nx",
            "one tee\n",
            "one tee",
            "one t",
            "one two",
            "one",
            "",
        ];
        assert_eq!(b.words(), whole);
        for back in &steps[1..] {
            b.hit_with(z(), cmd);
            assert_eq!(b.words(), *back);
        }
        for forth in steps.iter().rev().skip(1) {
            b.hit_with(z(), cmd_shift);
            assert_eq!(b.words(), *forth);
        }
    }

    #[test]
    fn home_and_end_follow_wrapping_but_shift_reaches_the_whole_box() {
        let mut desk = Desk::open();
        let text = "one two three four five six seven eight nine ten ".repeat(12);
        desk.type_in(&text);
        let at = text.len() / 2 + 3;
        let mut moved = |name| {
            desk.live
                .rt
                .update(|s, _| s.composer.edit_mut().set_selection(at, at));
            desk.live.poll();
            let (key, mods) = chord(name);
            desk.hit_with(key, mods);
            desk.live.rt.state.composer.edit().range()
        };
        let (start, _) = moved("Home");
        let (_, end) = moved("End");
        assert!(0 < start && start < at && at < end && end < text.len());
        assert_eq!(moved("Meta+ArrowLeft"), (start, start));
        assert_eq!(moved("Meta+ArrowRight"), (end, end));
        assert_eq!(moved("Shift+Home"), (0, at));
        assert_eq!(moved("Shift+End"), (at, text.len()));
    }

    /// Where the box still differs, by press and the selection it starts from (a flow: `0, 0`).
    /// Each only moves the caret or the selection; text and what is sent match.
    const DIFFERS: &[(&str, usize, usize)] = &[
        // A line down lands by the drawn column, a pixel apart from Chromium's.
        ("ArrowDown", 14, 14),
        ("Control+n", 14, 14),
        ("Shift+ArrowDown", 14, 14),
        ("Shift+Control+n", 14, 14),
        // ⇧⌥↑ and ⇧⌥↓ go by a drawn line there, by a paragraph here. Only the field has the
        // drawn lines, and it takes the key as it is or not at all.
        ("Shift+Alt+ArrowDown", 0, 0),
        ("Shift+Alt+ArrowDown", 5, 5),
        ("Shift+Alt+ArrowDown", 7, 7),
        ("Shift+Alt+ArrowDown", 14, 14),
        ("Shift+Alt+ArrowDown", 26, 26),
        ("Shift+Alt+ArrowUp", 63, 63),
        // A line move that crosses the far end of what is picked stops on it there.
        ("Shift+ArrowUp", 4, 12),
        ("Shift+Alt+ArrowUp", 4, 12),
        ("Shift+Alt+ArrowDown", 4, 12),
        ("Shift+Control+p", 4, 12),
        ("Shift+ArrowDown", 30, 17),
        ("Shift+Alt+ArrowDown", 30, 17),
        ("Shift+Control+n", 30, 17),
    ];

    /// Every press and sequence recorded in the old box (`tools/parity/record-box.mjs`): the same
    /// text, selection, picker and sent words here. Where undo, a word's keys at a line's edge,
    /// Control+O and Control+T now do what a Mac text field does, the table says that instead.
    #[test]
    fn keys_do_in_the_box_what_they_did_in_the_old_one() {
        use serde_json::Value;
        let table: Value = serde_json::from_str(include_str!("box_keys.json")).unwrap();
        let text = table["text"].as_str().unwrap();
        let num = |v: &Value| v.as_u64().unwrap() as usize;
        let mut wrong = Vec::new();
        let mut desk = Desk::open();
        for press in table["presses"].as_array().unwrap() {
            let (anchor, focus, name) =
                (num(&press[0]), num(&press[1]), press[2].as_str().unwrap());
            desk.live.rt.update(|s, _| {
                *s.composer.edit_mut() = rune::TextEdit::new(text);
                s.composer.edit_mut().set_selection(anchor, focus);
            });
            desk.live.focus("message-draft");
            desk.live.poll();
            let (key, mods) = chord(name);
            let selectors: &[&str] = match name {
                "Control+o" => &["insertNewlineIgnoringFieldEditor:", "moveBackward:"],
                "Control+t" => &["transpose:"],
                _ => &[],
            };
            desk.hit_with(key, mods);
            if !selectors.is_empty() {
                desk.live
                    .rt
                    .core_mut()
                    .queue_edit_commands(rune::edit::KeyCommands::from_macos_selectors(selectors));
                desk.live.work();
                desk.live.poll();
                desk.live.poll();
            }
            let edit = desk.live.rt.state.composer.edit();
            let after = press[5].as_str().unwrap_or(text);
            let mut got = (edit.anchor, edit.focus, edit.text.as_str());
            let mut want = (num(&press[3]), num(&press[4]), after);
            // Extending a picked range may point the other way; what is picked is the same.
            if name.starts_with("Shift") && anchor != focus {
                got = (got.0.min(got.1), got.0.max(got.1), got.2);
                want = (want.0.min(want.1), want.0.max(want.1), want.2);
            }
            if got.2 != want.2 || (got != want) != DIFFERS.contains(&(name, anchor, focus)) {
                wrong.push(format!(
                    "{name} at {anchor},{focus}: old {want:?} here {got:?}"
                ));
            }
        }
        for flow in table["flows"].as_array().unwrap() {
            let name = flow["name"].as_str().unwrap();
            let mut desk = Desk::open();
            desk.live.answer(
                "send_message",
                r#"{"thread":{"id":"t","deletedAt":null},"message":{"id":"m","threadId":"t","senderId":"u","clientKey":"$key","type":"plain","redactedAt":null,"deletedAt":null,"payload":{"text":"$text"}}}"#,
            );
            for step in flow["steps"].as_array().unwrap() {
                let step = step.as_str().unwrap();
                if let Some(words) = step.strip_prefix("type:") {
                    for c in words.chars() {
                        desk.hit(Key::Text(c.to_string()));
                    }
                } else if let Some(words) = step.strip_prefix("paste:") {
                    desk.type_in(words);
                } else if let Some(button) = step.strip_prefix("click:") {
                    desk.live
                        .click(&format!("format-{}", button.to_lowercase()));
                } else if let Some(selector) = match step {
                    "Meta+Backspace" => Some("deleteToBeginningOfLine:"),
                    "Control+y" => Some("yank:"),
                    "Control+t" => Some("transpose:"),
                    _ => None,
                } {
                    // The Mac sends selectors, which share Rune's kill buffer.
                    desk.live.rt.core_mut().queue_edit_commands(
                        rune::edit::KeyCommands::from_macos_selectors(&[selector]),
                    );
                } else {
                    let (key, mods) = chord(step);
                    desk.hit_with(key, mods);
                }
                desk.live.work();
                desk.live.poll();
                desk.live.poll();
            }
            let sent: Vec<String> = desk
                .delivered()
                .iter()
                .map(|r| {
                    let body: Value = serde_json::from_str(&r["send_message ".len()..]).unwrap();
                    body["text"].as_str().unwrap().to_owned()
                })
                .collect();
            let edit = desk.live.rt.state.composer.edit();
            let sel = edit.range();
            let utf16 = |at: usize| edit.text[..at].encode_utf16().count();
            let got = (
                edit.text.clone(),
                [utf16(sel.0), utf16(sel.1)],
                sent,
                desk.has("picker"),
            );
            let want = (
                flow["text"].as_str().unwrap().to_owned(),
                [num(&flow["sel"][0]), num(&flow["sel"][1])],
                flow["sent"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_str().unwrap().to_owned())
                    .collect(),
                flow["picker"].as_bool().unwrap(),
            );
            let focused = desk.live.focused().as_deref() == Some("message-draft");
            if focused != flow["focused"].as_bool().unwrap() {
                wrong.push(format!(
                    "{name}: unexpected focus {:?}",
                    desk.live.focused()
                ));
            }
            if got.0 != want.0
                || got.2 != want.2
                || got.3 != want.3
                || (got != want) != DIFFERS.contains(&(name, 0, 0))
            {
                wrong.push(format!("{name}: old {want:?} here {got:?}"));
            }
        }
        assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn picker_escape_reopen_keys_shrinking_list_selection_and_unloaded_people() {
        let cmd_z = Mods {
            cmd: true,
            logo: true,
            ..Mods::default()
        };
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let mut b = Desk::open();

        // Escape closes only for that @: moving caret away and back keeps it closed;
        // a second @ opens it; a format button clears closed_at; deleting @ and retyping opens it.
        b.type_in("hi @ma");
        assert_eq!(b.ids(), ["maya"]);
        b.hit(Key::Escape);
        assert!(!b.has("picker"));
        b.hit(Key::Left);
        b.hit(Key::Left);
        b.hit(Key::Left);
        b.hit(Key::Right);
        b.hit(Key::Right);
        b.hit(Key::Right);
        assert!(
            !b.has("picker"),
            "moving caret keeps Escape closed for that @"
        );
        b.type_in(" @bu");
        assert_eq!(b.ids(), ["a1"], "a second @ opens the picker");
        b.hit_with(Key::Enter, shift);
        assert_eq!(b.words(), "hi @ma @Builder ", "Shift+Enter picks when open");
        b.delete("Builder ".len());
        b.type_in("bu");
        b.hit(Key::Escape);
        assert!(!b.has("picker"));
        b.live.click("format-list");
        b.live.poll();
        assert_eq!(b.words(), "- hi @ma @bu");
        assert_eq!(b.ids(), ["a1"], "format button clears closed_at");
        b.hit_with(Key::Tab, shift);
        assert_eq!(b.words(), "- hi @ma @Builder ", "Shift+Tab picks when open");

        // Selection instead of caret uses selection start (like textarea.selectionStart).
        b.delete(b.words().len());
        b.type_in("hi @ma there");
        // Select "ma " backwards (anchor=7, focus=4 -> range().0 == 4 -> bare `@` at 3).
        b.live
            .rt
            .update(|s, _| s.composer.edit_mut().set_selection(7, 4));
        b.live.poll();
        assert_eq!(b.ids().len(), 10, "bare @ at selectionStart=4");
        b.hit(Key::Enter);
        assert_eq!(
            b.words(),
            "hi @Builder ma there",
            "picking replaces from @ to selectionStart, keeping selection tail"
        );
        // Format Mention with caret inside a word inserts space + @ and opens picker.
        b.live.rt.update(|s, _| {
            let e = s.composer.edit_mut();
            e.set_selection(0, e.text.len());
            e.insert("hello");
            e.set_caret(2);
        });
        b.live.poll();
        b.live.click("format-mention");
        b.live.poll();
        assert_eq!(b.words(), "he @llo");
        assert_eq!(b.ids().len(), 10);
        b.hit(Key::Enter);
        assert_eq!(b.words(), "he @Builder llo");

        // Every format button with nothing, word, multiline, and emoji selected is one undo step.
        for (btn_key, initial, sel, expected_text, expected_sel) in [
            ("format-bold", "", (0, 0), "****", (2, 2)),
            ("format-bold", "a word b", (2, 6), "a **word** b", (4, 8)),
            (
                "format-italic",
                "one\ntwo\nthree",
                (5, 10),
                "one\nt*wo\nth*ree",
                (6, 11),
            ),
            ("format-code", "a 🦀 b", (2, 6), "a `🦀` b", (3, 7)),
            (
                "format-link",
                "a 🦀 b",
                (2, 6),
                "a [🦀](https://) b",
                (17, 17),
            ),
            (
                "format-list",
                "one\ntwo\nthree",
                (5, 10),
                "one\n- two\nthree",
                (7, 12),
            ),
            ("format-quote", "a 🦀 b", (2, 6), "> a 🦀 b", (4, 8)),
        ] {
            b.live.rt.update(|s, _| {
                let e = s.composer.edit_mut();
                *e = rune::TextEdit::new(initial);
                e.set_selection(sel.0, sel.1);
            });
            b.live.poll();
            b.live.focus("message-draft");
            b.live
                .rt
                .update(|s, _| s.composer.edit_mut().set_selection(sel.0, sel.1));
            b.live.poll();
            b.live.click(btn_key);
            b.live.poll();
            assert_eq!(b.words(), expected_text, "{btn_key} on {initial:?}");
            assert_eq!(
                b.live.rt.state.composer.edit_mut().range(),
                expected_sel,
                "{btn_key} selection on {initial:?}"
            );
            b.hit_with(Key::Command('z'), cmd_z);
            assert_eq!(b.words(), initial, "undo {btn_key}");
            b.hit_with(
                Key::Command('z'),
                Mods {
                    shift: true,
                    ..cmd_z
                },
            );
            assert_eq!(b.words(), expected_text, "redo {btn_key}");
        }

        // Enter with empty list (@zzz) sends the message.
        b.live.rt.update(|s, _| {
            let e = s.composer.edit_mut();
            e.set_selection(0, e.text.len());
            e.insert("@zzz");
        });
        b.live.poll();
        assert!(!b.has("picker"));
        b.live.answer("send_message", "null");
        b.hit(Key::Enter);
        let sent = b.delivered();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains(r#""text":"@zzz""#), "{sent:?}");
    }

    #[test]
    fn chosen_row_clamps_when_the_people_list_shrinks() {
        let mut b = Desk::open();
        b.type_in("@");
        for _ in 0..7 {
            b.hit(Key::Down);
        }
        assert_eq!(b.offered()[7], "*old");
        b.live.answer(
            "search_users",
            r#"[{"id":"u","name":"Finn Olsen","kind":"human"},{"id":"a1","name":"Builder","kind":"ai"}]"#,
        );
        b.live.rt.update(|s, _| s.changed("users"));
        b.until("shrunk people", |live| {
            live.rt
                .elements()
                .iter()
                .filter(|e| !e.exiting && e.role == "option")
                .count()
                == 3
        });
        assert_eq!(b.offered(), ["a1", "program:claude", "*program:codex"]);
        b.hit(Key::Down);
        assert_eq!(b.offered(), ["*a1", "program:claude", "program:codex"]);
    }

    #[test]
    fn unloaded_or_refused_people_shows_no_picker_not_even_programs() {
        let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let mut live = Live::new();
        live.rt.state.profile = profile.clone();
        live.refuse("search_users", "Users unavailable");
        live.answer("open_thread", THREAD);
        live.rt.update(|s, tx| {
            s.sync_sidebar();
            s.go(Route::conversation("t"), tx);
        });
        let mut b = Desk { live, profile };
        b.until("thread loaded", |live| {
            live.rt.find("message-draft").is_some()
        });
        b.live.focus("message-draft");
        b.type_in("@");
        assert!(
            !b.has("picker"),
            "refused users offers nothing, not even programs"
        );
        assert!(!b.live.shows("Users unavailable"));
    }

    #[test]
    fn switching_conversation_while_sending_allows_sending_in_the_other_and_retry_keeps_focus() {
        use crate::{
            State,
            app::{Command, Session},
            draft::new_key,
            local::Connection,
            reader::Reader,
            send::Receipt,
        };
        use rune::{Env, Runtime, col};
        use std::sync::mpsc;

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
        let scope_a = session.scope("a");
        let scope_b = session.scope("b");
        let (commands, requests) = mpsc::channel();
        let mut state = State {
            status: Ok(session),
            commands: Some(commands),
            reader: Reader::test_thread(),
            moment: None,
            ..crate::initial(profile.clone())
        };
        state.reader.thread = Some("a".into());
        state.open_composer("a");
        let mut rt = Runtime::new(
            state,
            |state, _| {
                col()
                    .w_full()
                    .h_full()
                    .child(super::super::composer::view(state))
            },
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("message-draft", false));
        rt.frame(1. / 60.);

        // Send in thread A.
        rt.paste("First in A");
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter.clone());
        rt.frame(1. / 60.);
        let Command::Deliver(_, s_a, rec_a, false, reply_a) = requests.try_recv().unwrap() else {
            panic!("expected send for A");
        };
        assert_eq!(s_a, scope_a);

        // Switch to thread B while A is still in flight: Send is enabled in B!
        rt.update(|s, _| {
            s.reader.thread = Some("b".into());
            s.open_composer("b");
        });
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("message-draft", false));
        rt.frame(1. / 60.);
        rt.paste("First in B");
        rt.frame(1. / 60.);
        let send_off = rt
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("send-message") && el.disabled);
        assert!(!send_off, "Send in B must stay enabled while A is sending");
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1. / 60.);
        let Command::Deliver(_, s_b, rec_b, false, reply_b) = requests.try_recv().unwrap() else {
            panic!("expected send for B");
        };
        assert_eq!(s_b, scope_b);
        assert_eq!(rec_b.text, "First in B");

        // While B is in flight, type extra text in B, then B gets Unknown -> lookup -> Unknown -> Retry -> Refused.
        rt.paste(" + typed while sending");
        rt.frame(1. / 60.);
        reply_b.send(Receipt::Unknown).unwrap();
        rt.update(|s, tx| assert!(s.poll_delivery(tx)));
        let Command::Deliver(_, _, _, true, lookup_b) = requests.try_recv().unwrap() else {
            panic!("expected lookup for B");
        };
        lookup_b.send(Receipt::Unknown).unwrap();
        rt.update(|s, tx| assert!(s.poll_delivery(tx)));
        rt.frame(1. / 60.);
        // Retry and Discard appear ONLY now (unknown delivery), and are enabled even while A is in flight!
        assert!(rt.find("retry-message").is_some());
        assert!(rt.find("discard-message").is_some());
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("retry-message") && el.disabled)
        );

        // Click Retry -> Refused keeps the extra typed text and restores focus to message-draft!
        let (rx, ry) = rt.find("retry-message").unwrap();
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(1. / 60.);
        let Command::Deliver(_, _, retry_b, false, retry_reply_b) = requests.try_recv().unwrap()
        else {
            panic!("expected retry for B");
        };
        assert_eq!(retry_b, rec_b);
        retry_reply_b
            .send(Receipt::Refused("Too fast".into()))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_delivery(tx)));
        rt.frame(1. / 60.);
        assert_eq!(
            rt.state.composer.draft_text(),
            "First in B + typed while sending"
        );
        let focused = rt
            .elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key);
        assert_eq!(focused.as_deref(), Some("message-draft"));

        // Now finish A's delivery while still on B: clears A's disk record without touching B.
        reply_a.send(Receipt::Sent).unwrap();
        rt.update(|s, tx| assert!(s.poll_delivery(tx)));
        assert_eq!(scope_a.load(&profile).unwrap(), None);
        assert_eq!(
            scope_b.load(&profile).unwrap().unwrap().text,
            "First in B + typed while sending"
        );
        assert!(rt.state.deliveries.is_empty());
        let _ = rec_a;
        fs::remove_dir_all(profile).unwrap();
    }
}
