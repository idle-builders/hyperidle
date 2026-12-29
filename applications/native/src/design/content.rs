//! What is written and what holds it: formatted text (RichText.tsx, rich-text.ts), messages and
//! events (Msg.tsx), the cards of a thread and a review, the reasons and closes of a task
//! (Loop.tsx), what something made and the pane it opens in (Apps.tsx). Screens fill the frames.
//! A button here is returned without its `.on_press` unless it says otherwise.

use super::controls::{Css, pressable};
use super::marks::{self, AvatarSize, Chip, Face, Need, NeedBox};
use super::{Theme, theme};
use hyperidle_domain::app_page;
use rune::{
    Align, Color, Cursor, Curve, Easing, El, Link, LinkPaint, Span, SpanBox, TextDecoration,
    TextStyle, Tx, col, el, row, text,
};
use serde_json::Value;

// ---------------------------------------------------------------------------------------------
// Formatted text

/// A piece of a line, rich-text.ts `Inline`.
#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Code(String),
    Mention(String),
    Link { text: String, href: String },
}

/// rich-text.ts `Block`.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Vec<Inline>),
    Quote(Vec<Inline>),
    List(Vec<Vec<Inline>>),
}

/// What JavaScript's `\s` and `trim()` call white space.
pub(crate) fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// JavaScript's `\w`.
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The first place at or after `from` where `find` finds something. `from` only grows, so the
/// line is searched once, however many marks ask.
#[derive(Default)]
struct Next(Option<usize>);

impl Next {
    fn at(&mut self, s: &str, from: usize, find: impl Fn(&str) -> Option<usize>) -> Option<usize> {
        if self.0.is_none_or(|at| at < from) {
            self.0 = Some(find(&s[from..]).map_or(usize::MAX, |i| from + i));
        }
        self.0.filter(|&at| at < usize::MAX)
    }
}

/// The searches of one line.
#[derive(Default)]
struct Marks {
    tick: Next,
    stars: Next,
    star: Next,
    bracket: Next,
    stop: Next,
    /// The last `]` looked behind, and the link's address found there.
    tail: Option<(usize, Option<(usize, usize)>)>,
}

/// Where the address in `(…)` at `open` starts and ends.
fn address(s: &str, open: usize) -> Option<(usize, usize)> {
    let from = open + 1;
    let rest = s[open..].strip_prefix('(')?;
    let web = ["https://", "http://"]
        .into_iter()
        .find(|scheme| rest.starts_with(scheme));
    let len = if let Some(scheme) = web {
        let run = &rest[scheme.len()..];
        let len = run.find(|c| c == ')' || js_space(c))?;
        (len > 0).then_some(scheme.len() + len)?
    } else {
        let path = rest.strip_prefix('/')?;
        let first = |c: char| c.is_ascii_alphanumeric() || "_~.-".contains(c);
        if !path.starts_with(first) {
            return None;
        }
        1 + path.find(|c: char| !(first(c) || "/?#=&%+".contains(c)))?
    };
    rest[len..].starts_with(')').then_some((from, from + len))
}

/// One step of the old pattern at `at`: what starts there and where it ends.
fn mark(s: &str, at: usize, names: &[&str], marks: &mut Marks) -> Option<(Inline, usize)> {
    let rest = &s[at..];
    let spaced = |c: char| c == '*' || js_space(c);
    if rest.starts_with('`')
        && let Some(end) = marks.tick.at(s, at + 1, |s| s.find('`'))
        && end > at + 1
    {
        return Some((Inline::Code(s[at + 1..end].to_owned()), end + 1));
    }
    if let Some(after) = rest.strip_prefix("**")
        && let Some(first) = after.chars().next()
    {
        let from = at + 2 + first.len_utf8();
        let end = marks.stars.at(s, from, |s| s.find("**"));
        // `.` in the old pattern takes no line ending.
        let stop = marks
            .stop
            .at(s, at + 2, |s| s.find(['\r', '\u{2028}', '\u{2029}']));
        if let Some(end) = end.filter(|&end| stop.is_none_or(|stop| stop >= end)) {
            let inner = inline(&s[at + 2..end], names);
            return Some((Inline::Bold(inner), end + 2));
        }
    }
    if let Some(after) = rest.strip_prefix('*')
        && after.chars().next().is_some_and(|c| !spaced(c))
        && let Some(end) = marks.star.at(s, at + 1, |s| s.find('*'))
        && !s[at + 1..end].ends_with(js_space)
    {
        return Some((Inline::Italic(inline(&s[at + 1..end], names)), end + 1));
    }
    if rest.starts_with('[')
        && let Some(close) = marks.bracket.at(s, at + 1, |s| s.find(']'))
        && close > at + 1
    {
        let tail = match marks.tail {
            Some((seen, tail)) if seen == close => tail,
            _ => address(s, close + 1),
        };
        marks.tail = Some((close, tail));
        if let Some((from, to)) = tail {
            let link = Inline::Link {
                text: s[at + 1..close].to_owned(),
                href: s[from..to].to_owned(),
            };
            return Some((link, to + 1));
        }
    }
    if s[..at].chars().next_back().is_none_or(js_space) {
        let name = names.iter().find(|name| {
            rest.strip_prefix(**name)
                .is_some_and(|after| !after.starts_with(word))
        })?;
        return Some((Inline::Mention((*name).to_owned()), at + name.len()));
    }
    None
}

