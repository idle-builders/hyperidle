//! Every token of the old app's tokens.css: the only file with raw values. `tokens.tsv` holds
//! what the browser computes for that file, and the tests compare the two.

use rune::{Color, Family, Shadow, TextStyle};

/// The font stacks Rune draws with: the embedded cuts' own family names, followed by the
/// fallbacks the old app's CSS gives. On macOS, System Font, Hiragino Sans and Lucida Grande
/// come ahead of Apple Symbols so UI marks (`↵`, `◐`, `✎`, `↳`) match the browser's fallback.
pub const FONT_UI: &str = r#""Space Grotesk Light", "System Font", "Hiragino Sans", "Lucida Grande", system-ui, -apple-system, sans-serif"#;
pub const FONT_MONO: &str = r#""Space Mono", ui-monospace, SFMono-Regular, monospace"#;

/// app.css .chg-l, .chg-s and .chg--off.
pub const CHANGE_LINE_PADDING: f32 = 3.;
pub const CHANGE_SIGN_WIDTH: f32 = 18.;
pub const CHANGE_SIGN_WEIGHT: f32 = 600.;
pub const DISMISSED_OPACITY: f32 = 0.55;

/// The browser's own `::placeholder` grey, light and dark: the old app's fields never set one.
pub fn placeholder() -> Color {
    Color::srgb(0x757575)
}

/// The browser's own disabled-free checkbox, which the old app's checklists never restyle:
/// white with a grey edge, or its blue with a white tick. The same in light and dark.
pub mod checkbox {
    use rune::Color;

    pub fn blue() -> Color {
        Color::srgb(0x0075ff)
    }
    pub fn white() -> Color {
        Color::srgb(0xffffff)
    }
    pub fn edge() -> Color {
        Color::srgb(0x767676)
    }
}

/// Chromium's time indicator stays black in either appearance.
pub fn time_indicator() -> Color {
    Color::BLACK
}

/// Chromium's marker under a misspelled word, the same in light and dark.
pub fn spelling() -> rune::Color {
    rune::Color::srgb(0xff3b30).alpha(0.75)
}

/// prosemirror-gapcursor's line: black in light and dark.
pub fn gap_caret() -> rune::Color {
    rune::Color::BLACK
}

/// The browser's own `<hr>`: the two greys of its sunken border.
pub fn rule() -> [Color; 2] {
    [Color::srgb(0x9a9a9a), Color::srgb(0xeeeeee)]
}

/// app.css .pal-in and .pal-askrow-ic.
pub fn find_input() -> TextStyle {
    TextStyle::new(17., 400.).lh(1.4)
}

pub fn find_arrow(body: TextStyle) -> TextStyle {
    TextStyle {
        weight: 700.,
        ..body
    }
}

/// splash.html `.status`: 13px of the Mac's own font at its natural line height.
pub fn splash_status() -> TextStyle {
    TextStyle::new(13., 400.)
        .lh(16.)
        .tracking(0.108)
        .family(Family::Named("System Font"))
}

#[derive(Clone, Copy)]
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub struct Theme {
    pub sp_1: f32,
    pub sp_2: f32,
    pub sp_3: f32,
    pub sp_4: f32,
    pub sp_5: f32,
    pub sp_6: f32,
    pub sp_7: f32,
    pub sp_8: f32,
    pub sp_9: f32,
    pub r_lg: f32,
    pub r: f32,
    pub r_sm: f32,
    pub line_w: f32,
    pub w_queue: f32,
    /// In widths of the digit zero, as CSS `ch`. See [`Theme::measure`].
    pub w_measure: f32,
    /// Seconds.
    pub dur_tap: f32,
    /// The control points of a cubic Bézier.
    pub ease: [f32; 4],
    pub scrim: Color,
    pub sh_1: [Shadow; 1],
    pub sh_2: [Shadow; 2],
    pub sh_3: [Shadow; 2],
    pub t_title: TextStyle,
    pub t_lead: TextStyle,
    pub t_body: TextStyle,
    pub t_strong: TextStyle,
    pub t_label: TextStyle,
    pub t_meta: TextStyle,
    pub t_metric: TextStyle,
    pub t_data: TextStyle,
    pub canvas: Color,
    pub surface: Color,
    pub sunk: Color,
    pub ink: Color,
    pub ink_2: Color,
    pub ink_3: Color,
    pub line: Color,
    pub line_strong: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub accent_edge: Color,
    pub need: Color,
    pub need_wash: Color,
    pub need_edge: Color,
    pub hit: Color,
    pub live: Color,
    pub wait: Color,
    pub mark: Color,
    pub mark_line: Color,
    pub diff_out: Color,
    pub diff_out_ink: Color,
    pub diff_in: Color,
    pub diff_in_ink: Color,
    pub glass: Color,
    pub glass_edge: Color,
    pub glass_hi: Color,
    /// Blur (Gaussian sigma) and saturation behind glass; none when glass is solid.
    pub glass_blur: Option<(f32, f32)>,
}

