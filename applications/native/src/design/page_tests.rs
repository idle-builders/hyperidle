//! The page frame, the info box, the format bar and the message box behave as in the old app.

use super::compose::{self, CHAT_FORMATS, DOC_FORMATS, Edit, MessageBox, add_format};
use super::controls::{self, Kind, Size};
use super::icons::Format;
use super::marks::{self, AvatarSize, Face};
use super::{Look, apply, content, page, theme};
use rune::a11y::{AriaCurrent, Role, Toggled};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit, Tx, WheelEvent, col, el};

#[derive(Default)]
struct S {
    text: TextEdit,
    main: f32,
    side: f32,
    pressed: Vec<&'static str>,
}

fn run(state: S, size: (f32, f32), view: fn(&S, &mut Cx<S>) -> El) -> Runtime<S> {
    let mut rt = Runtime::new(state, view, size, Env::new(false, 2.));
    frames(&mut rt);
    rt
}

fn frames(rt: &mut Runtime<S>) {
    for i in 0..4 {
        rt.frame(rt.t + 0.3 * f64::from(i + 1));
    }
}

fn rect(rt: &Runtime<S>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("no {key}"))
        .rect
}

fn base(cx: &mut Cx<S>) -> El {
    let t = apply(Look::Light, false, false);
    controls::defaults(cx, t);
    let (w, h) = cx.window_size();
    col().size(w, h)
}

fn hit(rt: &mut Runtime<S>, key: Key, mods: Mods) {
    rt.key(KeyEvent {
        key: key.clone(),
        mods,
    });
    rt.key_up(KeyEvent { key, mods });
    frames(rt);
}

fn focused(rt: &Runtime<S>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

fn page_view(s: &S, cx: &mut Cx<S>) -> El {
    // What the workflow rows will ask.
    let marker = page::pane_at_most(cx, page::NARROW_AT).then(|| el().key("narrow").h(1.));
    let main = page::column([el().key("main").h(s.main).w_full()]);
    let side = page::tbox("About this task", [el().key("side").h(s.side)]);
    base(cx).child(page::detail(
        Some(page::detail_head([page::doc_state("Open")]).key("head")),
        [page::page(main, side)].into_iter().chain(marker),
    ))
}

#[test]
fn the_box_goes_under_the_column_when_the_page_is_760_wide_or_narrower() {
    for (window, beside) in [(900., true), (817., true), (816., false), (500., false)] {
        let rt = run(
            S {
                main: 100.,
                side: 60.,
                ..S::default()
            },
            (window, 600.),
            page_view,
        );
        let (main, side) = (rect(&rt, "tk-main"), rect(&rt, "tbox"));
        // The part that scrolls pads 28 on each side, as the old container did.
        if beside {
            assert_eq!(side[0], window - 28. - 272., "{window}");
            assert_eq!(side[2], 272.);
            assert_eq!(side[1], main[1]);
            assert!(
                (main[2] - (window - 56. - 28. - 272.)).abs() < 0.01,
                "{window}"
            );
        } else {
            assert_eq!([side[0], side[2]], [28., window - 56.], "{window}");
            assert!((side[1] - (main[1] + main[3] + 28.)).abs() < 0.01);
        }
    }
}

#[test]
fn a_very_wide_page_stops_at_1120_in_the_middle() {
    let rt = run(
        S {
            main: 100.,
            side: 60.,
            ..S::default()
        },
        (1600., 600.),
        page_view,
    );
    assert_eq!(rect(&rt, "tk-page")[..1], [(1600. - 1120.) / 2.]);
    assert_eq!(rect(&rt, "tk-page")[2], 1120.);
}

#[test]
fn the_pane_is_narrow_at_480_inside_its_padding() {
    for (window, narrow) in [(536., true), (537., false)] {
        let rt = run(S::default(), (window, 600.), page_view);
        let shown = rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("narrow"));
        assert_eq!(shown, narrow, "{window}");
    }
}

/// Where the box is after scrolling the page `by`.
fn scrolled(rt: &mut Runtime<S>, by: f32) -> f32 {
    rt.wheel_event(WheelEvent::new(0., -by).at(100., 300.));
    for _ in 0..90 {
        rt.frame(rt.t + 1. / 60.);
    }
    rect(rt, "tbox")[1]
}

