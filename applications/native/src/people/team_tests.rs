//! A team's page through the real screen, against a server a test changes.
use crate::{
    navigation::{Destination, refresh_tests::Live},
    route::Route,
    work::tests::until,
};
use std::time::Instant;

const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[
{"id":"u","name":"Finn Olsen","kind":"human","what":"Runs the company","status":"active","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]},
{"id":"bo","name":"Sam Ode","kind":"human","status":"active","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"},{"id":"o","name":"Olsen Labs"}]},
{"id":"bot","name":"Builder","kind":"ai","what":"Writes the code","status":"active","ownerUserId":"u","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]},
{"id":"grow","name":"Growth","kind":"ai","status":"inactive","ownerUserId":"u","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]},
{"id":"fac","name":"Facilitation","kind":"ai","status":"active","ownerUserId":null,"teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]},
{"id":"run","name":"Claude for Finn","kind":"ai","run":true,"status":"active","ownerUserId":"u","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]},
{"id":"gone","name":"Old Hand","kind":"ai","status":"retired","ownerUserId":"u","teams":[{"id":"t","name":"Product","defaultRunnerId":"u"}]}]"#;
const ME: &str = r#"{"user":{"id":"u","name":"Finn Olsen","kind":"human","teams":[{"id":"t","name":"Product"}]}}"#;
const PLUGINS: &str = r#"[
{"id":"skills@o","name":"discipline-skills","state":"available","adds":[]},
{"id":"habits@t","name":"team-habits","state":"enabled","scope":{"teamId":"t"},"contributions":[{"kind":"agent","entityId":"fac","label":"Facilitation"}]},
{"id":"other@o","name":"other-team","state":"enabled","scope":{"teamId":"o"},"contributions":[]}]"#;
const TASKS: &str = r#"[{"id":"a","title":"Ship the importer","ownerAgentId":"bot","state":"in_progress","need":"input","threadId":"th"}]"#;
const THREADS: &str = r#"[{"id":"th-1","computedTitle":"Which price?","need":"input","lastActiveAt":"2030-01-07T09:00:00Z"},
{"id":"th-2","computedTitle":"Look","need":"review","lastActiveAt":"2030-01-07T09:00:00Z"}]"#;

fn app() -> Live {
    let live = Live::new();
    live.answer("open_user", ME);
    live.answer("search_users", USERS);
    live.answer("search_plugins", PLUGINS);
    live.answer("search_tasks", TASKS);
    live.answer("search_sessions", "[]");
    live.answer("search_threads", "[]");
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

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn press(live: &mut Live, key: &str) {
    until(live, |live| has(live, key));
    live.click(key);
}

fn address(live: &Live) -> String {
    let history = &live.rt.state.navigation.places.history;
    history.current().to_string()
}

fn there(live: &mut Live, wanted: &str) {
    until(live, |live| address(live) == wanted);
}

fn back(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
}

/// What a screen reader hears for the element keyed `key`.
fn heard(live: &Live, key: &str) -> String {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_default()
}

fn regions(live: &mut Live) -> Vec<String> {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .filter(|(_, n)| {
            matches!(
                n.role(),
                rune::a11y::Role::Region | rune::a11y::Role::Complementary
            )
        })
        .filter_map(|(_, n)| n.label().map(str::to_owned))
        .collect()
}

#[test]
fn a_team_lists_its_people_with_their_agents_its_runner_and_its_plugins() {
    let mut live = app();
    live.answer("search_threads", THREADS);
    go(&mut live, "/teams/Product");
    says(
        &mut live,
        &[
            "Team",
            "Its people and agents",
            "Product",
            "2 people and 3 agents.",
            "A team can be a product team, a function such as sales, or a group across functions. Its conversations and knowledge are open to everyone; its work is what Work shows when you pick it.",
            "Sam Ode",
            "One review and one question wait for them.",
            "One review and one question wait for you.",
            "Idle. It waits for an answer.",
            "Paused. It takes no new work until you let it.",
            "Also here",
            "Add someone to Product",
            "Start a conversation in Product",
            "2 people and 3 agents",
            "Runs its agents:",
            "ready-made agents and skills",
            "Discipline skills",
            "Comes with HyperIdle · not installed",
            "Team habits",
            "On · 1 agent",
        ],
    );
    for hidden in ["Claude for Finn", "Old Hand", "Other team"] {
        assert!(!live.shows(hidden), "{hidden}");
    }
    assert_eq!(
        regions(&mut live),
        [
            "Sam Ode and their agents",
            "You and their agents",
            "Works for the whole team",
            "How Product is set up",
        ]
    );
    assert_eq!(
        heard(&live, "who-u"),
        "FO Finn Olsen Runs the company One review and one question wait for you."
    );
    assert_eq!(
        heard(&live, "who-bot"),
        "BU Builder Writes the code Idle. It waits for an answer."
    );
    // You are last, your agents under you.
    let y = |key| live.rt.find(key).unwrap().1;
    assert!(y("who-bo") < y("who-u") && y("who-u") < y("who-bot") && y("who-bot") < y("who-fac"));
    let sent = live.sent();
    for read in [
        r#"search_threads {"member":"u"}"#,
        r#"search_threads {"member":"bo"}"#,
        r#"search_sessions {"state":"running"}"#,
    ] {
        assert!(sent.iter().any(|r| r == read), "{read}: {sent:?}");
    }

    // Rows open their pages, and Back returns.
    press(&mut live, "who-bot");
    there(&mut live, "/people/bot");
    back(&mut live);
    says(&mut live, &["2 people and 3 agents."]);
    assert_eq!(address(&live), "/teams/Product");
    press(&mut live, "plugin-habits@t");
    there(&mut live, "/plugins/habits%40t?team=Product");
    back(&mut live);
    says(&mut live, &["2 people and 3 agents."]);
    press(&mut live, "team-conversation");
    there(&mut live, "/conversations/new?team=t");
}

#[test]
fn live_changes_say_what_an_agent_does_now_and_what_waits() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    says(
        &mut live,
        &["Nothing waits for you.", "Nothing waits for them."],
    );
    live.answer(
        "search_sessions",
        r#"[{"agentId":"bot","taskId":"a","startedAt":"2030-01-07T09:59:00Z"},{"agentId":"fac","queuedAt":"2030-01-07T09:00:00Z"}]"#,
    );
    live.answer("search_threads", THREADS);
    live.rt.update(|s, _| {
        s.changed("sessions:running");
        s.changed("conversations");
    });
    says(
        &mut live,
        &[
            "Working on “Ship the importer”, 1 min in.",
            "Working on “a conversation”, 1h in.",
            "One review and one question wait for you.",
        ],
    );
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + 60_000));
    says(&mut live, &["Working on “Ship the importer”, 2 min in."]);
}