/// The parts of a theme that light and dark share, filled with the given colours.
struct Mode {
    canvas: u32,
    surface: u32,
    sunk: u32,
    ink: u32,
    ink_2: u32,
    ink_3: u32,
    line: u32,
    line_strong: u32,
    accent: u32,
    need: u32,
    hit: Color,
    live: u32,
    wait: u32,
    mark: Color,
    mark_line: u32,
    diff_out: u32,
    diff_out_ink: u32,
    diff_in: u32,
    diff_in_ink: u32,
    glass_hi: Color,
    sh_1: [Shadow; 1],
    sh_2: [Shadow; 2],
}

fn rgb(hex: u32, alpha: f32) -> Color {
    Color::srgb(hex).alpha(alpha)
}

fn drop_shadow(y: f32, blur: f32, color: Color) -> Shadow {
    Shadow {
        y,
        blur,
        color,
        ..Shadow::default()
    }
}

impl Theme {
    /// app.css .mail-meta b, .kpi-delta, .pop-who and .qa-title.
    pub fn semibold(style: TextStyle) -> TextStyle {
        TextStyle {
            weight: 600.,
            ..style
        }
    }

    /// The browser's unstyled h4 on a run's page.
    pub fn heading(&self) -> TextStyle {
        TextStyle {
            weight: 700.,
            ..self.t_body
        }
    }

    /// app.css .kpi b sets the metric to 1.5rem with unit line height.
    pub fn kpi(&self) -> TextStyle {
        TextStyle {
            size: 24.,
            line_height: 24.,
            ..self.t_metric
        }
    }

    pub fn light() -> Theme {
        Self::of(Mode {
            canvas: 0xfaf8f4,
            surface: 0xffffff,
            sunk: 0xf2efe9,
            ink: 0x1b1a17,
            ink_2: 0x4b4741,
            ink_3: 0x7a746b,
            line: 0xe5e0d7,
            line_strong: 0xd3ccbf,
            accent: 0x2f6d4f,
            need: 0x7a6000,
            hit: rgb(0xfcee0a, 0.42),
            live: 0x2f6d4f,
            wait: 0xa8560f,
            mark: rgb(0xdebc61, 0.6),
            mark_line: 0xcfb36a,
            diff_out: 0xfbe6e2,
            diff_out_ink: 0xb3392b,
            diff_in: 0xe1f0e3,
            diff_in_ink: 0x2f6d4f,
            glass_hi: rgb(0xffffff, 0.7),
            sh_1: [drop_shadow(1., 2., rgb(0x1c1a17, 0.06))],
            sh_2: [
                drop_shadow(2., 4., rgb(0x1c1a17, 0.06)),
                drop_shadow(8., 20., rgb(0x1c1a17, 0.07)),
            ],
        })
    }

    pub fn dark() -> Theme {
        Self::of(Mode {
            canvas: 0x141310,
            surface: 0x1d1b16,
            sunk: 0x100f0c,
            ink: 0xf5f1e8,
            ink_2: 0xc9c3b6,
            ink_3: 0x918b7f,
            line: 0x2e2b24,
            line_strong: 0x423d33,
            accent: 0x6fbc92,
            need: 0xfcee0a,
            hit: rgb(0xfcee0a, 0.24),
            live: 0x6fbc92,
            wait: 0xe0954f,
            mark: rgb(0x746134, 0.6),
            mark_line: 0x8a7440,
            diff_out: 0x3b201c,
            diff_out_ink: 0xf0897c,
            diff_in: 0x1c2f24,
            diff_in_ink: 0x6fbc92,
            glass_hi: rgb(0xffffff, 0.06),
            sh_1: [drop_shadow(1., 2., rgb(0x000000, 0.3))],
            sh_2: [
                drop_shadow(4., 14., rgb(0x000000, 0.36)),
                drop_shadow(1., 2., rgb(0x000000, 0.3)),
            ],
        })
    }

