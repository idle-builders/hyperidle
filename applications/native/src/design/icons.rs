//! Every svg of the old app, one function each: the same path data, strokes and sizes, in the
//! colour the old css gives it. A caller sets `.color(…)` where its css differs.
//! The waits graph's lines (Shift.tsx `.waits`) belong to the graph itself.

use super::theme;
use rune::{Align, El, Icon, el, icon, text};

/// An icon on its viewBox of `$view`, with what the old `<svg>` hands its shapes.
macro_rules! svg {
    ($name:ident, $view:literal, $paint:literal, $body:literal) => {
        static $name: Icon = Icon {
            name: concat!("hyperidle-", stringify!($name)),
            view: $view,
            body: concat!("<g ", $paint, ">", $body, "</g>"),
        };
    };
}

// NeedIcon.tsx
svg!(
    NEED_INPUT,
    16.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round""#,
    r#"<circle cx="8" cy="8" r="6.6"/><path d="M6.2 6.3a1.85 1.85 0 1 1 2.7 1.65c-.55.3-.9.65-.9 1.3"/><circle cx="8" cy="11.3" r="0.6" fill="currentColor"/>"#
);
svg!(
    NEED_REVIEW,
    16.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round""#,
    r#"<path d="M1.5 8s2.4-4.3 6.5-4.3S14.5 8 14.5 8s-2.4 4.3-6.5 4.3S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="1.8"/>"#
);

// FormatBar.tsx
macro_rules! format_svg {
    ($name:ident, $body:literal) => {
        svg!(
            $name,
            16.0,
            r#"fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round""#,
            $body
        );
    };
}
format_svg!(HEADING, r#"<path d="M3.5 3v10M12.5 3v10M3.5 8h9"/>"#);
format_svg!(
    LIST,
    r#"<path d="M6.5 4h7.5M6.5 8h7.5M6.5 12h7.5"/><circle cx="2.75" cy="4" r="0.9" fill="currentColor" stroke="none"/><circle cx="2.75" cy="8" r="0.9" fill="currentColor" stroke="none"/><circle cx="2.75" cy="12" r="0.9" fill="currentColor" stroke="none"/>"#
);
format_svg!(
    CHECKLIST,
    r#"<rect x="1.75" y="2.25" width="4" height="4" rx="1"/><path d="M2.9 4.3l.8.8 1.3-1.5"/><rect x="1.75" y="9.75" width="4" height="4" rx="1"/><path d="M8.5 4.25h5.5M8.5 11.75h5.5"/>"#
);
format_svg!(
    TABLE,
    r#"<rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5"/><path d="M1.75 6.5h12.5M6.25 2.75v10.5M10.25 2.75v10.5"/>"#
);
format_svg!(
    QUOTE,
    r#"<path d="M3 3v10M6.5 5h7.5M6.5 8h7.5M6.5 11h4.5"/>"#
);
format_svg!(
    CODE,
    r#"<path d="M5.5 4.5L2 8l3.5 3.5M10.5 4.5L14 8l-3.5 3.5"/>"#
);
format_svg!(
    BOLD,
    r#"<path d="M4.5 2.75h4.25a2.6 2.6 0 0 1 0 5.2H4.5zM4.5 7.95h5a2.65 2.65 0 0 1 0 5.3h-5z" stroke-width="1.9"/>"#
);
format_svg!(
    ITALIC,
    r#"<path d="M7 2.75h5.5M3.5 13.25H9M9.75 2.75l-3.5 10.5"/>"#
);
format_svg!(
    LINK,
    r#"<path d="M6.9 9.1a2.6 2.6 0 0 0 3.7 0l2.1-2.1a2.6 2.6 0 0 0-3.7-3.7l-.7.7M9.1 6.9a2.6 2.6 0 0 0-3.7 0L3.3 9a2.6 2.6 0 0 0 3.7 3.7l.7-.7"/>"#
);

// Think.tsx and Sidebar.tsx
svg!(
    CHEVRON,
    12.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round""#,
    r#"<path d="M3 4.5l3 3 3-3"/>"#
);
svg!(
    BUBBLE,
    16.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.4""#,
    r#"<path d="M3 2.5h10a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1H7.5L4.5 14v-3H3a1 1 0 0 1-1-1V3.5a1 1 0 0 1 1-1z" stroke-linejoin="round"/>"#
);
svg!(
    TEAM,
    14.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round""#,
    r#"<path d="M5 6.2a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM1.5 12c0-2 1.6-3.5 3.5-3.5S8.5 10 8.5 12M9.6 6.4a1.7 1.7 0 1 0 0-3.4M10.4 8.6c1.3.3 2.1 1.6 2.1 3.4"/>"#
);
svg!(
    ARCHIVE,
    14.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round" stroke-linejoin="round""#,
    r#"<path d="M2 3h10v2.2H2zM3 5.2v6.3h8V5.2M5.5 7.8h3"/>"#
);
svg!(
    DOCUMENT,
    14.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round""#,
    r#"<path d="M3 1.5h5l3 3v8H3z M8 1.5v3h3"/>"#
);
svg!(
    BELL,
    16.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round""#,
    r#"<path d="M4 11V7a4 4 0 0 1 8 0v4l1 1.5H3zM6.5 14h3"/>"#
);

// Shift.tsx
macro_rules! thing_svg {
    ($name:ident, $body:literal) => {
        svg!(
            $name,
            16.0,
            r#"fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round""#,
            $body
        );
    };
}
thing_svg!(
    THING_DOCUMENT,
    r#"<path d="M4 1.75h5.5l2.5 2.5v10H4zM9.5 1.75v2.5H12"/>"#
);
thing_svg!(
    THING_APP,
    r#"<rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5"/><path d="M1.75 5.75h12.5M4 4.25h.01M5.75 4.25h.01"/>"#
);
thing_svg!(
    THING_QUESTION,
    r#"<path d="M6 6.2a2 2 0 1 1 2.9 1.8c-.6.3-.9.7-.9 1.4"/><circle cx="8" cy="12" r="0.6" fill="currentColor"/>"#
);
thing_svg!(
    THING_REVIEW,
    r#"<path d="M1.5 8s2.4-4.3 6.5-4.3S14.5 8 14.5 8s-2.4 4.3-6.5 4.3S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="1.8"/>"#
);
// Its viewBox is 18 × 8: moved down to the middle of a square one.
svg!(
    WAIT,
    18.0,
    r#"fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" transform="translate(0 5)""#,
    r#"<path d="M1 4h12" stroke-dasharray="2 3"/><path d="M12 1l4 3-4 3"/>"#
);

/// Where a person is needed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Need {
    Input,
    Review,
}

