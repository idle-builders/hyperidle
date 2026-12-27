//! A document's text as the old read-only editor draws it (DocEditor.tsx, app.css `.doc-text`):
//! the Markdown as markdown-it reads it with HTML switched off, then the blocks.

use super::content::Line;
use super::controls::Css;
use super::tokens::{self, checkbox as browser};
use super::{Theme, theme};
use pulldown_cmark::{Alignment, Event, LinkType, Options, Parser, Tag, TagEnd};
use rune::{Align, Color, El, TextDecoration, TextStyle, Tx, col, el, row, text};

/// A piece of a line with what is written over it. A `\n` in it is a hard break.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    words: String,
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    href: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    runs: Vec<Run>,
    align: Align,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// A checklist's box: `Some(true)` is ticked.
    done: Option<bool>,
    blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Ordered(u64),
    Task,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Run>),
    Heading(u8, Vec<Run>),
    Quote(Vec<Block>),
    Code(String),
    Rule,
    List {
        kind: ListKind,
        items: Vec<Item>,
    },
    /// The first row is the header.
    Table(Vec<Vec<Cell>>),
}

/// Stand-ins for characters the parser must take as ordinary punctuation.
const LESS: char = '\u{e000}';
const TILDE: char = '\u{e001}';
const LPAREN: char = '\u{e002}';
const LBRACK: char = '\u{e003}';

/// Protocols markdown-it rejects in links, leaving the Markdown syntax as plain text.
fn bad_markdown_it_scheme(raw: &str) -> bool {
    let url = raw.trim_start().trim_start_matches('<').trim_start();
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "javascript" | "vbscript" | "file" => true,
        "data" => {
            let rest = rest.to_ascii_lowercase();
            !["image/gif;", "image/png;", "image/jpeg;", "image/webp;"]
                .iter()
                .any(|ok| rest.starts_with(ok))
        }
        _ => false,
    }
}

