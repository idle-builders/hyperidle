//! The format bar, the link box and the line under the text, on the real page.

use super::*;
use rune::a11y::{Role, Toggled};

const BUTTONS: [&str; 10] = [
    "Heading",
    "List",
    "Checklist",
    "Table",
    "Quote",
    "Code",
    "Bold",
    "Italic",
    "Link",
    "Mention",
];
const WORDS: &str = "Type / for a block, @ to ask someone";

fn page(body: &str) -> Live {
    written("/knowledge/d1?edit", &with(&[("body", body)]))
}

fn press(live: &mut Live, button: &str) {
    let key: &'static str = Box::leak(format!("format-{}", button.to_lowercase()).into_boxed_str());
    live.click(key);
}

fn key(live: &mut Live, key: Key, mods: Mods) {
    live.rt.key(KeyEvent { key, mods });
    live.poll();
}

/// Selects the first `chars` characters of the text.
fn select(live: &mut Live, chars: usize) {
    live.focus("document-text");
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    for _ in 0..chars {
        key(live, Key::Right, shift);
    }
}

/// The buttons shown pressed.
fn pressed(live: &Live) -> Vec<&'static str> {
    let tree = live.rt.accessibility_tree();
    BUTTONS
        .into_iter()
        .filter(|name| {
            let id = format!("format-{}", name.to_lowercase());
            tree.nodes
                .iter()
                .find(|(_, n)| n.author_id() == Some(id.as_str()))
                .is_some_and(|(_, n)| n.toggled() == Some(Toggled::True))
        })
        .collect()
}

/// What the next save carries, a second and a bit after the last change.
fn saved(live: &mut Live) -> Option<String> {
    pass(live, 1.3);
    saves(live)
        .last()
        .and_then(|sent| word(sent, "body"))
        .map(str::to_owned)
}

fn open_link_box(live: &mut Live) {
    press(live, "Link");
    until(live, |live| {
        live.focused().as_deref() == Some("document-link")
    });
}

fn boxed(live: &Live) -> bool {
    has(live, "document-link")
}

#[test]
fn the_bar_and_the_line_show_only_while_a_document_is_written() {
    let live = open(&with(&[]));
    assert!(!has(&live, "format-heading") && !has(&live, "document-line"));
    assert!(!live.shows(WORDS));
    let live = editing();
    for name in BUTTONS {
        assert!(live.shows(name), "{name}");
    }
    assert!(live.shows(WORDS) && !boxed(&live));
    let tree = live.rt.accessibility_tree();
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Toolbar && n.label() == Some("Add formatting"))
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Button && n.label() == Some(WORDS))
    );
    let app = editing_app();
    assert!(!has(&app, "format-heading") && !has(&app, "document-line"));
}

#[test]
fn the_pressed_button_follows_the_caret_whether_or_not_the_text_has_the_focus() {
    let mut live = page("## Title\n\n**bold** plain");
    assert_eq!(pressed(&live), ["Heading"], "before the text has the focus");
    live.focus("document-text");
    key(&mut live, Key::Down, Mods::default());
    until(&mut live, |live| pressed(live) == ["Bold"]);
    // Nothing is selected: the button says what would be typed, until the caret moves.
    press(&mut live, "Bold");
    assert!(pressed(&live).is_empty());
    press(&mut live, "Italic");
    assert_eq!(pressed(&live), ["Italic"]);
}

#[test]
fn a_press_keeps_the_text_focused_and_saves_like_typing() {
    let mut live = page("hello");
    live.focus("document-text");
    press(&mut live, "Heading");
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(pressed(&live), ["Heading"]);
    assert!(writing(&live), "dirty, as after typing");
    pass(&mut live, 1.0);
    assert_eq!(live.work(), 0, "not yet");
    assert_eq!(saved(&mut live).as_deref(), Some("## hello"));
    press(&mut live, "Heading");
    assert_eq!(saved(&mut live).as_deref(), Some("hello"));
}

#[test]
fn a_press_from_the_title_takes_the_focus_to_the_text_where_its_caret_was() {
    let mut live = page("hello");
    live.focus("document-text");
    key(&mut live, Key::Right, Mods::default());
    key(&mut live, Key::Right, Mods::default());
    live.focus("document-title");
    press(&mut live, "Table");
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    let body = saved(&mut live).expect("saved");
    assert!(
        body.starts_with("he\n\n|  |  |  |\n| --- |") && body.ends_with("\n\nllo"),
        "{body}"
    );
    assert_eq!(pressed(&live), ["Table"]);
}

#[test]
fn a_press_is_one_undo_step_and_the_mention_is_an_at_sign() {
    let mut live = page("hello");
    live.focus("document-text");
    key(
        &mut live,
        Key::End,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    key(&mut live, Key::Right, Mods::default());
    press(&mut live, "Mention");
    assert_eq!(saved(&mut live).as_deref(), Some("hello @"));
    press(&mut live, "Quote");
    assert_eq!(saved(&mut live).as_deref(), Some("> hello @"));
    key(
        &mut live,
        Key::Command('z'),
        Mods {
            cmd: true,
            ..Mods::default()
        },
    );
    assert_eq!(saved(&mut live).as_deref(), Some("hello @"));
}

#[test]
fn return_in_the_link_box_links_the_words_with_what_was_typed_trimmed() {
    let mut live = page("hello world");
    select(&mut live, 5);
    open_link_box(&mut live);
    let tree = live.rt.accessibility_tree();
    let field = tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("document-link"))
        .expect("the box");
    assert_eq!(field.1.label(), Some("Link address"));
    assert_eq!(field.1.placeholder(), Some("Paste or type a link…"));
    assert!(saves(&mut live).is_empty(), "opening it changes nothing");
    type_on(&mut live, "  https://a.com  ");
    key(&mut live, Key::Enter, Mods::default());
    assert!(!boxed(&live));
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(pressed(&live), ["Link"]);
    assert_eq!(
        saved(&mut live).as_deref(),
        Some("[hello](https://a.com) world")
    );
}

