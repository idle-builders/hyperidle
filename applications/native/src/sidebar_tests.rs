use super::*;
use crate::{
    app::Session, local::Endpoint, navigation::refresh_tests::Live, reader::parse_iso_ms,
    work::tests::read_http,
};
use rune::{KeyEvent, Mods};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

#[path = "sidebar_knowledge_tests.rs"]
mod knowledge_list;

#[path = "sidebar_bell_tests.rs"]
mod bell_list;

#[path = "find_tests.rs"]
mod find_overlay;

#[path = "find_ask_tests.rs"]
mod find_ask;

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
        !data.loading()
            && data.threads().is_some()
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

/// Polls until the condition holds and no read is under way, so none can change the page under the
/// next step. The sidebar's reads run on their own threads.
fn wait(live: &mut Live, done: impl Fn(&State) -> bool) {
    wait_while(live, true, done);
}

/// [`wait`] for a test that holds an answer back: reads may still be under way.
fn wait_held(live: &mut Live, done: impl Fn(&State) -> bool) {
    wait_while(live, false, done);
}

fn wait_while(live: &mut Live, all: bool, done: impl Fn(&State) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let quiet = crate::load::quiet();
        live.poll();
        live.work();
        if (!all || (quiet && crate::load::quiet())) && done(&live.rt.state) {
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

/// Escape in the box.
fn escape(live: &mut Live) {
    live.rt.key(KeyEvent {
        key: rune::Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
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
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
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
    // It is the address, so the fold over it is open.
    assert_eq!(rows(&live), ["row-th"]);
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
    live.write_in("d1");
    // Looking at the editor is not yet writing.
    assert!(!live.rt.state.writing());
    live.focus("document-text");
    live.write(" more");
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
        tell.send((Ok(session), None, true, None)).unwrap();
        live.rt.state.updates = Some(updates);
        live.poll();
    };
    // A new address for the same person keeps what is shown.
    let mut moved = status.clone();
    moved.link.boot = "again".into();
    send(&mut live, moved.clone());
    assert_eq!(rows(&live), ["row-tk-a", "row-tk-b"]);
    moved.user = "other".into();
    live.fail("search_tasks");
    live.fail("search_threads");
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

    // The bell's list lies over the page; the page stays.
    live.click("bell");
    assert!(live.rt.find("notes").is_some());
    assert_eq!(live.rt.state.navigation.destination, Destination::Home);
    live.click("bell");
    assert!(live.rt.find("notes").is_none());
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
            assert_eq!(live.focused().as_deref(), Some("find-query"), "{screen}");
            escape(&mut live);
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
        if work_href.starts_with("/teams/") {
            assert_eq!(current(&live), ["spine-work", "team-link"], "{work_href}");
        } else if !work_href.starts_with("/work/") {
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
    wait(&mut broken, |s| !s.sidebar.as_ref().unwrap().data.loading());
    assert_eq!(address(&broken), "/conversations");
    assert!(rows(&broken).is_empty());
}

#[test]
fn find_overlay_preserves_you_new_conversation_reader_and_focus_mode() {
    let mut live = app();

    // 1. You page survives Find.
    live.click("open-you");
    live.poll();
    assert_eq!(address(&live), "/people/me");
    live.click("open-find");
    assert!(live.rt.state.find.active);
    escape(&mut live);
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.on_your_page());
    assert_eq!(address(&live), "/people/me");
    live.click("open-find");
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.on_your_page());

    // 2. /conversations/new keeps its unsent search text across Find.
    live.click("spine-conversations");
    live.click("new-conversation");
    live.focus("message-draft");
    live.rt.paste("Maya");
    live.rt.frame(1.);
    assert!(live.shows("Maya"));
    live.click("open-find");
    assert!(live.rt.state.find.active);
    escape(&mut live);
    assert!(!live.rt.state.find.active);
    assert!(live.rt.state.on_new_page());
    assert_eq!(live.rt.state.composer.draft_text(), "Maya");
    assert_eq!(address(&live), "/conversations/new");

    // 3. A conversation keeps its open thread and unsent composer draft across Find.
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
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
        // What was written last time is read from disk when the conversation opens.
        s.composer = Default::default();
    });
    live.click("row-th-ask");
    live.rt.update(|s, _| s.open_composer("th-ask"));
    live.rt.frame(1.);
    live.click("open-find");
    assert!(live.rt.state.find.active);
    escape(&mut live);
    assert!(!live.rt.state.find.active);
    assert_eq!(live.rt.state.reader.thread_id(), Some("th-ask"));
    assert_eq!(live.rt.state.composer.draft_text(), "unsent reply");

    // 4. Focus mode and Knowledge draft survive Find, You, and Bell.
    live.click("spine-knowledge");
    live.write_in("d1");
    live.focus("document-text");
    live.write(" unsent-doc-text");
    live.poll();
    assert!(live.rt.state.writing());
    live.click("open-find");
    assert!(live.rt.state.find.active);
    assert!(
        live.rt.state.writing(),
        "focus mode stays active under Find"
    );
    escape(&mut live);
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
    live.write_in("d1");
    live.focus("document-text");
    live.write("keep-this-line");
    live.rt.frame(1.);
    assert!(live.shown().iter().any(|t| t.contains("keep-this-line")));
    live.rt.update(|s, tx| assert!(keys(s, &ctrl_k, tx)));
    live.poll();
    assert!(live.rt.state.find.active);
    escape(&mut live);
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
        tell.send((next, None, true, None)).unwrap();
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
    live.fail("search_threads");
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

/// Puts a recorder between the app and its server: what was sent, each as "action body", in
/// the order it arrived. Call before the first read.
fn record(live: &mut Live) -> Arc<Mutex<Vec<String>>> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let link = &mut live.rt.state.status.as_mut().unwrap().link;
    let Endpoint::Local(server) = std::mem::replace(&mut link.endpoint, Endpoint::Local(port))
    else {
        panic!("the test server is local")
    };
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = sent.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let log = log.clone();
            thread::spawn(move || {
                let mut stream = stream.unwrap();
                let request = read_http(&mut stream);
                let (head, body) = request.split_once("\r\n\r\n").unwrap();
                let path = head.split(' ').nth(1).unwrap();
                let name = path.rsplit('/').next().unwrap();
                log.lock().unwrap().push(format!("{name} {body}"));
                let mut on = TcpStream::connect(("127.0.0.1", server)).unwrap();
                on.write_all(request.as_bytes()).unwrap();
                std::io::copy(&mut on, &mut stream).unwrap();
            });
        }
    });
    sent
}

fn writes(sent: &Mutex<Vec<String>>) -> Vec<String> {
    let sent = sent.lock().unwrap();
    sent.iter()
        .filter(|s| s.starts_with("adjust_") || s.starts_with("edit_"))
        .cloned()
        .collect()
}

/// What was sent, parsed, so the order of the fields says nothing.
fn parsed(line: &str) -> (String, serde_json::Value) {
    let (name, body) = line.split_once(' ').unwrap();
    (name.to_owned(), crate::local::json(body).unwrap())
}

fn call(name: &str, body: &str) -> (String, serde_json::Value) {
    (name.to_owned(), crate::local::json(body).unwrap())
}

fn sent_writes(sent: &Mutex<Vec<String>>) -> Vec<(String, serde_json::Value)> {
    writes(sent).iter().map(|line| parsed(line)).collect()
}

const UNREAD_REPLY: &str = r#"{"user":{"id":"u","name":"Finn Olsen"},"inbox":[{"id":"n2","readAt":null,"change":{"object":"thread","objectId":"th-new","kind":"message","actor":"m","at":"2030-01-07T09:57:00Z"}}]}"#;

