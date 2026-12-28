//! What the keys and buttons do, as the old editor does it.

use std::rc::Rc;

use crate::parse::merge;
use crate::{
    Active, Align, Block, Editor, Frame, Hold, Kind, ListKind, Marks, Pos, Run, Selection,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// A heading of this level; again takes it away.
    Heading(u8),
    /// Plain text: a heading or code block becomes a paragraph, and a paragraph leaves its
    /// lists and quotes.
    Paragraph,
    Strike,
    InlineCode,
    Numbered,
    List,
    Checklist,
    Table,
    Quote,
    Code,
    Bold,
    Italic,
}

/// The runs of `runs` between two byte offsets.
pub(crate) fn slice(runs: &[Run], from: usize, to: usize) -> Vec<Run> {
    let mut out = Vec::new();
    let mut at = 0;
    for run in runs {
        let end = at + run.text.len();
        let (a, b) = (from.clamp(at, end), to.clamp(at, end));
        if a < b {
            out.push(Run {
                text: run.text[a - at..b - at].to_owned(),
                marks: run.marks.clone(),
            });
        }
        at = end;
    }
    out
}

/// Splits the runs at both offsets and gives those between them.
pub(crate) fn split_runs(runs: &mut Vec<Run>, from: usize, to: usize) -> &mut [Run] {
    let head = slice(runs, 0, from);
    let middle = slice(runs, from, to);
    let (a, b) = (head.len(), head.len() + middle.len());
    let tail = slice(runs, to, usize::MAX);
    *runs = [head, middle, tail].concat();
    &mut runs[a..b]
}

pub(crate) fn run(text: &str, marks: Marks) -> Vec<Run> {
    vec![Run {
        text: text.to_owned(),
        marks,
    }]
}

/// Characters that belong to the one before them: one Backspace takes them together.
fn joins_previous(c: char) -> bool {
    matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{20e3}')
}

pub(crate) fn previous(text: &str, at: usize) -> usize {
    let mut chars = text[..at].char_indices().rev().peekable();
    while let Some((i, c)) = chars.next() {
        if !joins_previous(c) && chars.peek().is_none_or(|&(_, p)| p != '\u{200d}') {
            return i;
        }
    }
    0
}

pub(crate) fn next(text: &str, at: usize) -> usize {
    let mut joined = false;
    for (i, c) in text[at..].char_indices() {
        if i > 0 && !joins_previous(c) && !joined {
            return at + i;
        }
        joined = c == '\u{200d}';
    }
    text.len()
}

impl Editor {
    fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    fn block(&mut self, i: usize) -> &mut Block {
        Rc::make_mut(&mut self.blocks[i])
    }

    /// Moves the selection and the highlights along with a change. `right` says which way a
    /// position at the change leans.
    fn remap(&mut self, f: impl Fn(Pos, bool) -> Pos) {
        self.sel = Selection {
            anchor: f(self.sel.anchor, true),
            head: f(self.sel.head, true),
            hold: self.sel.hold,
        };
        for (from, to) in &mut self.marked {
            *from = f(*from, true);
            *to = f(*to, false).max(*from);
        }
    }

    /// Puts `new` in place of the bytes `from..to` of block `i`.
    pub(crate) fn replace(&mut self, i: usize, from: usize, to: usize, new: Vec<Run>) {
        let added: usize = new.iter().map(|r| r.text.len()).sum();
        let block = self.block(i);
        let mut runs = slice(&block.runs, 0, from);
        runs.extend(new);
        runs.extend(slice(&block.runs, to, usize::MAX));
        merge(&mut runs);
        block.runs = runs;
        self.remap(|p, right| {
            let offset = if p.block != i || p.offset < from {
                p.offset
            } else if p.offset > to {
                p.offset - (to - from) + added
            } else if right {
                from + added
            } else {
                from
            };
            Pos::new(p.block, offset)
        });
    }

    /// Cuts block `i` at `at`; what follows becomes block `i + 1`.
    pub(crate) fn split(&mut self, i: usize, at: usize) {
        let block = self.block(i);
        let tail = Block {
            path: block.path.clone(),
            kind: block.kind.clone(),
            runs: slice(&block.runs, at, usize::MAX),
        };
        block.runs = slice(&block.runs, 0, at);
        self.blocks.insert(i + 1, Rc::new(tail));
        self.remap(|p, right| {
            if p.block > i {
                Pos::new(p.block + 1, p.offset)
            } else if p.block == i && (p.offset > at || p.offset == at && right) {
                Pos::new(i + 1, p.offset - at)
            } else {
                p
            }
        });
    }

    fn insert(&mut self, i: usize, block: Block) {
        self.blocks.insert(i, Rc::new(block));
        self.remap(|p, _| {
            if p.block >= i {
                Pos::new(p.block + 1, p.offset)
            } else {
                p
            }
        });
    }

    fn remove(&mut self, i: usize) {
        let end = if i > 0 { self.blocks[i - 1].len() } else { 0 };
        self.blocks.remove(i);
        self.remap(|p, _| {
            if p.block > i {
                Pos::new(p.block - 1, p.offset)
            } else if p.block == i && i > 0 {
                Pos::new(i - 1, end)
            } else if p.block == i {
                Pos::new(0, 0)
            } else {
                p
            }
        });
    }

    /// Adds the text of block `i + 1` to block `i`, which keeps its kind and place.
    fn join(&mut self, i: usize) {
        let at = self.blocks[i].len();
        let tail = self.blocks.remove(i + 1);
        let block = self.block(i);
        let code = block.is_code();
        block.runs.extend(tail.runs.iter().cloned().map(|mut r| {
            if code {
                r.marks = Marks::default();
            }
            r
        }));
        merge(&mut block.runs);
        self.remap(|p, _| {
            if p.block == i + 1 {
                Pos::new(i, at + p.offset)
            } else if p.block > i + 1 {
                Pos::new(p.block - 1, p.offset)
            } else {
                p
            }
        });
    }

    pub(crate) fn caret(&mut self, at: Pos) {
        self.sel = Selection::caret(at);
        self.all_selected = false;
    }

    /// The old editor keeps a paragraph after anything else at the end, to type into.
    pub(crate) fn finish(&mut self) {
        let last = self.blocks.last().expect("a block");
        if last.kind != Kind::Paragraph || !last.path.is_empty() {
            self.blocks
                .push(Rc::new(Block::new(Vec::new(), Kind::Paragraph)));
        }
        // Lifting a list can remove the container the gap stood in.
        if let Hold::Gap { depth, .. } | Hold::Node(depth) = self.sel.hold
            && self
                .blocks
                .get(self.sel.head.block)
                .is_some_and(|b| depth <= b.path.len())
        {
            return;
        }
        self.sel = Selection {
            anchor: self.clamp(self.sel.anchor),
            head: self.clamp(self.sel.head),
            hold: Hold::Text,
        };
    }

    /// The marks typed text takes at `at`: those of the character before it.
    pub(crate) fn marks_at(&self, at: Pos) -> Marks {
        let mut marks = self.marks_before(at);
        marks.soft = false;
        marks
    }

    fn marks_before(&self, at: Pos) -> Marks {
        let block = &self.blocks[at.block];
        if block.is_code() || block.runs.is_empty() {
            return Marks::default();
        }
        if at.offset == 0 {
            return block.runs[0].marks.clone();
        }
        let mut end = 0;
        for r in &block.runs {
            end += r.text.len();
            if at.offset <= end {
                return r.marks.clone();
            }
        }
        block
            .runs
            .last()
            .map(|r| r.marks.clone())
            .unwrap_or_default()
    }

