//! Pointing at parts, the pins and the list of questions. Ranges, spots and labels are what the
//! old `ReviewPart.tsx` gave for `pointing_parts.json` in a browser.

use super::*;
use crate::design::doc;
use crate::review::{parts::soft_breaks, spots};
use rune::{Ime, Key, KeyEvent, Mods};
use serde_json::Value;

fn fixture() -> String {
    include_str!("pointing_parts.json").replace('\n', "")
}

fn body_of_text() -> String {
    let parts = crate::local::json(&fixture()).unwrap();
    let text = &parts.as_array().unwrap()[2];
    crate::reader::string(text, "body").unwrap().to_owned()
}

/// The place in `blocks` of byte `at` of their words run together, as the old page's
/// `textContent` has them: without the line breaks.
fn place(blocks: &[std::rc::Rc<doc::Block>], at: usize, end: bool) -> spots::Place {
    let mut seen = 0;
    for (block, shown) in blocks.iter().enumerate() {
        for (byte, c) in shown.text().char_indices() {
            if c == '\n' && !shown.is_code() {
                continue;
            }
            if !end && seen == at {
                return (block, byte);
            }
            seen += c.len_utf8();
            if end && seen == at {
                return (block, byte + c.len_utf8());
            }
        }
    }
    panic!("no byte {at}")
}

#[test]
fn a_selection_stands_in_the_source_where_the_old_page_put_it() {
    let source = body_of_text();
    let blocks = doc::parse(&soft_breaks(&source));
    let words = spots::words(&blocks, &source);
    let all: String = blocks
        .iter()
        .map(|b| {
            if b.is_code() {
                b.text().to_owned()
            } else {
                b.text().replace('\n', "")
            }
        })
        .collect();
    for (from, to, start, end) in [
        ("Getting", "started", 2, 17),
        ("Welcome", "team", 19, 40),
        ("team", "read", 36, 52),
        ("docs", "first", 58, 90),
        ("first.", "A single", 85, 100),
        ("hand", "book", 133, 143),
        ("buddy", "One", 157, 171),
        ("Two", "smile", 175, 187),
        ("npm", "dev", 193, 204),
        ("cell one", "cell two", 232, 251),
        ("same", "words", 260, 275),
        ("&", "more.", 276, 287),
        ("Getting", "more.", 2, 287),
        ("elcom", "to th", 20, 32),
        ("andb", "andb", 134, 140),
        ("oo", "oo", 140, 142),
        ("ngle line", "Read the han", 96, 136),
    ] {
        let a = all.find(from).unwrap();
        let b = a + all[a..].find(to).unwrap() + to.len();
        let found = spots::stretch(
            &blocks,
            &words,
            place(&blocks, a, false),
            place(&blocks, b, true),
        );
        assert_eq!(found, Some(start..end), "{from} → {to}");
    }
}

#[test]
fn a_few_words_are_quoted_and_cut_between_letters() {
    for (words, quoted) in [
        ("a".repeat(40), format!("“{}”", "a".repeat(40))),
        ("a".repeat(41), format!("“{}…”", "a".repeat(39))),
        ("é".repeat(41), format!("“{}…”", "é".repeat(39))),
        ("  x \u{a0}\u{feff}\n\t y  ".into(), "“x y”".into()),
        // A letter as seen that does not fit goes whole: an emoji, a family, a flag.
        (
            format!("{}😀bcd", "a".repeat(38)),
            format!("“{}…”", "a".repeat(38)),
        ),
        (
            format!("{}👨‍👩‍👧 bcd", "a".repeat(35)),
            format!("“{}…”", "a".repeat(35)),
        ),
        (
            format!("{}🇨🇭 bcd", "a".repeat(37)),
            format!("“{}…”", "a".repeat(37)),
        ),
    ] {
        assert_eq!(spots::quote(&words), quoted, "{words:?}");
    }
}

#[test]
fn a_drag_over_an_image_gives_the_old_region() {
    // In the old page's box of 794 by 200, whose top sat 0.6875 below a whole point.
    let at = |x: f64, y: f64| [x / 794., (y - 0.6875) / 200.];
    let region =
        |from: [f64; 2], to: [f64; 2]| spots::region([from[0], from[1], to[0], to[1]]).to_string();
    let wanted =
        r#"{"h":0.4,"kind":"region","w":0.4030226700251889,"x":0.2518891687657431,"y":0.1965625}"#;
    assert_eq!(region(at(200., 40.), at(520., 120.)), wanted);
    assert_eq!(region(at(520., 120.), at(200., 40.)), wanted);
    let small = r#"{"h":0.05,"kind":"region","w":0.05,"x":0.10094458438287154,"y":0.2215625}"#;
    assert_eq!(region(at(100., 50.), at(100., 50.)), small);
    assert_eq!(region(at(100., 50.), at(400., 52.)), small);
    assert_eq!(
        region([0.002, 0.002], [0.002, 0.002]),
        r#"{"h":0.05,"kind":"region","w":0.05,"x":0,"y":0}"#
    );
    assert_eq!(
        region([0.99, 0.99], [0.99, 0.99]),
        r#"{"h":0.05,"kind":"region","w":0.05,"x":0.95,"y":0.95}"#
    );
}

