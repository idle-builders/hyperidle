//! A plugin's page and the dialog that adds one, through the real screens, against a server a
//! test changes. The scenarios of plugins.spec.ts.
use crate::{
    navigation::{Destination, refresh_tests::Live},
    route::Route,
    work::tests::until,
};
use rune::{Key, KeyEvent, Mods};
use std::time::Instant;

const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[
{"id":"u","name":"Finn Olsen","kind":"human","status":"active","teams":[{"id":"t","name":"Product"},{"id":"o","name":"Olsen Labs"}]},
{"id":"maya","name":"Maya Chen","kind":"human","status":"active","teams":[{"id":"o","name":"Olsen Labs"}]},
{"id":"fac","name":"Facilitation","kind":"ai","status":"active","what":"Keeps how we work written down.","teams":[{"id":"o","name":"Olsen Labs"}]}]"#;
const ME: &str = r#"{"user":{"id":"u","name":"Finn Olsen","kind":"human","teams":[{"id":"t","name":"Product"}]}}"#;
const AGENT: &str = r#"{"user":{"id":"fac","name":"Facilitation","kind":"ai","status":"active","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"o","name":"Olsen Labs"}]},"documentIds":[]}"#;
const PAGE: &str = "/plugins/habits%40o?team=Olsen%20Labs";

/// Team habits, installed for Olsen Labs, with what the team changed since.
fn habits(state: &str, detached: bool) -> String {
    let at = if detached {
        r#""2029-12-24T10:00:00Z""#
    } else {
        "null"
    };
    format!(
        r#"{{"id":"habits@o","name":"team-habits","version":"1.2.0","description":"Keeps how the team works.","state":"{state}","scope":{{"kind":"team","teamId":"o"}},"source":{{"kind":"folder","address":"/plugins/team-habits","found":true}},"installedBy":"u","installedAt":"2029-07-15T10:00:00Z","contributions":[
{{"kind":"agent","entityId":"fac","label":"Facilitation","key":"a","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}},
{{"kind":"workflow","entityId":"r1","label":"Every Friday at 16:00","key":"r1","slot":null,"agentId":"fac","detachedAt":null,"detachedBy":null}},
{{"kind":"document","entityId":"d1","label":"Facilitation identity","key":"id","slot":"agent_file","agentId":"fac","detachedAt":{at},"detachedBy":"maya"}},
{{"kind":"document","entityId":"s1","label":"Read how a task went","key":"s1","slot":"skill","agentId":null,"detachedAt":null,"detachedBy":null}},
{{"kind":"mcp_server","entityId":"srv","label":"notes","key":"srv","slot":null,"agentId":null,"detachedAt":null,"detachedBy":null}}]}}"#
    )
}

const SKILLS: &str = r#"{"id":"skills","name":"discipline-skills","version":"1.0.0","description":"Craft guidance.","state":"available","adds":[
{"kind":"document","slot":"skill","label":"builder","agent":null,"what":null},
{"kind":"document","slot":"skill","label":"designer","agent":null,"what":null}]}"#;

fn listed(rows: &[&str]) -> String {
    format!("[{}]", rows.join(","))
}

