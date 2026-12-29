//! Formatted text, messages, cards, the loop and made things: the old app's tests
//! (rich-text.test.ts, loop.test.ts, msg-run-link.test.tsx, app-page.test.ts) with their
//! scenarios, and what the old markup gives a keyboard and a screen reader.
//! `content_fixture.json` holds what the old `parseRich` and `stripIds` answered under node.

use super::content::{self, Block, Inline, Msg, Place};
use super::marks::Face;
use super::{Look, apply, controls};
use crate::local::json;
use rune::a11y::{Role, Toggled};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, Tx, col};
use serde_json::Value;
use std::time::Instant;

fn text(s: &str) -> Inline {
    Inline::Text(s.to_owned())
}

#[test]
fn bold_italic_code_and_a_link_inside_a_line() {
    let found = content::parse_rich(
        "Went with **Your first bill**, *for now*, see `proration.ts` and [the page](https://x.co/p)",
        &[],
    );
    assert_eq!(
        found,
        [Block::Para(vec![
            text("Went with "),
            Inline::Bold(vec![text("Your first bill")]),
            text(", "),
            Inline::Italic(vec![text("for now")]),
            text(", see "),
            Inline::Code("proration.ts".into()),
            text(" and "),
            Inline::Link {
                text: "the page".into(),
                href: "https://x.co/p".into()
            },
        ])]
    );
}

#[test]
fn a_link_to_a_page_inside_the_app() {
    let found = content::parse_rich(
        "Sign in under [Agent programs](/people/me), then retry",
        &[],
    );
    assert_eq!(
        found,
        [Block::Para(vec![
            text("Sign in under "),
            Inline::Link {
                text: "Agent programs".into(),
                href: "/people/me".into()
            },
            text(", then retry"),
        ])]
    );
}

#[test]
fn only_a_mention_the_server_resolved_is_one_the_longest_name_winning() {
    let found = content::parse_rich(
        "@Maya Chen and @Maya, not @nobody or me@maya.co",
        &["@Maya", "@Maya Chen"],
    );
    assert_eq!(
        found,
        [Block::Para(vec![
            Inline::Mention("@Maya Chen".into()),
            text(" and "),
            Inline::Mention("@Maya".into()),
            text(", not @nobody or me@maya.co"),
        ])]
    );
}

#[test]
fn dash_lines_make_one_list_angle_lines_a_quote_blank_lines_nothing() {
    let found = content::parse_rich("Two things:\n\n- one\n- two\n> said so", &[]);
    assert_eq!(
        found,
        [
            Block::Para(vec![text("Two things:")]),
            Block::List(vec![vec![text("one")], vec![text("two")]]),
            Block::Quote(vec![text("said so")]),
        ]
    );
}

#[test]
fn addresses_that_leave_the_app_are_not_in_app_links() {
    for href in [
        r"/\evil.com",
        "//evil.com",
        "/%5Cevil.com",
        r"/a\b",
        "javascript:alert(1)",
    ] {
        let found = content::parse_rich(&format!("[x]({href})"), &[]);
        let [Block::Para(of)] = &found[..] else {
            panic!("{found:?}");
        };
        assert!(
            !of.iter().any(|i| matches!(i, Inline::Link { .. })),
            "{href}"
        );
    }
}

fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!("content_fixture.json")).unwrap()
}

/// A block as the old function's JSON has it.
fn as_old(block: &Block) -> serde_json::Value {
    use serde_json::json;
    fn pieces(of: &[Inline]) -> serde_json::Value {
        of.iter()
            .map(|piece| match piece {
                Inline::Text(t) => json!({"kind": "text", "text": t}),
                Inline::Bold(c) => json!({"kind": "bold", "children": pieces(c)}),
                Inline::Italic(c) => json!({"kind": "italic", "children": pieces(c)}),
                Inline::Code(t) => json!({"kind": "code", "text": t}),
                Inline::Mention(t) => json!({"kind": "mention", "text": t}),
                Inline::Link { text, href } => {
                    json!({"kind": "link", "text": text, "href": href})
                }
            })
            .collect()
    }
    match block {
        Block::Para(of) => json!({"kind": "para", "inline": pieces(of)}),
        Block::Quote(of) => json!({"kind": "quote", "inline": pieces(of)}),
        Block::List(items) => {
            json!({"kind": "list", "items": items.iter().map(|i| pieces(i)).collect::<Vec<_>>()})
        }
    }
}

