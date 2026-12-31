//! The small marks of the old app, one function each: metadata text, chips, avatars, dots, the
//! need icon and the work chip. [`sender_looks`] says how a thread shows each sender.

use super::controls::pressable;
pub use super::icons::Need;
use super::{icons, theme};
use hyperidle_domain::js_space;
use rune::{Align, Anim, El, TextDecoration, col, el, row, text};
use std::collections::HashMap;

/// What the old app knows about one sender.
#[derive(Default)]
pub struct Sender<'a> {
    pub name: &'a str,
    pub human: bool,
    pub run: bool,
    pub status: Option<&'a str>,
    pub program: Option<&'a str>,
    pub discipline: Option<&'a str>,
}

impl Sender<'_> {
    /// Tasks given to this one start by themselves.
    pub fn runs_tasks(&self) -> bool {
        self.run && self.status != Some("retired")
    }
}

/// Which colours an avatar takes, app.css `.avatar--*`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Face {
    Person,
    Claude,
    Codex,
    Other,
}

#[derive(Debug, PartialEq)]
pub struct SenderLook {
    /// What the avatar reads.
    pub who: String,
    pub face: Face,
    pub name: String,
    /// A run's discipline, and "ended" once it is retired.
    pub about: String,
}

/// senders.ts `senderLooks`.
pub fn sender_looks<'a>(
    sender_ids: &[&'a str],
    people: &'a HashMap<&'a str, Sender<'a>>,
    you: &'a str,
) -> impl Fn(&str) -> SenderLook + 'a {
    let mut runs: HashMap<&str, Vec<&str>> = HashMap::new();
    for &id in sender_ids {
        if let Some(p) = people.get(id).filter(|p| p.run) {
            let same = runs.entry(p.name).or_default();
            if !same.contains(&id) {
                same.push(id);
            }
        }
    }
    move |id| {
        let p = people.get(id);
        let run = p.filter(|p| p.run);
        let name = p.map_or("", |p| p.name);
        let number = run
            .and_then(|_| runs.get(name))
            .filter(|same| same.len() > 1)
            .map(|same| {
                same.iter()
                    .position(|&other| other == id)
                    .map_or(0, |i| i + 1)
            });
        let program = run.and_then(|p| p.program).filter(|p| !p.is_empty());
        SenderLook {
            who: program.map_or_else(|| initials(name), program_mark),
            face: match program {
                _ if p.is_some_and(|p| p.human) => Face::Person,
                Some("claude") => Face::Claude,
                Some("codex") => Face::Codex,
                _ => Face::Other,
            },
            name: match number {
                _ if id == you => "You".to_owned(),
                Some(n) => format!("{name} #{n}"),
                None => name.to_owned(),
            },
            about: run.map_or_else(String::new, |p| {
                [
                    p.discipline,
                    (p.status == Some("retired")).then_some("ended"),
                ]
                .into_iter()
                .flatten()
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
            }),
        }
    }
}

/// sidebar-lists.ts `initials`: a first and last initial, or the first two letters of one word.
pub fn initials(name: &str) -> String {
    let mut words = name.split(js_space).filter(|word| !word.is_empty());
    let first = words.next().unwrap_or("");
    let mut others = words.peekable();
    if others.peek().is_none() {
        two_letters(first.encode_utf16())
    } else {
        two_letters(
            std::iter::once(first)
                .chain(others)
                .filter_map(|word| word.encode_utf16().next()),
        )
    }
}

/// sidebar-lists.ts `programMark`.
pub fn program_mark(program: &str) -> String {
    match program {
        "claude" => "CL".to_owned(),
        "codex" => "CX".to_owned(),
        other => two_letters(other.encode_utf16()),
    }
}

/// The old app cuts in UTF-16 units, so half an emoji reads as the replacement character.
fn two_letters(units: impl Iterator<Item = u16>) -> String {
    String::from_utf16_lossy(&units.take(2).collect::<Vec<_>>()).to_uppercase()
}

/// Text in a row, shrinking as far as the old flex item did (`min-width: auto`): to its longest
/// word, not to nothing.
pub fn flex_words(el: El, words: &str, font: rune::TextStyle) -> El {
    el.wrap().shrink().min_w(longest_word(words, font))
}

