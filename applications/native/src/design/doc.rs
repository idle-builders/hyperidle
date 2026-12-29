//! A document's text as the old editor draws it (DocEditor.tsx, app.css `.doc-text`): the blocks
//! of `hyperidle_editor`, read and written with the same pieces. [`body`] is the page read,
//! [`written`] the same page with the caret and selection of the person writing it.

use super::controls::Css;
use super::tokens::{self, checkbox as browser};
use super::{Theme, theme};
use hyperidle_editor::{
    Align as Column, Editor, Frame, Hold, Kind, ListKind, Pos, Selection, copy_between,
};
use rune::{
    Align, Color, Cursor, El, GrowthSpec, InlineBox, Link, LinkPaint, Span, SpanBox,
    TextDecoration, TextHighlight, TextSelection, TextStyle, Tx, col, el, row, text,
};
use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

pub use hyperidle_editor::Block;

/// The blocks of `body`, as the old editor reads it.
pub fn parse(body: &str) -> Vec<Block> {
    // The editor goes at the end of the first line: its blocks are then ours, not copies.
    let blocks = Editor::load(body).blocks().to_vec();
    blocks.into_iter().map(Rc::unwrap_or_clone).collect()
}

/// What a press on or just outside a rule or table is on: the block it starts at, and for the
/// outside whether it is below.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Spot {
    Rule(usize),
    Near(usize),
    Left(usize),
}
/// How far outside a rule or table a press is still beside it.
pub(crate) const REACH: f32 = 4.;

/// What a pressed link does.
pub type Press<S> = fn(&mut S, &str, &mut Tx);

/// How much of the document the reader takes from the unseen field.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Reader {
    Off,
    Text,
    Letters,
}

/// What the person writing sees over the text.
pub(crate) struct Writing {
    /// Block `i`'s text is keyed `{prefix}t{i}`.
    pub prefix: &'static str,
    pub selection: Selection,
    /// The field has focus: its caret and selection show.
    pub focused: bool,
    /// The blink shows the caret just now.
    pub caret: bool,
    /// What an input method is composing, drawn at the caret, and its own cursor in it.
    pub preedit: String,
    pub preedit_at: usize,
    /// Where a `/word` or `@name` being typed begins: the menu for it stands there.
    pub menu: Option<Pos>,
    pub reader: Reader,
    /// Where a dragged rule would land: before or after this block.
    pub drop: Option<(usize, bool)>,
    /// The comments' words, by block.
    pub comments: Rc<[Comment]>,
    /// Makes the `n`th checklist box one to tick.
    pub tick: Box<dyn Fn(El, usize) -> El>,
    /// Takes presses and drags outside the field, starting at the text for a handle.
    pub pointer: Box<dyn Fn(El, bool) -> El>,
    /// Hangs on the `n`th piece of the text what watches the pointer on it.
    pub over: Box<dyn Fn(El, usize) -> El>,
    /// The misspelled words of a block's text.
    pub spelling: Box<dyn Fn(usize, &str) -> Option<Spelled>>,
    /// Changes when a block that stays as it is gets other marks.
    pub spelled: u64,
}

/// Byte ranges of a block's text.
pub(crate) type Spelled = Rc<[Range<usize>]>;

/// Places in the page read that something beside it wants to find.
#[derive(Default)]
pub struct Marks {
    /// Block `i`'s text is keyed `{prefix}t{i}`.
    pub prefix: String,
    /// Block, bytes of its drawn text and the name the layout finds them by.
    pub at: Vec<(usize, Range<usize>, String)>,
}

/// Words of one block that a comment is about.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Comment {
    pub block: usize,
    /// Bytes of the block's drawn text.
    pub range: Range<usize>,
    /// The layout finds it by this.
    pub key: String,
    /// The open comment is highlighted, a waiting one underlined.
    pub open: bool,
    /// Only found by the layout, not drawn: picked words.
    pub bare: bool,
    /// The pointer is on it.
    pub hover: bool,
}

/// Those of `comments`, sorted by block, that are in the blocks `from..to`.
fn in_blocks(comments: &[Comment], from: usize, to: usize) -> &[Comment] {
    let start = comments.partition_point(|c| c.block < from);
    &comments[start..comments.partition_point(|c| c.block < to).max(start)]
}

/// The key of the highlight that stands where the caret is.
pub(crate) const CARET: &str = "caret";
/// The key of the line that stands for the caret between two pieces.
pub(crate) const CARET_GAP: &str = "caret-gap";
pub(crate) const DROP_LINE: &str = "drop-line";
/// The key of the highlight that stands where the menu belongs.
pub(crate) const MENU_AT: &str = "menu-at";

/// What a piece of the text read has hung on it (see [`Writing::over`]).
pub type Over = fn(El, usize) -> El;

/// The text read, when its words can be picked: its texts are keyed `{prefix}t{block}`.
pub struct Picks<'a> {
    pub comments: &'a [Comment],
    pub prefix: &'static str,
    pub over: Over,
}

enum Mode<'a, S> {
    Read(Press<S>, Option<&'a Marks>, Option<&'a Picks<'a>>),
    Write(&'a Writing, &'a HashMap<u32, usize>),
}

/// How the words of a place are written.
struct Look<'a, S> {
    style: TextStyle,
    ink: Color,
    mode: &'a Mode<'a, S>,
}

impl<S> Clone for Look<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S> Copy for Look<'_, S> {}

/// Where byte `offset` of `block`'s text is in the text drawn for it.
pub(crate) fn shown_offset(block: &Block, offset: usize) -> usize {
    if !block.is_code() {
        return offset;
    }
    offset + 7 * block.text()[..offset].matches('\t').count()
}