#[test]
fn awkward_texts_read_as_the_old_parser_read_them() {
    let fixture = fixture();
    let mentions: Vec<&str> = fixture["mentions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let cases = fixture["rich"].as_array().unwrap();
    assert!(cases.len() >= 150);
    for case in cases {
        let typed = case[0].as_str().unwrap();
        let found: serde_json::Value = content::parse_rich(typed, &mentions)
            .iter()
            .map(as_old)
            .collect();
        assert_eq!(found, case[1], "{typed:?}");
    }
}

#[test]
fn ids_are_stripped_as_the_old_pattern_stripped_them() {
    let fixture = fixture();
    let cases = fixture["ids"].as_array().unwrap();
    assert!(cases.len() >= 50);
    for case in cases {
        let typed = case[0].as_str().unwrap();
        assert_eq!(content::strip_ids(typed), case[1], "{typed:?}");
    }
}

#[test]
fn very_long_and_deeply_marked_text_stays_fast() {
    let long = [
        "word ".repeat(40_000),
        "[".repeat(100_000),
        "`".repeat(100_000),
        "*a ".repeat(40_000),
        "**a".repeat(40_000),
        format!("{}x{}", "*".repeat(50_000), "*".repeat(50_000)),
        format!("{}a](http://{}", "[".repeat(50_000), "a".repeat(50_000)),
        " ".repeat(100_000) + "x",
        "39faec7d… ".repeat(10_000),
        "a-".repeat(50_000),
    ];
    let start = Instant::now();
    for text in &long {
        content::parse_rich(text, &["@Maya"]);
        content::strip_ids(text);
    }
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

fn row(row: &str) -> Value {
    json(row).unwrap()
}

#[test]
fn done_when_evidence_is_shown_without_ids() {
    for (label, how, expected) in [
        (
            "a full UUID",
            "Created doc 39faec7d-0251-4f7a-b1c2-9876543210ab and linked it",
            "Created doc and linked it",
        ),
        (
            "two UUID groups",
            "Created doc 39faec7d-0251-... (team Acme)",
            "Created doc (team Acme)",
        ),
        ("one UUID group", "Review card d08244c7-...", "Review card"),
        (
            "a partial group and Unicode ellipsis",
            "Review card D08244C7-025… is ready.",
            "Review card is ready.",
        ),
        (
            "multiple IDs and punctuation",
            "Linked doc (39faec7d-0251-...) to review D08244C7-....",
            "Linked doc to review.",
        ),
        ("only an ID", "  39faec7d-0251-4f7a-b1c2-9876543210ab  ", ""),
        (
            "a longer token",
            "Build x39faec7d-0251-4f7a-b1c2-9876543210ab is green.",
            "Build x39faec7d-0251-4f7a-b1c2-9876543210ab is green.",
        ),
        (
            "ordinary evidence",
            "The tests pass.  CI is green.",
            "The tests pass.  CI is green.",
        ),
    ] {
        let line = row(&format!(
            r#"{{"id":"id-1","what":"It passes","by":"check","state":"open","how":"{how}"}}"#
        ));
        assert_eq!(content::to_close(&line).how, expected, "{label}");
    }
    let missing = row(r#"{"what":"It passes","by":"check","state":"open","how":null}"#);
    assert_eq!(content::to_close(&missing).how, "");
}

#[test]
fn an_apps_card_reads_its_page_without_running_it() {
    for (page, title, line) in [
        (
            r#"<head><meta name="description" content="Seats and plan to a monthly price"></head>"#,
            "An app",
            Some("Seats and plan to a monthly price"),
        ),
        (
            "<meta content='Days left in a trial' name='description'>",
            "An app",
            Some("Days left in a trial"),
        ),
        // The title is not said twice.
        ("<title>Trial calculator</title>", "Trial calculator", None),
        (
            r#"<title>Calc</title><meta name="description" content="Prices &amp; seats">"#,
            "Calc",
            Some("Prices & seats"),
        ),
        ("<title>Trial &amp; price</title>", "Trial & price", None),
        ("<title>  </title>", "An app", None),
        ("<p>hi</p>", "An app", None),
    ] {
        let mut expected = vec![title.to_owned(), "App".into()];
        expected.extend(line.map(str::to_owned));
        expected.push("Open beside →".into());
        assert_eq!(words(content::app_card("made", page, true)), expected);
    }
}

#[test]
fn a_document_card_shows_its_first_line() {
    assert_eq!(
        words(content::made_card(
            "made",
            "Launch note",
            false,
            "\n\n## The plan \nMore."
        )),
        ["Launch note", "Document", "The plan", "Open →"]
    );
    assert_eq!(
        words(content::made_card("made", "Empty", false, " \n###")),
        ["Empty", "Document", "Open →"]
    );
    assert_eq!(content::first_line("  # x"), Some("# x".into()));
}

/// Draws one element and returns the words in it.
fn words(el: El) -> Vec<String> {
    fn view(
        one: &std::cell::RefCell<Option<El>>,
        _: &mut Cx<std::cell::RefCell<Option<El>>>,
    ) -> El {
        one.borrow_mut().take().unwrap_or_else(col)
    }
    let mut rt = Runtime::new(Some(el).into(), view, (600., 800.), Env::new(false, 2.));
    rt.frame(0.);
    rt.elements().into_iter().filter_map(|e| e.text).collect()
}

#[derive(Default)]
struct S {
    pressed: Vec<String>,
    opens: bool,
}

fn say<'a>(words: &'a str) -> impl Fn(&mut S, &mut Tx) + Clone + 'static {
    let words = words.to_owned();
    move |s: &mut S, _: &mut Tx| s.pressed.push(words.clone())
}

fn view(s: &S, cx: &mut Cx<S>) -> El {
    let t = apply(Look::Light, false, false);
    controls::defaults(cx, t);
    let follow = |s: &mut S, href: &str, _: &mut Tx| s.pressed.push(href.to_owned());
    let said = content::rich_text(
        "said",
        "See [the page](/people/me) and [it](https://x.co)\n- one\n> two",
        &[],
        t.t_lead,
        t.ink_2,
        follow,
    );
    let message = Msg {
        face: Face::Claude,
        who: "CC",
        name: "Claude for Finn",
        about: "review",
        at: "12:00",
    };
    let items = [
        content::to_reason(&row(
            r#"{"kind":"decision","what":"Which plan","state":"waiting","why":null}"#,
        )),
        content::to_reason(&row(
            r#"{"kind":"decision","what":"Monthly","state":"made","why":"Ada, in chat"}"#,
        )),
        content::to_reason(&row(
            r#"{"kind":"assumption","what":"Trials are 14 days","state":"held","why":"checked"}"#,
        )),
        content::to_reason(&row(
            r#"{"kind":"assumption","what":"Nobody pays yearly","state":"broke","why":"one does"}"#,
        )),
        content::to_reason(&row(
            r#"{"kind":"assumption","what":"Cards only","state":"open","why":"ask"}"#,
        )),
    ];
    let closes = [
        ("check", "met"),
        ("check", "failed"),
        ("review", "open"),
        ("check", "open"),
    ]
    .map(|(by, state)| {
        content::to_close(&row(&format!(
            r#"{{"what":"{by} {state}","by":"{by}","state":"{state}","how":"h"}}"#
        )))
    });
    col()
        .w_full()
        .selection_group(true)
        .child(content::msg(
            "m",
            message,
            s.opens.then(|| say("who")),
            [content::prose(said)],
        ))
        .child(content::card([content::card_opts([
            content::opt("opt-a", "Monthly", false, false, None).on_press(say("a")),
            content::opt("opt-b", "Yearly", true, true, Some("you")).on_press(say("b")),
        ])]))
        .child(content::reasons(Place::Task, &items))
        .child(content::closes(Place::Review, "How this closes", &closes))
        .child(content::app_card("app", "<title>Calc</title>", true).on_press(say("app")))
        .child(content::app_pane(
            "",
            [],
            content::app_pane_none("This message is not an app."),
        ))
}

fn run(opens: bool) -> Runtime<S> {
    let state = S {
        opens,
        ..S::default()
    };
    let mut rt = Runtime::new(state, view, (900., 2000.), Env::new(false, 2.));
    rt.frame(0.);
    rt.frame(0.5);
    rt
}

fn hit(rt: &mut Runtime<S>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    let t = rt.t + 0.5;
    rt.frame(t);
}

#[test]
fn return_and_space_press_options_cards_and_links_but_not_a_closed_option() {
    let mut rt = run(false);
    // Every Tab stop in turn, each pressed both ways.
    let mut stops = Vec::new();
    for _ in 0..4 {
        hit(&mut rt, Key::Tab);
        let before = rt.state.pressed.len();
        hit(&mut rt, Key::Enter);
        hit(&mut rt, Key::Text(" ".into()));
        stops.push(rt.state.pressed[before..].to_vec());
    }
    assert_eq!(
        stops,
        [
            ["/people/me", "/people/me"],
            ["https://x.co", "https://x.co"],
            ["a", "a"],
            ["app", "app"],
        ]
    );
}

#[test]
fn a_closed_option_takes_no_press_and_says_which_was_chosen() {
    let mut rt = run(false);
    for key in ["opt-a", "opt-b"] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        let t = rt.t + 0.5;
        rt.frame(t);
    }
    assert_eq!(rt.state.pressed, ["a"]);
    let tree = rt.accessibility_tree();
    let node = |key: &str| {
        &tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(key))
            .unwrap()
            .1
    };
    assert_eq!(node("opt-a").role(), Role::Button);
    assert_eq!(node("opt-a").toggled(), Some(Toggled::False));
    assert!(!node("opt-a").is_disabled());
    assert_eq!(node("opt-b").toggled(), Some(Toggled::True));
    assert!(node("opt-b").is_disabled());
    assert_eq!(node("opt-b").label(), Some("Yearly chosen by you"));
}

