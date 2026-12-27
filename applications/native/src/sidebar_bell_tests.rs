//! The bell's list, and opening something marking what you were told about it read.

use super::*;

/// A notification about `object` `id`, which Maya made at `at`.
fn told(n: &str, object: &str, id: &str, at: &str, kind: &str, after: &str, read: bool) -> String {
    let read = if read {
        r#""2030-01-07T09:59:00Z""#
    } else {
        "null"
    };
    format!(
        r#"{{"id":"{n}","readAt":{read},"change":{{"object":"{object}","objectId":"{id}","kind":"{kind}","actor":"m","at":"{at}","after":{after}}}}}"#
    )
}

fn me(inbox: &[String]) -> String {
    format!(
        r#"{{"user":{{"id":"u","name":"Finn Olsen"}},"inbox":[{}]}}"#,
        inbox.join(",")
    )
}

/// One row of each kind, oldest first, and one already read.
fn four() -> Vec<String> {
    vec![
        told(
            "n-doc",
            "document",
            "d1",
            "2030-01-06T08:00:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n-user",
            "user",
            "m",
            "2030-01-07T07:00:00Z",
            "changed",
            "{}",
            true,
        ),
        told(
            "n-task",
            "task",
            "tk-a",
            "2030-01-07T09:56:00Z",
            "changed",
            r#"{"state":"done"}"#,
            false,
        ),
        told(
            "n-thread",
            "thread",
            "th-new",
            "2030-01-07T09:57:00Z",
            "message",
            r#"{"type":"plain","payload":{"refs":[{"kind":"mention","identityId":"u"}]}}"#,
            false,
        ),
    ]
}

fn bell(inbox: &[String]) -> (Live, Arc<Mutex<Vec<String>>>) {
    recorded(&demo_threads(), &me(inbox))
}

/// The keys of the list's rows, top to bottom.
fn notes(live: &Live) -> Vec<String> {
    let mut rows: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key.filter(|k| k.starts_with("note-"))?)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, key)| key).collect()
}

fn is_open(live: &Live) -> bool {
    live.rt.find("notes").is_some()
}