/// An autolink, `<http://…>` or `<name@host>`, which the old parser keeps with HTML off.
fn autolink(after: &str) -> bool {
    let Some((inside, _)) = after.split_once('>') else {
        return false;
    };
    if inside.is_empty() || inside.contains(|c: char| c.is_whitespace() || c == '<') {
        return false;
    }
    if bad_markdown_it_scheme(inside) {
        return false;
    }
    let scheme = inside.split_once(':').is_some_and(|(s, _)| {
        (2..=32).contains(&s.len())
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    scheme
        || inside
            .split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
}

fn link_dest_angle(before: &str) -> bool {
    let trimmed = before.trim_end_matches([' ', '\t']);
    if trimmed.ends_with("](") {
        return true;
    }
    let line = trimmed.rsplit_once('\n').map_or(trimmed, |(_, tail)| tail);
    line.trim_start_matches(' ').starts_with('[') && line.ends_with("]:")
}

fn bad_ref_def_start(before: &str, after: &str) -> bool {
    let line_before = before.rsplit_once('\n').map_or(before, |(_, tail)| tail);
    if line_before.len() > 3 || !line_before.bytes().all(|b| b == b' ') {
        return false;
    }
    let line_after = after.split_once('\n').map_or(after, |(head, _)| head);
    let Some((label, rest)) = line_after.split_once("]:") else {
        return false;
    };
    if label.is_empty() || label.contains(['[', ']']) {
        return false;
    }
    let dest = if rest.trim().is_empty() {
        after.split_once('\n').map_or("", |(_, next)| next)
    } else {
        rest
    };
    bad_markdown_it_scheme(dest)
}

/// HTML is shown as the text it is, one `~` strikes nothing, and markdown-it-rejected link
/// schemes stay as plain text.
fn hide(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let body = normalized.as_str();
    let mut out = String::with_capacity(body.len());
    let mut escapes = 0;
    for (at, c) in body.char_indices() {
        let escaped = escapes % 2 == 1;
        escapes = if c == '\\' { escapes + 1 } else { 0 };
        let before = &body[..at];
        let rest = &body[at + c.len_utf8()..];
        out.push(match c {
            '<' if !escaped && !autolink(rest) && !link_dest_angle(before) => LESS,
            '~' if !escaped && !rest.starts_with('~') && !before.ends_with('~') => TILDE,
            '(' if !escaped && before.ends_with(']') && bad_markdown_it_scheme(rest) => LPAREN,
            '[' if !escaped && bad_ref_def_start(before, rest) => LBRACK,
            c => c,
        });
    }
    out
}

fn shown(words: &str) -> String {
    words
        .replace(LESS, "<")
        .replace(TILDE, "~")
        .replace(LPAREN, "(")
        .replace(LBRACK, "[")
}

/// An address as markdown-it keeps it: unsafe characters percent-encoded.
fn encode_href(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        if c.is_ascii_alphanumeric() || ";/?:@&=+$,-_.!~*'()#%".contains(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// TipTap `Link` extension's `isAllowedUri`: drops the link mark (keeping the text) when empty
/// or using a scheme outside its allowlist.
fn safe(href: String) -> String {
    if href.is_empty() {
        return String::new();
    }
    let clean: String = href.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.is_empty() {
        return String::new();
    }
    let allowed = [
        "http:", "https:", "ftp:", "ftps:", "mailto:", "tel:", "callto:", "sms:", "cid:", "xmpp:",
    ];
    let lower = clean.to_ascii_lowercase();
    if allowed.iter().any(|scheme| lower.starts_with(scheme)) {
        return href;
    }
    let first_non_scheme = clean
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b"+.-".contains(&b)));
    let has_scheme = clean.as_bytes()[0].is_ascii_alphabetic()
        && first_non_scheme.is_some_and(|i| clean.as_bytes()[i] == b':');
    if has_scheme { String::new() } else { href }
}

/// What is being filled while the events go by.
enum Open {
    Quote(Vec<Block>),
    Item(Option<bool>, Vec<Block>),
    List(Option<u64>, Vec<Item>),
    Table(Vec<Alignment>, Vec<Vec<Cell>>),
}

#[derive(Default)]
struct Reading {
    root: Vec<Block>,
    open: Vec<Open>,
    runs: Vec<Run>,
    bold: usize,
    italic: usize,
    strike: usize,
    href: Vec<String>,
    code: Option<String>,
    image: usize,
}

impl Reading {
    fn blocks(&mut self) -> &mut Vec<Block> {
        let inner = self.open.iter_mut().rev().find_map(|open| match open {
            Open::Quote(blocks) | Open::Item(_, blocks) => Some(blocks),
            Open::List(..) | Open::Table(..) => None,
        });
        inner.unwrap_or(&mut self.root)
    }

    /// Words of a tight list's item come without a paragraph around them.
    fn flush(&mut self) {
        if !self.runs.is_empty() {
            let runs = std::mem::take(&mut self.runs);
            self.blocks().push(Block::Paragraph(runs));
        }
    }

    fn put(&mut self, block: Block) {
        self.flush();
        self.blocks().push(block);
    }

    fn say(&mut self, words: &str, code: bool) {
        if self.image > 0 {
            return;
        }
        if let Some(all) = &mut self.code {
            all.push_str(words);
            return;
        }
        let words = shown(words);
        let bold = self.bold > 0;
        let italic = self.italic > 0;
        let strike = self.strike > 0;
        let href = self.href.last().filter(|href| !href.is_empty()).cloned();
        if words != "\n"
            && let Some(prev) = self.runs.last_mut()
            && prev.words != "\n"
            && prev.bold == bold
            && prev.italic == italic
            && prev.strike == strike
            && prev.code == code
            && prev.href == href
        {
            prev.words.push_str(&words);
            return;
        }
        self.runs.push(Run {
            words,
            bold,
            italic,
            strike,
            code,
            href,
        });
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } => self.flush(),
            Tag::BlockQuote(_) => {
                self.flush();
                self.open.push(Open::Quote(Vec::new()));
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(start) => {
                self.flush();
                self.open.push(Open::List(start, Vec::new()));
            }
            Tag::Item => self.open.push(Open::Item(None, Vec::new())),
            Tag::Table(align) => {
                self.flush();
                self.open.push(Open::Table(align, Vec::new()));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(Open::Table(_, rows)) = self.open.last_mut() {
                    rows.push(Vec::new());
                }
            }
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.italic += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => {
                let raw = shown(&dest_url);
                let url = if link_type == LinkType::Email {
                    format!("mailto:{raw}")
                } else {
                    encode_href(&raw)
                };
                self.href.push(safe(url));
            }
            // The old editor has no pictures: nothing of one is shown.
            Tag::Image { .. } => self.image += 1,
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                let runs = std::mem::take(&mut self.runs);
                self.blocks().push(Block::Paragraph(runs));
            }
            TagEnd::Heading(level) => {
                let runs = std::mem::take(&mut self.runs);
                self.blocks().push(Block::Heading(level as u8, runs));
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                if let Some(Open::Quote(blocks)) = self.open.pop() {
                    self.put(Block::Quote(blocks));
                }
            }
            TagEnd::CodeBlock => {
                if let Some(mut code) = self.code.take() {
                    if code.ends_with('\n') {
                        code.pop();
                    }
                    self.put(Block::Code(shown(&code)));
                }
            }
            TagEnd::List(_) => {
                if let Some(Open::List(start, items)) = self.open.pop() {
                    for block in finish_list(start, items) {
                        self.put(block);
                    }
                }
            }
            TagEnd::Item => {
                self.flush();
                if let Some(Open::Item(done, mut blocks)) = self.open.pop()
                    && let Some(Open::List(_, items)) = self.open.last_mut()
                {
                    if blocks.is_empty() {
                        blocks.push(Block::Paragraph(Vec::new()));
                    }
                    items.push(Item { done, blocks });
                }
            }
            TagEnd::TableCell => {
                let runs = std::mem::take(&mut self.runs);
                if let Some(Open::Table(aligns, rows)) = self.open.last_mut()
                    && let Some(row) = rows.last_mut()
                {
                    let align = match aligns.get(row.len()) {
                        Some(Alignment::Center) => Align::Center,
                        Some(Alignment::Right) => Align::End,
                        _ => Align::Start,
                    };
                    row.push(Cell { runs, align });
                }
            }
            TagEnd::Table => {
                if let Some(Open::Table(_, rows)) = self.open.pop() {
                    self.put(Block::Table(rows));
                }
            }
            TagEnd::Strong => self.bold -= 1,
            TagEnd::Emphasis => self.italic -= 1,
            TagEnd::Strikethrough => self.strike -= 1,
            TagEnd::Link => {
                self.href.pop();
            }
            TagEnd::Image => self.image -= 1,
            _ => {}
        }
    }
}

