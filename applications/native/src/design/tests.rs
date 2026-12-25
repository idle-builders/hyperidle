use super::{FONT_MONO, FONT_UI, Look, Theme, apply, gallery, theme};
use rune::{Color, ColorScheme, Env, Runtime, Shadow, TextStyle};
use std::collections::BTreeMap;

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
    assert_eq!(Look::Light.scheme(), ColorScheme::Light);
    assert_eq!(Look::Dark.scheme(), ColorScheme::Dark);
    assert_eq!(Look::System.scheme(), ColorScheme::System);
    // The gallery's buttons change the look, save it, and update the window scheme.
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
    // Choosing Dark overrides the system and requests Dark window chrome.
    let (x, y) = rt.find("Dark").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(4. / 60.);
    assert_eq!(Look::load(&profile), Look::Dark);
    assert_eq!(colour(theme().canvas), colour(Theme::dark().canvas));
    assert_eq!(rt.host.window_color_scheme, Some(ColorScheme::Dark));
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
    assert!(elem(&rt, "g-tall").rect[3] > 220. && tall_box.scroll_axes[1]);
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
