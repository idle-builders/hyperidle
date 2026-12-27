//! A person's and an agent's page through the real screen, against a server a test changes.
use crate::{
    navigation::{Destination, refresh_tests::Live},
    route::Route,
    work::tests::until,
};
use std::time::Instant;

const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[{"id":"u","name":"Maya Lin","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"bo","name":"Sam Ode","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"bot","name":"builder","kind":"ai","status":"active","ownerUserId":"u","teams":[{"id":"t","name":"Product"}]}]"#;
const AGENT: &str = r#"{"user":{"id":"bot","name":"builder","kind":"ai","what":"Writes the code","status":"active","ownerUserId":"u","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[{"id":"doc-af","slot":"agent_file"}]}"#;
const PERSON: &str = r#"{"user":{"id":"bo","name":"Sam Ode","kind":"human","status":"active","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[{"id":"doc-about","slot":"agent_file"}]}"#;
const TASKS: &str = r#"[
{"id":"a","title":"Ship the importer","ownerAgentId":"bot","startedBy":"bo","state":"in_progress","threadId":"th-a","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T09:00:00Z"},
{"id":"d","title":"Fix the footer","ownerAgentId":"bot","startedBy":"u","state":"done","completedAt":"2030-01-07T08:00:00Z","threadId":"th-d","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T08:00:00Z"}]"#;
const THREADS: &str = r#"[{"id":"th-1","computedTitle":"Which price?","need":"input","initiatorId":"bo","lastActiveAt":"2030-01-07T09:00:00Z","hostKind":"user","members":["u","bo"],"participantIds":["u","bo"]}]"#;
const DOCS: &str = r#"[{"id":"doc-af","title":"Identity","body":"Build things","updatedAt":"2030-01-06T10:00:00Z","updatedBy":"u"},{"id":"doc-about","title":"About","body":"Likes mornings","updatedAt":"2030-01-06T10:00:00Z","updatedBy":"bo"}]"#;
const PLUGINS: &str = r#"[{"id":"p1","name":"idle-skills","state":"installed","contributions":[{"kind":"agent","entityId":"bot"}]}]"#;
const WORKFLOWS: &str = r#"[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"bot"},"schedule":"0 9 * * *"}]},
{"id":"w2","name":"Sleeping","paused":true,"steps":[{"id":"s2","who":{"type":"agent","agentId":"bot"},"schedule":"0 9 * * *"}]}]"#;

fn app(user: &str) -> Live {
    let live = Live::new();
    live.answer("open_user", user);
    live.answer("search_users", USERS);
    live.answer("search_tasks", TASKS);
    live.answer("search_threads", "[]");
    live.answer("search_sessions", "[]");
    live.answer("search_plugins", PLUGINS);
    live.answer("search_documents", DOCS);
    live.answer("search_workflows", WORKFLOWS);
    live
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.moment = crate::reader::parse_iso_ms(MOMENT);
        s.go(route, tx);
    });
    live.poll();
}

fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

fn address(live: &Live) -> String {
    let history = &live.rt.state.navigation.places.history;
    history.current().to_string()
}

/// Presses `key` once it is there: a page's reads come one by one.
fn press(live: &mut Live, key: &str) {
    until(live, |live| has(live, key));
    live.click(key);
}

fn there(live: &mut Live, wanted: &str) {
    until(live, |live| address(live) == wanted);
}

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn back(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
}

#[test]
fn an_agents_page_says_what_it_does_now_and_how_it_is_set_up() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "Agent",
            "Writes the code",
            "builder",
            "On now",
            "Ship the importer",
            "1 more, done today",
            "Agent · works for you",
            "Team Product",
            "Came with the plugin Idle skills",
            "Starts working when",
            "it starts “Daily”",
            "Who builder is and how it works · you edited it 1 day ago",
            "Instructions, skills and memory",
        ],
    );
    assert!(!live.shows("Fix the footer"), "done today starts folded");
    assert!(
        !live.shows("it starts “Sleeping”"),
        "paused rows are left out"
    );

    assert!(!has(&live, "person-write"), "it has its instructions");
    press(&mut live, "person-done");
    says(&mut live, &["Fix the footer"]);
    press(&mut live, "person-done");
    until(&mut live, |live| !live.shows("Fix the footer"));

    // A row opens its task, and Back returns.
    press(&mut live, "job-a");
    there(&mut live, "/work/a");
    back(&mut live);
    says(&mut live, &["On now"]);
    assert_eq!(address(&live), "/people/bot");

    for (key, to) in [
        ("crumb-owner", "/people/u"),
        ("about-0", "/knowledge/doc-af"),
    ] {
        press(&mut live, key);
        there(&mut live, to);
        back(&mut live);
        says(&mut live, &["On now"]);
    }
    for (key, start) in [("crumb-team", "/teams/"), ("person-plugin", "/plugins/p1")] {
        press(&mut live, key);
        until(&mut live, |live| address(live).starts_with(start));
        go(&mut live, "/people/bot");
        says(&mut live, &["On now"]);
    }
}