#[test]
fn the_box_does_not_stick_in_one_column_and_survives_resizing() {
    // One-column layout (window 700 -> pane 644 <= 760): tbox sits below main and never sticks,
    // matching CSS grid 1-column where tbox's containing block is its own row.
    for side in [200., 900.] {
        let mut rt = run(
            S {
                main: 800.,
                side,
                ..S::default()
            },
            (700., 500.),
            page_view,
        );
        let start = rect(&rt, "tbox")[1];
        let main = rect(&rt, "tk-main");
        assert!((start - (main[1] + main[3] + 28.)).abs() < 0.01, "{side}");
        let after = scrolled(&mut rt, 900.);
        let main_after = rect(&rt, "tk-main");
        // tbox stays glued directly below main (28pt gap) and scrolls past top+28 when tall.
        assert!(
            (after - (main_after[1] + main_after[3] + 28.)).abs() < 0.01,
            "{side}: after={after}, main_after={main_after:?}"
        );
    }

    // Resizing from 2-col (stuck) -> 1-col (under main) -> 2-col (stuck again).
    let mut rt = run(
        S {
            main: 2000.,
            side: 200.,
            ..S::default()
        },
        (1000., 500.),
        page_view,
    );
    let top = rect(&rt, "detail-scroll")[1];
    assert_eq!(scrolled(&mut rt, 500.), top + 28.);
    rt.set_viewport((700., 500.), 2.);
    frames(&mut rt);
    let (main_1, side_1) = (rect(&rt, "tk-main"), rect(&rt, "tbox"));
    assert_eq!(side_1[0], 28.);
    assert!((side_1[1] - (main_1[1] + main_1[3] + 28.)).abs() < 0.01);
    rt.set_viewport((1000., 500.), 2.);
    frames(&mut rt);
    let side_2 = rect(&rt, "tbox");
    assert_eq!(side_2[0], 1000. - 28. - 272.);
    assert_eq!(side_2[1], top + 28.);
}

#[test]
fn narrow_pane_shrinks_info_box_wraps_links_and_sessions_and_handles_rtl_and_emoji() {
    fn narrow_view(_: &S, cx: &mut Cx<S>) -> El {
        let word = "Supercalifragilisticexpialidocious_unbroken_token";
        let main = page::column([
            page::page_title("مرحبا بالعالم 👋"),
            page::who_title(
                marks::avatar(Face::Person, "AL", AvatarSize::Title),
                "A Very Long Name For A Person",
            ),
            page::who(
                "who",
                marks::avatar(Face::Person, "AL", AvatarSize::Message),
                "Ada",
                Some("Design"),
                "2 things",
                false,
                false,
            ),
        ]);
        let side = page::tbox(
            "About",
            [
                page::tbox_facts([
                    page::fact_path("/very/long/path/without/any/spaces/at/all/end.txt"),
                    page::fact_with(
                        "Came from",
                        page::tbox_link(
                            "long-link",
                            "A very long thread title that definitely must wrap inside a narrow info box",
                        ),
                    ),
                ]),
                page::tbox_session("Claude", page::Run::Notes(word), None).key("sess"),
            ],
        );
        base(cx).child(page::detail(
            Some(page::detail_head([
                page::head_title("Supercalifragilisticexpialidocious"),
                page::head_meta("meta"),
            ])),
            [page::page(main, side)],
        ))
    }
    let rt = run(S::default(), (240., 600.), narrow_view);
    assert_eq!(rect(&rt, "tbox")[2], 184., "tbox shrinks below 272");
    assert!(
        rect(&rt, "long-link")[2] <= 152. && rect(&rt, "long-link")[3] > 30.,
        "long tbox_link wraps inside narrow tbox: {:?}",
        rect(&rt, "long-link")
    );
    assert!(
        rect(&rt, "sess")[3] > 40.,
        "unbroken session note wraps instead of overflowing: {:?}",
        rect(&rt, "sess")
    );
    assert_eq!(rect(&rt, "who")[2], 184.);
}

#[test]
fn container_breakpoint_uses_pane_width_not_window_width() {
    fn beside_view(_: &S, cx: &mut Cx<S>) -> El {
        let marker = page::pane_at_most(cx, page::NARROW_AT).then(|| el().key("narrow").h(1.));
        let main = page::column([el().key("main").h(100.).w_full()]);
        let side = page::tbox("About", [el().key("side").h(60.)]);
        let pane = page::detail(None, [page::page(main, side)].into_iter().chain(marker));
        // 1400pt window with a 584pt sidebar leaves an 816pt detail pane (760pt inside padding).
        base(cx).child(
            rune::row()
                .w_full()
                .h_full()
                .child(el().w(584.).h_full())
                .child(pane.grow(1.).min_w(0.)),
        )
    }
    let rt = run(S::default(), (1400., 600.), beside_view);
    let (main, side) = (rect(&rt, "tk-main"), rect(&rt, "tbox"));
    assert!(
        side[1] > main[1],
        "760pt pane stacks even in a 1400pt window"
    );
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("narrow")),
        "760pt pane is not <= 480pt"
    );
}