/// Splits a list the way `markdown-it-task-lists` + TipTap's ProseMirror schema does:
/// items beginning with `[ ] ` / `[x] ` / `[X] ` become `ListKind::Task` runs separated from plain
/// items (with a leading empty item when not starting with a task or when ordered), and any item
/// whose first block is not a paragraph leaves an empty item and hoists its blocks out.
fn finish_list(start: Option<u64>, mut items: Vec<Item>) -> Vec<Block> {
    let mut has_task = false;
    for item in &mut items {
        if let Some(Block::Paragraph(runs)) = item.blocks.first_mut()
            && let Some(first) = runs.first()
            && !first.code
            && !first.bold
            && !first.italic
            && !first.strike
            && first.href.is_none()
        {
            let checked = match first.words.get(..4) {
                Some("[ ] ") => Some(false),
                Some("[x] " | "[X] ") => Some(true),
                _ => None,
            };
            if let Some(checked) = checked {
                let tail = first.words[4..].trim_start().to_owned();
                if tail.is_empty() && runs.len() > 1 {
                    runs.remove(0);
                } else {
                    runs[0].words = tail;
                }
                item.done = Some(checked);
                has_task = true;
            }
        }
    }
    let mut raw_lists: Vec<(ListKind, Vec<Item>)> = Vec::new();
    if has_task {
        let first_is_task = items.first().is_some_and(|i| i.done.is_some());
        if !first_is_task || start.is_some() {
            let empty_kind = start.map_or(ListKind::Task, ListKind::Ordered);
            raw_lists.push((
                empty_kind,
                vec![Item {
                    done: (empty_kind == ListKind::Task).then_some(false),
                    blocks: vec![Block::Paragraph(Vec::new())],
                }],
            ));
        }
        for item in items {
            let kind = if item.done.is_some() {
                ListKind::Task
            } else {
                ListKind::Bullet
            };
            if let Some((last_kind, last_items)) = raw_lists.last_mut()
                && *last_kind == kind
            {
                last_items.push(item);
            } else {
                raw_lists.push((kind, vec![item]));
            }
        }
    } else {
        raw_lists.push((start.map_or(ListKind::Bullet, ListKind::Ordered), items));
    }
    let mut out = Vec::new();
    for (kind, list_items) in raw_lists {
        let mut current = Vec::new();
        let mut list_kind = kind;
        for item in list_items {
            if matches!(item.blocks.first(), Some(Block::Paragraph(_))) {
                current.push(item);
            } else {
                current.push(Item {
                    done: item.done,
                    blocks: vec![Block::Paragraph(Vec::new())],
                });
                out.push(Block::List {
                    kind: list_kind,
                    items: std::mem::take(&mut current),
                });
                out.extend(item.blocks);
                if matches!(list_kind, ListKind::Ordered(_)) {
                    list_kind = ListKind::Bullet;
                }
            }
        }
        if !current.is_empty() {
            out.push(Block::List {
                kind: list_kind,
                items: current,
            });
        }
    }
    out
}