/// `names` is sorted, longest first.
fn inline(s: &str, names: &[&str]) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut marks = Marks::default();
    let (mut plain, mut at) = (0, 0);
    while let Some(c) = s[at..].chars().next() {
        if let Some((found, end)) = mark(s, at, names, &mut marks) {
            if at > plain {
                out.push(Inline::Text(s[plain..at].to_owned()));
            }
            out.push(found);
            (plain, at) = (end, end);
        } else {
            at += c.len_utf8();
        }
    }
    if plain < s.len() {
        out.push(Inline::Text(s[plain..].to_owned()));
    }
    out
}

/// rich-text.ts `parseRich`. `mentions` are the `@Name` texts the server resolved.
pub fn parse_rich(text: &str, mentions: &[&str]) -> Vec<Block> {
    let mut names: Vec<&str> = mentions.iter().copied().filter(|n| !n.is_empty()).collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.encode_utf16().count()));
    let mut blocks = Vec::new();
    for line in text.split('\n') {
        if line.chars().all(js_space) {
            continue;
        }
        if let Some(item) = line.strip_prefix("- ") {
            let item = inline(item, &names);
            match blocks.last_mut() {
                Some(Block::List(items)) => items.push(item),
                _ => blocks.push(Block::List(vec![item])),
            }
        } else if let Some(quote) = line.strip_prefix("> ") {
            blocks.push(Block::Quote(inline(quote, &names)));
        } else {
            blocks.push(Block::Para(inline(line, &names)));
        }
    }
    blocks
}

/// One block's words as they are drawn: white space collapsed as the browser does.
#[derive(Default)]
pub(super) struct Line {
    body: String,
    spans: Vec<Span>,
    codes: Vec<std::ops::Range<usize>>,
    links: Vec<(std::ops::Range<usize>, String)>,
}

#[derive(Clone, Copy, Default)]
struct Emphasis {
    bold: bool,
    italic: bool,
}

/// Collapses ASCII white space as CSS `white-space: normal` / `nowrap` does, preserving NBSP.
pub(crate) fn collapse_space(words: &str) -> String {
    let mut line = Line::default();
    line.push(words);
    let kept = line.body.trim_end_matches(' ').len();
    line.body.truncate(kept);
    line.body
}

impl Line {
    /// Adds words and returns where they went.
    pub(super) fn push(&mut self, words: &str) -> std::ops::Range<usize> {
        let start = self.body.len();
        for c in words.chars() {
            if matches!(c, ' ' | '\t' | '\r' | '\n') {
                if !self.body.is_empty() && !self.body.ends_with([' ', '\n']) {
                    self.body.push(' ');
                }
            } else {
                self.body.push(c);
            }
        }
        start..self.body.len()
    }

    /// A piece in `code`, app.css `code`.
    pub(super) fn code(&mut self, words: &str, t: Theme) {
        let range = self.push(words);
        if !range.is_empty() {
            // app.css `code` sets its whole font, so bold and italic stop here.
            let mut span = Span::new(range.start, range.end)
                .mono()
                .size(t.t_data.size)
                .weight(t.t_data.weight);
            span.italic = false;
            self.spans.push(span);
            self.codes.push(range);
        }
    }

    /// Words, bold, italic, and a link to `href`.
    pub(super) fn words(
        &mut self,
        words: &str,
        bold: bool,
        italic: bool,
        href: Option<&str>,
        t: Theme,
    ) -> std::ops::Range<usize> {
        let range = self.push(words);
        if range.is_empty() {
            return range;
        }
        let mut span = Span::new(range.start, range.end);
        if bold {
            span = span.weight(700.); // app.css b, the browser's bold
        }
        if italic {
            span = span.italic();
        }
        if let Some(href) = href {
            span = span.color(t.accent);
            self.links.push((range.clone(), href.to_owned()));
        }
        if span != Span::new(span.start as usize, span.end as usize) {
            self.spans.push(span);
        }
        range
    }

    fn pieces(&mut self, of: &[Inline], emphasis: Emphasis, t: Theme) {
        for piece in of {
            let (words, emphasis) = match piece {
                Inline::Bold(children) => {
                    self.pieces(
                        children,
                        Emphasis {
                            bold: true,
                            ..emphasis
                        },
                        t,
                    );
                    continue;
                }
                Inline::Italic(children) => {
                    self.pieces(
                        children,
                        Emphasis {
                            italic: true,
                            ..emphasis
                        },
                        t,
                    );
                    continue;
                }
                Inline::Code(words) => {
                    self.code(words, t);
                    continue;
                }
                Inline::Mention(words) => (
                    words,
                    Emphasis {
                        bold: true,
                        ..emphasis
                    },
                ),
                Inline::Text(words) | Inline::Link { text: words, .. } => (words, emphasis),
            };
            let href = match piece {
                Inline::Link { href, .. } => Some(href.as_str()),
                _ => None,
            };
            self.words(words, emphasis.bold, emphasis.italic, href, t);
        }
    }

