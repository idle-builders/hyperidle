//! A window that edits one Markdown file in place, to try the approach out: the text is drawn
//! by ordinary Rune text elements, and the caret, selection, keys and input methods are ours.
//!
//!     cargo run -p hyperidle-editor --example editor -- [file.md] [Rune flags]
//!     cargo run -p hyperidle-editor --example editor -- --bench file.md
//!
//! Cmd+S writes the file. `--features rune/tooling` adds Rune's flags for pictures and replayed
//! input.

use std::ops::Range;

use hyperidle_editor::{Block, Editor, Format, Frame, Kind, ListKind, Pos};
use rune::a11y::Action;
use rune::{
    A11yTextAction, App, AppSpec, Color, Cx, Drag, DragAutoScroll, El, Env, GrowthSpec, Ime, Key,
    KeyEvent, Mods, Phase, ScrollSpec, Span, TextDecoration, TextEdit, TextHighlight, TextStyle,
    Tx, col, el, row, text, text_input,
};

const SAMPLE: &str = include_str!("sample.md");
const SIZE: f32 = 15.0;

struct State {
    editor: Editor,
    file: Option<String>,
    /// What an input method is composing, shown at the caret but not yet in the text.
    preedit: String,
    /// Where the input method's own cursor is in `preedit`.
    preedit_at: usize,
    /// Where the caret was last drawn, in the window: the candidate window goes there.
    caret: [f32; 4],
    /// The blocks of each row of the list: a top-level piece, or one row of a table.
    rows: Vec<(usize, usize)>,
    /// The horizontal place a run of Up and Down keeps.
    goal: Option<f32>,
    /// Where a drag began.
    from: Pos,
    /// The last press: when, where, and how many in a row.
    pressed: (f64, [f32; 2], u32),
    started: std::time::Instant,
}

impl State {
    fn new(markdown: &str, file: Option<String>) -> Self {
        let mut state = State {
            editor: Editor::load(markdown),
            file,
            preedit: String::new(),
            preedit_at: 0,
            caret: [40.0, 10.0, 1.0, 20.0],
            rows: Vec::new(),
            goal: None,
            from: Pos::default(),
            pressed: (-1.0, [0.0; 2], 0),
            started: std::time::Instant::now(),
        };
        state.changed();
        state
    }

    /// Call after anything that may have changed the blocks.
    fn changed(&mut self) {
        let blocks = self.editor.blocks();
        self.rows.clear();
        // A long table must not be built whole for one of its rows on screen.
        let piece = |block: &Block| {
            let at = usize::from(matches!(block.path.first(), Some(Frame::Table(_))));
            block.path.get(at).map(Frame::id)
        };
        for (i, block) in blocks.iter().enumerate() {
            let id = piece(block);
            match self.rows.last_mut() {
                Some(last) if id.is_some() && piece(&blocks[last.0]) == id => last.1 = i + 1,
                _ => self.rows.push((i, i + 1)),
            }
        }
    }

    fn row_of(&self, block: usize) -> usize {
        self.rows.partition_point(|r| r.1 <= block)
    }

    fn move_to(&mut self, head: Pos, extend: bool) {
        let anchor = if extend {
            self.editor.selection().anchor
        } else {
            head
        };
        self.editor.select(anchor, head);
    }

    /// Scrolls just enough for the caret to be on screen.
    fn reveal(&self, tx: &mut Tx) {
        follow(tx, true);
    }

    /// The document as one plain text, blocks on lines of their own: what a screen reader
    /// reads, and the place in it of `at`.
    fn flat(&self, at: Pos) -> usize {
        let before = &self.editor.blocks()[..at.block];
        before.iter().map(|b| b.len() + 1).sum::<usize>() + at.offset
    }

    /// The place in the document of byte `at` of that plain text.
    fn pos(&self, mut at: usize) -> Pos {
        for (i, block) in self.editor.blocks().iter().enumerate() {
            if at <= block.len() {
                return Pos::new(i, at);
            }
            at -= block.len() + 1;
        }
        Pos::new(usize::MAX, usize::MAX)
    }
}

/// `retry`: the caret's row may not be built yet; bring it in and look again.
fn follow(tx: &mut Tx, retry: bool) {
    tx.read_highlights_after_layout("page", ["caret"], move |s: &mut State, batch, tx| {
        let found = batch.highlights.first().and_then(|h| h.as_ref());
        let Some((found, view)) = found.zip(batch.viewport_rect) else {
            if retry {
                let row = s.row_of(s.editor.selection().head.block);
                tx.scroll_into_view(format!("row{row}"));
                follow(tx, false);
            }
            return;
        };
        s.caret = found.window_rect;
        let [_, y, _, height] = found.viewport_rect;
        // Room for the next line, so that Up and Down find it drawn.
        let margin = 40.0;
        let to = if y < margin {
            margin
        } else if y + height > view[3] - margin {
            view[3] - height - margin
        } else {
            return;
        };
        // Nothing to do where the document ends that way already.
        let [at, max] = [batch.scroll_offset[1], batch.scroll_max[1]];
        if (y < to && at <= 0.0) || (y > to && at >= max) {
            return;
        }
        tx.scroll_key_to("caret", to);
        // Where it really went: the ends of the document stop the scroll.
        tx.read_highlights_after_layout("page", ["caret"], |s: &mut State, batch, _| {
            if let Some(Some(caret)) = batch.highlights.first() {
                s.caret = caret.window_rect;
            }
        });
    });
}

