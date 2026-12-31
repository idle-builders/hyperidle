//! Where the drawn text and the model's text part ways. What is read of Markdown is tested with
//! the model, in `hyperidle_editor`.

use super::*;

#[test]
fn a_tab_in_code_is_eight_places_wide() {
    let blocks = parse("```\n\ta\tb\n```");
    let code = &blocks[0];
    for (offset, shown) in [(0, 0), (1, 8), (2, 9), (3, 17), (4, 18)] {
        assert_eq!(shown_offset(code, offset), shown);
        assert_eq!(block_offset(code, shown), offset);
    }
    assert_eq!(block_offset(code, 4), 0);
}

#[test]
fn a_table_column_keeps_its_alignment() {
    let blocks = parse("| a | b |\n|:-:|--:|\n| 1 | 2 |");
    let aligns: Vec<Column> = blocks
        .iter()
        .filter_map(|b| match b.path.last() {
            Some(Frame::Cell { align, .. }) => Some(*align),
            _ => None,
        })
        .collect();
    assert_eq!(
        aligns,
        [Column::Center, Column::End, Column::Center, Column::End]
    );
}

#[test]
fn link_underline_turns_ink_under_selection() {
    let ink = Color::srgb(0x111111);
    let make = |r| TextDecoration::underline(r).offset(3.);

    // Selection overlapping the middle of a link splits into default, ink, default.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(6..9)), ink, make);
    assert_eq!(lines.len(), 3);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..6, None)
    );
    assert_eq!(
        (lines[1].range(), lines[1].decoration_color()),
        (6..9, Some(ink))
    );
    assert_eq!(
        (lines[2].range(), lines[2].decoration_color()),
        (9..12, None)
    );

    // Selection covering the whole link gives one ink underline.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(0..20)), ink, make);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..12, Some(ink))
    );

    // Disjoint selection leaves the link underline untouched.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(0..4)), ink, make);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..12, None)
    );
}

fn read_page(_: &(), _: &mut rune::Cx<()>) -> El {
    let blocks: Rc<[Rc<Block>]> = parse("## Head\n\n- **one**\n- two\n\n```\n\tx\n```").into();
    let marks = Marks {
        prefix: "read".into(),
        at: Vec::new(),
    };
    let text = marked::<()>("doc", 0, &blocks, |_, _, _| {}, Some(&marks));
    col().selection_group(true).child(copies(text, &blocks))
}

#[test]
fn a_read_text_copies_with_its_shape() {
    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods};
    let app = App::new(AppSpec {
        fonts: crate::design::FONTS,
        families: (crate::design::FONT_UI, crate::design::FONT_MONO),
        ..AppSpec::without_init("Read", (900., 600.), read_page)
    })
    .with_state(());
    let mut rt = app.headless_runtime((900., 600.), Env::new(false, 1.));
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    rt.frame(0.05);
    let head = rt.find("readt0").expect("the heading");
    rt.pointer_down(head.0, head.1);
    rt.pointer_up(head.0, head.1);
    let mut clock = 0.05;
    for c in ['a', 'c'] {
        let mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        rt.key(KeyEvent {
            key: Key::Command(c),
            mods,
        });
        for _ in 0..3 {
            clock += 0.05;
            rt.frame(clock);
        }
    }
    let text = board.text().expect("copied");
    assert_eq!(text.as_str(), "Head\n\n\n\n\n\none\n\n\n\ntwo\n\n\tx");
    let html = board.read_format("text/html").expect("copied as HTML");
    let html = String::from_utf8(html).unwrap();
    assert!(html.contains("<h2 data-pm-slice"), "{html}");
    assert!(html.contains("<strong>one</strong>"), "{html}");
}

#[test]
fn a_reader_is_told_the_page_read_as_the_old_one_was() {
    use rune::a11y::Role;
    fn view(_: &(), _: &mut rune::Cx<()>) -> El {
        let blocks =
            parse("## Head\n\n- [x] done\n\nbetween\n\n---\n\n[site](https://example.com)");
        body::<()>("doc", 0, &blocks, |_, _, _| {})
    }
    let app =
        rune::App::new(rune::AppSpec::without_init("Read", (600., 600.), view)).with_state(());
    let mut rt = app.headless_runtime((600., 600.), rune::Env::new(false, 1.));
    let mut link = rune::AccessibilityLink::new();
    link.activate();
    for n in 0..3 {
        rt.frame(f64::from(n) / 20.);
        link.service(&mut rt, "Window");
    }
    let tree = rt.accessibility_tree();
    let of = |role| {
        let found = tree.nodes.iter().filter(move |n| n.1.role() == role);
        found.map(|n| n.1.clone()).collect::<Vec<_>>()
    };
    // Levels count from 0 here.
    assert_eq!(of(Role::Heading)[0].level(), Some(1));
    assert_eq!(
        of(Role::CheckBox)[0].label(),
        Some("Task item checkbox for done")
    );
    assert_eq!(of(Role::Splitter).len(), 1);
    assert_eq!(of(Role::Link)[0].label(), Some("site"));
    assert_eq!(of(Role::Region)[0].label(), Some("The document's text"));
}

