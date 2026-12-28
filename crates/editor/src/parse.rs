//! Markdown to blocks, with what the old editor's reader (markdown-it, then the editor's schema)
//! keeps and loses: images and HTML markup are not elements, soft breaks are spaces.

use std::fmt::Write as _;
use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::{Align, Block, Frame, Kind, ListKind, Marks, Run};

/// Stand-ins for characters the reader must take as ordinary punctuation, so that they still
/// count as punctuation for CommonMark's delimiter flanking rules (Unicode `Po` and `Pd`): a
/// `<` so that no HTML is recognised, one `~` so that it strikes nothing, and the `(` or `[`
/// that would open a link to an address markdown-it refuses.
const LT: char = '\u{2e3c}';
const TILDE: char = '\u{2e3d}';
const LPAREN: char = '\u{2e3e}';
const LBRACK: char = '\u{2e3f}';

#[derive(Default)]
struct Reader<'a> {
    source: &'a str,
    out: Vec<Block>,
    path: Vec<Frame>,
    open: Option<Block>,
    open_span: Option<(usize, usize)>,
    marks: Marks,
    bold: usize,
    italic: usize,
    strike: usize,
    image: usize,
    after_inline_el: bool,
    next_id: u32,
    /// Index in `out` where each open list starts.
    lists: Vec<usize>,
    /// List items whose opening paragraph began with `[ ] ` or `[x] `.
    task_items: Vec<(u32, bool)>,
    header: bool,
    /// The column alignments of the table being read, and the column of the next cell.
    aligns: Vec<Alignment>,
    column: usize,
}