fn key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Mods {
        shift,
        alt,
        cmd,
        ctrl,
        ..
    } = event.mods;
    state.editor.set_time(state.started.elapsed().as_secs_f64());
    let head = state.editor.selection().head;
    if !matches!(event.key, Key::Up | Key::Down) {
        state.goal = None;
    }
    let length = state.editor.blocks()[head.block].len();
    match &event.key {
        Key::Text(t) if !cmd && !ctrl => state.editor.type_text(t),
        Key::Enter if shift => state.editor.line_break(),
        Key::Enter => state.editor.enter(),
        Key::Backspace if cmd && state.editor.selection().is_empty() => {
            // To the start of the line the caret is drawn on.
            with_caret(tx, true, move |_, [_, y, _, h], tx| {
                let id = format!("t{}", head.block);
                tx.text_offset_at(id, 0.0, y + h / 2.0, move |s: &mut State, offset, tx| {
                    let Some(offset) = offset.filter(|&o| o < head.offset) else {
                        return;
                    };
                    s.editor.select(Pos::new(head.block, offset), head);
                    s.editor.backspace();
                    s.changed();
                    s.reveal(tx);
                });
            });
            return true;
        }
        Key::Backspace | Key::Delete => {
            let forward = event.key == Key::Delete;
            if (alt || cmd) && state.editor.selection().is_empty() {
                let to = if cmd {
                    Pos::new(head.block, length)
                } else {
                    state.editor.step(head, forward, true)
                };
                state.editor.select(head, to);
            }
            if forward {
                state.editor.delete()
            } else {
                state.editor.backspace()
            }
        }
        Key::Tab => {
            if !state.editor.tab(shift) {
                return false;
            }
        }
        Key::Left | Key::Right => {
            let forward = event.key == Key::Right;
            let sel = state.editor.selection();
            if cmd {
                return line_edge(state, forward, shift, tx);
            }
            let to = if !shift && !sel.is_empty() {
                if forward { sel.end() } else { sel.start() }
            } else {
                state.editor.step(head, forward, alt)
            };
            state.move_to(to, shift);
        }
        Key::Home | Key::End => return line_edge(state, event.key == Key::End, shift, tx),
        Key::Up | Key::Down => {
            let down = event.key == Key::Down;
            if cmd {
                let last = state.editor.blocks().len() - 1;
                let to = if down {
                    Pos::new(last, state.editor.blocks()[last].len())
                } else {
                    Pos::default()
                };
                state.move_to(to, shift);
            } else {
                vertical(state, down, shift, tx);
                return true;
            }
        }
        Key::Command(c) => match (c, shift) {
            ('a', _) => state.editor.select_all(),
            ('z', false) => state.editor.undo(),
            ('z', true) => state.editor.redo(),
            ('b', _) => state.editor.format(Format::Bold),
            ('i', _) => state.editor.format(Format::Italic),
            ('c' | 'x', _) => {
                if let Some(copied) = state.editor.copy() {
                    tx.copy(copied);
                    if *c == 'x' {
                        state.editor.backspace();
                    }
                }
            }
            ('v', _) => tx.read_clipboard(|s: &mut State, content, tx| {
                s.editor.paste(content.text());
                s.changed();
                s.reveal(tx);
            }),
            ('s', _) => {
                if let Some(file) = &state.file
                    && let Err(error) = std::fs::write(file, state.editor.save())
                {
                    eprintln!("cannot save {file}: {error}");
                }
            }
            _ => return false,
        },
        _ => return false,
    }
    state.changed();
    state.reveal(tx);
    true
}

/// Where the caret is drawn, then `then` with its rectangle.
fn with_caret(
    tx: &mut Tx,
    retry: bool,
    then: impl FnOnce(&mut State, [f32; 4], &mut Tx) + 'static,
) {
    tx.read_highlights_after_layout("page", ["caret"], move |s: &mut State, batch, tx| {
        if let Some(caret) = batch.highlights.first().and_then(|h| h.as_ref()) {
            then(s, caret.window_rect, tx);
        } else if retry {
            // Scrolled away: its row is not built.
            let row = s.row_of(s.editor.selection().head.block);
            tx.scroll_into_view(format!("row{row}"));
            with_caret(tx, false, then);
        }
    });
}

/// Home and End: the far ends of the line the caret is drawn on.
fn line_edge(state: &mut State, end: bool, extend: bool, tx: &mut Tx) -> bool {
    let block = state.editor.selection().head.block;
    with_caret(tx, true, move |_, [_, y, _, h], tx| {
        let x = if end { 100_000.0 } else { 0.0 };
        tx.text_offset_at(
            format!("t{block}"),
            x,
            y + h / 2.0,
            move |s: &mut State, offset, tx| {
                if let Some(mut offset) = offset {
                    // The end of a wrapped line is also the start of the next, where the
                    // caret would be drawn: stop before the space.
                    let text = s.editor.blocks()[block].text();
                    if end && offset < text.len() && text[..offset].ends_with(' ') {
                        offset -= 1;
                    }
                    s.move_to(Pos::new(block, offset), extend);
                    s.reveal(tx);
                }
            },
        );
    });
    state.changed();
    true
}

/// Up and Down: the text under or over the caret, in this block or the next one.
fn vertical(state: &mut State, down: bool, extend: bool, tx: &mut Tx) {
    let block = state.editor.selection().head.block;
    with_caret(tx, true, move |s: &mut State, [x, y, _, h], tx| {
        let x = *s.goal.get_or_insert(x);
        probe(tx, block, down, extend, [x, y, h], 0);
    });
}

