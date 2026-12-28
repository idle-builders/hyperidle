//! Find over the page: what it asks and lists, its keys and mouse, and where a hit goes.
use super::*;
use rune::{Key, KeyEvent, Mods};

const USERS: &str = r#"[{"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"}]},
    {"id":"b2","name":"Scribe","kind":"ai","ownerUserId":"u","createdAt":"2029-06-01T00:00:00Z"},
    {"id":"b1","name":"Builder","kind":"ai","ownerUserId":"u","createdAt":"2029-01-01T00:00:00Z"},
    {"id":"s","name":"Shared","kind":"ai","ownerUserId":"m","createdAt":"2028-01-01T00:00:00Z"}]"#;

fn hit(id: &str, title: &str, team: &str, more: &str) -> String {
    format!(
        r#"{{"id":"{id}","title":"{title}","snippet":"Every Trial ends","team":{team},"at":"2030-01-07T09:48:00Z"{more}}}"#
    )
}

fn found() -> String {
    format!(
        r#"@200 OK
{{"conversations":[{}],"work":[{}],"documents":[{}],"apps":[{}]}}"#,
        hit("th-ask", "Trial talk", "null", ""),
        hit("tk-a", "Trial task", r#""Growth""#, ""),
        hit("d1", "Trial doc", r#""Product""#, ""),
        hit(
            "m1",
            "Trial app",
            "null",
            r#","kind":"message","on":{"kind":"thread","id":"th-ask"}"#
        ),
    )
}

const NOTHING: &str = "@200 OK\n{\"conversations\":[],\"work\":[],\"documents\":[],\"apps\":[]}";

/// The app with its agents read, on the conversation that asks.
fn at_work() -> Live {
    let mut live = app();
    live.answer("search_users", USERS);
    live.rt
        .update(|s, _| s.sidebar.as_mut().unwrap().data.reload_users());
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.users().count() == 4
    });
    live.asked();
    live
}

fn press(live: &mut Live, key: Key, mods: Mods) {
    live.rt.key(KeyEvent { key, mods });
    live.rt.frame(0.01);
}

fn plain(live: &mut Live, key: Key) {
    press(live, key, Mods::default());
}

fn cmd(live: &mut Live, letter: char) {
    press(
        live,
        Key::Command(letter),
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
}

fn open(live: &mut Live) {
    live.rt.update(|s, tx| {
        let event = KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        assert!(crate::sidebar::keys(s, &event, tx));
    });
    live.rt.frame(0.01);
    assert_eq!(live.focused().as_deref(), Some("find-query"));
}

/// Types into the box and draws it.
fn typed(live: &mut Live, words: &str) {
    live.write(words);
    live.rt.frame(0.01);
}

/// Lets the wait after typing pass and answers what was asked.
fn answered(live: &mut Live) {
    for _ in 0..4 {
        live.poll_after(0.1);
    }
    wait(live, |s| !s.find.searching());
}

fn search(live: &mut Live, words: &str, answer: &str) {
    live.answer(&format!("search?q={words}"), answer);
    typed(live, words);
    answered(live);
}

fn has(live: &Live, key: &str) -> bool {
    live.rt
        .elements()
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn picked(live: &Live) -> Vec<String> {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.is_selected() == Some(true))
        .filter_map(|(_, node)| node.author_id().filter(|key| is_hit(key)))
        .map(str::to_owned)
        .collect()
}

fn is_hit(key: &str) -> bool {
    key.starts_with("find-hit-")
}

/// The hits' keys, top to bottom.
fn hits(live: &Live) -> Vec<String> {
    let mut hits: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key.filter(|k| is_hit(k))?)))
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    hits.into_iter().map(|h| h.1).collect()
}

const DOC: &str = "find-hit-/knowledge/d1";
const APP: &str = "find-hit-/conversations/th-ask?app=message%3Ath-ask%3Am1";
const TALK: &str = "find-hit-/conversations/th-ask";
const TASK: &str = "find-hit-/work/tk-a";