#[test]
fn a_sender_has_two_controls_with_a_page_and_none_without() {
    for (opens, labels) in [
        (true, vec!["Open Claude for Finn", "Claude for Finn"]),
        (false, vec![]),
    ] {
        let mut rt = run(opens);
        let tree = rt.accessibility_tree();
        let article = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Article)
            .expect("the message is an article");
        assert_eq!(article.1.author_id(), Some("m"));
        let found: Vec<&str> = tree
            .nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == Role::Button
                    && n.author_id()
                        .is_some_and(|k| ["m-avatar", "m-name"].contains(&k))
            })
            .filter_map(|(_, n)| n.label())
            .collect();
        assert_eq!(found, labels);
        if opens {
            // The avatar is a press away but no Tab stop: the name is the first.
            hit(&mut rt, Key::Tab);
            hit(&mut rt, Key::Enter);
            assert_eq!(rt.state.pressed, ["who"]);
            for key in ["m-avatar", "m-name"] {
                let found = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.path.ends_with(key))
                    .unwrap();
                let [x, y, w, h] = found.rect;
                rt.pointer_down(x + w / 2., y + h / 2.);
                rt.pointer_up(x + w / 2., y + h / 2.);
                let t = rt.t + 0.5;
                rt.frame(t);
            }
            assert_eq!(rt.state.pressed, ["who"; 3]);
        }
    }
}