/// Looks for another line `lines` further than the next one: table cells and code blocks
/// have room around their text where the nearest text is still the caret's own.
fn probe(tx: &mut Tx, block: usize, down: bool, extend: bool, at: [f32; 3], lines: u8) {
    let [x, y, h] = at;
    let off = h * (0.5 + f32::from(lines));
    let to_y = if down { y + h + off } else { y - off };
    tx.text_at_in("page", x, to_y, true, move |s: &mut State, hit, tx| {
        let found = hit.and_then(|hit| {
            let found: usize = hit.key()?.strip_prefix('t')?.parse().ok()?;
            let [_, top, _, height] = hit.rect();
            // Only text on a later (or earlier) line will do: not the cell beside, and not
            // this block again when the probe has left it.
            let good = if found == block {
                to_y >= top && to_y <= top + height
            } else if down {
                found > block && top > y + h / 2.0
            } else {
                found < block && top + height < y + h / 2.0
            };
            good.then(|| Pos::new(found, hit.offset()))
        });
        if let Some(to) = found {
            s.move_to(to, extend);
            s.reveal(tx);
        } else if lines < 3 {
            probe(tx, block, down, extend, at, lines + 1);
        } else {
            beyond(s, block, down, extend, x, tx);
        }
    });
}

/// Nothing on screen that way: the next block, or the far end of this one.
fn beyond(s: &mut State, block: usize, down: bool, extend: bool, x: f32, tx: &mut Tx) {
    let end = if down {
        s.editor.blocks()[block].len()
    } else {
        0
    };
    let here = Pos::new(block, end);
    let next = s.editor.step(here, down, false);
    if next.block == block {
        s.move_to(here, extend);
        return;
    }
    s.move_to(next, extend);
    s.reveal(tx);
    tx.text_offset_on_edge_line(
        format!("t{}", next.block),
        down,
        x,
        move |s: &mut State, offset, tx| {
            if let Some(offset) = offset {
                s.move_to(Pos::new(next.block, offset), extend);
                s.reveal(tx);
            }
        },
    );
}

fn ime(state: &mut State, event: &Ime, tx: &mut Tx) -> bool {
    match event {
        Ime::Preedit(composing, cursor, _) => {
            // Composing over a selection takes its place.
            if !composing.is_empty() && !state.editor.selection().is_empty() {
                state.editor.delete();
                state.changed();
            }
            state.preedit = composing.clone();
            state.preedit_at = cursor.map_or(composing.len(), |c| c.1);
        }
        Ime::Commit(committed) => {
            state.preedit.clear();
            state.editor.type_text(committed);
            state.changed();
        }
        Ime::Disabled => state.preedit.clear(),
        _ => return false,
    }
    state.reveal(tx);
    true
}

/// What a screen reader or another assistive program asks of the text.
fn assist(s: &mut State, action: A11yTextAction, tx: &mut Tx) -> bool {
    match action {
        A11yTextAction::SetTextSelection { anchor, focus } => {
            let (anchor, head) = (s.pos(anchor), s.pos(focus));
            s.editor.select(anchor, head);
        }
        A11yTextAction::ReplaceSelectedText { text } => s.editor.paste(&text),
        _ => return false,
    }
    s.changed();
    s.reveal(tx);
    true
}

/// The word of `text` around byte `at`.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].trim_end_matches(char::is_alphanumeric).len();
    let end = text[at..].find(|c: char| !c.is_alphanumeric());
    start..end.map_or(text.len(), |e| at + e)
}

fn drag(s: &mut State, drag: &mut Drag, tx: &mut Tx) {
    if drag.phase == Phase::Up {
        return;
    }
    let down = drag.phase == Phase::Down;
    let shift = tx.mods().shift;
    let [x, y] = drag.window_point();
    // Counted here: Rune's own count starts again after any frame between the presses.
    if down {
        let now = s.started.elapsed().as_secs_f64();
        let (when, [lx, ly], count) = s.pressed;
        let again = now - when <= tx.double_click_interval() && (x - lx).hypot(y - ly) < 4.0;
        s.pressed = (now, [x, y], if again { count + 1 } else { 1 });
    }
    let clicks = s.pressed.2;
    tx.text_at_in("page", x, y, true, move |s: &mut State, hit, tx| {
        let Some(hit) = hit else { return };
        let Some(block) = hit
            .key()
            .and_then(|k| k.strip_prefix('t')?.parse::<usize>().ok())
        else {
            return;
        };
        let at = Pos::new(block, hit.offset().min(s.editor.blocks()[block].len()));
        s.goal = None;
        if down {
            s.from = if shift {
                s.editor.selection().anchor
            } else {
                at
            };
        }
        let (mut anchor, mut head) = (s.from, at);
        if clicks == 2 && anchor == head {
            let word = word_at(&s.editor.blocks()[block].text(), at.offset);
            (anchor.offset, head.offset) = (word.start, word.end);
        } else if clicks >= 3 {
            anchor = Pos::new(block, 0);
            head = Pos::new(block, s.editor.blocks()[block].len());
        }
        s.editor.select(anchor, head);
        s.reveal(tx);
    });
}

struct Colors;
impl Colors {
    const INK: u32 = 0x282622;
    const MUTED: u32 = 0x857d72;
    const PAPER: u32 = 0xfaf8f4;
    const PANEL: u32 = 0xefece6;
    const LINE: u32 = 0xd8d3ca;
    const LINK: u32 = 0x2f6f9f;
    const SELECT: u32 = 0xb9d7f5;
    const COMMENT: u32 = 0xf6e3a1;
}

fn color(hex: u32) -> Color {
    Color::srgb(hex)
}

/// The selected or highlighted part of block `i`, if any.
fn covered(from: Pos, to: Pos, i: usize, len: usize) -> Option<Range<usize>> {
    if from == to || i < from.block || i > to.block {
        return None;
    }
    let start = if i == from.block { from.offset } else { 0 };
    let end = if i == to.block { to.offset } else { len };
    Some(start..end)
}