#[test]
fn it_asks_a_moment_after_typing_and_lists_the_four_groups_with_where_each_lives() {
    let mut live = at_work();
    open(&mut live);
    assert!(live.shows("Type to find threads, tasks, documents and apps."));
    assert!(!has(&live, "ask-from-find"));
    live.answer("search?q=trial", &found());
    typed(&mut live, "trial ");
    live.poll_after(0.1);
    live.poll_after(0.04);
    assert!(live.asked().is_empty(), "nothing is asked inside 150 ms");
    for _ in 0..3 {
        live.poll_after(0.1);
    }
    wait(&mut live, |s| !s.find.searching());
    assert_eq!(live.asked(), ["search?q=trial"]);
    assert_eq!(hits(&live), [DOC, APP, TALK, TASK]);
    for said in [
        "Knowledge",
        "Apps",
        "Conversations",
        "Work",
        "Knowledge · Product",
        "Apps · 12m",
        "Conversations · 12m",
        "Work · Growth",
        "Document",
        "↵ open",
        "move",
        "ask instead",
    ] {
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
    assert_eq!(label(&live, "ask-from-find"), "Ask Builder about “trial”");
    assert_eq!(picked(&live), [DOC]);
    // Space at the end is the same question.
    typed(&mut live, " ");
    answered(&mut live);
    assert_eq!(live.asked(), Vec::<String>::new());
}

#[test]
fn an_empty_box_waiting_nothing_found_and_a_refusal_show_as_the_old_app_shows_them() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "zz");
    assert!(has(&live, "ask-from-find"));
    assert!(!live.shows("Nothing found for “zz”. Tab asks an agent instead."));
    live.answer("search?q=zz", NOTHING);
    answered(&mut live);
    assert!(live.shows("Nothing found for “zz”. Tab asks an agent instead."));
    for _ in 0..2 {
        plain(&mut live, Key::Backspace);
    }
    assert!(live.shows("Type to find threads, tasks, documents and apps."));
    assert!(hits(&live).is_empty());

    // The last answer stays on screen while newer words wait and when they are refused.
    search(&mut live, "trial", &found());
    assert_eq!(hits(&live).len(), 4);
    typed(&mut live, "x");
    assert_eq!(hits(&live).len(), 4);
    answered(&mut live);
    assert_eq!(hits(&live).len(), 4);

    // An answer to older words never replaces the newer one.
    live.answer("search?q=trialxa", &found());
    live.answer("search?q=trialxab", NOTHING);
    typed(&mut live, "a");
    for _ in 0..3 {
        live.poll_after(0.1);
    }
    typed(&mut live, "b");
    for _ in 0..3 {
        live.poll_after(0.1);
    }
    wait(&mut live, |s| !s.find.searching());
    assert!(hits(&live).is_empty());
}

#[test]
fn arrows_stop_at_the_ends_the_pointer_picks_and_return_opens() {
    let mut live = at_work();
    open(&mut live);
    search(&mut live, "trial", &found());
    plain(&mut live, Key::Up);
    assert_eq!(picked(&live), [DOC]);
    plain(&mut live, Key::Down);
    assert_eq!(picked(&live), [APP]);
    for _ in 0..5 {
        plain(&mut live, Key::Down);
    }
    assert_eq!(picked(&live), [TASK]);
    assert!(live.shows("Task"));
    let (x, y) = live.rt.find(TALK).unwrap();
    live.rt.pointer_move(x, y);
    live.rt.frame(0.01);
    live.rt.frame(0.01);
    assert_eq!(picked(&live), [TALK]);
    assert!(live.shows("Thread"));
    // Command held changes nothing.
    press(
        &mut live,
        Key::Enter,
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
    assert_eq!(address(&live), "/conversations/th-ask");
    assert!(!live.rt.state.find.active);
    assert_eq!(live.focused(), None);

    open(&mut live);
    assert!(live.shows("Type to find threads, tasks, documents and apps."));
    live.rt.pointer_move(1., 1.);
    search(&mut live, "trial", &found());
    live.click(APP);
    assert!(!live.rt.state.find.active);
    assert_eq!(
        address(&live),
        "/conversations/th-ask?app=message%3Ath-ask%3Am1"
    );
    live.rt.update(|s, tx| assert!(s.back(tx)));
    assert_eq!(address(&live), "/conversations/th-ask");
}

#[test]
fn escape_and_a_press_outside_close_it_and_going_somewhere_does_not() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "tri");
    plain(&mut live, Key::Escape);
    assert!(!live.rt.state.find.active);
    assert_eq!(live.focused(), None);

    live.click("open-find");
    assert_eq!(live.focused().as_deref(), Some("find-query"));
    live.rt.pointer_down(8., 1500.);
    live.rt.pointer_up(8., 1500.);
    live.rt.frame(1.);
    assert!(!live.rt.state.find.active);

    live.rt.update(|s, tx| {
        s.go(Route::task("tk-a"), tx);
    });
    open(&mut live);
    typed(&mut live, "ab");
    live.rt.update(|s, tx| assert!(s.back(tx)));
    live.rt.frame(0.01);
    assert_eq!(address(&live), "/conversations/th-ask");
    assert!(live.rt.state.find.active);
    // Opening it again while open leaves what was typed and where the keyboard is.
    open(&mut live);
    assert!(has(&live, "ask-from-find"));
}