/// The review `r1` over the fixture's parts, with `flags` and the comments `said`.
fn pointed(flags: &str, said: &[String]) -> (Vec<String>, Page) {
    let more = format!(r#"{FINNS},"flags":[{flags}],"parts":{}"#, fixture());
    let mut rows = vec![review("r1", &more)];
    rows.extend(said.iter().cloned());
    let mut page = open(&rows, "r1");
    until(&mut page.live, |live| has(live, "review-image-img"));
    (rows, page)
}

fn comment(id: &str, sender: &str, anchor: &str, words: &str) -> String {
    message(
        id,
        sender,
        "plain",
        &format!(r#"{{"text":"{words}","anchor":{anchor}}}"#),
    )
}

fn on(pin: &str, part: &str, label: &str, spot: &str) -> String {
    let spot = if spot.is_empty() {
        String::new()
    } else {
        format!(r#","spot":{spot}"#)
    };
    format!(r#"{{"id":"{pin}","part":"{part}","label":"{label}","review":"r1"{spot}}}"#)
}

/// What the last reply sent, its new pin's id replaced by `ID`.
fn replied(live: &mut Live) -> (String, String) {
    let sent = sends(live).pop().unwrap();
    let body = sent.strip_prefix("send_message ").unwrap();
    let parsed = crate::local::json(body).unwrap();
    let anchor = parsed.get("anchor").unwrap();
    let id = crate::reader::string(anchor, "id").unwrap().to_owned();
    (body.replace(&id, "ID"), id)
}

fn value(live: &Live, key: &str) -> String {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .find(|(_, n)| n.label() == Some(key))
        .and_then(|(_, n)| n.value())
        .unwrap_or_default()
        .to_owned()
}

fn key(live: &mut Live, key: Key) {
    live.rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    live.poll();
}

fn tab_to(live: &mut Live, target: &str) {
    for _ in 0..50 {
        if live.focused().as_deref() == Some(target) {
            return;
        }
        key(live, Key::Tab);
    }
    panic!("Tab never reaches {target}");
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

/// Shows element `key` and waits until the box for it has the keyboard.
fn typing(live: &mut Live) {
    until(live, |live| live.focused().as_deref() == Some("pin-say"));
}

fn press(live: &mut Live, key: &str) {
    let key = key.to_owned();
    let scrolled = key.clone();
    live.rt.update(move |_, tx| tx.scroll_center(scrolled));
    live.rt.frame(1.);
    click(live, &key);
}

#[test]
fn a_pressed_line_figure_and_item_each_send_their_own_spot() {
    for (key_of, part, label, spot) in [
        (
            "code-code-1",
            "code",
            "x.ts:8",
            r#"{"kind":"line","file":"a/x.ts","line":8}"#,
        ),
        (
            "code-code-2",
            "code",
            "x.ts:9 (removed)",
            r#"{"kind":"line","file":"a/x.ts","line":9,"removed":true}"#,
        ),
        (
            "code-code-6",
            "code",
            "x.ts:9",
            r#"{"kind":"line","file":"b/x.ts","line":9}"#,
        ),
        (
            "figure-num-0",
            "num",
            "Tickets",
            r#"{"kind":"figure","label":"Tickets"}"#,
        ),
        (
            "item-items-1",
            "items",
            "Priya",
            r#"{"kind":"item","item":"p"}"#,
        ),
    ] {
        let (_, mut page) = pointed("", &[]);
        let live = &mut page.live;
        press(live, key_of);
        typing(live);
        says(live, &[&format!("on {label}"), "+"]);
        live.rt.paste("  Why this?  ");
        live.answer("send_message", "{}");
        key(live, Key::Enter);
        until(live, |live| !sends(live).is_empty());
        let (body, _) = replied(live);
        assert_eq!(
            body,
            crate::local::sorted(&format!(
                r#"{{"threadId":"t","text":"Why this?","anchor":{{"id":"ID","part":"{part}","label":"{label}","review":"r1","spot":{spot}}}}}"#
            ))
        );
    }
}

#[test]
fn the_new_pins_thread_opens_once_the_comment_is_read_back() {
    let (mut rows, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("Shorter.");
    live.answer("send_message", "{}");
    live.answer("open_thread", &thread(&rows));
    key(live, Key::Enter);
    until(live, |live| !has(live, "pin-draft"));
    assert!(!has(live, "pop"), "its pin is not read yet");
    let (_, id) = replied(live);
    let anchor = on(&id, "items", "Sam", r#"{"kind":"item","item":"s"}"#);
    rows.push(comment("q", "u", &anchor, "Shorter."));
    now(live, &rows);
    typing(live);
    says(
        live,
        &[
            "on Sam",
            "Shorter.",
            "1 open",
            "1 total",
            "You asked · on Sam",
        ],
    );
    assert!(has(live, &format!("pin-{id}")));
    assert_eq!(value(live, "Reply"), "");
}

#[test]
fn an_empty_box_and_a_second_press_send_nothing_and_escape_closes() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    click(live, "pin-send");
    live.focus("pin-say");
    live.rt.paste("   ");
    key(live, Key::Enter);
    live.settle();
    assert_eq!(sends(live), Vec::<String>::new());
    live.rt.paste("Once");
    // No answer: the box stays as it was and cannot send again.
    live.answer("send_message", "@500 Error\nnot json");
    key(live, Key::Enter);
    until(live, |live| !sends(live).is_empty());
    key(live, Key::Enter);
    live.settle();
    click(live, "pin-send");
    live.settle();
    assert_eq!(sends(live).len(), 1);
    assert!(!has(live, "review-problem"));
    assert_eq!(value(live, "Comment"), "   Once");
    live.focus("pin-say");
    key(live, Key::Escape);
    assert!(!has(live, "pop") && !has(live, "pin-draft"));
}

#[test]
fn a_refusal_from_another_box_cannot_unlock_a_pending_send() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("First");
    key(live, Key::Enter);
    press(live, "figure-num-0");
    live.focus("pin-say");
    live.rt.paste("Second");

    // Deliver the first refusal just after the second send, before its answer.
    live.rt.frame(1.);
    live.refuse("send_message", "First refused.");
    live.work();
    live.click("pin-send");
    live.poll();
    assert!(live.shows("First refused."));
    assert_eq!(value(live, "Comment"), "Second");
    key(live, Key::Enter);
    live.work();
    let sent = sends(live);
    assert_eq!(sent.len(), 2);
    assert!(sent[0].contains("First") && sent[1].contains("Second"));
}

#[test]
fn a_refused_reply_keeps_its_words_and_says_why_under_the_header() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("Keep me");
    live.refuse("send_message", "Too long.");
    key(live, Key::Enter);
    says(live, &["Too long."]);
    assert_eq!(value(live, "Comment"), "Keep me");
    live.answer("send_message", "{}");
    click(live, "pin-send");
    until(live, |live| !live.shows("Too long."));
}

#[test]
fn a_draft_keeps_its_words_while_it_stays_on_its_part() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("Half");
    // Pressing elsewhere outside the box closes nothing.
    live.rt.pointer_down(5., 5.);
    live.rt.pointer_up(5., 5.);
    live.poll();
    assert!(has(live, "pop"));
    press(live, "item-items-1");
    says(live, &["on Priya"]);
    assert_eq!(value(live, "Comment"), "Half");
    press(live, "figure-num-0");
    says(live, &["on Tickets"]);
    assert_eq!(value(live, "Comment"), "");
    typing(live);
    live.rt.paste("Gone");
    click(live, "pop-close");
    assert!(!has(live, "pop"));
    press(live, "figure-num-0");
    assert_eq!(value(live, "Comment"), "");
}

#[test]
fn a_live_change_keeps_the_words_being_typed() {
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added.","spot":{"kind":"item","item":"s"}}"#;
    let (mut rows, mut page) = pointed(flag, &[]);
    let live = &mut page.live;
    press(live, "pin-a");
    typing(live);
    live.rt.paste("Typing");
    rows.push(comment(
        "other",
        "m",
        &on("z", "items", "Priya", ""),
        "Also here.",
    ));
    now(live, &rows);
    says(live, &["2 open"]);
    assert_eq!(value(live, "Reply"), "Typing");
    press(live, "qa-z");
    typing(live);
    assert_eq!(value(live, "Reply"), "");
    press(live, "qa-a");
    typing(live);
    assert_eq!(value(live, "Reply"), "");
}

#[test]
fn replying_sends_the_pins_own_anchor() {
    let flag = r#"{"id":"a","part":"num","label":"Tickets","says":"Down.","spot":{"kind":"figure","label":"Tickets"}}"#;
    let anchor = r#"{"review":"r1","id":"q","part":"code","label":"x.ts:8","spot":{"kind":"line","file":"a/x.ts","line":8},"more":0.05}"#;
    let (_, mut page) = pointed(flag, &[comment("m1", "m", anchor, "Why\\n\\nnot?")]);
    let live = &mut page.live;
    says(
        live,
        &[
            "2 open",
            "2 total",
            "Maya asked · on x.ts:8",
            "Why not?",
            "Builder flagged · on Tickets",
            "Down.",
        ],
    );
    live.answer("send_message", "{}");
    for (pin, id, wanted) in [
        (
            "pin-q",
            "q",
            r#"{"id":"q","part":"code","label":"x.ts:8","spot":{"kind":"line","file":"a/x.ts","line":8},"more":0.05,"review":"r1"}"#,
        ),
        (
            "pin-a",
            "a",
            r#"{"id":"a","part":"num","label":"Tickets","spot":{"kind":"figure","label":"Tickets"},"review":"r1"}"#,
        ),
    ] {
        press(live, pin);
        typing(live);
        live.rt.paste("Fixed.");
        live.rt.frame(1.);
        click(live, "pin-send");
        until(live, |live| {
            sends(live)
                .last()
                .is_some_and(|s| s.contains(&format!(r#""id":"{id}""#)))
        });
        assert_eq!(
            sends(live).pop().unwrap(),
            format!(
                "send_message {}",
                crate::local::sorted(&format!(
                    r#"{{"threadId":"t","text":"Fixed.","anchor":{wanted}}}"#
                ))
            )
        );
        until(live, |live| value(live, "Reply").is_empty());
    }
}

#[test]
fn a_pin_opens_shuts_and_comes_from_the_list() {
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added."}"#;
    let anchor = on(
        "q",
        "code",
        "x.ts:8",
        r#"{"kind":"line","file":"a/x.ts","line":8}"#,
    );
    let said = [
        comment("m1", "u", &anchor, "Why?"),
        comment("m2", "b", &anchor, "Because."),
    ];
    let (_, mut page) = pointed(flag, &said);
    let live = &mut page.live;
    says(
        live,
        &["1 open", "1 answered", "2 total", "Answered", "Open"],
    );
    let pin = |live: &mut Live, label: &str| {
        let tree = live.rt.accessibility_tree();
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .map(|(_, n)| n.is_expanded())
            .expect(label)
    };
    assert_eq!(pin(live, "Pin 1 on x.ts:8"), Some(false));
    assert_eq!(pin(live, "Pin A on Sam"), Some(false));
    press(live, "qa-q");
    typing(live);
    assert_eq!(pin(live, "Pin 1 on x.ts:8"), Some(true));
    says(live, &["on x.ts:8", "You", "Builder", "Because."]);
    press(live, "pin-q");
    assert!(!has(live, "pop"));
    press(live, "pin-q");
    assert!(has(live, "pop"));
}

#[test]
fn enter_and_space_point_at_lines_figures_and_items() {
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added.","spot":{"kind":"item","item":"s"}}"#;
    let (_, mut page) = pointed(flag, &[]);
    let live = &mut page.live;
    for (element, press_key, label) in [
        ("code-code-1", Key::Enter, "x.ts:8"),
        ("code-code-2", Key::Text(" ".into()), "x.ts:9 (removed)"),
        ("figure-num-0", Key::Text(" ".into()), "Tickets"),
        ("figure-num-0", Key::Enter, "Tickets"),
        ("item-items-0", Key::Enter, "Sam"),
        ("item-items-1", Key::Text(" ".into()), "Priya"),
    ] {
        if has(live, "pop") {
            click(live, "pop-close");
            assert!(!has(live, "pop"));
        }
        tab_to(live, element);
        key(live, press_key);
        assert!(has(live, "pop"), "{element} should open pop");
        says(live, &[&format!("on {label}")]);
    }
    click(live, "pop-close");
    assert!(!has(live, "pop"));
    tab_to(live, "review-shot-img");
    key(live, Key::Enter);
    key(live, Key::Text(" ".into()));
    assert!(!has(live, "pop"), "keys do nothing on an image");

    // Enter and Space toggle a pin, as the old <button> does.
    tab_to(live, "pin-a");
    key(live, Key::Enter);
    assert!(has(live, "pop"));
    says(live, &["on Sam", "Added."]);
    tab_to(live, "pin-a");
    key(live, Key::Text(" ".into()));
    assert!(!has(live, "pop"));
    tab_to(live, "pin-a");
    key(live, Key::Text(" ".into()));
    assert!(has(live, "pop"));
}

#[test]
fn a_press_and_a_drag_on_an_image_point_at_regions() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    live.rt.update(|_, tx| tx.scroll_center("review-shot-img"));
    live.rt.frame(1.);
    let [x, y, w, h] = rect(live, "review-shot-img");
    let at = |fx: f32, fy: f32| (x + w * fx, y + h * fy);
    let send = |live: &mut Live| {
        typing(live);
        says(live, &["on a region of the image"]);
        live.rt.paste("Here");
        live.answer("send_message", "{}");
        let before = sends(live).len();
        key(live, Key::Enter);
        until(live, |live| sends(live).len() > before);
        let (body, _) = replied(live);
        let body = crate::local::json(&body).unwrap();
        let spot = body.get("anchor").unwrap().get("spot").unwrap().clone();
        ["x", "y", "w", "h"].map(|f| spot.get(f).and_then(Value::as_f64).unwrap())
    };
    let near = |got: [f64; 4], wanted: [f64; 4]| {
        assert!(
            got.iter().zip(wanted).all(|(g, w)| (g - w).abs() < 0.005),
            "{got:?} {wanted:?}"
        );
    };
    let (ax, ay) = at(0.25, 0.25);
    let (bx, by) = at(0.75, 0.5);
    live.rt.pointer_down(ax, ay);
    live.rt.pointer_move(bx, by);
    live.rt.frame(1.);
    assert!(has(live, "pin-region"));
    live.rt.pointer_up(bx, by);
    near(send(live), [0.25, 0.25, 0.5, 0.25]);
    let (cx, cy) = at(0.5, 0.5);
    live.rt.pointer_down(cx, cy);
    live.rt.pointer_up(cx, cy);
    near(send(live), [0.475, 0.475, 0.05, 0.05]);

    // Let go past the edge: nothing is pointed at and the box stays until the next press.
    live.rt.pointer_down(ax, ay);
    live.rt.pointer_move(bx, by);
    live.rt.pointer_move(x + w + 40., by);
    live.rt.pointer_up(x + w + 40., by);
    live.rt.frame(1.);
    assert!(!has(live, "pop"));
    assert!(has(live, "pin-region"));
    live.rt.pointer_down(cx, cy);
    live.rt.pointer_up(cx, cy);
    near(send(live), [0.475, 0.475, 0.05, 0.05]);
    assert!(!has(live, "pin-region"));
}

#[test]
fn tab_goes_from_the_parts_to_their_pins_and_into_the_box() {
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added.","spot":{"kind":"item","item":"s"}}"#;
    let (_, mut page) = pointed(flag, &[]);
    let live = &mut page.live;
    press(live, "pin-a");
    typing(live);
    tab_to(live, "item-items-1");
    for next in ["pin-a", "pop-close", "pin-say", "qa-a"] {
        key(live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some(next));
    }
    // Once text is typed, Send becomes a Tab stop before the questions list.
    live.focus("pin-say");
    live.rt.paste("Reply");
    live.poll();
    for next in ["pin-send", "qa-a"] {
        key(live, Key::Tab);
        assert_eq!(live.focused().as_deref(), Some(next));
    }
}

#[test]
fn an_input_method_writes_in_the_box_and_its_keys_stay_its_own() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("Hi ");
    live.rt
        .ime(Ime::Preedit("nih".into(), Some((3, 3)), Vec::new()));
    key(live, Key::Escape);
    assert!(
        has(live, "pop"),
        "the input method's own Escape closes nothing"
    );
    live.answer("send_message", "{}");
    key(live, Key::Enter);
    live.settle();
    assert_eq!(
        sends(live),
        Vec::<String>::new(),
        "Enter during IME composition must not send"
    );
    live.rt.ime(Ime::Commit("你好".into()));
    live.poll();
    assert_eq!(value(live, "Comment"), "Hi 你好");
}

fn drag_over(live: &mut Live, key_of: &str) {
    let [x, y, w, h] = rect(live, key_of);
    live.rt.pointer_down(x + 1., y + h / 2.);
    live.rt.pointer_move(x + w / 2., y + h / 2.);
    live.rt.pointer_move(x + w - 1., y + h / 2.);
    live.rt.frame(1.);
    live.rt.pointer_up(x + w - 1., y + h / 2.);
    live.poll();
}

#[test]
fn selected_words_keep_their_pin_after_a_reload() {
    let (mut rows, mut page) = pointed("", &[]);
    let live = &mut page.live;
    // The list item "Meet your *buddy*".
    let block = "review-text-text-t3";
    let scrolled = block.to_owned();
    live.rt.update(move |_, tx| tx.scroll_center(scrolled));
    live.rt.frame(1.);
    drag_over(live, block);
    typing(live);
    says(live, &["on “Meet your buddy”"]);
    live.rt.paste("Include the booking link.");
    live.answer("send_message", "{}");
    key(live, Key::Enter);
    until(live, |live| !sends(live).is_empty());
    let (body, id) = replied(live);
    let source = body_of_text();
    let start = source.find("Meet").unwrap();
    let end = source.find("buddy").unwrap() + 5;
    let spot = format!(r#"{{"end":{end},"kind":"range","start":{start}}}"#);
    assert!(body.contains(&format!(r#""spot":{spot}"#)), "{body}");
    rows.push(comment(
        "q",
        "u",
        &on(&id, "text", "“Meet your buddy”", &spot),
        "Include the booking link.",
    ));
    now(live, &rows);
    until(live, |live| has(live, &format!("pin-{id}")));
    live.settle();
    let pin = rect(live, &format!("pin-{id}"));
    let line = rect(live, block);
    let middle = |r: [f32; 4]| r[1] + r[3] / 2.;
    assert!((middle(pin) - middle(line)).abs() < 10., "{pin:?} {line:?}");
}

#[test]
fn letting_go_of_a_selection_outside_the_words_points_at_nothing() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    let block = "review-text-text-t3";
    live.rt
        .update(|_, tx| tx.scroll_center("review-text-text-t3"));
    live.rt.frame(1.);
    let [x, y, w, h] = rect(live, block);
    live.rt.pointer_down(x + 1., y + h / 2.);
    live.rt.pointer_move(x + w / 2., y + h / 2.);
    live.rt.pointer_move(1400., y + h / 2.);
    live.rt.frame(1.);
    live.rt.pointer_up(1400., y + h / 2.);
    live.poll();
    assert!(!has(live, "pop") && !has(live, "pin-draft"), "{w}");
}

#[test]
fn dragging_between_frames_points_at_the_words() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    live.rt
        .update(|_, tx| tx.scroll_center("review-text-text-t3"));
    live.rt.frame(1.);
    let [x, y, w, h] = rect(live, "review-text-text-t3");
    live.rt.pointer_down(x + 1., y + h / 2.);
    live.rt.pointer_move(x + w - 1., y + h / 2.);
    live.rt.pointer_up(x + w - 1., y + h / 2.);
    live.poll();
    says(live, &["on “Meet your buddy”"]);
}

#[test]
fn a_double_click_on_a_word_points_at_it() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    live.rt
        .update(|_, tx| tx.scroll_center("review-text-text-t3"));
    live.rt.frame(1.);
    let [x, y, _, h] = rect(live, "review-text-text-t3");
    for _ in 0..2 {
        live.rt.pointer_down(x + 5., y + h / 2.);
        live.rt.frame(0.02);
        live.rt.pointer_up(x + 5., y + h / 2.);
    }
    live.poll();
    says(live, &["on “Meet”"]);
}

/// Each pin's left and top on its part's body.
fn places(live: &mut Live, part: &str, pins: &[&str]) -> Vec<(f32, f32)> {
    let body = rect(live, &format!("art-body-{part}"));
    pins.iter()
        .map(|p| {
            let at = rect(live, &format!("pin-{p}"));
            (at[0] - body[0], at[1] - body[1])
        })
        .collect()
}

#[test]
fn pins_stand_where_the_old_page_put_them() {
    let line = |file: &str, n: u32| format!(r#"{{"kind":"line","file":"{file}","line":{n}}}"#);
    let said: Vec<String> = [
        ("l8", "code", line("a/x.ts", 8)),
        ("l10", "code", line("a/x.ts", 10)),
        ("gone", "code", line("c", 1)),
        ("whole", "code", String::new()),
        ("el", "code", r#"{"kind":"element","selector":"h1"}"#.into()),
        (
            "r",
            "img",
            r#"{"kind":"region","x":0.5,"y":0.25,"w":0.2,"h":0.3}"#.into(),
        ),
        ("f", "num", r#"{"kind":"figure","label":"Tickets"}"#.into()),
        ("i", "items", r#"{"kind":"item","item":"p"}"#.into()),
    ]
    .into_iter()
    .map(|(id, part, spot)| comment(id, "u", &on(id, part, id, &spot), "?"))
    .collect();
    let (_, mut page) = pointed("", &said);
    let live = &mut page.live;
    until(live, |live| has(live, "pin-r") && has(live, "pin-l8"));
    live.settle();
    for wide in [1440., 900.] {
        live.rt.set_viewport((wide, 2400.), 2.);
        live.rt.frame(1.);
        live.rt.frame(1.);
        assert!(!live.rt.frame(1.));
        let body = rect(live, "art-body-code")[2];
        let home = body - 30.;
        let got = places(live, "code", &["l8", "l10", "gone", "whole", "el"]);
        let row = 18.2;
        // A line's pin is level with its line, after its words; an empty line's is at the end.
        assert!(got[0].0 < home && got[0].0 > 100., "{got:?}");
        assert_eq!(got[1].0, body - 26.);
        assert!((got[1].1 - got[0].1 - 3. * row).abs() < 2., "{got:?}");
        // What cannot be found stacks in the corner; the whole part is the corner itself.
        assert_eq!(got[2], (home, 8.));
        for (n, at) in got[3..].iter().enumerate() {
            assert_eq!(at.0, home, "{got:?}");
            assert!(
                (at.1 - (8. + 26.4 * (n as f32 + 1.))).abs() < 0.5,
                "{got:?}"
            );
        }
        let image = rect(live, "review-image-img");
        let body = rect(live, "art-body-img");
        let r = places(live, "img", &["r"])[0];
        assert!((r.0 - (image[0] - body[0] + 0.7 * image[2] - 11.)).abs() < 0.6);
        assert!((r.1 - (image[1] - body[1] + 0.25 * image[3] - 11.)).abs() < 0.6);
        for (part, pin, of) in [("num", "f", "figure-num-0"), ("items", "i", "item-items-1")] {
            let body = rect(live, &format!("art-body-{part}"));
            let of = rect(live, of);
            let at = places(live, part, &[pin])[0];
            assert!((at.0 - (of[0] + of[2] - body[0] - 30.)).abs() < 0.6);
            assert!((at.1 - (of[1] - body[1] + 6.)).abs() < 0.6);
        }
    }
}

#[test]
fn the_reject_dialog_stands_over_an_open_pin() {
    let anchor = on(
        "gone",
        "p",
        "Gone",
        r#"{"kind":"text","quote":"not there"}"#,
    );
    let extra = format!(
        r#"{FINNS},"parts":[{{"id":"p","kind":"items","label":"Replies","title":"Part","items":[]}}]"#
    );
    let rows = vec![review("r1", &extra), comment("m", "u", &anchor, "Why?")];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    click(live, "pin-gone");
    // Over what comes after its part: its box takes the press, not the list below.
    let [_, y, _, h] = rect(live, "pin-say");
    assert!(y + h / 2. > rect(live, "qa-gone")[1], "they overlap");
    live.focus("review-approve");
    click(live, "pin-say");
    assert_eq!(live.focused().as_deref(), Some("pin-say"));
    click(live, "review-reject");
    // Its corner dragged down, so that its buttons are where the comments are.
    let [x, y, w, h] = rect(live, "reject-grip");
    let (x, y) = (x + w / 2., y + h / 2.);
    live.rt.pointer_down(x, y);
    live.rt.pointer_move(x, y + 120.);
    live.rt.pointer_up(x, y + 120.);
    live.rt.frame(1.);
    live.rt.frame(1.);
    live.settle();
    let pop = rect(live, "pop");
    let send = rect(live, "reject-send");
    let at = [send[0] + send[2] / 2., send[1] + send[3] / 2.];
    assert!(
        at[0] > pop[0] && at[0] < pop[0] + pop[2] && at[1] > pop[1] && at[1] < pop[1] + pop[3],
        "they overlap: {pop:?} {send:?}"
    );
    type_in(live, "reject-reason", "Too vague.");
    live.answer("send_message", "{}");
    click(live, "reject-send");
    live.settle();
    assert_eq!(sends(live).len(), 1);
}

#[test]
fn a_pin_on_a_line_out_of_view_is_reached_from_the_list() {
    let lines: Vec<_> = (1..=5000)
        .map(|i| format!(r#"{{"op":"add","n":{i},"text":"let line_{i} = {i};"}}"#))
        .collect();
    let parts = format!(
        r#","parts":[{{"id":"big","kind":"code","label":"Code","title":"Big","files":[{{"path":"src/big.rs","hunks":[{{"lines":[{}]}}]}}]}}]"#,
        lines.join(",")
    );
    let anchor = on(
        "far",
        "big",
        "big.rs:4000",
        r#"{"kind":"line","file":"src/big.rs","line":4000}"#,
    );
    let rows = vec![review("r1", &parts), comment("m", "u", &anchor, "Far?")];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    live.rt.set_viewport((1440., 900.), 2.);
    live.rt.frame(1.);
    click(live, "review-reject");
    assert!(has(live, "pin-far"));
    assert!(!has(live, "code-big-3999"));
    click(live, "reject-cancel");
    let list_at = rect(live, "qa-far");
    assert!(list_at[1] > 900., "the list is far below");
    press(live, "qa-far");
    until(live, |live| has(live, "code-big-3999"));
    live.settle();
    let pin = rect(live, "pin-far");
    let row = rect(live, "code-big-3999");
    assert!(
        (pin[1] + 11. - (row[1] + row[3] / 2.)).abs() < 1.5,
        "{pin:?} {row:?}"
    );
    assert!(pin[1] > 100. && pin[1] < 800., "{pin:?}");
}

#[test]
fn pins_settle_after_async_image_load_round_change_and_scroll() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Barrier};

    // 1. Async HTTP image loading while review is open and after clicking its qa-row.
    let parts_json = crate::local::json(&fixture()).unwrap();
    let img_url = crate::reader::string(&parts_json.as_array().unwrap()[1], "url").unwrap();
    let b64 = img_url.split_once(",").unwrap().1;
    let png_bytes = hyperidle_domain::base64::decode(b64).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let gate = Arc::new(Barrier::new(2));
    let gate2 = gate.clone();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut b = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") && stream.read_exact(&mut b).is_ok() {
            buf.push(b[0]);
        }
        gate2.wait();
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            png_bytes.len()
        );
        let _ = stream.write_all(&png_bytes);
    });
    let parts = format!(
        r#","parts":[{{"id":"slow","kind":"image","label":"Image","title":"Slow","alt":"Loading pic","url":"http://127.0.0.1:{port}/pic.png"}}]"#
    );
    let anchor = on(
        "pimg",
        "slow",
        "a region of the image",
        r#"{"kind":"region","x":0.5,"y":0.8,"w":0.2,"h":0.1}"#,
    );
    let rows = vec![
        review("r1", &parts),
        comment("m", "u", &anchor, "Check bottom"),
    ];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    live.rt.set_viewport((1440., 900.), 2.);
    live.rt.frame(1.);
    press(live, "qa-pimg");
    assert!(has(live, "review-shot-slow-alt"));
    assert!(has(live, "pin-pimg"));
    gate.wait();
    until(live, |live| has(live, "review-image-slow"));
    // No extra user event: pin lands on the loaded image's coordinates and settles.
    let img = rect(live, "review-image-slow");
    let pin = rect(live, "pin-pimg");
    assert!(
        (pin[0] - (img[0] + 0.7 * img[2] - 11.)).abs() < 1.,
        "{pin:?} {img:?}"
    );
    assert!(
        (pin[1] - (img[1] + 0.8 * img[3] - 11.)).abs() < 1.,
        "{pin:?} {img:?}"
    );
    for _ in 0..10 {
        live.rt.frame(1. / 60.);
    }
    assert_eq!(
        rect(live, "pin-pimg"),
        pin,
        "pin must not drift or oscillate"
    );

    // 2. Scrolling a 5,000-line diff by wheel alone moves the pin from edge to after its words.
    let lines: Vec<_> = (1..=5000)
        .map(|i| format!(r#"{{"op":"add","n":{i},"text":"let x = {i};"}}"#))
        .collect();
    let big_parts = format!(
        r#","parts":[{{"id":"big","kind":"code","label":"Code","title":"Big","files":[{{"path":"src/big.rs","hunks":[{{"lines":[{}]}}]}}]}}]"#,
        lines.join(",")
    );
    let far_anchor = on(
        "far",
        "big",
        "big.rs:400",
        r#"{"kind":"line","file":"src/big.rs","line":400}"#,
    );
    let mut page = open(
        &[
            review("r1", &big_parts),
            comment("m", "u", &far_anchor, "Far?"),
        ],
        "r1",
    );
    let live = &mut page.live;
    live.rt.set_viewport((1440., 900.), 2.);
    live.rt.frame(1.);
    assert!(!has(live, "code-big-399"));
    for _ in 0..15 {
        live.rt.wheel(700., 450., -500.);
        live.rt.frame(1. / 60.);
    }
    for _ in 0..60 {
        live.rt.frame(1. / 60.);
    }
    assert!(has(live, "code-big-399"));
    let words = rect(live, "code-big-399-words");
    let pin = rect(live, "pin-far");
    assert!(
        (pin[0] - (words[0] + words[2] + 16.)).abs() < 1.,
        "{pin:?} {words:?}"
    );

    // 3. Round change places the new round's pins with none from the old round left behind.
    let p1 = r#","parts":[{"id":"same","kind":"items","label":"Replies","title":"R1","items":[{"id":"a","title":"A","body":"One"}]}]"#;
    let p2 = r#","parts":[{"id":"same","kind":"items","label":"Replies","title":"R2","items":[{"id":"a","title":"A","body":"One"},{"id":"b","title":"B","body":"Two"}]}]"#;
    let c1 = comment(
        "c1",
        "u",
        &on("p1", "same", "A", r#"{"kind":"item","item":"a"}"#),
        "Old",
    );
    let c2 = message(
        "c2",
        "u",
        "plain",
        r#"{"text":"New","anchor":{"id":"p2","part":"same","label":"B","review":"r2","spot":{"kind":"item","item":"b"}}}"#,
    );
    let rows = vec![
        review("r1", &format!("{FINNS}{p1}")),
        c1,
        verdict("r1", "u", "reject", "Try again."),
        review("r2", &format!(r#"{FINNS},"previousReviewId":"r1"{p2}"#)),
        c2,
    ];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    assert!(has(live, "pin-p1"));
    assert!(!has(live, "pin-p2"));
    click(live, "review-next");
    ready(live);
    assert!(!has(live, "pin-p1"), "round 1 pin must not linger");
    assert!(has(live, "pin-p2"));
    let item = rect(live, "item-same-1");
    let pin = rect(live, "pin-p2");
    assert!(
        (pin[0] - (item[0] + item[2] - 30.)).abs() < 1.,
        "{pin:?} {item:?}"
    );
    assert!((pin[1] - (item[1] + 6.)).abs() < 1., "{pin:?} {item:?}");
}

#[test]
fn closing_while_sending_part_disappearing_and_round_arriving_match_old_box() {
    // 1. Closing while in-flight: success reopens the pin; refusal stays closed and reports problem.
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added.","spot":{"kind":"item","item":"s"}}"#;
    let (mut rows, mut page) = pointed(flag, &[]);
    let live = &mut page.live;
    press(live, "pin-a");
    typing(live);
    live.rt.paste("On its way");
    key(live, Key::Enter);
    live.rt.frame(1. / 60.);
    // Second quick Enter sends nothing.
    key(live, Key::Enter);
    click(live, "pop-close");
    assert!(!has(live, "pop"));
    live.answer("send_message", "{}");
    live.answer("open_thread", &thread(&rows));
    until(live, |live| has(live, "pop"));
    assert_eq!(sends(live).len(), 1);
    assert_eq!(value(live, "Reply"), "");

    // Now close while a refused reply is in-flight: stays closed and shows refusal.
    live.focus("pin-say");
    live.rt.paste("Will fail");
    key(live, Key::Enter);
    click(live, "pop-close");
    assert!(!has(live, "pop"));
    live.refuse("send_message", "Denied.");
    says(live, &["Denied."]);
    assert!(!has(live, "pop"));

    // 2. New round arriving in thread keeps unsent words on current round.
    press(live, "pin-a");
    typing(live);
    live.rt.paste("Keep on r1");
    rows.push(review("r2", &format!(r#"{FINNS},"previousReviewId":"r1""#)));
    now(live, &rows);
    says(live, &["Review · round 1"]);
    assert_eq!(value(live, "Reply"), "Keep on r1");

    // 3. Draft's part disappearing on server update clears unsent words and closes the box.
    press(live, "figure-num-0");
    typing(live);
    live.rt.paste("Gone soon");
    let no_parts = vec![review("r1", &format!(r#"{FINNS},"parts":[]"#))];
    now(live, &no_parts);
    until(live, |live| !has(live, "pop"));
    assert!(!has(live, "pin-draft"));
}

#[test]
fn lines_without_numbers_equal_labels_and_corrupt_stored_pins_never_panic() {
    let parts = r#","parts":[
        {"id":"code","kind":"code","label":"Code","title":"Edge","files":[
            {"path":"a/x.ts","hunks":[{"lines":[
                {"op":"add","text":"no-n"},
                {"op":"del","text":"no-n-del"},
                {"op":"add","n":null,"text":"null-n"},
                {"op":"add","n":"","text":"empty-n"},
                {"op":"add","n":0,"text":"zero-n"},
                {"op":"add","n":"12","text":"str-n"}
            ]}]},
            {"path":"b/x.ts","hunks":[{"lines":[
                {"op":"add","n":0,"text":"b-zero"}
            ]}]}
        ]},
        {"id":"num","kind":"numbers","label":"Numbers","title":"Dup","figures":[
            {"label":"Same","value":"1"},
            {"label":"Same","value":"2"}
        ]},
        {"id":"items","kind":"items","label":"Replies","title":"Dup","items":[
            {"id":"i1","title":"Equal","body":"First"},
            {"id":"i2","title":"Equal","body":"Second"}
        ]},
        {"id":"txt","kind":"text","label":"Text","title":"Break","body":"Line one\\\nLine two"}
    ]"#;
    let corrupt = [
        comment(
            "c1",
            "u",
            r#"{"id":"bad1","part":"code","label":"a","review":"r1","spot":null}"#,
            "null spot",
        ),
        comment(
            "c2",
            "u",
            r#"{"id":"bad2","part":"code","label":"b","review":"r1","spot":42}"#,
            "num spot",
        ),
        comment(
            "c3",
            "u",
            r#"{"id":"bad3","part":"code","label":"c","review":"r1","spot":{}}"#,
            "empty spot",
        ),
        comment(
            "c4",
            "u",
            r#"{"id":"bad4","part":"code","label":"d","review":"r1","spot":{"kind":"unknown"}}"#,
            "unknown",
        ),
        comment(
            "c5",
            "u",
            r#"{"id":"bad5","part":"code","label":"e","review":"r1","spot":{"kind":"line"}}"#,
            "line no file",
        ),
        comment(
            "c6",
            "u",
            r#"{"id":"bad6","part":"txt","label":"f","review":"r1","spot":{"kind":"range","start":50,"end":10}}"#,
            "reversed range",
        ),
        comment(
            "c7",
            "u",
            r#"{"id":"bad7","part":"txt","label":"g","review":"r1","spot":{"kind":"range","start":-5,"end":5}}"#,
            "neg range",
        ),
        comment(
            "c8",
            "u",
            r#"{"id":"bad8","part":"txt","label":"h","review":"r1","spot":{"kind":"range","start":999,"end":1000}}"#,
            "oob range",
        ),
        comment(
            "c9",
            "u",
            r#"{"id":"bad9","part":"num","label":"i","review":"r1","spot":{"kind":"region","x":"bad"}}"#,
            "bad region",
        ),
        comment(
            "c10",
            "u",
            r#"{"id":"ok-undef","part":"code","label":"x.ts:undefined","review":"r1","spot":{"kind":"line","file":"a/x.ts"}}"#,
            "missing line",
        ),
        comment(
            "c11",
            "u",
            r#"{"id":"ok-null","part":"code","label":"x.ts:null","review":"r1","spot":{"kind":"line","file":"a/x.ts","line":null}}"#,
            "null line",
        ),
        comment(
            "c12",
            "u",
            r#"{"id":"ok-i2","part":"items","label":"Equal","review":"r1","spot":{"kind":"item","item":"i2"}}"#,
            "second equal title",
        ),
        comment(
            "c13",
            "u",
            r#"{"id":"ok-fig","part":"num","label":"Same","review":"r1","spot":{"kind":"figure","label":"Same"}}"#,
            "dup figure",
        ),
    ];
    let mut rows = vec![review("r1", &format!("{FINNS}{parts}"))];
    rows.extend(corrupt);
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    live.settle();

    // Missing `n` locates to row 1 (no-n), `n: null` locates to row 3 (null-n) — distinct!
    let p_undef = rect(live, "pin-ok-undef");
    let p_null = rect(live, "pin-ok-null");
    let row_undef = rect(live, "code-code-1");
    let row_null = rect(live, "code-code-3");
    assert!((p_undef[1] + 11. - (row_undef[1] + row_undef[3] / 2.)).abs() < 1.5);
    assert!((p_null[1] + 11. - (row_null[1] + row_null[3] / 2.)).abs() < 1.5);

    // Equal-title items with distinct ids locate to their own boxes; duplicate-label figure locates to first.
    let item2 = rect(live, "item-items-1");
    let p_i2 = rect(live, "pin-ok-i2");
    assert!((p_i2[1] - (item2[1] + 6.)).abs() < 1.);
    let fig0 = rect(live, "figure-num-0");
    let p_fig = rect(live, "pin-ok-fig");
    assert!((p_fig[0] - (fig0[0] + fig0[2] - 30.)).abs() < 1.);

    // Reversed range pin falls back to corner instead of a bogus position.
    let body = rect(live, "art-body-txt");
    let p_rev = rect(live, "pin-bad6");
    assert!((p_rev[0] - (body[0] + body[2] - 30.)).abs() < 1.);

    // Clicking lines without a number or with null/empty/0/string sends exact old spot + label.
    for (row_key, label, spot) in [
        (
            "code-code-1",
            "x.ts:undefined",
            r#"{"kind":"line","file":"a/x.ts"}"#,
        ),
        (
            "code-code-2",
            "x.ts:undefined (removed)",
            r#"{"kind":"line","file":"a/x.ts","removed":true}"#,
        ),
        (
            "code-code-3",
            "x.ts:null",
            r#"{"kind":"line","file":"a/x.ts","line":null}"#,
        ),
        (
            "code-code-4",
            "x.ts:",
            r#"{"kind":"line","file":"a/x.ts","line":""}"#,
        ),
        (
            "code-code-5",
            "x.ts:0",
            r#"{"kind":"line","file":"a/x.ts","line":0}"#,
        ),
        (
            "code-code-6",
            "x.ts:12",
            r#"{"kind":"line","file":"a/x.ts","line":"12"}"#,
        ),
        (
            "code-code-8",
            "x.ts:0",
            r#"{"kind":"line","file":"b/x.ts","line":0}"#,
        ),
    ] {
        press(live, row_key);
        typing(live);
        live.rt.paste("Check");
        live.answer("send_message", "{}");
        let before = sends(live).len();
        key(live, Key::Enter);
        until(live, |live| sends(live).len() > before);
        let (body, _) = replied(live);
        assert_eq!(
            body,
            crate::local::sorted(&format!(
                r#"{{"threadId":"t","text":"Check","anchor":{{"id":"ID","part":"code","label":"{label}","review":"r1","spot":{spot}}}}}"#
            ))
        );
    }
}

#[test]
fn plain_click_keyboard_selection_cross_part_drag_and_link_click() {
    let text2 = r#"[{"id":"t1","kind":"text","label":"Email","title":"One","body":"Click [the docs](/knowledge/doc-1) or select alpha beta."},{"id":"t2","kind":"text","label":"Email","title":"Two","body":"Second gamma delta."}]"#;
    let mut page = open(
        &[review("r1", &format!(r#"{FINNS},"parts":{text2}"#))],
        "r1",
    );
    let live = &mut page.live;
    let [x1, y1, _, h1] = rect(live, "review-text-t1-t0");
    let [x2, y2, w2, h2] = rect(live, "review-text-t2-t0");

    live.rt.pointer_down(x2 + 1., y2 + h2 / 2.);
    live.rt.pointer_move(x2 + w2 / 2., y2 + h2 / 2.);
    live.rt.frame(0.02);
    live.rt.pointer_move(x2 + 1., y2 + h2 / 2.);
    live.rt.frame(0.04);
    live.rt.pointer_up(x2 + 1., y2 + h2 / 2.);
    live.poll();
    live.rt
        .update(|_, tx| tx.select_text("review-text-t2-t0", 0..6));
    live.poll();
    assert!(!has(live, "pop") && !has(live, "pin-draft"));

    // 1. Plain click without dragging points at nothing.
    live.rt.pointer_down(x2 + 10., y2 + h2 / 2.);
    live.rt.pointer_up(x2 + 10., y2 + h2 / 2.);
    live.poll();
    assert!(!has(live, "pop") && !has(live, "pin-draft"));

    // 2. Keyboard selection (Shift+Right) points at nothing.
    live.rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    live.poll();
    assert!(!has(live, "pop") && !has(live, "pin-draft"));

    // 3. Dragging across two text parts points at nothing.
    live.rt.pointer_down(x1 + 5., y1 + h1 / 2.);
    live.rt.pointer_move(x2 + w2 / 2., y2 + h2 / 2.);
    live.rt.frame(1.);
    live.rt.pointer_up(x2 + w2 / 2., y2 + h2 / 2.);
    live.poll();
    assert!(!has(live, "pop") && !has(live, "pin-draft"));

    // 4. Following a link inside a text part still navigates and points at nothing.
    live.rt.pointer_down(x1 + 65., y1 + h1 / 2.);
    live.rt.pointer_up(x1 + 65., y1 + h1 / 2.);
    live.poll();
    assert!(live.rt.state.navigation.review.is_none());
    assert!(!has(live, "pop"));
}

#[test]
fn pin_grows_only_under_pointer_not_keyboard_focus() {
    let flag = r#"{"id":"a","part":"items","label":"Sam","says":"Added.","spot":{"kind":"item","item":"s"}}"#;
    let (_, mut page) = pointed(flag, &[]);
    let live = &mut page.live;
    live.rt.pointer_move(1., 1.);
    // Reach the pin with Tab so keyboard focus (`:focus-visible`) is active.
    tab_to(live, "item-items-1");
    key(live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("pin-a"));
    live.rt.frame(1.);
    let pin_el = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("pin-a"))
        .expect("pin-a");
    assert!(pin_el.focus_visible, "Tab focus must be focus-visible");
    assert!(
        (pin_el.scale - 1.0).abs() < 0.01,
        "focused pin must not grow: {}",
        pin_el.scale
    );
    let face_scale = |live: &mut Live| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/pin-a/#0"))
            .expect("pin face")
            .scale
    };
    let focused_scale = face_scale(live);
    assert!(
        (focused_scale - 1.0).abs() < 0.01,
        "focused pin face must not grow: {focused_scale}"
    );
    let [px, py, pw, ph] = rect(live, "pin-a");
    live.rt.pointer_move(px + pw / 2., py + ph / 2.);
    live.rt.frame(1.);
    let hovered_scale = face_scale(live);
    assert!(
        (hovered_scale - 1.12).abs() < 0.02,
        "hovered pin must grow to 1.12x: {hovered_scale}"
    );
}

#[test]
fn paired_backslashes_stay_visible_before_a_line_break() {
    for i in 1..=4 {
        let bs = doc::parse(&soft_breaks(&format!("one{}\ntwo", "\\".repeat(i))));
        assert_eq!(bs[0].text(), format!("one{}\ntwo", "\\".repeat(i / 2)));
    }
}

#[test]
fn questions_follow_names_answers_and_approval_across_theme_changes() {
    let anchor = on("m1", "items", "Sam", "");
    let (mut rows, mut page) = pointed(
        r#"{"id":"flag","part":"items","label":"Sam","says":"Check."}"#,
        &[comment("x", "m", &anchor, "Why?")],
    );
    let live = &mut page.live;
    says(live, &["Maya asked · on Sam"]);
    live.answer("search_users", &USERS.replace("Maya", "Tara"));
    live.rt.update(|s, _| s.changed("users"));
    says(live, &["Tara asked · on Sam"]);
    live.rt.set_system_dark(true);
    live.rt.frame(1.);
    rows.push(comment("y", "b", &anchor, "Fixed."));
    now(live, &rows);
    says(live, &["Answered", "Fixed."]);
    live.rt.set_system_dark(false);
    live.rt.frame(1.);
    rows.push(verdict("r1", "u", "approve", "Ok"));
    now(live, &rows);
    says(live, &["Settled", "Answered"]);
}

#[test]
fn leaving_more_space_remounts_the_open_pin_input() {
    let (_, mut page) = pointed("", &[]);
    let live = &mut page.live;
    press(live, "review-wide-code");
    press(live, "code-code-1");
    typing(live);
    live.rt.paste("Unsaved");
    live.poll();
    assert_eq!(value(live, "Comment"), "Unsaved");
    click(live, "review-done");
    says(live, &["Send"]);
    assert_eq!(value(live, "Comment"), "");
    typing(live);
}

#[test]
fn a_failed_refresh_unmounts_the_inputs_but_keeps_the_pin() {
    let (rows, mut page) = pointed("", &[]);
    let live = &mut page.live;
    type_in(live, "message-draft", "Overall");
    press(live, "item-items-0");
    typing(live);
    live.rt.paste("Unsaved");
    live.refuse("open_thread", "Try later");
    live.rt.update(|s, _| s.changed("thread:t"));
    says(live, &["This review did not load."]);
    live.answer("open_thread", &thread(&rows));
    click(live, "review-failed-retry");
    says(live, &["Send", "Anything overall?"]);
    assert_eq!(value(live, "Comment"), "");
    assert_eq!(live.rt.state.composer.draft_text(), "");
    typing(live);
}
