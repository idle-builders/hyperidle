use super::*;
use crate::{app::Session, navigation::refresh_tests::Live, reader::parse_iso_ms};
use rune::{KeyEvent, Mods};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MOMENT: &str = "2030-01-07T10:00:00Z";

fn thread_row(id: &str, title: &str, at: &str, more: &str) -> String {
    format!(
        r#"{{"id":"{id}","computedTitle":"{title}","lastActiveAt":"2030-01-07T{at}:00Z","lastSenderId":"m","lastMessagePreview":"hello"{more}}}"#
    )
}

fn threads(rows: &[String]) -> String {
    format!("[{}]", rows.join(","))
}

fn demo_threads() -> String {
    threads(&[
        thread_row("th-ask", "Rollout rule", "09:00", r#","need":"input""#),
        thread_row("th-new", "Refund wording", "09:57", ""),
        thread_row("th-old", "Pricing page", "08:00", r#","pinned":true"#),
        thread_row(
            "th-gone",
            "Closed one",
            "07:00",
            r#","resolvedAt":"2030-01-07T07:30:00Z""#,
        ),
    ])
}

const TASKS: &str = r#"[
    {"id":"tk-b","teamId":"t1","title":"Second","state":"in_progress","updatedAt":"2030-01-07T09:00:00Z","position":1},
    {"id":"tk-a","teamId":"t1","title":"First","state":"accepted","updatedAt":"2030-01-07T08:00:00Z","position":2}
]"#;
const DOCS: &str = r#"[
    {"id":"d1","title":"Deploy rule","status":"proposed","format":"markdown","updatedBy":"m","updatedAt":"2030-01-07T06:00:00Z","scopeId":"t1","position":0}
]"#;

/// The app at its conversations, with a sidebar that has read `tasks`.
fn app_with(threads: &str, tasks: &str) -> Live {
    let mut live = Live::new();
    live.answer(
        "open_user",
        r#"{"user":{"id":"u","name":"Finn Olsen"},"inbox":[{"id":"n","readAt":null,"change":{"object":"task","objectId":"tk-a","kind":"changed","actor":"m","at":"2030-01-07T09:00:00Z"}}]}"#,
    );
    live.answer(
        "search_users",
        r#"[{"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"}]},{"id":"m","name":"Maya Lin"}]"#,
    );
    live.answer("search_threads", threads);
    live.answer("search_tasks", tasks);
    live.answer("search_documents", DOCS);
    live.rt.update(|s, _| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
    });
    wait(&mut live, |s| {
        let data = &s.sidebar.as_ref().unwrap().data;
        data.threads().is_some()
            && data.tasks().is_some()
            && data.docs().is_some()
            && !data.you().is_empty()
            && !data.teams().is_empty()
    });
    live
}

fn app() -> Live {
    app_with(&demo_threads(), TASKS)
}

/// Polls until the condition holds; the sidebar's reads run on their own threads.
fn wait(live: &mut Live, done: impl Fn(&State) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        live.poll();
        live.work();
        if done(&live.rt.state) {
            break;
        }
        assert!(Instant::now() < until, "never happened: {:?}", live.shown());
        thread::sleep(Duration::from_millis(5));
    }
    live.poll();
}

fn address(live: &Live) -> String {
    live.rt
        .state
        .navigation
        .places
        .history
        .current()
        .to_string()
}

fn label(live: &Live, key: &str) -> String {
    let element = live.rt.elements().into_iter();
    element
        .filter(|e| !e.exiting)
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_else(|| panic!("no {key}"))
}

/// The keys of the sidebar's rows, top to bottom.
fn rows(live: &Live) -> Vec<String> {
    let mut rows: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key.filter(|k| k.starts_with("row-"))?)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, key)| key).collect()
}

/// The keys the screen marks as the page you are on.
fn current(live: &Live) -> Vec<String> {
    let tree = live.rt.accessibility_tree();
    let mut marked: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.aria_current().is_some())
        .filter_map(|(_, node)| node.author_id().map(str::to_owned))
        .collect();
    marked.sort_by_key(|key| live.rt.find(key).map(|(_, y)| y as i64));
    marked
}