/// The blocks of `body`. After a last block that is no paragraph comes an empty one, as the old
/// editor keeps one to write in; an empty text is that one alone.
pub fn parse(body: &str) -> Vec<Block> {
    let source = hide(body);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut read = Reading::default();
    for event in Parser::new_ext(&source, options) {
        match event {
            Event::Start(tag) => read.start(tag),
            Event::End(tag) => read.end(tag),
            Event::Text(words) | Event::Html(words) | Event::InlineHtml(words) => {
                read.say(&words, false);
            }
            Event::Code(words) => read.say(&words, true),
            Event::SoftBreak => read.say(" ", false),
            Event::HardBreak => read.say("\n", false),
            Event::Rule => read.put(Block::Rule),
            _ => {}
        }
    }
    read.flush();
    if !matches!(read.root.last(), Some(Block::Paragraph(_))) {
        read.root.push(Block::Paragraph(Vec::new()));
    }
    read.root
}

/// What a pressed link does.
pub type Press<S> = fn(&mut S, &str, &mut Tx);

/// How the words of a place are written.
struct Look<S> {
    style: TextStyle,
    ink: Color,
    press: Press<S>,
}

impl<S> Clone for Look<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S> Copy for Look<S> {}

fn line<S: 'static>(runs: &[Run], look: Look<S>) -> El {
    let t = theme();
    let mut line = Line::default();
    let mut struck = Vec::new();
    for run in runs {
        if run.words == "\n" {
            line.hard_break();
        } else if run.code {
            line.code(&run.words, t);
        } else {
            let range = line.words(&run.words, run.bold, run.italic, run.href.as_deref(), t);
            if run.strike && !range.is_empty() {
                struck.push(TextDecoration::strikethrough(range));
            }
        }
    }
    line.finish(look.style, look.ink, look.press)
        .text_decorations(struck)
        .wrap_anywhere() // app.css .ProseMirror word-wrap
        .min_h(look.style.line_height)
}