#[test]
fn the_page_is_drawn_while_the_users_are_still_being_read() {
    let mut live = app();
    live.rt.update(|s, tx| {
        s.go(Route::parse("/teams/Product"), tx);
    });
    live.poll();
    for said in [
        "Its people and agents",
        "0 people and 0 agents.",
        "Add someone to Product",
        "No plugin yet.",
    ] {
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
    assert!(!has(&live, "team-conversation"));
    assert!(!live.shows("No agents yet — type @claude in any conversation"));
    says(&mut live, &["2 people and 3 agents."]);
}

#[test]
fn a_team_without_agents_says_how_to_get_one() {
    let mut live = app();
    go(&mut live, "/teams/Olsen%20Labs");
    says(
        &mut live,
        &[
            "1 person and 0 agents.",
            "No agents yet — type @claude in any conversation",
        ],
    );
    assert!(!live.shows("Also here"));
}

#[test]
fn a_team_that_is_not_there_or_did_not_load_says_so() {
    let mut live = app();
    go(&mut live, "/teams/nope");
    says(
        &mut live,
        &[
            "Team",
            "This team did not load.",
            "There is no team called nope.",
        ],
    );
    assert!(!live.shows("Add someone to nope"));
    press(&mut live, "failed-retry");
    says(
        &mut live,
        &["Tried again just now. There is no team called nope."],
    );

    let mut live = app();
    live.refuse("search_users", "Not for you");
    go(&mut live, "/teams/Product");
    says(&mut live, &["This team did not load.", "Not for you"]);
    live.answer("search_users", USERS);
    press(&mut live, "failed-retry");
    says(&mut live, &["2 people and 3 agents."]);

    // A read the server does not answer keeps what is shown.
    live.answer("search_users", "@500 Error\nnot an answer");
    live.fail("search_tasks");
    live.asked();
    live.rt.update(|s, _| {
        s.changed("users");
        s.changed("tasks");
    });
    until(&mut live, |live| {
        live.sent()
            .iter()
            .rev()
            .take(4)
            .any(|r| r.starts_with("search_tasks "))
    });
    live.settle();
    says(
        &mut live,
        &["2 people and 3 agents.", "Idle. It waits for an answer."],
    );
}

#[test]
fn in_your_team_you_say_who_runs_its_agents() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    press(&mut live, "team-runner");
    says(&mut live, &["Sam Ode", "Finn Olsen"]);
    // Choosing who already runs them sends nothing.
    let menu = live.rt.popup_menu().expect("system picker");
    assert_eq!(menu.selected_id(), Some("u"));
    assert!(menu.find("u").unwrap().is_checked());
    assert_eq!(menu.find("bo").unwrap().title(), "Sam Ode");
    live.rt.resolve_popup(Some("u")).unwrap();
    assert_eq!(live.work(), 0);
    assert!(!live.sent().iter().any(|r| r.starts_with("edit_user ")));

    live.refuse("edit_user", "Only a member of this team can do that");
    press(&mut live, "team-runner");
    live.rt.resolve_popup(Some("bo")).unwrap();
    says(&mut live, &["Only a member of this team can do that"]);
    assert!(live.rt.popup_menu().is_none());

    live.answer("edit_user", "{}");
    live.answer(
        "search_users",
        &USERS.replace(r#""defaultRunnerId":"u""#, r#""defaultRunnerId":"bo""#),
    );
    press(&mut live, "team-runner");
    live.rt.resolve_popup(Some("bo")).unwrap();
    until(&mut live, |live| {
        !live.shows("Only a member of this team can do that")
    });
    settled(&mut live);
    let tree = live.rt.accessibility_tree();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::ComboBox
                && n.label() == Some("Runs its agents")
                && n.value() == Some("Sam Ode"))
    );
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"edit_user {"id":"bo","defaultRunnerFor":"t"}"#)
    );
}