#[test]
fn return_with_nothing_selected_puts_the_address_in_as_its_own_link() {
    let mut live = page("see");
    live.focus("document-text");
    for _ in 0..3 {
        key(&mut live, Key::Right, Mods::default());
    }
    open_link_box(&mut live);
    type_on(&mut live, "https://a.com");
    key(&mut live, Key::Enter, Mods::default());
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(pressed(&live), ["Link"]);
    assert_eq!(saved(&mut live).as_deref(), Some("see<https://a.com>"));
}

#[test]
fn the_box_closes_without_a_change_on_nothing_escape_leaving_or_another_button() {
    let mut live = page("hello world");
    // Return on nothing but spaces.
    select(&mut live, 5);
    open_link_box(&mut live);
    type_on(&mut live, "   ");
    key(&mut live, Key::Enter, Mods::default());
    assert!(!boxed(&live));
    assert_eq!(live.focused(), None, "the text is not focused again");
    // Escape.
    live.focus("document-text");
    open_link_box(&mut live);
    type_on(&mut live, "https://a.com");
    key(&mut live, Key::Escape, Mods::default());
    assert!(!boxed(&live) && has(&live, "document-done"));
    assert_eq!(live.focused(), None);
    // Leaving the box.
    open_link_box(&mut live);
    type_on(&mut live, "https://a.com");
    live.focus("document-title");
    assert!(!boxed(&live));
    // Tab moves on.
    open_link_box(&mut live);
    key(&mut live, Key::Tab, Mods::default());
    assert!(!boxed(&live));
    // Losing window focus (switching apps to copy a link) closes the box, as onBlur does in old.
    open_link_box(&mut live);
    type_on(&mut live, "https://a.com");
    live.rt.window_focus(false);
    live.poll();
    assert!(!boxed(&live));
    assert_eq!(live.focused(), None);
    live.rt.window_focus(true);
    live.poll();
    assert!(saved(&mut live).is_none(), "none of these wrote anything");
    // A second press of Link keeps the box and what is in it.
    open_link_box(&mut live);
    type_on(&mut live, "abc");
    press(&mut live, "Link");
    assert_eq!(live.focused().as_deref(), Some("document-link"));
    assert!(live.shows("abc"), "the typed text stays in the box");
    // Another button does its own work and the box goes.
    press(&mut live, "Heading");
    assert!(!boxed(&live));
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert_eq!(saved(&mut live).as_deref(), Some("## hello world"));
}

#[test]
fn an_address_the_old_editor_refuses_links_nothing_but_focuses_the_text() {
    let mut live = page("hello world");
    select(&mut live, 5);
    open_link_box(&mut live);
    type_on(&mut live, "javascript:alert(1)");
    key(&mut live, Key::Enter, Mods::default());
    assert!(!boxed(&live));
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    assert!(saved(&mut live).is_none());
}

#[test]
fn composing_in_the_box_keeps_escape_and_return_to_the_input_method() {
    let mut live = page("hello");
    live.focus("document-text");
    open_link_box(&mut live);
    live.rt
        .ime(rune::Ime::Preedit("にほ".into(), Some((0, 6)), Vec::new()));
    live.poll();
    key(&mut live, Key::Escape, Mods::default());
    assert!(boxed(&live), "Escape ends the composing, not the box");
    key(&mut live, Key::Enter, Mods::default());
    assert!(boxed(&live), "Return confirms the composing, not the box");
    assert!(saved(&mut live).is_none());
}

#[test]
fn the_line_under_the_text_starts_a_new_line_at_the_end_once() {
    let mut live = page("one");
    live.click("document-line");
    assert_eq!(live.focused().as_deref(), Some("document-text"));
    live.click("document-line");
    type_on(&mut live, "two");
    assert_eq!(saved(&mut live).as_deref(), Some("one\n\ntwo"));
}

#[test]
fn the_line_and_the_bar_stand_where_the_old_ones_did() {
    let mut live = page("one");
    let rect = |live: &Live, key: &str| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("no {key}"))
            .rect
    };
    live.poll();
    let [_, text_y, _, text_h] = rect(&live, "document-text");
    let [line_x, line_y, _, line_h] = rect(&live, "document-line");
    let [bar_x, bar_y, bar_w, bar_h] = rect(&live, "format-bar");
    assert!((line_y - (text_y + text_h) - 8.).abs() < 0.5, "a gap of 8");
    assert!((line_h - 29.6).abs() < 0.5, "{line_h}");
    assert!(line_x > 0.);
    let [page_x, page_y, page_w, page_h] = rect(&live, "detail");
    let foot = page_y + page_h;
    assert!((bar_x + bar_w / 2. - (page_x + page_w / 2.)).abs() < 1.);
    assert!(
        (foot - (bar_y + bar_h) - 20.).abs() < 0.5,
        "20 from the bottom: {}",
        foot - (bar_y + bar_h)
    );
    open_link_box(&mut live);
    let [x, y, w, h] = rect(&live, "doc-link-box");
    assert!((w - 320.).abs() < 0.5 && (h - 22.2).abs() < 1., "{w} x {h}");
    assert!((x - (page_x + page_w / 2. - 160. + 8.)).abs() < 1.);
    assert!(
        (foot - (y + h) - 72.).abs() < 0.5,
        "72 from the bottom: {}",
        foot - (y + h)
    );
}