#[test]
fn an_agent_with_nothing_and_no_instructions_says_so_and_has_them_written() {
    let mut live = app(&AGENT.replace(r#"[{"id":"doc-af","slot":"agent_file"}]"#, "[]"));
    live.answer("search_tasks", "[]");
    live.answer("search_documents", "[]");
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "New. It has no instructions yet.",
            "builder has no instructions yet. They are a document: who it is and how it should work.",
            "Nothing yet. Hand it a task, or mention @builder in a thread.",
            "Write its instructions",
        ],
    );
    assert!(!has(&live, "person-done"));

    live.refuse("edit_user", "Not yours to write");
    press(&mut live, "person-write");
    says(&mut live, &["Not yours to write"]);
    live.answer("edit_user", r#"{"user":{"id":"bot"},"documentIds":[]}"#);
    press(&mut live, "person-write");
    says(&mut live, &["Its document was not made."]);
    live.answer(
        "edit_user",
        r#"{"user":{"id":"bot"},"documentIds":[{"id":"doc-new","slot":"agent_file"}]}"#,
    );
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/doc-new?edit");
    let asked = live.sent();
    assert!(
        asked
            .iter()
            .any(|r| r == r#"edit_user {"id":"bot","identity":""}"#),
        "{asked:?}"
    );
}

#[test]
fn open_conversation_takes_the_one_you_two_have_or_makes_it() {
    let mut live = app(PERSON);
    live.answer("search_threads", THREADS);
    go(&mut live, "/people/bo");
    says(&mut live, &["Open conversation", "You last talked 1h"]);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    assert!(!live.sent().iter().any(|r| r.starts_with("adjust_thread ")));

    let mut live = app(PERSON);
    live.refuse("adjust_thread", "No room left");
    go(&mut live, "/people/bo");
    says(&mut live, &["Open conversation"]);
    press(&mut live, "person-talk");
    says(&mut live, &["No room left"]);
    live.answer("adjust_thread", r#"{"thread":{"id":"th-new"}}"#);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-new");
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"adjust_thread {"members":["u","bo"]}"#)
    );
}

#[test]
fn a_persons_page_says_what_waits_for_them_and_what_they_started() {
    let mut live = app(PERSON);
    live.answer("search_threads", THREADS);
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &[
            "Person",
            "Sam Ode",
            "Waiting for Sam",
            "Which price?",
            "Started by Sam",
            "Ship the importer",
            "Team Product",
            "About",
            "About Sam",
        ],
    );
    assert!(!has(&live, "person-edit"), "not yours to edit");
    press(&mut live, "job-th-1");
    there(&mut live, "/conversations/th-1");
    back(&mut live);
    says(&mut live, &["Waiting for Sam"]);
    press(&mut live, "about-0");
    there(&mut live, "/knowledge/doc-about");

    let mut live = app(PERSON);
    live.answer("search_tasks", "[]");
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &[
            "Nothing waits here.",
            "Nothing under way that they started.",
        ],
    );
}