#[test]
fn another_teams_runner_is_only_named_and_none_is_not_mentioned() {
    let mut live = app();
    live.answer("open_user", r#"{"user":{"id":"u","teams":[]}}"#);
    go(&mut live, "/teams/Product");
    says(&mut live, &["Runs its agents: Finn Olsen"]);
    assert!(!has(&live, "team-runner"));

    let mut live = app();
    go(&mut live, "/teams/Olsen%20Labs");
    says(&mut live, &["1 person and 0 agents."]);
    assert!(
        !live
            .shown()
            .iter()
            .any(|w| w.starts_with("Runs its agents"))
    );
}

#[test]
fn the_buttons_of_later_packages_reach_todays_screens() {
    for (key, destination) in [
        ("team-workflows", Destination::Workflows),
        ("team-add-plugin", Destination::Plugins),
    ] {
        let mut live = app();
        go(&mut live, "/teams/Product");
        press(&mut live, key);
        until(&mut live, |live| {
            live.rt.state.navigation.destination == destination
        });
        back(&mut live);
        says(&mut live, &["2 people and 3 agents."]);
    }
}

#[test]
fn adding_someone_joins_this_team_and_opens_their_page() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    says(&mut live, &["2 people and 3 agents."]);
    press(&mut live, "team-add-someone");
    says(&mut live, &["Team: Product", "Works for you"]);
    live.rt
        .update(|s, _| s.navigation.people.settings.name.text = "Researcher".into());
    live.answer(
        "edit_user",
        r#"{"user":{"id":"new","kind":"ai","status":"active"}}"#,
    );
    press(&mut live, "settings-save");
    there(&mut live, "/people/new");
    let made = live
        .sent()
        .into_iter()
        .find(|r| r.starts_with("edit_user "))
        .unwrap();
    for part in [
        r#""kind":"ai""#,
        r#""teams":["Product"]"#,
        r#""ownerUserId":"u""#,
        r#""identity":"""#,
    ] {
        assert!(made.contains(part), "{part}: {made}");
    }
    back(&mut live);
    says(&mut live, &["2 people and 3 agents."]);
}