#[test]
fn a_section_reopens_the_last_page_else_the_first_row() {
    let item = |id: &str, archived| Item {
        id: id.into(),
        archived,
        ..Item::default()
    };
    let rows = [item("old", true), item("open", false)];
    let only_archived = [item("old", true)];
    let last: Route = Route::task("seen");
    for (spine, last, items, tree, expected) in [
        (
            Spine::Work,
            Some(&last),
            Some(&rows[..]),
            None,
            Some("/work/seen"),
        ),
        (Spine::Work, None, Some(&rows[..]), None, Some("/work/open")),
        (
            Spine::Work,
            None,
            Some(&only_archived[..]),
            None,
            Some("/work/old"),
        ),
        (
            Spine::Conversations,
            None,
            Some(&rows[..]),
            None,
            Some("/conversations/open"),
        ),
        (Spine::Conversations, None, Some(&[][..]), None, None),
        (Spine::Conversations, None, None, None, None),
        // Knowledge takes its inbox's first row, else the first document of the tree.
        (
            Spine::Knowledge,
            None,
            Some(&rows[..]),
            Some("doc"),
            Some("/knowledge/old"),
        ),
        (
            Spine::Knowledge,
            None,
            Some(&[][..]),
            Some("doc"),
            Some("/knowledge/doc"),
        ),
        (Spine::Knowledge, None, None, None, None),
        (Spine::Work, None, Some(&[][..]), Some("doc"), None),
    ] {
        let home = home_of(spine, last, items, tree).map(|route| route.to_string());
        assert_eq!(home.as_deref(), expected, "{spine:?} {last:?}");
    }
}

#[test]
fn an_address_says_which_section_it_is_in() {
    for (href, expected) in [
        ("/conversations", Some((Spine::Conversations, None))),
        (
            "/conversations/new",
            Some((Spine::Conversations, Some("new"))),
        ),
        (
            "/conversations/th?review=r",
            Some((Spine::Conversations, Some("th"))),
        ),
        ("/work/t1?part=t2", Some((Spine::Work, Some("t1")))),
        ("/teams/Product", Some((Spine::Work, Some("Product")))),
        ("/workflows/w1", Some((Spine::Work, Some("w1")))),
        ("/knowledge", Some((Spine::Knowledge, None))),
        ("/knowledge/d1", Some((Spine::Knowledge, Some("d1")))),
        ("/people/me", None),
        ("/plugins/notes", None),
    ] {
        assert_eq!(place(&Route::parse(href).page), expected, "{href}");
    }
    // Teams and workflows belong to Work, but never highlight a task row.
    assert_eq!(
        picked(&Route::parse("/teams/Product").page, Spine::Work),
        None
    );
    assert_eq!(
        picked(&Route::parse("/workflows/w1").page, Spine::Work),
        None
    );
    assert_eq!(
        picked(&Route::parse("/work/t1?part=t2").page, Spine::Work),
        Some("t1")
    );
    assert_eq!(
        picked(
            &Route::parse("/conversations/th?review=r").page,
            Spine::Conversations
        ),
        Some("th")
    );
}

#[test]
fn the_view_switch_is_remembered_and_a_broken_file_means_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Views::load(dir.path()), Views::default());
    let views = Views {
        conversations: true,
        work: false,
        knowledge: true,
    };
    views.save(dir.path());
    assert_eq!(Views::load(dir.path()), views);
    std::fs::write(dir.path().join(Views::FILE), "{not json").unwrap();
    assert_eq!(Views::load(dir.path()), Views::default());

    // Pressing a switch keeps it for the next start, each section on its own.
    let mut live = app();
    let profile = dir.path().to_owned();
    live.rt.state.profile = profile.clone();
    assert_eq!(rows(&live)[0], "row-th-ask");
    live.click("view-conversations-other");
    assert_eq!(
        rows(&live),
        ["row-th-old", "row-th-new", "row-th-ask", "row-th-gone"]
    );
    live.click("spine-work");
    live.click("view-work-other");
    assert_eq!(rows(&live), ["row-tk-b", "row-tk-a"]);
    let saved = Views::load(&profile);
    assert!(saved.conversations && saved.work && !saved.knowledge);
    let session = live.rt.state.status.clone().unwrap();
    let next = Sidebar::new(&session, &profile, std::sync::Arc::new(|| {}));
    assert_eq!(next.views, saved);
}