#[test]
fn your_own_page_speaks_to_you_and_keeps_what_you_could_do() {
    let me = PERSON
        .replace(
            r#""id":"bo","name":"Sam Ode""#,
            r#""id":"u","name":"Maya Lin""#,
        )
        .replace(r#"[{"id":"doc-about","slot":"agent_file"}]"#, "[]");
    let mut live = app(&me);
    live.answer("search_tasks", "[]");
    go(&mut live, "/people/me");
    says(
        &mut live,
        &[
            "You",
            "Waiting for you",
            "Started by you",
            "Nothing under way that you started.",
            "Person · you",
            "Write what agents should know about you",
        ],
    );
    assert!(!has(&live, "person-talk"));
    assert!(live.sent().iter().any(|r| r == "open_user {}"));
    press(&mut live, "you-requests");
    there(&mut live, "/people/me?open=requests");
    back(&mut live);
    says(&mut live, &["Waiting for you"]);
    for (key, destination) in [
        ("you-plugins", Destination::Plugins),
        ("you-workflows", Destination::Workflows),
        ("person-edit", Destination::Forms),
        ("person-teams", Destination::Forms),
    ] {
        press(&mut live, key);
        assert_eq!(live.rt.state.navigation.destination, destination);
        back(&mut live);
        says(&mut live, &["Waiting for you"]);
    }
}

#[test]
fn a_page_that_does_not_load_says_so_and_a_failed_reread_keeps_what_is_shown() {
    let mut live = app(PERSON);
    live.fail("open_user");
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &["Person", "This page did not load.", "Try again"],
    );
    live.answer("open_user", PERSON);
    press(&mut live, "failed-retry");
    says(&mut live, &["Waiting for Sam"]);

    // A change the server tells of is read again.
    live.answer("search_threads", THREADS);
    live.rt.update(|s, _| s.changed("conversations"));
    says(&mut live, &["Which price?"]);

    live.fail("open_user");
    live.fail("search_threads");
    live.asked();
    live.rt.update(|s, _| {
        s.changed("users");
        s.changed("conversations");
    });
    until(&mut live, |live| {
        live.sent()
            .iter()
            .rev()
            .take(8)
            .any(|r| r.starts_with("search_threads "))
    });
    says(&mut live, &["Waiting for Sam", "Which price?"]);
    assert!(!live.shows("This page did not load."));
}

#[test]
fn a_read_the_server_never_answers_does_not_hold_the_page_back() {
    let mut live = app(PERSON);
    live.answer("search_tasks", "@500 Error\nnot an answer");
    go(&mut live, "/people/bo");
    settled(&mut live);
    says(
        &mut live,
        &["Sam Ode", "Nothing under way that they started."],
    );
}

#[test]
fn a_run_only_says_where_runs_are_seen() {
    let mut live = app(r#"{"user":{"id":"r","name":"Claude for Maya","kind":"ai","run":true}}"#);
    go(&mut live, "/people/r");
    says(&mut live, &["Runs appear on tasks and in conversations."]);
    assert!(!live.sent().iter().any(|r| r.starts_with("search_tasks ")));
}

#[test]
fn the_buttons_of_later_packages_reach_todays_screens() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(&mut live, &["On now"]);
    press(&mut live, "person-add-start");
    says(&mut live, &["Save workflow"]);
    assert!(has(&live, "workflow-save"));

    back(&mut live);
    for key in ["person-edit", "person-folders", "person-teams"] {
        says(&mut live, &["On now"]);
        press(&mut live, key);
        until(&mut live, |live| {
            live.rt.state.navigation.destination == Destination::Forms
        });
        back(&mut live);
        says(&mut live, &["On now"]);
    }
}

fn settled(live: &mut Live) {
    until(live, |l| {
        let open = l.rt.state.navigation.person.open.as_ref().unwrap();
        let Some(r) = &open.reads else {
            return false;
        };
        [
            &open.view,
            &r.tasks,
            &r.users,
            &r.mine,
            &r.theirs,
            &r.sessions,
            &r.files,
            &r.documents,
            &r.plugins,
            &r.workflows,
        ]
        .iter()
        .all(|load| !load.pending())
    });
}