#[test]
fn the_box_stays_in_view_as_the_column_scrolls_also_when_taller_than_the_pane() {
    // What Chrome does with the old css: held 28 under the header, as far as the page goes.
    for side in [200., 900.] {
        let mut rt = run(
            S {
                main: 2000.,
                side,
                ..S::default()
            },
            (1000., 500.),
            page_view,
        );
        let top = rect(&rt, "detail-scroll")[1];
        let start = rect(&rt, "tbox")[1];
        assert_eq!(start, top + 28. + 20.);
        assert_eq!(scrolled(&mut rt, 10.), start - 10., "{side}");
        assert_eq!(scrolled(&mut rt, 500.), top + 28., "{side}");
        // At the end the page's last line pushes a box that does not fit up and out.
        let end = scrolled(&mut rt, 100_000.);
        let height = rect(&rt, "tbox")[3];
        let column_end = rect(&rt, "tk-main")[1] + rect(&rt, "tk-main")[3];
        assert_eq!(end, (top + 28.).min(column_end - height), "{side}");
        assert_eq!(rect(&rt, "head")[1], 0., "the header does not scroll");
    }
}

fn parts_view(s: &S, cx: &mut Cx<S>) -> El {
    let add = |s: &mut S, kind: Format, _: &mut Tx| s.pressed.push(compose::format_name(kind));
    let bar =
        |kinds: &[Format], floating| compose::format_bar(kinds, Some(Format::Bold), floating, add);
    let field =
        compose::message_field(&s.text, "field", "Reply", "Reply").on_edit(|s: &mut S| &mut s.text);
    let send = controls::btn(Kind::Accent, Size::Composer, "send", "Send");
    base(cx)
        .child(page::detail_head([
            page::head_title("A title"),
            page::head_meta("and more"),
        ]))
        .child(page::page_title("Page"))
        .child(page::section_head("Parts", "2 of 3"))
        .child(page::crumbs(
            "Where you are",
            [page::crumb("team", "Design"), page::crumb("owner", "You")],
            "Ada",
        ))
        .child(page::who(
            "who",
            marks::avatar(Face::Claude, "CL", AvatarSize::Message),
            "Ada",
            Some("Writes"),
            "free",
            false,
            false,
        ))
        .child(page::who(
            "who-off",
            marks::avatar(Face::Other, "XX", AvatarSize::Message),
            "Gone",
            None,
            "",
            false,
            true,
        ))
        .child(page::pair_go("pair", "Instructions", Some("A document")))
        .child(page::tbox_link("link", "Thread"))
        .child(compose::message_box(
            "field",
            MessageBox {
                field,
                bar: bar(&CHAT_FORMATS, false),
                record: Some(controls::record("record", "Record", false)),
                send,
                above: Vec::new(),
                problem: vec![compose::problem("It did not send.")],
            },
        ))
        .child(bar(&DOC_FORMATS, false).key("doc-bar"))
}

#[test]
fn the_parts_say_what_the_old_markup_said() {
    let rt = run(S::default(), (900., 900.), parts_view);
    let tree = rt.accessibility_tree();
    let all = |role: Role| {
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == role)
            .map(|(_, n)| {
                n.label()
                    .or_else(|| n.value())
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(all(Role::Navigation), ["Where you are"]);
    assert_eq!(all(Role::Toolbar), ["Add formatting", "Add formatting"]);
    for heading in ["A title", "Page", "Parts 2 of 3"] {
        assert!(all(Role::Heading).iter().any(|h| h == heading), "{heading}");
    }
    let node = |id: &str| {
        &tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(id))
            .unwrap_or_else(|| panic!("no {id}"))
            .1
    };
    assert_eq!(node("team").label(), Some("Design ›")); // the drawn mark is part of the name
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.aria_current() == Some(AriaCurrent::True))
    );
    assert_eq!(node("format-bold").toggled(), Some(Toggled::True));
    assert_eq!(node("format-mention").toggled(), Some(Toggled::False));
    assert!(node("who-off").is_disabled());
    assert!(!node("who").is_disabled());
}