#[test]
fn bare_conversations_and_work_open_their_first_item_without_adding_history() {
    let mut live = app();
    // Open rows come in priority order: the one that waits on you first.
    assert_eq!(address(&live), "/conversations/th-ask");
    assert_eq!(live.rt.state.navigation.places.history.previous(), None);
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
    assert_eq!(current(&live), ["spine-conversations", "row-th-ask"]);
    for _ in 0..3 {
        live.poll();
    }
    assert_eq!(address(&live), "/conversations/th-ask");

    live.click("spine-work");
    assert_eq!(address(&live), "/work/tk-a");
    assert_eq!(rows(&live), ["row-tk-a", "row-tk-b"]);
    assert_eq!(current(&live), ["spine-work", "row-tk-a"]);

    live.rt.update(|s, tx| {
        s.go(Page::Work.into(), tx);
    });
    live.poll();
    assert_eq!(address(&live), "/work/tk-a");
}

#[test]
fn work_without_tasks_says_so_and_bare_knowledge_is_empty() {
    let mut live = app_with(&threads(&[]), "[]");
    assert_eq!(address(&live), "/conversations");
    assert!(live.shows("No conversations yet. Start one, or @mention someone anywhere."));
    assert!(!live.shows("HyperIdle"), "{:?}", live.shown());
    live.click("spine-work");
    live.poll();
    assert_eq!(address(&live), "/work");
    assert!(live.shows("Tasks and their progress show up here."));
    assert!(live.shows(
        "No tasks here yet. Hand something to an agent in a conversation and it shows up here."
    ));
    assert!(!live.shows("Search"));
    live.rt.update(|s, tx| {
        s.go(Page::Knowledge.into(), tx);
    });
    live.poll();
    assert_eq!(address(&live), "/knowledge");
    assert!(
        !live.shows("HyperIdle") && !live.shows("Search"),
        "{:?}",
        live.shown()
    );
}

#[test]
fn only_archived_conversations_read_as_all_caught_up() {
    let live = app_with(
        &threads(&[thread_row(
            "th",
            "Closed",
            "07:00",
            r#","resolvedAt":"2030-01-07T07:30:00Z""#,
        )]),
        "[]",
    );
    assert!(live.shows("All caught up."));
    assert!(rows(&live).is_empty());
    // With no open row, the first of all is still what opens.
    assert_eq!(address(&live), "/conversations/th");
}

#[test]
fn each_section_comes_back_to_the_page_you_last_had_there() {
    let mut live = app();
    live.click("row-th-new");
    assert_eq!(address(&live), "/conversations/th-new");
    live.click("spine-work");
    live.click("row-tk-b");
    live.click("spine-knowledge");
    assert_eq!(address(&live), "/knowledge/d1");
    assert_eq!(current(&live), ["spine-knowledge", "row-d1"]);
    live.click("spine-conversations");
    assert_eq!(address(&live), "/conversations/th-new");
    live.click("spine-work");
    assert_eq!(address(&live), "/work/tk-b");

    // Your page is in no section: the one shown stays.
    live.click("open-you");
    assert_eq!(address(&live), "/people/me");
    assert_eq!(current(&live), ["spine-work", "open-you"]);

    // Back and forward take the section along.
    live.rt.update(|s, tx| {
        s.back(tx);
        s.back(tx);
    });
    live.poll();
    assert_eq!(address(&live), "/conversations/th-new");
    assert_eq!(current(&live), ["spine-conversations", "row-th-new"]);
}

#[test]
fn the_new_conversation_is_current_while_it_is_open() {
    let mut live = app();
    live.click("new-conversation");
    assert_eq!(address(&live), "/conversations/new");
    assert_eq!(current(&live), ["spine-conversations", "new-conversation"]);
}