#[test]
fn tab_goes_to_asking_and_back_with_the_words_and_escape_closes_from_there() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "  why");
    plain(&mut live, Key::Tab);
    assert!(live.rt.state.conversation.open);
    assert_eq!(live.focused().as_deref(), Some("ask-question"));
    assert_eq!(live.rt.state.conversation.question.text, "  why");
    typed(&mut live, "?");
    plain(&mut live, Key::Tab);
    assert!(!live.rt.state.conversation.open);
    assert_eq!(live.focused().as_deref(), Some("find-query"));
    assert_eq!(label(&live, "ask-from-find"), "Ask Builder about “why?”");
    live.click("find-mode-ask");
    assert!(live.rt.state.conversation.open);
    plain(&mut live, Key::Escape);
    assert!(!live.rt.state.find.active && !live.rt.state.conversation.open);
}

#[test]
fn command_f_finds_nothing_on_any_screen() {
    let mut live = at_work();
    for screen in ["/conversations/th-ask", "/work/tk-a", "/people/me"] {
        live.rt.update(|s, tx| s.follow(screen, tx));
        live.poll();
        cmd(&mut live, 'f');
        assert!(!live.rt.state.find.active, "{screen}");
    }
}

#[test]
fn the_found_letters_are_marked_in_their_own_case() {
    let marked = |text, query| &"Every Trial ends"[crate::find::found_at(text, query)];
    assert_eq!(marked("Every Trial ends", "trial"), "Trial");
    assert_eq!(marked("Every Trial ends", "plan"), "");
    assert_eq!(
        &"Ünder ÉTÉ"[crate::find::found_at("Ünder ÉTÉ", "été")],
        "ÉTÉ"
    );
}

#[test]
fn a_row_arriving_under_a_resting_mouse_is_picked_and_the_preview_takes_the_keys() {
    let mut live = at_work();
    open(&mut live);
    search(&mut live, "trial", &found());
    let (x, y) = live.rt.find(DOC).unwrap();
    live.rt.pointer_move(x, y);
    live.rt.frame(0.01);
    plain(&mut live, Key::Down);
    assert_eq!(picked(&live), [APP]);
    // A row that stays under the mouse does not pick itself again.
    typed(&mut live, " ");
    assert_eq!(picked(&live), [DOC]);
    plain(&mut live, Key::Down);
    live.rt.frame(0.01);
    assert_eq!(picked(&live), [APP]);
    // New words bring another row to the same place.
    let other = format!(
        "@200 OK\n{{\"conversations\":[],\"work\":[],\"apps\":[],\"documents\":[{},{}]}}",
        hit("d2", "Trials two", "null", ""),
        hit("d3", "Trials three", "null", "")
    );
    live.answer("search?q=trial%20s", &other);
    typed(&mut live, "s");
    answered(&mut live);
    live.rt.frame(1.);
    assert_eq!(picked(&live), ["find-hit-/knowledge/d2"]);

    let (x, y) = live.rt.find("find-preview").unwrap();
    live.rt.pointer_down(x, y);
    live.rt.pointer_up(x, y);
    live.rt.frame(0.01);
    assert_eq!(live.focused(), None);
    plain(&mut live, Key::Escape);
    assert!(live.rt.state.find.active);
}