/// One block of text: its styles, the highlights over it, and the caret or selection.
fn words(s: &State, i: usize) -> El {
    let block: &Block = &s.editor.blocks()[i];
    let sel = s.editor.selection();
    let mut content = block.text();
    let caret = (sel.head.block == i).then_some(sel.head.offset);
    let composing = caret.filter(|_| !s.preedit.is_empty()).map(|at| {
        content.insert_str(at, &s.preedit);
        at..at + s.preedit.len()
    });
    // An empty line still has a height, a place for the caret and something to select.
    let empty = content.is_empty();
    if empty || content.ends_with('\n') {
        content.push('\u{200b}');
    }

    let (size, weight) = match block.kind {
        Kind::Heading(1) => (26.0, 700.0),
        Kind::Heading(2) => (21.0, 650.0),
        Kind::Heading(_) => (17.0, 650.0),
        _ => (SIZE, 400.0),
    };
    // Text being composed pushes what follows it along.
    let shift = |p: usize| match &composing {
        Some(c) if p > c.start => p + c.len(),
        _ => p,
    };
    let mut spans = Vec::new();
    let mut lines = Vec::new();
    let mut at = 0;
    for run in &block.runs {
        let range = shift(at)..shift(at + run.text.len());
        at += run.text.len();
        let m = &run.marks;
        let mut span = Span::new(range.start, range.end);
        if m.bold {
            span = span.bold();
        }
        if m.italic {
            span = span.italic();
        }
        if m.code {
            span = span.mono().bg(color(Colors::PANEL), 2.0);
        }
        if m.link.is_some() {
            span = span
                .color(color(Colors::LINK))
                .underline(color(Colors::LINK));
        }
        if m.strike {
            lines.push(TextDecoration::strikethrough(range.clone()));
        }
        if m.bold || m.italic || m.code || m.link.is_some() {
            spans.push(span);
        }
    }
    if block.is_code() {
        spans.push(Span::new(0, content.len()).mono());
    }
    if let Some(c) = &composing {
        lines.push(TextDecoration::underline(c.clone()));
    }

    let mut highlights = Vec::new();
    for &(from, to) in s.editor.marked() {
        if let Some(range) = covered(from, to, i, block.len()) {
            let range = shift(range.start)..shift(range.end);
            highlights.push(TextHighlight::new(range, color(Colors::COMMENT)));
        }
    }
    if let Some(range) = covered(sel.start(), sel.end(), i, block.len()) {
        // A selected empty line shows as a short bar.
        let range = if empty { 0..content.len() } else { range };
        highlights.push(TextHighlight::new(range, color(Colors::SELECT)));
    }
    if let Some(at) = caret {
        let at = composing.as_ref().map_or(at, |c| c.start + s.preedit_at);
        highlights.push(TextHighlight::caret(at, color(Colors::INK)).key("caret"));
    }

    text(content)
        .a11y_hidden()
        .key(format!("t{i}"))
        .font(TextStyle::new(size, weight))
        .color(color(Colors::INK))
        .spans(spans)
        .text_decorations(lines)
        .text_highlights(highlights)
        .wrap()
        .w_full()
        .min_w(0.0)
}