#[test]
fn while_you_write_the_conversations_hold_still() {
    let mut live = app();
    live.click("spine-knowledge");
    live.rt.update(|s, tx| {
        s.navigation.knowledge.set_test_opened("d1");
        s.edit_knowledge(false, tx);
    });
    live.poll();
    // Looking at the editor is not yet writing.
    assert!(!live.rt.state.writing());
    live.focus("document-edit-body");
    live.rt.paste(" more");
    live.poll();
    assert!(live.rt.state.writing());
    live.click("spine-conversations");
    assert_eq!(address(&live), "/knowledge/d1", "the document stays open");
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
    assert!(!live.shows("1 new since you started · it waits here"));

    // The oldest moves to the top of the list, and waits.
    let moved = threads(&[
        thread_row("th-old", "Pricing page", "09:59", r#","pinned":true"#),
        thread_row("th-ask", "Rollout rule", "09:00", r#","need":"input""#),
        thread_row("th-new", "Refund wording", "09:57", ""),
    ]);
    live.answer("search_threads", &moved);
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        let threads = s.sidebar.as_ref().unwrap().data.threads().unwrap();
        threads.iter().any(|t| t.last_active_at.contains("09:59"))
    });
    assert!(live.shows("1 new since you started · it waits here"));
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);

    // Leaving the document ends it.
    live.rt.update(|s, tx| {
        s.go(Route::conversation("th-ask"), tx);
    });
    live.poll();
    live.poll();
    assert!(!live.shows("1 new since you started · it waits here"));
    assert_eq!(rows(&live), ["row-th-ask", "row-th-old", "row-th-new"]);
}

#[test]
fn a_change_reads_the_rows_again() {
    let mut live = app();
    assert!(live.shows("Refund wording"));
    live.answer(
        "search_threads",
        &demo_threads().replace("Refund wording", "Refunds, reworded"),
    );
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        let threads = s.sidebar.as_ref().unwrap().data.threads().unwrap();
        threads.iter().any(|t| t.title == "Refunds, reworded")
    });
    assert!(live.shows("Refunds, reworded"));
    // What the live connection listens to includes your own page's topic.
    let topics = live.rt.state.topics();
    for topic in ["user:u", "conversations", "documents", "tasks", "users"] {
        assert!(topics.contains(topic), "{topic}: {topics:?}");
    }
}

#[test]
fn another_person_starts_with_an_empty_sidebar_and_the_same_one_keeps_it() {
    let mut live = app();
    live.click("spine-work");
    let status = live.rt.state.status.clone().unwrap();
    let send = |live: &mut Live, session: Session| {
        let (tell, updates) = mpsc::channel();
        tell.send((Ok(session), None, true)).unwrap();
        live.rt.state.updates = Some(updates);
        live.poll();
    };
    // A new address for the same person keeps what is shown.
    let mut moved = status.clone();
    moved.link.boot = "again".into();
    send(&mut live, moved.clone());
    assert_eq!(rows(&live), ["row-tk-a", "row-tk-b"]);
    moved.user = "other".into();
    send(&mut live, moved.clone());
    let sidebar = live.rt.state.sidebar.as_ref().unwrap();
    assert!(sidebar.data.tasks().is_none() && sidebar.last.iter().all(Option::is_none));
    assert!(rows(&live).is_empty());
    moved.user = String::new();
    send(&mut live, moved);
    assert!(live.rt.state.sidebar.is_none());
    assert!(live.rt.find("nav").is_none());
}

#[test]
fn the_sidebar_says_what_each_part_is_and_the_keyboard_reaches_it() {
    let mut live = app();
    for (key, expected) in [
        ("nav", "Sidebar"),
        ("open-find", "Find or ask… ⌘K"),
        ("bell", "Notifications, 1 new"),
        ("spine-conversations", "Conversations 1"),
        // Nothing in work is yours, and one draft waits in knowledge.
        ("spine-work", "Work"),
        ("spine-knowledge", "Knowledge 1"),
        ("new-conversation", "New conversation"),
        ("view-conversations-inbox", "Inbox"),
        ("view-conversations-other", "My order"),
        ("open-you", "FO You 1 waiting for you"),
    ] {
        assert_eq!(label(&live, key), expected, "{key}");
    }
    let nav = live.rt.elements().into_iter();
    let width = nav
        .filter(|e| e.key.as_deref() == Some("nav"))
        .map(|e| e.rect)
        .next()
        .unwrap();
    assert_eq!((width[0], width[2], width[3]), (0., 348., 1600.));

    live.rt.update(|_, tx| tx.focus("open-find", true));
    let tab = || KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    for expected in [
        "bell",
        "spine-conversations",
        "spine-work",
        "spine-knowledge",
        "new-conversation",
    ] {
        live.rt.key(tab());
        live.rt.frame(1.);
        assert_eq!(live.focused().as_deref(), Some(expected));
    }

    // The bell opens the Inbox screen and closes it again.
    live.click("bell");
    assert_eq!(live.rt.state.navigation.destination, Destination::Inbox);
    live.click("bell");
    assert_eq!(live.rt.state.navigation.destination, Destination::Home);
    assert_eq!(address(&live), "/conversations/th-ask");
}