    fn el<S: 'static>(
        of: &[Inline],
        style: TextStyle,
        ink: Color,
        on_press: impl Fn(&mut S, &str, &mut Tx) + 'static,
    ) -> El {
        let mut line = Line::default();
        line.pieces(of, Emphasis::default(), theme());
        line.finish(style, ink, on_press)
    }

    /// The words as one element.
    pub(super) fn finish<S: 'static>(
        self,
        style: TextStyle,
        ink: Color,
        on_press: impl Fn(&mut S, &str, &mut Tx) + 'static,
    ) -> El {
        let t = theme();
        let mut line = self;
        let kept = line.body.trim_end_matches(' ').len();
        line.body.truncate(kept);
        line.spans.retain_mut(|span| {
            span.end = span.end.min(kept as u32);
            span.start < span.end
        });
        let mut words = text(line.body)
            .font(style)
            .color(ink)
            .wrap()
            .select_text()
            .spans(line.spans);
        for range in line.codes {
            let end = range.end.min(kept);
            if range.start >= end {
                continue;
            }
            let chip = SpanBox::new()
                .bg(t.sunk)
                .pad(t.sp_1)
                .vpad(0.)
                .radius(t.r_sm);
            words = words.span_box(range.start..end, chip);
        }
        let mut linked = false;
        for (range, href) in line.links {
            let end = range.end.min(kept);
            if range.start >= end {
                continue;
            }
            let range = range.start..end;
            let underline = TextDecoration::underline(range.clone()).offset(3.); // app.css .lnk
            let focus = LinkPaint::new().ring(t.accent, 2.); // app.css :focus-visible
            words = words
                .text_decoration(underline)
                .link(Link::new(range, href).focused(focus));
            linked = true;
        }
        if linked {
            words.on_link(on_press)
        } else {
            words
        }
    }
}

/// RichText.tsx: a text with the formatting it was typed with, one element for each block.
/// `on_press` gets the address of a pressed link. Put the blocks in [`prose`].
pub fn rich_text<S: 'static>(
    key: &str,
    words: &str,
    mentions: &[&str],
    style: TextStyle,
    ink: Color,
    on_press: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
) -> Vec<El> {
    let t = theme();
    let line = |of: &[Inline]| Line::el(of, style, ink, on_press.clone());
    parse_rich(words, mentions)
        .iter()
        .enumerate()
        .map(|(i, block)| {
            let block = match block {
                // As Chrome copies `<p>`: one break before it, a blank line after it.
                Block::Para(of) => line(of).role("paragraph").copy_breaks(1, 2),
                Block::Quote(of) => col()
                    .pl(t.sp_4)
                    .border_sides([0., 0., 0., 3.], t.line_strong) // app.css .quote
                    .border_layout()
                    .child(line(of).role("paragraph").copy_breaks(1, 2)),
                Block::List(items) => col().role("list").children(items.iter().map(|item| {
                    let marker = el()
                        .absolute(0., style.line_height / 2. - 2.) // app.css .msg-list, as Chrome draws its disc
                        .size(5., 5.) // app.css .msg-list, as Chrome draws its disc
                        .radius(2.5) // app.css .msg-list, as Chrome draws its disc
                        .fill(ink)
                        .a11y_hidden();
                    el().role("listitem")
                        .pl(t.sp_4)
                        .child(marker)
                        .child(line(item).w_full())
                })),
            };
            block.key(format!("{key}-{i}"))
        })
        .collect()
}

/// Blocks of text in a message or under a question, with room between them,
/// app.css `.msg-para + .msg-list`. A selection runs across them, and across whatever else the
/// page holds, when the page is one `.selection_group(true)`.
pub fn prose(blocks: impl IntoIterator<Item = El>) -> El {
    col().w_full().gap(theme().sp_2).children(blocks)
}

/// Thread.tsx `.msg-gone`: what stands for a removed message.
pub fn msg_gone() -> El {
    let t = theme();
    text("This message was removed.")
        .font(t.t_meta)
        .color(t.ink_3)
        .wrap()
        .select_text()
        .role("paragraph")
        .copy_breaks(1, 2)
}

// ---------------------------------------------------------------------------------------------
// Messages and events

/// Who said a message and when.
pub struct Msg<'a> {
    pub face: Face,
    /// What the avatar reads.
    pub who: &'a str,
    pub name: &'a str,
    /// A few words after the name: a run's discipline, or that it ended.
    pub about: &'a str,
    pub at: &'a str,
}

