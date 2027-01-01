//! The `/` menu and the `@` picker on the real page: when they open, what keys and presses do,
//! and what is saved (DocEditor.tsx).

use super::*;
use crate::design::theme;
use rune::a11y::Role;

const PEOPLE: &str = r#"[
    {"id":"a1","name":"Builder","kind":"ai","ownerUserId":"man","discipline":"Engineering","status":"active"},
    {"id":"a2","name":"Designer","kind":"ai","ownerUserId":"maya","discipline":"Design","status":"active"},
    {"id":"maya","name":"Maya Chen","kind":"human","discipline":"Support","status":"active"},
    {"id":"a3","name":"Rebuild","kind":"ai","status":"active"}
]"#;
const BLOCKS: [&str; 6] = ["heading", "list", "checklist", "table", "quote", "code"];
const EVERYONE: [&str; 4] = ["a1", "a2", "maya", "a3"];

/// The document being written, its text focused with the caret at its start, and people known.
fn page(body: &str) -> Live {
    let mut live = app(&with(&[("body", body)]));
    live.answer("search_users", PEOPLE);
    super::super::page_tests::answers(&live, MADE);
    go(&mut live, "/knowledge/d1?edit");
    until(&mut live, |live| has(live, "document-done"));
    loaded(&mut live);
    live.focus("document-text");
    live
}

fn hit_with(live: &mut Live, key: Key, mods: Mods) {
    live.rt.key(KeyEvent { key, mods });
    settle_frames(live);
    live.poll();
}

fn hit(live: &mut Live, key: Key) {
    hit_with(live, key, Mods::default());
}

fn times(live: &mut Live, key: Key, count: usize) {
    for _ in 0..count {
        hit(live, key.clone());
    }
}

/// ⌘→ and ⌘←, the ends of the line.
fn line_end(live: &mut Live, key: Key) {
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    hit_with(live, key, cmd);
}

fn put(live: &mut Live, words: &str) {
    for c in words.chars() {
        live.write(&c.to_string());
        live.rt.frame(0.);
    }
    settle_frames(live);
}

/// The rows offered, top to bottom: the block or the person's id, the chosen one starred.
fn offered(live: &Live) -> Vec<String> {
    let mut rows: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && e.role == "option")
        .collect();
    rows.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
    rows.iter()
        .map(|e| {
            let key = e.key.as_deref().unwrap();
            let id = key
                .strip_prefix("block-")
                .or_else(|| key.strip_prefix("mention-"))
                .unwrap();
            let chosen = if e.fill == theme().accent_soft {
                "*"
            } else {
                ""
            };
            format!("{chosen}{id}")
        })
        .collect()
}

fn ids(live: &Live) -> Vec<String> {
    offered(live)
        .into_iter()
        .map(|id| id.trim_start_matches('*').to_owned())
        .collect()
}

fn chosen(live: &Live) -> Option<String> {
    offered(live)
        .into_iter()
        .find_map(|id| id.strip_prefix('*').map(str::to_owned))
}

fn rect(live: &Live, key: &str) -> [f32; 4] {
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
        .rect
}

fn open_menu(live: &Live) -> bool {
    has(live, "doc-menu")
}

/// What the next save carries.
fn saved(live: &mut Live) -> Option<String> {
    pass(live, 1.3);
    saves(live)
        .last()
        .and_then(|sent| word(sent, "body"))
        .map(str::to_owned)
}

fn down(live: &mut Live, blocks: usize) {
    times(live, Key::Down, blocks);
}