#[test]
fn tab_goes_along_the_page_and_space_and_return_press() {
    let mut rt = run(S::default(), (900., 900.), parts_view);
    let mut order = Vec::new();
    for _ in 0..16 {
        hit(&mut rt, Key::Tab, Mods::default());
        order.push(focused(&rt).unwrap_or_default());
    }
    // A disabled row is passed over; the box's text comes before its bar, Record and Send.
    let expected = [
        "team",
        "owner",
        "who",
        "pair",
        "link",
        "field",
        "format-mention",
        "format-link",
        "format-bold",
        "format-italic",
        "format-list",
        "format-quote",
        "format-code",
        "record",
        "send",
        "format-heading",
    ];
    assert_eq!(order, expected);
    hit(&mut rt, Key::Enter, Mods::default());
    hit(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.pressed, ["Heading", "Heading"]);
}

#[test]
fn pressing_a_format_leaves_the_text_its_focus() {
    let mut rt = run(S::default(), (900., 900.), parts_view);
    let click = |rt: &mut Runtime<S>, key: &str| {
        let [x, y, w, h] = rect(rt, key);
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        frames(rt);
    };
    click(&mut rt, "field");
    assert_eq!(focused(&rt).as_deref(), Some("field"));
    click(&mut rt, "format-italic");
    assert_eq!(focused(&rt).as_deref(), Some("field"));
    assert_eq!(rt.state.pressed, ["Italic"]);
}

#[test]
fn the_text_grows_from_40_to_160_and_then_scrolls() {
    let mut rt = run(S::default(), (600., 900.), parts_view);
    // The scrolled area reaches 3 below the box's text, over empty leading (controls.rs).
    let tall = |rt: &Runtime<S>| rect(rt, "field-scroll")[3] - 3.;
    assert_eq!(tall(&rt), 40.);
    rt.update(|s, _| s.text = TextEdit::new("one\ntwo\nthree"));
    frames(&mut rt);
    assert_eq!(tall(&rt), 3. * 24. + 16.);
    rt.update(|s, _| s.text = TextEdit::new("line\n".repeat(12)));
    frames(&mut rt);
    assert_eq!(tall(&rt), 160.);
    assert!(rect(&rt, "field")[3] > 300.);

    // Typing past 160pt scrolls the box so the caret stays visible inside field-scroll.
    rt.update(|s, tx| {
        s.text = TextEdit::default();
        tx.focus("field", false);
    });
    frames(&mut rt);
    for i in 0..10 {
        rt.paste(&format!("line {i}"));
        hit(&mut rt, Key::Enter, Mods::default());
    }
    let scroll_box = rect(&rt, "field-scroll");
    let field_box = rect(&rt, "field");
    assert_eq!(scroll_box[3], 163.);
    assert!(
        field_box[1] < scroll_box[1],
        "field scrolled up inside viewport: field={field_box:?}, scroll={scroll_box:?}"
    );
    let caret_y = field_box[1] + field_box[3] - 11.;
    assert!(
        caret_y >= scroll_box[1] && caret_y <= scroll_box[1] + scroll_box[3] + 1.,
        "caret stays visible: caret_y={caret_y}, scroll={scroll_box:?}"
    );
}

#[test]
fn a_bar_in_a_narrow_window_wraps_and_record_and_send_stay_at_the_right() {
    let rt = run(S::default(), (420., 900.), parts_view);
    let [boxed, send, record] = ["composer-box", "send", "record"].map(|k| rect(&rt, k));
    assert!(send[0] + send[2] <= boxed[0] + boxed[2] - 8. + 0.5);
    assert!(record[0] + record[2] + 12. <= send[0] + 0.5);
    assert!(rect(&rt, "format-code")[1] > rect(&rt, "format-mention")[1]);
}

#[test]
fn the_floating_bar_sits_low_in_the_middle_and_wraps() {
    fn view(_: &S, cx: &mut Cx<S>) -> El {
        base(cx).child(compose::format_bar(
            &DOC_FORMATS,
            None,
            true,
            |_: &mut S, _, _: &mut Tx| {},
        ))
    }
    for width in [1000., 400.] {
        let rt = run(S::default(), (width, 500.), view);
        let bar = rect(&rt, "format-bar");
        assert!((bar[0] + bar[2] / 2. - width / 2.).abs() < 1., "{bar:?}");
        assert_eq!(bar[1] + bar[3], 500. - theme().sp_5);
        assert!(bar[2] <= width - 2. * theme().sp_6 + 0.5);
        assert_eq!(bar[3] > 40., width < 500.);
    }
}