    /// Text from the keyboard or an input method, with the shortcuts it may complete.
    pub fn type_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.killing = false;
        if self.sel.hold != Hold::Text {
            return self.type_held(text, Marks::default());
        }
        self.record();
        let table = (!self.all_selected)
            .then(|| {
                self.whole_table()
                    .and_then(|(from, _)| self.blocks[from].table())
            })
            .flatten();
        self.delete_selected();
        // With a whole table selected the old editor types into its last cell.
        if let Some(tid) = table {
            let (_, to) = self.span(self.sel.head.block, tid);
            self.caret(Pos::new(to - 1, 0));
        }
        let at = self.sel.head;
        let mut marks = self.pending.take().unwrap_or_else(|| self.marks_at(at));
        // TipTap's unlinkTrailingWhitespace: a space typed at the end of a link is unlinked.
        if text.chars().all(char::is_whitespace) && marks.link.is_some() {
            let block = &self.blocks[at.block];
            let continues = slice(&block.runs, at.offset, usize::MAX)
                .first()
                .is_some_and(|r| r.marks.link == marks.link);
            if !continues {
                marks.link = None;
            }
        }
        self.replace(at.block, at.offset, at.offset, run(text, marks));
        self.caret(Pos::new(at.block, at.offset + text.len()));
        self.shortcut(text);
        self.finish();
    }

    /// The containers both ends share and the blocks of their children that the selection
    /// touches: ProseMirror's `blockRange`.
    fn block_range(&self, a: usize, b: usize) -> (usize, usize, usize) {
        let (first, last) = (&self.blocks[a].path, &self.blocks[b].path);
        let depth = if a == b {
            first.len()
        } else {
            first
                .iter()
                .zip(last)
                .take_while(|(x, y)| x.id() == y.id())
                .count()
        };
        let from = first.get(depth).map_or(a, |f| self.span(a, f.id()).0);
        let to = last.get(depth).map_or(b, |f| self.span(b, f.id()).1 - 1);
        (depth, from, to)
    }

    /// Whether the children from block `from` on of the container `depth` deep can be wrapped:
    /// lists and tables hold only their own, and an item starts with a paragraph.
    fn takes(&self, depth: usize, from: usize) -> bool {
        match depth.checked_sub(1).map(|d| self.blocks[from].path[d]) {
            Some(Frame::List { .. } | Frame::Table(_) | Frame::Row(_)) => false,
            Some(Frame::Item { .. }) => !self.opens_item(from),
            _ => true,
        }
    }

    /// TipTap's `clearNodes`: the blocks `a..=b` become plain paragraphs out of every list and
    /// quote.
    fn clear_nodes(&mut self, a: usize, b: usize) {
        // A quote is lifted away whole, what is not selected in it too.
        let quotes: Vec<u32> = self.blocks[a..=b]
            .iter()
            .flat_map(|x| &x.path)
            .filter(|f| matches!(f, Frame::Quote(_)))
            .map(Frame::id)
            .collect();
        for i in 0..self.blocks.len() {
            if self.blocks[i].path.iter().any(|f| quotes.contains(&f.id())) {
                self.block(i).path.retain(|f| !quotes.contains(&f.id()));
            }
        }
        for i in a..=b {
            while self.blocks[i].item().is_some() {
                let whole = self.opens_item(i);
                self.lift_item_from(i, whole);
            }
            if self.blocks[i].kind != Kind::Rule {
                let block = self.block(i);
                block.kind = Kind::Paragraph;
            }
        }
    }

    /// Whether block `i` is the paragraph a list item begins with.
    fn opens_item(&self, i: usize) -> bool {
        let Some(&item @ Frame::Item { .. }) = self.blocks[i].path.last() else {
            return false;
        };
        i == 0 || !self.blocks[i - 1].path.contains(&item)
    }

    /// Before a shortcut changes anything, so that undo gives back what was typed.
    fn shortcut_step(&mut self) {
        self.flush_undo();
        self.open_undo = Some(self.snapshot());
    }

    pub(crate) fn shortcut(&mut self, typed: &str) {
        let at = self.sel.head;
        let block = &self.blocks[at.block];
        if block.is_code() {
            return;
        }
        let text = block.text();
        let before = &text[..at.offset];
        let space = typed.ends_with(' ');
        let start = before
            .strip_suffix(' ')
            .map(|s| s.trim_start_matches(' '))
            .filter(|_| space);
        let para_or_head = matches!(block.kind, Kind::Paragraph | Kind::Heading(_));
        if para_or_head && !self.opens_item(at.block) {
            if let Some(start) = start {
                let exact = &before[..before.len() - 1];
                if (1..=6).contains(&exact.len()) && exact.bytes().all(|b| b == b'#') {
                    return self.block_shortcut(at, |e, i| {
                        e.block(i).kind = Kind::Heading(exact.len() as u8)
                    });
                }
                if block.kind == Kind::Paragraph && matches!(start, "-" | "+" | "*") {
                    return self
                        .block_shortcut(at, |e, i| e.wrap_list(i, i, ListKind::Bullet, false));
                }
                if block.kind == Kind::Paragraph
                    && let Some(n) = start.strip_suffix('.').and_then(|n| n.parse::<u64>().ok())
                {
                    return self
                        .block_shortcut(at, |e, i| e.wrap_list(i, i, ListKind::Ordered(n), false));
                }
                if block.kind == Kind::Paragraph && matches!(start, "[]" | "[ ]" | "[x]" | "[X]") {
                    let done = start.contains(['x', 'X']);
                    return self.block_shortcut(at, |e, i| e.wrap_list(i, i, ListKind::Task, done));
                }
                if start == ">" {
                    return self.block_shortcut(at, |e, i| e.wrap_quote(i, i));
                }
                if let Some(lang) = exact
                    .strip_prefix("```")
                    .filter(|l| l.bytes().all(|b| b.is_ascii_lowercase()))
                {
                    let lang = lang.to_owned();
                    return self.block_shortcut(at, |e, i| e.block(i).kind = Kind::Code(lang));
                }
            }
        }
        if block.kind == Kind::Paragraph && matches!(before, "---" | "—-" | "___ " | "*** ") {
            return self.block_shortcut(at, |e, i| {
                let path = e.blocks[i].path.clone();
                if e.opens_item(i) {
                    // Inside a list item, a rule sits after an empty paragraph.
                    e.insert(i, Block::new(path.clone(), Kind::Paragraph));
                    e.insert(i + 1, Block::new(path, Kind::Rule));
                    e.caret(Pos::new(i + 2, 0));
                } else {
                    e.insert(i, Block::new(path, Kind::Rule));
                    e.caret(Pos::new(i + 1, 0));
                }
            });
        }
        if space {
            return self.link_typed_address(at);
        }
        self.mark_shortcut(at, before);
    }

    fn block_shortcut(&mut self, at: Pos, change: impl FnOnce(&mut Self, usize)) {
        self.shortcut_step();
        self.replace(at.block, 0, at.offset, Vec::new());
        self.caret(Pos::new(at.block, 0));
        change(self, at.block);
    }

    /// `**bold**`, `*italic*`, `~~strike~~` and `` `code` ``.
    fn mark_shortcut(&mut self, at: Pos, before: &str) {
        for fence in ["**", "__", "~~", "*", "_", "`"] {
            let Some(rest) = before.strip_suffix(fence) else {
                continue;
            };
            let Some(open) = rest.rfind(fence) else {
                continue;
            };
            let inner = &rest[open + fence.len()..];
            let lead = rest[..open].chars().next_back();
            let free = match fence {
                "`" => lead != Some('`'),
                _ => lead.is_none_or(char::is_whitespace),
            };
            if inner.is_empty() || inner.contains(&fence[..1]) || !free {
                continue;
            }
            self.shortcut_step();
            let typed = self.snapshot();
            let mut runs = slice(
                &self.blocks[at.block].runs,
                open + fence.len(),
                open + fence.len() + inner.len(),
            );
            for r in &mut runs {
                match fence {
                    "**" | "__" => r.marks.bold = true,
                    "~~" => r.marks.strike = true,
                    "`" => {
                        r.marks = Marks {
                            code: true,
                            ..Default::default()
                        }
                    }
                    _ => r.marks.italic = true,
                }
            }
            let len = inner.len();
            self.replace(at.block, open, at.offset, runs);
            self.caret(Pos::new(at.block, open + len));
            // Typing goes on without the mark.
            self.pending = Some(Marks::default());
            self.revert = Some(typed);
            return;
        }
    }

    /// An address typed with its scheme becomes a link when a space follows it.
    fn link_typed_address(&mut self, at: Pos) {
        let text = self.blocks[at.block].text();
        let end = at.offset - 1;
        let start = text[..end]
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = &text[start..end];
        if !word.starts_with("http://") && !word.starts_with("https://") {
            return;
        }
        let mut runs = slice(&self.blocks[at.block].runs, start, end);
        if runs.iter().any(|r| r.marks.link.is_some() || r.marks.code) {
            return;
        }
        for r in &mut runs {
            r.marks.link = Some((word.to_owned(), String::new()));
        }
        self.replace(at.block, start, end, runs);
        self.caret(at);
    }

    pub fn enter(&mut self) {
        if self.all_selected {
            return;
        }
        self.killing = false;
        if self.sel.hold != Hold::Text {
            return self.open_line();
        }
        self.record();
        self.delete_selected();
        let Pos { block: i, offset } = self.sel.head;
        let block = self.blocks[i].clone();
        let text = block.text();
        let fence = text
            .strip_prefix("```")
            .filter(|l| l.bytes().all(|b| b.is_ascii_lowercase()));
        if block.is_code() {
            if offset == text.len() && text.ends_with("\n\n") {
                self.replace(i, offset - 2, offset, Vec::new());
                self.insert(i + 1, Block::new(block.path.clone(), Kind::Paragraph));
                self.caret(Pos::new(i + 1, 0));
            } else {
                self.replace(i, offset, offset, run("\n", Marks::default()));
                self.caret(Pos::new(i, offset + 1));
            }
        } else if let Some(lang) =
            fence.filter(|_| block.kind == Kind::Paragraph && offset == text.len())
        {
            let lang = lang.to_owned();
            self.block_shortcut(self.sel.head, |e, i| e.block(i).kind = Kind::Code(lang));
        } else if block.is_empty() && self.opens_item(i) {
            self.lift_item(i);
        } else if block.is_empty() && matches!(block.path.last(), Some(Frame::Quote(_))) {
            let quote = *block.path.last().expect("quote");
            if self
                .blocks
                .get(i + 1)
                .is_some_and(|b| b.path.contains(&quote))
            {
                let id = self.id();
                self.renumber(i, quote.id(), Frame::Quote(id));
            } else {
                self.block(i).path.pop();
            }
        } else {
            self.split(i, offset);
            self.caret(Pos::new(i + 1, 0));
            if let Kind::Heading(_) = block.kind {
                if offset == text.len() {
                    self.block(i + 1).kind = Kind::Paragraph;
                } else if offset == 0 {
                    self.block(i).kind = Kind::Paragraph;
                }
            }
            if let Some(&item @ Frame::Item { checked, .. }) = block.path.last() {
                let id = self.id();
                if offset == 0 && !text.is_empty() {
                    // Splitting before text keeps the text's item checked and makes the new
                    // empty item above it unchecked.
                    if let Some(last) = self.block(i).path.last_mut() {
                        *last = Frame::Item { id, checked: false };
                    }
                    if checked {
                        self.renumber(
                            i + 1,
                            item.id(),
                            Frame::Item {
                                id: item.id(),
                                checked: true,
                            },
                        );
                    }
                } else {
                    self.renumber(i + 1, item.id(), Frame::Item { id, checked: false });
                }
            }
        }
        self.grouping = true;
        self.finish();
    }

    /// Gives the blocks from `from` on that sit in container `old` the frame `new` in its place.
    fn renumber(&mut self, from: usize, old: u32, new: Frame) {
        for i in from..self.blocks.len() {
            let Some(d) = self.blocks[i].path.iter().position(|f| f.id() == old) else {
                break;
            };
            self.block(i).path[d] = new;
        }
    }

    /// Shift+Enter: exits a code block, or inserts a hard line break.
    pub fn line_break(&mut self) {
        if self.sel.hold != Hold::Text {
            return self.break_held();
        }
        self.record();
        self.delete_selected();
        let at = self.sel.head;
        if self.blocks[at.block].is_code() {
            if self
                .blocks
                .get(at.block + 1)
                .is_none_or(|b| b.kind == Kind::Rule)
            {
                let path = self.blocks[at.block].path.clone();
                self.insert(at.block + 1, Block::new(path, Kind::Paragraph));
            }
            self.caret(Pos::new(at.block + 1, 0));
            self.finish();
            return;
        }
        let mut marks = self.marks_at(at);
        marks.link = None;
        self.replace(at.block, at.offset, at.offset, run("\n", marks));
        self.caret(Pos::new(at.block, at.offset + 1));
        self.finish();
    }

    pub fn backspace(&mut self) {
        if let Some(typed) = self.revert.take() {
            return self.restore(typed);
        }
        match self.sel.hold {
            Hold::Text => {}
            Hold::Node(_) => return self.delete_held(),
            Hold::Gap { .. } => return self.pick_beside(false),
        }
        if self.select_table_before() {
            return;
        }
        self.record();
        if !self.remove_whole_table() && !self.delete_selected() {
            let Pos { block: i, offset } = self.sel.head;
            if offset > 0 {
                let from = previous(&self.blocks[i].text(), offset);
                self.replace(i, from, offset, Vec::new());
            } else {
                self.backspace_at_start(i);
            }
        }
        self.finish();
    }

    fn backspace_at_start(&mut self, i: usize) {
        let block = self.blocks[i].clone();
        if block.is_code() && (i == 0 || block.is_empty()) {
            self.block(i).kind = Kind::Paragraph;
        } else if self.opens_item(i) {
            self.lift_item(i);
        } else if let Some(&quote @ Frame::Quote(_)) = block.path.last() {
            self.block(i).path.pop();
            let id = self.id();
            self.renumber(i + 1, quote.id(), Frame::Quote(id));
        } else if i > 0 {
            let before = &self.blocks[i - 1];
            let outer = before
                .path
                .iter()
                .position(|f| matches!(f, Frame::Quote(_)) && !block.path.contains(f));
            // Nothing leaves a cell backwards.
            if block.cell().is_some() && before.cell() != block.cell() {
                return;
            }
            if before.kind == Kind::Rule && outer.is_some() {
                let path = before.path.clone();
                self.block(i).path = path;
            } else if before.kind == Kind::Rule && block.is_empty() && before.path == block.path {
                self.drop_and_pick(i, i - 1);
            } else if before.kind == Kind::Rule {
                self.remove(i - 1);
            } else if let Some(q) = outer {
                // Text after a quote goes into it, and joins the quote's own last paragraph
                // with the caret after it, as the old editor leaves it.
                if q + 1 == before.path.len() {
                    self.join(i - 1);
                    self.caret(Pos::new(i - 1, self.blocks[i - 1].len()));
                } else {
                    let path = before.path[..=q].to_vec();
                    self.block(i).path = path;
                }
            } else if before.cell() == block.cell() {
                self.join(i - 1);
            }
        }
    }

    /// The Delete key.
    pub fn delete(&mut self) {
        self.delete_forward(false);
    }

    /// At an item boundary Option+Delete skips the list keymap.
    pub fn delete_forward(&mut self, word: bool) {
        match self.sel.hold {
            Hold::Text => {}
            Hold::Node(_) => return self.delete_held(),
            Hold::Gap { .. } => return self.pick_beside(true),
        }
        if self.select_table_after() || self.drop_empty() {
            return;
        }
        self.record();
        if !self.remove_whole_table() && !self.delete_selected() {
            let Pos { block: i, offset } = self.sel.head;
            let text = self.blocks[i].text();
            if offset < text.len() {
                self.replace(i, offset, next(&text, offset), Vec::new());
            } else if let Some(after) = self.blocks.get(i + 1) {
                let block = &self.blocks[i];
                if after.kind == Kind::Rule
                    && block
                        .path
                        .iter()
                        .any(|f| matches!(f, Frame::List { .. }) && !after.path.contains(f))
                {
                    // A list takes no rule in, so it is picked.
                    self.pick(i + 1);
                } else if after.kind == Kind::Rule {
                    self.remove(i + 1);
                } else if after.cell() == block.cell() {
                    self.delete_boundary(i, word);
                }
            }
        }
        self.finish();
    }

    /// The blocks of the table the selection covers from its first cell to its last.
    fn whole_table(&self) -> Option<(usize, usize)> {
        let (a, b) = (self.sel.start(), self.sel.end());
        let (from, to) = self.span(a.block, self.blocks[a.block].table()?);
        let last = &self.blocks[to - 1];
        (a == Pos::new(from, 0)
            && b == Pos::new(to - 1, last.len())
            && self.blocks[from].cell() != last.cell())
        .then_some((from, to))
    }

    /// Backspace or Delete on a whole table takes the table away, as in the old editor.
    fn remove_whole_table(&mut self) -> bool {
        if self.all_selected {
            return false;
        }
        let Some((from, to)) = self.whole_table() else {
            return false;
        };
        for i in (from..to).rev() {
            self.remove(i);
        }
        self.caret(self.first_text(from));
        true
    }

    /// Delete first joins the containers or lifts the next line out of its container.
    fn delete_boundary(&mut self, i: usize, word: bool) {
        let next = i + 1;
        let a = &self.blocks[i].path;
        let b = &self.blocks[next].path;
        let depth = self.shared(i, next);
        match (a.get(depth).copied(), b.get(depth).copied()) {
            (Some(q @ Frame::Quote(_)), Some(Frame::Quote(id))) => self.renumber(next, id, q),
            (Some(q @ Frame::Quote(_)), _) => {
                let end = b.get(depth).map_or(next + 1, |f| self.span(next, f.id()).1);
                for j in next..end {
                    self.block(j).path.insert(depth, q);
                }
            }
            (_, Some(Frame::Quote(_))) => {
                self.block(next).path.remove(depth);
            }
            (Some(list @ Frame::List { .. }), Some(Frame::List { id, .. })) if word => {
                self.renumber(next, id, list);
            }
            (Some(Frame::List { kind: left, .. }), Some(Frame::List { kind: right, .. }))
                if std::mem::discriminant(&left) == std::mem::discriminant(&right) =>
            {
                self.join(i)
            }
            (Some(Frame::List { .. }), Some(Frame::List { .. }))
            | (Some(Frame::Item { .. }), Some(Frame::Item { .. }))
                if word || matches!(a[depth], Frame::List { .. }) =>
            {
                let Some(from) = self.blocks[next].item() else {
                    return;
                };
                let end = self.span(next, b[from].id()).1;
                let path = a.clone();
                for j in next..end {
                    self.block(j).path.splice(..=from, path.iter().copied());
                }
            }
            (_, Some(Frame::List { .. })) if self.blocks[i].is_empty() => self.join(i),
            (_, Some(Frame::List { .. })) => self.lift_item(next),
            (Some(Frame::List { .. }), None) if self.blocks[next].kind == Kind::Paragraph => {
                let mut path = a[..=depth].to_vec();
                path.push(Frame::Item {
                    id: self.id(),
                    checked: false,
                });
                self.block(next).path = path;
            }
            _ => self.join(i),
        }
    }

    /// Backspace at the start of the text after a table selects the table.
    fn select_table_before(&mut self) -> bool {
        let Pos { block: i, offset } = self.sel.head;
        let block = &self.blocks[i];
        if !self.sel.is_empty()
            || offset > 0
            || i == 0
            || self.opens_item(i)
            || matches!(block.path.last(), Some(Frame::Quote(_)))
            || (block.is_code() && block.is_empty())
        {
            return false;
        }
        let Some(table) = self.blocks[i - 1]
            .table()
            .filter(|t| block.table() != Some(*t))
        else {
            return false;
        };
        let (from, to) = self.span(i - 1, table);
        let end = Pos::new(to - 1, self.blocks[to - 1].len());
        self.select(Pos::new(from, 0), end);
        true
    }

    /// Delete at the end of the text before a table selects the table.
    fn select_table_after(&mut self) -> bool {
        let Pos { block: i, offset } = self.sel.head;
        let block = &self.blocks[i];
        if !self.sel.is_empty() || offset < block.len() {
            return false;
        }
        let Some(table) = self
            .blocks
            .get(i + 1)
            .and_then(|after| after.table())
            .filter(|t| block.table() != Some(*t))
        else {
            return false;
        };
        let (from, to) = self.span(i + 1, table);
        let end = Pos::new(to - 1, self.blocks[to - 1].len());
        self.select(Pos::new(from, 0), end);
        true
    }

    /// Delete on an empty line takes the line where that is how a rule gets picked, and at the
    /// end of the document.
    fn drop_empty(&mut self) -> bool {
        let i = self.sel.head.block;
        let block = &self.blocks[i];
        if !self.sel.is_empty() || !block.is_empty() || block.kind != Kind::Paragraph {
            return false;
        }
        let beside = |j: usize| {
            self.blocks
                .get(j)
                .is_some_and(|b| b.kind == Kind::Rule && b.path == block.path)
        };
        if beside(i + 1) {
            self.drop_and_pick(i, i);
            return true;
        }
        if i + 1 < self.blocks.len() || i == 0 || !block.path.is_empty() {
            return false;
        }
        if beside(i - 1) {
            self.drop_and_pick(i, i - 1);
        } else {
            self.record_step();
            self.remove(i);
            self.caret(Pos::new(i - 1, self.blocks[i - 1].len()));
            self.finish();
        }
        true
    }

    fn drop_and_pick(&mut self, line: usize, rule: usize) {
        self.record_step();
        self.remove(line);
        self.finish();
        self.pick(rule);
    }

    /// Removes the selected text, whatever blocks it covers. False when nothing is selected.
    pub(crate) fn delete_selected(&mut self) -> bool {
        if self.all_selected {
            self.blocks = vec![Rc::new(Block::new(Vec::new(), Kind::Paragraph))];
            self.marked.clear();
            self.caret(Pos::new(0, 0));
            return true;
        }
        if self.sel.is_empty() {
            return false;
        }
        let (a, b) = (self.sel.start(), self.sel.end());
        if a.block == b.block {
            self.replace(a.block, a.offset, b.offset, Vec::new());
            self.caret(a);
            return true;
        }
        let first = self.blocks[a.block].clone();
        let last = self.blocks[b.block].clone();
        // A code block cannot take styled text; that stays a block of its own.
        let apart = first.is_code()
            && slice(&last.runs, b.offset, usize::MAX)
                .iter()
                .any(|r| r.marks != Marks::default());
        self.replace(a.block, a.offset, first.len(), Vec::new());
        self.replace(b.block, 0, b.offset, Vec::new());
        // What the selection took is now at its start.
        self.remap(|p, _| {
            if p.block > a.block && p.block < b.block {
                a
            } else {
                p
            }
        });
        // A table stays whole where it goes on outside the selection: its cells are emptied.
        let kept = |e: &Self, i: usize| {
            e.blocks[i].table().is_some_and(|t| {
                first.table() == Some(t)
                    || e.blocks[b.block + 1..].iter().any(|x| x.table() == Some(t))
            })
        };
        let keep: Vec<bool> = (a.block + 1..=b.block).map(|i| kept(self, i)).collect();
        if !apart {
            if !keep.last().copied().unwrap_or(false) {
                self.reparent(b.block + 1, &first.path, &last.path);
            }
            let mut tail = std::mem::take(&mut self.block(b.block).runs);
            if first.is_code() {
                tail.iter_mut().for_each(|r| r.marks = Marks::default());
            }
            let joined = self.block(a.block);
            joined.runs.extend(tail);
            merge(&mut joined.runs);
            self.remap(|p, _| {
                if p.block == b.block {
                    Pos::new(a.block, a.offset + p.offset)
                } else {
                    p
                }
            });
        }
        for i in (a.block + 1..=b.block).rev() {
            if apart && i == b.block {
                continue;
            }
            if keep[i - a.block - 1] {
                let len = self.blocks[i].len();
                self.replace(i, 0, len, Vec::new());
            } else {
                self.remove(i);
            }
        }
        self.caret(a);
        true
    }

    /// What hung under the block where a deleted selection ended now hangs under its start.
    fn reparent(&mut self, from: usize, start: &[Frame], end: &[Frame]) {
        for i in from..self.blocks.len() {
            let mut depth = 0;
            while let (Some(f), Some(e), Some(s)) = (
                self.blocks[i].path.get(depth),
                end.get(depth),
                start.get(depth),
            ) && f.id() == e.id()
                && std::mem::discriminant(e) == std::mem::discriminant(s)
                && matches!(e, Frame::Quote(_) | Frame::List { .. } | Frame::Item { .. })
            {
                let s = *s;
                self.block(i).path[depth] = s;
                depth += 1;
            }
            if depth == 0 {
                break;
            }
        }
    }

    /// The blocks in the same container `id` as block `i`.
    pub(crate) fn span(&self, i: usize, id: u32) -> (usize, usize) {
        let inside = |b: &Rc<Block>| b.path.iter().any(|f| f.id() == id);
        let from = self.blocks[..i]
            .iter()
            .rposition(|b| !inside(b))
            .map_or(0, |p| p + 1);
        let to = self.blocks[i..]
            .iter()
            .position(|b| !inside(b))
            .map_or(self.blocks.len(), |p| i + p);
        (from, to)
    }

    /// Takes the list item of block `i` out one level.
    fn lift_item(&mut self, i: usize) {
        self.lift_item_from(i, true);
    }

    /// Takes block `i`'s list item (or, with `!whole`, only from block `i` on) out one level.
    fn lift_item_from(&mut self, i: usize, whole: bool) {
        let Some(d) = self.blocks[i].item() else {
            return;
        };
        if d == 0 {
            return;
        }
        let (list, item) = (self.blocks[i].path[d - 1], self.blocks[i].path[d]);
        let (item_start, to) = self.span(i, item.id());
        let from = if whole { item_start } else { i };
        let (_, end) = self.span(i, list.id());
        let nested = whole
            && d >= 3
            && matches!(self.blocks[i].path[d - 2], Frame::Item { .. })
            && matches!(
                (self.blocks[i].path[d - 3], list),
                (
                    Frame::List { kind: outer, .. },
                    Frame::List { kind: inner, .. }
                ) if (outer == ListKind::Task) == (inner == ListKind::Task)
            );
        // The items after it become its children, or a list of their own.
        let own = self.blocks[to - 1]
            .path
            .get(d + 1)
            .copied()
            .filter(|f| matches!(f, Frame::List { .. }));
        let after = match (own, list) {
            (Some(own), _) if nested => own,
            (_, Frame::List { kind, tight, .. }) => Frame::List {
                id: self.id(),
                kind,
                tight,
            },
            _ => list,
        };
        for j in to..end {
            let path = &mut self.block(j).path;
            if nested && path.len() >= d {
                path[d - 2] = item;
                path[d - 1] = after;
            } else if let Some(ld) = path.iter().position(|f| f.id() == list.id()) {
                path[ld] = after;
            }
        }
        for j in from..to {
            let path = &mut self.block(j).path;
            if nested && path.len() >= d {
                path.drain(d - 2..d);
            } else if let Some(ld) = path.iter().position(|f| f.id() == list.id())
                && ld + 1 < path.len()
            {
                path.drain(ld..=ld + 1);
            }
        }
    }

    /// Puts the list item of block `i` under the item before it.
    fn sink_item(&mut self, i: usize) {
        let Some(d) = self.blocks[i].item() else {
            return;
        };
        if d == 0 {
            return;
        }
        let (list, item) = (self.blocks[i].path[d - 1], self.blocks[i].path[d]);
        let (from, to) = self.span(i, item.id());
        let Some(before) = from.checked_sub(1).map(|j| self.blocks[j].clone()) else {
            return;
        };
        if before.path.get(d - 1).map(Frame::id) != Some(list.id()) || before.path.len() <= d {
            return;
        }
        let parent = before.path[d];
        let under = match (before.path.get(d + 1), list) {
            (Some(&sub @ Frame::List { .. }), _) => sub,
            (_, Frame::List { kind, tight, .. }) => Frame::List {
                id: self.id(),
                kind,
                tight,
            },
            _ => return,
        };
        for j in from..to {
            if self.blocks[j].path.len() >= d {
                self.block(j).path.splice(d - 1..d, [list, parent, under]);
            }
        }
    }

    /// Tab and Shift+Tab: the next or previous cell, or an item one level in or out. False
    /// when there is nothing to do, and the key moves the focus on.
    pub fn tab(&mut self, back: bool) -> bool {
        let i = self.sel.head.block;
        if self.blocks[i].table().is_some() {
            return self.next_cell(back);
        }
        if self.blocks[i].item().is_none() {
            return false;
        }
        self.flush_undo();
        let before = self.snapshot();
        let (a, b) = (self.sel.start().block, self.sel.end().block);
        let mut done = Vec::new();
        for j in a..=b {
            let block = &self.blocks[j];
            let Some(d) = block.item() else { continue };
            let id = block.path[d].id();
            // An item inside one already moved goes with it.
            if block.path.iter().any(|f| done.contains(&f.id())) {
                continue;
            }
            done.push(id);
            if back {
                self.lift_item(j)
            } else {
                self.sink_item(j)
            }
        }
        self.finish();
        let moved = self.blocks != before.blocks;
        if moved {
            self.push_diff(before);
            self.redo.clear();
            self.grouping = false;
        }
        moved
    }

    fn next_cell(&mut self, back: bool) -> bool {
        let i = self.sel.head.block;
        let block = &self.blocks[i];
        let (Some(cell), Some(table)) = (block.cell(), block.table()) else {
            return false;
        };
        let (from, to) = self.span(i, cell);
        let (_, table_end) = self.span(i, table);
        let target = if back {
            from.checked_sub(1)
                .filter(|&j| self.blocks[j].table() == Some(table))
        } else if to < table_end {
            Some(to)
        } else {
            self.add_row(table, table_end);
            Some(table_end)
        };
        let Some(target) = target else { return false };
        let (start, end) = self.span(target, self.blocks[target].cell().expect("cell"));
        let end = Pos::new(end - 1, self.blocks[end - 1].len());
        self.select(Pos::new(start, 0), end);
        true
    }

    /// Adds an empty row after the table's last block, at `at`.
    fn add_row(&mut self, table: u32, at: usize) {
        self.record_step();
        let last = &self.blocks[at - 1].path;
        let depth = last
            .iter()
            .position(|f| f.id() == table)
            .expect("in the table");
        let row = last[depth + 1].id();
        let mut cells: Vec<u32> = self.blocks[..at]
            .iter()
            .filter(|b| b.path.get(depth + 1).map(Frame::id) == Some(row))
            .filter_map(|b| b.cell())
            .collect();
        cells.dedup();
        let mut prefix = last[..=depth].to_vec();
        prefix.push(Frame::Row(self.id()));
        for k in 0..cells.len() {
            let mut path = prefix.clone();
            path.push(Frame::Cell {
                id: self.id(),
                header: false,
                align: Align::default(),
                merged: false,
            });
            self.insert(at + k, Block::new(path, Kind::Paragraph));
        }
        self.finish();
    }

    /// Ticks or unticks the `n`th box of the document.
    pub fn check(&mut self, n: usize) {
        let mut boxes = Vec::new();
        for (i, block) in self.blocks.iter().enumerate() {
            for pair in block.path.windows(2) {
                if let [
                    Frame::List {
                        kind: ListKind::Task,
                        ..
                    },
                    item @ Frame::Item { .. },
                ] = pair
                    && !boxes.iter().any(|(_, b)| b == item)
                {
                    boxes.push((i, *item));
                }
            }
        }
        let Some(&(first, Frame::Item { id, checked })) = boxes.get(n) else {
            return;
        };
        self.record_step();
        self.renumber(
            first,
            id,
            Frame::Item {
                id,
                checked: !checked,
            },
        );
        self.grouping = false;
    }

    /// Makes each of the blocks `a..=b` an item of one new list, joined to a like list before
    /// or after it.
    fn wrap_list(&mut self, a: usize, b: usize, kind: ListKind, checked: bool) {
        let base_path = self.blocks[a].path.clone();
        let depth = base_path.len();
        let tight = kind != ListKind::Task;
        let before = a.checked_sub(1).and_then(|i| {
            if self.blocks[i].path.get(..depth) != Some(base_path.as_slice()) {
                return None;
            }
            let count = self.items_in(self.blocks[i].path.get(depth)?.id());
            match (self.blocks[i].path[depth], kind) {
                (
                    l @ Frame::List {
                        kind: ListKind::Bullet,
                        ..
                    },
                    ListKind::Bullet,
                )
                | (
                    l @ Frame::List {
                        kind: ListKind::Task,
                        ..
                    },
                    ListKind::Task,
                ) => Some(l),
                (
                    l @ Frame::List {
                        kind: ListKind::Ordered(s),
                        ..
                    },
                    ListKind::Ordered(n),
                ) if s + count == n => Some(l),
                _ => None,
            }
        });
        let after = self.blocks.get(b + 1).and_then(|blk| {
            if blk.path.get(..depth) != Some(base_path.as_slice()) {
                return None;
            }
            match (blk.path.get(depth).copied()?, kind) {
                (
                    l @ Frame::List {
                        kind: ListKind::Bullet,
                        ..
                    },
                    ListKind::Bullet,
                )
                | (
                    l @ Frame::List {
                        kind: ListKind::Task,
                        ..
                    },
                    ListKind::Task,
                ) => Some(l),
                _ => None,
            }
        });
        let mut cur_path = base_path;
        let mut last_item = None;
        let mut list = before.or(after).unwrap_or_else(|| Frame::List {
            id: self.id(),
            kind,
            tight,
        });
        for i in a..=b {
            if let Some(item) = last_item
                && self.blocks[i].path.starts_with(&cur_path)
                && (self.blocks[i].path.len() > cur_path.len()
                    || self.blocks[i].kind != Kind::Paragraph)
            {
                let at = cur_path.len();
                self.block(i).path.splice(at..at, [list, item]);
                continue;
            }
            if self.blocks[i].kind == Kind::Rule {
                continue;
            }
            if self.blocks[i].path != cur_path {
                cur_path = self.blocks[i].path.clone();
                list = Frame::List {
                    id: self.id(),
                    kind,
                    tight,
                };
            }
            let item = Frame::Item {
                id: self.id(),
                checked,
            };
            last_item = Some(item);
            let target = self.block(i);
            target.kind = Kind::Paragraph;
            target.path.extend([list, item]);
        }
        if let (Some(_), Some(after_list)) = (before, after)
            && after_list.id() != list.id()
        {
            self.renumber(b + 1, after_list.id(), list);
        }
    }

    fn items_in(&self, list: u32) -> u64 {
        let mut items: Vec<u32> = self
            .blocks
            .iter()
            .filter_map(|b| {
                let d = b.path.iter().position(|f| f.id() == list)?;
                Some(b.path.get(d + 1)?.id())
            })
            .collect();
        items.dedup();
        items.len() as u64
    }

    fn wrap_quote(&mut self, a: usize, b: usize) {
        let quote = Frame::Quote(self.id());
        let depth = self.blocks[a].path.len();
        for i in a..=b {
            let at = depth.min(self.blocks[i].path.len());
            self.block(i).path.insert(at, quote);
        }
    }

    /// A format bar button or a picked block, on the selection.
    pub fn format(&mut self, format: Format) {
        if matches!(
            format,
            Format::Bold | Format::Italic | Format::Strike | Format::InlineCode
        ) {
            return self.toggle_mark(format);
        }
        let held = self.sel.hold;
        if let Hold::Gap { .. } = held {
            match format {
                Format::Table => self.open_line(),
                // No line is there for these to change.
                Format::Quote | Format::Paragraph | Format::Heading(_) | Format::Code => return,
                _ => {}
            }
        }
        self.record_step();
        let block = self.blocks[self.sel.head.block].clone();
        self.apply(format);
        if let Hold::Node(depth) = held
            && depth == block.path.len()
        {
            let i = self.sel.head.block;
            if block.kind == Kind::Rule && self.blocks[i].kind == Kind::Rule {
                // A rule stays picked inside what now holds it.
                let depth = self.blocks[i].path.len();
                self.sel.hold = Hold::Node(depth);
            } else if self.blocks[i] != block {
                self.sel = Selection::caret(Pos::new(i, 0));
            }
        }
    }

    /// A row of the `/` menu: what was typed goes from the start of the block to the caret,
    /// then the button's work. A wrap in a list or quote, a lift out of one, or a table put
    /// before words is a step of its own to undo, as in the old editor's history.
    pub fn take_block(&mut self, format: Format) {
        let at = self.sel.head;
        self.record();
        self.replace(at.block, 0, at.offset, Vec::new());
        self.caret(Pos::new(at.block, 0));
        self.finish();
        let block = &self.blocks[at.block];
        let list = block.path.iter().rev().find_map(|f| match *f {
            Frame::List { kind, .. } => Some(kind),
            _ => None,
        });
        let converts = block.kind != Kind::Paragraph;
        let own_step = match format {
            Format::Quote => true,
            Format::Table => !block.is_empty(),
            Format::List => !converts && matches!(list, None | Some(ListKind::Bullet)),
            Format::Checklist => !converts && matches!(list, None | Some(ListKind::Task)),
            _ => false,
        };
        if own_step {
            self.format(format);
        } else {
            self.apply(format);
        }
    }

    /// A name from the `@` picker takes the place of what was typed from byte `from` of the
    /// caret's block to the caret, in the marks that stood there.
    pub fn take_mention(&mut self, from: usize, name: &str) {
        let at = self.sel.head;
        let marks = self.marks_at(Pos::new(at.block, from + 1));
        let text = format!("@{name} ");
        self.record();
        self.replace(at.block, from, at.offset, run(&text, marks));
        self.caret(Pos::new(at.block, from + text.len()));
        self.finish();
    }

    /// What [`Editor::format`] does once the step to undo is open.
    fn apply(&mut self, format: Format) {
        let (a, b) = (self.sel.start().block, self.sel.end().block);
        let block = self.blocks[a].clone();
        let list = block.path.iter().rev().find_map(|f| match *f {
            Frame::List { id, kind, .. } => Some((id, kind)),
            _ => None,
        });
        match format {
            Format::Paragraph => {
                if (a..=b).all(|i| self.blocks[i].kind == Kind::Paragraph) {
                    for i in a..=b {
                        while self.blocks[i].item().is_some() {
                            self.lift_item(i);
                        }
                        self.block(i).path.retain(|f| !matches!(f, Frame::Quote(_)));
                    }
                } else {
                    for i in a..=b {
                        if self.blocks[i].kind != Kind::Rule {
                            self.block(i).kind = Kind::Paragraph;
                        }
                    }
                }
            }
            Format::Heading(_) | Format::Code => {
                let kind = match format {
                    Format::Heading(level) => Kind::Heading(level),
                    _ => Kind::Code(String::new()),
                };
                let on = self.covered_by(|b| match (&b.kind, &kind) {
                    (Kind::Code(_), Kind::Code(_)) => true,
                    (kind, want) => kind == want,
                });
                let target = if on { Kind::Paragraph } else { kind };
                // TipTap changes what can take the kind: the first paragraph of a list item
                // cannot be anything else.
                let can = |e: &Self, i: usize| {
                    let block = &e.blocks[i];
                    block.kind != Kind::Rule
                        && block.kind != target
                        && (target == Kind::Paragraph || !e.opens_item(i))
                };
                // Where nothing can, it first takes everything out of its containers.
                if !(a..=b).any(|i| can(self, i)) {
                    if (a..=b).any(|i| self.item_has_nested_list(i)) {
                        self.grouping = false;
                        return;
                    }
                    self.clear_nodes(a, b);
                }
                for i in a..=b {
                    if !can(self, i) {
                        continue;
                    }
                    let block = self.block(i);
                    block.kind = target.clone();
                    if block.is_code() {
                        for r in &mut block.runs {
                            r.marks = Marks::default();
                        }
                        merge(&mut block.runs);
                    }
                }
            }
            Format::Quote => {
                let (depth, from, to) = self.block_range(a, b);
                if self.active_frame(Active::Quote) {
                    let quote = block.path[..depth]
                        .iter()
                        .rev()
                        .find(|f| matches!(f, Frame::Quote(_)))
                        .copied();
                    if let Some(quote) = quote {
                        // TipTap lifts what is selected out of what holds it closest: out of an
                        // item in the quote first, then out of the quote.
                        match block.path.get(depth - 1) {
                            Some(Frame::Item { .. }) => {
                                for i in a..=b {
                                    self.lift_item(i);
                                }
                            }
                            Some(Frame::List { .. }) => {}
                            _ => {
                                for i in a..=b {
                                    self.block(i).path.retain(|f| *f != quote);
                                }
                                let id = self.id();
                                self.renumber(b + 1, quote.id(), Frame::Quote(id));
                            }
                        }
                    }
                } else if self.takes(depth, from) {
                    let quote = Frame::Quote(self.id());
                    for i in from..=to {
                        self.block(i).path.insert(depth, quote);
                    }
                }
            }
            Format::List | Format::Numbered | Format::Checklist => {
                let want = match format {
                    Format::List => ListKind::Bullet,
                    Format::Numbered => ListKind::Ordered(1),
                    _ => ListKind::Task,
                };
                let same =
                    |kind: ListKind| std::mem::discriminant(&kind) == std::mem::discriminant(&want);
                let (depth, from, to) = self.block_range(a, b);
                // The list the selection starts in, where the selection stays in it.
                let at = block
                    .path
                    .iter()
                    .rposition(|f| matches!(f, Frame::List { .. }));
                let inside = at.is_some_and(|at| depth >= 1 && depth <= at + 2);
                let current = list.filter(|_| inside);
                let first = &self.blocks[from];
                if let Some((id, kind)) = current
                    && same(kind)
                {
                    let mut items = Vec::new();
                    for i in a..=b {
                        let Some(d) = self.blocks[i].path.iter().position(|f| f.id() == id) else {
                            continue;
                        };
                        let item_id = self.blocks[i].path[d + 1].id();
                        if !items.iter().any(|&(_, prev)| prev == item_id) {
                            items.push((i, item_id));
                        }
                    }
                    for (i, _) in items {
                        self.lift_item(i);
                    }
                } else if let Some((id, kind)) = current
                    && kind != ListKind::Task
                    && want != ListKind::Task
                {
                    // Bulleted and numbered lists have the same items: the whole list turns.
                    for i in 0..self.blocks.len() {
                        if let Some(d) = self.blocks[i].path.iter().position(|f| f.id() == id)
                            && let Frame::List { kind, .. } = &mut self.block(i).path[d]
                        {
                            *kind = want;
                        }
                    }
                } else if self.takes(depth, from)
                    && first.kind == Kind::Paragraph
                    && first.path.len() == depth
                {
                    self.wrap_list(from, to, want, false);
                } else if current.is_some() || first.table().is_none() {
                    if current.is_some() && (a..=b).any(|i| self.item_has_nested_list(i)) {
                        self.grouping = false;
                        return;
                    }
                    self.clear_nodes(a, b);
                    self.wrap_list(a, b, want, false);
                }
            }
            Format::Table => self.insert_table(),
            Format::Bold | Format::Italic | Format::Strike | Format::InlineCode => {
                unreachable!("handled above")
            }
        }
        // Wrapping touches only the ends of what it wraps, so what is typed next is a step of
        // its own; the old editor joins the rest to it when typed at once.
        if matches!(
            format,
            Format::Quote | Format::List | Format::Numbered | Format::Checklist
        ) {
            self.grouping = false;
        }
        self.finish();
    }

    /// Whether block `i`'s innermost list item contains a nested list.
    fn item_has_nested_list(&self, i: usize) -> bool {
        let Some(d) = self.blocks[i].item() else {
            return false;
        };
        let item_id = self.blocks[i].path[d].id();
        let (from, to) = self.span(i, item_id);
        (from..to).any(|j| {
            self.blocks[j]
                .path
                .get(d + 1)
                .is_some_and(|f| matches!(f, Frame::List { .. }))
        })
    }

    /// Applies `href` as a link to the selection, or inserts it as a linked URL when empty.
    pub fn set_link(&mut self, href: &str) {
        // TipTap refuses some addresses on words, not on the address it puts in itself.
        if href.is_empty() || !(self.sel.is_empty() || crate::parse::allowed(href)) {
            return;
        }
        if let Hold::Gap { .. } = self.sel.hold {
            let marks = Marks {
                link: Some((href.to_owned(), String::new())),
                ..Marks::default()
            };
            return self.type_held(href, marks);
        }
        self.record_step();
        if self.sel.is_empty() && !self.all_selected {
            let at = self.sel.head;
            // The address carries the link and nothing of the text around it.
            let marks = if self.blocks[at.block].is_code() {
                Marks::default()
            } else {
                Marks {
                    link: Some((href.to_owned(), String::new())),
                    ..Marks::default()
                }
            };
            self.replace(at.block, at.offset, at.offset, run(href, marks));
            self.caret(Pos::new(at.block, at.offset + href.len()));
        } else {
            let ranges = self.selected_ranges();
            for (i, from, to) in ranges {
                if self.blocks[i].is_code() {
                    continue;
                }
                let mut runs = slice(&self.blocks[i].runs, from, to);
                for r in &mut runs {
                    if !r.marks.code {
                        r.marks.link = Some((href.to_owned(), String::new()));
                    }
                }
                let (sel, marked) = (self.sel, self.marked.clone());
                self.replace(i, from, to, runs);
                (self.sel, self.marked) = (sel, marked);
            }
        }
        self.grouping = false;
        self.finish();
    }

    fn insert_table(&mut self) {
        let (a, b) = (self.sel.start(), self.sel.end());
        let apart = a.block != b.block
            && !self.all_selected
            && self.blocks[a.block..=b.block]
                .iter()
                .all(|x| x.table().is_none());
        let mut shared_depth = 0;
        if apart {
            self.replace(a.block, a.offset, self.blocks[a.block].len(), Vec::new());
            self.replace(b.block, 0, b.offset, Vec::new());
            for i in (a.block + 1..b.block).rev() {
                self.remove(i);
            }
            // From one item into the next, what is left of the second joins the first.
            let (first, last) = (
                self.blocks[a.block].path.clone(),
                self.blocks[a.block + 1].path.clone(),
            );
            let shared = first
                .iter()
                .zip(&last)
                .take_while(|(x, y)| x.id() == y.id())
                .count();
            if matches!(
                (first.get(shared), last.get(shared)),
                (Some(Frame::Item { .. }), Some(Frame::Item { .. }))
            ) {
                self.reparent(a.block + 1, &first, &last);
            }
            self.caret(a);
            shared_depth = shared;
        } else {
            self.delete_selected();
        }
        let Pos {
            block: mut i,
            offset,
        } = self.sel.head;
        let mut path = self.blocks[i].path.clone();
        if apart {
            // Nothing is left of the last block when the selection took all of it.
            if self.blocks[i + 1].is_empty() && !self.opens_item(i + 1) {
                self.remove(i + 1);
            }
            // An item keeps its first paragraph, empty or not; otherwise a block taken from
            // its start goes, and with it what held it alone.
            if offset > 0 || self.opens_item(i) {
                i += 1;
            } else {
                path.truncate(shared_depth);
                self.remove(i);
            }
        } else if !self.blocks[i].is_empty() {
            if offset > 0 {
                if offset < self.blocks[i].len() {
                    self.split(i, offset);
                }
                i += 1;
            }
        } else {
            self.remove(i);
        }
        let table = Frame::Table(self.id());
        for row in 0..3 {
            let line = Frame::Row(self.id());
            for column in 0..3 {
                let mut inside = path.clone();
                inside.extend([
                    table,
                    line,
                    Frame::Cell {
                        id: self.id(),
                        header: row == 0,
                        align: Align::default(),
                        merged: false,
                    },
                ]);
                let at = i + row * 3 + column;
                self.blocks
                    .insert(at, Rc::new(Block::new(inside, Kind::Paragraph)));
            }
        }
        self.caret(Pos::new(i, 0));
    }

    fn toggle_mark(&mut self, format: Format) {
        // Code takes no other mark, and nothing else marks code.
        let code = format == Format::InlineCode;
        let set = |m: &mut Marks, on: bool| match format {
            Format::Bold => m.bold = on,
            Format::Italic => m.italic = on,
            Format::Strike => m.strike = on,
            _ if on => {
                *m = Marks {
                    code: true,
                    ..Marks::default()
                }
            }
            _ => m.code = false,
        };
        let get = |m: &Marks| match format {
            Format::Bold => m.bold,
            Format::Italic => m.italic,
            Format::Strike => m.strike,
            _ => m.code,
        };
        if self.sel.is_empty() {
            let mut marks = self
                .pending
                .take()
                .unwrap_or_else(|| self.marks_at(self.sel.head));
            if marks.code && !code {
                return;
            }
            let on = !get(&marks);
            set(&mut marks, on);
            self.pending = Some(marks);
            return;
        }
        let ranges = self.selected_ranges();
        let has = ranges.iter().all(|&(i, from, to)| {
            self.blocks[i].is_code()
                || slice(&self.blocks[i].runs, from, to)
                    .iter()
                    .all(|r| (!code && r.marks.code) || get(&r.marks))
        });
        self.record_step();
        for (i, from, to) in ranges {
            if self.blocks[i].is_code() {
                continue;
            }
            let mut runs = slice(&self.blocks[i].runs, from, to);
            for r in &mut runs {
                if code || !r.marks.code {
                    set(&mut r.marks, !has);
                }
            }
            let (sel, marked) = (self.sel, self.marked.clone());
            self.replace(i, from, to, runs);
            // The text is the same, so nothing moves.
            (self.sel, self.marked) = (sel, marked);
        }
        self.grouping = false;
    }

    /// The selected part of each block: block, from, to.
    pub(crate) fn selected_ranges(&self) -> Vec<(usize, usize, usize)> {
        let (a, b) = (self.sel.start(), self.sel.end());
        (a.block..=b.block)
            .map(|i| {
                let from = if i == a.block { a.offset } else { 0 };
                let to = if i == b.block {
                    b.offset
                } else {
                    self.blocks[i].len()
                };
                (i, from, to)
            })
            .collect()
    }

    /// The format bar's Mention: an `@`, with a space before it when it would touch a word.
    pub fn mention(&mut self) {
        if self.sel.hold != Hold::Text {
            return self.type_held("@", Marks::default());
        }
        let start = self.sel.start();
        let text = self.blocks[start.block].text();
        let at = if text[..start.offset]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
        {
            " @"
        } else {
            "@"
        };
        let kept = (!self.sel.is_empty())
            .then(|| text[start.offset..].chars().next())
            .flatten()
            .map(|c| self.marks_at(Pos::new(start.block, start.offset + c.len_utf8())));
        self.record_step();
        self.delete_selected();
        let to = self.sel.head;
        let marks = kept
            .or_else(|| self.pending.take())
            .unwrap_or_else(|| self.marks_at(to));
        self.replace(to.block, to.offset, to.offset, run(at, marks));
        self.caret(Pos::new(to.block, to.offset + at.len()));
        self.finish();
    }

    /// The line under the text: a new empty paragraph at the end, unless one is there already,
    /// and the caret in it.
    pub fn append_line(&mut self) {
        let last = self.blocks.last().expect("a block");
        if !(last.kind == Kind::Paragraph && last.path.is_empty() && last.is_empty()) {
            self.record_step();
            self.blocks
                .push(Rc::new(Block::new(Vec::new(), Kind::Paragraph)));
            self.grouping = false;
        }
        let end = self.blocks.len() - 1;
        self.select(Pos::new(end, 0), Pos::new(end, self.blocks[end].len()));
    }

    pub fn select_all(&mut self) {
        let start = self.first_text(0);
        let mut last = self.blocks.len() - 1;
        while last > 0 && self.blocks[last].kind == Kind::Rule {
            last -= 1;
        }
        self.select(start, Pos::new(last, self.blocks[last].len()));
        self.all_selected = true;
    }

    /// One character (or word) before or after `at`, crossing into other blocks.
    pub fn step(&self, at: Pos, forward: bool, word: bool) -> Pos {
        let at = self.clamp(at);
        let text = self.blocks[at.block].text();
        if forward && at.offset < text.len() {
            let offset = if word {
                let rest = &text[at.offset..];
                let start = rest.find(char::is_alphanumeric).unwrap_or(rest.len());
                let len = rest[start..]
                    .find(|c: char| !c.is_alphanumeric())
                    .unwrap_or(rest.len() - start);
                at.offset + start + len
            } else {
                next(&text, at.offset)
            };
            return Pos::new(at.block, offset);
        }
        if !forward && at.offset > 0 {
            let offset = if word {
                let head = text[..at.offset].trim_end_matches(|c: char| !c.is_alphanumeric());
                head.trim_end_matches(char::is_alphanumeric).len()
            } else {
                previous(&text, at.offset)
            };
            return Pos::new(at.block, offset);
        }
        let holds_text = |i: &usize| self.blocks[*i].kind != Kind::Rule;
        if forward {
            (at.block + 1..self.blocks.len())
                .find(holds_text)
                .map_or(at, |i| Pos::new(i, 0))
        } else {
            (0..at.block)
                .rev()
                .find(holds_text)
                .map_or(at, |i| Pos::new(i, self.blocks[i].len()))
        }
    }
}