#[test]
fn the_pane_and_the_loop_say_what_the_old_markup_says() {
    let rt = run(false);
    let shown: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    for words in [
        "Decisions and assumptions",
        "1 held · 1 not checked yet · 1 did not hold",
        "Decision · waits for an answer ·",
        "Decision · Ada, in chat",
        "Assumption · held · checked",
        "Assumption · did not hold · one does",
        "Assumption · not checked yet · ask",
        "How this closes",
        "3 check themselves · 1 needs a review",
        "Checks itself · h",
        "A person reviews · h",
        "This message is not an app.",
        "✓",
        "✗",
        "○",
        "◆",
    ] {
        assert!(shown.iter().any(|s| s == words), "{words}: {shown:?}");
    }
    let tree = rt.accessibility_tree();
    let pane = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Complementary)
        .expect("the pane is an aside");
    assert_eq!(pane.1.label(), Some("App"));
}

#[test]
fn a_selection_runs_across_the_blocks_and_copies_their_words() {
    let mut rt = run(false);
    let block = |rt: &Runtime<S>, words: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(words))
            .unwrap()
            .rect
    };
    let first = block(&rt, "See the page and it");
    let last = block(&rt, "two");
    rt.pointer_down(first[0] + 0.5, first[1] + first[3] / 2.);
    rt.pointer_move(last[0] + last[2] - 0.5, last[1] + last[3] / 2.);
    rt.pointer_up(last[0] + last[2] - 0.5, last[1] + last[3] / 2.);
    rt.frame(1.);
    let copied = rt.selected_text().unwrap_or_default();
    assert_eq!(copied, "See the page and it\n\none\ntwo");
}

