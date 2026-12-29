use super::icons::{self, Format};
use super::marks::{self, Chip, Face, Need, Node, NodeMark, Sender, sender_looks};
use super::{FONT_MONO, FONT_UI, Look, Theme, apply, gallery, theme};
use rune::a11y::{Role, Toggled};
use rune::{Color, Env, Runtime, Shadow, TextStyle};
use std::collections::{BTreeMap, HashMap};

fn colour(c: Color) -> String {
    let byte = |linear: f32| {
        let srgb = if linear <= 0.003_130_8 {
            linear * 12.92
        } else {
            1.055 * linear.powf(1. / 2.4) - 0.055
        };
        (srgb * 255.).round() as u8
    };
    let [r, g, b] = [c.r, c.g, c.b].map(byte);
    format!("{r} {g} {b} {}", number(c.a))
}

fn number(x: f32) -> String {
    ((x * 1000.).round() / 1000.).to_string()
}

fn px(x: f32) -> String {
    format!("{}px", number(x))
}

fn shadows(layers: &[Shadow]) -> String {
    layers
        .iter()
        .map(|s| {
            assert!(!s.inset);
            let [x, y, blur, spread] = [s.x, s.y, s.blur, s.spread].map(number);
            format!("{x} {y} {blur} {spread} {}", colour(s.color))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Every field, by its token name and as the table writes it. The pattern has no `..`, so a
/// new field does not compile until it is compared.
fn tokens(t: Theme) -> BTreeMap<String, String> {
    let font_ui = FONT_UI
        .replace("Space Grotesk Light", "Space Grotesk")
        .replace(r#", "System Font", "Hiragino Sans", "Lucida Grande""#, "");
    let style = |s: TextStyle| {
        let family = match s.family {
            rune::Family::Sans => "Space Grotesk",
            rune::Family::Mono => "Space Mono",
            other => panic!("unexpected family {other:?}"),
        };
        format!(
            "{} {} {} {family}",
            px(s.size),
            number(s.weight),
            px(s.line_height)
        )
    };
    let blur = t.glass_blur.map_or("none".into(), |(sigma, saturate)| {
        format!("blur({}) saturate({})", px(sigma), number(saturate))
    });
    macro_rules! all {
        ($($field:ident => $format:expr),* $(,)?) => {{
            let Theme { $($field,)* glass_blur: _ } = t;
            let mut out = BTreeMap::from([
                ("font-ui".to_owned(), font_ui),
                ("font-mono".to_owned(), FONT_MONO.to_owned()),
                ("glass-blur".to_owned(), blur),
            ]);
            $(out.insert(stringify!($field).replace('_', "-"), ($format)($field));)*
            out
        }};
    }
    all!(
        sp_1 => px, sp_2 => px, sp_3 => px, sp_4 => px, sp_5 => px, sp_6 => px, sp_7 => px,
        sp_8 => px, sp_9 => px, r_lg => px, r => px, r_sm => px, line_w => px, w_queue => px,
        w_measure => |x| format!("{}ch", number(x)),
        dur_tap => |x| format!("{}s", number(x)),
        ease => |x: [f32; 4]| format!("cubic-bezier({})", x.map(number).join(", ")),
        scrim => colour,
        sh_1 => |x: [Shadow; 1]| shadows(&x),
        sh_2 => |x: [Shadow; 2]| shadows(&x),
        sh_3 => |x: [Shadow; 2]| shadows(&x),
        t_title => style, t_lead => style, t_body => style, t_strong => style,
        t_label => style, t_meta => style, t_metric => style, t_data => style,
        canvas => colour, surface => colour, sunk => colour, ink => colour, ink_2 => colour,
        ink_3 => colour, line => colour, line_strong => colour, accent => colour,
        accent_soft => colour, accent_edge => colour, need => colour, need_wash => colour,
        need_edge => colour, hit => colour, live => colour, wait => colour, mark => colour,
        mark_line => colour, diff_out => colour, diff_out_ink => colour, diff_in => colour,
        diff_in_ink => colour, glass => colour, glass_edge => colour, glass_hi => colour,
    )
}

/// The browser's values for one mode: the plain rows, or with them the reduced-transparency
/// rows laid over.
fn browser(mode: usize, solid: bool) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut over = Vec::new();
    for line in include_str!("tokens.tsv").lines() {
        let cells: Vec<_> = line.split('\t').collect();
        if cells[0].starts_with("width@") {
            continue;
        }
        let value = cells[mode + 1].to_owned();
        match cells[0].strip_suffix("@solid") {
            Some(name) => over.push((name.to_owned(), value)),
            None => {
                out.insert(cells[0].to_owned(), value);
            }
        }
    }
    assert!(
        out.len() >= 58 && over.len() == 2,
        "the table is incomplete"
    );
    if solid {
        out.extend(over);
    }
    out
}

#[test]
fn every_token_is_what_the_browser_computes() {
    for (mode, made) in [Theme::light(), Theme::dark()].into_iter().enumerate() {
        assert_eq!(tokens(made), browser(mode, false));
        assert_eq!(tokens(made.without_transparency()), browser(mode, true));
    }
}

#[test]
fn the_look_and_the_system_choose_the_theme() {
    let dark = |look, system| {
        apply(look, system, false);
        colour(theme().canvas) == colour(Theme::dark().canvas)
    };
    assert!(!dark(Look::Light, true));
    assert!(dark(Look::Dark, false));
    assert!(dark(Look::System, true));
    assert!(!dark(Look::System, false));
    assert!(apply(Look::Light, false, true).glass_blur.is_none());
}

#[test]
fn the_look_is_kept_in_the_profile() {
    let profile = std::env::temp_dir().join(format!("hyperidle-look-{}", std::process::id()));
    std::fs::create_dir(&profile).unwrap();
    assert_eq!(Look::load(&profile), Look::System);
    std::fs::write(profile.join("look"), "Sepia").unwrap();
    assert_eq!(Look::load(&profile), Look::System);
    for look in Look::ALL {
        look.save(&profile);
        assert_eq!(Look::load(&profile), look);
    }
    // The gallery's buttons change the look and save it.
    Look::System.save(&profile);
    let state = gallery::Gallery {
        look: Look::System,
        profile: profile.clone(),
        fields: Default::default(),
    };
    let mut rt = Runtime::new(state, gallery::view, (1200., 900.), Env::new(false, 2.));
    rt.frame(0.);
    assert_eq!(colour(theme().canvas), colour(Theme::light().canvas));
    // Live system appearance and reduced-transparency changes follow while open.
    rt.set_system_dark(true);
    rt.frame(1. / 60.);
    assert_eq!(colour(theme().canvas), colour(Theme::dark().canvas));
    rt.set_system_reduced_transparency(true);
    rt.frame(2. / 60.);
    assert_eq!(colour(theme().glass), colour(theme().surface));
    assert!(theme().glass_blur.is_none());
    rt.set_system_reduced_transparency(false);
    rt.set_system_dark(false);
    rt.frame(3. / 60.);
    assert_eq!(colour(theme().canvas), colour(Theme::light().canvas));
    assert!(theme().glass_blur.is_some());
    // Choosing Dark overrides the computer. The window itself keeps following the computer, as the old one.
    let (x, y) = rt.find("Dark").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(4. / 60.);
    assert_eq!(Look::load(&profile), Look::Dark);
    assert_eq!(colour(theme().canvas), colour(Theme::dark().canvas));
    std::fs::remove_dir_all(&profile).unwrap();
}

/// The faces are the old files, so a line is as wide as the browser makes it: 550 and 600
/// take the 700 face in both.
#[test]
fn text_is_as_wide_as_the_browser_makes_it() {
    rune::ensure_el_hooks();
    for bytes in super::FONTS {
        rune::Tx::default().add_static_font(bytes);
    }
    let _families = rune::text::with_families(FONT_UI, FONT_MONO);
    let line = "Sphinx of black quartz, judge my vow 0123456789";
    let rows: Vec<_> = include_str!("tokens.tsv")
        .lines()
        .filter_map(|row| row.strip_prefix("width@"))
        .collect();
    assert_eq!(rows.len(), 6);
    for row in rows {
        let mut cells = row.split('\t');
        let (face, width) = (cells.next().unwrap(), cells.next().unwrap());
        let style = match face.parse() {
            Ok(weight) => TextStyle::new(15., weight),
            Err(_) => TextStyle::new(13., 400.).mono(),
        };
        let measured = rune::text::measure(line, &[], style, None).0;
        let browser: f32 = width.parse().unwrap();
        assert!(
            (measured - browser).abs() < 0.1,
            "{face}: {measured} here, {browser} in the browser"
        );
    }
}

#[test]
fn field_focus_and_growing_scroll() {
    use super::controls;
    use rune::{Key, KeyEvent, Mods, TextEdit, col, row};

    struct S {
        show_a: bool,
        a: TextEdit,
        b: TextEdit,
        one: TextEdit,
        tall: TextEdit,
        cb_hits: usize,
        submitted: bool,
    }
    let key = |k| KeyEvent {
        key: k,
        mods: Mods::default(),
    };
    let elem = |rt: &Runtime<S>, suffix: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.path.ends_with(suffix))
            .unwrap()
    };
    let click = |rt: &mut Runtime<S>, suffix: &str| {
        let r = elem(rt, suffix).rect;
        rt.pointer_down(r[0] + 10., r[1] + 10.);
        rt.pointer_up(r[0] + 10., r[1] + 10.);
    };
    fn view(s: &S, cx: &mut rune::Cx<S>) -> rune::El {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        let mut root =
            col()
                .w(320.)
                .h(600.)
                .gap(8.)
                .on_key_preview(|s: &mut S, ev: &KeyEvent, _| {
                    if matches!(ev.key, Key::Escape) {
                        s.show_a = !s.show_a;
                        return true;
                    }
                    false
                });
        if s.show_a {
            root = root.child(
                row().key("p1").child(
                    controls::input(&s.a, "same", "First")
                        .on_edit(|s: &mut S| &mut s.a)
                        .on_focus_change(|s: &mut S, _, _| s.cb_hits += 1),
                ),
            );
        }
        root.child(
            row().key("p2").child(
                controls::input(&s.b, "same", "Second")
                    .on_edit(|s: &mut S| &mut s.b)
                    .on_submit(|s: &mut S, _| s.submitted = true),
            ),
        )
        .child(controls::growing(&s.one, "g-one", "Reply", true, |f| {
            f.on_edit(|s: &mut S| &mut s.one)
        }))
        .child(controls::growing(
            &s.tall,
            "g-tall",
            "Details",
            false,
            |f| f.on_edit(|s: &mut S| &mut s.tall),
        ))
    }
    let long = (1..=16)
        .map(|i| format!("Line {i} with enough words to wrap cleanly inside the 320 pt box."))
        .collect::<Vec<_>>()
        .join("\n");
    let t = Theme::light();
    let mut rt = Runtime::new(
        S {
            show_a: true,
            a: TextEdit::default(),
            b: TextEdit::new("Long single line ".repeat(10)),
            one: TextEdit::default(),
            tall: TextEdit::new(long),
            cb_hits: 0,
            submitted: false,
        },
        view,
        (400., 600.),
        Env::new(false, 2.),
    );
    rt.frame(0.);
    // Two fields share key "same": clicking the first lights only the first and preserves on_focus_change.
    click(&mut rt, "p1/same");
    rt.frame(0.1);
    assert!(rt.state.a.focused && !rt.state.b.focused && rt.state.cb_hits > 0);
    assert_eq!(elem(&rt, "p1/same").fill, t.surface);
    assert_eq!(elem(&rt, "p2/same").fill, t.canvas);
    // Unmounting the focused field and remounting it later while another field has focus never leaves stale styling.
    rt.key(key(Key::Escape));
    rt.frame(0.2);
    rt.frame(0.6);
    click(&mut rt, "p2/same");
    rt.frame(0.7);
    rt.key(key(Key::Escape));
    rt.frame(0.8);
    rt.frame(0.9);
    assert!(!rt.state.a.focused && rt.state.b.focused);
    assert_eq!(elem(&rt, "p1/same").fill, t.canvas);
    assert_eq!(elem(&rt, "p2/same").fill, t.surface);
    // Single-line input keeps 34 pt height and submits on Enter.
    assert!((elem(&rt, "p2/same").rect[3] - 34.).abs() < 1.);
    rt.key(key(Key::Enter));
    rt.frame(1.0);
    assert!(rt.state.submitted);
    // Growing box starts one line tall, caps at 220 pt when tall, scrolls on wheel, and accepts newlines.
    let (one_h, tall_box) = (elem(&rt, "g-one-box").rect[3], elem(&rt, "g-tall-box"));
    assert!((one_h - 42.).abs() < 1. && (tall_box.rect[3] - 220.).abs() < 1.);
    let scroll = elem(&rt, "g-tall-scroll");
    assert!(elem(&rt, "g-tall").rect[3] > 220. && scroll.scroll_axes[1]);
    rt.wheel(tall_box.rect[0] + 20., tall_box.rect[1] + 20., -180.);
    rt.frame(1.1);
    rt.frame(1.5);
    assert!(elem(&rt, "g-tall").scrolled[1] > 0.);
    click(&mut rt, "g-one");
    rt.frame(1.6);
    for k in [Key::Text("hi".into()), Key::Enter, Key::Text("next".into())] {
        rt.key(key(k));
    }
    rt.frame(1.7);
    assert_eq!(rt.state.one.text, "hi\nnext");
    assert_eq!(elem(&rt, "g-one-box").fill, t.surface);
    assert!(elem(&rt, "g-one-box").rect[3] > one_h + 15.);
}

/// senders.test.ts "runs of one name are numbered by when they first spoke, with their
/// discipline and whether they ended".
#[test]
fn runs_of_one_name_are_numbered_and_say_their_discipline_and_end() {
    let run = |name, program, status| Sender {
        name,
        run: true,
        program: Some(program),
        status: Some(status),
        ..Sender::default()
    };
    let people = HashMap::from([
        (
            "finn",
            Sender {
                name: "Finn Olsen",
                human: true,
                ..Sender::default()
            },
        ),
        ("c1", run("Claude for Finn", "claude", "retired")),
        ("x1", run("Codex for Finn", "codex", "active")),
        (
            "c2",
            Sender {
                discipline: Some("design"),
                ..run("Claude for Finn", "claude", "active")
            },
        ),
    ]);
    let look = sender_looks(&["finn", "c1", "x1", "finn", "c2", "c1"], &people, "finn");
    let shown = ["finn", "c1", "x1", "c2"].map(|id| {
        let l = look(id);
        (l.who, l.face, l.name, l.about)
    });
    let row = |who: &str, face, name: &str, about: &str| {
        (who.to_owned(), face, name.to_owned(), about.to_owned())
    };
    assert_eq!(
        shown,
        [
            row("FO", Face::Person, "You", ""),
            row("CL", Face::Claude, "Claude for Finn #1", "ended"),
            row("CX", Face::Codex, "Codex for Finn", ""),
            row("CL", Face::Claude, "Claude for Finn #2", "design"),
        ]
    );
}

/// What senders.ts does with empty names, spaces, accents, emoji, case, empty program/discipline,
/// unknown ids, `you`, a run seen twice, and non-runs carrying run fields.
#[test]
fn sender_rules_cover_edge_cases() {
    let people = HashMap::from([
        (
            "g",
            Sender {
                name: "Gemini for Finn",
                run: true,
                program: Some("gemini"),
                ..Sender::default()
            },
        ),
        (
            "cx_upper",
            Sender {
                name: "Codex upper",
                run: true,
                program: Some("CODEX"),
                ..Sender::default()
            },
        ),
        (
            "empty_prog",
            Sender {
                name: "  Ada   Lovelace ",
                run: true,
                program: Some(""),
                discipline: Some(""),
                status: Some("retired"),
                ..Sender::default()
            },
        ),
        (
            "both_about",
            Sender {
                name: "Claude for Finn",
                run: true,
                program: Some("claude"),
                discipline: Some("design"),
                status: Some("retired"),
                ..Sender::default()
            },
        ),
        (
            "non_run",
            Sender {
                name: "Jean Luc Picard",
                human: false,
                run: false,
                program: Some("claude"),
                discipline: Some("design"),
                status: Some("retired"),
            },
        ),
        (
            "human_run",
            Sender {
                name: "  ada ",
                human: true,
                run: true,
                program: Some("claude"),
                ..Sender::default()
            },
        ),
        (
            "spaces",
            Sender {
                name: "   ",
                human: true,
                ..Sender::default()
            },
        ),
        (
            "accent",
            Sender {
                name: "élan vital",
                human: true,
                ..Sender::default()
            },
        ),
        (
            "sharp_s",
            Sender {
                name: "ß",
                human: true,
                ..Sender::default()
            },
        ),
        (
            "emoji_words",
            Sender {
                name: "🚀 Launch",
                human: true,
                ..Sender::default()
            },
        ),
        (
            "emoji_pair",
            Sender {
                name: "😀😃",
                human: true,
                ..Sender::default()
            },
        ),
    ]);
    // Single run seen twice must not be numbered "#1".
    let look = sender_looks(&["both_about", "both_about", "g"], &people, "missing_you");
    assert_eq!(look("both_about").name, "Claude for Finn");
    assert_eq!(look("both_about").about, "design · ended");
    assert_eq!((look("g").who, look("g").face), ("GE".into(), Face::Other));
    assert_eq!(
        (look("cx_upper").who, look("cx_upper").face),
        ("CO".into(), Face::Other)
    );
    assert_eq!(
        (
            look("empty_prog").who,
            look("empty_prog").face,
            look("empty_prog").about
        ),
        ("AL".into(), Face::Other, "ended".into())
    );
    assert_eq!(
        (
            look("non_run").who,
            look("non_run").face,
            look("non_run").about
        ),
        ("JL".into(), Face::Other, String::new())
    );
    assert_eq!(
        (look("human_run").who, look("human_run").face),
        ("CL".into(), Face::Person)
    );
    assert_eq!(look("spaces").who, "");
    assert_eq!(look("accent").who, "ÉV");
    assert_eq!(look("sharp_s").who, "SS");
    // Cut in UTF-16 units as the old app does: half an emoji reads as the replacement character.
    assert_eq!(look("emoji_words").who, "\u{fffd}L");
    assert_eq!(look("emoji_pair").who, "😀");
    assert_eq!(
        (
            look("gone").who,
            look("gone").face,
            look("gone").name,
            look("gone").about
        ),
        (String::new(), Face::Other, String::new(), String::new())
    );
    assert_eq!(
        (
            look("missing_you").who,
            look("missing_you").face,
            look("missing_you").name
        ),
        (String::new(), Face::Other, "You".into())
    );
}

/// `.avatar--claude` uses `color-mix(in srgb, var(--wait) 16%, transparent)`.
#[test]
fn claude_wash_matches_browser_color_mix() {
    assert_eq!(colour(Theme::light().claude_wash()), "168 86 15 0.16");
    assert_eq!(colour(Theme::dark().claude_wash()), "224 149 79 0.16");
}

#[test]
fn chip_button_node_and_mention_behave_like_the_old_markup() {
    use super::controls;
    use rune::{El, col};

    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        let many = [(Need::Input, 1); 6];
        col()
            .w(288.)
            .gap(t.sp_2)
            .child(
                icons::format(Format::Mention)
                    .key("mention-ink")
                    .color(t.ink),
            )
            .child(marks::chip_button("cb-plain", "Document"))
            .child(marks::chip_button("cb-labelled", "Document").label("Open document"))
            .child(
                col()
                    .w(60.)
                    .child(marks::chip_button("cb-narrow", "Two long words here"))
                    .child(marks::chip(Chip::Plain, "Two long words here").key("chip-narrow")),
            )
            .child(marks::node(
                "nd-need",
                Node {
                    mark: NodeMark::Need(Need::Input),
                    title: "Pick the plan names",
                    words: "Needs input",
                    pressed: Some(false),
                    inside: &[(Need::Input, 2), (Need::Review, 1)],
                    away: &["after Write the launch note", "Publish comes after"],
                    hidden: Some(3),
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-more",
                Node {
                    mark: NodeMark::Done,
                    title: "4 earlier, done",
                    words: "Show them",
                    more: true,
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-pp",
                Node {
                    mark: NodeMark::Half,
                    title: "Path pressed",
                    words: "Sub",
                    path: true,
                    pressed: Some(true),
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-ph",
                Node {
                    mark: NodeMark::Half,
                    title: "Head pressed",
                    words: "Sub",
                    head: true,
                    pressed: Some(true),
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-pd",
                Node {
                    mark: NodeMark::Done,
                    title: "Done pressed",
                    words: "Sub",
                    done: true,
                    pressed: Some(true),
                    ..Node::default()
                },
            ))
            .child(
                marks::node(
                    "nd-dis",
                    Node {
                        title: "Disabled",
                        words: "Sub",
                        pressed: Some(false),
                        ..Node::default()
                    },
                )
                .disabled(true),
            )
            .child(marks::node(
                "nd-longword",
                Node {
                    title: "Supercalifragilisticexpialidocious1234567890abcdefghij",
                    words: "Sub",
                    hidden: Some(3),
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-longaway",
                Node {
                    title: "Short",
                    words: "Sub",
                    away: &["after A very long task name that definitely wraps across two or more lines inside this chip"],
                    ..Node::default()
                },
            ))
            .child(marks::node(
                "nd-many",
                Node {
                    title: "Many",
                    words: "Longer status words here",
                    inside: &many,
                    ..Node::default()
                },
            ))
    }

    let t = Theme::light();
    let mut rt = Runtime::new((), view, (288., 1200.), Env::new(false, 2.));
    rt.frame(0.);

    // Caller `.color(...)` works on `Format::Mention`.
    let mention = rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with("/mention-ink"))
        .unwrap();
    assert_eq!(mention.text_color, Some(t.ink));

    // Narrow chip_button and chip wrap; stacked hover text matches resting box height.
    let elems = rt.elements();
    let by_key = |k: &str| elems.iter().find(|e| e.path.ends_with(k)).unwrap();
    let cb_narrow = by_key("/cb-narrow");
    assert!(
        cb_narrow.rect[3] > 40.,
        "expected wrapped chip_button: {:?}",
        cb_narrow.rect
    );
    let cb_texts: Vec<_> = elems
        .iter()
        .filter(|e| e.path.starts_with(&format!("{}/", cb_narrow.path)) && e.text.is_some())
        .collect();
    assert_eq!(cb_texts.len(), 2);
    assert!((cb_texts[0].rect[3] - cb_texts[1].rect[3]).abs() < 0.5);
    assert!(by_key("/chip-narrow").rect[3] > 40.);

    // Pressed combinations all take surface fill and ink border.
    for key in ["/nd-pp", "/nd-ph", "/nd-pd"] {
        let el = by_key(key);
        assert_eq!(el.fill, t.surface, "{key} fill");
        assert_eq!(el.border_color, Some(t.ink), "{key} border");
    }

    // Long unbreakable word keeps `3 ›` on one line without wrapping.
    let lw = by_key("/nd-longword");
    let kids = elems
        .iter()
        .find(|e| e.path.starts_with(&format!("{}/", lw.path)) && e.text.as_deref() == Some("3 ›"))
        .unwrap();
    assert!(
        kids.rect[3] < 20.,
        "nd-kids should not wrap: {:?}",
        kids.rect
    );

    // Long `away` text wraps inside the 288 pt chip instead of overflowing.
    let la = by_key("/nd-longaway");
    let away_text = elems
        .iter()
        .find(|e| {
            e.path.starts_with(&format!("{}/", la.path))
                && e.text.as_deref().is_some_and(|s| s.starts_with("after "))
        })
        .unwrap();
    assert!(
        away_text.rect[2] <= 240. && away_text.rect[3] > 32.,
        "la={:?} away_text={:?}",
        la.rect,
        away_text.rect
    );

    // Many inside counts wrap inside the 288 pt chip.
    assert!(by_key("/nd-many").rect[3] > 65.);

    // Accessibility tree: chip_button reads once; node hides .nd-mark and reads all visible text.
    let tree = rt.accessibility_tree();
    let by_id: HashMap<_, _> = tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let find_a11y = |key: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(key))
            .map(|(id, n)| (*id, n))
            .unwrap()
    };
    let collect_words = |root_id| {
        let mut out = Vec::new();
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            let n = by_id[&id];
            if id != root_id {
                if let Some(v) = n.value() {
                    out.push(v.to_owned());
                } else if let Some(l) = n.label() {
                    out.push(l.to_owned());
                }
            }
            for &c in n.children().iter().rev() {
                stack.push(c);
            }
        }
        out
    };

    let (cb_id, cb_node) = find_a11y("cb-plain");
    assert_eq!(cb_node.role(), Role::Button);
    assert_eq!(cb_node.label(), Some("Document"));
    assert!(collect_words(cb_id).is_empty());

    let (cbl_id, cbl_node) = find_a11y("cb-labelled");
    assert_eq!(cbl_node.label(), Some("Open document"));
    assert_eq!(collect_words(cbl_id), ["Document"]);

    let (need_id, need_node) = find_a11y("nd-need");
    assert_eq!(need_node.role(), Role::Button);
    assert_eq!(need_node.label(), None);
    assert_eq!(need_node.toggled(), Some(Toggled::False));
    assert_eq!(
        collect_words(need_id),
        [
            "Pick the plan names",
            "Needs input",
            "2",
            "1",
            "after Write the launch note",
            "Publish comes after",
            "3 ›",
        ]
    );

    let (more_id, more_node) = find_a11y("nd-more");
    assert_eq!(more_node.role(), Role::Button);
    assert_eq!(more_node.toggled(), None);
    assert_eq!(collect_words(more_id), ["4 earlier, done", "Show them"]);

    assert_eq!(find_a11y("nd-pp").1.toggled(), Some(Toggled::True));
    assert!(find_a11y("nd-dis").1.is_disabled());
}

/// app.css `.chips button` is a flex item: it shrinks to the line and its words wrap inside it.
#[test]
fn a_long_choice_wraps_inside_its_line() {
    use super::controls;
    use rune::{El, col};

    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        let t = apply(Look::Light, false, false);
        controls::defaults(cx, t);
        let long = "Customer support agent for the northern region of Europe";
        let narrow = col()
            .w(200.)
            .child(
                controls::chips()
                    .child(controls::chip("c-short", "Monday", false))
                    .child(controls::chip("c-next", "Tuesday", true))
                    .child(controls::chip("c-again", "Monday", false))
                    .child(controls::chip("c-long", long, false))
                    .child(controls::chip_button("c-button", long))
                    .child(controls::chip(
                        "c-word",
                        "Supercalifragilisticexpialidocious1234567890",
                        false,
                    )),
            )
            .child(controls::chip("c-free", "Monday", false).self_start());
        col().child(narrow)
    }

    let mut rt = Runtime::new((), view, (600., 400.), Env::new(false, 2.));
    rt.frame(0.);
    let elems = rt.elements();
    let by_key = |k: &str| elems.iter().find(|e| e.path.ends_with(k)).unwrap();

    for key in ["/c-long", "/c-button"] {
        let chip = by_key(key);
        assert!(chip.rect[2] <= 200., "{key} {:?}", chip.rect);
        assert!(chip.rect[3] > 28., "{key} {:?}", chip.rect);
        let words = elems
            .iter()
            .find(|e| e.path.starts_with(&format!("{}/", chip.path)) && e.text.is_some())
            .unwrap();
        assert!(words.rect[2] <= chip.rect[2], "{key} {:?}", words.rect);
        assert!(words.rect[3] < chip.rect[3], "{key} {:?}", words.rect);
    }
    // A short chip keeps its size.
    assert_eq!(by_key("/c-short").rect[2..], by_key("/c-free").rect[2..]);
    let short = by_key("/c-short").rect;
    assert_eq!(by_key("/c-next").rect[1], short[1]);
    let again = by_key("/c-again").rect;
    assert!(again[1] > short[1]);
    assert_eq!(again[2..], short[2..]);
    // The border and padding enclose even a word wider than the line.
    let word = by_key("/c-word");
    let inside = elems
        .iter()
        .find(|e| e.path.starts_with(&format!("{}/", word.path)) && e.text.is_some())
        .unwrap();
    let t = theme();
    let padding = t.sp_2 + t.line_w;
    assert!(inside.rect[2] > 200., "{:?}", inside.rect);
    assert!((word.rect[2] - inside.rect[2] - 2. * padding).abs() < 0.1);
    assert!((inside.rect[0] - word.rect[0] - padding).abs() < 0.1);
    assert!(inside.rect[3] < 20., "{:?}", inside.rect);
}