#[test]
fn a_slash_at_the_start_of_any_text_opens_the_blocks_and_only_there() {
    for (body, moves) in [
        ("", 0),
        ("hello", 0),
        ("## Title", 0),
        ("**bold**", 0),
        ("[link](https://example.com)", 0),
        ("`abc`", 0),
        ("- item", 0),
        ("- [ ] item", 0),
        ("> quoted", 0),
        ("```\nab\n```", 0),
        ("| A |\n| --- |\n| c |", 1),
        ("one\n\ntwo", 1),
    ] {
        let mut live = page(body);
        down(&mut live, moves);
        assert!(!open_menu(&live), "{body}");
        put(&mut live, "/");
        assert_eq!(ids(&live), BLOCKS, "{body}");
        assert_eq!(chosen(&live).as_deref(), Some("heading"), "{body}");
        hit(&mut live, Key::Backspace);
        assert!(!open_menu(&live));
        put(&mut live, "@");
        assert_eq!(ids(&live), EVERYONE, "{body}");
    }
    for typed in [" /", "a/", "./", "😀/", "/a b", "/é", "/-"] {
        let mut live = page("");
        put(&mut live, typed);
        assert!(!open_menu(&live), "{typed:?}");
    }
    // After a line break it is not the start of the text.
    let mut live = page("ab");
    line_end(&mut live, Key::Right);
    hit_with(
        &mut live,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    put(&mut live, "/");
    assert!(!open_menu(&live));
}

#[test]
fn what_is_typed_after_the_slash_narrows_the_blocks_and_the_chosen_row_is_kept() {
    let mut live = page("");
    put(&mut live, "/");
    times(&mut live, Key::Down, 3);
    assert_eq!(chosen(&live).as_deref(), Some("table"));
    put(&mut live, "C");
    assert_eq!(
        offered(&live),
        ["checklist", "*code"],
        "never past the last"
    );
    hit(&mut live, Key::Backspace);
    assert_eq!(chosen(&live).as_deref(), Some("table"));
    put(&mut live, "zz");
    assert!(!open_menu(&live));
    // With nothing offered the keys do their own work.
    hit(&mut live, Key::Enter);
    put(&mut live, "x");
    assert_eq!(saved(&mut live).as_deref(), Some("/zz\n\nx"));
}

#[test]
fn the_arrows_go_round_and_return_and_tab_take_the_chosen_row_whatever_is_held() {
    let mut live = page("");
    put(&mut live, "/");
    hit(&mut live, Key::Up);
    assert_eq!(chosen(&live).as_deref(), Some("code"));
    hit(&mut live, Key::Down);
    assert_eq!(chosen(&live).as_deref(), Some("heading"));
    hit(&mut live, Key::Down);
    hit(&mut live, Key::Tab);
    assert!(!open_menu(&live));
    assert_eq!(saved(&mut live).as_deref(), Some("- "));
    // Taking puts the chosen row back to the first.
    hit(&mut live, Key::Enter);
    hit(&mut live, Key::Enter);
    put(&mut live, "/");
    assert_eq!(chosen(&live).as_deref(), Some("heading"));
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    hit_with(&mut live, Key::Down, shift);
    assert_eq!(chosen(&live).as_deref(), Some("list"));
    hit_with(&mut live, Key::Enter, shift);
    assert!(!open_menu(&live));
    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let mut live = page("");
    put(&mut live, "/q");
    hit_with(&mut live, Key::Enter, cmd);
    assert_eq!(saved(&mut live).as_deref(), Some("> "));
}

#[test]
fn every_block_is_written_in_place_of_what_was_typed() {
    for (typed, body) in [
        ("/he", "## hello"),
        ("/li", "- hello"),
        ("/chec", "- [ ] hello"),
        (
            "/ta",
            "|  |  |  |\n| --- | --- | --- |\n|  |  |  |\n|  |  |  |\n\nhello",
        ),
        ("/qu", "> hello"),
        ("/co", "```\nhello\n```"),
    ] {
        let mut live = page("hello");
        put(&mut live, typed);
        hit(&mut live, Key::Enter);
        assert!(!open_menu(&live), "{typed}");
        assert_eq!(saved(&mut live).as_deref(), Some(body), "{typed}");
        assert_eq!(
            live.focused().as_deref(),
            Some("document-text"),
            "{typed}: the text keeps the focus"
        );
    }
}

#[test]
fn escape_closes_it_for_that_place_only() {
    let mut live = page("ab\n\ncd");
    down(&mut live, 1);
    put(&mut live, "/");
    hit(&mut live, Key::Escape);
    assert!(!open_menu(&live));
    put(&mut live, "he");
    assert!(!open_menu(&live), "typing on keeps it closed");
    times(&mut live, Key::Backspace, 3);
    put(&mut live, "@");
    assert!(!open_menu(&live), "the same place, whichever is typed");
    hit(&mut live, Key::Backspace);
    // A new place opens again.
    put(&mut live, "x @");
    assert!(open_menu(&live));
    times(&mut live, Key::Backspace, 3);
    // So does the same text once something above it has changed its place.
    hit(&mut live, Key::Up);
    line_end(&mut live, Key::Right);
    put(&mut live, "x");
    hit(&mut live, Key::Down);
    line_end(&mut live, Key::Left);
    put(&mut live, "/");
    assert_eq!(ids(&live), BLOCKS);
}

#[test]
fn an_at_offers_everyone_but_the_programs_and_takes_a_name() {
    let mut live = page("hello");
    line_end(&mut live, Key::Right);
    put(&mut live, " @");
    assert_eq!(ids(&live), EVERYONE);
    assert_eq!(chosen(&live).as_deref(), Some("a1"));
    put(&mut live, "bu");
    assert_eq!(ids(&live), ["a1", "a3"], "starting with it comes first");
    hit(&mut live, Key::Backspace);
    hit(&mut live, Key::Backspace);
    put(&mut live, "MaYa C");
    assert_eq!(ids(&live), ["maya"]);
    hit(&mut live, Key::Enter);
    assert!(!open_menu(&live));
    assert_eq!(saved(&mut live).as_deref(), Some("hello @Maya Chen "));
    // Inside bold words the name is bold.
    let mut live = page("**bold** x");
    times(&mut live, Key::Right, 4);
    put(&mut live, " @des");
    hit(&mut live, Key::Tab);
    assert_eq!(saved(&mut live).as_deref(), Some("**bold @Designer**  x"));
    let mut live = page("");
    put(&mut live, "😀 @");
    assert_eq!(ids(&live), EVERYONE);
    for nothing in ["a@", ".@", "😀@", "@ ", "@@", "@zz", "@é"] {
        let mut live = page("");
        put(&mut live, nothing);
        assert!(!open_menu(&live), "{nothing:?}");
    }
}

#[test]
fn a_press_takes_a_row_and_the_pointer_over_it_does_not_choose_it() {
    let mut live = page("");
    put(&mut live, "/");
    let row = rect(&live, "block-table");
    live.rt
        .pointer_move(row[0] + row[2] / 2., row[1] + row[3] / 2.);
    settle_frames(&mut live);
    assert_eq!(chosen(&live).as_deref(), Some("heading"));
    // A press on the head of the list is not a press on the text under it.
    live.click("block-quote");
    settle_frames(&mut live);
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(saved(&mut live).as_deref(), Some("> "));
    // Without the focus it stays open, and a press gives the focus back.
    let mut live = page("");
    put(&mut live, "@");
    live.focus("document-title");
    settle_frames(&mut live);
    assert_eq!(ids(&live), EVERYONE);
    live.click("mention-a2");
    settle_frames(&mut live);
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(saved(&mut live).as_deref(), Some("@Designer "));
}

#[test]
fn selected_words_show_no_menu_and_composed_words_count() {
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    let mut live = page("");
    put(&mut live, "/he");
    hit_with(&mut live, Key::Left, shift);
    assert!(!open_menu(&live));
    hit(&mut live, Key::Right);
    assert_eq!(ids(&live), ["heading"]);
    let mut live = page("");
    put(&mut live, "/");
    live.rt.update(|s, tx| {
        let composing = rune::Ime::Preedit("qu".into(), Some((2, 2)), Vec::new());
        crate::field::ime(s, &composing, tx);
    });
    settle_frames(&mut live);
    assert_eq!(ids(&live), ["quote"]);
}

#[test]
fn the_mention_button_and_the_line_under_the_text_call_up_the_same_lists() {
    let mut live = page("hello");
    line_end(&mut live, Key::Right);
    live.click("format-mention");
    settle_frames(&mut live);
    assert_eq!(ids(&live), EVERYONE);
    let mut live = page("hello");
    live.click("document-line");
    settle_frames(&mut live);
    put(&mut live, "/");
    assert_eq!(ids(&live), BLOCKS);
}

#[test]
fn a_block_taken_at_once_is_undone_together_with_what_was_typed_for_it() {
    let undo = |live: &mut Live| {
        hit_with(
            live,
            Key::Command('z'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        )
    };
    let mut live = page("");
    put(&mut live, "/he");
    hit(&mut live, Key::Enter);
    undo(&mut live);
    assert_eq!(text(&live), "", "typing and the block, gone in one");
}

#[test]
fn it_is_read_out_as_a_list_of_choices_with_the_chosen_one() {
    let mut live = page("");
    put(&mut live, "/");
    let listed = |live: &Live, label: &str| {
        let tree = live.rt.accessibility_tree();
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::ListBox && n.label() == Some(label))
    };
    // As the old rows: the chosen one is selected, not ticked.
    let chosen = |live: &Live| {
        let tree = live.rt.accessibility_tree();
        let rows = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListBoxOption);
        rows.filter(|(_, n)| n.is_selected() == Some(true) && n.toggled().is_none())
            .count()
    };
    assert!(listed(&live, "Add a block"));
    assert_eq!(chosen(&live), 1);
    assert!(live.shows("Add a block") && !live.shows("agents and people, same list"));
    let mut live = page("");
    put(&mut live, "@");
    assert!(listed(&live, "Mention"));
    assert_eq!(chosen(&live), 1);
    for words in [
        "agents and people, same list",
        "Your agent · Engineering",
        " choose",
        " mention",
        " close",
    ] {
        assert!(live.shows(words), "{words}");
    }
}

