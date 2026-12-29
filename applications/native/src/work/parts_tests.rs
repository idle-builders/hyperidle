//! The parts graph through the real screen: opening, picking, unfolding and changing parts, what
//! hangs on them, the keyboard, the names and a very long task.
use super::page_tests::{address, app, go, says, task, view};
use super::tests::{until, until_held};
use crate::navigation::refresh_tests::Live;
use rune::{Key, KeyEvent, Mods};

/// A part that is finished.
fn done(id: &str) -> String {
    task(id, r#","completedAt":"2029-12-29T10:00:00Z""#, &[]).replace("in_progress", "done")
}

fn after(id: &str, other: &str) -> String {
    let more = format!(r#","dependencies":"[\"{other}\"]""#);
    task(id, &more, &[])
}

/// Six finished parts, one that asks, one after it, and one with a part of its own that waits for
/// a task not in view.
fn many() -> String {
    let mut parts: Vec<String> = (1..=6).map(|n| done(&format!("d{n}"))).collect();
    parts.push(task("asks", r#","need":"input""#, &[]));
    parts.push(after("next", "asks"));
    parts.push(task("head", "", &[after("deep", "next")]));
    task("root", "", &parts)
}

/// The keys of the waits drawn, in the order they are drawn.
fn waits(live: &Live) -> Vec<String> {
    live.rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key.filter(|k| k.starts_with("wait:")))
        .map(|k| k.replace("work-part-", ""))
        .collect()
}

/// What VoiceOver calls the chip of `part`, and whether it says it is pressed.
fn named(live: &Live, part: &str) -> String {
    let key = format!("work-part-{part}");
    let chip = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key == Some(key.clone()));
    let chip = chip.expect(&key);
    assert_eq!(chip.role, "button");
    chip.accessible_name.unwrap()
}

fn checked(live: &Live, part: &str) -> Option<bool> {
    let key = format!("work-part-{part}");
    let nodes = live.rt.accessibility_tree().nodes;
    let node = nodes.iter().find(|(_, n)| n.author_id() == Some(&key));
    let toggled = node.expect(&key).1.toggled();
    toggled.map(|t| format!("{t:?}") == "True")
}

fn reads(live: &Live, action: &str) -> usize {
    let start = action.to_owned();
    live.sent().iter().filter(|r| r.starts_with(&start)).count()
}

/// The reads of one part's conversation. The box reads the picked part's own as well.
fn talk(live: &Live, thread: &str) -> usize {
    reads(live, &format!(r#"open_thread {{"id":"{thread}"}}"#))
}

fn around(live: &Live) {
    live.answer(
        "search_documents",
        r#"[{"id":"doc","parentId":"asks","title":"Spec","updatedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    live.answer(
        "open_thread",
        r#"{"messages":[{"id":"m","type":"review","resolvedAt":null,"deletedAt":null,"payload":{}}]}"#,
    );
}

fn ends(live: &Live, tail: &str) -> bool {
    live.shown().iter().any(|t| t.ends_with(tail))
}

#[test]
fn the_parts_open_as_chips_with_what_hangs_on_them_and_pick_and_unfold() {
    let mut live = app();
    around(&live);
    live.answer("open_task", &view(&many(), ""));
    go(&mut live, "/work/root");
    says(
        &mut live,
        &["5 earlier, done", "Show them", "Title d6", "Title deep"],
    );
    until(&mut live, |live| ends(live, " · 1 doc · 1 review"));
    assert!(!live.shows("Title d1"));
    assert_eq!(
        waits(&live),
        ["wait:asks>next", "wait:next>deep"],
        "both waits have both ends in view"
    );
    assert!(named(&live, "asks").contains("Title asks"));
    assert!(named(&live, "asks").contains("1 doc · 1 review"));
    assert_eq!(checked(&live, "asks"), Some(false));

    live.click("work-more-root");
    live.poll();
    says(&mut live, &["Title d1", "Title d5"]);
    assert!(!live.shows("5 earlier, done"));

    live.click("work-part-asks");
    live.poll();
    assert_eq!(address(&live), "/work/root?part=asks");
    assert_eq!(checked(&live, "asks"), Some(true));
    // Another part's own parts are folded away, and its wait with it: the chip says so.
    assert_eq!(waits(&live), ["wait:asks>next"]);
    assert!(
        live.shows("Title d1"),
        "unfolded stays as long as the task does"
    );

    live.click("work-part-next");
    live.poll();
    says(&mut live, &["Title deep comes after"]);
    live.refuse("open_task", "Gone.");
    live.rt.update(|s, _| s.changed("task:root"));
    says(&mut live, &["This task did not load."]);
    live.answer("open_task", &view(&many(), ""));
    live.click("failed-retry");
    says(&mut live, &["Title next"]);
    assert!(live.shows("5 earlier, done"));
}

#[test]
fn a_change_to_the_parts_redraws_them_and_reads_their_counts_again() {
    let mut live = app();
    live.answer("open_task", &view(&many(), ""));
    go(&mut live, "/work/root");
    says(&mut live, &["Title deep"]);
    until(&mut live, |live| talk(live, "th-asks") == 1);
    live.settle();
    assert!(!ends(&live, " · 1 review"));
    let before = reads(&live, "search_documents");

    around(&live);
    let parts = [
        task("asks", r#","need":"input""#, &[]),
        after("new", "asks"),
    ];
    live.answer("open_task", &view(&task("root", "", &parts), ""));
    live.rt.update(|s, _| s.changed("task:root"));
    says(&mut live, &["Title new"]);
    until(&mut live, |live| ends(live, " · 1 doc · 1 review"));
    assert_eq!(waits(&live), ["wait:asks>new"]);
    assert!(live.rt.find("work-part-next").is_none());
    assert!(reads(&live, "search_documents") > before);
    assert_eq!(talk(&live, "th-asks"), 2);
}

fn hit(live: &mut Live, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    live.rt.key(event.clone());
    live.rt.key_up(event);
    live.rt.frame(1.);
}

#[test]
fn tab_walks_the_chips_in_the_old_order_and_return_space_escape_focus_and_voiceover_match() {
    let mut live = app();
    around(&live);
    live.answer("open_task", &view(&many(), ""));
    go(&mut live, "/work/root");
    says(&mut live, &["Title deep"]);
    until(&mut live, |live| ends(live, " · 1 doc · 1 review"));
    live.settle();

    live.rt.set_viewport((900., 700.), 2.);
    live.rt.frame(1.);
    // Landmarks & accessibility tree: decorative arrows/corners/lines are hidden.
    let nodes = live.rt.accessibility_tree().nodes;
    let map = nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("tk-map"))
        .expect("tk-map");
    assert_eq!(map.1.label(), Some("Parts of this task"));
    assert!(
        !nodes.iter().any(|(_, n)| {
            n.author_id().is_some_and(|id| {
                id.starts_with("wait:")
                    || id.ends_with("|from")
                    || id.ends_with("|to")
                    || id == "mp|origin"
            })
        }),
        "decorative arrows or corner anchors leaked into accessibility tree"
    );

    // Fold chip VoiceOver: button, not toggled (no aria-pressed), says count and "Show them", no "✓".
    let fold_el = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("work-more-root"))
        .expect("work-more-root");
    assert_eq!(fold_el.role, "button");
    let fold_name = fold_el.accessible_name.unwrap();
    assert!(fold_name.contains("5 earlier, done"), "{fold_name}");
    assert!(fold_name.contains("Show them"), "{fold_name}");
    assert!(!fold_name.contains('✓'), "hidden mark leaked: {fold_name}");
    let fold_node = nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("work-more-root"))
        .expect("fold a11y");
    assert_eq!(fold_node.1.toggled(), None);

    // Part chip VoiceOver: excludes hidden mark glyph while naming title and counts.
    let asks_name = named(&live, "asks");
    assert!(asks_name.contains("Title asks"), "{asks_name}");
    assert!(asks_name.contains("1 doc · 1 review"), "{asks_name}");
    assert!(!asks_name.contains('✓') && !asks_name.contains('○'));

    // Focus ring clearance: chips sit at least 4pt inside what scrolls, on top, left, bottom.
    let pane = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("detail-scroll"))
        .expect("detail-scroll")
        .rect;
    let first_chip = fold_el.rect;
    assert!(
        first_chip[0] >= pane[0] + 3.5 && first_chip[1] >= pane[1] + 3.5,
        "focus ring clipped: chip={first_chip:?} pane={pane:?}"
    );

    // Tab walks pre-order DFS: fold chip -> siblings -> expanded children.
    live.focus("work-more-root");
    let mut seen = vec![];
    for _ in 0..4 {
        hit(&mut live, Key::Tab);
        seen.push(live.focused().unwrap());
    }
    let parts = ["d6", "asks", "next", "head"].map(|p| format!("work-part-{p}"));
    assert_eq!(seen, parts);
    hit(&mut live, Key::Tab);
    assert_eq!(live.focused().unwrap(), "work-part-deep");

    // Enter picks `deep`, keeps focus on the chip (same `from`), and shows navigation crumbs.
    hit(&mut live, Key::Enter);
    live.poll();
    assert_eq!(address(&live), "/work/root?part=deep");
    assert_eq!(live.focused().as_deref(), Some("work-part-deep"));
    let nodes = live.rt.accessibility_tree().nodes;
    let crumbs = nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("crumbs"))
        .expect("crumbs");
    assert_eq!(crumbs.1.label(), Some("Where you are in this task"));

    hit(&mut live, Key::Down);
    for n in 0..60 {
        live.rt.frame(2. + f64::from(n) / 60.);
    }
    assert_eq!(live.rt.scroll_offset_f64("detail-scroll").unwrap().1, 40.);

    // Escape leaves the picked part open; Back returns to the whole task.
    hit(&mut live, Key::Escape);
    live.poll();
    assert_eq!(address(&live), "/work/root?part=deep");
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/work/root");

    // Space activates a part chip AND the fold chip; unfolding drops the removed fold button cleanly.
    live.focus("work-part-asks");
    hit(&mut live, Key::Text(" ".into()));
    live.poll();
    assert_eq!(address(&live), "/work/root?part=asks");
    assert_eq!(live.focused().as_deref(), Some("work-part-asks"));

    live.focus("work-more-root");
    hit(&mut live, Key::Text(" ".into()));
    live.poll();
    says(&mut live, &["Title d1", "Title d5"]);
    assert_ne!(live.focused().as_deref(), Some("work-more-root"));
}