/// The app at its conversations with every send recorded.
fn recorded(threads: &str, me: &str) -> (Live, Arc<Mutex<Vec<String>>>) {
    let mut live = Live::new();
    let sent = record(&mut live);
    live.answer("open_user", me);
    live.answer(
        "search_users",
        r#"[{"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"}]},{"id":"m","name":"Maya Lin"}]"#,
    );
    live.answer("search_threads", threads);
    live.answer("search_tasks", TASKS);
    live.answer("search_documents", DOCS);
    live.answer("adjust_thread", "{}");
    live.answer("edit_user", "{}");
    live.rt.update(|s, _| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
    });
    wait(&mut live, |s| {
        let data = &s.sidebar.as_ref().unwrap().data;
        !data.loading()
            && data.threads().is_some()
            && data.tasks().is_some()
            && data.docs().is_some()
            && !data.you().is_empty()
            && !data.teams().is_empty()
    });
    live.rt.frame(1.);
    sent.lock().unwrap().clear();
    (live, sent)
}

/// Works until what was sent has all arrived: `done` looks at it.
fn until(live: &mut Live, sent: &Mutex<Vec<String>>, done: impl Fn(&[String]) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        live.poll();
        live.work();
        if done(&sent.lock().unwrap()) {
            break;
        }
        assert!(Instant::now() < until, "never sent: {sent:?}");
        thread::sleep(Duration::from_millis(5));
    }
    live.poll();
}

fn at(sent: &[String], action: &str) -> Option<usize> {
    sent.iter().position(|s| s.starts_with(action))
}

/// Points at a row, then presses its button.
fn press_act(live: &mut Live, id: &str) {
    let (x, y) = live.rt.find(&format!("row-{id}")).expect(id);
    live.rt.pointer_move(x, y);
    live.rt.frame(1.);
    live.click(&format!("act-{id}"));
}