/// Msg.tsx `Msg`. With `open`, the name and the avatar open the sender's page.
pub fn msg<S: 'static>(
    key: &str,
    m: Msg,
    open: Option<impl Fn(&mut S, &mut Tx) + Clone + 'static>,
    body: impl IntoIterator<Item = El>,
) -> El {
    let t = theme();
    let avatar = marks::avatar(m.face, m.who, AvatarSize::Message);
    let mut strong = t.t_strong;
    strong.weight = 600.; // app.css .msg-name
    let (avatar, name) = match open {
        Some(open) => (
            pressable(format!("{key}-avatar"), &format!("Open {}", m.name))
                .tab_index(-1)
                .self_start()
                .child(avatar.a11y_hidden())
                .on_press(open.clone()),
            link_name(format!("{key}-name"), m.name).on_press(open),
        ),
        None => (
            avatar.self_start(),
            marks::flex_words(
                text(m.name.to_owned()).font(strong).color(t.ink),
                m.name,
                strong,
            )
            .select_text(),
        ),
    };
    let meta = |words: &str| marks::flex_words(marks::meta(words), words, t.t_meta).select_text();
    let who = row()
        .items_baseline()
        .gap(t.sp_2)
        .child(name)
        .children((!m.about.is_empty()).then(|| meta(m.about)))
        .child(meta(m.at));
    row()
        .key(key.to_owned())
        .role("article")
        .w_full()
        .max_w(t.measure(t.t_body))
        .items_start()
        .gap(t.sp_3)
        .child(avatar)
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .child(who)
                .child(col().mt(t.sp_2).children(body)),
        )
}

/// app.css `.msg-name--link`: a name that opens its page, in the text's own font, underlined
/// while pointed at.
fn link_name(key: String, name: &str) -> El {
    let t = theme();
    let label = |ink: Color, hover: Color| {
        text(name.to_owned())
            .font(t.t_body)
            .color(ink)
            // As the browser centres what a button says.
            .align(Align::Center)
            .wrap()
            .shrink()
            .group_color(hover)
            .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
    };
    let none = t.ink.alpha(0.);
    // The underlined words lie over the plain ones and only show under the pointer.
    pressable(key, name)
        .shrink()
        .min_w(marks::longest_word(name, t.t_body))
        .radius(t.r_sm)
        .hover_group_pointer()
        .child(
            el().shrink().child(label(t.ink, none)).child(
                label(none, t.ink)
                    .text_decoration(TextDecoration::underline(0..name.len()))
                    .w_full()
                    .absolute(0., 0.)
                    .a11y_hidden(),
            ),
        )
}

/// Msg.tsx `Event`: what happened, and a line after it.
pub fn event(words: &str) -> El {
    let t = theme();
    row()
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .child(
            text(words.to_owned())
                .font(t.t_meta)
                .color(t.ink_3)
                .select_text(),
        )
        .child(el().grow(1.).h(t.line_w).fill(t.line))
}

// ---------------------------------------------------------------------------------------------
// Cards

/// app.css `.card`: a question in a thread.
pub fn card(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    t.sh_2
        .iter()
        .fold(col(), |card, &s| card.box_shadow(s))
        .w_full()
        .max_w(t.measure(t.t_body))
        .mt(t.sp_4)
        .padding(t.sp_5)
        .radius(t.r)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .fill(t.surface)
        .children(children)
}

/// app.css `.card-head`.
pub fn card_head(children: impl IntoIterator<Item = El>) -> El {
    row().items_center().gap(theme().sp_2).children(children)
}

/// app.css `.card-q`.
pub fn card_question(words: &str) -> El {
    let t = theme();
    let mut font = t.t_title;
    font.size = 17.; // app.css .card-q
    font.line_height = font.size * 1.3; // tokens.css --t-title
    text(collapse_space(words))
        .font(font)
        .color(t.ink_2) // app.css .msg-body, which a card stands in
        .wrap()
        .select_text()
        .role("paragraph")
        .copy_breaks(1, 2)
        .mt(t.sp_3)
}

/// app.css `.card-why`: the blocks of [`rich_text`] in `t_body` and `ink_2`.
pub fn card_why(blocks: impl IntoIterator<Item = El>) -> El {
    prose(blocks).mt(theme().sp_2)
}

/// app.css `.card-opts`.
pub fn card_opts(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col().gap(t.sp_2).mt(t.sp_5).children(children)
}