#[test]
fn works_header_leads_to_the_team_and_back_returns() {
    let mut live = app();
    live.answer("search_threads", "[]");
    live.answer("search_documents", "[]");
    // With a task, bare Work opens it, so Back has a task to return to.
    live.answer(
        "search_tasks",
        r#"[{"id":"a","teamId":"t","title":"Ship","state":"in_progress","updatedAt":"2030-01-07T09:00:00Z","position":1}]"#,
    );
    live.rt.update(|s, _| {
        s.adopt_history();
        s.sync_sidebar();
    });
    until(&mut live, |live| {
        live.rt
            .state
            .sidebar
            .as_ref()
            .is_some_and(|bar| !bar.data.teams().is_empty())
    });
    press(&mut live, "spine-work");
    press(&mut live, "team");
    press(&mut live, "team-t");
    let was = address(&live);
    press(&mut live, "team-link");
    there(&mut live, "/teams/Product");
    says(&mut live, &["2 people and 3 agents."]);
    back(&mut live);
    there(&mut live, &was);
}

fn settled(live: &mut Live) {
    until(live, |l| {
        let open = l.rt.state.navigation.team.open.as_ref().unwrap();
        [
            &open.me,
            &open.users,
            &open.plugins,
            &open.tasks,
            &open.sessions,
        ]
        .into_iter()
        .chain(open.threads.values())
        .all(|load| !load.pending())
    });
}

/// 100 people, 300 agents and 1,000 tasks: worked out once, not for every frame.
#[test]
fn a_large_team_is_worked_out_only_when_something_changes() {
    let team = r#""teams":[{"id":"t","name":"Product","defaultRunnerId":"p0"}]"#;
    let people = (0..100).map(|i| {
        format!(r#"{{"id":"p{i}","name":"Person {i}","kind":"human","what":"Does things",{team}}}"#)
    });
    let agents = (0..300).map(|i| {
        format!(
            r#"{{"id":"a{i}","name":"Agent {i}","kind":"ai","what":"Writes code","ownerUserId":"p{}",{team}}}"#,
            i % 100
        )
    });
    let tasks: Vec<String> = (0..1000)
        .map(|i| format!(r#"{{"id":"t{i}","title":"Task {i}","ownerAgentId":"a{}","need":"input","state":"in_progress"}}"#, i % 300))
        .collect();
    let mut live = app();
    live.answer(
        "search_users",
        &format!("[{}]", people.chain(agents).collect::<Vec<_>>().join(",")),
    );
    live.answer("search_tasks", &format!("[{}]", tasks.join(",")));
    live.answer("search_threads", THREADS);
    let start = Instant::now();
    go(&mut live, "/teams/Product");
    says(&mut live, &["100 people and 300 agents."]);
    settled(&mut live);
    let opened = start.elapsed();
    let model = |live: &Live| {
        let open = live.rt.state.navigation.team.open.as_ref().unwrap();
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
    let _ = super::model(
        live.rt.state.navigation.team.open.as_ref().unwrap(),
        live.rt.state.clock(),
    );
    let worked = start.elapsed();
    let start = Instant::now();
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + super::TICK));
    live.poll();
    let tick = start.elapsed();
    assert!(!std::rc::Rc::ptr_eq(&before, &model(&live)));
    println!(
        "100 people, 300 agents, 1000 tasks: open {opened:?}, frame {frame:?}, lists {worked:?}, new tick {tick:?}"
    );
}

#[test]
fn choosing_dark_in_the_app_recolours_the_team_page() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    says(&mut live, &["2 people and 3 agents."]);
    settled(&mut live);
    let fill = |live: &Live| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("team-runner"))
            .unwrap()
            .fill
    };
    let light = fill(&live);
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    live.rt.update(|s, _| s.look = crate::design::Look::Dark);
    live.poll();
    assert_ne!(light, fill(&live));
}