#[test]
fn it_stands_under_the_slash_and_moves_with_the_text() {
    let body = vec!["line"; 40].join("\n\n");
    let mut live = page(&body);
    down(&mut live, 20);
    line_end(&mut live, Key::Right);
    hit(&mut live, Key::Enter);
    put(&mut live, "/");
    let place = |live: &Live| rect(live, "doc-menu");
    let line = |live: &Live| rect(live, "document-text-t21");
    let (menu, at) = (place(&live), line(&live));
    assert!(
        (menu[0] - at[0]).abs() < 2. && menu[1] >= at[1] + at[3] && menu[1] < at[1] + at[3] + 6.,
        "menu {menu:?} under {at:?}"
    );
    assert_eq!(menu[2], 340.);
    live.rt
        .update(|_, tx| tx.scroll_to_instant(crate::design::page::SCROLL, 0., 60.));
    settle_frames(&mut live);
    let (moved, at_now) = (place(&live), line(&live));
    assert!(at_now[1] != at[1], "the page scrolled");
    assert!((moved[1] - menu[1] - (at_now[1] - at[1])).abs() < 1.);
}

/// The old app's e2e (document.spec.ts): the format bar and `/` add a table and a checklist.
#[test]
fn the_format_bar_and_the_slash_add_a_table_and_a_checklist_that_done_saves() {
    let mut live = page("A clean feature.");
    line_end(&mut live, Key::Right);
    put(&mut live, " It has a name people use.");
    hit(&mut live, Key::Enter);
    live.click("format-table");
    settle_frames(&mut live);
    put(&mut live, "Owner");
    live.click("document-line");
    settle_frames(&mut live);
    put(&mut live, "/check");
    live.click("block-checklist");
    settle_frames(&mut live);
    put(&mut live, "Write the release note");
    live.click("document-done");
    assert_eq!(
        saved(&mut live).as_deref(),
        Some(concat!(
            "A clean feature. It has a name people use.\n\n",
            "| Owner |  |  |\n| --- | --- | --- |\n|  |  |  |\n|  |  |  |\n\n",
            "- [ ] Write the release note"
        ))
    );
}