/// app.css `.opt`: one answer. `pressed` is the chosen one, `by` who chose it; `off` when it can
/// no longer be picked, which does not dim it.
pub fn opt(key: impl Into<String>, label: &str, pressed: bool, off: bool, by: Option<&str>) -> El {
    let t = theme();
    let chosen = by.map(|by| format!("chosen by {by}"));
    let name = match &chosen {
        Some(chosen) => format!("{label} {chosen}"),
        None => label.to_owned(),
    };
    let mut strong = t.t_strong;
    strong.weight = 600.; // app.css .opt b
    let [a, b, c, d] = t.ease;
    let tap = Curve::tween(t.dur_tap, Easing::cubic(a, b, c, d));
    let (edge, fill) = if pressed {
        (t.accent, t.accent_soft)
    } else {
        (t.line, t.canvas)
    };
    let opt = pressable(key, &name)
        .checked(pressed)
        .justify_start()
        .items_baseline()
        .gap(t.sp_3)
        .px(t.sp_4)
        .py(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
        .hover_motion(tap, tap)
        .child(text(collapse_space(label)).font(strong).color(t.ink_2))
        .children(chosen.map(|chosen| text(chosen).font(t.t_meta).color(t.ink_3).wrap().shrink()));
    if off {
        opt.disabled(true).cursor(Cursor::Default)
    } else {
        opt.hover_border(t.accent).hover_fill(t.accent_soft)
    }
}

/// Thread.tsx `WorkItem`: a task started in a thread, where it stands and the way to it.
pub fn work_item(
    key: impl Into<String>,
    title: &str,
    owner: &str,
    state: (String, marks::Dot),
) -> El {
    let t = theme();
    let (words, dot) = state;
    let owns = format!("{owner} owns this");
    let mut label = t.t_label;
    label.weight = 600.; // app.css .workitem-state
    let [a, b, c, d] = t.ease;
    let tap = Curve::tween(t.dur_tap, Easing::cubic(a, b, c, d));
    pressable(key, &format!("{title} {owns} {words} Open ›"))
        .w_full()
        .max_w(t.measure(t.t_body))
        .justify_start()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_4)
        .py(t.sp_3)
        .radius(t.r)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.sunk)
        .hover_motion(tap, tap)
        .hover_border(t.line_strong)
        .hover_fill(t.surface)
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .items_start()
                .child(
                    text(collapse_space(title))
                        .font(t.t_strong)
                        .color(t.ink)
                        .wrap(),
                )
                .child(
                    text(owns).font(t.t_meta).color(t.ink_3).wrap().mt(2.), // app.css .workitem-sub
                ),
        )
        .child(
            row()
                .items_center()
                .gap(t.sp_2)
                .child(marks::dot(dot))
                .child(text(words).font(label).color(t.ink_2))
                .child(text("Open ›").font(t.t_meta).color(t.ink_3).ml(t.sp_3)),
        )
}

/// app.css `.reviews`.
pub fn reviews(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .w_full()
        .max_w(t.measure(t.t_body))
        .mt(t.sp_4)
        .gap(t.sp_4)
        .children(children)
}

/// app.css `.review`, one owner's; `.review--theirs` when it is not yours to decide.
pub fn review(theirs: bool, children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let frame = col()
        .w_full()
        .radius(t.r)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .child(col().clip_rounded(t.r - t.line_w).children(children));
    if theirs {
        frame.fill(t.sunk)
    } else {
        t.sh_2
            .iter()
            .fold(frame.fill(t.surface), |frame, &s| frame.box_shadow(s))
    }
}

/// A part of a review with a rule on one side, `[top, right, bottom, left]`.
fn part(sides: [f32; 4]) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_2)
        .px(t.sp_4)
        .py(t.sp_3)
        .border_sides(sides, t.line)
        .border_layout()
}

/// app.css `.review-head`: what is reviewed, and at the far end whose it is or where it stands.
pub fn review_head(kind: El, title: &str, owner: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    // Two groups, so a narrow head takes width from both sides, as the browser does.
    let what = row()
        .items_center()
        .gap(t.sp_2)
        .shrink()
        .child(kind.self_center())
        .child(review_what(title));
    let owner = row()
        .shrink()
        .items_center()
        .gap(t.sp_2)
        .children(owner.into_iter().map(El::self_center));
    part([0., 0., t.line_w, 0.])
        .justify_between()
        .child(what)
        .child(owner)
}

/// app.css `.review-what`.
fn review_what(words: &str) -> El {
    let t = theme();
    let mut strong = t.t_strong;
    strong.weight = 600.; // app.css .review-what
    text(collapse_space(words))
        .font(strong)
        .color(t.ink_2) // app.css .msg-body, which a review stands in
        .wrap()
        .shrink()
        .select_text()
}

/// app.css `.review-first`: the first line of the reasoning, cut with "…".
pub fn review_first(words: &str) -> El {
    let t = theme();
    col().pt(t.sp_3).px(t.sp_4).child(
        text(collapse_space(words))
            .font(t.t_body)
            .color(t.ink_2)
            .truncate()
            .w_full()
            .select_text()
            .role("paragraph")
            .copy_breaks(1, 2),
    )
}

/// app.css `.review-meta` with `.review-files`.
pub fn review_meta(files: &str) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_2)
        .px(t.sp_4)
        .pt(t.sp_2)
        .pb(t.sp_3)
        .child(marks::meta(files).select_text())
}

/// app.css `.review-thumb`: the small look at the review's page, which the screen puts in.
pub fn review_thumb(page: El) -> El {
    let t = theme();
    col()
        .h(100.) // app.css .review-thumb
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .fill(t.sunk)
        .a11y_hidden()
        .child(col().grow(1.).min_h(0.).clip_y().child(page))
}

/// app.css `.review-body`.
pub fn review_body(children: impl IntoIterator<Item = El>) -> El {
    col().padding(theme().sp_4).children(children)
}

/// app.css `.review-foot`.
pub fn review_foot(children: impl IntoIterator<Item = El>) -> El {
    part([theme().line_w, 0., 0., 0.]).children(children)
}

/// app.css `.review-note`.
pub fn review_note(words: &str) -> El {
    marks::meta(words).shrink().select_text()
}

