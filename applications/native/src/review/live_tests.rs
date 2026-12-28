//! Previews running in a review and More space. No web view runs here: the tests say what a page
//! would have said.

use super::*;
use hyperidle_viewer::{Event, Pointed, Pointing, Rect};
use rune::{Key, KeyEvent, Mods, a11y::Toggled};
use std::collections::HashMap;

const PARTS: &str = r#"[
  {"id":"seal","kind":"preview","label":"Page","title":"Sealed","url":"data:text/html,<p id=a>Hi</p>"},
  {"id":"web","kind":"preview","label":"Site","title":"Web","url":"http://127.0.0.1:1/"},
  {"id":"list","kind":"items","label":"Replies","title":"Replies","items":[]},
  {"id":"code","kind":"code","label":"Code","title":"x","files":[]},
  {"id":"img","kind":"image","label":"Shot","title":"Shot","url":"","alt":"a shot"}
]"#;

fn anchored(id: &str, anchor: &str) -> String {
    message(
        id,
        "u",
        "plain",
        &format!(r#"{{"text":"Why?","anchor":{anchor}}}"#),
    )
}

fn page(said: &[String]) -> Page {
    let parts = PARTS.replace('\n', "");
    let mut rows = vec![review("r1", &format!(r#"{FINNS},"parts":{parts}"#))];
    rows.extend(said.iter().cloned());
    open(&rows, "r1")
}

fn hear(live: &mut Live, slot: &str, event: Event) {
    let slot = slot.to_owned();
    live.rt.update(move |s, _| s.page_heard(&slot, event));
    live.poll();
}

fn at(top: f64, left: f64, width: f64, height: f64) -> Rect {
    Rect {
        top,
        left,
        width,
        height,
    }
}

fn pointed_at(kind: Pointing, words: &str) -> Event {
    Event::Point(
        kind,
        Pointed {
            selector: "#a".into(),
            words: words.into(),
            element: "p".into(),
            rect: at(20., 30., 40., 10.),
        },
    )
}

fn press_key(live: &mut Live, key: Key) {
    live.rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    live.poll();
}

fn rect(live: &mut Live, key: &str) -> [f32; 4] {
    live.rt.update(|_, _| {});
    live.rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
        .rect
}

fn press(live: &mut Live, key: &str) {
    let of = key.to_owned();
    live.rt.update(move |_, tx| tx.scroll_center(of));
    live.rt.frame(1.);
    click(live, key);
}

fn pressed(live: &Live, key: &str) -> bool {
    let tree = live.rt.accessibility_tree();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    node.toggled() == Some(Toggled::True)
}

/// What the only comment sent, its new pin's id replaced by `ID`.
fn comment(live: &mut Live, words: &str) -> String {
    until(live, |live| live.focused().as_deref() == Some("pin-say"));
    live.rt.paste(words);
    live.answer("send_message", "{}");
    press_key(live, Key::Enter);
    until(live, |live| !sends(live).is_empty());
    let sent = sends(live).pop().unwrap();
    let body = sent.strip_prefix("send_message ").unwrap().to_owned();
    let parsed = crate::local::json(&body).unwrap();
    let id = crate::reader::string(parsed.get("anchor").unwrap(), "id").unwrap();
    body.replace(id, "ID")
}

#[test]
fn a_page_starts_480_tall_and_grows_to_what_it_says_up_to_600() {
    let mut page = page(&[]);
    let live = &mut page.live;
    assert_eq!(rect(live, "review-page-seal")[3], 480.);
    hear(live, "seal", Event::Height(321.));
    assert_eq!(rect(live, "review-page-seal")[3], 321.);
    hear(live, "seal", Event::Height(900.));
    assert_eq!(rect(live, "review-page-seal")[3], 600.);
    assert_eq!(rect(live, "review-page-web")[3], 480.);
    let tree = live.rt.accessibility_tree();
    let labelled = |label: &str| {
        tree.nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(label))
            .count()
    };
    assert_eq!(labelled("Live preview"), 2);
}

#[test]
fn comment_lays_a_point_over_the_page_and_escape_goes_back_to_use_it() {
    let mut page = page(&[]);
    let live = &mut page.live;
    assert!(pressed(live, "preview-use-seal"));
    assert!(!has(live, "preview-pick-seal"));
    press(live, "preview-comment-seal");
    assert!(pressed(live, "preview-comment-seal"));
    assert!(pressed(live, "preview-use-web"));
    assert_eq!(
        rect(live, "preview-pick-seal")[2..],
        rect(live, "review-page-seal")[2..]
    );
    assert!(
        live.rt
            .accessibility_tree()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Point at something on the page"))
    );
    hear(live, "seal", pointed_at(Pointing::Hover, "Hi"));
    let [x, y, ..] = rect(live, "review-page-seal");
    assert_eq!(
        rect(live, "preview-hover-seal"),
        [x + 30., y + 20., 40., 10.]
    );
    // The box goes when the pointer leaves the page.
    live.rt.pointer_move(x + 100., y + 100.);
    live.rt.pointer_move(x + 100., y - 20.);
    live.poll();
    assert!(!has(live, "preview-hover-seal"));
    hear(live, "seal", pointed_at(Pointing::Hover, "Hi"));
    press_key(live, Key::Escape);
    assert!(pressed(live, "preview-use-seal"));
    assert!(!has(live, "preview-pick-seal"));
    assert!(!has(live, "preview-hover-seal"));

    press(live, "preview-comment-seal");
    press(live, "preview-use-seal");
    assert!(!has(live, "preview-pick-seal"));
}

#[test]
fn a_pressed_element_is_commented_on_with_its_words_and_selector() {
    let mut page = page(&[]);
    let live = &mut page.live;
    press(live, "preview-comment-seal");
    hear(live, "seal", pointed_at(Pointing::Click, "  Add\n a seat "));
    says(live, &["on “Add a seat”", "+"]);
    // Escape in the box closes it and leaves Comment too.
    until(live, |live| live.focused().as_deref() == Some("pin-say"));
    press_key(live, Key::Escape);
    assert!(!live.shows("on “Add a seat”"));
    assert!(pressed(live, "preview-use-seal"));

    press(live, "preview-comment-seal");
    hear(live, "seal", pointed_at(Pointing::Click, ""));
    says(live, &["on the p"]);
    assert_eq!(
        comment(live, "Why?"),
        r##"{"threadId":"t","text":"Why?","anchor":{"id":"ID","part":"seal","label":"the p","review":"r1","spot":{"kind":"element","selector":"#a"}}}"##
    );
}

#[test]
fn a_press_on_a_web_address_comments_on_the_whole_page() {
    let mut page = page(&[]);
    let live = &mut page.live;
    press(live, "preview-comment-web");
    press(live, "preview-pick-web");
    says(live, &["on the page", "+"]);
    assert_eq!(
        comment(live, "Why?"),
        r#"{"threadId":"t","text":"Why?","anchor":{"id":"ID","part":"web","label":"the page","review":"r1"}}"#
    );
}

#[test]
fn return_on_the_point_takes_a_web_page_whole_and_nothing_of_a_sealed_one() {
    for (slot, pick, takes) in [
        ("seal", "preview-pick-seal", false),
        ("web", "preview-pick-web", true),
    ] {
        let mut page = page(&[]);
        let live = &mut page.live;
        press(live, &format!("preview-comment-{slot}"));
        live.focus(pick);
        press_key(live, Key::Enter);
        assert_eq!(live.shows("on the page"), takes, "{slot}");
        assert!(!live.shows("on the p"), "{slot}");
    }
}

#[test]
fn a_pin_stands_after_its_element_and_in_the_corner_until_that_is_found() {
    let anchor = r##"{"id":"q","part":"seal","label":"the p","review":"r1","spot":{"kind":"element","selector":"#a"}}"##;
    let mut page = page(&[anchored("m1", anchor)]);
    let live = &mut page.live;
    let [x, y, width, _] = rect(live, "review-page-seal");
    assert_eq!(rect(live, "pin-q")[..2], [x + width - 30., y + 6.]);
    let watched = |live: &Live| {
        live.rt
            .state
            .navigation
            .review
            .as_ref()
            .unwrap()
            .shown
            .pages["seal"]
            .watched
            .clone()
    };
    assert_eq!(watched(live), ["#a"]);
    let places = HashMap::from([("#a".to_owned(), at(100., 50., 60., 16.))]);
    hear(live, "seal", Event::Places(places));
    assert_eq!(
        rect(live, "pin-q")[..2],
        [x + 50. + 60. + 4., y + 100. - 8.]
    );
    hear(live, "seal", Event::Places(HashMap::new()));
    assert_eq!(rect(live, "pin-q")[..2], [x + width - 30., y + 6.]);
}

#[test]
fn a_new_pin_on_an_element_is_watched_and_stands_by_it() {
    let mut page = page(&[]);
    let live = &mut page.live;
    press(live, "preview-comment-seal");
    hear(live, "seal", pointed_at(Pointing::Click, "Hi"));
    let [x, y, ..] = rect(live, "review-page-seal");
    let places = HashMap::from([("#a".to_owned(), at(100., 50., 60., 16.))]);
    hear(live, "seal", Event::Places(places));
    assert_eq!(
        rect(live, "pin-draft")[..2],
        [x + 50. + 60. + 4., y + 100. - 8.]
    );
    let pages = &live
        .rt
        .state
        .navigation
        .review
        .as_ref()
        .unwrap()
        .shown
        .pages;
    assert_eq!(pages["seal"].watched, ["#a"]);
    assert!(pages["web"].watched.is_empty());
}

#[test]
fn more_space_gives_one_part_the_window_at_three_widths() {
    let mut page = page(&[]);
    let live = &mut page.live;
    live.rt.set_viewport((1440., 900.), 2.);
    for slot in ["seal", "web", "code", "img"] {
        assert!(has(live, &format!("review-wide-{slot}")), "{slot}");
    }
    assert!(!has(live, "review-wide-list"));

    press(live, "review-wide-seal");
    assert_eq!(rect(live, "review-wide"), [0., 0., 1440., 900.]);
    assert!(!has(live, "review-head") && !has(live, "art-web"));
    assert!(pressed(live, "review-device-Desktop"));
    assert_eq!(rect(live, "review-page-seal")[2], 1280.);
    hear(live, "seal", Event::Height(2000.));
    assert_eq!(rect(live, "review-page-seal")[3], 2000.);
    for (name, width) in [("Tablet", 834.), ("Phone", 390.), ("Desktop", 1280.)] {
        click(live, &format!("review-device-{name}"));
        assert!(pressed(live, &format!("review-device-{name}")));
        assert_eq!(rect(live, "review-page-seal")[2], width, "{name}");
        // The page goes on running.
        assert_eq!(rect(live, "review-page-seal")[3], 2000.);
    }
    // Escape leaves Comment, not More space.
    press(live, "preview-comment-seal");
    press_key(live, Key::Escape);
    assert!(pressed(live, "preview-use-seal"));
    assert!(has(live, "review-wide"));
    // A window narrower than the width gives what it has.
    live.rt.set_viewport((600., 900.), 2.);
    live.rt.frame(1.);
    assert!(rect(live, "review-page-seal")[2] < 600.);
    live.rt.set_viewport((1440., 900.), 2.);

    click(live, "review-done");
    assert!(!has(live, "review-wide"));
    assert!(has(live, "review-head") && has(live, "art-web"));
}

#[test]
fn more_space_for_code_and_images_has_no_widths() {
    for slot in ["code", "img"] {
        let mut page = page(&[]);
        let live = &mut page.live;
        press(live, &format!("review-wide-{slot}"));
        assert!(has(live, "review-wide") && has(live, &format!("art-body-{slot}")));
        assert!(!has(live, "review-device-Desktop"));
        assert!(!has(live, "art-body-seal"));
    }
}

#[test]
fn more_space_shows_that_parts_pins_and_starts_over() {
    let on_seal = r#"{"id":"q","part":"seal","label":"the page","review":"r1"}"#;
    let on_web = r#"{"id":"w","part":"web","label":"the page","review":"r1"}"#;
    let mut page = page(&[anchored("m1", on_seal), anchored("m2", on_web)]);
    let live = &mut page.live;
    live.rt.set_viewport((1440., 900.), 2.);
    live.rt.frame(1.);
    type_in(live, "message-draft", "Half a thought");
    press(live, "pin-q");
    says(live, &["on the page", "Send"]);
    hear(live, "seal", Event::Height(321.));
    press(live, "preview-comment-web");
    live.rt
        .update(|_, tx| tx.scroll_to_instant("review-scroll-r1", 0., 0.));
    live.rt.frame(1.);
    let first = rect(live, "art-seal");

    // Pressed with the review scrolled down.
    live.rt.update(|_, tx| tx.scroll_center("art-img"));
    live.rt.frame(1.);
    assert!(rect(live, "art-seal")[1] < first[1]);
    live.rt.update(|s, _| s.more_space("seal".into()));
    live.rt.frame(1.);
    assert!(has(live, "pin-q") && !has(live, "pin-w"));
    // The open thread closes, and the page is built anew.
    assert!(!live.shows("Send"));
    assert_eq!(rect(live, "review-page-seal")[3], 480.);

    click(live, "pin-q");
    says(live, &["Send"]);
    click(live, "review-done");
    assert!(has(live, "pin-w"));
    says(live, &["Send"]);
    assert!(pressed(live, "preview-use-web"));
    // The box for the whole review comes back empty, and the review from its top.
    assert_eq!(live.rt.state.composer.draft_text(), "");
    live.rt.frame(1.);
    assert_eq!(rect(live, "art-seal")[1], first[1]);
}

#[test]
fn a_part_that_goes_takes_its_page_with_it() {
    let mut page = page(&[]);
    let live = &mut page.live;
    let pages = |live: &Live| {
        let mut slots: Vec<String> = live
            .rt
            .state
            .navigation
            .review
            .as_ref()
            .map(|open| open.shown.pages.keys().cloned().collect())
            .unwrap_or_default();
        slots.sort();
        slots
    };
    assert_eq!(pages(live), ["seal", "web"]);
    press(live, "review-wide-seal");
    assert_eq!(pages(live), ["seal"]);
    assert!(has(live, "review-wide"));
    let parts = r#"[{"id":"web","kind":"preview","label":"Site","title":"Web","url":"http://127.0.0.1:2/"}]"#;
    now(
        live,
        &[review("r1", &format!(r#"{FINNS},"parts":{parts}"#))],
    );
    until(live, |live| has(live, "art-web"));
    assert_eq!(pages(live), ["web"]);
    go(live, "/conversations/t");
    assert!(pages(live).is_empty());
}

#[test]
fn escape_closes_find_and_returns_the_page_to_use_it() {
    let mut page = page(&[]);
    let live = &mut page.live;
    press(live, "preview-comment-seal");
    live.rt.update(|s, tx| s.show_find(tx));
    until(live, |l| l.focused().as_deref() == Some("find-query"));
    press_key(live, Key::Escape);
    assert!(!live.rt.state.find.active);
    assert!(pressed(live, "preview-use-seal"));
}

#[test]
fn more_space_leaves_no_sidebar_controls_underneath() {
    let mut page = page(&[]);
    let live = &mut page.live;
    live.rt.update(|s, _| s.sync_sidebar());
    until(live, |l| !l.rt.state.awaiting_you());
    let sidebar = |live: &Live| {
        let tree = live.rt.accessibility_tree();
        let mut names = tree.nodes.iter().filter_map(|(_, n)| n.label());
        names.any(|name| name == "Conversations")
    };
    assert!(sidebar(live));
    press(live, "review-wide-seal");
    assert!(has(live, "review-wide"));
    assert!(!sidebar(live));
    for _ in 0..12 {
        press_key(live, Key::Tab);
        let key = live.focused().unwrap();
        assert!(
            key.starts_with("review-device-")
                || key.starts_with("preview-")
                || key == "review-done",
            "{key}"
        );
    }
}

#[test]
fn the_rejection_reason_survives_more_space() {
    let mut page = page(&[]);
    let live = &mut page.live;
    press(live, "review-reject");
    type_in(live, "reject-reason", "Change the date");
    press(live, "review-wide-web");
    assert!(has(live, "review-wide"));
    assert!(!has(live, "reject"));
    click(live, "review-done");
    assert!(has(live, "reject"));
    says(live, &["Change the date"]);
}