/// Where byte `shown` of the text drawn for `block` is in its own text.
pub(crate) fn block_offset(block: &Block, shown: usize) -> usize {
    let text = block.text();
    if !block.is_code() {
        return shown.min(text.len());
    }
    let mut at = 0;
    for (i, c) in text.char_indices() {
        let wide = if c == '\t' { 8 } else { c.len_utf8() };
        if at + wide > shown {
            return i;
        }
        at += wide;
    }
    text.len()
}

/// The part of block `i`, `len` long as drawn, that the selection covers.
fn selected(write: &Writing, block: &Block, i: usize, len: usize) -> Option<Range<usize>> {
    let sel = write.selection;
    let (from, to) = (sel.start(), sel.end());
    // A picked piece shows nothing, as in the old window.
    if sel.is_empty() || sel.hold != Hold::Text || !write.focused {
        return None;
    }
    if i < from.block || i > to.block {
        return None;
    }
    let start = if i == from.block {
        shown_offset(block, from.offset)
    } else {
        0
    };
    let end = if i == to.block {
        shown_offset(block, to.offset)
    } else {
        len
    };
    Some(start..end.max(start))
}

/// The white space Rune lets hang.
fn hangs(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{2000}'..='\u{200A}' | '\u{205F}' | '\u{3000}'
    )
}