/// app.css `.session`: what a run did, a line each.
pub fn session<'a>(lines: impl IntoIterator<Item = &'a str>) -> El {
    let t = theme();
    col()
        .role("list")
        .w_full()
        .max_w(t.measure(t.t_body))
        .mt(t.sp_2)
        .gap(t.sp_1)
        .padding(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.sunk)
        .children(lines.into_iter().map(|words| {
            text(words.to_owned())
                .font(t.t_data)
                .color(t.ink_3)
                .wrap()
                .select_text()
                .role("listitem")
        }))
}

// ---------------------------------------------------------------------------------------------
// Reasons and closes

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReasonKind {
    Decision,
    Assumption,
}

/// An assumption: held when checked and true, open while unchecked, broke when it was wrong. A
/// decision: open while it waits for someone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    Held,
    Open,
    Broke,
    Made,
}

#[derive(Debug, PartialEq)]
pub struct Reason {
    pub kind: ReasonKind,
    pub what: String,
    pub state: Held,
    /// Who decided and where, or how the assumption was (or will be) checked.
    pub why: String,
    /// Someone has to answer before it can be decided.
    pub waits: bool,
}

/// Checks itself, or needs a person.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Check,
    Review,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Closed {
    Met,
    Open,
    Failed,
}

#[derive(Debug, PartialEq)]
pub struct Close {
    pub what: String,
    pub by: By,
    pub state: Closed,
    pub how: String,
}

fn field<'a>(row: &'a Value, name: &str) -> &'a str {
    row.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// Loop.tsx `toReason`, from one of a task's `reasons`.
pub fn to_reason(row: &Value) -> Reason {
    let decision = field(row, "kind") == "decision";
    let waits = decision && field(row, "state") == "waiting";
    let state = match field(row, "state") {
        _ if waits => Held::Open,
        _ if decision => Held::Made,
        "held" => Held::Held,
        "broke" => Held::Broke,
        "made" => Held::Made,
        _ => Held::Open,
    };
    Reason {
        kind: if decision {
            ReasonKind::Decision
        } else {
            ReasonKind::Assumption
        },
        what: field(row, "what").to_owned(),
        state,
        why: field(row, "why").to_owned(),
        waits,
    }
}

/// Loop.tsx `toClose`, from one of a task's `doneWhen` lines.
pub fn to_close(row: &Value) -> Close {
    Close {
        what: field(row, "what").to_owned(),
        by: if field(row, "by") == "check" {
            By::Check
        } else {
            By::Review
        },
        state: match field(row, "state") {
            "met" => Closed::Met,
            "failed" => Closed::Failed,
            _ => Closed::Open,
        },
        how: strip_ids(field(row, "how")),
    }
}

/// How many of `s`, from the start, are hex digits, up to `most`.
fn hex(s: &str, most: usize) -> usize {
    s.bytes()
        .take(most)
        .take_while(u8::is_ascii_hexdigit)
        .count()
}

/// Where the id at `at` ends: a whole UUID, or one cut short with an ellipsis.
fn uuid(s: &str, at: usize) -> Option<usize> {
    let joined = |c: char| word(c) || c == '-';
    if s[..at].ends_with(joined) {
        return None;
    }
    let ends = |end: usize| (!s[end..].starts_with(joined)).then_some(end);
    let group = |from: usize, len: usize| {
        let rest = s[from..].strip_prefix('-')?;
        (hex(rest, len) == len).then_some(from + 1 + len)
    };
    let mut groups = vec![(hex(&s[at..], 8) == 8).then_some(at + 8)?];
    while groups.len() < 4
        && let Some(end) = group(*groups.last()?, 4)
    {
        groups.push(end);
    }
    if groups.len() == 4
        && let Some(end) = group(groups[3], 12).and_then(ends)
    {
        return Some(end);
    }
    let cut = |from: usize| {
        let mark = ["...", "…"].iter().find(|m| s[from..].starts_with(**m))?;
        ends(from + mark.len())
    };
    groups.iter().rev().find_map(|&end| {
        let part = s[end..]
            .strip_prefix('-')
            .and_then(|rest| cut(end + 1 + hex(rest, 11)));
        part.or_else(|| cut(end))
    })
}

/// The length of the white space `s` starts with.
fn spaces(s: &str) -> usize {
    s.len() - s.trim_start_matches(js_space).len()
}

/// Where the id at `at` ends, with its brackets if it has them.
fn reference(s: &str, at: usize) -> Option<usize> {
    let bracketed = || {
        let from = at + 1 + spaces(s[at..].strip_prefix('(')?);
        let end = uuid(s, from)?;
        let close = end + spaces(&s[end..]);
        s[close..].starts_with(')').then_some(close + 1)
    };
    bracketed().or_else(|| uuid(s, at))
}