/// 1,000 tasks and 200 conversations: worked out once, not for every frame.
#[test]
fn a_large_page_is_worked_out_only_when_something_changes() {
    let tasks: Vec<String> = (0..1000)
        .map(|i| format!(r#"{{"id":"t{i}","title":"Task number {i}","ownerAgentId":"bot","state":"in_progress","threadId":"th{i}","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T09:00:00Z"}}"#))
        .collect();
    let threads: Vec<String> = (0..200)
        .map(|i| format!(r#"{{"id":"th{i}","computedTitle":"Thread {i}","need":"input","initiatorId":"bot","lastActiveAt":"2030-01-07T09:00:00Z","members":["u","bot"],"participantIds":["u","bot"]}}"#))
        .collect();
    let mut live = app(AGENT);
    live.answer("search_tasks", &format!("[{}]", tasks.join(",")));
    live.answer("search_threads", &format!("[{}]", threads.join(",")));
    let people = (0..300)
        .map(|i| format!(r#"{{"id":"u{i}","name":"User {i}"}}"#))
        .collect::<Vec<_>>();
    live.answer("search_users", &format!("[{}]", people.join(",")));
    let start = Instant::now();
    go(&mut live, "/people/bot");
    says(&mut live, &["1000", "Came with the plugin Idle skills"]);
    settled(&mut live);
    let opened = start.elapsed();

    let model = |live: &Live| {
        let open = live.rt.state.navigation.person.open.as_ref().unwrap();
        open.model.as_ref().unwrap().1.clone()
    };
    let before = model(&live);
    let start = Instant::now();
    for _ in 0..100 {
        live.poll();
    }
    let frame = start.elapsed() / 100;
    assert!(std::rc::Rc::ptr_eq(&before, &model(&live)));
    let start = Instant::now();
    live.rt.update(|s, _| {
        s.moment = s.moment.map(|at| at + super::TICK);
    });
    live.poll();
    let minute = start.elapsed();
    assert!(!std::rc::Rc::ptr_eq(&before, &model(&live)));
    println!(
        "1000 tasks, 200 threads, 300 users: open {opened:?}, frame {frame:?}, new tick {minute:?}"
    );
}

#[test]
fn choosing_dark_in_the_app_recolours_the_page() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(&mut live, &["Came with the plugin Idle skills"]);
    settled(&mut live);
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    live.rt.update(|s, _| s.look = crate::design::Look::Dark);
    live.poll();
}

#[test]
fn the_first_user_answer_shows_the_page_before_any_list_answers() {
    let mut live = app(AGENT);
    live.answer("search_documents", "[]");
    live.rt.update(|s, tx| {
        s.go(Route::person("bot"), tx);
    });
    until(&mut live, |l| {
        if l.rt
            .state
            .navigation
            .person
            .open
            .as_ref()
            .unwrap()
            .user()
            .is_none()
        {
            return false;
        }
        assert!(l.shows("Writes the code"));
        assert!(!has(l, "person-write"));
        true
    });
    says(&mut live, &["Write its instructions", "Ship the importer"]);
}

#[test]
fn the_workflows_add_only_this_agents_prompt_documents() {
    let mut live = app(AGENT);
    live.answer(
        "search_workflows",
        &WORKFLOWS
            .replace(r#""s1""#, r#""s1","documentId":"prompt""#)
            .replace(
                r#""s2","who":{"type":"agent","agentId":"bot""#,
                r#""s2","documentId":"foreign","who":{"type":"agent","agentId":"someone""#,
            ),
    );
    go(&mut live, "/people/bot");
    says(&mut live, &["it starts “Daily”"]);
    until(&mut live, |l| {
        l.sent()
            .iter()
            .any(|r| r == r#"search_documents {"ids":["doc-af","prompt"]}"#)
    });
}

#[test]
fn live_work_and_the_clock_change_the_lists_without_leaving_the_page() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &["Ship the importer", "1 more, done today", "Idle"],
    );
    live.answer(
        "search_sessions",
        r#"[{"agentId":"bot","taskId":"a","startedAt":"2030-01-07T09:59:00Z"}]"#,
    );
    live.rt.update(|s, _| s.changed("sessions:running"));
    says(
        &mut live,
        &["Working", "Working on “Ship the importer”, 1 min in."],
    );
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + 60_000));
    says(&mut live, &["Working on “Ship the importer”, 2 min in."]);
    live.answer("search_sessions", "[]");
    live.answer("search_tasks", &TASKS.replacen("bot", "someone", 1));
    live.rt.update(|s, _| {
        s.changed("sessions:running");
        s.changed("tasks");
    });
    says(
        &mut live,
        &[
            "Idle",
            "Nothing yet. Hand it a task, or mention @builder in a thread.",
        ],
    );
    press(&mut live, "person-done");
    says(&mut live, &["Fix the footer"]);
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + 86_400_000));
    until(&mut live, |l| !has(l, "person-done"));
    assert!(!live.shows("Fix the footer"));
}

#[test]
fn a_new_person_resets_the_page_a_rename_keeps_it() {
    let mut live = app(AGENT);
    live.refuse("adjust_thread", "Busy");
    go(&mut live, "/people/bot");
    press(&mut live, "person-done");
    press(&mut live, "person-talk");
    says(&mut live, &["Busy", "Fix the footer"]);
    live.answer("open_user", &AGENT.replace("builder", "Writer"));
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Writer", "Busy", "Fix the footer"]);
    go(&mut live, "/people/bot");
    assert!(live.shows("Fix the footer"));
    live.answer("open_user", PERSON);
    go(&mut live, "/people/bo");
    says(&mut live, &["Sam Ode"]);
    assert!(!live.shows("Busy"));
    live.answer("open_user", AGENT);
    back(&mut live);
    says(&mut live, &["1 more, done today"]);
    assert!(!live.shows("Fix the footer"));
    assert!(!live.shows("Busy"));
    live.answer("open_user", PERSON);
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    says(&mut live, &["Sam Ode"]);
}

#[test]
fn an_empty_document_opens_for_writing_without_making_another() {
    let mut live = app(AGENT);
    live.answer("search_documents", &DOCS.replace("Build things", "  "));
    go(&mut live, "/people/bot");
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/doc-af?edit");
    assert!(!live.sent().iter().any(|r| r.starts_with("edit_user ")));
    let mut live = app(&PERSON
        .replace(r#""id":"bo""#, r#""id":"u""#)
        .replace(r#"[{"id":"doc-about","slot":"agent_file"}]"#, "[]"));
    live.answer(
        "edit_user",
        r#"{"documentIds":[{"id":"new","slot":"agent_file"}]}"#,
    );
    go(&mut live, "/people/me");
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/new?edit");
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"edit_user {"id":"u","identity":""}"#)
    );
}

#[test]
fn the_page_says_where_you_are_and_tabs_through_the_work_before_the_box() {
    use rune::{Key, KeyEvent, Mods, a11y::Role};
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "Ship the importer",
            "Came with the plugin Idle skills",
            "You\u{a0}›",
        ],
    );
    let tree = live.rt.accessibility_tree();
    for (role, name) in [
        (Role::Navigation, "Where you are"),
        (Role::Complementary, "How builder is set up"),
        (Role::Heading, "builder"),
        (Role::Button, "Open conversation"),
    ] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == role && n.label().or_else(|| n.value()) == Some(name)),
            "{role:?} {name}"
        );
    }
    assert!(
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListItem)
            .count()
            >= 4
    );
    let hit = |live: &mut Live, key| {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        live.rt.key(event.clone());
        live.rt.key_up(event);
        live.poll();
    };
    let mut keys = Vec::new();
    for _ in 0..50 {
        hit(&mut live, Key::Tab);
        if let Some(key) = live.focused() {
            keys.push(key.clone());
            if key == "person-done" {
                break;
            }
        }
    }
    assert!(
        keys.ends_with(&[
            "crumb-team".into(),
            "crumb-owner".into(),
            "job-a".into(),
            "person-done".into()
        ]),
        "{keys:?}"
    );
    hit(&mut live, Key::Text(" ".into()));
    says(&mut live, &["Fix the footer"]);
    hit(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("job-d"));
    hit(&mut live, Key::Enter);
    there(&mut live, "/work/d");
}