/// app.css `.doc-text :is(h1, h2, h3)`; the smaller ones are the browser's own.
fn heading<S>(level: u8, mut look: Look<S>) -> Look<S> {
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

fn block<S: 'static>(of: &Block, at: At, look: Look<S>) -> El {
    let t = theme();
    let (top, depth) = match at {
        At::Top => (true, 0),
        At::In(depth) => (false, depth),
    };
    match of {
        Block::Paragraph(runs) => line(runs, look).role("paragraph").copy_breaks(1, 2),
        Block::Heading(level, runs) => {
            let words = line(runs, heading(*level, look))
                .role("heading")
                .level(u32::from(*level))
                .copy_breaks(1, 2);
            if top || *level > 3 {
                words
            } else {
                words.mt(t.sp_4) // app.css .doc-text h1
            }
        }
        Block::Quote(blocks) => {
            let inside = col().children(blocks.iter().map(|b| block(b, At::In(depth), look)));
            if top {
                inside
            } else {
                inside
                    .pl(t.sp_4) // app.css .doc-text blockquote
                    .border_sides([0., 0., 0., 3.], t.line_strong) // app.css .doc-text blockquote
                    .border_layout()
            }
        }
        Block::Code(code) => {
            let words = if code.is_empty() {
                " ".to_owned()
            } else {
                code.replace('\t', "        ")
            };
            let words = text(words)
                .font(t.t_data)
                .color(look.ink)
                .wrap_anywhere()
                .select_text()
                .text_indent(t.sp_1) // app.css code, on the first line
                .copy_breaks(1, 2);
            if top {
                words
            } else {
                col().px(t.sp_4).py(t.sp_3).fill(t.sunk).child(words)
            }
        }
        Block::Rule => rule(t), // app.css hr, as Chrome draws it
        Block::List { kind, items } => list(*kind, items, depth, top, look),
        Block::Table(rows) => table(rows, look),
    }
}

/// app.css `.doc-text ul`, `ol` and `li`.
fn list<S: 'static>(kind: ListKind, items: &[Item], depth: u8, top: bool, look: Look<S>) -> El {
    let t = theme();
    let tasks = kind == ListKind::Task;
    let pad = match (top, tasks) {
        (true, _) => 0.,
        (false, true) => t.sp_2, // app.css .doc-text ul[data-type="taskList"]
        (false, false) => t.sp_5, // app.css .doc-text ul
    };
    let rows = items.iter().enumerate().map(|(i, item)| {
        let inside = col().children(
            item.blocks
                .iter()
                .map(|b| block(b, At::In(depth + 1), look)),
        );
        if tasks {
            // app.css gives the box no row of its own, so it stands on a line above the words.
            let done = item.done.unwrap_or(false);
            return col()
                .role("listitem")
                .child(row().h(look.style.line_height).child(checkbox(done, t)))
                .child(inside);
        }
        let marker = match kind {
            ListKind::Ordered(first) => text(format!("{}.", first + i as u64))
                .font(look.style)
                .color(look.ink)
                .align(Align::End)
                .absolute(-44., 0.) // app.css ol, Chrome's outside marker
                .w(40.), // app.css ol, Chrome's outside marker
            ListKind::Bullet | ListKind::Task => bullet(depth, look),
        };
        col()
            .role("listitem")
            .child(marker.a11y_hidden())
            .child(inside)
    });
    col().role("list").pl(pad).gap(t.sp_1).children(rows)
}