fn documents(rows: &str) -> String {
    format!(
        r#"@200 OK
{{"conversations":[],"work":[],"apps":[],"documents":[{rows}]}}"#
    )
}

#[test]
fn a_long_preview_scrolls_without_moving_the_list_or_footer() {
    let mut live = at_work();
    open(&mut live);
    let row =
        hit("d1", "Two\\n  words", "null", "").replace("Every Trial ends", &"Trial ".repeat(2000));
    search(&mut live, "trial", &documents(&row));
    let (x, y) = live.rt.find("find-preview").unwrap();
    let before = live.rt.find(DOC);
    let footer = live.rt.find("find-foot");
    live.rt.wheel(x, y, -9000.);
    live.rt.frame(1.);
    assert_eq!(before, live.rt.find(DOC));
    assert_eq!(footer, live.rt.find("find-foot"));
    let end = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("↵ open"))
        .unwrap();
    assert!(end.rect[1] < footer.unwrap().1, "{:?}", end.rect);
    assert!(live.shows("Two words"));
}

#[test]
fn two_rows_with_the_same_address_are_both_selected() {
    let mut live = at_work();
    open(&mut live);
    let answer = found()
        .replace(r#""id":"m1""#, r#""id":"d1""#)
        .replace(r#""on":{"kind":"thread","id":"th-ask"}"#, r#""on":null"#);
    search(&mut live, "trial", &answer);
    assert_eq!(picked(&live).len(), 2);
    plain(&mut live, Key::Down);
    assert!(live.shows("App"));
    assert_eq!(picked(&live).len(), 2);
}

#[test]
fn a_composition_is_searched_as_it_is_shown() {
    let mut live = at_work();
    open(&mut live);
    live.rt
        .ime(rune::Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
    live.rt.frame(0.01);
    answered(&mut live);
    assert_eq!(live.asked(), ["search?q=%E3%81%82"]);
}

#[test]
fn crossing_the_veil_on_release_closes_the_box_in_either_direction() {
    let mut live = at_work();
    for inside_first in [true, false] {
        open(&mut live);
        let inside = live.rt.find("find-query").unwrap();
        let outside = (8., 8.);
        let (a, b) = if inside_first {
            (inside, outside)
        } else {
            (outside, inside)
        };
        live.rt.pointer_move(a.0, a.1);
        live.rt.pointer_down(a.0, a.1);
        live.poll();
        live.rt.pointer_move(b.0, b.1);
        live.rt.pointer_up(b.0, b.1);
        live.rt.frame(0.01);
        live.poll();
        assert!(!live.rt.state.find.active, "inside first: {inside_first}");
    }
}

#[test]
fn apps_open_beside_their_page_or_alone_and_back_returns_to_the_search_origin() {
    let mut live = at_work();
    let rows = [
        (
            "d2",
            "Support",
            r#"{"kind":"thread","id":"th-ask"}"#,
            "/conversations/th-ask?app=d2",
        ),
        (
            "d3",
            "Product",
            r#"{"kind":"task","id":"tk-a"}"#,
            "/work/tk-a?app=d3",
        ),
        ("d4", "Product", "null", "/knowledge/d4"),
    ];
    for (id, team, on, to) in rows {
        open(&mut live);
        let app = hit(
            id,
            id,
            &format!(r#""{team}""#),
            &format!(r#","kind":"document","on":{on}"#),
        );
        let data = format!(
            r#"@200 OK
{{"conversations":[],"work":[],"apps":[{app}],"documents":[]}}"#
        );
        search(&mut live, "trial", &data);
        assert!(live.shows("App"));
        assert!(live.shows(&format!("Apps · {team}")));
        plain(&mut live, Key::Enter);
        assert_eq!(address(&live), to);
        live.rt.update(|s, tx| assert!(s.back(tx)));
        assert_eq!(address(&live), "/conversations/th-ask");
    }
}

#[test]
fn the_ask_row_skips_system_retired_and_run_accounts_and_keeps_paused_agents() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "q");
    for (users, expected) in [
        ("[]", Some("@claude")),
        (
            r#"[{"name":"Claude","kind":"ai","run":true}]"#,
            Some("@claude"),
        ),
        (
            r#"[{"name":"Claude","kind":"ai","status":"retired"},{"name":"Other","kind":"ai","role":"system"}]"#,
            Some("@codex"),
        ),
        (
            r#"[{"name":"Claude","kind":"human"},{"name":"Codex","kind":"human"}]"#,
            None,
        ),
        (
            r#"[{"name":"Paused","kind":"ai","status":"paused"}]"#,
            Some("Paused"),
        ),
    ] {
        live.answer("search_users", users);
        live.rt
            .update(|s, _| s.sidebar.as_mut().unwrap().data.reload_users());
        wait(&mut live, |s| !s.sidebar.as_ref().unwrap().data.loading());
        assert_eq!(has(&live, "ask-from-find"), expected.is_some());
        if let Some(name) = expected {
            assert_eq!(
                label(&live, "ask-from-find"),
                format!("Ask {name} about “q”")
            );
        }
    }
}

#[test]
fn down_with_no_hits_leaves_nothing_selected_until_the_next_down() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "trial");
    plain(&mut live, Key::Down);
    live.answer("search?q=trial", &found());
    answered(&mut live);
    assert!(picked(&live).is_empty());
    plain(&mut live, Key::Enter);
    assert!(live.rt.state.find.active);
    plain(&mut live, Key::Down);
    assert_eq!(picked(&live), [DOC]);
    for _ in 0..3 {
        plain(&mut live, Key::Down);
    }
    press(
        &mut live,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(address(&live), "/work/tk-a");
}

#[test]
fn case_changes_and_typing_the_same_word_after_clearing_both_search_again() {
    let mut live = at_work();
    open(&mut live);
    search(&mut live, "a", &found());
    plain(&mut live, Key::Backspace);
    search(&mut live, " A", &found());
    typed(&mut live, "  ");
    answered(&mut live);
    for _ in 0..4 {
        plain(&mut live, Key::Backspace);
    }
    assert!(hits(&live).is_empty());
    search(&mut live, "A", &found());
    assert_eq!(live.asked(), ["search?q=a", "search?q=A", "search?q=A"]);
}

#[test]
fn a_reply_after_sign_out_cannot_reach_the_next_box() {
    let mut live = at_work();
    open(&mut live);
    live.answer("search?q=a", &found());
    live.before_answers(|live| {
        typed(live, "a");
        live.poll_after(0.2);
        live.poll_after(0.01);
        assert!(live.rt.state.find.searching());
        live.rt.update(|s, _| s.suspend_reader());
    });
    assert!(!live.rt.state.find.active);
    open(&mut live);
    search(&mut live, "b", NOTHING);
    assert!(hits(&live).is_empty());
    assert!(live.shows("Nothing found for “b”. Tab asks an agent instead."));
}

#[test]
fn the_pick_is_clamped_when_a_shorter_answer_arrives() {
    let mut live = at_work();
    open(&mut live);
    search(&mut live, "t", &found());
    typed(&mut live, "r");
    for _ in 0..3 {
        plain(&mut live, Key::Down);
    }
    assert_eq!(picked(&live), [TASK]);
    live.answer("search?q=tr", &documents(&hit("d1", "One", "null", "")));
    answered(&mut live);
    assert_eq!(picked(&live), [DOC]);
    plain(&mut live, Key::Enter);
    assert_eq!(address(&live), "/knowledge/d1");
}

#[test]
fn unicode_marks_follow_the_old_utf16_offsets() {
    for (text, query, want) in [
        ("🐝 Straße", "ß", "ß"),
        ("İabc", "a", "b"),
        ("İabc", "İ", "İ"),
        ("Straße", "ss", ""),
    ] {
        assert_eq!(&text[crate::find::found_at(text, query)], want);
    }
}