#[test]
fn a_second_press_also_sends_and_a_lost_answer_leaves_the_page_alone() {
    for (user, action, key) in [
        (PERSON.to_owned(), "adjust_thread", "person-talk"),
        (
            AGENT.replace(r#"[{"id":"doc-af","slot":"agent_file"}]"#, "[]"),
            "edit_user",
            "person-write",
        ),
    ] {
        let mut live = app(&user);
        live.answer(action, "@500 Error\nnot an answer");
        let here = if action == "edit_user" {
            "/people/bot"
        } else {
            "/people/bo"
        };
        go(&mut live, here);
        press(&mut live, key);
        live.click(key);
        live.settle();
        assert_eq!(
            live.sent().iter().filter(|r| r.starts_with(action)).count(),
            2
        );
        assert_eq!(address(&live), here);
        assert!(!has(&live, "person-problem"));
    }
}

#[test]
fn a_new_conversation_is_the_one_on_return_even_with_other_hosts() {
    let mut live = app(PERSON);
    live.answer("adjust_thread", r#"{"thread":{"id":"th-1"}}"#);
    go(&mut live, "/people/bo");
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    let entry = THREADS.trim_matches(['[', ']']);
    let other = entry.replace("th-1", "ignored");
    live.answer(
        "search_threads",
        &format!(
            "[{},{},{}]",
            other
                .replace("\"user\"", "\"team\"")
                .replace("ignored", "team-thread"),
            entry.replace("\"user\"", "\"agent\""),
            other
        ),
    );
    back(&mut live);
    says(&mut live, &["You last talked 1h"]);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    assert_eq!(
        live.sent()
            .iter()
            .filter(|r| r.starts_with("adjust_thread "))
            .count(),
        1
    );
}

#[test]
fn the_same_person_survives_find_and_aliases_but_not_a_workspace_change() {
    let me = PERSON.replace(r#""id":"bo""#, r#""id":"u""#);
    let mut live = app(&me);
    go(&mut live, "/people/me");
    says(&mut live, &["About you"]);
    live.asked();
    live.rt.update(|s, tx| s.show_find(tx));
    back(&mut live);
    go(&mut live, "/people/u");
    assert!(live.shows("About you"));
    assert!(!live.asked().contains(&"open_user".to_owned()));
    live.rt
        .update(|s, _| s.status.as_mut().unwrap().link.workspace = "elsewhere".into());
    live.poll();
    assert!(!live.shows("About you"));
}

#[test]
fn a_late_success_still_opens_the_conversation_but_a_refusal_belongs_to_its_page() {
    for accepted in [true, false] {
        let mut live = app(PERSON);
        if accepted {
            live.answer("adjust_thread", r#"{"thread":{"id":"made"}}"#);
        } else {
            live.refuse("adjust_thread", "No room left");
        }
        go(&mut live, "/people/bo");
        press(&mut live, "person-talk");
        live.answer("open_user", AGENT);
        go(&mut live, "/people/bot");
        live.settle();
        if accepted {
            assert_eq!(address(&live), "/conversations/made");
        } else {
            says(&mut live, &["Writes the code"]);
            assert!(!live.shows("No room left"));
        }
    }
}

#[test]
fn only_the_reads_listening_to_a_change_run_again() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    settled(&mut live);
    for (topic, expected) in [
        ("users", &["open_user", "search_users"][..]),
        ("user:u", &["open_user"]),
        ("tasks", &["search_tasks", "search_users"]),
        ("conversations", &["search_threads", "search_threads"]),
        ("documents", &["search_documents", "search_documents"]),
        ("sessions:running", &["search_sessions"]),
        ("user:bo", &[]),
    ] {
        live.asked();
        live.rt.update(|s, _| s.changed(topic));
        settled(&mut live);
        let mut asked = live.asked();
        asked.sort();
        assert_eq!(asked, expected, "{topic}");
    }
}

#[test]
fn the_same_address_keeps_scroll_and_another_person_starts_at_the_top() {
    let mut live = app(AGENT);
    let tasks = (0..30)
        .map(|n| {
            format!(r#"{{"id":"task{n}","title":"Item {n}","state":"open","ownerAgentId":"bot"}}"#)
        })
        .collect::<Vec<_>>();
    live.answer("search_tasks", &format!("[{}]", tasks.join(",")));
    go(&mut live, "/people/bot");
    settled(&mut live);
    let y = |l: &Live| l.rt.find("crumb-team").unwrap().1;
    let top = y(&live);
    live.rt
        .update(|_, tx| tx.scroll_to_instant(crate::design::page::SCROLL, 0., 40.));
    until(&mut live, |l| y(l) < top);
    go(&mut live, "/people/bot");
    assert!(y(&live) < top);
    live.answer("open_user", &AGENT.replace("bot", "bot2"));
    live.answer(
        "search_tasks",
        &format!("[{}]", tasks.join(",").replace("bot", "bot2")),
    );
    go(&mut live, "/people/bot2");
    settled(&mut live);
    assert_eq!(y(&live), top);
}