#[test]
fn cmd_k_and_ctrl_k_find_from_any_screen() {
    for (key, mods) in [
        (
            Key::Command('k'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        ),
        (
            Key::Text("k".into()),
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
    ] {
        let mut live = app();
        for screen in ["/work/tk-a", "/people/me", "/conversations/new"] {
            live.rt.update(|s, tx| s.follow(screen, tx));
            live.poll();
            let event = KeyEvent {
                key: key.clone(),
                mods,
            };
            let mut took = false;
            live.rt.update(|s, tx| took = keys(s, &event, tx));
            live.poll();
            assert!(took && live.rt.state.find.active, "{screen}");
            assert!(live.shows("Ask an agent or program"), "{screen}");
        }
        live.click("open-find");
        assert!(live.rt.state.find.active);
    }
    // A plain k is only a letter, and nobody signed in has nothing to find.
    let mut live = app();
    let plain = KeyEvent {
        key: Key::Text("k".into()),
        mods: Mods::default(),
    };
    live.rt.update(|s, tx| assert!(!keys(s, &plain, tx)));
}

#[test]
fn your_page_leads_to_the_screens_the_sidebar_does_not_hold() {
    let mut live = app();
    for (key, screen) in [
        ("you-people", Destination::People),
        ("you-plugins", Destination::Plugins),
        ("you-workflows", Destination::Workflows),
        ("you-inbox", Destination::Inbox),
    ] {
        live.click("open-you");
        live.poll();
        live.click(key);
        assert_eq!(live.rt.state.navigation.destination, screen, "{key}");
        live.rt.update(|s, tx| {
            s.back(tx);
        });
        live.poll();
    }
}

#[test]
fn section_memory_handles_teams_workflows_query_addresses_deleted_pages_and_active_spine() {
    let mut live = app();
    // Pressing the active section while already on its page does not add history.
    assert_eq!(address(&live), "/conversations/th-ask");
    assert_eq!(live.rt.state.navigation.places.history.previous(), None);
    live.click("spine-conversations");
    assert_eq!(address(&live), "/conversations/th-ask");
    assert_eq!(live.rt.state.navigation.places.history.previous(), None);

    // Teams and workflows update Work's section memory without highlighting a task row.
    for work_href in ["/teams/Product", "/workflows/w1", "/work/tk-b?part=tk-sub"] {
        live.rt.update(|s, tx| s.follow(work_href, tx));
        live.poll();
        if !work_href.starts_with("/work/") {
            assert_eq!(current(&live), ["spine-work"], "{work_href}");
        }
        live.click("spine-conversations");
        assert_eq!(address(&live), "/conversations/th-ask");
        live.click("spine-work");
        assert_eq!(address(&live), work_href);
    }

    // Reviews, apps, and /conversations/new are remembered in Conversations.
    for conv_href in [
        "/conversations/th-new?review=r1",
        "/conversations/th-old?app=a1",
        "/conversations/new",
    ] {
        live.rt.update(|s, tx| s.follow(conv_href, tx));
        live.poll();
        live.click("spine-work");
        live.click("spine-conversations");
        assert_eq!(address(&live), conv_href);
    }

    // Bare /conversations?app=a1 is replaced by the page last open there, as the old shell did.
    live.rt
        .update(|s, tx| s.follow("/conversations?app=a1", tx));
    live.poll();
    assert_eq!(address(&live), "/conversations/new");

    // A remembered page whose item is later deleted or archived is still reopened.
    live.rt
        .update(|s, tx| s.follow("/conversations/th-new", tx));
    live.poll();
    live.click("spine-work");
    live.answer(
        "search_threads",
        &threads(&[thread_row(
            "th-ask",
            "Rollout rule",
            "09:00",
            r#","need":"input""#,
        )]),
    );
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.threads().unwrap().len() == 1
    });
    live.click("spine-conversations");
    assert_eq!(address(&live), "/conversations/th-new");

    // Failed list reads leave the sidebar empty without looping.
    let mut broken = Live::new();
    broken.rt.update(|s, _| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
    });
    for _ in 0..5 {
        broken.poll();
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(address(&broken), "/conversations");
    assert!(rows(&broken).is_empty());
}