#[test]
fn each_button_writes_what_rich_text_ts_writes() {
    let edit = |text: &str, start, end| Edit {
        text: text.into(),
        start,
        end,
    };
    // rich-text.test.ts
    for (kind, text, (from, to), out) in [
        (Format::Bold, "a word", (2, 6), edit("a **word**", 4, 8)),
        (Format::Italic, "ab", (2, 2), edit("ab**", 3, 3)),
        (Format::Link, "see", (0, 3), edit("[see](https://)", 14, 14)),
        (Format::List, "a\nb", (3, 3), edit("a\n- b", 5, 5)),
        (Format::Mention, "hi", (2, 2), edit("hi @", 4, 4)),
    ] {
        assert_eq!(add_format(text, from, to, kind), out, "{text}");
    }
    // What rich-text.ts answers in node for these, with its positions counted in bytes.
    for (kind, text, (from, to), out) in [
        (
            Format::Bold,
            "🦀 one 🦀",
            (5, 8),
            edit("🦀 **one** 🦀", 7, 10),
        ),
        (Format::Mention, "a👨‍👩‍👧", (19, 19), edit("a👨‍👩‍👧 @", 21, 21)),
        (
            Format::Quote,
            "🦀\nzwei 世界",
            (7, 16),
            edit("🦀\n> zwei 世界", 9, 18),
        ),
        (
            Format::Link,
            "see 🚀",
            (4, 8),
            edit("see [🚀](https://)", 19, 19),
        ),
        // `lastIndexOf` from before the start still finds a first line break.
        (Format::List, "\nb", (0, 0), edit("\n- b", 2, 2)),
        (Format::List, "a\nb\n", (0, 4), edit("- a\nb\n", 2, 6)),
        (Format::Quote, "é", (0, 0), edit("> é", 2, 2)),
        (Format::Mention, "a\u{a0}", (3, 3), edit("a\u{a0}@", 4, 4)),
        (Format::Mention, "a\u{85}", (3, 3), edit("a\u{85} @", 5, 5)),
        (
            Format::Mention,
            "a\u{feff}",
            (4, 4),
            edit("a\u{feff}@", 5, 5),
        ),
        (Format::Code, "a\nb", (0, 3), edit("`a\nb`", 1, 4)),
        (Format::Code, "abc", (1, 1), edit("a``bc", 2, 2)),
        (Format::Heading, "abc", (1, 2), edit("abc", 1, 2)),
        (Format::Checklist, "abc", (1, 1), edit("abc", 1, 1)),
        (Format::List, "", (0, 0), edit("- ", 2, 2)),
        (Format::Mention, "مرحبا", (10, 10), edit("مرحبا @", 12, 12)),
        (Format::Table, "", (0, 0), edit("", 0, 0)),
    ] {
        assert_eq!(add_format(text, from, to, kind), out, "{text:?}");
    }
}

#[test]
fn a_button_is_one_step_to_undo() {
    let mut field = TextEdit::new("Hi 世界!");
    field.set_selection(3, 9);
    compose::apply_format(&mut field, Format::Bold);
    assert_eq!(
        (field.text.as_str(), field.range()),
        ("Hi **世界**!", (5, 11))
    );
    field.undo();
    assert_eq!((field.text.as_str(), field.range()), ("Hi 世界!", (3, 9)));
    field.redo();
    assert_eq!(
        (field.text.as_str(), field.range()),
        ("Hi **世界**!", (5, 11))
    );

    // Typing then formatting undoes only the format first, then the typing; a no-op format
    // (like Heading in plain text) adds no empty undo step.
    let mut typed = TextEdit::default();
    typed.insert("hello");
    compose::apply_format(&mut typed, Format::Heading);
    typed.set_selection(0, 5);
    compose::apply_format(&mut typed, Format::Italic);
    assert_eq!((typed.text.as_str(), typed.range()), ("*hello*", (1, 6)));
    typed.undo();
    assert_eq!((typed.text.as_str(), typed.range()), ("hello", (0, 5)));
    typed.undo();
    assert_eq!(typed.text.as_str(), "");
}