/// A formatted piece of writing, in the format bar's order.
#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Heading,
    List,
    Checklist,
    Table,
    Quote,
    Code,
    Bold,
    Italic,
    Link,
    Mention,
}

/// The kind of something attached to a task.
#[derive(Clone, Copy, PartialEq)]
pub enum Thing {
    Document,
    App,
    Question,
    Review,
}

pub fn need(kind: Need, size: f32) -> El {
    let art = match kind {
        Need::Input => &NEED_INPUT,
        Need::Review => &NEED_REVIEW,
    };
    icon(art, size).color(theme().need)
}

pub fn format(kind: Format) -> El {
    let ink = theme().ink_2; // app.css .fmt-b
    let art = match kind {
        Format::Heading => &HEADING,
        Format::List => &LIST,
        Format::Checklist => &CHECKLIST,
        Format::Table => &TABLE,
        Format::Quote => &QUOTE,
        Format::Code => &CODE,
        Format::Bold => &BOLD,
        Format::Italic => &ITALIC,
        Format::Link => &LINK,
        Format::Mention => return mention(),
    };
    icon(art, 16.).color(ink) // FormatBar.tsx FormatIcon
}

/// The "@" is text in the old svg: 13 px, 600, centred, its baseline 12 down.
fn mention() -> El {
    let t = theme();
    let mut font = t.t_label;
    font.size = 13.; // FormatBar.tsx SHAPES.mention
    font.weight = 600.; // FormatBar.tsx SHAPES.mention
    font.line_height = 15.; // FormatBar.tsx SHAPES.mention
    text("@")
        .size(16., 16.) // FormatBar.tsx FormatIcon
        .align(Align::Center)
        .font(font)
        .color(t.ink_2)
}

// The two strokes of the browser's ✕ in .in-x.
svg!(
    REMOVE_TIME,
    10.0,
    r#"stroke="currentColor" stroke-width="0.9""#,
    r#"<path d="M1.1 1.1L8.9 8.9M8.9 1.1L1.1 8.9"/>"#
);
pub fn remove_time() -> El {
    icon(&REMOVE_TIME, 10.).color(theme().ink_3)
}

/// The arrow of a menu's button, `.team-btn` and `.for-btn`.
pub fn chevron() -> El {
    icon(&CHEVRON, 12.).color(theme().ink_3) // app.css .team-btn svg
}

pub fn bubble() -> El {
    icon(&BUBBLE, 14.).color(theme().ink_2) // Think.tsx Bubble
}

pub fn team() -> El {
    icon(&TEAM, 14.).color(theme().ink_3) // app.css .doc-ic
}

pub fn archive() -> El {
    icon(&ARCHIVE, 13.).color(theme().ink_3) // app.css .nrow-act-ic
}

pub fn document() -> El {
    icon(&DOCUMENT, 14.).color(theme().ink_3) // app.css .doc-ic
}

pub fn bell() -> El {
    icon(&BELL, 16.).color(theme().ink_2) // app.css .bell svg
}

pub fn thing(kind: Thing) -> El {
    let art = match kind {
        Thing::Document => &THING_DOCUMENT,
        Thing::App => &THING_APP,
        Thing::Question => &THING_QUESTION,
        Thing::Review => &THING_REVIEW,
    };
    icon(art, 14.).color(theme().ink_3) // app.css .att-ic
}

/// The dashed arrow of a wait, small.
pub fn wait() -> El {
    el().size(18., 8.) // app.css .nd-wait
        .a11y_hidden()
        .child(
            icon(&WAIT, 18.) // app.css .nd-wait
                .color(theme().ink_3)
                .absolute(0., -5.), // app.css .nd-wait
        )
}