/// Polls until a row says `words`.
fn says(live: &mut Live, key: &str, words: &str) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        live.poll();
        live.work();
        if live.rt.find(key).is_some() && label(live, key) == words {
            return;
        }
        assert!(
            Instant::now() < until,
            "{key} never says {words}: {:?}",
            live.shown()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

/// Waits until every sidebar read, title read and write under way has finished.
fn settle(live: &mut Live) {
    wait(live, |s| {
        let Some(sb) = s.sidebar.as_ref() else {
            return true;
        };
        !sb.data.loading() && sb.writes.is_empty() && sb.notes.as_ref().is_none_or(|n| !n.loading())
    });
    live.work();
    live.poll();
}

fn marked(ids: &str) -> (String, rune_json::Value) {
    call(
        "edit_user",
        &format!(r#"{{"id":"u","inbox":{{"read":{ids}}}}}"#),
    )
}

fn titles_in(sent: &[String]) -> Vec<(String, rune_json::Value)> {
    let mut asked: Vec<_> = sent
        .iter()
        .filter(|line| line.starts_with("search_") && line.contains(r#""ids""#))
        .collect();
    asked.sort();
    asked.into_iter().map(|line| parsed(line)).collect()
}

fn asked_titles(sent: &Mutex<Vec<String>>) -> Vec<(String, rune_json::Value)> {
    titles_in(&sent.lock().unwrap())
}

#[test]
fn the_bell_lists_what_happened_newest_first_and_only_it_and_the_cross_close_it() {
    let (mut live, _) = bell(&four());
    assert_eq!(label(&live, "bell"), "Notifications, 3 new");
    assert!(!is_open(&live));
    live.click("bell");
    assert!(is_open(&live));
    says(
        &mut live,
        "note-n-thread",
        "Refund wording 3m Mentioned you · Maya",
    );
    assert_eq!(
        notes(&live),
        ["note-n-thread", "note-n-task", "note-n-user", "note-n-doc"]
    );
    assert_eq!(label(&live, "note-n-task"), "First 4m Task done · Maya");
    assert_eq!(label(&live, "note-n-user"), "Maya 3h Maya changed it");
    assert_eq!(
        label(&live, "note-n-doc"),
        "Deploy rule yesterday Edited by Maya"
    );
    assert!(live.shows("You get these for what you follow."));
    live.click("notes-close");
    assert!(!is_open(&live));
    live.click("bell");
    live.click("bell");
    assert!(!is_open(&live));

    // Escape, a press beside it and a change of page leave it open.
    live.click("bell");
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    live.rt.pointer_down(880., 1500.);
    live.rt.pointer_up(880., 1500.);
    live.rt.frame(1.);
    assert!(is_open(&live));
    live.click("spine-work");
    assert_eq!(address(&live), "/work/tk-a");
    assert!(is_open(&live));
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.rt.frame(1.);
    assert!(is_open(&live));
}

#[test]
fn an_empty_list_says_so_and_the_footer_leads_to_what_you_are_told_about() {
    let (mut live, _) = bell(&[]);
    assert_eq!(label(&live, "bell"), "Notifications, 0 new");
    live.click("bell");
    assert!(live.shows("Nothing yet. What happens in what you follow shows up here."));
    live.click("notes-settings");
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/people/me?open=start");
    assert_eq!(live.rt.state.navigation.destination, Destination::Follows);
}

#[test]
fn titles_are_read_on_each_opening_for_tasks_documents_and_threads() {
    let mut inbox = four();
    // Two rows about one task ask for it once; a person's row asks for nothing.
    inbox.push(told(
        "n-again",
        "task",
        "tk-a",
        "2030-01-05T09:00:00Z",
        "created",
        "{}",
        true,
    ));
    let (mut live, sent) = bell(&inbox);
    settle(&mut live);
    assert!(asked_titles(&sent).is_empty(), "nothing before it opens");
    live.click("bell");
    // Until they arrive, only a person has a name.
    assert_eq!(label(&live, "note-n-task"), "4m Task done · Maya");
    assert_eq!(label(&live, "note-n-user"), "Maya 3h Maya changed it");
    says(&mut live, "note-n-task", "First 4m Task done · Maya");
    until(&mut live, &sent, |s| titles_in(s).len() == 3);
    assert_eq!(
        asked_titles(&sent),
        [
            call("search_documents", r#"{"ids":["d1"]}"#),
            call("search_tasks", r#"{"ids":["tk-a"]}"#),
            call("search_threads", r#"{"ids":["th-new"]}"#),
        ]
    );
    // Closed and opened again, they are read again.
    live.click("bell");
    sent.lock().unwrap().clear();
    live.answer("search_tasks", &TASKS.replace("First", "Renamed"));
    live.click("bell");
    assert_eq!(label(&live, "note-n-task"), "4m Task done · Maya");
    says(&mut live, "note-n-task", "Renamed 4m Task done · Maya");
    until(&mut live, &sent, |s| titles_in(s).len() == 3);
    assert_eq!(asked_titles(&sent).len(), 3);
    // A reply that lands after closing changes nothing.
    live.click("bell");
    live.click("bell");
    live.click("bell");
    settle(&mut live);
    assert!(!is_open(&live));
}

#[test]
fn a_refused_title_read_keeps_the_others_and_new_things_are_read_while_open() {
    let (mut live, sent) = bell(&four());
    live.fail("search_threads");
    live.click("bell");
    says(&mut live, "note-n-task", "First 4m Task done · Maya");
    assert_eq!(label(&live, "note-n-thread"), "3m Mentioned you · Maya");

    // More about the same things asks for nothing.
    sent.lock().unwrap().clear();
    let mut inbox = four();
    inbox.push(told(
        "n-more",
        "task",
        "tk-a",
        "2030-01-07T09:58:00Z",
        "changed",
        "{}",
        true,
    ));
    live.answer("open_user", &me(&inbox));
    live.rt.update(|s, _| s.changed("user:u"));
    says(&mut live, "note-n-more", "First 2m Maya changed it");
    assert!(asked_titles(&sent).is_empty());

    // Something new in the list is read, and what was shown stays until it is.
    inbox.push(told(
        "n-b",
        "task",
        "tk-b",
        "2030-01-07T09:59:00Z",
        "created",
        "{}",
        true,
    ));
    live.answer("open_user", &me(&inbox));
    live.rt.update(|s, _| s.changed("user:u"));
    says(&mut live, "note-n-b", "Second 1m New task · Maya");
    assert_eq!(label(&live, "note-n-task"), "First 4m Task done · Maya");
    // The first answer named tk-b too, so the row can have its title before the read is sent.
    until(&mut live, &sent, |s| {
        titles_in(s).contains(&call("search_tasks", r#"{"ids":["tk-a","tk-b"]}"#))
    });
}

#[test]
fn an_emptied_list_forgets_its_titles_and_asks_for_none() {
    let (mut live, sent) = bell(&four());
    live.click("bell");
    says(&mut live, "note-n-task", "First 4m Task done · Maya");
    sent.lock().unwrap().clear();
    live.answer("open_user", &me(&[]));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().cache.notes.is_empty()
    });
    assert!(notes(&live).is_empty());
    assert!(asked_titles(&sent).is_empty(), "{sent:?}");
    // The titles of the same rows back are read again.
    live.answer("open_user", &me(&four()));
    live.rt.update(|s, _| s.changed("user:u"));
    says(&mut live, "note-n-task", "First 4m Task done · Maya");
    assert!(!asked_titles(&sent).is_empty());
}

#[test]
fn a_row_marks_itself_read_closes_the_list_and_opens_what_it_is_about() {
    for (row, page, clicked, opened) in [
        ("note-n-thread", "/conversations/th-new", "n-thread", true),
        ("note-n-task", "/work/tk-a", "n-task", true),
        ("note-n-doc", "/knowledge/d1", "n-doc", true),
        ("note-n-user", "/people/m", "n-user", false),
    ] {
        let (mut live, sent) = bell(&four());
        live.click("bell");
        sent.lock().unwrap().clear();
        live.click(row);
        assert!(!is_open(&live), "{row}");
        assert_eq!(address(&live), page);
        if opened {
            // The row first, then everything about what is now open.
            until(&mut live, &sent, |s| {
                s.iter().filter(|l| l.starts_with("edit_user")).count() == 2
            });
            let one = format!(r#"["{clicked}"]"#);
            assert_eq!(sent_writes(&sent), [marked(&one), marked(&one)], "{row}");
        } else {
            // A read row is not marked again, and the list is read again.
            until(&mut live, &sent, |s| at(s, "open_user").is_some());
            settle(&mut live);
            assert!(writes(&sent).is_empty(), "{row}");
        }
    }
}

#[test]
fn a_persons_unread_row_is_marked_by_the_click_and_by_the_page() {
    let inbox = [told(
        "n-user",
        "user",
        "m",
        "2030-01-07T07:00:00Z",
        "changed",
        "{}",
        false,
    )];
    let (mut live, sent) = bell(&inbox);
    live.click("bell");
    live.click("note-n-user");
    assert_eq!(address(&live), "/people/m");
    until(&mut live, &sent, |s| {
        s.iter().filter(|l| l.starts_with("edit_user")).count() == 2
    });
    assert_eq!(
        sent_writes(&sent),
        [marked(r#"["n-user"]"#), marked(r#"["n-user"]"#)]
    );
}

#[test]
fn mark_all_read_names_every_unread_row_and_the_keyboard_reaches_it_all() {
    let (mut live, sent) = bell(&four());
    live.click("bell");
    live.focus("notes-mark-all");
    let next = |live: &mut Live| {
        live.rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        live.rt.frame(1.);
        live.focused().unwrap()
    };
    assert_eq!(next(&mut live), "notes-close");
    assert_eq!(next(&mut live), "note-n-thread");
    live.focus("notes-mark-all");
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    assert_eq!(
        sent_writes(&sent),
        [marked(r#"["n-thread","n-task","n-doc"]"#)]
    );
    assert!(is_open(&live));

    // With nothing unread it only reads the list again.
    let read = [told(
        "n-task",
        "task",
        "tk-a",
        "2030-01-07T09:56:00Z",
        "changed",
        "{}",
        true,
    )];
    live.answer("open_user", &me(&read));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.unread() == 0
    });
    sent.lock().unwrap().clear();
    live.click("notes-mark-all");
    until(&mut live, &sent, |s| at(s, "open_user").is_some());
    assert!(writes(&sent).is_empty());
}

/// Two unread rows about `object` `id`.
fn twice(object: &str, id: &str) -> Vec<String> {
    ["a", "b"]
        .map(|n| {
            told(
                n,
                object,
                id,
                "2030-01-07T09:00:00Z",
                "changed",
                "{}",
                false,
            )
        })
        .to_vec()
}

fn go(live: &mut Live, href: &str) {
    live.rt.update(|s, tx| {
        s.follow(href, tx);
    });
    live.rt.frame(1.);
}

#[test]
fn opening_something_reads_what_you_were_told_about_it_and_what_arrives_after() {
    for (object, id, href) in [
        ("thread", "th-new", "/conversations/th-new"),
        ("task", "tk-a", "/work/tk-a?part=other"),
        ("document", "d1", "/knowledge/d1"),
        ("user", "m", "/people/m"),
    ] {
        let mut inbox = twice(object, id);
        let (mut live, sent) = bell(&inbox);
        go(&mut live, href);
        until(&mut live, &sent, |s| at(s, "edit_user").is_some());
        settle(&mut live);
        assert_eq!(sent_writes(&sent), [marked(r#"["a","b"]"#)], "{object}");

        sent.lock().unwrap().clear();
        inbox = inbox
            .iter()
            .map(|row| row.replace(r#""readAt":null"#, r#""readAt":"2030-01-07T10:00:00Z""#))
            .collect();
        inbox.push(told(
            "c",
            object,
            id,
            "2030-01-07T09:30:00Z",
            "changed",
            "{}",
            false,
        ));
        live.answer("open_user", &me(&inbox));
        live.rt.update(|s, _| s.changed("user:u"));
        until(&mut live, &sent, |s| at(s, "edit_user").is_some());
        settle(&mut live);
        assert_eq!(sent_writes(&sent), [marked(r#"["c"]"#)], "{object}");
    }
}

#[test]
fn a_refused_mark_is_tried_again_only_for_something_new_or_on_coming_back() {
    let inbox = twice("task", "tk-a");
    let (mut live, sent) = bell(&inbox);
    live.fail("edit_user");
    go(&mut live, "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    live.rt.update(|s, _| s.changed("user:u"));
    settle(&mut live);
    assert_eq!(sent_writes(&sent), [marked(r#"["a","b"]"#)]);

    sent.lock().unwrap().clear();
    go(&mut live, "/conversations/th-old");
    settle(&mut live);
    go(&mut live, "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    assert_eq!(sent_writes(&sent), [marked(r#"["a","b"]"#)]);
}

#[test]
fn an_address_of_another_section_reads_nothing() {
    for (object, id, href) in [
        ("task", "th-new", "/conversations/th-new"),
        ("thread", "tk-a", "/work/tk-a"),
        ("task", "w1", "/workflows/w1"),
        ("task", "Product", "/teams/Product"),
        ("user", "u", "/people/me"),
    ] {
        let (mut live, sent) = bell(&twice(object, id));
        go(&mut live, href);
        settle(&mut live);
        assert!(writes(&sent).is_empty(), "{href}: {sent:?}");
    }
}

#[test]
fn equal_times_keep_server_order_and_person_only_or_missing_titles_need_nothing() {
    // Two rows at the exact same change time stay in server order.
    let same_time = vec![
        told(
            "n-first",
            "task",
            "tk-a",
            "2030-01-07T09:50:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n-second",
            "task",
            "tk-b",
            "2030-01-07T09:50:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n-gone",
            "task",
            "tk-deleted",
            "2030-01-07T09:49:00Z",
            "changed",
            "{}",
            false,
        ),
    ];
    let (mut live, _) = bell(&same_time);
    live.click("bell");
    says(&mut live, "note-n-first", "First 10m Maya changed it");
    assert_eq!(
        notes(&live),
        ["note-n-first", "note-n-second", "note-n-gone"]
    );
    // Deleted or invisible object shows empty title, keeping age and what.
    assert_eq!(label(&live, "note-n-gone"), "11m Maya changed it");

    // Person-only inbox shows name immediately and asks for no title reads.
    let person_only = vec![told(
        "n-u",
        "user",
        "m",
        "2030-01-07T09:50:00Z",
        "changed",
        "{}",
        false,
    )];
    let (mut live, sent) = bell(&person_only);
    live.click("bell");
    settle(&mut live);
    assert_eq!(label(&live, "note-n-u"), "Maya 10m Maya changed it");
    assert!(asked_titles(&sent).is_empty(), "{sent:?}");
}

/// Gate on `search_tasks`: holds each matching HTTP reply until the test releases it with a body.
fn gate_tasks(live: &mut Live) -> mpsc::Receiver<mpsc::Sender<String>> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let Endpoint::Local(server) = live.rt.state.status.as_ref().unwrap().link.endpoint else {
        panic!("expected local endpoint");
    };
    let (arrived_tx, arrived_rx) = mpsc::channel::<mpsc::Sender<String>>();
    let arrived = Arc::new(Mutex::new(arrived_tx));
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().link.endpoint = Endpoint::Local(port);
        if let Some(sidebar) = &mut s.sidebar {
            sidebar.data.reconnect(&s.status.as_ref().unwrap().link);
        }
    });
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let arrived = arrived.clone();
            thread::spawn(move || {
                let mut stream = stream;
                let request = read_http(&mut stream);
                let (head, _) = request.split_once("\r\n\r\n").unwrap();
                let path = head.split(' ').nth(1).unwrap();
                if path.ends_with("/search_tasks") && !request.contains("threadId") {
                    let (release_tx, release_rx) = mpsc::channel::<String>();
                    let _ = arrived.lock().unwrap().send(release_tx);
                    if let Ok(data) = release_rx.recv() {
                        let body = format!(r#"{{"ok":true,"data":{data}}}"#);
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                    }
                    return;
                }
                let mut on = TcpStream::connect(("127.0.0.1", server)).unwrap();
                on.write_all(request.as_bytes()).unwrap();
                let _ = std::io::copy(&mut on, &mut stream);
            });
        }
    });
    arrived_rx
}

/// Polls `live` until a gated `search_tasks` request arrives.
fn next_gated(
    live: &mut Live,
    gated: &mpsc::Receiver<mpsc::Sender<String>>,
) -> mpsc::Sender<String> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        live.poll();
        live.work();
        if let Ok(tx) = gated.try_recv() {
            return tx;
        }
        assert!(Instant::now() < until, "gated search_tasks never arrived");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stale_in_flight_title_reads_never_overwrite_after_reopen_change_or_empty() {
    let one = |id: &str, task: &str| {
        vec![told(
            id,
            "task",
            task,
            "2030-01-07T09:50:00Z",
            "changed",
            "{}",
            false,
        )]
    };
    let (mut live, _) = bell(&one("n1", "tk-a"));
    let gated = gate_tasks(&mut live);
    // Drain the reconnect read from sidebar.data.tasks.
    let init = next_gated(&mut live, &gated);
    init.send(TASKS.into()).unwrap();
    settle(&mut live);

    // 1. Slow read on open #1, answered AFTER close + reopen #2 got a newer title.
    live.click("bell");
    let first_open = next_gated(&mut live, &gated);
    live.click("bell"); // close
    live.click("bell"); // reopen #2
    let second_open = next_gated(&mut live, &gated);
    second_open
        .send(r#"[{"id":"tk-a","title":"Fresh"}]"#.into())
        .unwrap();
    says(&mut live, "note-n1", "Fresh 10m Maya changed it");
    // Now release the stale first open's response: must NOT overwrite "Fresh".
    first_open
        .send(r#"[{"id":"tk-a","title":"Stale"}]"#.into())
        .unwrap();
    settle(&mut live);
    assert_eq!(label(&live, "note-n1"), "Fresh 10m Maya changed it");

    // 2. Set changes while read is in flight: stale read answered AFTER newer set must not overwrite.
    live.answer("open_user", &me(&one("n2", "tk-b")));
    live.rt.update(|s, _| s.changed("user:u"));
    let set_b = next_gated(&mut live, &gated);
    live.answer("open_user", &me(&one("n3", "tk-a")));
    live.rt.update(|s, _| s.changed("user:u"));
    let set_a2 = next_gated(&mut live, &gated);
    set_a2
        .send(r#"[{"id":"tk-a","title":"Latest"}]"#.into())
        .unwrap();
    says(&mut live, "note-n3", "Latest 10m Maya changed it");
    set_b
        .send(r#"[{"id":"tk-a","title":"OldSet"}]"#.into())
        .unwrap();
    settle(&mut live);
    assert_eq!(label(&live, "note-n3"), "Latest 10m Maya changed it");

    // 3. List emptied while read is in flight: late reply must not repopulate titles.
    live.answer("open_user", &me(&one("n4", "tk-b")));
    live.rt.update(|s, _| s.changed("user:u"));
    let before_empty = next_gated(&mut live, &gated);
    live.answer("open_user", &me(&[]));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().cache.notes.is_empty()
    });
    before_empty
        .send(r#"[{"id":"tk-b","title":"Ghost"}]"#.into())
        .unwrap();
    settle(&mut live);
    // Bring tk-b back; if Ghost leaked into titles it would show immediately before answering.
    live.answer("open_user", &me(&one("n4", "tk-b")));
    live.rt.update(|s, _| s.changed("user:u"));
    let after_return = next_gated(&mut live, &gated);
    assert_eq!(label(&live, "note-n4"), "10m Maya changed it");
    after_return
        .send(r#"[{"id":"tk-b","title":"Back"}]"#.into())
        .unwrap();
    says(&mut live, "note-n4", "Back 10m Maya changed it");
}

#[test]
fn clicking_rows_handles_already_open_writing_find_refusal_and_back() {
    // 1. Refused edit_user on row click still closes bell, moves, and rereads user;
    //    refused Mark all read keeps bell open and rereads user.
    let (mut live, sent) = bell(&four());
    live.fail("edit_user");
    live.click("bell");
    sent.lock().unwrap().clear();
    live.click("notes-mark-all");
    until(&mut live, &sent, |s| at(s, "open_user").is_some());
    assert!(is_open(&live));

    sent.lock().unwrap().clear();
    live.click("note-n-task");
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "open_user").is_some());
    // Back returns to the previous page.
    live.rt.update(|s, tx| assert!(s.back(tx)));
    assert_eq!(address(&live), "/conversations/th-ask");

    // 2. Clicking an unread row about what is ALREADY open sends only 1 edit_user (read_here matches).
    let (mut live, sent) = bell(&four());
    live.fail("edit_user");
    go(&mut live, "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    live.answer("edit_user", "{}");
    live.click("bell");
    sent.lock().unwrap().clear();
    live.click("note-n-task");
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    assert_eq!(sent_writes(&sent), [marked(r#"["n-task"]"#)]);

    // 3. Clicking a row while Find is open closes both bell and Find, even for the page under Find.
    let (mut live, _) = bell(&four());
    go(&mut live, "/conversations/th-new");
    live.click("open-find");
    assert!(live.rt.state.find.active);
    live.click("bell");
    live.click("note-n-thread");
    assert!(!is_open(&live));
    assert!(!live.rt.state.find.active);
    assert_eq!(address(&live), "/conversations/th-new");

    // Footer link while Find is open also closes both and opens Follows.
    live.click("open-find");
    assert!(live.rt.state.find.active);
    live.click("bell");
    live.click("notes-settings");
    assert!(!is_open(&live));
    assert!(!live.rt.state.find.active);
    assert_eq!(address(&live), "/people/me?open=start");

    // 4. Clicking a row while writing in a document keeps the draft:
    //    - same document keeps editor open with draft intact;
    //    - another page parks the draft so Back + Edit restores it.
    let (mut live, _) = bell(&four());
    live.answer(
        "open_document",
        r#"{"document":{"id":"d1","title":"Deploy rule","body":"Old","format":"markdown","version":1,"updatedBy":"m","scopeKind":"team","scopeId":"t1"},"ancestors":[],"children":[]}"#,
    );
    go(&mut live, "/knowledge/d1");
    settle(&mut live);
    live.rt.update(|s, tx| {
        s.navigation.knowledge.set_test_opened("d1");
        s.edit_knowledge(tx);
        s.navigation
            .knowledge
            .edit_body_for_test("Unsaved bell draft");
    });
    live.click("bell");
    live.click("note-n-doc");
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/knowledge/d1");
    assert_eq!(
        live.rt.state.navigation.knowledge.edit_body_text_for_test(),
        "Unsaved bell draft"
    );

    live.click("bell");
    live.click("note-n-thread");
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/conversations/th-new");
    live.rt.update(|s, tx| assert!(s.back(tx)));
    assert_eq!(address(&live), "/knowledge/d1");
    settle(&mut live);
    live.rt.update(|s, tx| s.edit_knowledge(tx));
    assert_eq!(
        live.rt.state.navigation.knowledge.edit_body_text_for_test(),
        "Unsaved bell draft"
    );
}

#[test]
fn read_open_page_handles_background_part_app_unchanged_reload_quick_arrivals_and_badge() {
    // 1. Background window still marks read, and bell badge counts down once open_user reloads.
    let inbox = vec![
        told(
            "n1",
            "task",
            "tk-a",
            "2030-01-07T09:56:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n2",
            "task",
            "tk-b",
            "2030-01-07T09:55:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n3",
            "document",
            "d1",
            "2030-01-07T09:54:00Z",
            "changed",
            "{}",
            false,
        ),
        told(
            "n4",
            "thread",
            "th-new",
            "2030-01-07T09:53:00Z",
            "message",
            "{}",
            false,
        ),
        told(
            "n-read",
            "task",
            "tk-a",
            "2030-01-07T09:00:00Z",
            "changed",
            "{}",
            true,
        ),
        r#"{"id":"n-null","readAt":null,"change":null}"#.to_owned(),
    ];
    let (mut live, sent) = bell(&inbox);
    assert_eq!(label(&live, "bell"), "Notifications, 4 new");
    // Hide window: old app does not gate on visibility; native must not either.
    live.rt.update(|s, _| s.visibility(false));
    // Task opened as a part: marks root (tk-a), NOT part (tk-b), NOT read row, NOT null change.
    go(&mut live, "/work/tk-a?part=tk-b");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    assert_eq!(sent_writes(&sent), [marked(r#"["n1"]"#)]);

    // Same rows still unread after a 200 OK reload: must NOT loop.
    sent.lock().unwrap().clear();
    live.rt.update(|s, _| s.changed("user:u"));
    settle(&mut live);
    assert!(
        writes(&sent).is_empty(),
        "must not loop on unchanged unread rows"
    );

    // Once server reflects n1 as read, badge drops from 4 to 3.
    let after_read: Vec<String> = inbox
        .iter()
        .map(|r| {
            if r.contains(r#""n1""#) {
                r.replace(r#""readAt":null"#, r#""readAt":"2030-01-07T10:00:00Z""#)
            } else {
                r.clone()
            }
        })
        .collect();
    live.answer("open_user", &me(&after_read));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.unread() == 3
    });
    assert_eq!(label(&live, "bell"), "Notifications, 3 new");

    // 2. Document opened beside a conversation (?app=d1): marks th-new, NOT d1.
    sent.lock().unwrap().clear();
    go(&mut live, "/conversations/th-new?app=d1");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    settle(&mut live);
    assert_eq!(sent_writes(&sent), [marked(r#"["n4"]"#)]);

    // 3. Two quick arrivals on the open page settle without looping.
    let (mut live, sent) = bell(&[]);
    go(&mut live, "/work/tk-a");
    settle(&mut live);
    sent.lock().unwrap().clear();
    let a = told(
        "a",
        "task",
        "tk-a",
        "2030-01-07T09:58:00Z",
        "changed",
        "{}",
        false,
    );
    let b = told(
        "b",
        "task",
        "tk-a",
        "2030-01-07T09:59:00Z",
        "changed",
        "{}",
        false,
    );
    live.answer("open_user", &me(&[a.clone()]));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.unread() == 1
    });
    live.answer("open_user", &me(&[b.clone(), a]));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.unread() == 2
    });
    live.answer("open_user", &me(&[]));
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.unread() == 0
    });
    settle(&mut live);
    let count_after = writes(&sent).len();
    assert!(count_after >= 1 && count_after <= 3, "{sent:?}");
    settle(&mut live);
    assert_eq!(
        writes(&sent).len(),
        count_after,
        "no extra calls after settling"
    );
}

#[test]
fn keyboard_tab_order_focus_space_enter_and_a11y_match_old_app() {
    use rune::a11y::Role;

    let (mut live, sent) = bell(&four());
    let node = |live: &Live, id: &str| {
        live.rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .find(|(_, n)| n.author_id() == Some(id))
            .map(|(_, n)| n)
            .unwrap_or_else(|| panic!("no a11y node {id}"))
    };
    let press_key = |live: &mut Live, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        live.rt.key(ev.clone());
        live.rt.key_up(ev);
        live.rt.frame(1.);
    };

    // Closed bell: aria-expanded=false.
    assert_eq!(node(&live, "bell").role(), Role::Button);
    assert_eq!(node(&live, "bell").label(), Some("Notifications, 3 new"));
    assert_eq!(node(&live, "bell").is_expanded(), Some(false));

    // Focus bell and press Enter: opens bell, focus stays on bell, aria-expanded=true.
    live.focus("bell");
    press_key(&mut live, Key::Enter);
    assert!(is_open(&live));
    assert_eq!(live.focused().as_deref(), Some("bell"));
    assert_eq!(node(&live, "bell").is_expanded(), Some(true));
    assert_eq!(node(&live, "notes").role(), Role::Dialog);
    assert_eq!(node(&live, "notes").label(), Some("Notifications"));
    assert_eq!(node(&live, "notes-mark-all").label(), Some("Mark all read"));
    assert_eq!(node(&live, "notes-close").label(), Some("Close"));
    assert_eq!(
        node(&live, "notes-settings").label(),
        Some("Change what you are told about")
    );

    // Tab order from bell through spines -> bell header -> rows -> footer -> list.
    let mut seq = Vec::new();
    for _ in 0..10 {
        press_key(&mut live, Key::Tab);
        seq.push(live.focused().unwrap());
    }
    assert_eq!(
        seq,
        [
            "spine-conversations",
            "spine-work",
            "spine-knowledge",
            "notes-mark-all",
            "notes-close",
            "note-n-thread",
            "note-n-task",
            "note-n-user",
            "note-n-doc",
            "notes-settings",
        ]
    );

    // Closing via notes-close with Enter drops focus and resets aria-expanded=false.
    live.focus("notes-close");
    press_key(&mut live, Key::Enter);
    assert!(!is_open(&live));
    assert_eq!(live.focused(), None);
    assert_eq!(node(&live, "bell").is_expanded(), Some(false));

    // Space on bell opens and closes keeping focus on bell.
    live.focus("bell");
    press_key(&mut live, Key::Text(" ".into()));
    assert!(is_open(&live));
    assert_eq!(live.focused().as_deref(), Some("bell"));
    press_key(&mut live, Key::Text(" ".into()));
    assert!(!is_open(&live));
    assert_eq!(live.focused().as_deref(), Some("bell"));

    // Enter on a row opens it and marks read.
    live.click("bell");
    sent.lock().unwrap().clear();
    live.focus("note-n-task");
    press_key(&mut live, Key::Enter);
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/work/tk-a");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());

    // Space on a row also opens it and marks read.
    live.click("bell");
    sent.lock().unwrap().clear();
    live.focus("note-n-doc");
    press_key(&mut live, Key::Text(" ".into()));
    assert!(!is_open(&live));
    assert_eq!(address(&live), "/knowledge/d1");
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
}