#[test]
fn a_press_drawn_for_someone_else_goes_nowhere() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    says(&mut live, &["2 people and 3 agents."]);
    let (x, y) = live.rt.find("team-conversation").unwrap();
    live.rt.pointer_down(x, y);
    live.rt.state.status.as_mut().unwrap().user = "other".into();
    live.rt.pointer_up(x, y);
    live.rt.frame(1.);
    assert_eq!(address(&live), "/teams/Product");
}

#[test]
fn an_unlisted_runner_selects_the_first_person_even_with_identical_names() {
    let mut live = app();
    live.answer(
        "search_users",
        &USERS
            .replace("Finn Olsen", "Sam Ode")
            .replace(r#""defaultRunnerId":"u""#, r#""defaultRunnerId":"gone""#),
    );
    go(&mut live, "/teams/Product");
    press(&mut live, "team-runner");
    let menu = live.rt.popup_menu().unwrap();
    assert_eq!(menu.selected_id(), Some("bo"));
    assert!(menu.find("bo").unwrap().is_checked());
    assert!(!menu.find("u").unwrap().is_checked());
    live.rt.resolve_popup(Some("u")).unwrap();
    live.work();
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"edit_user {"id":"u","defaultRunnerFor":"t"}"#)
    );
}

#[test]
fn until_me_arrives_everyone_is_someone_else() {
    let mut live = app();
    live.fail("open_user");
    go(&mut live, "/teams/Product");
    settled(&mut live);
    assert!(heard(&live, "who-u").contains("Nothing waits for them."));
    assert!(!has(&live, "team-runner"));
}

fn hit(live: &mut Live, key: rune::Key) {
    let event = rune::KeyEvent {
        key,
        mods: Default::default(),
    };
    live.rt.key(event.clone());
    live.rt.key_up(event);
    live.rt.frame(1.);
}

#[test]
fn runner_keyboard_and_unanswered_changes_keep_the_last_read_value() {
    let mut live = app();
    live.fail("edit_user");
    go(&mut live, "/teams/Product");
    press(&mut live, "team-runner");
    live.rt.resolve_popup(None).unwrap();
    for key in [rune::Key::Down, rune::Key::Up, rune::Key::Text(" ".into())] {
        hit(&mut live, key);
        assert_eq!(live.rt.popup_menu().unwrap().selected_id(), Some("u"));
        live.rt.resolve_popup(None).unwrap();
    }
    hit(&mut live, rune::Key::Text("s".into()));
    live.work();
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"edit_user {"id":"bo","defaultRunnerFor":"t"}"#)
    );
    live.poll();
    press(&mut live, "team-runner");
    assert_eq!(live.rt.popup_menu().unwrap().selected_id(), Some("u"));
}

#[test]
fn a_second_pick_does_not_lose_the_first_successful_reload() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    settled(&mut live);
    live.answer("edit_user", "{}");
    press(&mut live, "team-runner");
    live.rt.resolve_popup(Some("bo")).unwrap();
    live.work();
    live.answer(
        "search_users",
        &USERS.replace(r#""defaultRunnerId":"u""#, r#""defaultRunnerId":"bo""#),
    );
    live.refuse("edit_user", "No longer a member");
    live.click("team-runner");
    live.rt.resolve_popup(Some("bo")).unwrap();
    says(&mut live, &["No longer a member"]);
    settled(&mut live);
    press(&mut live, "team-runner");
    assert_eq!(live.rt.popup_menu().unwrap().selected_id(), Some("bo"));
}