/// Chrome's disc, circle and square, as content.rs draws the disc of a message's list.
fn bullet<S>(depth: u8, look: Look<S>) -> El {
    let dot = el()
        .absolute(-16., look.style.line_height / 2. - 2.) // app.css .msg-list, as Chrome draws its disc
        .size(5., 5.); // app.css .msg-list, as Chrome draws its disc
    match depth {
        0 => dot.radius(2.5).fill(look.ink), // app.css checkbox, as Chrome draws it
        1 => dot.radius(2.5).border(1., look.ink), // app.css checkbox, as Chrome draws it
        _ => dot.fill(look.ink),
    }
}

/// Chrome's own checkbox, which the old page leaves as it is, read only.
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
fn table<S: 'static>(rows: &[Vec<Cell>], look: Look<S>) -> El {
    let t = theme();
    let columns = rows.first().map_or(0, Vec::len);
    let lines = rows.iter().enumerate().map(|(r, cells)| {
        let head = r == 0;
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
            .children((0..columns).map(|c| {
                let cell = cells.get(c);
                let runs = cell.map_or(&[][..], |c| &c.runs);
                let words = line(runs, look).align(cell.map_or(Align::Start, |c| c.align));
                let cell = col()
                    .role(if head { "columnheader" } else { "cell" })
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .flex_basis(0.)
                    .justify_center()
                    .min_h(38. + t.line_w) // app.css .doc-text td
                    .px(t.sp_3)
                    .border_sides([0., t.line_w, t.line_w, 0.], t.line_strong)
                    .border_layout()
                    .child(words);
                if head { cell.fill(t.sunk) } else { cell }
            }))
    });
    col()
        .role("table")
        .border_sides([t.line_w, 0., 0., t.line_w], t.line_strong)
        .border_layout()
        .children(lines)
}

/// Chrome's `hr`, a sunken box of no height, with the padding and corners of a top block.
fn rule(t: Theme) -> El {
    let [dark, light] = tokens::rule();
    el().mx(-t.sp_2)
        .h(6.) // app.css .doc-text .tiptap > *, its padding and the two borders
        .radius(t.r_sm)
        .border_sides([t.line_w, 0., 0., t.line_w], dark)
        .child(
            el().absolute(t.sp_1, 5.) // app.css hr, the lower border
                .right_frac(0.)
                .h(t.line_w)
                .fill(light),
        )
}

/// app.css `.doc-text .tiptap > *`.
fn top<S: 'static>(of: &Block, look: Look<S>) -> El {
    let t = theme();
    if let Block::Rule = of {
        return rule(t);
    }
    let holder = col()
        .mx(-t.sp_2)
        .px(t.sp_2)
        .py(2.) // app.css .doc-text .tiptap > *
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_motion(super::controls::tap(t), super::controls::tap(t));
    let holder = match of {
        Block::Code(_) => holder.fill(t.sunk),
        Block::Quote(_) => holder
            .border_sides([0., 0., 0., 3.], t.line_strong) // app.css .doc-text blockquote
            .border_layout(),
        _ => holder,
    };
    holder.child(block(of, At::Top, look))
}

/// app.css `.doc-text .tiptap > *`: vertical padding on the writing stand-in.
pub fn edit_block(field: El) -> El {
    field.py(2.) // app.css .doc-text .tiptap > *
}

/// app.css `.doc-body` and `.tiptap`: the text, each top block drawn again only when `rev` or the
/// look changes.
pub fn body<S: 'static>(key: &str, rev: u64, blocks: &[Block], press: Press<S>) -> El {
    let t = theme();
    let look = Look {
        style: t.t_lead,
        ink: t.ink,
        press,
    };
    // The ink stands for light or dark.
    let version = (rev, t.ink.r.to_bits());
    col()
        .key(key.to_owned())
        .role("group")
        .label("The document's text")
        .w_full()
        .gap(t.sp_2)
        .children(blocks.iter().enumerate().map(|(i, b)| {
            let id = format!("{key}-{i}");
            rune::memo(id.clone(), version, || top(b, look).key(id.clone()))
        }))
}

#[cfg(test)]
#[path = "doc_tests.rs"]
mod tests;