    fn of(m: Mode) -> Theme {
        let solid = |hex| Color::srgb(hex);
        let style = |size, weight, line| TextStyle::new(size, weight).lh(line);
        Theme {
            sp_1: 4.,
            sp_2: 8.,
            sp_3: 12.,
            sp_4: 16.,
            sp_5: 20.,
            sp_6: 28.,
            sp_7: 40.,
            sp_8: 56.,
            sp_9: 80.,
            r_lg: 12.,
            r: 8.,
            r_sm: 6.,
            line_w: 1.,
            w_queue: 348.,
            w_measure: 72.,
            dur_tap: 0.12,
            ease: [0.2, 0., 0., 1.],
            scrim: rgb(0x14120f, 0.28),
            sh_1: m.sh_1,
            sh_2: m.sh_2,
            sh_3: [
                drop_shadow(24., 60., rgb(0x14120f, 0.22)),
                drop_shadow(2., 6., rgb(0x14120f, 0.08)),
            ],
            t_title: style(20., 600., 26.),
            t_lead: style(16., 400., 25.6),
            t_body: style(15., 400., 24.),
            t_strong: style(15., 550., 21.75),
            t_label: style(12., 500., 16.2),
            t_meta: style(12., 400., 16.2),
            t_metric: style(28., 600., 28.),
            t_data: style(13., 400., 18.2).mono(),
            canvas: solid(m.canvas),
            surface: solid(m.surface),
            sunk: solid(m.sunk),
            ink: solid(m.ink),
            ink_2: solid(m.ink_2),
            ink_3: solid(m.ink_3),
            line: solid(m.line),
            line_strong: solid(m.line_strong),
            accent: solid(m.accent),
            accent_soft: rgb(m.accent, 0.10),
            accent_edge: rgb(m.accent, 0.32),
            need: solid(m.need),
            need_wash: rgb(m.need, 0.09),
            need_edge: rgb(m.need, 0.32),
            hit: m.hit,
            live: solid(m.live),
            wait: solid(m.wait),
            mark: m.mark,
            mark_line: solid(m.mark_line),
            diff_out: solid(m.diff_out),
            diff_out_ink: solid(m.diff_out_ink),
            diff_in: solid(m.diff_in),
            diff_in_ink: solid(m.diff_in_ink),
            glass: rgb(m.surface, 0.72),
            glass_edge: rgb(m.ink, 0.10),
            glass_hi: m.glass_hi,
            glass_blur: Some((16., 1.4)),
        }
    }

    /// The same theme for a person who asks the system to reduce transparency.
    pub fn without_transparency(self) -> Theme {
        Theme {
            glass: self.surface,
            glass_blur: None,
            ..self
        }
    }

    /// The reading width for text set in `style`, in points.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn measure(&self, style: TextStyle) -> f32 {
        rune::text::measure("0", &[], style, None).0 * self.w_measure
    }

    /// A highlight that is painted and not seen, for the layout to say where its words are.
    pub fn unseen(&self) -> Color {
        self.accent.alpha(0.001)
    }

    /// app.css `.avatar--claude`: 16% of the wait colour over what is behind it.
    pub fn claude_wash(&self) -> Color {
        self.wait.alpha(0.16)
    }

    /// `inset 0 1px 0 var(--glass-hi)`, app.css `.btn--accent`.
    pub fn inset_hi(&self) -> Shadow {
        Shadow {
            y: self.line_w,
            color: self.glass_hi,
            inset: true,
            ..Shadow::default()
        }
    }

    /// `inset 2px 0 0 var(--diff-in-ink)`, app.css `.chg-in textarea:focus`'s line.
    pub fn inset_typed(&self) -> Shadow {
        Shadow {
            x: 2. * self.line_w,
            color: self.diff_in_ink,
            inset: true,
            ..Shadow::default()
        }
    }
}