#[test]
fn a_failed_reread_unmounts_the_people_until_retry() {
    let mut live = app();
    let address = "/teams/%C3%89%20%2F%20%25";
    let users = USERS.replace("Product", "É / %");
    live.answer("search_users", &users);
    go(&mut live, address);
    says(&mut live, &["2 people and 3 agents."]);
    settled(&mut live);
    live.refuse("search_users", "Gone");
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["This team did not load.", "Gone"]);
    live.asked();
    live.rt.update(|s, _| s.changed("conversations"));
    settled(&mut live);
    assert!(!live.asked().contains(&"search_threads".into()));
    live.answer("search_users", &users);
    press(&mut live, "failed-retry");
    says(&mut live, &["2 people and 3 agents."]);
    settled(&mut live);
    assert_eq!(
        live.asked()
            .iter()
            .filter(|a| *a == "search_threads")
            .count(),
        2
    );
    live.answer("search_users", USERS);
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["There is no team called É / %."]);
}

#[test]
fn leaving_an_unsaved_add_form_returns_to_the_team() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    for escape in [true, false] {
        says(&mut live, &["2 people and 3 agents."]);
        press(&mut live, "team-add-someone");
        says(&mut live, &["Team: Product"]);
        live.rt
            .update(|s, _| s.navigation.people.settings.name.text = "Draft".into());
        if escape {
            hit(&mut live, rune::Key::Escape);
        } else {
            press(&mut live, "people-back");
        }
        says(&mut live, &["2 people and 3 agents."]);
        assert_eq!(address(&live), "/teams/Product");
    }
    assert!(!live.sent().iter().any(|r| r.starts_with("edit_user ")));
}

#[test]
fn tab_visits_people_and_agents_before_actions_and_setup() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    settled(&mut live);
    let mut order = Vec::new();
    for _ in 0..50 {
        hit(&mut live, rune::Key::Tab);
        if let Some(key) = live.focused() {
            order.push(key.clone());
            if key == "team-add-plugin" {
                break;
            }
        }
    }
    let first = order
        .iter()
        .position(|k| k == "who-bo")
        .expect("first person");
    assert_eq!(
        &order[first..],
        [
            "who-bo",
            "who-u",
            "who-bot",
            "who-grow",
            "who-fac",
            "team-workflows",
            "team-add-someone",
            "team-conversation",
            "team-runner",
            "plugin-skills@o",
            "plugin-habits@t",
            "team-add-plugin"
        ]
    );
}

#[test]
fn only_people_still_here_are_read_on_conversation_changes() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    settled(&mut live);
    let reads = |l: &Live| {
        l.sent()
            .into_iter()
            .filter(|r| r.starts_with("search_threads "))
            .count()
    };
    assert_eq!(reads(&live), 2);
    live.answer(
        "search_users",
        &USERS.replace(
            r#""name":"Sam Ode","kind":"human","status":"active""#,
            r#""name":"Sam Ode","kind":"human","status":"retired""#,
        ),
    );
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["1 person and 3 agents."]);
    assert_eq!(reads(&live), 2);
    live.rt.update(|s, _| s.changed("conversations"));
    settled(&mut live);
    assert_eq!(reads(&live), 3);
    assert_eq!(
        live.sent().last().unwrap(),
        r#"search_threads {"member":"u"}"#
    );
    live.answer("search_users", USERS);
    go(&mut live, "/teams/Olsen%20Labs");
    settled(&mut live);
    assert_eq!(reads(&live), 4);
    back(&mut live);
    settled(&mut live);
    assert_eq!(reads(&live), 6);
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    settled(&mut live);
    assert_eq!(reads(&live), 7);
    assert_eq!(address(&live), "/teams/Olsen%20Labs");
    live.rt
        .update(|s, _| s.status.as_mut().unwrap().link.workspace = "another".into());
    live.poll();
    assert!(live.rt.state.navigation.team.open.is_none());
}

#[test]
fn leaving_the_team_drops_an_open_runner_choice() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    press(&mut live, "team-runner");
    go(&mut live, "/teams/Olsen%20Labs");
    settled(&mut live);
    live.rt.resolve_popup(Some("bo")).unwrap();
    live.work();
    assert!(!live.sent().iter().any(|r| r.starts_with("edit_user ")));
}