pub(crate) fn parse(markdown: &str) -> (Vec<Block>, u32) {
    let source = hide(&markdown.replace("\r\n", "\n").replace('\r', "\n"));
    let events: Vec<(Event, Range<usize>)> = Parser::new_ext(
        &source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .into_offset_iter()
    .collect();
    let mut r = Reader {
        source: &source,
        ..Default::default()
    };
    for (i, (event, range)) in events.iter().enumerate() {
        r.event(event, range.clone(), &events[i + 1..]);
    }
    r.close();
    if r.out.is_empty() {
        r.out.push(Block::new(Vec::new(), Kind::Paragraph));
    }
    r.hoist();
    (r.out, r.next_id)
}

/// Protocols markdown-it rejects in links, leaving the Markdown syntax as plain text.
fn refused(raw: &str) -> bool {
    let url = raw.trim_start().trim_start_matches('<').trim_start();
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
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

/// Whether what follows a `<` is an address in angle brackets, `<http://…>` or `<name@host>`.
fn autolink(after: &str) -> bool {
    let Some((inside, _)) = after.split_once('>') else {
        return false;
    };
    if inside.is_empty() || inside.contains(|c: char| c.is_whitespace() || c == '<') {
        return false;
    }
    if refused(inside) {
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

/// Whether a `<` after `before` opens a link's address.
fn angle_address(before: &str) -> bool {
    let trimmed = before.trim_end_matches([' ', '\t']);
    if trimmed.ends_with("](") {
        return true;
    }
    let line = trimmed.rsplit_once('\n').map_or(trimmed, |(_, tail)| tail);
    line.trim_start_matches(' ').starts_with('[') && line.ends_with("]:")
}

/// Whether a `[` opens a definition of a refused address.
fn refused_definition(before: &str, after: &str) -> bool {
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
    refused(dest)
}

/// HTML is shown as the text it is, one `~` strikes nothing, and a refused address stays as
/// plain text.
fn hide(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut backslashes = 0usize;
    for (i, c) in source.char_indices() {
        let escaped = backslashes % 2 == 1;
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        let before = &source[..i];
        let rest = &source[i + c.len_utf8()..];
        out.push(match c {
            '<' if !escaped && !autolink(rest) && !angle_address(before) => LT,
            '~' if !escaped && !rest.starts_with('~') && !before.ends_with('~') => TILDE,
            '(' if !escaped && before.ends_with(']') && refused(rest) => LPAREN,
            '[' if !escaped && refused_definition(before, rest) => LBRACK,
            c => c,
        });
    }
    out
}

fn show(text: &str) -> String {
    text.replace(LT, "<")
        .replace(TILDE, "~")
        .replace(LPAREN, "(")
        .replace(LBRACK, "[")
}

/// TipTap's `Link` `isAllowedUri`: no link mark for an address that is empty or has a scheme
/// outside its list. The words stay.
pub(crate) fn allowed(href: &str) -> bool {
    // TipTap's UNICODE_WHITESPACE_PATTERN includes invisible formatting characters.
    let clean: String = href.chars().filter(|c| !matches!(c,
        '\0'..=' ' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'..='\u{2029}' | '\u{205f}' | '\u{3000}'
    )).collect();
    if clean.is_empty() {
        return false;
    }
    let lower = clean.to_ascii_lowercase();
    let schemes = [
        "http:", "https:", "ftp:", "ftps:", "mailto:", "tel:", "callto:", "sms:", "cid:", "xmpp:",
    ];
    if schemes.iter().any(|scheme| lower.starts_with(scheme)) {
        return true;
    }
    // TipTap's pattern also takes a word holding a digit for something that is no scheme.
    !clean.starts_with(|c: char| c.is_ascii_alphabetic())
        || !clean
            .trim_start_matches(|c: char| c.is_ascii_alphabetic() || "+.-".contains(c))
            .starts_with(':')
}

/// An address as markdown-it keeps it: unsafe characters percent-encoded.
fn address(url: &str) -> String {
    let mut out = String::new();
    for c in show(url).chars() {
        if c.is_ascii_alphanumeric() || ";/?:@&=+$,-_.!~*'()#%".contains(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

impl Reader<'_> {
    fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// The block being filled; a tight list item's text has no paragraph around it.
    fn textblock(&mut self) -> &mut Block {
        let path = &self.path;
        self.open
            .get_or_insert_with(|| Block::new(path.clone(), Kind::Paragraph))
    }

    fn text(&mut self, text: &str) {
        if self.image == 0 {
            let marks = self.marks.clone();
            self.textblock().runs.push(Run {
                text: show(text),
                marks,
            });
        }
    }

    fn note_inline(&mut self, range: &Range<usize>) {
        if self.image == 0 {
            self.open_span = Some(match self.open_span {
                Some((s, e)) => (s.min(range.start), e.max(range.end)),
                None => (range.start, range.end),
            });
        }
    }

    fn begin(&mut self, kind: Kind) {
        self.close();
        self.after_inline_el = false;
        self.open_span = None;
        self.open = Some(Block::new(self.path.clone(), kind));
    }

    fn close(&mut self) {
        self.after_inline_el = false;
        let open_span = self.open_span.take();
        let Some(mut block) = self.open.take() else {
            return;
        };
        if block.is_code() {
            let mut text = block.text();
            if text.ends_with('\n') {
                text.pop();
            }
            block.runs = vec![Run {
                text,
                marks: Marks::default(),
            }];
        } else {
            // Detect task prefix from raw source before collapse, matching markdown-it-task-lists.
            if block.kind == Kind::Paragraph
                && let Some(&item @ Frame::Item { id, .. }) = block.path.last()
                && !self.out.last().is_some_and(|b| b.path.contains(&item))
                && let Some((raw_start, raw_end)) = open_span
                && let Some(checked) = match self.source[raw_start..raw_end].get(..4) {
                    Some("[ ] ") => Some(false),
                    Some("[x] " | "[X] ") => Some(true),
                    _ => None,
                }
            {
                let mut strip = 4;
                for run in &mut block.runs {
                    if strip == 0 {
                        break;
                    }
                    if run.text.len() <= strip {
                        strip -= run.text.len();
                        run.text.clear();
                    } else {
                        run.text.drain(..strip);
                        strip = 0;
                    }
                }
                self.task_items.push((id, checked));
            }
            collapse(&mut block.runs);
        }
        merge(&mut block.runs);
        self.out.push(block);
    }

    fn push(&mut self, frame: Frame) {
        self.close();
        self.path.push(frame);
    }

    /// Ends a container; an item, quote or cell with nothing in it holds an empty paragraph.
    fn pop(&mut self) {
        self.close();
        let Some(frame) = self.path.last().copied() else {
            return;
        };
        let filled = self.out.last().is_some_and(|b| b.path.contains(&frame));
        if !filled && !matches!(frame, Frame::List { .. }) {
            self.out
                .push(Block::new(self.path.clone(), Kind::Paragraph));
        }
        self.path.pop();
    }

    fn event(&mut self, event: &Event, range: Range<usize>, rest: &[(Event, Range<usize>)]) {
        match event {
            Event::Start(tag) => self.start(tag, range, rest),
            Event::End(tag) => self.end(*tag),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                self.note_inline(&range);
                if self.image == 0 {
                    self.after_inline_el = false;
                }
                self.text(t);
            }
            Event::Code(t) => {
                self.note_inline(&range);
                // Code takes no other mark.
                let outer = std::mem::replace(
                    &mut self.marks,
                    Marks {
                        code: true,
                        ..Default::default()
                    },
                );
                self.text(t);
                self.marks = outer;
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            Event::SoftBreak => {
                self.note_inline(&range);
                if self.image == 0 {
                    if !self.after_inline_el
                        || self.source[..range.start].ends_with('\t')
                        || self.source[range].starts_with('\t')
                    {
                        self.text(" ");
                    }
                    self.after_inline_el = false;
                }
            }
            Event::HardBreak => {
                self.note_inline(&range);
                if self.image == 0 {
                    let raw = &self.source[range];
                    if raw.ends_with("\\\n") {
                        self.text("\n");
                        self.after_inline_el = true;
                    } else if let Some(prefix) = raw.strip_suffix("  \n") {
                        if prefix.contains('\t') {
                            self.text(" ");
                        }
                        self.text("\n");
                        self.after_inline_el = true;
                    } else {
                        // pulldown-cmark treats ` \t\n` or `\t\t\n` as HardBreak; markdown-it
                        // keeps the leading space/tab before `\n`, so normalizeDOM doesn't strip it.
                        self.text(" ");
                        self.after_inline_el = false;
                    }
                }
            }
            Event::Rule => {
                self.close();
                self.out.push(Block::new(self.path.clone(), Kind::Rule));
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: &Tag, range: Range<usize>, rest: &[(Event, Range<usize>)]) {
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.begin(Kind::Paragraph),
            Tag::Heading { level, .. } => self.begin(Kind::Heading(*level as u8)),
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        show(info.split_whitespace().next().unwrap_or(""))
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.begin(Kind::Code(lang));
            }
            Tag::BlockQuote(_) => {
                let id = self.id();
                self.push(Frame::Quote(id));
            }
            Tag::List(start) => {
                let mut depth = 0;
                let mut tight = true;
                for (e, _) in rest {
                    match e {
                        Event::Start(Tag::List(_)) => depth += 1,
                        Event::End(TagEnd::List(_)) if depth == 0 => break,
                        Event::End(TagEnd::List(_)) => depth -= 1,
                        Event::Start(Tag::Paragraph) => tight = false,
                        _ => {}
                    }
                }
                let kind = start.map_or(ListKind::Bullet, |n| ListKind::Ordered(n.max(1)));
                let id = self.id();
                self.push(Frame::List { id, kind, tight });
                self.lists.push(self.out.len());
            }
            Tag::Item => {
                let id = self.id();
                self.push(Frame::Item { id, checked: false });
            }
            Tag::Table(aligns) => {
                self.aligns = aligns.clone();
                let id = self.id();
                self.push(Frame::Table(id));
            }
            Tag::TableHead | Tag::TableRow => {
                self.header = matches!(tag, Tag::TableHead);
                self.column = 0;
                let id = self.id();
                self.push(Frame::Row(id));
            }
            Tag::TableCell => {
                let id = self.id();
                self.push(Frame::Cell {
                    id,
                    header: self.header,
                    align: match self.aligns.get(self.column) {
                        Some(Alignment::Center) => Align::Center,
                        Some(Alignment::Right) => Align::End,
                        _ => Align::Start,
                    },
                    merged: false,
                });
                self.column += 1;
                self.textblock();
            }
            Tag::Emphasis => {
                self.note_inline(&range);
                self.italic += 1;
                self.marks.italic = true;
            }
            Tag::Strong => {
                self.note_inline(&range);
                self.bold += 1;
                self.marks.bold = true;
            }
            Tag::Strikethrough => {
                self.note_inline(&range);
                self.strike += 1;
                self.marks.strike = true;
            }
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                self.note_inline(&range);
                if !dest_url.is_empty() {
                    let mail = if *link_type == LinkType::Email {
                        "mailto:"
                    } else {
                        ""
                    };
                    let href = format!("{mail}{}", address(dest_url));
                    if allowed(&href) {
                        self.marks.link = Some((href, show(title)));
                    }
                }
            }
            Tag::Image { .. } => {
                self.note_inline(&range);
                self.image += 1;
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::HtmlBlock => {
                self.close()
            }
            TagEnd::BlockQuote(_)
            | TagEnd::Item
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow
            | TagEnd::TableCell => self.pop(),
            TagEnd::List(_) => {
                self.pop();
                let from = self.lists.pop().unwrap_or(0);
                self.tasks(from, self.path.len());
            }
            TagEnd::Emphasis => {
                self.italic = self.italic.saturating_sub(1);
                self.marks.italic = self.italic > 0;
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            TagEnd::Strong => {
                self.bold = self.bold.saturating_sub(1);
                self.marks.bold = self.bold > 0;
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            TagEnd::Strikethrough => {
                self.strike = self.strike.saturating_sub(1);
                self.marks.strike = self.strike > 0;
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            TagEnd::Link => {
                self.marks.link = None;
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            TagEnd::Image => {
                self.image = self.image.saturating_sub(1);
                if self.image == 0 {
                    self.after_inline_el = true;
                }
            }
            _ => {}
        }
    }

    /// Turns items that begin `[ ] ` or `[x] ` into a checklist, the way the old reader does:
    /// a list with any such item is split into runs of tasks and runs of plain items, and gets
    /// one empty item in front when it does not begin with a task (or was numbered).
    fn tasks(&mut self, from: usize, depth: usize) {
        let mut tasks: Vec<(u32, bool)> = Vec::new();
        let mut items: Vec<u32> = Vec::new();
        for block in &self.out[from..] {
            let Some(&Frame::Item { id, .. }) = block.path.get(depth + 1) else {
                continue;
            };
            if items.contains(&id) {
                continue;
            }
            items.push(id);
            if let Some(&(_, checked)) = self.task_items.iter().find(|t| t.0 == id) {
                tasks.push((id, checked));
            }
        }
        if tasks.is_empty() {
            return;
        }
        let list = self.out[from..].iter().find_map(|b| b.path.get(depth));
        let Some(&Frame::List { kind, .. }) = list else {
            return;
        };
        let task_of = |id| tasks.iter().find(|t| t.0 == id).map(|t| t.1);
        let prefix =
            items.first().is_some_and(|&i| task_of(i).is_none()) || kind != ListKind::Bullet;
        let mut id = 0;
        let mut was = None;
        for i in from..self.out.len() {
            let Some(&Frame::Item { id: item, .. }) = self.out[i].path.get(depth + 1) else {
                continue;
            };
            let checked = task_of(item);
            if was != Some(checked.is_some()) {
                was = Some(checked.is_some());
                id = self.id();
            }
            self.out[i].path[depth] = match checked {
                Some(_) => Frame::List {
                    id,
                    kind: ListKind::Task,
                    tight: false,
                },
                // The old reader makes these lists itself: bulleted, and tight.
                None => Frame::List {
                    id,
                    kind: ListKind::Bullet,
                    tight: true,
                },
            };
            self.out[i].path[depth + 1] = Frame::Item {
                id: item,
                checked: checked.unwrap_or(false),
            };
        }
        if prefix {
            let mut path = self.out[from].path[..depth].to_vec();
            let empty = if kind == ListKind::Bullet {
                ListKind::Task
            } else {
                kind
            };
            path.push(Frame::List {
                id: self.id(),
                kind: empty,
                tight: empty != ListKind::Task,
            });
            path.push(Frame::Item {
                id: self.id(),
                checked: false,
            });
            self.out.insert(from, Block::new(path, Kind::Paragraph));
        }
    }

    /// An item cannot begin with anything but a paragraph: such a block, and the rest of its
    /// item, moves out of the list, leaving an empty item behind.
    fn hoist(&mut self) {
        let mut i = 0;
        while i < self.out.len() {
            let block = &self.out[i];
            let Some(at) = block.path.iter().position(|f| {
                matches!(f, Frame::Item { .. })
                    && !self.out[..i].last().is_some_and(|b| b.path.contains(f))
            }) else {
                i += 1;
                continue;
            };
            if block.path.len() == at + 1 && block.kind == Kind::Paragraph {
                i += 1;
                continue;
            }
            let list = block.path[at - 1];
            let item = block.path[at];
            let empty = Block::new(block.path[..=at].to_vec(), Kind::Paragraph);
            let mut end = i;
            while end < self.out.len() && self.out[end].path.get(at) == Some(&item) {
                self.out[end].path.drain(at - 1..=at);
                end += 1;
            }
            // Remaining items of the split list become a fresh tight bullet list in ProseMirror.
            if self
                .out
                .get(end)
                .is_some_and(|b| b.path.get(at - 1) == Some(&list))
            {
                let split_list = Frame::List {
                    id: self.id(),
                    kind: ListKind::Bullet,
                    tight: true,
                };
                for rem in self.out[end..]
                    .iter_mut()
                    .take_while(|b| b.path.get(at - 1) == Some(&list))
                {
                    rem.path[at - 1] = split_list;
                }
            }
            self.out.insert(i, empty);
            i += 1;
        }
    }
}

/// Runs of spaces and line ends become one space, and none stays at an end of a line.
fn collapse(runs: &mut Vec<Run>) {
    let mut space = true;
    let mut chars: Vec<(char, usize)> = Vec::new();
    for (i, run) in runs.iter().enumerate() {
        for c in run.text.chars() {
            // Only a hard break arrives as a run that is exactly a line end.
            if c == '\n' && run.text == "\n" {
                chars.push(('\n', i));
                space = false;
            } else if matches!(c, ' ' | '\t' | '\n' | '\u{c}') {
                if !space {
                    chars.push((' ', i));
                }
                space = true;
            } else {
                chars.push((c, i));
                space = false;
            }
        }
    }
    if chars.last().is_some_and(|c| c.0 == ' ') {
        chars.pop();
    }
    for run in runs.iter_mut() {
        run.text.clear();
    }
    for (c, i) in chars {
        runs[i].text.push(c);
    }
}

pub(crate) fn merge(runs: &mut Vec<Run>) {
    runs.retain(|r| !r.text.is_empty());
    runs.dedup_by(|next, kept| {
        let same = next.marks == kept.marks;
        if same {
            kept.text.push_str(&next.text);
        }
        same
    });
}