/// The blocks `from..to`, which share the containers above `depth`.
fn pieces(s: &State, from: usize, to: usize, depth: usize) -> Vec<El> {
    let blocks = s.editor.blocks();
    let mut out = Vec::new();
    let mut i = from;
    while i < to {
        let block = &blocks[i];
        let Some(&frame) = block.path.get(depth) else {
            out.push(match &block.kind {
                Kind::Rule => col()
                    .w_full()
                    .py(8.0)
                    .child(el().w_full().h(1.0).fill(color(Colors::LINE))),
                Kind::Code(_) => col()
                    .w_full()
                    .padding(10.0)
                    .radius(6.0)
                    .fill(color(Colors::PANEL))
                    .child(words(s, i)),
                _ => words(s, i),
            });
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < to
            && blocks[j]
                .path
                .get(depth)
                .is_some_and(|f| f.id() == frame.id())
        {
            j += 1;
        }
        out.push(container(s, frame, i, j, depth));
        i = j;
    }
    out
}

fn container(s: &State, frame: Frame, from: usize, to: usize, depth: usize) -> El {
    let inside = pieces(s, from, to, depth + 1);
    match frame {
        Frame::Quote(_) => row()
            .w_full()
            .gap(12.0)
            .child(el().w(3.0).fill(color(Colors::LINE)))
            .child(col().grow(1.0).min_w(0.0).gap(8.0).children(inside)),
        Frame::List { kind, .. } => {
            let start = match kind {
                ListKind::Ordered(n) => n,
                _ => 0,
            };
            let items = inside.into_iter().enumerate().map(|(n, item)| {
                let marker = match kind {
                    ListKind::Bullet => text("•")
                        .font(TextStyle::new(SIZE, 400.0))
                        .color(color(Colors::INK)),
                    ListKind::Ordered(_) => text(format!("{}.", start + n as u64))
                        .font(TextStyle::new(SIZE, 400.0))
                        .color(color(Colors::INK)),
                    ListKind::Task => el(),
                };
                if kind == ListKind::Task {
                    item
                } else {
                    row()
                        .w_full()
                        .items_start()
                        .gap(8.0)
                        .child(marker.w(18.0))
                        .child(item)
                }
            });
            col().w_full().gap(4.0).children(items.collect::<Vec<_>>())
        }
        Frame::Item { id, checked } => {
            let body = col().grow(1.0).min_w(0.0).gap(4.0).children(inside);
            let task = depth > 0
                && matches!(
                    s.editor.blocks()[from].path[depth - 1],
                    Frame::List {
                        kind: ListKind::Task,
                        ..
                    }
                );
            if !task {
                return body;
            }
            let n = box_number(s, id);
            let tick = el()
                .key(format!("check{n}"))
                .role("checkbox")
                .label("Done")
                .checked(checked)
                .size(15.0, 15.0)
                .items_center()
                .justify_center()
                .radius(3.0)
                .border(1.5, color(Colors::MUTED))
                .fill(color(if checked {
                    Colors::MUTED
                } else {
                    Colors::PAPER
                }))
                .children(checked.then(|| {
                    text("✓")
                        .a11y_hidden()
                        .font(TextStyle::new(11.0, 700.0))
                        .color(color(Colors::PAPER))
                }))
                .on_press(move |s: &mut State| {
                    s.editor.check(n);
                    s.changed();
                });
            row()
                .w_full()
                .items_start()
                .gap(10.0)
                .child(col().pt(2.0).child(tick))
                .child(body)
        }
        Frame::Table(_) => col()
            .w_full()
            .border(1.0, color(Colors::LINE))
            .children(inside),
        Frame::Row(_) => row().w_full().children(inside),
        Frame::Cell { header, .. } => col()
            .grow(1.0)
            .w(0.0)
            .padding(6.0)
            .border(0.5, color(Colors::LINE))
            .fill(color(if header { Colors::PANEL } else { Colors::PAPER }))
            .children(inside),
    }
}

/// Which box of the document an item's is, counting from the top.
fn box_number(s: &State, item: u32) -> usize {
    let mut seen = Vec::new();
    for block in s.editor.blocks() {
        for pair in block.path.windows(2) {
            if let [
                Frame::List {
                    kind: ListKind::Task,
                    ..
                },
                Frame::Item { id, .. },
            ] = pair
                && !seen.contains(id)
            {
                if *id == item {
                    return seen.len();
                }
                seen.push(*id);
            }
        }
    }
    seen.len()
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    // A virtual list: only the pieces on screen are built and shaped.
    let rows = col().w_full().growth(GrowthSpec::default()).virtual_rows(
        s.rows.len(),
        32.0,
        |_: &State, i| format!("row{i}").into(),
        |s: &State, i| {
            let (from, to) = s.rows[i];
            // A table's rows touch.
            let table = s.editor.blocks()[from].table();
            let same = |i: usize| s.editor.blocks().get(i).is_some_and(|b| b.table() == table);
            let inside = matches!(s.editor.blocks()[from].path.first(), Some(Frame::Table(_)));
            col()
                .w_full()
                .px(40.0)
                .pt(if inside && from > 0 && same(from - 1) {
                    0.0
                } else {
                    5.0
                })
                .pb(if inside && same(to) { 0.0 } else { 5.0 })
                .children(pieces(s, from, to, usize::from(inside)))
        },
    );
    let page = col()
        .key("page")
        .grow(1.0)
        .w_full()
        .scroll(ScrollSpec::default())
        .scroll_drag_auto_scroll(DragAutoScroll::default().on_pointer_drag(true))
        .child(rows);
    // Where the input method puts its candidates.
    let [x, y, _, h] = s.caret;
    let input = el().absolute(x, y).size(1.0, h).ime_cursor();
    col()
        .key("doc")
        .w_full()
        .h_full()
        .fill(color(Colors::PAPER))
        .on_drag(drag)
        .child(page)
        .child(input)
        .children(cx.a11y_active().then(|| field(s)))
}

/// The whole document as one editable text field for assistive programs. It is not seen.
fn field(s: &State) -> El {
    let blocks = s.editor.blocks();
    let texts: Vec<String> = blocks.iter().map(|b| b.text()).collect();
    let mut edit = TextEdit::new(texts.join("\n"));
    let sel = s.editor.selection();
    edit.set_selection(s.flat(sel.anchor), s.flat(sel.head));
    text_input(&edit, TextStyle::new(SIZE, 400.0))
        .key("field")
        .label("Document")
        .color(Color::TRANSPARENT)
        .pin(Some(40.0), Some(0.0), Some(40.0), Some(0.0))
        .a11y_focused()
        .a11y_text_actions(&[Action::SetTextSelection, Action::ReplaceSelectedText])
        .on_a11y_text_action(assist)
}

fn app(state: State) -> App<State> {
    App::new(AppSpec {
        // The old app's Paper fonts, as the native app loads them.
        fonts: &[
            include_bytes!("../../../applications/native/src/design/fonts/space-grotesk-400.woff2"),
            include_bytes!("../../../applications/native/src/design/fonts/space-grotesk-500.woff2"),
            include_bytes!("../../../applications/native/src/design/fonts/space-grotesk-700.woff2"),
            include_bytes!("../../../applications/native/src/design/fonts/space-mono-400.woff2"),
        ],
        families: ("Space Grotesk", "Space Mono"),
        ..AppSpec::without_init("Editor try-out", (820.0, 900.0), view)
    })
    .with_state(state)
    .on_key_capture(key)
    .on_ime(ime)
}

/// Times key presses without a window: the key, the view, layout and the draw list, but not
/// the graphics card. A long document (the given one repeated), then a 200 row table.
fn bench(markdown: &str) {
    let mut long = String::new();
    while long.lines().count() < 5000 {
        long.push_str(markdown);
        long.push_str("\n\n");
    }
    let row = "| cell | another cell | and a third |\n";
    let table = format!("| A | B | C |\n|---|---|---|\n{}", row.repeat(200));
    for (name, document) in [("long document", long), ("200 row table", table)] {
        let start = std::time::Instant::now();
        let mut runtime =
            app(State::new(&document, None)).headless_runtime((900.0, 700.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        let blocks = runtime.state.editor.blocks().len();
        println!(
            "{name}: {} lines, {blocks} blocks, open and first frame {:.1} ms",
            document.lines().count(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        let mut clock = 1.0;
        for (place, block) in [("start", 0), ("middle", blocks / 2), ("end", blocks - 2)] {
            let at = Pos::new(block, 0);
            runtime.state.editor.select(at, at);
            // Bring the place on screen before timing.
            runtime.key(press(Key::Right));
            for _ in 0..3 {
                clock += 0.1;
                runtime.frame(clock);
            }
            let mut times: Vec<f64> = (0..60)
                .map(|n| {
                    let typed = if n % 6 == 5 { " " } else { "a" };
                    let start = std::time::Instant::now();
                    runtime.key(press(Key::Text(typed.into())));
                    clock += 1.0 / 60.0;
                    runtime.frame(clock);
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            println!(
                "  key press at the {place}: median {:.2} ms, 95th {:.2} ms, worst {:.2} ms",
                times[30], times[57], times[59]
            );
        }
    }
}

fn press(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let timing = args.next_if(|a| a == "--bench").is_some();
    let file = args.next_if(|a| !a.starts_with("--"));
    let markdown = match &file {
        Some(file) => std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}")),
        None => SAMPLE.to_owned(),
    };
    if timing {
        return bench(&markdown);
    }
    let mut state = State::new(&markdown, file);
    if state.file.is_none() {
        // The sample opens with a comment highlight to watch while typing around it.
        let words = state
            .editor
            .blocks()
            .iter()
            .position(|b| b.text().contains("highlighted words"));
        if let Some(block) = words {
            let from = state.editor.blocks()[block]
                .text()
                .find("highlighted words")
                .unwrap_or(0);
            state.editor.mark(
                Pos::new(block, from),
                Pos::new(block, from + "highlighted words".len()),
            );
        }
    }
    app(state).args(args).run();
}

/// The window through Rune's headless driver: real pointer, key and input method events, and a
/// clipboard of its own, never the person's.
#[cfg(test)]
mod tests {
    use super::*;
    use rune::Runtime;
    use rune::clipboard::MemoryClipboard;

    struct Window {
        rt: Runtime<State>,
        board: MemoryClipboard,
        clock: f64,
    }

    impl Window {
        fn open(markdown: &str) -> Window {
            let mut rt = app(State::new(markdown, None))
                .headless_runtime((820.0, 600.0), Env::new(false, 1.0));
            let board = rune::clipboard::memory();
            rt.use_clipboard(&board);
            let mut window = Window {
                rt,
                board,
                clock: 0.0,
            };
            window.settle();
            window
        }

        /// Draws frames so what waits for layout has run.
        fn settle(&mut self) {
            for _ in 0..4 {
                self.clock += 0.05;
                self.rt.frame(self.clock);
            }
        }

        fn key_with(&mut self, key: Key, mods: Mods) {
            self.rt.key(KeyEvent { key, mods });
            self.settle();
        }

        fn key(&mut self, key: Key) {
            self.key_with(key, Mods::default());
        }

        fn command(&mut self, c: char) {
            let mods = Mods {
                cmd: true,
                ..Mods::default()
            };
            self.key_with(Key::Command(c), mods);
        }

        fn write(&mut self, text: &str) {
            for c in text.chars() {
                self.key(Key::Text(c.to_string()));
            }
        }

        fn block(&self, text: &str) -> usize {
            let blocks = self.rt.state.editor.blocks();
            let found = blocks.iter().position(|b| b.text() == text);
            found.unwrap_or_else(|| panic!("no block {text:?}"))
        }

        /// The middle of a drawn block.
        fn middle(&self, text: &str) -> (f32, f32) {
            let key = format!("t{}", self.block(text));
            self.rt
                .find(&key)
                .unwrap_or_else(|| panic!("{text:?} is not on screen"))
        }

        fn click(&mut self, (x, y): (f32, f32)) {
            // Far enough apart in time not to count as a double click.
            self.clock += 1.0;
            self.rt.frame(self.clock);
            self.rt.pointer_down(x, y);
            self.rt.pointer_up(x, y);
            self.settle();
        }

        fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
            self.clock += 1.0;
            self.rt.frame(self.clock);
            self.rt.pointer_down(from.0, from.1);
            self.settle();
            self.rt.pointer_move(to.0, to.1);
            self.settle();
            self.rt.pointer_up(to.0, to.1);
            self.settle();
        }

        /// Puts the caret at the start of the block holding `text`.
        fn start_of(&mut self, text: &str) {
            let at = self.middle(text);
            self.click(at);
            self.key(Key::Home);
        }

        fn head(&self) -> (String, usize) {
            let head = self.rt.state.editor.selection().head;
            (
                self.rt.state.editor.blocks()[head.block].text(),
                head.offset,
            )
        }

        fn saved(&self) -> String {
            self.rt.state.editor.save()
        }
    }

    const DOC: &str = "Alpha beta\n\n- one\n  - nested\n\n| Name | Owner |\n|---|---|\n| Editor | Finn |\n\nomega";

    fn shift() -> Mods {
        Mods {
            shift: true,
            ..Mods::default()
        }
    }

    fn alt() -> Mods {
        Mods {
            alt: true,
            ..Mods::default()
        }
    }

    fn cmd() -> Mods {
        Mods {
            cmd: true,
            ..Mods::default()
        }
    }

    #[test]
    fn dragging_and_typing_replace_across_blocks() {
        // Start of "Alpha beta" to the middle of the nested item.
        let mut w = Window::open(DOC);
        w.start_of("Alpha beta");
        let from = w.rt.state.caret;
        let to = w.middle("nested");
        w.drag((from[0] + 1.0, from[1] + 5.0), to);
        assert_eq!(w.rt.state.editor.selection().start(), Pos::new(0, 0));
        assert_eq!(w.head().0, "nested");
        let rest = "nested"[w.head().1..].to_owned();
        w.write("X");
        assert!(
            w.saved().starts_with(&format!("X{rest}\n")),
            "{}",
            w.saved()
        );
    }

    #[test]
    fn shift_arrows_cross_into_and_out_of_a_table_and_a_list() {
        let mut w = Window::open(DOC);
        w.start_of("nested");
        for _ in 0.."nested".len() + 3 {
            w.key_with(Key::Right, shift());
        }
        assert_eq!(w.head(), ("Name".into(), 2));
        for _ in 0..3 {
            w.key_with(Key::Left, shift());
        }
        assert_eq!(w.head(), ("nested".into(), 6));
        w.start_of("Finn");
        for _ in 0..6 {
            w.key_with(Key::Right, shift());
        }
        assert_eq!(w.head(), ("omega".into(), 1));
        w.write("y");
        // As in the old editor, what is left of the paragraph joins the cell.
        assert!(w.saved().contains("| Editor | ymega |"), "{}", w.saved());
    }

    #[test]
    fn up_down_home_end_and_word_and_line_moves() {
        let long = "word ".repeat(40);
        let mut w = Window::open(&format!(
            "short\n\n{long}\n\n| A | B |\n|---|---|\n| c | d |\n\nlast"
        ));
        w.start_of("short");
        w.key(Key::Down);
        assert_eq!(w.head().1, 0);
        assert_eq!(w.head().0, long.trim_end());
        w.key(Key::End);
        let first_line = w.head().1;
        assert!(
            first_line > 20 && first_line < long.len() - 20,
            "{first_line}"
        );
        w.key_with(Key::Left, cmd());
        assert_eq!(w.head().1, 0);
        w.key_with(Key::Right, alt());
        assert_eq!(w.head().1, 4);
        w.key_with(Key::Right, alt());
        assert_eq!(w.head().1, 9);
        w.key_with(Key::Left, alt());
        assert_eq!(w.head().1, 5);
        // Down to the wrapped line, then into the table, and back.
        w.key(Key::Down);
        assert_eq!(w.head().0, long.trim_end());
        assert!(w.head().1 > first_line - 5);
        w.key(Key::Down);
        w.key(Key::Down);
        assert_eq!(w.head().0, "A");
        w.key(Key::Down);
        assert_eq!(w.head().0, "c");
        w.key(Key::Down);
        assert_eq!(w.head().0, "last");
        w.key(Key::Up);
        assert_eq!(w.head().0, "c");
        w.key_with(Key::Up, cmd());
        assert_eq!(w.head(), ("short".into(), 0));
        w.key_with(Key::Down, cmd());
        assert_eq!(w.head(), ("last".into(), 4));
        w.key_with(Key::Backspace, alt());
        assert_eq!(w.head(), ("".into(), 0));
    }

    #[test]
    fn command_backspace_deletes_to_the_start_of_the_drawn_line() {
        let long = "word ".repeat(40);
        let mut w = Window::open(&long);
        let block = long.trim_end();
        w.start_of(block);
        w.key(Key::Down);
        w.key(Key::End);
        let end = w.head().1;
        w.key(Key::Home);
        let start = w.head().1;
        w.key(Key::End);
        w.key_with(Key::Backspace, cmd());
        assert!(start > 0);
        assert_eq!(w.head().1, start);
        assert_eq!(w.head().0.len(), block.len() - (end - start));
    }

    #[test]
    fn a_double_click_takes_the_word_and_a_third_the_line() {
        let mut w = Window::open("one two three");
        w.start_of("one two three");
        let [x, y, _, h] = w.rt.state.caret;
        let at = (x + 45.0, y + h / 2.0);
        w.click(at);
        w.rt.pointer_down(at.0, at.1);
        w.rt.pointer_up(at.0, at.1);
        w.settle();
        let sel = w.rt.state.editor.selection();
        assert_eq!((sel.start().offset, sel.end().offset), (4, 7));
        w.rt.pointer_down(at.0, at.1);
        w.rt.pointer_up(at.0, at.1);
        w.settle();
        let sel = w.rt.state.editor.selection();
        assert_eq!((sel.start().offset, sel.end().offset), (0, 13));
    }

    #[test]
    fn a_press_ticks_a_box_and_tab_moves_in_lists_and_tables() {
        let mut w = Window::open("- [ ] first\n- [ ] second\n\n| A | B |\n|---|---|\n| c | d |");
        let (x, y) = w.rt.find("check1").unwrap();
        w.click((x, y));
        assert!(
            w.saved().contains("- [ ] first\n\n- [x] second"),
            "{}",
            w.saved()
        );
        w.start_of("second");
        w.key(Key::Tab);
        assert!(w.saved().contains("\n  - [x] second"), "{}", w.saved());
        w.key_with(Key::Tab, shift());
        assert!(w.saved().contains("\n- [x] second"), "{}", w.saved());
        w.start_of("B");
        w.key(Key::Tab);
        assert_eq!(w.head(), ("c".into(), 1));
        w.write("x");
        w.key_with(Key::Tab, shift());
        w.write("y");
        assert!(
            w.saved().contains("| A | y |\n| --- | --- |\n| x | d |"),
            "{}",
            w.saved()
        );
    }

    #[test]
    fn copy_cut_paste_undo_and_redo() {
        let mut w = Window::open("## Head\n\n- **one**\n- two\n\nend");
        w.start_of("Head");
        for _ in 0.."Head one two".len() {
            w.key_with(Key::Right, shift());
        }
        w.command('c');
        assert_eq!(
            w.board.text().as_deref().map(String::as_str),
            Some("Head\n\none\n\ntwo")
        );
        w.start_of("end");
        w.key(Key::End);
        w.command('v');
        assert!(
            w.saved().ends_with("endHead\n\n- **one**\n- two"),
            "{}",
            w.saved()
        );
        let pasted = w.saved();
        w.command('z');
        assert!(w.saved().ends_with("\n\nend"), "{}", w.saved());
        w.key_with(
            Key::Command('z'),
            Mods {
                shift: true,
                ..cmd()
            },
        );
        assert_eq!(w.saved(), pasted);
        w.command('a');
        w.command('x');
        // Select all then cut leaves an empty plain paragraph, as in the old editor.
        assert_eq!(w.saved(), "");
        w.board.set_text("from elsewhere");
        w.command('v');
        assert_eq!(w.saved(), "from elsewhere");
    }

    #[test]
    fn typing_shortcuts_make_blocks() {
        let mut w = Window::open("");
        w.write("# Title");
        w.key(Key::Enter);
        w.write("- a **b** c");
        w.key(Key::Enter);
        w.key(Key::Enter);
        w.write("[ ] do");
        w.key(Key::Enter);
        w.key(Key::Enter);
        w.write("> said");
        assert_eq!(w.saved(), "# Title\n\n- a **b** c\n\n- [ ] do\n\n> said");
    }

    #[test]
    fn composing_text_stays_out_of_the_document_until_committed() {
        let mut w = Window::open("a **bold** end\n\n| A |\n|---|\n| cell |");
        for block in ["a bold end", "cell"] {
            w.start_of(block);
            w.key(Key::Right);
            w.key(Key::Right);
            w.key(Key::Right);
            let before = w.saved();
            let caret = w.rt.state.caret;
            w.rt.ime(Ime::Preedit("´".into(), Some((2, 2)), Vec::new()));
            w.settle();
            assert_eq!(w.saved(), before);
            // The candidate window is at the caret, past the composed mark.
            let area = w.rt.ime_area().expect("the input method is on");
            assert!(
                area[0] > caret[0] && area[0] < caret[0] + 30.0,
                "{area:?} {caret:?}"
            );
            assert!((area[1] - caret[1]).abs() < 2.0, "{area:?} {caret:?}");
            w.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
            w.rt.ime(Ime::Commit("é".into()));
            w.settle();
            for part in ["n", "ni", "nih"] {
                w.rt.ime(Ime::Preedit(
                    part.into(),
                    Some((part.len(), part.len())),
                    Vec::new(),
                ));
                w.settle();
            }
            w.rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
            w.rt.ime(Ime::Commit("你好".into()));
            w.settle();
        }
        assert!(
            w.saved().starts_with("a **bé你好old** end"),
            "{}",
            w.saved()
        );
        assert!(w.saved().contains("| celé你好l |"), "{}", w.saved());
    }

    #[test]
    fn dragging_past_the_edge_scrolls_and_the_caret_stays_in_sight() {
        let doc: String = (0..200).map(|n| format!("line {n}\n\n")).collect();
        let mut w = Window::open(&doc);
        let from = w.middle("line 0");
        w.clock += 1.0;
        w.rt.frame(w.clock);
        w.rt.pointer_down(from.0, from.1);
        w.settle();
        w.rt.pointer_move(from.0, 595.0);
        for _ in 0..8 {
            w.settle();
        }
        let head = w.rt.state.editor.selection().head.block;
        assert!(head > 40, "scrolled only to block {head}");
        w.rt.pointer_up(from.0, 595.0);
        w.settle();
        // Keys bring the caret back and keep it on screen.
        w.rt.wheel(400.0, 300.0, -100_000.0);
        w.settle();
        w.rt.wheel(400.0, 300.0, 100_000.0);
        w.settle();
        w.command('a');
        w.key(Key::Left);
        for _ in 0..40 {
            w.key(Key::Down);
        }
        let caret = w.rt.state.caret;
        assert_eq!(w.rt.state.editor.selection().head.block, 40);
        assert!(caret[1] >= 0.0 && caret[1] + caret[3] <= 600.0, "{caret:?}");
    }

    #[test]
    fn a_screen_reader_sees_one_text_field_with_text_and_selection() {
        let mut w = Window::open("Hello **world**\n\n- [ ] item");
        let mut link = rune::AccessibilityLink::new();
        link.activate();
        link.service(&mut w.rt, "Window");
        w.start_of("Hello world");
        w.key_with(Key::Right, alt());
        w.key_with(Key::Right, shift());
        link.service(&mut w.rt, "Window");
        let tree = w.rt.accessibility_tree();
        let fields: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == rune::a11y::Role::MultilineTextInput)
            .collect();
        assert_eq!(fields.len(), 1);
        let (id, field) = fields[0];
        assert_eq!(field.value(), Some("Hello world\nitem\n"));
        assert!(tree.focus == *id);
        let selection = field.text_selection().expect("a selection");
        assert_eq!(
            selection.anchor.character_index + 1,
            selection.focus.character_index
        );
        // What the screen reader asks for comes back to the editor.
        assert!(assist(
            &mut w.rt.state,
            A11yTextAction::SetTextSelection {
                anchor: 12,
                focus: 16
            },
            &mut Tx::default(),
        ));
        assert_eq!(w.head(), ("item".into(), 4));
    }

    #[test]
    fn a11y_tree_updates_while_typing_and_field_bounds_diverge_from_drawn_blocks() {
        let mut w = Window::open("# Heading\n\n| A | B |\n|---|---|\n| c | d |");
        let mut link = rune::AccessibilityLink::new();
        link.activate();
        link.service(&mut w.rt, "Window");
        w.start_of("Heading");
        w.write("Hi ");
        link.service(&mut w.rt, "Window");
        let tree = w.rt.accessibility_tree();
        let (_, field) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == rune::a11y::Role::MultilineTextInput)
            .expect("document field");
        assert_eq!(field.value(), Some("Hi Heading\nA\nB\nc\nd\n"));
        // The hidden field lays out flat 15pt text stacked vertically; table cell "B" is drawn
        // in column 2 beside "A", whereas the hidden field puts "B" on a line below "A" at x=40.
        let drawn_b = w.middle("B");
        let run_b = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == rune::a11y::Role::TextRun)
            .find(|(_, n)| n.value() == Some("B\n"))
            .and_then(|(_, n)| n.bounds())
            .expect("text run for B");
        assert!(drawn_b.0 > 300.0, "drawn B in second column: {drawn_b:?}");
        assert!(
            (run_b.x0 as f32).abs() < 2.0,
            "hidden field puts B at left edge of field (x=0 local, 40 window): {run_b:?}"
        );
    }
}