/// One block of text.
fn words<S: 'static>(block: &Block, i: usize, look: Look<'_, S>) -> El {
    let t = theme();
    let code = block.is_code();
    let write = match look.mode {
        Mode::Write(write, ..) => Some(*write),
        Mode::Read(..) => None,
    };
    let picks = match look.mode {
        Mode::Read(_, _, picks) => *picks,
        Mode::Write(..) => None,
    };
    let comments = in_blocks(
        match look.mode {
            Mode::Read(..) => picks.map_or(&[][..], |p| p.comments),
            Mode::Write(write, ..) => &write.comments,
        },
        i,
        i + 1,
    );
    let mut content = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut chips: Vec<Range<usize>> = Vec::new();
    let mut links: Vec<(Range<usize>, &str)> = Vec::new();
    let mut struck: Vec<Range<usize>> = Vec::new();
    for run in &block.runs {
        let start = content.len();
        if code {
            content.push_str(&run.text.replace('\t', "        "));
        } else {
            content.push_str(&run.text);
        }
        let range = start..content.len();
        let marks = &run.marks;
        if code || range.is_empty() || run.text == "\n" || *marks == Default::default() {
            continue;
        }
        let mut span = Span::new(range.start, range.end);
        if marks.code {
            // app.css `code` sets its whole font, so bold and italic stop here.
            span = span.mono().size(t.t_data.size).weight(t.t_data.weight);
            span.italic = false;
            chips.push(range.clone());
        } else {
            if marks.bold {
                span = span.weight(700.); // app.css b, the browser's bold
            }
            if marks.italic {
                span = span.italic();
            }
            if let Some((href, _)) = &marks.link {
                span = span.color(t.accent);
                links.push((range.clone(), href));
            }
        }
        if span != Span::new(range.start, range.end) {
            spans.push(span);
        }
        if marks.strike && !marks.code {
            struck.push(range);
        }
    }

    let text_len = content.len();
    let spelling = write.and_then(|w| {
        // Chromium keeps checklist marks only in the item with the caret.
        if w.selection.head.block != i && tasks(block).next().is_some() {
            return None;
        }
        if code {
            (w.spelling)(i, &block.text())
        } else {
            (w.spelling)(i, &content)
        }
    });
    let caret = write
        .filter(|w| w.selection.head.block == i)
        .map(|w| shown_offset(block, w.selection.head.offset).min(content.len()));
    // Text being composed pushes what follows it along.
    let composing = write
        .zip(caret)
        .filter(|(w, _)| !w.preedit.is_empty())
        .map(|(w, at)| {
            content.insert_str(at, &w.preedit);
            at..at + w.preedit.len()
        });
    let shift = |range: Range<usize>| match &composing {
        Some(c) => {
            let along = |p: usize| if p > c.start { p + c.len() } else { p };
            along(range.start)..along(range.end)
        }
        None => range,
    };
    if composing.is_some() {
        for span in &mut spans {
            let range = shift(span.start as usize..span.end as usize);
            (span.start, span.end) = (range.start as u32, range.end as u32);
        }
    }
    // An empty line still has a height, a place for the caret and something to select.
    let blank = content.is_empty();
    match write {
        Some(_) if blank || content.ends_with('\n') => content.push('\u{200b}'),
        None if blank && code => content.push(' '),
        _ => {}
    }
    let len = content.len();
    // `break-spaces`: Rune lets a space hang past a line's end. A box of no size behind it,
    // never broken from it, makes the space take its room; a second one, between two spaces,
    // is where their run may break. `pre` is `pre-wrap`, which hangs.
    let spaces: Vec<(usize, bool)> = if code {
        Vec::new()
    } else {
        content
            .match_indices(hangs)
            .map(|(at, space)| {
                let after = at + space.len();
                (after, content[after..].starts_with(hangs))
            })
            .collect()
    };

    let sel_range = write
        .and_then(|w| selected(w, block, i, text_len))
        .map(|r| if blank { 0..len } else { shift(r) });

    let mut lines: Vec<TextDecoration> = Vec::new();
    for range in struck {
        push_decoration(
            &mut lines,
            shift(range),
            sel_range.as_ref(),
            t.ink,
            TextDecoration::strikethrough,
        );
    }
    for (range, _) in &links {
        push_decoration(
            &mut lines,
            shift(range.clone()),
            sel_range.as_ref(),
            t.ink,
            |r| {
                TextDecoration::underline(r).offset(3.) // app.css .lnk
            },
        );
    }
    if let Some(c) = &composing {
        lines.push(TextDecoration::underline(c.clone()));
    }
    if let Some(marks) = spelling {
        for mark in marks.iter() {
            let range = shown_offset(block, mark.start)..shown_offset(block, mark.end);
            // A word being composed has no mark.
            let at = composing.as_ref().map(|c| c.start);
            if at.is_some_and(|at| range.start <= at && at <= range.end) {
                continue;
            }
            let code = code || chips.iter().any(|c| c.contains(&mark.start));
            lines.push(misspelled(shift(range), look.style, code));
        }
    }
    let mut marked = Vec::new();
    for c in comments {
        let range = shift(c.range.start.min(len)..c.range.end.min(len));
        if c.bare {
            marked.push(TextHighlight::caret(range.start, Color::TRANSPARENT).key(c.key.as_str()));
            continue;
        }
        let mut mark = TextHighlight::new(range.clone(), t.unseen())
            .pad(0.)
            .radius(0.)
            .vpad(0.);
        if c.open {
            // app.css .anc--on
            mark = TextHighlight::new(range, t.mark)
                .pad(0.)
                .radius(3.) // app.css .anc--on
                .vpad(0.);
        } else {
            // app.css .anc--bg: 1.5px dashed, a little under the words
            let ink = if c.hover { t.ink_3 } else { t.line_strong };
            lines.push(
                TextDecoration::underline(range)
                    .dashed()
                    .thickness(1.) // Chrome draws 1.5px as 1px
                    .offset(4.)
                    .color(ink),
            );
        }
        marked.push(mark.key(c.key.as_str()));
    }

    let mut words = text(content).font(look.style).color(look.ink).wrap();
    // Rune lays a box of no width as if it were not there.
    let slot = InlineBox::new(0.001, 0.);
    for (at, more) in spaces {
        words = words.inline(at, slot.keep_with_prev(true), el());
        if more {
            words = words.inline(at, slot, el());
        }
    }
    if !spans.is_empty() {
        words = words.spans(spans);
    }
    if !lines.is_empty() {
        words = words.text_decorations(lines);
    }
    if comments.iter().any(|c| c.hover) {
        words = words.cursor(Cursor::Pointer); // app.css .anc--bg
    }
    for range in chips {
        let chip = SpanBox::new()
            .bg(t.sunk)
            .pad(t.sp_1)
            .vpad(0.)
            .radius(t.r_sm);
        words = words.span_box(shift(range), chip);
    }
    let Some(write) = write else {
        words = words.select_text();
        let linked = !links.is_empty();
        for (range, href) in links {
            let focus = LinkPaint::new().ring(t.accent, 2.); // app.css :focus-visible
            words = words.link(Link::new(range, href.to_owned()).focused(focus));
        }
        words = words.text_highlights(marked);
        if let Some(picks) = picks {
            words = words.key(format!("{}t{i}", picks.prefix));
        }
        if let Mode::Read(_, Some(marks), _) = look.mode {
            let found = marks.at.iter().filter(|(block, ..)| *block == i);
            words = words
                .key(format!("{}t{i}", marks.prefix))
                .text_highlights(found.map(|(_, range, name)| {
                    TextHighlight::new(range.clone(), t.unseen())
                        .pad(0.)
                        .radius(0.)
                        .vpad(0.)
                        .key(name.as_str())
                }));
        }
        return match look.mode {
            Mode::Read(press, ..) if linked => words.on_link(*press),
            _ => words,
        };
    };

    let mut highlights = marked;
    if let Some(range) = sel_range {
        // Chrome's: square, from glyph to glyph and the whole height of the line.
        let TextStyle {
            size, line_height, ..
        } = look.style;
        let selection = TextHighlight::new(range, t.accent_soft) // app.css ::selection
            .color(t.ink)
            .pad(0.)
            .radius(0.)
            .vpad((line_height - size * 1.28).max(0.) / 2.); // the fonts' own height
        highlights.push(selection);
    }
    if let Some(at) = caret {
        let at = composing
            .as_ref()
            .map_or(at, |c| c.start + write.preedit_at);
        let shown = write.focused && write.caret && write.selection.is_empty();
        // Kept, all but unseen, when it does not show: moves and scrolling find it.
        let ink = t.accent.alpha(if shown { 1. } else { 0.001 }); // app.css caret-color
        highlights.push(TextHighlight::caret(at, ink).caret_width(1.).key(CARET));
    }
    if let Some(from) = write.menu.filter(|from| from.block == i) {
        // What is composed is not yet in the block: past the caret it counts byte for byte.
        let head = write.selection.head.offset;
        let at = shown_offset(block, from.offset.min(head)) + from.offset.saturating_sub(head);
        let mark = TextHighlight::caret(at, Color::TRANSPARENT);
        highlights.push(mark.caret_width(1.).key(MENU_AT));
    }
    if write.reader == Reader::Letters {
        let key: Arc<str> = crate::field::assist::letters_key(i).into();
        // A caret before each letter of the block's own text and of what is composed, and one
        // at the end.
        let mut text = block.text();
        if composing.is_some() {
            text.insert_str(write.selection.head.offset, &write.preedit);
        }
        let mut offset = 0;
        let stops = text.chars().map(|ch| {
            offset += if code && ch == '\t' { 8 } else { ch.len_utf8() };
            offset
        });
        highlights.extend(std::iter::once(0).chain(stops).map(|at| {
            TextHighlight::caret(at, Color::TRANSPARENT)
                .caret_width(1.)
                .key(key.clone())
        }));
    }
    let mut words = words.key(format!("{}t{i}", write.prefix));
    if !highlights.is_empty() {
        words = words.text_highlights(highlights);
    }
    if write.reader != Reader::Off {
        words.a11y_hidden()
    } else {
        words
    }
}

