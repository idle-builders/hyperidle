//! Markdown to blocks, with what the old editor keeps and loses of what it reads: images are not
//! elements, a line end is a space.

use std::collections::{HashMap, HashSet};

use crate::markdown::{self, CellAlign, Inline, Style, Token};
use crate::{Align, Block, Frame, Kind, ListKind, Marks, Run};

#[derive(Default)]
struct Reader {
    out: Vec<Block>,
    path: Vec<Frame>,
    open: Option<Block>,
    marks: Marks,
    bold: usize,
    italic: usize,
    strike: usize,
    /// The old reader's page had an element just here: it takes the line end that follows.
    after_element: bool,
    /// That element was a line break.
    after_break: bool,
    next_id: u32,
    /// Index in `out` where each open list starts.
    lists: Vec<usize>,
    /// List items whose opening paragraph began with `[ ] ` or `[x] `.
    task_items: HashMap<u32, bool>,
}

pub(crate) fn parse(markdown: &str) -> (Vec<Block>, u32) {
    let document = markdown::parse(markdown);
    let mut r = Reader::default();
    let mut item_opened = false;
    for token in &document.tokens {
        match token {
            Token::QuoteOpen => {
                let id = r.id();
                r.push(Frame::Quote(id));
            }
            &Token::ListOpen { start, tight } => {
                let kind = start.map_or(ListKind::Bullet, |n| ListKind::Ordered(n.max(1).into()));
                let id = r.id();
                r.push(Frame::List { id, kind, tight });
                r.lists.push(r.out.len());
            }
            Token::ItemOpen => {
                let id = r.id();
                r.push(Frame::Item { id, checked: false });
            }
            Token::TableOpen => {
                let id = r.id();
                r.push(Frame::Table(id));
            }
            Token::RowOpen { .. } => {
                let id = r.id();
                r.push(Frame::Row(id));
            }
            Token::Cell {
                header,
                align,
                content,
            } => {
                let id = r.id();
                r.push(Frame::Cell {
                    id,
                    header: *header,
                    align: match align {
                        CellAlign::Center => Align::Center,
                        CellAlign::Right => Align::End,
                        _ => Align::Start,
                    },
                    merged: false,
                });
                r.textblock();
                r.inline(document.inline(content, false));
                r.pop();
            }
            Token::QuoteClose | Token::ItemClose | Token::TableClose | Token::RowClose => r.pop(),
            Token::ListClose => {
                r.pop();
                let from = r.lists.pop().unwrap_or(0);
                r.tasks(from, r.path.len());
            }
            Token::Paragraph { content, hidden } => {
                let mut pieces = document.inline(content, false);
                // A list item that begins `[ ] ` is a task, as markdown-it-task-lists has it.
                let checked = match content.get(..4) {
                    Some("[ ] ") => Some(false),
                    Some("[x] " | "[X] ") => Some(true),
                    _ => None,
                };
                r.close();
                if !hidden {
                    r.begin(Kind::Paragraph);
                }
                if let (true, Some(checked), Some(&Frame::Item { id, .. })) =
                    (item_opened, checked, r.path.last())
                {
                    r.task_items.insert(id, checked);
                    if let Some(Inline::Text(text)) = pieces.first_mut() {
                        text.drain(..text.len().min(3));
                    }
                    // Its checkbox.
                    r.after_element = true;
                }
                r.inline(pieces);
                r.close();
            }
            Token::Heading { level, content } => {
                r.begin(Kind::Heading(*level));
                r.inline(document.inline(content, false));
                r.close();
            }
            Token::Code { info, text } => {
                r.begin(Kind::Code(markdown::language(info)));
                r.textblock().runs.push(Run {
                    text: text.clone(),
                    marks: Marks::default(),
                });
                r.close();
            }
            Token::Rule => {
                r.close();
                r.out.push(Block::new(r.path.clone(), Kind::Rule));
            }
        }
        item_opened = matches!(token, Token::ItemOpen);
    }
    r.close();
    if r.out.is_empty() {
        r.out.push(Block::new(Vec::new(), Kind::Paragraph));
    }
    r.hoist();
    (r.out, r.next_id)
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

impl Reader {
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

    fn text(&mut self, text: String) {
        let marks = self.marks.clone();
        self.textblock().runs.push(Run { text, marks });
    }

    fn inline(&mut self, pieces: Vec<Inline>) {
        for piece in pieces {
            let mut element = true;
            let line_break = matches!(piece, Inline::Break);
            match piece {
                Inline::Text(text) => {
                    let mut text = text.replace('\r', "\n");
                    if self.after_element && text.starts_with('\n') {
                        text.remove(0);
                    }
                    // The old editor drops white space right after a line break.
                    if self.after_break {
                        let white = [' ', '\t', '\n', '\u{c}'];
                        text = text.trim_start_matches(white).to_owned();
                    }
                    if text.is_empty() {
                        continue;
                    }
                    element = false;
                    // Only a break is a line end in a run; blank text opens no paragraph.
                    if self.open.is_some() || !text.trim_ascii().is_empty() {
                        self.text(text.replace('\n', " "));
                    }
                }
                Inline::Code(text) => {
                    // Code takes no other mark.
                    let code = Marks {
                        code: true,
                        ..Default::default()
                    };
                    let outer = std::mem::replace(&mut self.marks, code);
                    self.text(text);
                    self.marks = outer;
                }
                Inline::Break => self.text("\n".into()),
                Inline::Open(style) | Inline::Close(style) => {
                    element = matches!(piece, Inline::Close(_));
                    let (depth, mark) = match style {
                        Style::Italic => (&mut self.italic, &mut self.marks.italic),
                        Style::Bold => (&mut self.bold, &mut self.marks.bold),
                        Style::Strike => (&mut self.strike, &mut self.marks.strike),
                    };
                    *depth = if element {
                        depth.saturating_sub(1)
                    } else {
                        *depth + 1
                    };
                    *mark = *depth > 0;
                }
                Inline::Link { href, title } => {
                    element = false;
                    if !href.is_empty() && allowed(&href) {
                        self.marks.link = Some((href, title));
                    }
                }
                Inline::LinkEnd => self.marks.link = None,
                Inline::Image => {}
            }
            self.after_element = element;
            self.after_break = line_break;
        }
    }

    fn begin(&mut self, kind: Kind) {
        self.close();
        self.open = Some(Block::new(self.path.clone(), kind));
    }

    fn close(&mut self) {
        (self.after_element, self.after_break) = (false, false);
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

    /// Turns items that begin `[ ] ` or `[x] ` into a checklist, the way the old reader does:
    /// a list with any such item is split into runs of tasks and runs of plain items, and gets
    /// one empty item in front when it does not begin with a task (or was numbered).
    fn tasks(&mut self, from: usize, depth: usize) {
        let mut tasks: HashMap<u32, bool> = HashMap::new();
        let mut items: Vec<u32> = Vec::new();
        for block in &self.out[from..] {
            let Some(&Frame::Item { id, .. }) = block.path.get(depth + 1) else {
                continue;
            };
            // An item's blocks stand together.
            if items.last() == Some(&id) {
                continue;
            }
            items.push(id);
            if let Some(&checked) = self.task_items.get(&id) {
                tasks.insert(id, checked);
            }
        }
        if tasks.is_empty() {
            return;
        }
        let list = self.out[from..].iter().find_map(|b| b.path.get(depth));
        let Some(&Frame::List { kind, .. }) = list else {
            return;
        };
        let task_of = |id| tasks.get(&id).copied();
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
        // The items left behind, and the list each split list goes on as. Blocks still to come
        // are moved as they are reached, so that the whole document is passed once.
        let mut left: HashSet<u32> = HashSet::new();
        let mut split: HashMap<u32, Frame> = HashMap::new();
        for mut block in std::mem::take(&mut self.out) {
            let mut path = Vec::with_capacity(block.path.len());
            for &frame in &block.path {
                match frame {
                    Frame::Item { id, .. } if left.contains(&id) => {
                        path.pop();
                    }
                    Frame::List { .. } => {
                        let mut list = frame;
                        while let Some(&next) = split.get(&list.id()) {
                            list = next;
                        }
                        // The next block goes there at once, however often a list is split.
                        if list != frame {
                            split.insert(frame.id(), list);
                        }
                        path.push(list);
                    }
                    _ => path.push(frame),
                }
            }
            block.path = path;
            while let Some(at) = block.path.iter().position(|f| {
                matches!(f, Frame::Item { .. })
                    && !self.out.last().is_some_and(|b| b.path.contains(f))
            }) {
                if block.path.len() == at + 1 && block.kind == Kind::Paragraph {
                    break;
                }
                left.insert(block.path[at].id());
                // What is left of the split list is a fresh tight bullet list in ProseMirror.
                let rest = Frame::List {
                    id: self.id(),
                    kind: ListKind::Bullet,
                    tight: true,
                };
                split.insert(block.path[at - 1].id(), rest);
                let empty = Block::new(block.path[..=at].to_vec(), Kind::Paragraph);
                self.out.push(empty);
                block.path.drain(at - 1..=at);
            }
            self.out.push(block);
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