#[test]
fn the_page_scrolls_on_to_show_a_menu_at_the_end_of_a_long_document() {
    let mut live = page(&vec!["A line of words."; 60].join("\n\n"));
    line_end(&mut live, Key::Down);
    hit(&mut live, Key::Enter);
    put(&mut live, "/");
    assert!(open_menu(&live));
    for _ in 0..20 {
        live.rt.wheel(500., 400., -2000.);
        live.rt.frame(1. / 60.);
    }
    let page = rect(&live, "detail-scroll");
    let menu = rect(&live, "doc-menu");
    let end = page[1] + page[3];
    assert!((menu[1] + menu[3] - end).abs() < 1., "{menu:?} {page:?}");
    // Closed, the page ends where its own words do again.
    hit(&mut live, Key::Escape);
    live.rt.wheel(500., 400., -2000.);
    settle_frames(&mut live);
    let own = rect(&live, "doc-page");
    let pad = theme().sp_6;
    assert!((own[1] + own[3] + pad - end).abs() < 1., "{own:?} {page:?}");
}

#[test]
fn filtering_away_the_last_row_releases_the_space_below_the_page() {
    let mut live = page(&vec!["A line."; 60].join("\n\n"));
    line_end(&mut live, Key::Down);
    hit(&mut live, Key::Enter);
    let height = rect(&live, "doc-page")[3];
    put(&mut live, "/");
    assert!(rect(&live, "doc-page")[3] > height);
    put(&mut live, "z");
    assert!(!open_menu(&live));
    assert!((rect(&live, "doc-page")[3] - height).abs() < 1.);
}

#[test]
fn done_keeps_the_dismissed_place_and_the_chosen_row_on_the_same_page() {
    let mut live = page("text");
    put(&mut live, "/");
    hit(&mut live, Key::Down);
    hit_with(
        &mut live,
        Key::Escape,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    hit(&mut live, Key::Backspace);
    live.click("document-done");
    until(&mut live, |live| has(live, "document-edit"));
    live.click("document-edit");
    live.focus("document-text");
    put(&mut live, "/");
    assert!(!open_menu(&live));
    put(&mut live, " @");
    assert_eq!(chosen(&live).as_deref(), Some("a2"));
}

#[test]
fn wrapping_the_previous_paragraph_moves_the_dismissed_place() {
    let mut live = page("ab\n\ncd");
    down(&mut live, 1);
    put(&mut live, "/");
    hit(&mut live, Key::Escape);
    hit(&mut live, Key::Up);
    live.click("format-quote");
    hit(&mut live, Key::Down);
    line_end(&mut live, Key::Left);
    hit(&mut live, Key::Right);
    assert_eq!(ids(&live), BLOCKS);
}

#[test]
fn a_menu_opens_where_the_window_leaves_the_text_no_width() {
    let mut live = page("line\n\nline");
    line_end(&mut live, Key::Down);
    hit(&mut live, Key::Enter);
    live.rt.set_viewport((368., 800.), 1.);
    settle_frames(&mut live);
    put(&mut live, "/");
    assert!(open_menu(&live));
}