/// Chromium's dots: 2 across, every 4, their top a point under the baseline. Rune places a line
/// from the font's own underline, which the two fonts put at these parts of their size.
pub(crate) fn misspelled(range: Range<usize>, style: TextStyle, code: bool) -> TextDecoration {
    let under = if code {
        theme().t_data.size * 0.075
    } else {
        style.size * 0.1
    };
    TextDecoration::underline(range)
        .dotted()
        .thickness(2.)
        .offset(1. - under)
        .color(tokens::spelling())
}

/// Splits a decoration around an active selection so the selected part takes `ink`
/// (app.css `::selection { color: var(--ink) }`).
fn push_decoration(
    lines: &mut Vec<TextDecoration>,
    range: Range<usize>,
    sel: Option<&Range<usize>>,
    ink: Color,
    make: fn(Range<usize>) -> TextDecoration,
) {
    if let Some(sel) = sel
        && sel.start < range.end
        && sel.end > range.start
    {
        let (a, b) = (range.start.max(sel.start), range.end.min(sel.end));
        if range.start < a {
            lines.push(make(range.start..a));
        }
        lines.push(make(a..b).color(ink));
        if b < range.end {
            lines.push(make(b..range.end));
        }
    } else {
        lines.push(make(range));
    }
}

fn line<S: 'static>(block: &Block, i: usize, look: Look<'_, S>) -> El {
    words(block, i, look)
        .wrap_anywhere() // app.css .ProseMirror word-wrap
        .min_h(look.style.line_height)
}

/// app.css `.doc-text :is(h1, h2, h3)`; the smaller ones are the browser's own.
fn heading<S>(level: u8, mut look: Look<'_, S>) -> Look<'_, S> {
    let (size, weight, height) = match level {
        1..=3 => (19., 600., 1.35), // app.css .doc-text h1
        4 => (16., 700., 1.6),      // Chrome's h4
        5 => (13.28, 700., 1.6),    // Chrome's h5
        _ => (10.72, 700., 1.6),    // Chrome's h6
    };
    look.style.size = size;
    look.style.weight = weight;
    look.style.line_height = size * height;
    look
}

/// Where a block sits: a top one is `.tiptap > *`, which takes away the padding and margins the
/// kinds have of their own.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Top,
    /// Inside a quote or a list, this many lists deep.
    In(u8),
}

/// Block `i`, which is in no more containers.
fn leaf<S: 'static, B: Borrow<Block>>(blocks: &[B], i: usize, at: At, look: Look<'_, S>) -> El {
    let t = theme();
    let block: &Block = blocks[i].borrow();
    let top = at == At::Top;
    let drawn = match block.kind {
        Kind::Paragraph => line(block, i, look).role("paragraph").copy_breaks(1, 2),
        Kind::Heading(level) => {
            let words = line(block, i, heading(level, look))
                .role("heading")
                .level(u32::from(level))
                .copy_breaks(1, 2);
            if top || level > 3 {
                words
            } else {
                words.mt(t.sp_4) // app.css .doc-text h1
            }
        }
        Kind::Code(_) => {
            let code = Look {
                style: t.t_data,
                ..look
            };
            let words = words(block, i, code)
                .wrap_anywhere()
                .text_indent(t.sp_1) // app.css code, on the first line
                .copy_breaks(1, 2);
            if top {
                words
            } else {
                col().px(t.sp_4).py(t.sp_3).fill(t.sunk).child(words)
            }
        }
        Kind::Rule => {
            let mut line = rule(t, block.path.is_empty());
            // The left edge of a nested rule can lie outside the field's hit area.
            if let Mode::Write(write, _) = look.mode
                && !block.path.is_empty()
            {
                let side = el()
                    .absolute(-t.sp_2, 0.)
                    .w(t.sp_2)
                    .h_full()
                    .data(Spot::Left(i));
                line = line.child((write.pointer)(side, false));
            }
            beside(line, i, true, reach(blocks, i, i + 1), look)
        }
    };
    // ProseMirror's drop cursor: a line across, where what is dragged would land.
    let Mode::Write(write, _) = look.mode else {
        return drawn;
    };
    match write.drop {
        Some((block, after)) if block == i => {
            let line = el().h(1.).fill(look.ink).key(DROP_LINE);
            let (top, bottom) = if after {
                (None, Some(-1.))
            } else {
                (Some(-1.), None)
            };
            col()
                .child(drawn)
                .child(line.pin(top, Some(0.), bottom, Some(0.)))
        }
        _ => drawn,
    }
}

/// The end of the run of blocks from `from` that are in the same container at `depth`; one block
/// where there is none.
fn end<B: Borrow<Block>>(blocks: &[B], from: usize, to: usize, depth: usize) -> usize {
    let at = |i: usize| blocks[i].borrow().path.get(depth).map(Frame::id);
    let Some(id) = at(from) else {
        return from + 1;
    };
    (from + 1..to).find(|&i| at(i) != Some(id)).unwrap_or(to)
}

/// The runs of the blocks `from..to` in one container each at `depth`.
fn groups<B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    depth: usize,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut next = from;
    std::iter::from_fn(move || {
        (next < to).then(|| {
            let from = next;
            next = end(blocks, from, to, depth);
            (from, next)
        })
    })
}