#[test]
fn white_space_collapses_and_marks_keep_their_place() {
    let el = content::rich_text(
        "t",
        "  **a**   b\t`c  d`  ",
        &[],
        super::Theme::light().t_body,
        super::Theme::light().ink,
        |_: &mut (), _: &str, _: &mut Tx| {},
    );
    assert_eq!(words(col().children(el)), ["a b c d"]);
    // NBSP is not collapsed, matching CSS white-space: normal / nowrap.
    let nbsp = content::rich_text(
        "n",
        "a\u{a0}\u{a0}b",
        &[],
        super::Theme::light().t_body,
        super::Theme::light().ink,
        |_: &mut (), _: &str, _: &mut Tx| {},
    );
    assert_eq!(words(col().children(nbsp)), ["a\u{a0}\u{a0}b"]);
    assert_eq!(
        words(content::review_first("  a   b\u{a0}\u{a0}c  ")),
        ["a b\u{a0}\u{a0}c"]
    );
    // A trailing-space-only link or code span collapses away without leaving an empty Link stop.
    let view = |_: &(), cx: &mut Cx<()>| {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        col()
            .children(content::rich_text(
                "t1",
                "a[ ](https://x.co)",
                &[],
                t.t_body,
                t.ink,
                |_: &mut (), _: &str, _: &mut Tx| {},
            ))
            .children(content::rich_text(
                "t2",
                "b` `",
                &[],
                t.t_body,
                t.ink,
                |_: &mut (), _: &str, _: &mut Tx| {},
            ))
    };
    let mut rt = Runtime::new((), view, (400., 200.), Env::new(false, 2.));
    rt.frame(0.);
    assert!(
        rt.elements()
            .iter()
            .all(|e| e.key.as_deref() != Some("https://x.co"))
    );
}

#[test]
fn wrapped_links_hover_click_while_selected_focus_and_open_menu() {
    use rune::Cursor;
    #[derive(Default)]
    struct L {
        opened: Vec<String>,
    }
    let lview = |_: &L, cx: &mut Cx<L>| {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        let follow = |s: &mut L, href: &str, _: &mut Tx| s.opened.push(href.to_owned());
        col()
            .w(180.)
            .selection_group(true)
            .child(content::prose(content::rich_text(
                "w",
                "Start [a very long link that wraps onto two lines](https://x.co/wrap) end.",
                &[],
                t.t_lead,
                t.ink_2,
                follow,
            )))
            .child(content::card([
                content::card_question("Pick one?"),
                content::card_opts([content::opt("o1", "Monthly", false, false, None)]),
            ]))
    };
    let mut rt = Runtime::new(L::default(), lview, (220., 400.), Env::new(false, 2.));
    rt.set_srgb_blend(false);
    rt.frame(0.);

    // Wrapped link spans two lines.
    let link_el = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("https://x.co/wrap"))
        .expect("wrapped link");
    assert!(link_el.rect[3] > 40., "two lines: {:?}", link_el.rect);

    // Hover sets pointer cursor.
    let (lx, ly) = rt.find("https://x.co/wrap").unwrap();
    rt.pointer_move(lx, ly);
    rt.frame(0.1);
    assert_eq!(rt.cursor(), Cursor::Pointer);

    // Selection runs across rich text and card question, then clicking a link opens it.
    let first = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("w-0"))
        .unwrap()
        .rect;
    let last = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Pick one?"))
        .unwrap()
        .rect;
    rt.pointer_down(first[0] + 1., first[1] + 5.);
    rt.pointer_move(last[0] + last[2] - 1., last[1] + last[3] / 2.);
    rt.pointer_up(last[0] + last[2] - 1., last[1] + last[3] / 2.);
    rt.frame(0.2);
    assert_eq!(
        rt.selected_text().as_deref(),
        Some("Start a very long link that wraps onto two lines end.\n\nPick one?")
    );
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(0.3);
    assert_eq!(rt.state.opened, ["https://x.co/wrap"]);
    assert!(rt.selected_text().is_none());

    // Move pointer away, then Tab focuses the wrapped link and paints underline + focus ring on both lines; Enter opens it.
    rt.pointer_move(210., 390.);
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    rt.frame(0.4);
    let accent = super::Theme::light().accent.premul(1.0);
    let is_accent = |c: [f32; 4]| c.iter().zip(accent).all(|(a, b)| (a - b).abs() < 0.02);
    let underlines = rt
        .instances
        .iter()
        .filter(|i| is_accent(i.fill) && i.rect[3] <= 4.0 && i.rect[2] > 10.0)
        .count();
    let rings = rt
        .instances
        .iter()
        .filter(|i| is_accent(i.border) && i.rect[3] > 10.0)
        .count();
    assert!(underlines >= 2, "underline on every line: {underlines}");
    assert!(rings >= 2, "focus ring on every line: {rings}");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.5);
    assert_eq!(rt.state.opened, ["https://x.co/wrap", "https://x.co/wrap"]);

    // Right-click opens Rune's link context menu.
    rt.secondary_down(lx, ly);
    rt.secondary_up(lx, ly);
    rt.frame(0.6);
    assert!(rt.popup_menu().is_some());
}