/// Loop.tsx `stripIds`: ids are for programs, so evidence is shown without them.
pub(super) fn strip_ids(text: &str) -> String {
    let mut out = String::new();
    let (mut kept, mut at) = (0, 0);
    while at < text.len() {
        let space = spaces(&text[at..]);
        let Some(mut end) = reference(text, at + space) else {
            at += if space > 0 {
                space
            } else {
                text[at..].chars().next().map_or(1, char::len_utf8)
            };
            continue;
        };
        loop {
            let gap = spaces(&text[end..]);
            match (gap > 0).then(|| reference(text, end + gap)).flatten() {
                Some(next) => end = next,
                None => break,
            }
        }
        end += spaces(&text[end..]);
        let found = &text[at..end];
        out.push_str(&text[kept..at]);
        let joins = at == 0
            || end == text.len()
            || text[end..].starts_with([',', '.', '!', '?', ';', ':', ')', ']', '}']);
        if !joins && (found.starts_with(js_space) || found.ends_with(js_space)) {
            out.push(' ');
        }
        (kept, at) = (end, end);
    }
    out.push_str(&text[kept..]);
    out
}

/// Which page shows the lists, which sets how its headings look.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// app.css `.tk-main h3`.
    Task,
    /// app.css `.rev-loop h3`.
    Review,
}

/// A mark, what it marks, and a line about it that starts with a bold word.
struct Row {
    mark: El,
    what: String,
    strong: &'static str,
    rest: String,
}

/// The heading with its tally, and app.css `.loop` under it.
fn looped(place: Place, title: &str, tally: Vec<String>, rows: Vec<Row>) -> El {
    let t = theme();
    let mut font = t.t_strong;
    font.weight = 600.; // app.css .tk-main h3
    let gap = match place {
        Place::Task => {
            font.size = 17.; // app.css .tk-main h3
            font.line_height = font.size * 1.35; // app.css .tk-main h3
            t.sp_3
        }
        Place::Review => t.sp_2,
    };
    let title_words = collapse_space(title);
    let title_words = marks::flex_words(
        text(title_words.clone()).font(font).color(t.ink),
        &title_words,
        font,
    )
    .select_text();
    let tally = tally.join(" · ");
    let said = format!("{title} {tally}").trim_end().to_owned();
    let tally = (!tally.is_empty())
        .then(|| marks::flex_words(marks::meta(tally.clone()), &tally, t.t_meta).select_text());
    let heading = row()
        .role("heading")
        .level(3)
        .label(said)
        .items_baseline()
        .gap(gap)
        .child(title_words)
        .children(tally);
    let rows = rows.into_iter().map(|r| {
        let strong = r.strong.len();
        let why = collapse_space(&format!("{} {}", r.strong, r.rest));
        row()
            .items_start()
            .gap(t.sp_2)
            .child(
                row()
                    .w(22.) // app.css .loop-row
                    .h(t.t_label.size * 1.6) // app.css .loop-mark
                    .items_center()
                    .justify_center()
                    .a11y_hidden()
                    .child(r.mark),
            )
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .child(
                        text(collapse_space(&r.what))
                            .font(t.t_body)
                            .color(t.ink)
                            .wrap()
                            .select_text(),
                    )
                    .child(
                        text(why)
                            .font(t.t_meta)
                            .color(t.ink_3)
                            .spans(vec![Span::new(0, strong).bold().color(t.ink_2)])
                            .wrap()
                            .select_text(),
                    ),
            )
    });
    let list = col().w_full().gap(t.sp_2).children(rows);
    let block = col().w_full().gap(t.sp_3);
    let block = match place {
        Place::Task => block.max_w(720.).mt(t.sp_5), // app.css .tk-part > *
        Place::Review => block,
    };
    block.child(heading).child(list)
}

fn glyph(mark: &'static str) -> El {
    let t = theme();
    let glyph = text(mark).font(t.t_label).color(t.ink_2);
    if mark == "◆" {
        // The browser takes the small diamond of this font; ours would come from a larger one.
        glyph.span_family(0..mark.len(), "Apple Symbols")
    } else {
        glyph
    }
}