/// The blocks `from..to`, which share their containers above `depth`.
fn pieces<S: 'static, B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    depth: usize,
    at: At,
    look: Look<'_, S>,
) -> Vec<El> {
    groups(blocks, from, to, depth)
        .map(|(from, to)| {
            let inside = piece(blocks, from, to, depth, at, look);
            gapped(inside, from, to, depth, look)
        })
        .collect()
}

fn piece<S: 'static, B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    depth: usize,
    at: At,
    look: Look<'_, S>,
) -> El {
    let t = theme();
    let lists = match at {
        At::Top => 0,
        At::In(lists) => lists,
    };
    match blocks[from].borrow().path.get(depth) {
        None => leaf(blocks, from, at, look),
        Some(Frame::Quote(_)) => {
            let inside = col().children(pieces(blocks, from, to, depth + 1, At::In(lists), look));
            if at == At::Top {
                inside
            } else {
                inside
                    .pl(t.sp_4) // app.css .doc-text blockquote
                    .border_sides([0., 0., 0., 3.], t.line_strong) // app.css .doc-text blockquote
                    .border_layout()
            }
        }
        Some(Frame::List { kind, .. }) => list(blocks, from, to, depth, *kind, lists, at, look),
        Some(Frame::Table(_)) => table(blocks, from, to, depth, look),
        // Only ever inside a list or a table, which draw them.
        Some(_) => col().children(pieces(blocks, from, to, depth + 1, at, look)),
    }
}

/// app.css `.doc-text ul`, `ol` and `li`.
#[allow(clippy::too_many_arguments)]
fn list<S: 'static, B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    depth: usize,
    kind: ListKind,
    lists: u8,
    at: At,
    look: Look<'_, S>,
) -> El {
    let t = theme();
    let tasks = kind == ListKind::Task;
    let pad = match (at == At::Top, tasks) {
        (true, _) => 0.,
        (false, true) => t.sp_2, // app.css .doc-text ul[data-type="taskList"]
        (false, false) => t.sp_5, // app.css .doc-text ul
    };
    let rows = groups(blocks, from, to, depth + 1)
        .enumerate()
        .map(|(n, (from, to))| {
            let inside =
                col().children(pieces(blocks, from, to, depth + 2, At::In(lists + 1), look));
            if tasks {
                // app.css gives the box no row of its own, so it stands on a line above the words.
                let (id, done) = match blocks[from].borrow().path.get(depth + 1) {
                    Some(Frame::Item { id, checked }) => (*id, *checked),
                    _ => (0, false),
                };
                let said: String = (from..to)
                    .map(|i| blocks[i].borrow().text().replace('\n', ""))
                    .collect();
                let said = if said.is_empty() {
                    "empty task item"
                } else {
                    &said
                };
                let mut mark = checkbox(done, t).label(format!("Task item checkbox for {said}"));
                match look.mode {
                    Mode::Write(write, boxes) => {
                        let n = boxes.get(&id).copied().unwrap_or(0);
                        mark = (write.tick)(mark, n);
                    }
                    // The old read page's boxes are stops of their own, which change nothing.
                    Mode::Read(_, _, Some(_)) => mark = mark.focusable(true),
                    Mode::Read(..) => {}
                }
                return col()
                    .role("listitem")
                    .level(u32::from(lists) + 1)
                    .child(row().h(look.style.line_height).child(mark))
                    .child(inside);
            }
            let marker = match kind {
                ListKind::Ordered(first) => text(format!("{}.", first + n as u64))
                    .font(look.style)
                    .color(look.ink)
                    .align(Align::End)
                    .absolute(-44., 0.) // app.css ol, Chrome's outside marker
                    .w(40.), // app.css ol, Chrome's outside marker
                ListKind::Bullet | ListKind::Task => bullet(lists, look),
            };
            col()
                .role("listitem")
                .level(u32::from(lists) + 1)
                .child(marker.a11y_hidden())
                .child(inside)
        });
    col().role("list").pl(pad).gap(t.sp_1).children(rows)
}

/// Chrome's disc, circle and square, as content.rs draws the disc of a message's list.
fn bullet<S>(depth: u8, look: Look<'_, S>) -> El {
    let dot = el()
        .absolute(-16., look.style.line_height / 2. - 2.) // app.css .msg-list, as Chrome draws its disc
        .size(5., 5.); // app.css .msg-list, as Chrome draws its disc
    match depth {
        0 => dot.radius(2.5).fill(look.ink), // app.css checkbox, as Chrome draws it
        1 => dot.radius(2.5).border(1., look.ink), // app.css checkbox, as Chrome draws it
        _ => dot.fill(look.ink),
    }
}

/// Chrome's own checkbox, which the old page leaves as it is.
fn checkbox(done: bool, t: Theme) -> El {
    let mark = el()
        .role("checkbox")
        .checked(done)
        .mt(6.) // app.css checkbox, on the baseline
        .size(13., 13.) // app.css checkbox, as Chrome draws it
        .radius(2.5); // app.css checkbox, as Chrome draws it
    if done {
        let tick = vec![[0., 3.5], [2.8, 6.3], [8., 0.5]];
        mark.fill(browser::blue()).child(
            el().absolute(2.5, 3.)
                .size(8., 7.)
                .shape(rune::Shape::new().stroke(tick, 1.8, browser::white())),
        )
    } else {
        mark.fill(browser::white())
            .border(t.line_w, browser::edge())
    }
}