/// app.css `.composer-box textarea`: at 160 px Chromium scrolls just far enough to show the
/// caret, which is the font's box in the middle of its line, not the whole line.
#[test]
fn a_long_message_scrolls_as_far_as_the_old_box() {
    fn view(s: &S, cx: &mut Cx<S>) -> El {
        let field = compose::message_field(&s.text, "field", "Reply", "Reply")
            .on_edit(|s: &mut S| &mut s.text);
        base(cx).child(compose::message_box(
            "field",
            MessageBox {
                field,
                bar: el(),
                record: None,
                send: el(),
                above: Vec::new(),
                problem: Vec::new(),
            },
        ))
    }
    let at = |lines: usize| {
        let typed = (1..=lines).map(|n| format!("line {n}")).collect::<Vec<_>>();
        let mut rt = run(S::default(), (900., 900.), view);
        rt.update(|_, tx| tx.focus("field", false));
        rt.frame(rt.t + 0.1);
        rt.paste(&typed.join("\n"));
        rt.frame(rt.t + 0.1);
        rt.frame(rt.t + 0.5);
        (
            rt.scroll_offset_f64("field-scroll").map(|o| o.1.round()),
            rect(&rt, "composer-box")[3],
        )
    };
    let six = at(6);
    assert_eq!(at(2).1, at(1).1 + 24.);
    assert_eq!(at(1).1, six.1 - 120.);
    assert_eq!(six.0, Some(0.));
    assert_eq!(at(7), (Some(13.), six.1));
    assert_eq!(at(8), (Some(37.), six.1));

    let mut rt = run(S::default(), (900., 900.), view);
    rt.update(|_, tx| tx.focus("field", false));
    frames(&mut rt);
    rt.paste(&"line\n".repeat(15));
    frames(&mut rt);
    let [x, y, _, h] = rect(&rt, "field-scroll");
    rt.pointer_down(x + 20., y + h - 5.);
    frames(&mut rt);
    assert_eq!(rt.state.text.focus, rt.state.text.text.len());
    rt.pointer_move(x + 20., y - 20.);
    frames(&mut rt);
    rt.pointer_up(x + 20., y - 20.);
    frames(&mut rt);
    let (from, to) = rt.state.text.range();
    assert!(from < to);
    assert_eq!(to, rt.state.text.text.len());
}

fn narrow_view(_: &S, cx: &mut Cx<S>) -> El {
    base(cx)
        .child(page::section_head(
            "Parts",
            "6 of 12 done · 1 needs input · 1 needs review",
        ))
        .child(content::msg(
            "said",
            content::Msg {
                face: Face::Other,
                who: "GR",
                name: "Growth",
                about: "",
                at: "04:27 · on Most cancellations happen on day 13.",
            },
            None::<fn(&mut S, &mut Tx)>,
            [],
        ))
}

// In a narrow window the old flex rows keep a name's words whole; what follows wraps.
#[test]
fn narrow_heads_wrap_beside_the_name_instead_of_over_it() {
    let rt = run(S::default(), (260., 500.), narrow_view);
    let words = |text: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(text))
            .unwrap_or_else(|| panic!("no {text}"))
            .rect
    };
    for (name, after) in [
        ("Parts", "6 of 12 done · 1 needs input · 1 needs review"),
        ("Growth", "04:27 · on Most cancellations happen on day 13."),
    ] {
        let (name_box, after_box) = (words(name), words(after));
        let measured = rune::text::measure(name, &[], theme().t_title, None).0;
        assert!(
            name_box[2] > 0.6 * measured,
            "{name} squeezed: {name_box:?}"
        );
        assert!(
            name_box[0] + name_box[2] <= after_box[0] + 0.5,
            "{name} {name_box:?} under {after_box:?}"
        );
    }
}

fn titles_view(_: &S, _: &mut Cx<S>) -> El {
    col()
        .w_full()
        .child(page::page_title("Trials"))
        .child(page::stand(None, "Waiting"))
        .child(page::fact("Finished"))
        .child(page::head_title("Refunds"))
}

// Chromium lets every title and fact be selected; a double click takes the word.
#[test]
fn titles_and_facts_can_be_selected() {
    let mut rt = run(S::default(), (600., 500.), titles_view);
    for (n, word) in ["Trials", "Waiting", "Finished", "Refunds"]
        .into_iter()
        .enumerate()
    {
        let rect = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(word))
            .unwrap_or_else(|| panic!("no {word}"))
            .rect;
        let (x, y) = (rect[0] + 3., rect[1] + rect[3] / 2.);
        // Far enough apart in time that no click joins the one before.
        rt.frame(10. * (n + 1) as f64);
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        }
        rt.frame(10. * (n + 1) as f64 + 0.1);
        assert_eq!(rt.selected_text().as_deref(), Some(word));
    }
}