/// Loop.tsx `Reasons`: a task's decisions and assumptions.
pub fn reasons(place: Place, items: &[Reason]) -> El {
    let count = |state: Held, words: &str| {
        let n = items
            .iter()
            .filter(|x| x.kind == ReasonKind::Assumption && x.state == state)
            .count();
        (n > 0).then(|| format!("{n} {words}"))
    };
    let tally = [
        count(Held::Held, "held"),
        count(Held::Open, "not checked yet"),
        count(Held::Broke, "did not hold"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let rows = items
        .iter()
        .map(|x| {
            let mark = if x.waits {
                marks::need(Need::Input, NeedBox::Loop)
            } else {
                glyph(match x.state {
                    _ if x.kind == ReasonKind::Decision => "◆",
                    Held::Held => "✓",
                    Held::Open => "○",
                    Held::Broke => "✗",
                    Held::Made => "◆",
                })
            };
            let (strong, assumed) = match x.kind {
                ReasonKind::Decision => ("Decision", false),
                ReasonKind::Assumption => ("Assumption", true),
            };
            let state = if x.waits {
                "· waits for an answer"
            } else if assumed {
                match x.state {
                    Held::Held => "· held",
                    Held::Open => "· not checked yet",
                    Held::Broke => "· did not hold",
                    Held::Made => "· ",
                }
            } else {
                ""
            };
            Row {
                mark,
                what: x.what.clone(),
                strong,
                rest: format!("{state} · {}", x.why),
            }
        })
        .collect();
    looped(place, "Decisions and assumptions", tally, rows)
}

/// Loop.tsx `Closes`: how a task closes. `title` is "Done when" on the task.
pub fn closes(place: Place, title: &str, items: &[Close]) -> El {
    let checks = items.iter().filter(|x| x.by == By::Check).count();
    let reviews = items.len() - checks;
    let count = |n: usize, one: &str, many: &str| {
        (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }))
    };
    let tally = [
        count(checks, "checks itself", "check themselves"),
        count(reviews, "needs a review", "need a review"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let rows = items
        .iter()
        .map(|x| Row {
            mark: match x.state {
                Closed::Open if x.by == By::Review => marks::need(Need::Review, NeedBox::Loop),
                Closed::Met => glyph("✓"),
                Closed::Failed => glyph("✗"),
                Closed::Open => glyph("○"),
            },
            what: x.what.clone(),
            strong: match x.by {
                By::Check => "Checks itself",
                By::Review => "A person reviews",
            },
            rest: format!("· {}", x.how),
        })
        .collect();
    looped(place, title, tally, rows)
}

// ---------------------------------------------------------------------------------------------
// What something made, and the pane it opens in

/// Apps.tsx `firstLine`.
pub(super) fn first_line(markdown: &str) -> Option<String> {
    let line = markdown.split('\n').find(|l| !l.chars().all(js_space))?;
    Some(
        line.trim_start_matches('#')
            .trim_matches(js_space)
            .to_owned(),
    )
}

/// app.css `.made`. `inline` sits in a message or a task and is as wide as its words; alone on a
/// line of a thread it fills it, past the avatars.
fn made(
    key: impl Into<String>,
    inline: bool,
    title: &str,
    chip: (Chip, &str),
    line: Option<String>,
    open: &str,
) -> El {
    let t = theme();
    let words =
        |words: String, font: TextStyle, ink: Color| text(words).font(font).color(ink).wrap();
    let line = line.map(|l| collapse_space(&l)).filter(|l| !l.is_empty());
    let label = [Some(title), Some(chip.1), line.as_deref(), Some(open)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let head = row()
        .flex_wrap()
        .items_center()
        .gap(t.sp_2)
        .child(words(collapse_space(title), t.t_strong, t.ink).shrink())
        .child(marks::chip(chip.0, chip.1));
    let card = t
        .sh_1
        .iter()
        .fold(col(), |card, &s| card.box_shadow(s))
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .items_start()
        .gap(t.sp_1)
        .max_w(t.measure(t.t_body))
        .px(t.sp_4)
        .py(t.sp_3)
        .radius(t.r)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .hover_border(t.line_strong)
        .child(head)
        .children(line.map(|l| words(l, t.t_body, t.ink_2)))
        .child(words(open.to_owned(), t.t_meta, t.ink_3));
    if inline {
        card.self_start()
    } else {
        card.ml(26. + t.sp_3) // app.css .made
    }
}

/// Apps.tsx `AppCard`: what an app says about itself, read from its page without running it.
pub fn app_card(key: impl Into<String>, page: &str, inline: bool) -> El {
    let title = app_page::title(page);
    let title = title.as_deref().unwrap_or("An app");
    let line = app_page::summary(page).filter(|line| line != title);
    made(
        key,
        inline,
        title,
        (Chip::App, "App"),
        line,
        "Open beside →",
    )
}

/// Apps.tsx `MadeCard`: a document something made. An app (`format` "html") opens beside it.
pub fn made_card(key: impl Into<String>, title: &str, app: bool, body: &str) -> El {
    let (chip, line, open) = if app {
        ((Chip::App, "App"), app_page::summary(body), "Open beside →")
    } else {
        ((Chip::Quiet, "Document"), first_line(body), "Open →")
    };
    made(key, false, title, chip, line, open)
}

/// app.css `.app-pane`: the frame beside the page. `actions` are tools ("Open as a page",
/// "Close"); `content` is the running page, [`app_pane_none`] or [`super::surfaces::failed`].
pub fn app_pane(title: &str, actions: impl IntoIterator<Item = El>, content: El) -> El {
    let t = theme();
    let head = row()
        .items_center()
        .gap(t.sp_2)
        .px(t.sp_4)
        .py(t.sp_3)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .child(marks::chip(Chip::App, "App").self_center())
        .child(
            text(collapse_space(title))
                .font(t.t_strong)
                .color(t.ink)
                .truncate()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .select_text()
                .role("heading")
                .level(3),
        )
        .children(actions);
    col()
        .role("complementary")
        .label(if title.is_empty() { "App" } else { title }.to_owned())
        .w_full()
        .h_full()
        .min_h(0.)
        .border_sides([0., 0., 0., t.line_w], t.line)
        .border_layout()
        .fill(t.surface)
        .child(head)
        .child(content)
}

/// app.css `.app-pane-none`.
pub fn app_pane_none(words: &str) -> El {
    let t = theme();
    col().padding(t.sp_5).child(
        text(words.to_owned())
            .font(t.t_body)
            .color(t.ink_3)
            .wrap()
            .select_text()
            .role("paragraph"),
    )
}