/// The height of `markdown` read in a column `width` wide.
fn height(markdown: &str, width: f32) -> f32 {
    tall(parse(markdown), width)
}

fn tall(blocks: Vec<Rc<Block>>, width: f32) -> f32 {
    use rune::{App, AppSpec, Env};
    struct Page(Vec<Rc<Block>>, f32);
    fn view(page: &Page, _: &mut rune::Cx<Page>) -> El {
        col().child(
            col()
                .w(page.1)
                .child(body::<Page>("doc", 0, &page.0, |_, _, _| {})),
        )
    }
    let app = App::new(AppSpec {
        fonts: crate::design::FONTS,
        families: (crate::design::FONT_UI, crate::design::FONT_MONO),
        ..AppSpec::without_init("Read", (900., 600.), view)
    })
    .with_state(Page(blocks, width));
    let mut rt = app.headless_runtime((900., 600.), Env::new(false, 1.));
    rt.frame(0.05);
    let elements = rt.elements();
    let region = elements.iter().find(|e| e.path.ends_with("doc"));
    region.expect("the text").rect[3]
}

/// The narrowest column in which `markdown` stands no higher than in a wide one.
fn narrowest(markdown: &str) -> f32 {
    let low = height(markdown, 800.);
    let mut widths = (30..400u16).map(f32::from);
    widths.find(|w| height(markdown, *w) <= low).expect("fits")
}

#[test]
fn a_space_at_a_lines_end_takes_room_but_not_in_code() {
    let (one, line) = (height("x", 800.), crate::design::theme().t_lead.line_height);
    // Just wide enough for the two words: the space after them has no room, so the second
    // goes down too, and the long third word takes a line of its own.
    let width = narrowest("aaaa bbbb");
    let lines = one + 2. * line;
    assert!((height("aaaa bbbb cccccccc", width) - lines).abs() < 0.5);
    // Code hangs its spaces: both words stay.
    let fence = |text: &str| format!("```\n{text}\n```");
    let width = narrowest(&fence("aaaa bbbb"));
    let one = height(&fence("aaaa bbbb"), width);
    let two = height(&fence("aaaa bbbb cccccccc"), width);
    assert!(two - one < 1.5 * line, "{one} then {two}");
}

#[test]
fn a_run_of_spaces_wraps() {
    let mut blocks = parse("ab");
    // Markdown keeps one space of a run; typing keeps them all.
    Rc::make_mut(&mut blocks[0]).runs[0].text = format!("a{}b", " ".repeat(100));
    let (one, line) = (height("x", 800.), crate::design::theme().t_lead.line_height);
    assert!(tall(blocks, 100.) >= one + 2. * line);
}

#[test]
fn emoji_made_of_several_signs_are_drawn_as_one() {
    use rune::{App, AppSpec, Env, row, text};
    // A family, a flag, a skin tone and a key cap, each after one plain emoji.
    const SIGNS: [&str; 5] = ["👨", "👨‍👩‍👧‍👦", "🇨🇭", "👍🏽", "1️⃣"];
    fn view(_: &(), _: &mut rune::Cx<()>) -> El {
        col()
            .items_start()
            .children(SIGNS.iter().enumerate().map(|(n, sign)| {
                row()
                    .key(format!("sign-{n}"))
                    .child(text(*sign).font(crate::design::theme().t_lead))
            }))
    }
    let app = App::new(AppSpec {
        fonts: crate::design::FONTS,
        families: (crate::design::FONT_UI, crate::design::FONT_MONO),
        ..AppSpec::without_init("Signs", (600., 600.), view)
    })
    .with_state(());
    let mut rt = app.headless_runtime((600., 600.), Env::new(false, 1.));
    rt.frame(0.05);
    let elements = rt.elements();
    let width = |n: usize| {
        let key = format!("sign-{n}");
        let found = elements.iter().find(|e| e.path.ends_with(&key));
        found.expect("the sign").rect[2]
    };
    for (n, sign) in SIGNS.iter().enumerate().skip(1) {
        assert_eq!(width(n), width(0), "{sign} came apart");
    }
}