#[test]
fn screen_reader_tree_matches_the_old_markup() {
    let rt = run(true);
    let tree = rt.accessibility_tree();
    let has = |role: Role, label: Option<&str>| {
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == role && (label.is_none() || n.label() == label))
    };
    assert!(has(Role::Article, None));
    assert!(has(Role::List, None));
    assert!(has(Role::ListItem, None));
    assert!(has(Role::Paragraph, Some("See the page and it")));
    assert!(has(Role::Paragraph, Some("two")));
    assert!(has(Role::Link, Some("the page")));
    assert!(has(Role::Link, Some("it")));
    assert!(has(Role::Complementary, Some("App")));
    assert!(has(Role::Button, Some("Calc App Open beside →")));
    // Headings are h3 (AccessKit 0-based level 2).
    let headings: Vec<Option<usize>> = tree
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Heading)
        .map(|(_, n)| n.level())
        .collect();
    assert_eq!(headings, [Some(2), Some(2), Some(2)]);
    // The clickable avatar hides its initials from screen readers, and loop marks are hidden.
    assert!(tree.nodes.iter().all(|(_, n)| n.value() != Some("CC")));
    for mark in ["✓", "✗", "○", "◆"] {
        assert!(tree.nodes.iter().all(|(_, n)| n.value() != Some(mark)));
    }
}

#[test]
fn a_thousand_virtualized_memoized_messages_stay_fast_on_redraw() {
    struct Conv {
        msgs: Vec<String>,
        tick: usize,
    }
    let long_msg = "Went with **Your first bill**, *for now*, see `proration.ts` and [the page](https://x.co/p). @Maya Chen.\n- one\n- two\n> quoted\n".repeat(4);
    let msgs: Vec<String> = (0..1000)
        .map(|i| format!("Message #{i}: {long_msg}"))
        .collect();
    let cview = |s: &Conv, cx: &mut Cx<Conv>| {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        let follow = |_: &mut Conv, _: &str, _: &mut Tx| {};
        col()
            .w(700.)
            .h(800.)
            .scroll(rune::ScrollSpec::default())
            .child(
                col()
                    .w_full()
                    .gap(12.)
                    .growth(rune::GrowthSpec::default())
                    .virtual_rows(
                        s.msgs.len(),
                        180.,
                        |_, i| format!("m-{i}").into(),
                        move |s: &Conv, i| {
                            let key = format!("b-{i}");
                            let m = &s.msgs[i];
                            rune::memo(key.clone(), m.as_str(), || {
                                content::prose(content::rich_text(
                                    &key,
                                    m,
                                    &["@Maya Chen"],
                                    t.t_lead,
                                    t.ink_2,
                                    follow,
                                ))
                                .key(key)
                            })
                        },
                    ),
            )
    };
    let mut rt = Runtime::new(
        Conv { msgs, tick: 0 },
        cview,
        (700., 800.),
        Env::new(false, 2.),
    );
    rt.frame(0.);
    rt.update(|s, _| s.tick += 1);
    let start = Instant::now();
    rt.frame(0.016);
    let redraw = start.elapsed();
    assert!(
        redraw.as_millis() < 50,
        "virtualized memoized redraw took {redraw:?}"
    );
}

/// app.css `.review-head`: everything in it may shrink, the chip's words too, down to their longest.
#[test]
fn a_narrow_review_head_wraps_its_chip_inside_the_card() {
    let view = |_: &(), cx: &mut Cx<()>| {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        col().child(col().w(224.).child(content::review_head(
            super::marks::chip(super::marks::Chip::Quiet, "Review"),
            "Trial-end explainer",
            [super::marks::chip(super::marks::Chip::Flag, "Needs review")],
        )))
    };
    let mut rt = Runtime::new((), view, (400., 200.), Env::new(false, 2.));
    rt.frame(0.);
    let found = rt.elements();
    let chip = found
        .iter()
        .find(|e| e.text.as_deref() == Some("Needs review"))
        .expect("the chip's words");
    let [x, _, w, h] = chip.rect;
    assert!(x + w <= 224. - 16., "{:?}", chip.rect);
    assert!(h > 20., "two lines: {:?}", chip.rect);
}