#[test]
fn find_overlay_preserves_you_new_conversation_reader_and_focus_mode() {
    let mut live = app();

    // 1. You page survives Find (closed by Close button and by Escape).
    live.click("open-you");
    live.poll();
    assert_eq!(address(&live), "/people/me");
    live.click("open-find");
    assert!(live.rt.state.find.active);
    assert!(live.shows("Ask an agent or program"));
    live.click("close-find");
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.you.open);
    assert_eq!(address(&live), "/people/me");
    live.click("open-find");
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.you.open);

    // 2. /conversations/new keeps its unsent search text across Find.
    live.click("spine-conversations");
    live.click("new-conversation");
    live.focus("conversation-search");
    live.rt.paste("Maya");
    live.rt.frame(1.);
    assert!(live.shows("Maya"));
    live.click("open-find");
    assert!(live.rt.state.find.active);
    live.click("close-find");
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.conversation.open);
    assert!(live.shows("Maya"));
    assert_eq!(address(&live), "/conversations/new");

    // 3. A conversation keeps its open thread and unsent composer draft across Find.
    let dir = tempfile::tempdir().unwrap();
    live.click("row-th-ask");
    live.rt.update(|s, _| {
        let session = s.status.as_ref().unwrap().clone();
        s.profile = dir.path().to_owned();
        session
            .scope("th-ask")
            .save(
                &s.profile,
                &crate::draft::Record {
                    text: "unsent reply".into(),
                    key: None,
                },
            )
            .unwrap();
        s.open_composer("th-ask");
    });
    live.rt.frame(1.);
    live.click("open-find");
    assert!(live.rt.state.find.active);
    live.click("close-find");
    assert!(!live.rt.state.find.active);
    assert_eq!(live.rt.state.reader.thread_id(), Some("th-ask"));
    assert_eq!(live.rt.state.composer.draft_text(), "unsent reply");

    // 4. Focus mode and Knowledge draft survive Find, You, and Bell.
    live.click("spine-knowledge");
    live.rt.update(|s, tx| {
        s.navigation.knowledge.set_test_opened("d1");
        s.edit_knowledge(false, tx);
    });
    live.poll();
    live.focus("document-edit-body");
    live.rt.paste(" unsent-doc-text");
    live.poll();
    assert!(live.rt.state.writing());
    live.click("open-find");
    assert!(live.rt.state.find.active);
    assert!(
        live.rt.state.writing(),
        "focus mode stays active under Find"
    );
    live.click("close-find");
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.writing());
    assert!(live.shown().iter().any(|t| t.contains("unsent-doc-text")));

    // Pressing You parks the draft and returning to Knowledge restores it.
    live.click("open-you");
    live.poll();
    assert_eq!(address(&live), "/people/me");
    live.click("spine-knowledge");
    live.poll();
    assert_eq!(address(&live), "/knowledge/d1");
}