#[test]
fn archive_resolves_then_reads_what_you_were_told_and_the_lists_again() {
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    // Only what can be archived has the button: not what still waits on you.
    assert!(live.rt.find("act-th-new").is_some() && live.rt.find("act-th-old").is_some());
    assert!(live.rt.find("act-th-ask").is_none() && live.rt.find("act-th-gone").is_none());
    let was = address(&live);
    live.answer(
        "search_threads",
        &demo_threads().replace(
            r#""id":"th-new","#,
            r#""id":"th-new","resolvedAt":"2030-01-07T10:00:00Z","#,
        ),
    );
    // Read by the time the person is asked for again.
    live.answer(
        "open_user",
        &UNREAD_REPLY.replace("null", r#""2030-01-07T10:00:00Z""#),
    );
    press_act(&mut live, "th-new");
    assert_eq!(address(&live), was, "the button never opens the row");
    assert_eq!(sidebar(&live).writes.len(), 1);
    until(&mut live, &sent, |sent| {
        at(sent, "open_user").is_some() && at(sent, "search_threads").is_some()
    });
    let log = sent.lock().unwrap().clone();
    assert_eq!(
        sent_writes(&sent),
        [
            call("adjust_thread", r#"{"id":"th-new","resolved":true}"#),
            call("edit_user", r#"{"id":"u","inbox":{"read":["n2"]}}"#),
        ]
    );
    let first = at(&log, "adjust_thread").unwrap();
    assert!(first < at(&log, "search_threads").unwrap(), "{log:?}");
    assert!(at(&log, "edit_user") < at(&log, "open_user"), "{log:?}");
    wait(&mut live, |s| !rows_of(s).iter().any(|id| id == "th-new"));
    assert!(live.shows("Archived"), "{:?}", live.shown());
    assert_eq!(address(&live), was);
}

#[test]
fn an_archive_the_server_refuses_reads_the_list_again_and_nothing_else() {
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    live.fail("adjust_thread");
    press_act(&mut live, "th-new");
    until(&mut live, &sent, |sent| {
        at(sent, "search_threads").is_some()
    });
    wait(&mut live, |s| {
        let sb = s.sidebar.as_ref().unwrap();
        sb.writes.is_empty() && !sb.data.loading()
    });
    assert_eq!(
        sent_writes(&sent),
        [call("adjust_thread", r#"{"id":"th-new","resolved":true}"#)]
    );
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
}

#[test]
fn the_keyboard_reaches_a_rows_button_after_the_row() {
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    let was = address(&live);
    live.focus("row-th-new");
    live.rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    assert_eq!(live.focused().as_deref(), Some("act-th-new"));
    // A read that lands meanwhile leaves the keyboard where it is.
    live.rt.update(|s, _| s.changed("conversations"));
    until(&mut live, &sent, |sent| {
        at(sent, "search_threads").is_some()
    });
    assert_eq!(live.focused().as_deref(), Some("act-th-new"));
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    until(&mut live, &sent, |sent| at(sent, "adjust_thread").is_some());
    assert_eq!(address(&live), was);
}

/// `count` archived conversations, the newest first, under one open one.
fn archived(count: usize) -> String {
    let mut all = vec![thread_row("th-open", "Open one", "09:59", "")];
    all.extend((0..count).map(|n| {
        let id = format!("th-{n:02}");
        let more = r#","resolvedAt":"2030-01-07T07:30:00Z""#;
        thread_row(&id, &id, &format!("07:{:02}", 59 - n % 60), more)
    }));
    threads(&all)
}

fn fold(live: &Live) -> Fold {
    sidebar(live).folds[Spine::Conversations as usize]
}

fn sidebar(live: &Live) -> &Sidebar {
    live.rt.state.sidebar.as_ref().unwrap()
}

/// The ids of the Inbox's open rows.
fn rows_of(s: &State) -> Vec<String> {
    let list = s
        .sidebar
        .as_ref()
        .unwrap()
        .list(Spine::Conversations)
        .unwrap();
    list.inbox
        .iter()
        .map(|&n| list.items[n].id.clone())
        .collect()
}

/// Scrolls the list to its end.
fn to_the_end(live: &mut Live) {
    let (x, y) = live.rt.find("nav-list").unwrap();
    live.rt.wheel(x, y, -100_000.);
    live.rt.frame(1.);
    live.rt.frame(1.);
}

#[test]
fn archived_folds_away_with_its_count_and_grows_by_twenty() {
    let mut live = app_with(&archived(45), TASKS);
    assert_eq!(label(&live, "archived-fold"), "Archived 45");
    assert_eq!(rows(&live), ["row-th-open"]);
    live.click("archived-fold");
    assert_eq!(
        fold(&live),
        Fold {
            open: true,
            limit: 20
        }
    );
    to_the_end(&mut live);
    assert_eq!(label(&live, "archived-more"), "Show more (25 left)");
    assert!(rows(&live).contains(&"row-th-19".into()));
    assert!(!rows(&live).contains(&"row-th-20".into()));
    live.click("archived-more");
    to_the_end(&mut live);
    assert_eq!(label(&live, "archived-more"), "Show more (5 left)");
    live.click("archived-more");
    to_the_end(&mut live);
    assert!(live.rt.find("archived-more").is_none());
    assert!(rows(&live).contains(&"row-th-44".into()));

    // It stays as you left it while the app runs.
    live.click("spine-work");
    live.click("spine-conversations");
    assert_eq!(
        fold(&live),
        Fold {
            open: true,
            limit: 60
        }
    );
    live.rt.update(|s, _| {
        s.sidebar.as_mut().unwrap().folds[0].open = false;
    });
    live.poll();
    assert_eq!(rows(&live), ["row-th-open"]);
}

#[test]
fn opening_an_archived_conversation_unfolds_far_enough_once() {
    let mut live = app_with(&archived(45), TASKS);
    live.rt.update(|s, tx| s.follow("/conversations/th-23", tx));
    live.poll();
    assert_eq!(
        fold(&live),
        Fold {
            open: true,
            limit: 40
        }
    );
    // Closed by you, it stays closed for as long as you stay.
    live.click("archived-fold");
    live.poll();
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| !s.sidebar.as_ref().unwrap().data.loading());
    assert!(!fold(&live).open);
    // Another page of the fold opens it again, and never shortens it.
    live.rt.update(|s, tx| s.follow("/conversations/th-02", tx));
    live.poll();
    assert_eq!(
        fold(&live),
        Fold {
            open: true,
            limit: 40
        }
    );
    // An open one asks for nothing.
    live.click("archived-fold");
    live.rt
        .update(|s, tx| s.follow("/conversations/th-open", tx));
    live.poll();
    assert!(!fold(&live).open);
}

/// Three pinned, in this order, and two others.
fn pinned_threads() -> String {
    threads(&[
        thread_row("p0", "First", "09:00", r#","pinned":true,"position":0"#),
        thread_row("p1", "Second", "09:00", r#","pinned":true,"position":1"#),
        thread_row("p2", "Third", "09:00", r#","pinned":true,"position":2"#),
        thread_row("r0", "Recent", "09:30", ""),
        thread_row("r1", "Older", "08:00", ""),
    ])
}

/// The app at My order.
fn ordered(threads: &str) -> (Live, Arc<Mutex<Vec<String>>>) {
    let (mut live, sent) = recorded(threads, UNREAD_REPLY);
    live.click("view-conversations-other");
    live.poll();
    (live, sent)
}

fn centre(live: &Live, key: &str) -> (f32, f32) {
    live.rt.find(key).expect(key)
}

/// Presses on a row and moves to a point, without letting go.
fn drag(live: &mut Live, from: &str, x: f32, y: f32) {
    let (fx, fy) = centre(live, from);
    live.rt.pointer_move(fx, fy);
    live.rt.pointer_down(fx, fy);
    live.rt.pointer_move(fx, fy + 12.);
    live.rt.frame(1.);
    live.rt.pointer_move(x, y);
    live.rt.frame(1.);
    live.poll();
}

fn release(live: &mut Live, x: f32, y: f32) {
    live.rt.pointer_up(x, y);
    live.rt.frame(1.);
    live.poll();
}

/// The row the line is drawn over.
fn over(live: &Live) -> Option<String> {
    let drag = sidebar(live).drag.as_ref()?;
    drag.over.clone().filter(|over| *over != drag.id)
}

#[test]
fn my_order_shows_pinned_over_the_rest() {
    let (live, _) = ordered(&pinned_threads());
    assert!(live.shows("Pinned"));
    assert_eq!(
        rows(&live),
        ["row-p0", "row-p1", "row-p2", "row-r0", "row-r1"]
    );
    assert!(live.rt.find("archived-fold").is_none());
    assert!(live.rt.find("act-p0").is_none() && live.rt.find("act-r0").is_none());
    let (live, _) = ordered(&threads(&[thread_row("r0", "Recent", "09:30", "")]));
    assert!(!live.shows("Pinned"));
}

/// Whether the 2pt drop line sits after `row_key` in tree/paint order along its top edge.
fn drop_line_painted_above(live: &Live, row_key: &str) -> bool {
    let elements: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .collect();
    let (row_i, row_el) = elements
        .iter()
        .enumerate()
        .find(|(_, e)| e.key.as_deref() == Some(row_key))
        .unwrap_or_else(|| panic!("no {row_key}"));
    let wrap = row_el.path.rsplit_once('/').map_or("", |(p, _)| p);
    elements.iter().enumerate().any(|(i, e)| {
        i > row_i
            && e.path.rsplit_once('/').map_or("", |(p, _)| p) == wrap
            && (e.rect[0] - row_el.rect[0]).abs() < 0.5
            && (e.rect[1] - row_el.rect[1]).abs() < 0.5
            && (e.rect[2] - row_el.rect[2]).abs() < 0.5
            && (e.rect[3] - 2.0).abs() < 0.1
    })
}

#[test]
fn a_row_dragged_onto_a_pinned_one_takes_its_place() {
    let (mut live, sent) = ordered(&pinned_threads());
    let was = address(&live);
    let (x, y) = centre(&live, "row-p0");
    drag(&mut live, "row-p2", x, y);
    assert_eq!(over(&live).as_deref(), Some("p0"));
    assert!(
        drop_line_painted_above(&live, "row-p0"),
        "drop line must paint above the target row"
    );
    // The line stays where it was while the pointer is over what takes no drop.
    let (ox, oy) = centre(&live, "row-r1");
    live.rt.pointer_move(ox, oy);
    live.rt.frame(1.);
    assert_eq!(over(&live).as_deref(), Some("p0"));
    assert!(drop_line_painted_above(&live, "row-p0"));
    live.rt.pointer_move(x, y);
    live.rt.frame(1.);
    release(&mut live, x, y);
    assert!(sidebar(&live).drag.is_none());
    assert!(!drop_line_painted_above(&live, "row-p0"));
    assert_eq!(address(&live), was, "a drag opens nothing");
    until(&mut live, &sent, |sent| {
        at(sent, "search_threads").is_some()
    });
    assert_eq!(
        sent_writes(&sent),
        [
            call("adjust_thread", r#"{"id":"p2","position":0}"#),
            call("adjust_thread", r#"{"id":"p0","position":1}"#),
            call("adjust_thread", r#"{"id":"p1","position":2}"#),
        ]
    );
    let log = sent.lock().unwrap().clone();
    let last = log.iter().rposition(|s| s.starts_with("adjust_thread"));
    assert!(last < at(&log, "search_threads"), "{log:?}");
}

#[test]
fn a_drag_that_ends_elsewhere_changes_nothing() {
    let (mut live, sent) = ordered(&pinned_threads());
    // Onto itself.
    let (x, y) = centre(&live, "row-p1");
    drag(&mut live, "row-p1", x, y + 2.);
    assert_eq!(over(&live), None);
    release(&mut live, x, y);
    // Onto a row that is not pinned, and outside the sidebar.
    for (x, y) in [centre(&live, "row-r1"), (700., 400.)] {
        drag(&mut live, "row-p1", x, y);
        release(&mut live, x, y);
        assert!(sidebar(&live).drag.is_none());
    }
    // Given up with Escape.
    let (x, y) = centre(&live, "row-p0");
    drag(&mut live, "row-p2", x, y);
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    live.poll();
    assert!(sidebar(&live).drag.is_none());
    release(&mut live, x, y);
    // A row that is not pinned cannot be picked up.
    drag(&mut live, "row-r0", x, y);
    assert!(sidebar(&live).drag.is_none());
    release(&mut live, x, y);
    assert_eq!(writes(&sent), Vec::<String>::new());
}

#[test]
fn a_drag_keeps_on_while_the_list_changes_under_it() {
    let (mut live, sent) = ordered(&pinned_threads());
    let (x, y) = centre(&live, "row-p0");
    drag(&mut live, "row-p2", x, y);
    let changed = pinned_threads()
        .replace("Third", "Third, renamed")
        .replace(r#""position":1"#, r#""position":5"#);
    live.answer("search_threads", &changed);
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        let threads = s.sidebar.as_ref().unwrap().data.threads().unwrap();
        threads.iter().any(|t| t.title == "Third, renamed")
    });
    assert_eq!(rows(&live)[..3], ["row-p0", "row-p2", "row-p1"]);
    let (x, y) = centre(&live, "row-p0");
    live.rt.pointer_move(x, y);
    live.rt.frame(1.);
    sent.lock().unwrap().clear();
    release(&mut live, x, y);
    until(&mut live, &sent, |sent| {
        at(sent, "search_threads").is_some()
    });
    // Worked out from the list as it is at the drop: p0 at 0, p2 at 2, p1 at 5.
    assert_eq!(
        sent_writes(&sent),
        [
            call("adjust_thread", r#"{"id":"p2","position":0}"#),
            call("adjust_thread", r#"{"id":"p0","position":2}"#),
        ]
    );
}

/// `count` pinned conversations.
fn many_pinned(count: usize) -> String {
    let all: Vec<_> = (0..count)
        .map(|n| {
            let more = format!(r#","pinned":true,"position":{n}"#);
            thread_row(&format!("p{n:04}"), "Pinned one", "09:00", &more)
        })
        .collect();
    threads(&all)
}

#[test]
fn dragging_at_the_edge_scrolls_the_list() {
    let (mut live, _) = ordered(&many_pinned(2000));
    assert_eq!(rows(&live)[0], "row-p0000");
    let (x, _) = centre(&live, "row-p0000");
    let list = live.rt.elements().into_iter();
    let [_, top, _, height] = list
        .filter(|e| e.key.as_deref() == Some("nav-list"))
        .map(|e| e.rect)
        .next()
        .unwrap();
    drag(&mut live, "row-p0001", x, top + height - 4.);
    for _ in 0..60 {
        live.rt.frame(0.05);
    }
    assert!(
        !rows(&live).contains(&"row-p0000".into()),
        "{:?}",
        rows(&live)
    );
    // The row picked up is gone from view, and the drag goes on.
    assert!(sidebar(&live).drag.is_some());
    assert!(over(&live).is_some());
}

#[test]
fn thousands_of_rows_build_only_those_in_view() {
    let (mut live, _) = ordered(&many_pinned(2000));
    assert!(rows(&live).len() < 100, "{}", rows(&live).len());
    to_the_end(&mut live);
    assert!(rows(&live).len() < 100);

    let mut live = app_with(&archived(2000), TASKS);
    live.rt.update(|s, _| {
        let fold = &mut s.sidebar.as_mut().unwrap().folds[0];
        *fold = Fold {
            open: true,
            limit: 2000,
        };
    });
    live.poll();
    assert!(rows(&live).len() < 100, "{}", rows(&live).len());
}

#[test]
fn while_you_write_the_held_rows_are_archived_and_folded() {
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    live.click("spine-knowledge");
    live.write_in("d1");
    live.focus("document-text");
    live.write(" more");
    live.poll();
    live.click("spine-conversations");
    let moved = demo_threads().replace(
        r#""id":"th-new","#,
        r#""id":"th-new","resolvedAt":"2030-01-07T10:00:00Z","#,
    );
    live.answer("search_threads", &moved);
    press_act(&mut live, "th-new");
    until(&mut live, &sent, |sent| {
        at(sent, "open_user").is_some() && at(sent, "search_threads").is_some()
    });
    wait(&mut live, |s| {
        let threads = s.sidebar.as_ref().unwrap().data.threads().unwrap();
        threads.iter().any(|t| t.id == "th-new" && t.resolved)
    });
    // Sent, but the list you write beside holds still, with its one archived.
    let listed = writes(&sent);
    let not_the_document = listed.iter().filter(|w| !w.starts_with("edit_document "));
    assert_eq!(not_the_document.count(), 2);
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
    assert_eq!(label(&live, "archived-fold"), "Archived 1");
    live.click("archived-fold");
    assert!(rows(&live).contains(&"row-th-gone".into()));
}

#[test]
fn archiving_open_row_keeps_it_open_captures_unread_before_write_and_handles_repeat_and_offline() {
    // 1. Archiving the currently open conversation keeps its address and unfolds Archived,
    //    and marks only unread notifications known before the write.
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    live.click("row-th-new");
    assert_eq!(address(&live), "/conversations/th-new");
    assert!(!fold(&live).open);
    // Opening it reads what you were told about it.
    until(&mut live, &sent, |s| at(s, "edit_user").is_some());
    sent.lock().unwrap().clear();
    live.answer(
        "search_threads",
        &demo_threads().replace(
            r#""id":"th-new","#,
            r#""id":"th-new","resolvedAt":"2030-01-07T10:00:00Z","#,
        ),
    );
    // A second unread notification lands in inbox before adjust_thread completes.
    press_act(&mut live, "th-new");
    live.answer(
        "open_user",
        r#"{"user":{"id":"u","name":"Finn Olsen"},"inbox":[{"id":"n2","readAt":null,"change":{"object":"thread","objectId":"th-new","kind":"message","actor":"m","at":"2030-01-07T09:57:00Z"}},{"id":"n3","readAt":null,"change":{"object":"thread","objectId":"th-new","kind":"message","actor":"m","at":"2030-01-07T09:59:00Z"}}]}"#,
    );
    live.rt.update(|s, _| s.changed("user:u"));
    // Second press while first is under way queues safely.
    press_act(&mut live, "th-new");
    assert_eq!(sidebar(&live).writes.len(), 2);
    let edits = |s: &[String]| s.iter().filter(|l| l.starts_with("edit_user")).count();
    until(&mut live, &sent, |s| {
        s.iter().filter(|l| l.starts_with("adjust_thread")).count() >= 2 && edits(s) >= 3
    });
    // Each archive marks only what was known before its write; the open page reads the new one.
    let mut marked: Vec<_> = sent_writes(&sent)
        .into_iter()
        .filter(|(name, _)| name == "edit_user")
        .map(|(_, body)| body.to_string())
        .collect();
    marked.sort_by_key(String::len);
    let read = |ids: &str| {
        call(
            "edit_user",
            &format!(r#"{{"id":"u","inbox":{{"read":{ids}}}}}"#),
        )
        .1
        .to_string()
    };
    assert_eq!(
        marked,
        [read(r#"["n2"]"#), read(r#"["n2"]"#), read(r#"["n2","n3"]"#)]
    );
    // Once notifications are read, th-new enters Archived and unfolds while staying open.
    live.answer(
        "open_user",
        &UNREAD_REPLY.replace("null", r#""2030-01-07T10:00:00Z""#),
    );
    live.rt.update(|s, _| s.changed("user:u"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().folds[Spine::Conversations as usize].open
    });
    assert_eq!(address(&live), "/conversations/th-new");
    assert!(rows(&live).contains(&"row-th-new".into()));

    // 2. Archiving with no connection stays unreported and keeps the list.
    let (mut live, _) = recorded(&demo_threads(), UNREAD_REPLY);
    live.rt.state.status.as_mut().unwrap().link.endpoint = Endpoint::Local(1);
    press_act(&mut live, "th-old");
    wait(&mut live, |s| s.sidebar.as_ref().unwrap().writes.is_empty());
    assert!(!live.rt.state.lost);
    assert_eq!(rows(&live), ["row-th-ask", "row-th-new", "row-th-old"]);
}

#[test]
fn unfold_handles_late_lists_rows_arriving_above_and_view_switch_scroll() {
    // 1. Navigating to an archived address before the list arrives unfolds once it lands.
    let mut live = Live::new();
    live.answer("open_user", UNREAD_REPLY);
    live.answer(
        "search_users",
        r#"[{"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"}]},{"id":"m","name":"Maya Lin"}]"#,
    );
    live.answer("search_tasks", TASKS);
    live.answer("search_documents", DOCS);
    live.rt.update(|s, tx| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
        s.follow("/conversations/th-23", tx);
    });
    live.poll();
    assert!(!fold(&live).open);
    live.answer("search_threads", &archived(45));
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().folds[Spine::Conversations as usize].open
    });
    assert_eq!(
        fold(&live),
        Fold {
            open: true,
            limit: 40
        }
    );

    // 2. Closing the fold, then a new archived row arriving above th-23 (shifting archivedIndex),
    //    re-opens the fold just as React's useEffect([picked, spine, archivedIndex]) does.
    live.click("archived-fold");
    live.poll();
    assert!(!fold(&live).open);
    let mut more = vec![
        thread_row("th-open", "Open one", "09:59", ""),
        thread_row(
            "th-top-arch",
            "Newer archived",
            "09:50",
            r#","resolvedAt":"2030-01-07T09:50:00Z""#,
        ),
    ];
    for n in 0..45 {
        more.push(thread_row(
            &format!("th-{n:02}"),
            &format!("th-{n:02}"),
            &format!("07:{:02}", 59 - n % 60),
            r#","resolvedAt":"2030-01-07T07:30:00Z""#,
        ));
    }
    live.answer("search_threads", &threads(&more));
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().folds[Spine::Conversations as usize].open
    });

    // 3. Switching Inbox -> My order -> Inbox keeps fold.open and stays at top of nav-list
    //    (does not anchor-scroll past Pinned when the first Inbox row moves down in My order).
    let mut many = vec![
        thread_row("p0", "Pinned 0", "08:00", r#","pinned":true,"position":0"#),
        thread_row("p1", "Pinned 1", "08:01", r#","pinned":true,"position":1"#),
        thread_row("p2", "Pinned 2", "08:02", r#","pinned":true,"position":2"#),
        thread_row("ask", "Needs you", "09:00", r#","need":"input""#),
    ];
    for n in 0..40 {
        many.push(thread_row(
            &format!("r{n:02}"),
            &format!("Rest {n}"),
            &format!("08:{:02}", 59 - n),
            r#","resolvedAt":"2030-01-07T07:00:00Z""#,
        ));
    }
    let mut live = app_with(&threads(&many), TASKS);
    live.click("archived-fold");
    assert!(fold(&live).open);
    live.click("view-conversations-other");
    live.poll();
    let nav_top = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("nav-list"))
        .unwrap()
        .rect[1];
    let p0_top = live
        .rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("row-p0"))
        .unwrap()
        .rect[1];
    assert!(
        p0_top >= nav_top,
        "Pinned row must stay visible at top of nav-list (p0={p0_top}, nav={nav_top})"
    );
    live.click("view-conversations-inbox");
    assert!(fold(&live).open);
}

#[test]
fn drag_down_equal_positions_press_removed_row_and_workspace_restart() {
    // 1. Plain press and 2px movement on a draggable row still open it.
    let (mut live, sent) = ordered(&pinned_threads());
    let (x, y) = centre(&live, "row-p1");
    live.rt.pointer_move(x, y);
    live.rt.pointer_down(x, y);
    live.rt.pointer_up(x, y);
    live.rt.frame(1.);
    live.poll();
    assert_eq!(address(&live), "/conversations/p1");
    let (x, y) = centre(&live, "row-p2");
    live.rt.pointer_move(x, y);
    live.rt.pointer_down(x, y);
    live.rt.pointer_move(x + 2., y + 2.);
    live.rt.frame(1.);
    live.rt.pointer_up(x + 2., y + 2.);
    live.rt.frame(1.);
    live.poll();
    assert_eq!(address(&live), "/conversations/p2");
    assert!(writes(&sent).is_empty());

    // 2. Dragging DOWN (p0 onto p2) puts p0 in slot 2.
    let (x, y) = centre(&live, "row-p2");
    drag(&mut live, "row-p0", x, y);
    assert_eq!(over(&live).as_deref(), Some("p2"));
    release(&mut live, x, y);
    until(&mut live, &sent, |s| at(s, "search_threads").is_some());
    assert_eq!(
        sent_writes(&sent),
        [
            call("adjust_thread", r#"{"id":"p1","position":0}"#),
            call("adjust_thread", r#"{"id":"p2","position":1}"#),
            call("adjust_thread", r#"{"id":"p0","position":2}"#),
        ]
    );

    // 3. Equal and missing positions sort newest-first and break ties cleanly on drop.
    let tied = threads(&[
        thread_row("a", "Older missing", "08:00", r#","pinned":true"#),
        thread_row("b", "Newer zero", "09:30", r#","pinned":true,"position":0"#),
        thread_row("c", "Mid zero", "09:00", r#","pinned":true,"position":0"#),
    ]);
    let (mut live, sent) = ordered(&tied);
    assert_eq!(rows(&live), ["row-b", "row-c", "row-a"]);
    let (x, y) = centre(&live, "row-b");
    drag(&mut live, "row-a", x, y);
    release(&mut live, x, y);
    until(&mut live, &sent, |s| at(s, "search_threads").is_some());
    assert_eq!(
        sent_writes(&sent),
        [
            call("adjust_thread", r#"{"id":"b","position":1}"#),
            call("adjust_thread", r#"{"id":"c","position":2}"#),
        ]
    );

    // 4. Dragged row deleted or unpinned mid-drag ends safely with 0 writes and reloads.
    let (mut live, sent) = ordered(&pinned_threads());
    let (x, y) = centre(&live, "row-p0");
    drag(&mut live, "row-p2", x, y);
    let unpinned = pinned_threads().replace(
        r#""id":"p2","computedTitle":"Third","lastActiveAt":"2030-01-07T09:00:00Z","lastSenderId":"m","lastMessagePreview":"hello","pinned":true,"position":2"#,
        r#""id":"p2","computedTitle":"Third","lastActiveAt":"2030-01-07T09:00:00Z","lastSenderId":"m","lastMessagePreview":"hello""#,
    );
    live.answer("search_threads", &unpinned);
    live.rt.update(|s, _| s.changed("conversations"));
    wait(&mut live, |s| {
        s.sidebar
            .as_ref()
            .unwrap()
            .list(Spine::Conversations)
            .unwrap()
            .movable
            == 2
    });
    sent.lock().unwrap().clear();
    let (x, y) = centre(&live, "row-p0");
    release(&mut live, x, y);
    assert!(sidebar(&live).drag.is_none());
    until(&mut live, &sent, |s| at(s, "search_threads").is_some());
    assert!(writes(&sent).is_empty());

    // 5. Workspace restart (new boot) and workspace switch during a drag end safely.
    let (mut live, _) = ordered(&pinned_threads());
    let (x, y) = centre(&live, "row-p0");
    drag(&mut live, "row-p2", x, y);
    let mut restarted = live.rt.state.status.clone().unwrap();
    restarted.link.boot = "boot-2".into();
    let (tell, updates) = mpsc::channel();
    tell.send((Ok(restarted.clone()), None, true, None))
        .unwrap();
    live.rt.state.updates = Some(updates);
    live.poll();
    assert!(sidebar(&live).drag.is_some());
    restarted.link.workspace = "ws-2".into();
    let (tell, updates) = mpsc::channel();
    tell.send((Ok(restarted), None, true, None)).unwrap();
    live.rt.state.updates = Some(updates);
    live.poll();
    release(&mut live, x, y);
    assert!(sidebar(&live).drag.is_none());
}

#[test]
fn tabbing_back_from_you_reaches_the_last_row() {
    let (mut live, _) = ordered(&many_pinned(60));
    let back = || KeyEvent {
        key: Key::Tab,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    for _ in 0..40 {
        live.rt.key(back());
        live.rt.frame(1.);
        if live.focused().as_deref() == Some("open-you") {
            break;
        }
    }
    assert_eq!(live.focused().as_deref(), Some("open-you"));
    live.rt.key(back());
    live.rt.frame(1.);
    assert_eq!(live.focused().as_deref(), Some("row-p0059"));
}

#[test]
fn keyboard_tabs_through_rows_actions_fold_more_and_past_mounted_rows() {
    let mut live = app_with(&archived(25), TASKS);
    live.focus("view-conversations-inbox");
    let tab = || KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    for expected in [
        "view-conversations-other",
        "row-th-open",
        "act-th-open",
        "archived-fold",
    ] {
        live.rt.key(tab());
        live.rt.frame(1.);
        assert_eq!(live.focused().as_deref(), Some(expected));
    }
    // Opening the fold with Enter keeps focus on archived-fold, and Tab enters folded rows.
    live.rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    assert!(fold(&live).open);
    assert_eq!(live.focused().as_deref(), Some("archived-fold"));
    live.rt.key(tab());
    live.rt.frame(1.);
    assert_eq!(live.focused().as_deref(), Some("row-th-00"));
    for _ in 0..20 {
        live.rt.key(tab());
        live.rt.frame(1.);
    }
    assert_eq!(live.focused().as_deref(), Some("archived-more"));
    live.rt.key(tab());
    live.rt.frame(1.);
    assert_eq!(live.focused().as_deref(), Some("open-you"));

    // In a 2000-row virtual list, Tab steps past the initially mounted window without jumping out.
    let (mut live, _) = ordered(&many_pinned(2000));
    let initial = rows(&live).len();
    assert!(initial < 80);
    live.focus("row-p0000");
    for n in 1..=80 {
        live.rt.key(tab());
        live.rt.frame(1.);
        assert_eq!(
            live.focused().as_deref(),
            Some(format!("row-p{n:04}").as_str())
        );
    }
}

const TEAM_USERS: &str = r#"[
    {"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"}]},
    {"id":"m","name":"Maya Lin","teams":[{"id":"t2","name":"Support"},{"id":"t3","name":"Design"}]}
]"#;

/// Two teams' work: open, done and archived. Design has none.
const TEAM_TASKS: &str = r#"[
    {"id":"a","teamId":"t1","title":"A","state":"accepted","updatedAt":"2030-01-07T09:00:00Z","position":0},
    {"id":"s","teamId":"t2","title":"S","state":"accepted","updatedAt":"2030-01-07T09:00:00Z","position":1},
    {"id":"b","teamId":"t1","title":"B","state":"done","updatedAt":"2030-01-07T08:00:00Z","position":5},
    {"id":"old","teamId":"t1","title":"Old","state":"done","updatedAt":"2030-01-07T07:00:00Z","archivedAt":"2030-01-07T07:30:00Z"}
]"#;

/// The app showing Work, with two teams' tasks and every send recorded.
fn team_work(tasks: &str) -> (Live, Arc<Mutex<Vec<String>>>) {
    let (mut live, sent) = recorded(&demo_threads(), UNREAD_REPLY);
    live.answer("search_users", TEAM_USERS);
    live.answer("search_tasks", tasks);
    live.answer("edit_task", "{}");
    live.rt.update(|s, _| {
        s.changed("users");
        s.changed("tasks");
    });
    wait(&mut live, |s| {
        let data = &s.sidebar.as_ref().unwrap().data;
        data.teams().len() == 3 && data.tasks().is_some_and(|t| t.len() != 2)
    });
    live.click("spine-work");
    live.poll();
    sent.lock().unwrap().clear();
    (live, sent)
}

fn pick_team(live: &mut Live, key: &str) {
    live.click("team");
    live.click(key);
    live.poll();
}

#[test]
fn the_picker_lists_every_team_with_its_open_tasks_and_narrows_work_to_one() {
    let (mut live, _) = team_work(TEAM_TASKS);
    assert_eq!(label(&live, "team"), "All teams");
    assert!(live.rt.find("team-link").is_none() && live.rt.find("team-all").is_none());
    live.click("team");
    let row = |live: &Live, key: &str| {
        let elements = live.rt.elements();
        let row = elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .expect(key)
            .path
            .clone();
        let mut words: Vec<_> = elements
            .into_iter()
            .filter(|e| !e.exiting && e.path.starts_with(&row))
            .filter_map(|e| Some((e.rect[0], e.text?)))
            .collect();
        words.sort_by(|a, b| a.0.total_cmp(&b.0));
        words.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    // Archived work is not counted, and the current choice is checked.
    assert_eq!(row(&live, "team-all"), ["✓", "All teams", "3 tasks"]);
    assert_eq!(row(&live, "team-t3"), ["Design", "0 tasks"]);
    assert_eq!(row(&live, "team-t1"), ["Product", "2 tasks"]);
    assert_eq!(row(&live, "team-t2"), ["Support", "1 task"]);
    let top = |key| live.rt.find(key).unwrap().1;
    assert!(top("team-all") < top("team-t3") && top("team-t3") < top("team-t1"));
    assert!(current(&live).contains(&"team-all".to_string()));
    assert!(!current(&live).contains(&"team-t1".to_string()));

    live.click("team-t1");
    live.poll();
    assert!(live.rt.find("team-all").is_none(), "a choice closes it");
    assert_eq!(label(&live, "team"), "Product");
    // Counts stay for all open root tasks whatever team is chosen.
    live.click("team");
    assert_eq!(row(&live, "team-all"), ["All teams", "3 tasks"]);
    assert_eq!(row(&live, "team-t3"), ["Design", "0 tasks"]);
    assert_eq!(row(&live, "team-t1"), ["✓", "Product", "2 tasks"]);
    assert_eq!(row(&live, "team-t2"), ["Support", "1 task"]);
    live.click("team");
    assert_eq!(rows(&live), ["row-a", "row-b"]);
    assert_eq!(label(&live, "archived-fold"), "Archived 1");
    live.click("view-work-other");
    live.poll();
    assert_eq!(rows(&live), ["row-a", "row-b", "row-old"]);
    pick_team(&mut live, "team-t2");
    assert_eq!(rows(&live), ["row-s"]);
    pick_team(&mut live, "team-all");
    assert_eq!(rows(&live), ["row-a", "row-s", "row-b", "row-old"]);
    assert!(live.rt.find("team-link").is_none());

    // Subtasks and killed tasks are left out of menu counts.
    let with_extra = TEAM_TASKS.replacen(
        "]",
        r#",{"id":"sub","parentTaskId":"a","teamId":"t1","title":"Sub","state":"accepted","updatedAt":"2030-01-07T09:00:00Z"},
           {"id":"dead","teamId":"t2","title":"Dead","state":"killed","updatedAt":"2030-01-07T09:00:00Z"}]"#,
        1,
    );
    live.answer("search_tasks", &with_extra);
    live.rt.update(|s, _| s.changed("tasks"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.tasks().unwrap().len() == 6
    });
    live.click("team");
    assert_eq!(row(&live, "team-all"), ["✓", "All teams", "3 tasks"]);
    assert_eq!(row(&live, "team-t1"), ["Product", "2 tasks"]);
    assert_eq!(row(&live, "team-t2"), ["Support", "1 task"]);
}

#[test]
fn only_the_button_or_a_row_closes_the_team_menu() {
    let (mut live, _) = team_work(TEAM_TASKS);
    let open = |live: &Live| live.rt.find("team-all").is_some();
    live.click("team");
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    assert!(open(&live), "Escape leaves it open");
    live.rt.pointer_down(600., 800.);
    live.rt.pointer_up(600., 800.);
    live.rt.frame(1.);
    assert!(open(&live), "so does a press elsewhere");
    // It is the sidebar's, so it is still open when you come back to Work.
    live.click("spine-conversations");
    live.click("spine-work");
    live.poll();
    assert!(open(&live));
    live.click("team");
    live.poll();
    assert!(!open(&live));
}

#[test]
fn the_keyboard_opens_the_picker_and_picks_a_team() {
    let (mut live, _) = team_work(TEAM_TASKS);
    let press = |live: &mut Live, key: Key| {
        live.rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        live.rt.frame(1.);
        live.poll();
    };
    live.focus("team");
    press(&mut live, Key::Enter);
    for expected in ["team-all", "team-t3", "team-t1"] {
        press(&mut live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some(expected));
    }
    press(&mut live, Key::Enter);
    assert_eq!(label(&live, "team"), "Product");
    live.focus("team");
    press(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("team-link"));
    press(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("view-work-inbox"));
}

#[test]
fn the_team_link_goes_to_its_page_and_a_team_page_picks_the_team() {
    let (mut live, _) = team_work(TEAM_TASKS);
    pick_team(&mut live, "team-t1");
    live.click("team-link");
    live.poll();
    assert_eq!(address(&live), "/teams/Product");
    assert_eq!(current(&live), ["spine-work", "team-link"]);
    // Choosing All teams (or another team) while still on the page stays.
    pick_team(&mut live, "team-all");
    live.poll();
    assert_eq!(label(&live, "team"), "All teams");
    assert_eq!(current(&live), ["spine-work"]);
    // Leaving and returning to the team's page picks it again.
    live.rt.update(|s, tx| s.follow("/work/a", tx));
    live.poll();
    assert_eq!(label(&live, "team"), "All teams");
    live.rt.update(|s, tx| s.follow("/teams/Product", tx));
    live.poll();
    assert_eq!(label(&live, "team"), "Product");
    assert_eq!(current(&live), ["spine-work", "team-link"]);
    live.rt.update(|s, tx| s.follow("/teams/Design", tx));
    live.poll();
    assert_eq!(label(&live, "team"), "Design");
    live.rt.update(|s, tx| s.follow("/work/a", tx));
    live.poll();
    assert_eq!(label(&live, "team"), "Design", "leaving keeps the choice");

    // Reconnecting for the same person keeps the choice; changing workspace or person resets it.
    let status = live.rt.state.status.clone().unwrap();
    let send = |live: &mut Live, next: Result<Session, &'static str>| {
        let (tell, updates) = mpsc::channel();
        tell.send((next, None, true, None)).unwrap();
        live.rt.state.updates = Some(updates);
        live.poll();
    };
    let mut same = status.clone();
    same.link.boot = "boot-2".into();
    send(&mut live, Ok(same));
    assert_eq!(sidebar(&live).team.as_deref(), Some("t3"));
    let mut other_ws = status.clone();
    other_ws.link.workspace = "ws-2".into();
    send(&mut live, Ok(other_ws));
    assert_eq!(sidebar(&live).team, None);

    live.rt.state.sidebar.as_mut().unwrap().team = Some("t1".into());
    let mut other_user = status;
    other_user.user = "other".into();
    send(&mut live, Ok(other_user));
    assert_eq!(sidebar(&live).team, None);

    // Teams loading after arriving on a team's page still picks that team.
    let mut late = Live::new();
    late.answer("open_user", UNREAD_REPLY);
    late.answer("search_threads", &demo_threads());
    late.answer("search_tasks", TEAM_TASKS);
    late.answer("search_documents", DOCS);
    late.rt.update(|s, tx| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
        s.follow("/teams/Product", tx);
    });
    wait(&mut late, |s| !s.awaiting_you());
    assert_eq!(label(&late, "team"), "All teams");
    late.answer("search_users", TEAM_USERS);
    late.rt.update(|s, _| s.changed("users"));
    wait(&mut late, |s| {
        s.sidebar.as_ref().unwrap().team.as_deref() == Some("t1")
    });
    assert_eq!(label(&late, "team"), "Product");
}

#[test]
fn a_team_with_nothing_says_so_and_one_with_only_archived_is_caught_up() {
    const NOTHING: &str =
        "No tasks here yet. Hand something to an agent in a conversation and it shows up here.";
    let (mut live, _) = team_work(TEAM_TASKS);
    pick_team(&mut live, "team-t3");
    assert!(
        rows(&live).is_empty() && live.shows(NOTHING),
        "{:?}",
        live.shown()
    );
    assert!(live.rt.find("archived-fold").is_none());
    live.answer(
        "search_tasks",
        r#"[{"id":"old","teamId":"t1","title":"Old","state":"done","updatedAt":"2030-01-07T07:00:00Z","archivedAt":"2030-01-07T07:30:00Z"}]"#,
    );
    live.rt.update(|s, _| s.changed("tasks"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.tasks().unwrap().len() == 1
    });
    pick_team(&mut live, "team-t1");
    assert!(live.shows("All caught up."));
    live.click("view-work-other");
    live.poll();
    assert_eq!(rows(&live), ["row-old"]);
}

#[test]
fn work_opens_the_chosen_teams_first_task_and_forgets_the_choice_at_the_next_start() {
    let (mut live, _) = team_work(
        r#"[{"id":"old","teamId":"t1","title":"Old","state":"done","updatedAt":"2030-01-07T07:00:00Z","archivedAt":"2030-01-07T07:30:00Z"},
            {"id":"s","teamId":"t2","title":"S","state":"accepted","updatedAt":"2030-01-07T09:00:00Z"},
            {"id":"a","teamId":"t1","title":"A","state":"accepted","updatedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    assert_eq!(address(&live), "/work/s");
    // Choosing a team with a remembered task keeps the remembered task when revisiting /work.
    pick_team(&mut live, "team-t1");
    assert_eq!(address(&live), "/work/s", "choosing does not move you");
    live.click("spine-conversations");
    live.click("spine-work");
    live.poll();
    assert_eq!(address(&live), "/work/s", "remembered task wins over first");

    // With nothing remembered yet, bare /work opens the chosen team's first open task.
    live.click("spine-conversations");
    live.rt.state.sidebar.as_mut().unwrap().last[Spine::Work as usize] = None;
    live.click("spine-work");
    live.poll();
    assert_eq!(address(&live), "/work/a");

    // With an empty team chosen and nothing remembered, bare /work stays on the landing.
    pick_team(&mut live, "team-t3");
    live.rt.state.sidebar.as_mut().unwrap().last[Spine::Work as usize] = None;
    live.rt.update(|s, tx| {
        s.go(Page::Work.into(), tx);
    });
    live.poll();
    assert_eq!(address(&live), "/work");
    assert!(live.shows("Tasks and their progress show up here."));

    let again = Sidebar::new(
        live.rt.state.status.as_ref().unwrap(),
        &live.rt.state.profile,
        Arc::new(|| {}),
    );
    assert_eq!(again.team, None);
}

#[test]
fn archiving_work_marks_nothing_read_and_reads_the_tasks_again() {
    let unread_task = r#"{"user":{"id":"u","name":"Finn Olsen"},"inbox":[{"id":"n-task","readAt":null,"change":{"object":"task","objectId":"b","kind":"changed","actor":"m","at":"2030-01-07T09:57:00Z"}}]}"#;
    for refused in [false, true] {
        let (mut live, sent) = recorded(&demo_threads(), unread_task);
        live.answer("search_users", TEAM_USERS);
        live.answer("search_tasks", TEAM_TASKS);
        live.answer("edit_task", "{}");
        live.rt.update(|s, _| {
            s.changed("users");
            s.changed("tasks");
        });
        wait(&mut live, |s| {
            let data = &s.sidebar.as_ref().unwrap().data;
            data.teams().len() == 3 && data.tasks().is_some_and(|t| t.len() == 4)
        });
        live.click("spine-work");
        live.poll();
        // b is unread (fresh) so it opens first and is archivable; a is not done.
        assert_eq!(address(&live), "/work/b");
        assert!(live.rt.find("act-b").is_some() && live.rt.find("act-a").is_none());
        // Opening it reads it; what follows is about archiving.
        until(&mut live, &sent, |s| at(s, "edit_user").is_some());
        sent.lock().unwrap().clear();

        if refused {
            live.fail("edit_task");
        } else {
            // Task stays in open list until search_tasks returns it archived.
            let archived_b = TEAM_TASKS.replace(
                r#""id":"b","teamId":"t1","title":"B","state":"done","updatedAt":"2030-01-07T08:00:00Z","position":5"#,
                r#""id":"b","teamId":"t1","title":"B","state":"done","updatedAt":"2030-01-07T08:00:00Z","position":5,"archivedAt":"2030-01-07T09:58:00Z""#,
            );
            live.answer("search_tasks", &archived_b);
        }
        press_act(&mut live, "b");
        assert!(rows(&live).contains(&"row-b".into()));
        until(&mut live, &sent, |s| at(s, "search_tasks").is_some());
        wait(&mut live, |s| {
            let tasks = s.sidebar.as_ref().unwrap().data.tasks().unwrap();
            refused || tasks.iter().any(|t| t.id == "b" && t.archived)
        });
        assert_eq!(
            sent_writes(&sent)
                .into_iter()
                .filter(|(name, _)| name != "edit_user")
                .collect::<Vec<_>>(),
            [call("edit_task", r#"{"id":"b","archived":true}"#)]
        );
        let log = sent.lock().unwrap().clone();
        assert!(at(&log, "edit_task") < at(&log, "search_tasks"), "{log:?}");
        assert!(
            !log.iter().any(|l| l.starts_with("edit_user")),
            "archiving a task marks nothing read: {log:?}"
        );
        assert!(!live.rt.state.lost);
        if refused {
            assert!(rows(&live).contains(&"row-b".into()));
            assert_eq!(label(&live, "archived-fold"), "Archived 1");
        } else {
            // Archiving the viewed task unfolds Archived, updates team counts, and moves it to
            // the bottom of My order with no Archived fold (old frame.spec.ts).
            assert!(fold_of(&live, Spine::Work).open);
            assert_eq!(label(&live, "archived-fold"), "Archived 2");
            live.click("team");
            assert!(
                live.shows("2 tasks") && live.shows("1 task"),
                "{:?}",
                live.shown()
            );
            live.click("team");
            live.click("view-work-other");
            live.poll();
            assert!(live.rt.find("archived-fold").is_none());
            assert!(rows(&live).ends_with(&["row-b".into(), "row-old".into()]));
        }
    }
}

#[test]
fn opening_an_archived_task_unfolds_and_there_is_no_cap_on_the_list() {
    let tasks: Vec<_> = (0..150)
        .map(|n| {
            let at = format!("2030-01-07T0{}:{:02}:00Z", 9 - n / 60, 59 - n % 60);
            let archived = if n >= 110 {
                format!(r#","archivedAt":"{at}""#)
            } else {
                String::new()
            };
            format!(r#"{{"id":"k{n}","teamId":"t1","title":"K{n}","state":"accepted","updatedAt":"{at}"{archived}}}"#)
        })
        .collect();
    let (mut live, _) = team_work(&format!("[{}]", tasks.join(",")));
    assert_eq!(label(&live, "team"), "All teams");
    live.click("team");
    assert!(live.shows("110 tasks"), "{:?}", live.shown());
    live.click("team");
    live.rt.update(|s, tx| s.follow("/work/k135", tx));
    live.poll();
    let fold = fold_of(&live, Spine::Work);
    assert!(fold.open);
    assert_eq!(fold.limit, 40);
}

fn fold_of(live: &Live, spine: Spine) -> Fold {
    sidebar(live).folds[spine as usize]
}

#[test]
fn dragging_a_teams_work_keeps_the_hidden_teams_gaps() {
    let (mut live, sent) = team_work(TEAM_TASKS);
    pick_team(&mut live, "team-t1");
    live.click("view-work-other");
    live.poll();
    sent.lock().unwrap().clear();
    let (x, y) = centre(&live, "row-a");
    drag(&mut live, "row-b", x, y);
    assert!(drop_line_painted_above(&live, "row-a"));
    release(&mut live, x, y);
    until(&mut live, &sent, |s| at(s, "search_tasks").is_some());
    assert_eq!(
        sent_writes(&sent),
        [
            call("edit_task", r#"{"id":"b","position":0}"#),
            call("edit_task", r#"{"id":"a","position":5}"#),
        ]
    );
    // Dropping on itself does nothing (no writes and no reload).
    let reading = |s: &State| s.sidebar.as_ref().unwrap().data.reading_tasks();
    wait(&mut live, |s| !reading(s));
    sent.lock().unwrap().clear();
    let (x, y) = centre(&live, "row-b");
    drag(&mut live, "row-b", x, y);
    assert!(!drop_line_painted_above(&live, "row-b"));
    release(&mut live, x, y);
    live.work();
    live.poll();
    assert!(writes(&sent).is_empty() && !reading(&live.rt.state));

    // The archived one under them cannot be dragged or dropped onto.
    let (x, y) = centre(&live, "row-old");
    drag(&mut live, "row-b", x, y);
    assert!(!drop_line_painted_above(&live, "row-old"));
    release(&mut live, x, y);
    let (x, y) = centre(&live, "row-a");
    drag(&mut live, "row-old", x, y);
    release(&mut live, x, y);
    live.work();
    live.poll();
    assert!(writes(&sent).is_empty());
}

#[test]
fn bare_work_and_task_navigation_keep_the_conversation_and_live_updates() {
    // 1. Bare /work with no tasks receives a live tasks update and opens the new task.
    let mut empty = app_with(&demo_threads(), "[]");
    empty.click("spine-work");
    empty.poll();
    assert_eq!(address(&empty), "/work");
    assert!(empty.shows("Tasks and their progress show up here."));
    assert!(empty.rt.state.topics().contains("tasks"));
    empty.answer(
        "search_tasks",
        r#"[{"id":"fresh-1","teamId":"t1","title":"Fresh","state":"accepted","updatedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    empty.rt.update(|s, _| s.changed("tasks"));
    wait(&mut empty, |s| {
        s.navigation.places.history.current().to_string() == "/work/fresh-1"
    });
    assert_eq!(empty.rt.state.navigation.destination, Destination::Work);
    assert!(empty.rt.state.topics().contains("task:fresh-1"));
    assert!(empty.rt.state.topics().contains("tasks"));

    // 2. Conversation stays loaded beneath a task; Back and Forward keep it;

    let mut live = app();
    assert!(live.rt.state.reader.is_thread("th-ask"));
    live.click("spine-work");
    live.poll();
    assert_eq!(address(&live), "/work/tk-a");
    assert_eq!(live.rt.state.navigation.destination, Destination::Work);
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.poll();
    assert_eq!(address(&live), "/conversations/th-ask");
    assert_eq!(live.rt.state.navigation.destination, Destination::Home);
    assert!(live.rt.state.reader.is_thread("th-ask"));
    live.rt.update(|s, tx| assert!(s.forward(tx)));
    live.poll();
    assert_eq!(address(&live), "/work/tk-a");
}

#[test]
fn the_footer_opens_your_page_and_back_and_forward_keep_the_address() {
    let mut live = app();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    for href in [
        "/conversations/th-ask",
        "/conversations/new",
        "/work/tk-a",
        "/knowledge",
        "/knowledge/d1",
        "/people/m",
        "/teams/Product",
        "/plugins/notes",
        "/workflows/w1",
    ] {
        live.rt.update(|s, tx| s.follow(href, tx));
        live.poll();
        live.rt.set_system_dark(true);
        live.poll();
        live.rt.set_system_dark(false);
        live.poll();
        live.click("open-you");
        assert_eq!(address(&live), "/people/me", "{href}");
        assert!(!live.rt.state.overlaid());
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(address(&live), href);
        live.rt.update(|s, tx| assert!(s.forward(tx)));
        assert_eq!(address(&live), "/people/me");
    }
    live.rt.update(|s, tx| {
        s.status = Err(crate::api::SIGNED_OUT);
        s.suspend_screens();
        s.navigation.places = Default::default();
        s.open_your_page(tx);
    });
    assert_eq!(address(&live), "/conversations");
}

/// App.tsx `Shell` draws nothing until `open_user` has answered, with your row or a refusal.
#[test]
fn nothing_is_drawn_until_your_own_row_or_a_refusal_arrives() {
    for refused in [false, true] {
        let mut live = Live::new();
        match refused {
            true => live.refuse("open_user", "No."),
            false => live.answer("open_user", r#"{"user":{"id":"u","name":"Finn Olsen"}}"#),
        }
        live.before_answers(|live| {
            live.rt.update(|s, _| s.sync_sidebar());
            live.poll();
            assert!(live.rt.find("open-find").is_none(), "{:?}", live.shown());
        });
        wait(&mut live, |s| {
            s.sidebar.as_ref().is_some_and(|s| s.data.answered())
        });
        live.poll();
        assert!(live.rt.find("open-find").is_some(), "refused: {refused}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_live_clock_uses_the_macs_offset_at_the_date_shown() {
    let clock = crate::work::tests::state().0.clock();
    for day in ["2026-01-01T00:00:00Z", "2026-07-01T00:00:00Z"] {
        let at = parse_iso_ms(day).unwrap();
        let date = std::process::Command::new("/bin/date")
            .env_remove("TZ")
            .args(["-r", &(at / 1000).to_string(), "+%z"])
            .output()
            .unwrap();
        let zone: i64 = std::str::from_utf8(&date.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            (clock.utc_offset_secs)(at),
            (zone / 100 * 60 + zone % 100) * 60
        );
    }
}