/// app.css `.doc-text table`: equal columns, borders collapsed into one line each.
fn table<S: 'static, B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    depth: usize,
    look: Look<'_, S>,
) -> El {
    let t = theme();
    let columns = groups(blocks, from, end(blocks, from, to, depth + 1), depth + 2).count();
    let lines = groups(blocks, from, to, depth + 1).map(|(from, to)| {
        let draw = || {
            let mut cells = groups(blocks, from, to, depth + 2);
            let head = matches!(
                blocks[from].borrow().path.get(depth + 2),
                Some(Frame::Cell { header: true, .. })
            );
            let mut look = Look {
                style: t.t_body,
                ..look
            };
            if head {
                look.style.weight = 600.; // app.css .doc-text th
                look.ink = t.ink_3;
            }
            row()
                .role("row")
                .items_stretch()
                .children((0..columns).map(|_| {
                    let inside = cells.next().map(|(from, to)| {
                        let align = match blocks[from].borrow().path.get(depth + 2) {
                            Some(Frame::Cell { align, .. }) => match align {
                                Column::Start => Align::Start,
                                Column::Center => Align::Center,
                                Column::End => Align::End,
                            },
                            _ => Align::Start,
                        };
                        (from..to).map(move |i| {
                            let block: &Block = blocks[i].borrow();
                            let inside =
                                if block.path.len() == depth + 3 && block.kind == Kind::Paragraph {
                                    line(block, i, look).align(align)
                                } else {
                                    piece(blocks, i, i + 1, depth + 3, At::In(0), look)
                                };
                            gapped(inside, i, i + 1, depth + 3, look)
                        })
                    });
                    let cell = col()
                        .role(if head { "columnheader" } else { "cell" })
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .flex_basis(0.)
                        .justify_center()
                        .min_h(38.) // app.css .doc-text td
                        .px(t.sp_3)
                        .border_sides([0., t.line_w, t.line_w, 0.], t.line_strong)
                        .border_layout()
                        .children(inside.into_iter().flatten());
                    if head { cell.fill(t.sunk) } else { cell }
                }))
        };
        match look.mode {
            Mode::Read(..) => draw(),
            Mode::Write(write, boxes) => rune::memo(
                format!("table-{depth}-{from}"),
                (columns, written_version(blocks, from, to, write, boxes)),
                draw,
            ),
        }
    });
    let table = col()
        .role("table")
        .border_sides([t.line_w, 0., 0., t.line_w], t.line_strong)
        .border_layout()
        .children(lines);
    beside(table, from, false, reach(blocks, from, to), look)
}

/// Chrome's `hr`, a sunken box of no height; at the top of the document with the padding and
/// corners of a top block.
fn rule(t: Theme, top: bool) -> El {
    let [dark, light] = tokens::rule();
    let under = if top { 5. } else { 1. };
    let line = el()
        .absolute(if top { t.sp_1 } else { 0. }, under) // app.css hr, the lower border
        .right_frac(0.)
        .h(t.line_w)
        .fill(light);
    let rule = el()
        .role("separator")
        .border_sides([t.line_w, 0., 0., t.line_w], dark)
        .child(line);
    if top {
        rule.mx(-t.sp_2)
            .h(6.) // app.css .doc-text .tiptap > *, its padding and the two borders
            .radius(t.r_sm)
    } else {
        rule.h(2.) // app.css hr, its two borders
    }
}

/// What makes a written rule (`rule`) or table one to press on and beside: it takes half the
/// room to a neighbour (`reach` above and below), without moving anything.
fn beside<S>(piece: El, from: usize, rule: bool, reach: [bool; 2], look: Look<'_, S>) -> El {
    let Mode::Write(write, _) = look.mode else {
        return piece;
    };
    let name = if rule { 'r' } else { 'g' };
    let piece = piece.key(format!("{}{name}{from}", write.prefix));
    let piece = if rule {
        piece.data(Spot::Rule(from))
    } else {
        piece
    };
    let [up, down] = reach.map(|reach| if reach { REACH } else { 0. });
    let mut room = col().mt(-up).pt(up).mb(-down).pb(down);
    if rule {
        let t = theme();
        room = room.ml(-t.sp_2).pl(t.sp_2);
    }
    room.data(Spot::Near(from)).child(piece)
}

/// Two rules of one quote touch: neither reaches into the other.
fn reach<B: Borrow<Block>>(blocks: &[B], from: usize, to: usize) -> [bool; 2] {
    let block = |i: usize| blocks.get(i).map(|b| b.borrow());
    let path = |i: usize| block(i).map(|b: &Block| &b.path);
    let rule = |i: usize| block(i).is_some_and(|b: &Block| b.kind == Kind::Rule);
    let touching =
        |i: usize| rule(i) && path(from).is_some_and(|p| !p.is_empty() && path(i) == Some(p));
    [from == 0 || !touching(from - 1), !touching(to)]
}

/// Where the caret stands when it is before or after the node `from..to` at `depth`, not in a
/// line (ProseMirror's gap cursor): true for after.
fn gap<S>(from: usize, to: usize, depth: usize, look: Look<'_, S>) -> Option<(bool, El)> {
    let Mode::Write(write, _) = look.mode else {
        return None;
    };
    let sel = write.selection;
    let Hold::Gap { depth: at, after } = sel.hold else {
        return None;
    };
    if !write.focused || at != depth || !(from..to).contains(&sel.head.block) {
        return None;
    }
    let ink = if write.caret {
        tokens::gap_caret()
    } else {
        Color::TRANSPARENT
    };
    let line = el().size(20., 1.).fill(ink).key(CARET_GAP);
    Some((after, line))
}

/// [`piece`] with the gap cursor beside it, which takes no room inside another piece.
fn gapped<S: 'static>(inside: El, from: usize, to: usize, depth: usize, look: Look<'_, S>) -> El {
    let Some((after, line)) = gap(from, to, depth, look) else {
        return inside;
    };
    let (top, bottom) = if after {
        (None, Some(1.))
    } else {
        (Some(-2.), None)
    };
    col()
        .child(inside)
        .child(line.pin(top, None, bottom, Some(0.)))
}