/// The width the old flex item stopped at.
pub fn longest_word(words: &str, font: rune::TextStyle) -> f32 {
    words
        .split_whitespace()
        .map(|word| rune::text::measure(word, &[], font, None).0)
        .fold(0., f32::max)
}

/// app.css `.meta`.
pub fn meta(words: impl Into<String>) -> El {
    let t = theme();
    text(words.into()).font(t.t_meta).color(t.ink_3).wrap()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Chip {
    Plain,
    Flag,
    /// A kind or a settled state: a plain word, not a box.
    Quiet,
    App,
}

/// app.css `.chip`.
pub fn chip(kind: Chip, words: &str) -> El {
    let t = theme();
    let ink = match kind {
        Chip::Plain | Chip::Quiet => t.ink_2,
        Chip::Flag => t.need,
        Chip::App => t.accent,
    };
    let chip = chip_box(row(), kind).child(
        text(words.to_owned())
            .font(t.t_label)
            .color(ink)
            .wrap()
            .shrink(),
    );
    // app.css leaves a chip to shrink like any flex item, so a narrow row wraps its words. Rune
    // would shrink one word past its own width too, which a browser never does.
    if words.contains(' ') {
        chip.shrink()
    } else {
        chip
    }
}

/// app.css `button.chip--quiet`: underlined while pointed at.
pub fn chip_button(key: impl Into<String>, words: &str) -> El {
    let t = theme();
    let underline = TextDecoration::underline(0..words.len());
    let label = |color, hover| {
        text(words.to_owned())
            .font(t.t_label)
            .color(color)
            .align(Align::Center)
            .wrap()
            .shrink()
            .group_color(hover)
            .group_motion(Anim::INSTANT, Anim::INSTANT)
    };
    let none = t.ink.alpha(0.);
    // The underlined words lie over the plain ones and only show under the pointer.
    chip_box(pressable(key, words), Chip::Quiet)
        .hover_group_pointer()
        .child(
            el().shrink().child(label(t.ink_2, none)).child(
                label(none, t.ink)
                    .text_decoration(underline)
                    .w_full()
                    .absolute(0., 0.)
                    .a11y_hidden(),
            ),
        )
}

fn chip_box(chip: El, kind: Chip) -> El {
    let t = theme();
    let none = t.surface.alpha(0.);
    let (fill, edge, pad) = match kind {
        Chip::Plain => (t.surface, t.line, t.sp_2),
        Chip::Flag => (t.need_wash, t.need_edge, t.sp_2),
        Chip::Quiet | Chip::App => (none, none, 0.),
    };
    chip.self_start()
        .items_center()
        .gap(t.sp_1)
        .px(pad)
        .py(2.) // app.css .chip
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
}

#[derive(Clone, Copy, PartialEq)]
pub enum AvatarSize {
    /// app.css `.avatar`: beside a message.
    Message,
    /// app.css `.cm-av` and `.nd-av`.
    Small,
    /// app.css `.who-title .avatar`.
    Title,
}

/// app.css `.avatar`.
pub fn avatar(face: Face, who: &str, size: AvatarSize) -> El {
    let t = theme();
    let (fill, ink) = match face {
        Face::Person => (t.accent_soft, t.accent),
        Face::Claude => (t.claude_wash(), t.wait),
        Face::Codex => (t.ink_2, t.surface),
        Face::Other => (t.sunk, t.ink_2),
    };
    let mut font = t.t_label;
    font.weight = 600.; // app.css .avatar
    let (side, radius) = match size {
        AvatarSize::Message => (26., t.r_sm), // app.css .avatar
        AvatarSize::Small => {
            font.size = 9.; // app.css .cm-av
            font.line_height = font.size * 1.35; // app.css .avatar
            (22., t.r_sm) // app.css .cm-av
        }
        AvatarSize::Title => {
            font.size = 15.; // app.css .who-title .avatar
            font.line_height = font.size * 1.35; // app.css .avatar
            (40., t.r) // app.css .who-title .avatar
        }
    };
    let avatar = row()
        .size(side, side)
        .items_center()
        .justify_center()
        .radius(radius)
        .fill(fill)
        .child(text(who.to_owned()).font(font).color(ink));
    if face == Face::Person {
        avatar.border(t.line_w, t.accent_edge)
    } else {
        avatar
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Dot {
    Plain,
    Live,
    Wait,
    Done,
}

/// app.css `.dot`.
pub fn dot(kind: Dot) -> El {
    let t = theme();
    let fill = match kind {
        Dot::Plain => t.ink_3,
        Dot::Live => t.live,
        Dot::Wait => t.wait,
        Dot::Done => t.accent,
    };
    el().size(7., 7.).radius(3.5).fill(fill) // app.css .dot
}

/// Where the need icon sits, which sets the room around it.
#[derive(Clone, Copy, PartialEq)]
pub enum NeedBox {
    /// app.css `.need`.
    Plain,
    /// app.css `.nrow-mark .need`.
    Row,
    /// app.css `.att .need`.
    Attached,
    /// app.css `.nd-in .need`.
    Inside,
    /// app.css `.loop-mark .need`.
    Loop,
}

/// NeedIcon.tsx, with its words to read on hover.
pub fn need(kind: Need, place: NeedBox) -> El {
    let (side, art) = match place {
        NeedBox::Plain => (22., 14.),    // app.css .need
        NeedBox::Row => (16., 14.),      // app.css .nrow-mark .need
        NeedBox::Attached => (20., 14.), // app.css .att .need
        NeedBox::Inside => (16., 11.),   // app.css .nd-in .need
        NeedBox::Loop => (20., 14.),     // app.css .loop-mark .need
    };
    let words = match kind {
        Need::Input => "Needs input",
        Need::Review => "Needs review",
    };
    let box_el = row()
        .size(side, side)
        .items_center()
        .justify_center()
        .help(words)
        .child(icons::need(kind, art));
    if place == NeedBox::Attached {
        box_el.mt(1.) // app.css .att .need
    } else {
        box_el
    }
}

/// What stands at the start of a work chip.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum NodeMark<'a> {
    Need(Need),
    /// An agent is on it: its initials.
    Running(&'a str),
    Done,
    Stopped,
    /// Under way, or a part with parts of its own.
    Half,
    #[default]
    Open,
}

/// One part on the task graph.
#[derive(Default)]
pub struct Node<'a> {
    pub mark: NodeMark<'a>,
    pub title: &'a str,
    /// The few words under the title.
    pub words: &'a str,
    /// Has parts of its own.
    pub head: bool,
    pub done: bool,
    /// Leads to the picked part.
    pub path: bool,
    /// Stands for a row of finished parts.
    pub more: bool,
    /// Toggle state on the task graph (`aria-pressed`); `None` for plain buttons (`.nd--more`, Jobs).
    pub pressed: Option<bool>,
    /// What is needed further down, and how often.
    pub inside: &'a [(Need, usize)],
    /// A line for each wait whose other end is out of view.
    pub away: &'a [&'a str],
    /// How many parts it has while they are hidden.
    pub hidden: Option<usize>,
}

/// app.css `.nd`. As wide as what holds it.
pub fn node(key: impl Into<String>, n: Node) -> El {
    let t = theme();
    let tap = super::controls::tap(t);
    let none = t.line.alpha(0.);
    let pressed = n.pressed == Some(true);
    let fill = if pressed || n.path {
        t.surface
    } else if n.head || n.done || n.more {
        t.sunk.alpha(0.)
    } else {
        t.sunk
    };
    let (edge, hover) = if pressed {
        (t.ink, t.ink)
    } else {
        (none, t.line_strong)
    };
    // The inset ring is a border that takes no room; no explicit label so assistive tech
    // reads the visible title, sub-line, away waits and subtask count just like the old button.
    let mut chip = row()
        .key(key.into())
        .role("button")
        .focusable(true)
        .press_on_return()
        .w_full()
        .items_start()
        .justify_start()
        .gap(t.sp_2)
        .px(t.sp_3)
        .py(t.sp_2)
        .radius(t.r)
        .fill(fill)
        .border(1.5, edge) // app.css .nd
        .hover_border(hover)
        .hover_motion(tap, tap);
    if let Some(on) = n.pressed {
        chip = chip.checked(on);
    }
    if (n.path || n.more) && !pressed {
        // Its own layer, so the focus ring keeps it and the hover border covers it.
        chip = chip.child(
            el().absolute(0., 0.)
                .w_full()
                .h_full()
                .radius(t.r)
                .border(t.line_w, t.line_strong),
        );
    }

    let glyph = |mark: &'static str| text(mark).font(t.t_label).color(t.ink_3);
    let mark = match n.mark {
        NodeMark::Need(kind) => need(kind, NeedBox::Plain),
        NodeMark::Running(who) => avatar(Face::Other, who, AvatarSize::Small),
        NodeMark::Done => glyph("✓"),
        NodeMark::Stopped => glyph("■"),
        NodeMark::Half => glyph("◐"),
        NodeMark::Open => glyph("○"),
    };
    let mut name = t.t_body;
    name.line_height = name.size * 1.35; // app.css .nd-name
    if n.head {
        name.weight = 600.; // app.css .nd--head .nd-name
    }
    let ink = if n.done {
        t.ink_3
    } else if n.more {
        t.ink_2
    } else {
        t.ink
    };
    let under = (!n.words.is_empty() || !n.inside.is_empty()).then(|| {
        row()
            .w_full()
            .flex_wrap()
            .items_center()
            .gaps(2., t.sp_2) // app.css .nd-sub
            .mt(1.) // app.css .nd-sub
            .children((!n.words.is_empty()).then(|| flex_words(meta(n.words), n.words, t.t_meta)))
            .children(n.inside.iter().map(|&(kind, count)| {
                row()
                    .items_center()
                    .gap(3.) // app.css .nd-in
                    .child(need(kind, NeedBox::Inside).a11y_hidden())
                    .child(text(count.to_string()).font(t.t_meta).color(t.ink_3))
            }))
    });
    let body = col()
        .grow(1.)
        .shrink()
        .child(text(n.title.to_owned()).font(name).color(ink).wrap())
        .children(under)
        .children(n.away.iter().map(|words| {
            row()
                .w_full()
                .items_center()
                .gap(t.sp_1)
                .mt(2.) // app.css .nd-away
                .child(icons::wait())
                .child(
                    text((*words).to_owned())
                        .font(t.t_meta)
                        .color(t.ink_2)
                        .wrap()
                        .shrink(),
                )
        }));
    chip.child(
        row()
            .min_w(22.) // app.css .nd-mark
            .h(22.) // app.css .nd-mark
            .items_center()
            .justify_center()
            .a11y_hidden()
            .child(mark),
    )
    .child(body)
    .children(n.hidden.map(|count| {
        text(format!("{count} ›"))
            .font(t.t_meta)
            .color(t.ink_3)
            .pt(2.) // app.css .nd-kids
            .help(format!("{count} subtasks"))
    }))
}

/// Lines that belong together.
pub fn tight_col() -> El {
    col().gap(2.) // app.css .prev-round, .mail-meta
}

/// The browser's own list bullet, beside a line of body text.
pub fn list_bullet() -> El {
    let t = theme();
    row().w(t.sp_5).a11y_hidden().child(
        el().size(5., 5.) // base.css ul
            .radius(2.5) // base.css ul
            .fill(t.ink_2)
            .ml(2.) // base.css ul
            .mt(t.t_body.line_height / 2. - 2.5), // base.css ul
    )
}

/// Whose pin it is, and whether anything is still wanted of it.
#[derive(Clone, Copy, PartialEq)]
pub enum Pin {
    /// A person's comment no one has answered.
    Mine,
    /// An agent's flag no one has answered.
    Agent,
    Done,
}

/// app.css `.pin` and `.qa-mark`: the round badge with a pin's number or letter.
pub fn pin_face(kind: Pin, mark: &str) -> El {
    let t = theme();
    let (edge, ink) = match kind {
        Pin::Mine => (t.accent, t.accent),
        Pin::Agent => (t.wait, t.wait),
        Pin::Done => (t.line_strong, t.ink_3),
    };
    let mut font = t.t_label;
    font.weight = 700.; // app.css .pin
    row()
        .size(22., 22.) // app.css .pin
        .items_center()
        .justify_center()
        .radius(11.) // app.css .pin
        .border(2., edge) // app.css .pin--mine
        .fill(t.surface)
        .child(text(mark.to_owned()).font(font).color(ink))
}

/// app.css `.pin`: the badge to press. It grows under the pointer alone, not with the keyboard.
pub fn pin_button(key: String, label: &str, kind: Pin, mark: &str) -> El {
    pressable(key, label)
        .radius(11.) // app.css .pin
        .hover_group_pointer()
        .child(
            pin_face(kind, mark)
                .box_shadow(theme().sh_1[0])
                .group_scale(1.12), // app.css .pin:hover
        )
}