fn app() -> Live {
    let live = Live::new();
    live.answer("open_user", ME);
    live.answer("search_users", USERS);
    live.answer(
        "search_plugins",
        &listed(&[&habits("enabled", true), SKILLS]),
    );
    live.answer("search_tasks", "[]");
    live.answer("search_threads", "[]");
    live.answer("search_sessions", "[]");
    live.answer("search_documents", "[]");
    live.answer("search_workflows", "[]");
    live.answer("edit_plugin", r#"{"id":"habits@o"}"#);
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

fn forward(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    live.poll();
}

fn hit(live: &mut Live, key: Key) {
    live.rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
}

fn open(live: &Live) -> bool {
    live.rt.state.navigation.dialog.is_some()
}

/// The changes asked for so far, oldest first.
fn edits(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter_map(|r| r.strip_prefix("edit_plugin ").map(str::to_owned))
        .collect()
}

/// Both are sent by the old page after a press.
fn read_again(live: &mut Live) {
    until(live, |live| {
        let sent = live.sent();
        let after = sent.iter().rposition(|r| r.starts_with("edit_plugin "));
        after.is_some_and(|at| {
            ["search_plugins {}", "search_users {}"]
                .iter()
                .all(|read| sent[at..].iter().any(|r| r == read))
        })
    });
}

/// Everything sent has been answered and heard.
fn settled(live: &mut Live) {
    let end = Instant::now() + std::time::Duration::from_secs(10);
    while !live.rt.state.navigation.places.plugin_writes.is_empty() {
        live.work();
        live.poll_after(0.);
        assert!(Instant::now() < end, "never answered");
    }
    live.work();
    live.poll();
}

fn label(live: &Live, key: &str) -> String {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_default()
}

fn disabled(live: &mut Live, name: &str) -> bool {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .any(|(_, n)| n.label() == Some(name) && n.is_disabled())
}

#[test]
fn a_teams_box_opens_the_page_which_lists_what_the_plugin_added_and_changed() {
    let mut live = app();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    go(&mut live, "/teams/Olsen%20Labs");
    press(&mut live, "plugin-habits@o");
    there(&mut live, PAGE);
    says(
        &mut live,
        &[
            "Plugin",
            "Keeps how the team works.",
            "Team habits",
            "Olsen Labs\u{a0}›",
            "On. It added 1 agent, 1 skill, 1 reason to start and 1 service.",
            "Its agents join the team it is added for. Everything it adds is ordinary, and yours to change.",
            "Agents",
            "Facilitation",
            "Keeps how we work written down.",
            "Instructions, 1 skill and 1 reason to start",
            "Skills",
            "Read how a task went",
            "For every agent in Olsen Labs",
            "Reasons to start",
            "Every Friday at 16:00",
            "Starts Facilitation",
            "Services",
            "notes",
            "An MCP server that comes with the plugin",
            "On",
            "Switch off",
            "Remove",
            "Plugin · version 1.2.0",
            "From the folder /plugins/team-habits",
            "For the Olsen Labs team",
            "Installed 15 July by you",
            "Changed by the team",
            "Facilitation's instructions",
            "Maya edited them 2 weeks ago",
            "Put the plugin's version back",
            "A newer version of the plugin leaves these alone.",
            "Off, or removed",
        ],
    );
    assert_eq!(
        label(&live, "plugin-restore-id"),
        "Put the plugin's version back: Facilitation's instructions"
    );
    // The agent opens its page, whose line leads back here.
    live.answer("open_user", AGENT);
    press(&mut live, "plugin-agent-0");
    there(&mut live, "/people/fac");
    says(&mut live, &["Came with the plugin Team habits"]);
    press(&mut live, "person-plugin");
    there(&mut live, PAGE);
    back(&mut live);
    there(&mut live, "/people/fac");
    forward(&mut live);
    there(&mut live, PAGE);
    // The crumb goes to the team it was opened from.
    press(&mut live, "crumb-team");
    there(&mut live, "/teams/Olsen%20Labs");
}

#[test]
fn the_team_named_in_the_address_counts_else_your_first_one() {
    for (address, crumb) in [
        ("/plugins/skills", "Product"),
        ("/plugins/skills?team=Gone", "Product"),
        ("/plugins/skills?team=Olsen%20Labs", "Olsen Labs"),
    ] {
        let mut live = app();
        go(&mut live, address);
        says(
            &mut live,
            &[
                &format!("{crumb}\u{a0}›"),
                "Not installed",
                &format!("For the {crumb} team"),
            ],
        );
    }
}

#[test]
fn switching_and_putting_the_version_back_send_the_press_and_read_again() {
    let mut live = app();
    go(&mut live, PAGE);
    says(&mut live, &["Switch off"]);
    live.answer("search_plugins", &listed(&[&habits("disabled", true)]));
    press(&mut live, "plugin-switch");
    read_again(&mut live);
    says(
        &mut live,
        &[
            "Off. What it added is paused, not gone.",
            "Paused with the plugin",
            "Off",
            "Switch on",
        ],
    );
    live.answer("search_plugins", &listed(&[&habits("enabled", true)]));
    press(&mut live, "plugin-switch");
    says(&mut live, &["Switch off"]);
    live.answer("search_plugins", &listed(&[&habits("enabled", false)]));
    press(&mut live, "plugin-restore-id");
    until(&mut live, |live| !has(live, "plugin-restore-id"));
    assert_eq!(
        edits(&live),
        [
            r#"{"id":"habits@o","state":"disabled"}"#,
            r#"{"id":"habits@o","state":"enabled"}"#,
            r#"{"id":"habits@o","restore":{"contribution":"id"}}"#,
        ]
    );
}

#[test]
fn a_refusal_shows_every_reason_until_the_next_press_and_no_answer_changes_nothing() {
    let mut live = app();
    go(&mut live, PAGE);
    says(&mut live, &["Switch off"]);
    live.answer(
        "edit_plugin",
        r#"={"ok":false,"problems":[{"message":"Not now."},{"message":"Not here."}]}"#,
    );
    press(&mut live, "plugin-switch");
    says(&mut live, &["Not now. Not here."]);
    read_again(&mut live);
    // The next press takes the line away at once, and an answer that never comes reads nothing.
    live.answer("edit_plugin", "@200 OK\nnot an answer");
    let before = live.sent().len();
    press(&mut live, "plugin-switch");
    live.poll();
    assert!(!live.shows("Not now. Not here."));
    settled(&mut live);
    assert!(
        !live.sent()[before..]
            .iter()
            .any(|r| r.starts_with("search_"))
    );
    // Two quick presses send two.
    live.click("plugin-switch");
    live.click("plugin-switch");
    settled(&mut live);
    assert_eq!(edits(&live).len(), 4);
}

#[test]
fn remove_goes_to_the_team_where_undo_switches_it_on_again() {
    let mut live = app();
    go(&mut live, PAGE);
    says(&mut live, &["Remove"]);
    live.answer("search_plugins", &listed(&[SKILLS]));
    press(&mut live, "plugin-remove");
    there(&mut live, "/teams/Olsen%20Labs");
    says(&mut live, &["Team habits is removed.", "Undo"]);
    assert_eq!(edits(&live), [r#"{"id":"habits@o","remove":true}"#]);
    // The line is kept by the page's place in the history.
    back(&mut live);
    there(&mut live, PAGE);
    forward(&mut live);
    says(&mut live, &["Team habits is removed."]);
    live.rt.update(|s, tx| {
        s.go(Route::parse("/teams/Product"), tx);
    });
    says(&mut live, &["Product"]);
    until(&mut live, |live| !live.shows("Team habits is removed."));
    back(&mut live);
    says(&mut live, &["Team habits is removed."]);
    // Undo switches it on, whatever the server says, and the line is gone for good.
    live.answer(
        "search_plugins",
        &listed(&[&habits("enabled", false), SKILLS]),
    );
    live.refuse("edit_plugin", "Too late.");
    press(&mut live, "team-undo");
    until(&mut live, |live| {
        !live.shows("Team habits is removed.") && live.shows("Team habits")
    });
    assert_eq!(edits(&live)[1], r#"{"id":"habits@o","state":"enabled"}"#);
    back(&mut live);
    forward(&mut live);
    says(&mut live, &["Team habits"]);
    assert!(!live.shows("Team habits is removed."));
}

#[test]
fn install_takes_the_page_of_the_new_plugin_in_place_of_this_one() {
    let mut live = app();
    go(&mut live, "/teams/Product");
    press(&mut live, "plugin-skills");
    there(&mut live, "/plugins/skills?team=Product");
    says(
        &mut live,
        &[
            "Not installed",
            "Not installed. Installing adds 2 skills.",
            "It adds no agents.",
            "Everything it adds is ordinary, and yours to change.",
            "Comes with HyperIdle",
            "For the Product team",
        ],
    );
    assert!(!live.shows("Off, or removed"));
    live.answer("edit_plugin", r#"{"id":"skills@t"}"#);
    live.answer(
        "search_plugins",
        &listed(&[r#"{"id":"skills@t","name":"discipline-skills","version":"1.0.0","state":"enabled","scope":{"kind":"team","teamId":"t"},"source":{"kind":"bundled","address":"discipline-skills","found":true},"installedAt":"2030-01-07T09:00:00Z","contributions":[]}"#]),
    );
    press(&mut live, "plugin-install");
    there(&mut live, "/plugins/skills%40t?team=Product");
    says(&mut live, &["Installed 7 January", "On"]);
    assert_eq!(
        edits(&live),
        [r#"{"source":{"kind":"bundled","name":"skills","scope":{"kind":"team","teamId":"t"}}}"#]
    );
    // Back does not return to the plugin that was not installed.
    back(&mut live);
    there(&mut live, "/teams/Product");
}

#[test]
fn an_install_lands_even_after_the_page_was_left_and_a_refusal_stays_with_it() {
    let mut live = app();
    go(&mut live, "/plugins/skills?team=Product");
    says(&mut live, &["Install"]);
    live.answer("edit_plugin", r#"{"id":"skills@t"}"#);
    live.click("plugin-install");
    go(&mut live, "/teams/Product");
    there(&mut live, "/plugins/skills%40t?team=Product");

    let mut live = app();
    go(&mut live, "/plugins/skills?team=Product");
    says(&mut live, &["Install"]);
    live.refuse("edit_plugin", "It would not clone.");
    live.click("plugin-install");
    go(&mut live, "/teams/Product");
    settled(&mut live);
    assert_eq!(address(&live), "/teams/Product");
    press(&mut live, "plugin-skills");
    says(&mut live, &["Install"]);
    assert!(!live.shows("It would not clone."));
}

#[test]
fn a_page_is_blank_while_read_and_says_why_it_did_not_load() {
    let mut live = app();
    live.before_answers(|live| {
        go(live, PAGE);
        assert!(!live.shows("Plugin"));
    });
    says(&mut live, &["Team habits"]);

    let mut live = app();
    go(&mut live, "/plugins/nope");
    says(
        &mut live,
        &[
            "Plugin",
            "This plugin did not load.",
            "There is no plugin nope here.",
        ],
    );
    press(&mut live, "failed-retry");
    says(
        &mut live,
        &["Tried again just now. There is no plugin nope here."],
    );

    // Once it loads, the next failure has not been tried yet.
    let mut live = app();
    live.refuse("search_plugins", "Not for you.");
    go(&mut live, PAGE);
    press(&mut live, "failed-retry");
    says(&mut live, &["Tried again just now. Not for you."]);
    live.answer("search_plugins", &listed(&[&habits("enabled", true)]));
    press(&mut live, "failed-retry");
    says(&mut live, &["Switch off"]);
    live.refuse("search_plugins", "Gone quiet.");
    press(&mut live, "plugin-switch");
    says(&mut live, &["This plugin did not load.", "Gone quiet."]);
    assert!(!live.shows("Tried again just now. Gone quiet."));

    let mut live = app();
    live.answer("search_plugins", r#"={"ok":false,"problems":[]}"#);
    go(&mut live, PAGE);
    says(&mut live, &["There is no plugin habits@o here."]);

    let mut live = app();
    live.refuse("search_plugins", "Not for you.");
    go(&mut live, PAGE);
    says(&mut live, &["This plugin did not load.", "Not for you."]);
}

/// What the Where field says while empty.
fn placeholder(live: &mut Live) -> String {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Where"))
        .and_then(|(_, n)| n.placeholder().map(str::to_owned))
        .unwrap_or_default()
}

/// The Add a plugin dialog of Olsen Labs.
fn adding() -> Live {
    let mut live = app();
    go(&mut live, "/teams/Olsen%20Labs");
    press(&mut live, "team-add-plugin");
    until(&mut live, |live| has(live, "dlg-team-1"));
    live
}

fn type_where(live: &mut Live, words: &str) {
    live.click("dlg-where");
    live.write(words);
}

#[test]
fn the_dialog_says_what_each_source_takes_and_what_is_missing() {
    let mut live = adding();
    says(
        &mut live,
        &[
            "Add a plugin",
            "A plugin adds ready-made agents, skills, reasons to start and services. Everything it adds is yours to change.",
            "From",
            "A git address",
            "A folder",
            "A zip file",
            "Where",
            "The address of the repository the plugin is in.",
            "For",
            "Olsen Labs",
            "Product",
            "A plugin's agents join the team it is added for.",
            "Cancel",
            "Add",
        ],
    );
    assert_eq!(
        placeholder(&mut live),
        "https://github.com/owner/repository"
    );
    live.click("dlg-from-1");
    says(&mut live, &["A folder on the computer HyperIdle runs on."]);
    assert_eq!(placeholder(&mut live), "/path/to/the/plugin");
    live.click("dlg-from-2");
    says(
        &mut live,
        &["A zip file on the computer HyperIdle runs on."],
    );
    assert_eq!(placeholder(&mut live), "/path/to/the/plugin.zip");
    live.click("dialog-done");
    says(&mut live, &["Say where the plugin is."]);
    // The team picked is gone: it was renamed while the dialog was open.
    live.click("dlg-team-1");
    type_where(&mut live, "/a");
    live.answer("search_users", &USERS.replace("Product", "Goods"));
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Goods"]);
    live.click("dialog-done");
    says(&mut live, &["Pick a team to install the plugin for."]);
    assert!(edits(&live).is_empty());
}

#[test]
fn each_source_is_sent_as_typed_and_the_added_plugin_opens() {
    for (from, typed, team, source) in [
        (
            0,
            "  https://host/repo  ",
            None,
            r#"{"kind":"git","url":"https://host/repo","scope":{"kind":"team","teamId":"o"}}"#,
        ),
        (
            1,
            "/plugins/notes",
            Some("dlg-team-1"),
            r#"{"kind":"folder","path":"/plugins/notes","scope":{"kind":"team","teamId":"t"}}"#,
        ),
        (
            2,
            "/plugins/notes.zip",
            None,
            r#"{"kind":"zip","path":"/plugins/notes.zip","scope":{"kind":"team","teamId":"o"}}"#,
        ),
    ] {
        let mut live = adding();
        live.click(&format!("dlg-from-{from}"));
        if let Some(team) = team {
            live.click(team);
        }
        type_where(&mut live, typed);
        // Return in the field sends the form.
        hit(&mut live, Key::Enter);
        let team = if team.is_some() {
            "Product"
        } else {
            "Olsen%20Labs"
        };
        there(&mut live, &format!("/plugins/habits%40o?team={team}"));
        assert_eq!(
            edits(&live),
            [crate::local::sorted(&format!(r#"{{"source":{source}}}"#))]
        );
        assert!(!open(&live));
    }
}

#[test]
fn a_refused_add_says_why_and_a_second_press_sends_again() {
    let mut live = adding();
    live.answer(
        "edit_plugin",
        r#"={"ok":false,"problems":[{"message":"Plugin manifest is missing."},{"message":"Nothing to add."}]}"#,
    );
    type_where(&mut live, "/plugins/none");
    live.click("dialog-done");
    live.click("dialog-done");
    says(&mut live, &["Plugin manifest is missing. Nothing to add."]);
    until(&mut live, |live| edits(live).len() == 2);
    assert!(open(&live));
    assert_eq!(address(&live), "/teams/Olsen%20Labs");
}

#[test]
fn cancel_and_escape_close_the_dialog_and_a_sent_add_still_lands() {
    let mut live = adding();
    live.click("dialog-cancel");
    live.poll();
    assert!(!open(&live));
    press(&mut live, "team-add-plugin");
    until(&mut live, |live| has(live, "dlg-team-1"));
    type_where(&mut live, "half");
    hit(&mut live, Key::Escape);
    assert!(!open(&live));
    // A fresh dialog starts empty.
    press(&mut live, "team-add-plugin");
    until(&mut live, |live| has(live, "dlg-team-1"));
    type_where(&mut live, "/plugins/notes");
    live.click("dialog-done");
    live.click("dialog-cancel");
    there(&mut live, "/plugins/habits%40o?team=Olsen%20Labs");
    until(&mut live, |live| {
        live.rt.state.navigation.destination == Destination::Plugin
    });
}

#[test]
fn an_agent_of_a_plugin_not_installed_does_not_open() {
    let mut live = app();
    live.answer(
        "search_plugins",
        &listed(&[r#"{"id":"demo","name":"demo-agents","version":"1","state":"available","adds":[{"kind":"agent","slot":null,"label":"Ops","agent":null,"what":"Keeps deploys healthy."}]}"#]),
    );
    go(&mut live, "/plugins/demo?team=Product");
    says(&mut live, &["Ops"]);
    assert!(disabled(&mut live, "OP Ops Keeps deploys healthy."));
    live.click("plugin-agent-0");
    live.poll();
    assert_eq!(address(&live), "/plugins/demo?team=Product");
}

#[test]
fn another_person_or_workspace_never_inherits_an_install_answer() {
    for person in [true, false] {
        let mut live = app();
        go(&mut live, "/plugins/skills?team=Product");
        says(&mut live, &["Install"]);
        live.click("plugin-install");
        // Without a poll, which would already take the answer.
        let end = Instant::now() + std::time::Duration::from_secs(10);
        while edits(&live).is_empty() {
            assert!(Instant::now() < end, "nothing was sent");
            std::thread::yield_now();
        }
        let mut other = live.rt.state.status.clone().unwrap();
        if person {
            other.user = "someone-else".into();
        } else {
            other.link.workspace = "elsewhere".into();
        }
        let (tell, updates) = std::sync::mpsc::channel();
        live.rt.state.updates = Some(updates);
        tell.send((Ok(other), None, false, None)).unwrap();
        live.poll();
        assert_eq!(live.rt.state.navigation.destination, Destination::Home);
        assert!(live.rt.state.navigation.places.history.previous().is_none());
    }
}

#[test]
fn a_missing_undo_answer_keeps_the_offer_and_two_presses_send_two() {
    let mut live = app();
    go(&mut live, PAGE);
    press(&mut live, "plugin-remove");
    go(&mut live, "/teams/Product");
    says(&mut live, &["Team habits is removed."]);
    live.answer("edit_plugin", "@200 OK\nnot json");
    press(&mut live, "team-undo");
    settled(&mut live);
    assert!(live.shows("Team habits is removed."));
    live.answer("edit_plugin", "{}");
    live.click("team-undo");
    live.click("team-undo");
    settled(&mut live);
    until(&mut live, |l| !l.shows("Team habits is removed."));
    assert_eq!(edits(&live).len(), 4);
    back(&mut live);
    there(&mut live, "/teams/Product");
}

#[test]
fn the_team_coming_back_reopens_a_fresh_plugin_form() {
    let mut live = adding();
    type_where(&mut live, "/before");
    live.refuse("search_users", "Unavailable.");
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Unavailable."]);
    assert!(!open(&live));
    live.answer("search_users", USERS);
    press(&mut live, "failed-retry");
    press(&mut live, "dialog-done");
    says(&mut live, &["Say where the plugin is."]);
    live.rt.pointer_down(5., 5.);
    live.rt.pointer_up(5., 5.);
    until(&mut live, |l| !open(l));
}

#[test]
fn people_change_live_but_a_vanished_plugin_is_only_noticed_on_reread() {
    let mut live = app();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    go(&mut live, PAGE);
    says(&mut live, &["Maya edited them 2 weeks ago"]);
    live.answer("search_plugins", "[]");
    live.answer("search_users", &USERS.replace("Maya", "Robin"));
    live.rt.update(|s, _| {
        s.look = crate::design::Look::Dark;
        s.changed("users");
    });
    says(&mut live, &["Robin edited them 2 weeks ago"]);
    live.answer("edit_plugin", r#"={"ok":false,"problems":[]}"#);
    press(&mut live, "plugin-switch");
    says(&mut live, &["There is no plugin habits@o here."]);
}

#[test]
fn without_a_team_install_does_nothing_and_the_named_team_still_works_without_me() {
    let mut live = app();
    live.answer("open_user", "{}");
    live.answer(
        "search_plugins",
        &listed(&[&SKILLS.replacen("skills", "a+b/@?&", 1)]),
    );
    go(&mut live, "/plugins/a%2Bb%2F%40%3F%26");
    press(&mut live, "plugin-install");
    settled(&mut live);
    assert!(edits(&live).is_empty());
    go(&mut live, "/plugins/a%2Bb%2F%40%3F%26?team=Product");
    says(&mut live, &["For the Product team"]);
    press(&mut live, "plugin-install");
    there(&mut live, "/plugins/habits%40o?team=Product");
    assert!(edits(&live)[0].contains(r#""name":"a+b/@?&""#));
}

#[test]
fn changing_source_keeps_the_address_and_a_success_after_a_refusal_still_opens() {
    let mut live = adding();
    let path = format!("/{}", "sample/".repeat(60));
    type_where(&mut live, &path);
    live.click("dlg-from-1");
    live.refuse("edit_plugin", "Try another source.");
    press(&mut live, "dialog-done");
    says(&mut live, &["Try another source."]);
    live.answer("edit_plugin", r#"{"id":"habits@o"}"#);
    live.click("dlg-from-2");
    press(&mut live, "dialog-done");
    go(&mut live, "/teams/Product");
    there(&mut live, PAGE);
    assert_eq!(edits(&live).len(), 2);
    assert!(edits(&live).iter().all(|body| body.contains(&path)));
    back(&mut live);
    there(&mut live, "/teams/Product");
}

#[test]
fn tab_from_add_a_plugin_visits_the_choices_field_and_actions_in_order() {
    let mut live = adding();
    assert_eq!(live.focused().as_deref(), Some("team-add-plugin"));
    for key in [
        "dlg-from-0",
        "dlg-from-1",
        "dlg-from-2",
        "dlg-where",
        "dlg-team-0",
        "dlg-team-1",
        "dialog-cancel",
        "dialog-done",
    ] {
        hit(&mut live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some(key));
    }
}

#[test]
fn a_slow_plugin_change_never_stands_in_the_way_of_other_requests() {
    let mut live = app();
    go(&mut live, PAGE);
    says(&mut live, &["Switch off"]);
    // Everything else is sent one after another through here.
    live.rt.state.commands = None;
    press(&mut live, "plugin-switch");
    until(&mut live, |live| edits(live).len() == 1);
}