/// app.css `.doc-text .tiptap > *`, and in edit mode its handle.
fn top<S: 'static, B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    look: Look<'_, S>,
) -> El {
    let t = theme();
    let first: &Block = blocks[from].borrow();
    if first.path.is_empty() && first.kind == Kind::Rule {
        // The comment button follows the rule itself, outside the extra hit area.
        return col().child(beside(rule(t, true), from, true, [true; 2], look));
    }
    let mut holder = holder(t);
    holder = match (first.path.first(), &first.kind) {
        (None, Kind::Code(_)) => holder.fill(t.sunk),
        (Some(Frame::Quote(_)), _) => holder
            .border_sides([0., 0., 0., 3.], t.line_strong) // app.css .doc-text blockquote
            .border_layout(),
        _ => holder,
    };
    // Chromium reads the ::before handle before the block's words.
    if let Mode::Write(write, _) = look.mode {
        holder = handled(holder, t, &*write.pointer);
    }
    holder
        .child(piece(blocks, from, to, 0, At::Top, look))
        .hover_group_shared(wash(from))
}

/// What the piece starting at block `from` is hovered as, with a grip drawn over it: the old
/// page's grips are inside their block.
pub(crate) fn wash(from: usize) -> String {
    format!("doc-wash-{from}")
}

fn holder(t: Theme) -> El {
    col()
        .mx(-t.sp_2)
        .px(t.sp_2)
        .py(2.) // app.css .doc-text .tiptap > *
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_motion(super::controls::tap(t), super::controls::tap(t))
}

/// app.css `.doc-body--edit .tiptap > *::before`: how far left of its block the handle stands.
const GRIP_LEFT: f32 = 22.;

/// How far the text begins to the right of a handle's left edge.
pub(crate) fn past_grip() -> f32 {
    GRIP_LEFT + theme().sp_2
}

/// In edit mode, the piece's handle. It is part of its block: the pointer finds it before it
/// shows, and a press there is one at the block's start.
fn handled(holder: El, t: Theme, pointer: &dyn Fn(El, bool) -> El) -> El {
    let shown = text("⠿")
        .font(t.t_body) // app.css .doc-body--edit .tiptap > *::before, 15px/1.6
        .color(t.ink_3)
        .align(Align::Center)
        .w_full()
        .group_opacity(0., 1.);
    let handle = col()
        .absolute(-GRIP_LEFT, 2.) // app.css .doc-body--edit .tiptap > *::before
        .w(18.) // app.css .doc-body--edit .tiptap > *::before
        .cursor(Cursor::Grab)
        .child(shown);
    holder.hover_group().child(pointer(handle, true))
}

/// The pieces at the top of the document.
fn tops<B: Borrow<Block>>(blocks: &[B]) -> impl Iterator<Item = (usize, usize)> + '_ {
    groups(blocks, 0, blocks.len(), 0)
}

pub(crate) fn region(key: &str) -> El {
    col()
        .key(key.to_owned())
        .role("region")
        .label("The document's text")
        .w_full()
}

fn look<'a, S>(mode: &'a Mode<'a, S>) -> Look<'a, S> {
    let t = theme();
    Look {
        style: t.t_lead,
        ink: t.ink,
        mode,
    }
}

/// A text that is read copies as the one being written does: its shape, not the drawn letters.
/// `text` is what [`marked`] or [`commented`] drew of `blocks`.
pub fn copies(text: El, blocks: &Arc<[Block]>) -> El {
    let both = |blocks: Arc<[Block]>, html: bool| {
        move |selection: &TextSelection| {
            let ends = selection.texts().iter().filter(|t| t.is_selected());
            let ends = ends.filter_map(|t| {
                let (_, i) = t.key()?.rsplit_once('t')?;
                let i: usize = i.parse().ok()?;
                let block = blocks.get(i)?;
                let at = |byte| Pos::new(i, block_offset(block, byte));
                Some((at(t.range().start), at(t.range().end)))
            });
            let (from, to) = ends.reduce(|all, one| (all.0, one.1))?;
            let (plain, rich) = copy_between(&blocks, from, to);
            // Chromium's mark, without which other apps misread the letters.
            Some(if html {
                format!("<meta charset='utf-8'>{rich}")
            } else {
                plain
            })
        }
    };
    text.selection_copy(both(Arc::clone(blocks), false))
        .selection_copy_html(both(Arc::clone(blocks), true))
}

/// app.css `.doc-body` and `.tiptap`: the text, each top block drawn again only when `rev` or the
/// look changes.
pub fn body<S: 'static>(key: &str, rev: u64, blocks: &[Block], press: Press<S>) -> El {
    marked(key, rev, blocks, press, None)
}

/// [`body`] with places in it to be found. `rev` changes when `marks` do.
pub fn marked<S: 'static>(
    key: &str,
    rev: impl Hash + Copy,
    blocks: &[Block],
    press: Press<S>,
    marks: Option<&Marks>,
) -> El {
    read(key, rev, blocks, press, marks, None)
}

/// [`body`] with the words the comments are about, and words that can be picked for more.
pub fn commented<S: 'static>(
    key: &str,
    rev: u64,
    blocks: &[Block],
    press: Press<S>,
    picks: &Picks<'_>,
) -> El {
    read(key, rev, blocks, press, None, Some(picks))
}