#[test]
fn around_deduplicates_shared_threads_degrades_on_refusal_holds_previous_and_never_mixes() {
    // 1. Shared thread across two needy parts is fetched ONCE; named review lands on its named
    //    part while unnamed lands on the highest needy part; picking `?part=` does not re-read.
    let mut live = app();
    let p1 = task("p1", r#","need":"review""#, &[]).replace(r#""th-p1""#, r#""th-shared""#);
    let p2 = task("p2", r#","need":"review""#, &[]).replace(r#""th-p2""#, r#""th-shared""#);
    live.answer("open_task", &view(&task("root", "", &[p1, p2]), ""));
    live.answer(
        "search_documents",
        r#"[{"id":"d1","parentId":"p1","title":"Doc","updatedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    live.answer(
        "open_thread",
        r#"{"messages":[{"id":"r1","type":"review","resolvedAt":null,"deletedAt":null,"payload":{"taskId":"p2"}},{"id":"r2","type":"review","resolvedAt":null,"deletedAt":null,"payload":{}}]}"#,
    );
    go(&mut live, "/work/root");
    says(&mut live, &["Title p1", "Title p2"]);
    until(&mut live, |live| {
        named(live, "p1").contains("1 doc · 1 review") && named(live, "p2").contains("1 review")
    });
    assert_eq!(talk(&live, "th-shared"), 1, "shared thread fetched twice");

    let around_docs = |live: &Live| {
        live.sent()
            .iter()
            .filter(|r| {
                r.starts_with("search_documents ") && r.contains("\"root\"") && r.contains("\"p2\"")
            })
            .count()
    };
    let docs_before = around_docs(&live);
    let threads_before = talk(&live, "th-shared");
    live.click("work-part-p1");
    live.poll();
    // Only the box reads the picked part's conversation, for "Came from".
    until(&mut live, |live| {
        talk(live, "th-shared") == threads_before + 1
    });
    assert_eq!(around_docs(&live), docs_before);

    // 2. Refused `search_documents` clears doc counts while still showing open reviews.
    live.refuse("search_documents", "No access");
    live.rt.update(|s, _| s.changed("task:root"));
    until(&mut live, |live| {
        !named(live, "p1").contains("1 doc") && named(live, "p1").contains("1 review")
    });

    // 3. Refused `open_thread` clears reviews while still showing documents.
    live.answer(
        "search_documents",
        r#"[{"id":"d1","parentId":"p1","title":"Doc","updatedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    live.refuse("open_thread", "Thread gone");
    live.rt.update(|s, _| s.changed("task:root"));
    until(&mut live, |live| {
        named(live, "p1").contains("1 doc") && !named(live, "p1").contains("1 review")
    });

    // 4. While a re-read is in flight (open_thread held), previous counts stay visible, and
    //    switching to another task mid-read never leaks the old task's delayed answers.
    let round = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let in_flight = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let release = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (flag_round, flag_in, flag_rel) = (round.clone(), in_flight.clone(), release.clone());
    std::thread::spawn(move || {
        use std::io::Write;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let (flag_round, flag_in, flag_rel) =
                (flag_round.clone(), flag_in.clone(), flag_rel.clone());
            std::thread::spawn(move || {
                let req = super::tests::read_http(&mut stream);
                let action = req.split(' ').nth(1).unwrap().rsplit('/').next().unwrap();
                let body = req.split_once("\r\n\r\n").map_or("", |(_, b)| b);
                let r = flag_round.load(std::sync::atomic::Ordering::Acquire);
                let reply = match action {
                    "open_task" if body.contains("other") => format!(
                        r#"{{"ok":true,"data":{}}}"#,
                        view(&task("other", "", &[task("child", "", &[])]), "")
                    ),
                    "open_task" => format!(
                        r#"{{"ok":true,"data":{}}}"#,
                        view(
                            &task("first", "", &[task("p1", r#","need":"review""#, &[])]),
                            ""
                        )
                    ),
                    "search_documents" if body.contains("first") && r == 0 => {
                        r#"{"ok":true,"data":[{"id":"d1","parentId":"p1","title":"Doc","updatedAt":"2030-01-07T09:00:00Z"}]}"#.into()
                    }
                    "open_thread" if body.contains("th-p1") => {
                        if r > 0 {
                            flag_in.store(true, std::sync::atomic::Ordering::Release);
                            let end =
                                std::time::Instant::now() + std::time::Duration::from_secs(10);
                            while !flag_rel.load(std::sync::atomic::Ordering::Acquire)
                                && std::time::Instant::now() < end
                            {
                                std::thread::sleep(std::time::Duration::from_millis(5));
                            }
                        }
                        r#"{"ok":true,"data":{"messages":[{"id":"m1","type":"review","resolvedAt":null,"deletedAt":null,"payload":{}}]}}"#.into()
                    }
                    "search_users" => {
                        r#"{"ok":true,"data":[{"id":"man","name":"Maya Lin","kind":"human"}]}"#
                            .into()
                    }
                    "open_user" => r#"{"ok":true,"data":{"user":{"id":"u"},"follows":[]}}"#.into(),
                    _ => r#"{"ok":true,"data":[]}"#.into(),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            });
        }
    });
    let mut gated = app();
    gated.rt.update(|s, _| {
        s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
    });
    go(&mut gated, "/work/first");
    until(&mut gated, |live| {
        live.shows("Title p1") && named(live, "p1").contains("1 doc · 1 review")
    });
    // Round 2: `search_documents` now returns `[]`, while `open_thread` is held.
    // Previous counts (`1 doc · 1 review`) MUST stay visible until `open_thread` finishes too.
    round.store(1, std::sync::atomic::Ordering::Release);
    gated.rt.update(|s, _| s.changed("task:first"));
    until_held(&mut gated, |_| {
        in_flight.load(std::sync::atomic::Ordering::Acquire)
    });
    assert!(
        named(&gated, "p1").contains("1 doc · 1 review"),
        "previous counts vanished before round 2 finished"
    );
    // Switch to `other` while `first`'s round 2 `open_thread` is still held, then release it.
    go(&mut gated, "/work/other");
    release.store(true, std::sync::atomic::Ordering::Release);
    says(&mut gated, &["Title child"]);
    gated.poll();
    assert!(!named(&gated, "child").contains("1 doc"));
    assert!(!named(&gated, "child").contains("1 review"));

    // 5. Person change clears the open task immediately.
    gated.rt.update(|s, tx| {
        s.status.as_mut().unwrap().user = "someone-else".into();
        s.poll_work(tx);
    });
    assert!(gated.rt.state.navigation.work.task_id().is_none());
}

#[test]
fn five_hundred_parts_show_with_their_arrows_and_rest() {
    let mut live = app();
    let parts: Vec<String> = (0..500)
        .map(|n| match n {
            0 => task("p0", "", &[]),
            _ => after(&format!("p{n}"), &format!("p{}", n - 1)),
        })
        .collect();
    live.answer("open_task", &view(&task("root", "", &parts), ""));
    go(&mut live, "/work/root");
    says(&mut live, &["Title p499"]);
    live.settle();
    assert_eq!(waits(&live).len(), 499);
    live.click("work-part-p1");
    live.poll();
    assert_eq!(address(&live), "/work/root?part=p1");
    live.settle();
    until(&mut live, |_| true);
    // What a pick starts moving has ended, and the page rests without repainting.
    let mut at = 2.;
    while live.rt.frame(at) {
        at += 1.;
        assert!(at < 60., "the page never rests");
    }
    let paints = live.rt.paint_count();
    assert!(!live.rt.frame(at + 1.));
    assert_eq!(live.rt.paint_count(), paints);

    // Scrolling alone triggers no extra reads and settles cleanly.
    let reads_before = live.sent().len();
    live.rt.wheel(500., 400., -120.);
    live.rt.frame(at + 2.);
    assert_eq!(live.sent().len(), reads_before);
}