#[test]
fn cmd_k_and_ctrl_k_respect_first_start_and_do_not_edit_text_when_signed_in() {
    let cmd_k = KeyEvent {
        key: Key::Command('k'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    };
    let ctrl_k = KeyEvent {
        key: Key::Text("k".into()),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    };

    // During first start (signed in with empty user, no sidebar), Cmd+K and Ctrl+K do nothing
    // and Ctrl+K still deletes to end of line in Mac text fields.
    let mut live = Live::new();
    live.rt.update(|s, _| {
        s.status.as_mut().unwrap().user.clear();
        s.sidebar = None;
    });
    live.rt.frame(1.);
    live.focus("name");
    live.rt.paste("hello world");
    for _ in 0..5 {
        live.rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
    }
    live.rt.frame(1.);
    live.rt.update(|s, tx| {
        assert!(!keys(s, &cmd_k, tx));
        assert!(!keys(s, &ctrl_k, tx));
    });
    assert!(!live.rt.state.find.active);
    live.rt.key(ctrl_k.clone());
    live.rt.frame(1.);
    assert_eq!(live.rt.state.name.text, "hello ");

    // While signed in and typing in a field, keys() captures Cmd+K / Ctrl+K so text is untouched.
    let mut live = app();
    live.click("spine-knowledge");
    live.rt.update(|s, tx| {
        s.navigation.knowledge.set_test_opened("d1");
        s.edit_knowledge(false, tx);
    });
    live.poll();
    live.focus("document-edit-body");
    live.rt.paste("keep-this-line");
    live.rt.frame(1.);
    assert!(live.shown().iter().any(|t| t.contains("keep-this-line")));
    live.rt.update(|s, tx| assert!(keys(s, &ctrl_k, tx)));
    live.poll();
    assert!(live.rt.state.find.active);
    live.click("close-find");
    assert!(live.shown().iter().any(|t| t.contains("keep-this-line")));
}

#[test]
fn window_drag_matches_old_desktop_shell_regions() {
    let drags = |live: &mut Live, x: f32, y: f32| {
        live.rt.pointer_move(x, y);
        live.rt.pointer_down(x, y);
        live.rt.pointer_move(x + 8., y);
        let action = live.rt.take_titlebar_action();
        live.rt.pointer_up(x + 8., y);
        live.rt.frame(1.);
        action == Some(rune::TitlebarAction::Drag)
    };

    // Signed in: only .nav-top drags, its buttons do not, and right column / nav-list do not.
    let mut live = app();
    assert!(drags(&mut live, 100., 16.), "nav-top empty strip drags");
    let (fx, fy) = live.rt.find("open-find").unwrap();
    assert!(!drags(&mut live, fx, fy), "open-find button does not drag");
    let (bx, by) = live.rt.find("bell").unwrap();
    assert!(!drags(&mut live, bx, by), "bell button does not drag");
    assert!(
        !drags(&mut live, 500., 16.),
        "right column top strip does not drag when signed in"
    );
    assert!(!drags(&mut live, 100., 300.), "nav-list does not drag");

    // First start: the page background drags, the form fields do not.
    let mut first = Live::new();
    first.rt.update(|s, _| {
        s.status.as_mut().unwrap().user.clear();
        s.sidebar = None;
    });
    first.rt.frame(1.);
    assert!(drags(&mut first, 500., 16.), "first start page drags");
    let (nx, ny) = first.rt.find("name").unwrap();
    assert!(
        !drags(&mut first, nx, ny),
        "first start input does not drag"
    );

    // Error screen: top drag strip drags, body below does not.
    let mut err = Live::new();
    err.rt.update(|s, _| {
        s.status = Err(crate::api::OFFLINE);
        s.sidebar = None;
    });
    err.rt.frame(1.);
    assert!(drags(&mut err, 500., 16.), "error top strip drags");
    assert!(!drags(&mut err, 500., 200.), "error body does not drag");
}

#[test]
fn ended_session_offline_and_workspace_switch_never_flash_former_rows() {
    let mut live = app();
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
    let status = live.rt.state.status.clone().unwrap();
    let send = |live: &mut Live, next: Result<Session, &'static str>| {
        let (tell, updates) = mpsc::channel();
        tell.send((next, None, true)).unwrap();
        live.rt.state.updates = Some(updates);
        live.poll();
    };

    // Dropped connection keeps what was shown.
    send(&mut live, Err(crate::api::OFFLINE));
    assert!(live.rt.state.sidebar.is_some());

    // Reconnecting the same person restores live view without losing rows.
    send(&mut live, Ok(status.clone()));
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);

    // Switching workspace drops former rows immediately.
    let mut other_ws = status.clone();
    other_ws.link.workspace = "other-ws".into();
    send(&mut live, Ok(other_ws));
    assert!(rows(&live).is_empty());

    // Ended session clears sidebar completely.
    send(&mut live, Err(crate::api::SIGNED_OUT));
    assert!(live.rt.state.sidebar.is_none());
    assert!(live.rt.find("nav").is_none());
    assert!(rows(&live).is_empty());
}

#[test]
fn refresh_that_reorders_rows_keeps_focus() {
    let mut live = app();
    live.focus("row-th-new");
    assert_eq!(live.focused().as_deref(), Some("row-th-new"));

    let moved = threads(&[
        thread_row("th-old", "Pricing page", "09:59", r#","pinned":true"#),
        thread_row("th-ask", "Rollout rule", "09:00", r#","need":"input""#),
        thread_row("th-new", "Refund wording", "09:57", ""),
    ]);
    live.answer("search_threads", &moved);
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        let threads = s.sidebar.as_ref().unwrap().data.threads().unwrap();
        threads.iter().any(|t| t.last_active_at.contains("09:59"))
    });
    assert_eq!(rows(&live), ["row-th-ask", "row-th-old", "row-th-new"]);
    assert_eq!(live.focused().as_deref(), Some("row-th-new"));
}