fn read<S: 'static>(
    key: &str,
    rev: impl Hash + Copy,
    blocks: &[Block],
    press: Press<S>,
    marks: Option<&Marks>,
    picks: Option<&Picks<'_>>,
) -> El {
    let mode = Mode::Read(press, marks, picks);
    let comments = picks.map_or(&[][..], |p| p.comments);
    let look = look(&mode);
    region(key)
        .gap(theme().sp_2)
        .children(tops(blocks).enumerate().map(|(n, (from, to))| {
            let id = format!("{key}-{n}");
            let mut about = DefaultHasher::new();
            in_blocks(comments, from, to).hash(&mut about);
            // The ink stands for light or dark.
            let version = (rev, look.ink.r.to_bits(), about.finish());
            rune::memo(id.clone(), version, || {
                let piece = top(blocks, from, to, look).key(id.clone());
                match picks {
                    Some(picks) => (picks.over)(piece, n),
                    None => piece,
                }
            })
        }))
}

/// The checklist items `block` is in, outermost first.
fn tasks(block: &Block) -> impl Iterator<Item = u32> + '_ {
    block.path.windows(2).filter_map(|pair| match pair {
        [
            Frame::List {
                kind: ListKind::Task,
                ..
            },
            Frame::Item { id, .. },
        ] => Some(*id),
        _ => None,
    })
}

/// Checklist items in Tab order, with the top-level row to reveal. An item spans
/// consecutive blocks, so only its first block starts a new stop.
pub(crate) fn boxes(blocks: &[Rc<Block>]) -> impl Iterator<Item = (u32, usize)> + '_ {
    tops(blocks).enumerate().flat_map(move |(row, (from, to))| {
        (from..to).flat_map(move |i| {
            tasks(&blocks[i])
                .filter(move |&id| i == from || !tasks(&blocks[i - 1]).any(|parent| parent == id))
                .map(move |id| (id, row))
        })
    })
}

/// A table row can keep its layout when another row in the same piece changes.
fn written_version<B: Borrow<Block>>(
    blocks: &[B],
    from: usize,
    to: usize,
    write: &Writing,
    boxes: &HashMap<u32, usize>,
) -> impl Hash {
    let sel = write.selection;
    let mut hasher = DefaultHasher::new();
    from.hash(&mut hasher);
    for b in &blocks[from..to] {
        b.borrow().hash(&mut hasher);
    }
    write.spelled.hash(&mut hasher);
    // What a box is counted as depends on the blocks above.
    in_blocks(&write.comments, from, to).hash(&mut hasher);
    blocks[from..to]
        .iter()
        .find_map(|b| tasks(b.borrow()).next())
        .map(|id| boxes[&id])
        .hash(&mut hasher);
    if write.focused && !sel.is_empty() && sel.start().block < to && sel.end().block >= from {
        let (start, end) = (sel.start(), sel.end());
        (start.block, start.offset, end.block, end.offset).hash(&mut hasher);
    }
    if (from..to).contains(&sel.head.block) {
        (sel.head.block, sel.head.offset, sel.is_empty(), sel.hold).hash(&mut hasher);
        (write.focused, write.caret, &write.preedit, write.preedit_at).hash(&mut hasher);
        write.menu.map(|at| at.offset).hash(&mut hasher);
    }
    write
        .drop
        .filter(|(block, _)| (from..to).contains(block))
        .hash(&mut hasher);
    (hasher.finish(), theme().ink.r.to_bits(), write.reader)
}

/// [`body`] while it is written: only the top blocks near the window are built, each drawn again
/// only when what it shows changes. `pieces` are [`piece_ranges`] of the blocks.
pub(crate) fn written<S: 'static>(
    key: &str,
    blocks: Vec<Rc<Block>>,
    pieces: Vec<(usize, usize)>,
    write: Writing,
) -> El {
    let name = key.to_owned();
    let count = pieces.len();
    // Even a short document can wrap to many screens beside the cards.
    // Keep their anchors measurable before the first scroll.
    let keep = if write.comments.is_empty() { 0 } else { 32 };
    let boxes: HashMap<_, _> = boxes(&blocks)
        .enumerate()
        .map(|(n, (id, _))| (id, n))
        .collect();
    col()
        .key(key.to_owned())
        .w_full()
        .gap(theme().sp_2)
        .growth(GrowthSpec::default())
        .virtual_keep_mounted_up_to(keep)
        .virtual_rows(
            count,
            40.,
            move |_: &S, n| row_key(&name, n).into(),
            move |_: &S, n| {
                let mode = Mode::<S>::Write(&write, &boxes);
                let look = look(&mode);
                let (from, to) = pieces[n];
                let version = written_version(&blocks, from, to, &write, &boxes);
                let id = row_key("written", n);
                rune::memo(id, version, || {
                    let piece = (write.over)(top(&blocks, from, to, look), n);
                    let Some((after, line)) = gap(from, to, 0, look) else {
                        return piece;
                    };
                    // At the top it is a piece of its own, with a piece's room.
                    let t = theme();
                    let line = handled(
                        holder(t).child(line.absolute(t.sp_2, -2.)),
                        t,
                        &*write.pointer,
                    );
                    let pair = col().gap(t.sp_2);
                    if after {
                        pair.child(piece).child(line)
                    } else {
                        pair.child(line).child(piece)
                    }
                })
            },
        )
}

/// The key of the `n`th piece of a document being written.
pub(crate) fn row_key(key: &str, n: usize) -> String {
    format!("{key}-{n}")
}

/// The first and last block of each piece at the top of a document.
pub(crate) fn piece_ranges<B: Borrow<Block>>(blocks: &[B]) -> Vec<(usize, usize)> {
    tops(blocks).collect()
}

#[cfg(test)]
#[path = "doc_tests.rs"]
mod tests;
