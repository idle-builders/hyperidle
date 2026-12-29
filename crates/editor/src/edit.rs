//! What the keys and buttons do, as the old editor does it.

use std::rc::Rc;

use crate::commands::{Chord, Cmd};
use crate::history;
use crate::parse::merge;
use crate::paste::{fix_tables, near, places, replace_with, to_pos};
use crate::structure::node_at;
use crate::transform::{Resolved, Slice};
use crate::tree::{Node, Ty, size};
use crate::{Align, Block, Editor, Frame, Hold, Kind, ListKind, Marks, Pos, Run, Selection};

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

/// How far the Mac's word goes from the start of `chars`: past any space, then one word or one
/// run of other signs. An apostrophe stays in a word, a point or comma in a number. Reversed
/// `chars` give the word before.
fn word(chars: impl Iterator<Item = char>) -> usize {
    let mut chars = chars.peekable();
    let mut len = 0;
    while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
        len += c.len_utf8();
    }
    let letter = |c: char| c.is_alphanumeric() || c == '_';
    let Some(mut last) = chars.next() else {
        return len;
    };
    len += last.len_utf8();
    let words = letter(last);
    while let Some(c) = chars.next() {
        let joins = words
            && chars.peek().is_some_and(|&after| match c {
                '\'' | '\u{2019}' => last.is_alphabetic() && after.is_alphabetic(),
                '.' | ',' => last.is_numeric() && after.is_numeric(),
                _ => false,
            });
        if !joins && (c.is_whitespace() || letter(c) != words) {
            break;
        }
        len += c.len_utf8();
        last = c;
    }
    len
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

/// The white space an input rule sees: a line break is none.
fn spaced(c: char) -> bool {
    c != '\n' && c.is_whitespace()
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
        let at = history::text_start(&self.blocks, i) + from;
        self.steps.push([(at, to - from, added), (0, 0, 0)]);
        // A change to the text forgets marks chosen for what comes next.
        self.pending = None;
        self.splice(i, from, to, new);
    }

    /// Gives the words from `from` to `to` of block `i` other marks: nothing moves.
    fn restyle(&mut self, i: usize, from: usize, to: usize, runs: Vec<Run>) {
        let (sel, marked) = (self.sel, self.marked.clone());
        self.splice(i, from, to, runs);
        (self.sel, self.marked) = (sel, marked);
    }

    /// [`Editor::replace`] with no step for the history.
    fn splice(&mut self, i: usize, from: usize, to: usize, new: Vec<Run>) {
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

    pub(crate) fn insert(&mut self, i: usize, block: Block) {
        self.blocks.insert(i, Rc::new(block));
        self.remap(|p, _| {
            if p.block >= i {
                Pos::new(p.block + 1, p.offset)
            } else {
                p
            }
        });
    }

    pub(crate) fn remove(&mut self, i: usize) {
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

    pub(crate) fn caret(&mut self, at: Pos) {
        self.sel = Selection::caret(at);
        self.all_selected = false;
    }

    /// The old editor keeps a paragraph after anything else at the end, to type into.
    pub(crate) fn finish(&mut self) {
        self.autolink();
        let last = self.blocks.last().expect("a block");
        if last.kind != Kind::Paragraph || !last.path.is_empty() {
            self.blocks
                .push(Rc::new(Block::new(Vec::new(), Kind::Paragraph)));
        }
        self.seen = self.blocks.clone();
        let (a, h) = (self.sel.anchor.block, self.sel.head.block);
        if self.sel.hold == Hold::Cells
            && let (Some(a), Some(h)) = (self.blocks.get(a), self.blocks.get(h))
            && a.cell().is_some()
            && h.cell().is_some()
            && a.table() == h.table()
        {
            return;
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

    /// TipTap's `clearDocument`: a change over all the text that leaves no words also takes
    /// the caret's line out of its quote or list.
    pub(crate) fn clear_emptied(&mut self) {
        let Some((before, _)) = &self.unsettled else {
            return;
        };
        let (from, to) = (before.sel.start(), before.sel.end());
        let last = before.blocks.len() - 1;
        let all = !before.whole
            && from < to
            && from == Pos::new(0, 0)
            && to == Pos::new(last, before.blocks[last].len());
        let empty = |b: &Rc<Block>| b.kind != Kind::Rule && b.is_empty();
        // One plain line, or several, already stands in nothing.
        let plain = |b: &Rc<Block>| b.kind == Kind::Paragraph && b.path.is_empty();
        if !all || !self.blocks.iter().all(empty) || self.blocks.iter().all(plain) {
            return;
        }
        let (mut cmd, spots) = self.command();
        cmd.clear_nodes();
        cmd.sync();
        if !cmd.tr.steps.is_empty() {
            self.adopt(&cmd.tr, &spots, false, (cmd.anchor, cmd.head));
        }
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

    /// Whether the person has typed or deleted letters here: what the browser can undo.
    pub fn typed(&self) -> bool {
        self.browsed
    }

    /// Text from the keyboard or an input method, with the shortcuts it may complete.
    pub fn type_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.killing = false;
        self.browsed = true;
        if self.sel.hold == Hold::Cells {
            return self.type_cells(text);
        }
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
        // Words typed over a selection look like its first letter.
        let over = (!self.all_selected && !self.sel.is_empty())
            .then(|| self.sel.start())
            .map(|at| {
                // A paragraph break has no marks, even after a styled word.
                if at.offset == self.blocks[at.block].len() {
                    return Marks::default();
                }
                let offset = next(&self.blocks[at.block].text(), at.offset);
                self.marks_at(Pos::new(at.block, offset))
            });
        let empty_code = |b: &Rc<Block>| b.is_code() && b.is_empty();
        let end = self.sel.end();
        let from_code = self.sel.start().block != end.block
            && end.offset < self.blocks[end.block].len()
            && empty_code(&self.blocks[self.sel.start().block]);
        self.delete_selected();
        // Words typed over a selection from empty code into another block leave Chrome's caret
        // at the start of what is left of that one.
        let onward = from_code && empty_code(&self.blocks[self.sel.head.block]);
        // With a whole table selected the old editor types into its last cell.
        if let Some(tid) = table {
            let (_, to) = self.span(self.sel.head.block, tid);
            self.caret(Pos::new(to - 1, 0));
        }
        let at = self.sel.head;
        let kept = self.pending.take().or(over);
        let mut marks = kept.unwrap_or_else(|| self.marks_at(at));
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
        if onward && at.block + 1 < self.blocks.len() {
            self.caret(Pos::new(at.block + 1, 0));
        }
        self.finish();
    }

    /// Whether block `i` is the paragraph a list item begins with.
    fn opens_item(&self, i: usize) -> bool {
        let Some(&item @ Frame::Item { .. }) = self.blocks[i].path.last() else {
            return false;
        };
        i == 0 || !self.blocks[i - 1].path.contains(&item)
    }

    /// Whether a checklist's box stands right before block `i`.
    pub fn after_box(&self, i: usize) -> bool {
        let task = |f: &Frame| {
            matches!(
                f,
                Frame::List {
                    kind: ListKind::Task,
                    ..
                }
            )
        };
        i < self.blocks.len()
            && self.opens_item(i)
            && self.blocks[i].path.iter().rev().nth(1).is_some_and(task)
    }

    pub(crate) fn shortcut(&mut self, typed: &str) {
        let at = self.sel.head;
        let block = &self.blocks[at.block];
        if block.is_code() || self.marks_before(at).code {
            return;
        }
        let text = block.text();
        let before = &text[..at.offset];
        if !self.block_rule(before) && !typed.ends_with(' ') {
            self.mark_shortcut(at, before);
        }
    }

    /// TipTap's input rules that change a block. `typed` is the block's text up to the caret
    /// with the key that may complete one; Enter's newline is not in the document.
    fn block_rule(&mut self, typed: &str) -> bool {
        let at = self.sel.head;
        let Some(last) = typed.chars().next_back() else {
            return false;
        };
        let exact = &typed[..typed.len() - last.len_utf8()];
        // A line break is not the space the old rules skip.
        let start = last
            .is_whitespace()
            .then(|| exact.trim_start_matches(spaced));
        if let Some(start) = start {
            let node = |ty| crate::commands::new_list(ty);
            if (1..=6).contains(&exact.len()) && exact.bytes().all(|b| b == b'#') {
                let mut heading = Node::new(Ty::Heading);
                heading.level = exact.len() as u8;
                if self.input_rule(|c, from, to| c.type_rule(from, to, &heading)) {
                    return true;
                }
            }
            let wrapper = match start {
                "-" | "+" | "*" => Some(node(Ty::Bullet)),
                // TipTap’s task pattern also accepts a pipe and an opening parenthesis.
                "[]" | "[ ]" | "[x]" | "[|]" | "[(]" => {
                    let mut item = node(Ty::TaskItem);
                    item.checked = start == "[x]";
                    Some(item)
                }
                ">" => Some(node(Ty::Quote)),
                _ => exact
                    .strip_suffix('.')
                    .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|n| n.parse().ok())
                    .map(|n| {
                        let mut list = node(Ty::Ordered);
                        list.start = n;
                        list
                    }),
            };
            if let Some(wrapper) = wrapper
                && self.input_rule(|c, from, to| {
                    c.tr.delete(from, to);
                    c.wrap_rule(from, wrapper)
                })
            {
                return true;
            }
            if let Some(lang) = exact
                .strip_prefix("```")
                .or_else(|| exact.strip_prefix("~~~"))
                .filter(|l| l.bytes().all(|b| b.is_ascii_lowercase()))
            {
                let mut code = Node::new(Ty::Code);
                code.lang = lang.to_owned();
                if self.input_rule(|c, from, to| c.type_rule(from, to, &code)) {
                    return true;
                }
            }
        }
        let rule =
            matches!(typed, "---" | "—-") || start.is_some() && matches!(exact, "___" | "***");
        if !rule {
            return false;
        }
        self.record_step();
        self.replace(at.block, 0, at.offset, Vec::new());
        let i = at.block;
        let path = self.blocks[i].path.clone();
        if self.opens_item(i) {
            // Inside a list item, a rule sits after an empty paragraph.
            self.insert(i, Block::new(path.clone(), Kind::Paragraph));
            self.insert(i + 1, Block::new(path, Kind::Rule));
            self.caret(Pos::new(i + 2, 0));
        } else {
            self.insert(i, Block::new(path, Kind::Rule));
            self.caret(Pos::new(i + 1, 0));
        }
        true
    }

    /// Runs an input rule over the words from the start of the block to the caret, as a step
    /// of its own that Backspace takes back.
    fn input_rule(&mut self, rule: impl FnOnce(&mut Cmd, usize, usize) -> bool) -> bool {
        let offset = self.sel.head.offset;
        let (mut cmd, spots) = self.command();
        let to = cmd.head;
        if !rule(&mut cmd, to - offset, to) {
            return false;
        }
        self.record_step();
        let typed = self.snapshot();
        cmd.sync();
        self.adopt(&cmd.tr, &spots, false, (cmd.anchor, cmd.head));
        // The line the old editor adds at the end forgets the rule, and Backspace with it.
        let last = cmd.tr.doc.kids.last();
        if last.is_some_and(|n| n.ty == Ty::Paragraph) {
            self.revert = Some(typed);
        }
        true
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
                _ => lead.is_none_or(spaced),
            };
            if inner.is_empty() || inner.contains(&fence[..1]) || !free {
                continue;
            }
            self.record_step();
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
            // The old rule takes the closing sign away, then the opening one.
            let start = history::text_start(&self.blocks, at.block) + open;
            let flen = fence.len();
            self.steps.push([(start + flen + len, flen, 0), (0, 0, 0)]);
            self.steps.push([(start, flen, 0), (0, 0, 0)]);
            self.splice(at.block, open, at.offset, runs);
            self.caret(Pos::new(at.block, open + len));
            // Typing goes on without the mark.
            self.pending = Some(Marks::default());
            self.revert = Some(typed);
            return;
        }
    }

    /// TipTap's autolink, after every change: an address before a typed space or break becomes
    /// a link, as does the last word of the first line of a change over several lines (a split,
    /// a paste, a load).
    fn autolink(&mut self) {
        let old = std::mem::take(&mut self.seen);
        let new = &self.blocks;
        let (start, tail) = history::common(&old, new);
        let (was, is) = (&old[start..old.len() - tail], &new[start..new.len() - tail]);
        let at = match (was, is) {
            // A change of kind or place, with the words as they were.
            _ if was.len() == is.len() && was.iter().zip(is).all(|(a, b)| a.runs == b.runs) => None,
            ([a], [b]) => {
                let (a, b) = (a.text(), b.text());
                let same = |(x, y): &(char, char)| x == y;
                let head: usize = a
                    .chars()
                    .zip(b.chars())
                    .take_while(same)
                    .map(|c| c.0.len_utf8())
                    .sum();
                let rest: usize = a[head..]
                    .chars()
                    .rev()
                    .zip(b[head..].chars().rev())
                    .take_while(same)
                    .map(|c| c.0.len_utf8())
                    .sum();
                let end = b.len() - rest;
                b[head..end]
                    .ends_with(char::is_whitespace)
                    .then_some((start, end))
            }
            // A lone line with nothing before or after it is no change over several.
            ([], [only])
                if start == 0
                    && new.len() == 1
                    && only.kind == Kind::Paragraph
                    && only.path.is_empty() =>
            {
                None
            }
            ([], [_, ..]) | (_, [_, _, ..]) => {
                let first = if was.is_empty() && start > 0 {
                    start - 1
                } else {
                    start
                };
                (first..new.len())
                    .find(|&i| new[i].kind != Kind::Rule)
                    .map(|i| (i, new[i].len()))
            }
            _ => None,
        };
        if let Some((i, end)) = at {
            self.link_word(i, end);
        }
    }

    /// Links the last word of block `i` before `end`, when it is one address, bare or in
    /// brackets.
    fn link_word(&mut self, i: usize, end: usize) {
        let block = &self.blocks[i];
        let text = block.text();
        let head = text[..end].trim_end();
        let start = head
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = &head[start..];
        if block.is_code() || !word.contains(['.', ':']) {
            return;
        }
        let found = crate::links::find(word);
        let [(from, to, href)] = found.as_slice() else {
            return;
        };
        let around = (&word[..*from], &word[*to..]);
        if !matches!(around, ("", "") | ("(", ")") | ("[", "]"))
            || !crate::links::auto(&word[*from..*to])
        {
            return;
        }
        let (from, to) = (start + from, start + to);
        let mut runs = slice(&block.runs, from, to);
        if runs.iter().any(|r| r.marks.link.is_some() || r.marks.code) {
            return;
        }
        for r in &mut runs {
            r.marks.link = Some((href.clone(), String::new()));
        }
        self.restyle(i, from, to, runs);
    }

    /// Whether the selection runs from one table cell out of it: a cell selection, which only
    /// empties cells.
    fn over_cells(&self) -> bool {
        let (a, b) = (self.sel.start().block, self.sel.end().block);
        self.blocks[a].cell() != self.blocks[b].cell()
    }

    /// The old editor's marks for what is typed after a split: those where it was split.
    fn marks_kept(&self) -> Option<Marks> {
        let at = self.sel.start();
        self.pending
            .clone()
            .or_else(|| (at.offset > 0).then(|| self.marks_at(at)))
    }

    /// Takes the command's change into the document, joined to the last step to undo when typed
    /// at once. A picked node is picked as the old editor shows it.
    fn commit(&mut self, mut cmd: Cmd, spots: &[(usize, usize)]) {
        cmd.sync();
        if !cmd.tr.steps.is_empty() {
            self.record();
            self.adopt(&cmd.tr, spots, false, (cmd.anchor, cmd.head));
        }
        let after = places(&cmd.tr.doc, true);
        let Some(pos) = cmd.node else {
            if cmd.tr.steps.is_empty() {
                self.select(to_pos(&after, cmd.anchor), to_pos(&after, cmd.head));
            }
            return;
        };
        let Some(node) = node_at(&cmd.tr.doc, pos) else {
            return;
        };
        let i = after
            .partition_point(|s| s.0 < pos)
            .min(self.blocks.len() - 1);
        match self.blocks[i].table() {
            // A picked table is all of its text selected.
            Some(table) if node.ty == Ty::Table => {
                let (from, to) = self.span(i, table);
                let end = Pos::new(to - 1, self.blocks[to - 1].len());
                self.select(Pos::new(from, 0), end);
            }
            _ => {
                let depth = Resolved::new(&cmd.tr.doc, pos).depth();
                self.hold(Pos::new(i, 0), Hold::Node(depth));
            }
        }
    }

    pub fn enter(&mut self) {
        if self.all_selected {
            return;
        }
        self.killing = false;
        if self.sel.hold == Hold::Cells {
            return self.enter_cells(true);
        }
        if self.sel.hold != Hold::Text {
            return self.open_line();
        }
        let at = self.sel.head;
        let block = &self.blocks[at.block];
        if self.sel.is_empty() && !block.is_code() && !self.marks_before(at).code {
            let typed = format!("{}\n", &block.text()[..at.offset]);
            if self.block_rule(&typed) {
                return;
            }
        }
        self.record();
        if self.over_cells() {
            self.delete_selected();
        }
        let marks = self.marks_kept();
        let (mut cmd, spots) = self.command();
        cmd.enter();
        self.commit(cmd, &spots);
        self.pending = marks;
        self.clear_emptied();
        self.finish();
    }

    /// Shift+Enter: exits a code block, or inserts a hard line break.
    pub fn line_break(&mut self) {
        if self.sel.hold == Hold::Cells {
            return self.enter_cells(false);
        }
        if self.sel.hold != Hold::Text {
            return self.break_held();
        }
        self.record();
        let at = self.sel.head;
        // In code the old editor leaves it, words selected and all, for a new line after it.
        if self.blocks[at.block].is_code() && self.sel.anchor.block == at.block {
            let path = self.blocks[at.block].path.clone();
            self.insert(at.block + 1, Block::new(path, Kind::Paragraph));
            self.caret(Pos::new(at.block + 1, 0));
            self.finish();
            return;
        }
        self.delete_selected();
        let at = self.sel.head;
        // The break itself takes no marks, as the old editor's; what is typed next keeps them.
        let kept = self.marks_kept().map(|marks| Marks {
            link: None,
            ..marks
        });
        self.replace(at.block, at.offset, at.offset, run("\n", Marks::default()));
        self.caret(Pos::new(at.block, at.offset + 1));
        self.pending = kept;
        self.finish();
    }

    pub fn backspace(&mut self) {
        self.backspace_with(Chord::Plain);
    }

    pub fn backspace_with(&mut self, chord: Chord) {
        if let Some(typed) = self.revert.take() {
            return self.restore(typed);
        }
        match self.sel.hold {
            Hold::Text => {}
            Hold::Node(_) => return self.delete_held(),
            Hold::Gap { .. } => return self.pick_beside(false),
            Hold::Cells => return self.delete_cells(chord),
        }
        let Pos { block: i, offset } = self.sel.head;
        if self.all_selected || !self.sel.is_empty() && self.over_cells() {
            self.record();
            if !self.remove_whole_table() {
                self.delete_selected();
            }
        } else if self.sel.is_empty() && offset > 0 {
            // Inside the text the browser takes the character.
            self.browsed = true;
            self.record();
            let from = previous(&self.blocks[i].text(), offset);
            self.replace(i, from, offset, Vec::new());
        } else {
            let (mut cmd, spots) = self.command();
            cmd.backspace(chord);
            self.commit(cmd, &spots);
        }
        self.clear_emptied();
        self.finish();
    }

    /// The Delete key.
    pub fn delete(&mut self) {
        self.delete_with(Chord::Plain);
    }

    pub fn delete_with(&mut self, chord: Chord) {
        match self.sel.hold {
            Hold::Text => {}
            Hold::Node(_) => return self.delete_held(),
            Hold::Gap { .. } => return self.pick_beside(true),
            Hold::Cells => return self.delete_cells(chord),
        }
        let Pos { block: i, offset } = self.sel.head;
        if self.all_selected || !self.sel.is_empty() && self.over_cells() {
            self.record();
            if !self.remove_whole_table() {
                self.delete_selected();
            }
        } else if self.sel.is_empty() && offset < self.blocks[i].len() {
            self.browsed = true;
            self.record();
            let to = next(&self.blocks[i].text(), offset);
            self.replace(i, offset, to, Vec::new());
        } else {
            let (mut cmd, spots) = self.command();
            cmd.delete(chord);
            self.commit(cmd, &spots);
        }
        self.clear_emptied();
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

    /// Removes the selected text, whatever blocks it covers. False when nothing is selected.
    pub(crate) fn delete_selected(&mut self) -> bool {
        if self.all_selected {
            let all = history::length(&self.blocks);
            self.steps.push([(0, all, 2), (0, 0, 0)]);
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
        // A partial text selection ending in a table joins the two ends. The table
        // plugin then fills the missing cells. A whole table keeps its original grid.
        let into_table = self.blocks[b.block].table().is_some() && self.whole_table().is_none();
        if into_table
            || self.blocks[a.block..=b.block]
                .iter()
                .all(|x| x.table().is_none())
        {
            let (mut cmd, spots) = self.command();
            // What typing and the buttons do; the keys also take what is left empty.
            let (from, to) = (cmd.anchor.min(cmd.head), cmd.anchor.max(cmd.head));
            cmd.tr.replace(from, to, &Slice::default());
            let mut at = near(&cmd.tr.doc, cmd.tr.map(from, false), false);
            if into_table {
                let mut padded = Vec::new();
                fix_tables(&mut cmd.tr.doc, 0, &mut padded);
                for (pos, n) in padded {
                    if at >= pos {
                        at += n;
                    }
                    cmd.tr.note_insert(pos, n);
                }
            }
            self.adopt(&cmd.tr, &spots, false, (at, at));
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

    /// prosemirror-tables' Up and Down out of a cell: to the start of the cell under or over it,
    /// or to the text after or before the table. `None` when there is no such text.
    pub fn cell_step(&self, i: usize, down: bool) -> Option<Pos> {
        let table = self.blocks[i].table()?;
        let (from, to) = self.span(i, table);
        let rows = self.grid(i)?;
        let (r, c) = self.cell_spot(&rows, i)?;
        let next = if down { Some(r + 1) } else { r.checked_sub(1) };
        if let Some(&j) = next.and_then(|r| rows.get(r)?.get(c)) {
            return Some(Pos::new(j, 0));
        }
        let j = if down { to } else { from.checked_sub(1)? };
        let block = self.blocks.get(j).filter(|b| b.kind != Kind::Rule)?;
        Some(Pos::new(j, if down { 0 } else { block.len() }))
    }

    /// Tab and Shift+Tab: the next or previous cell, or an item one level in or out. False
    /// when there is nothing to do, and the key moves the focus on.
    pub fn tab(&mut self, back: bool) -> bool {
        // From picked cells it goes on from the later of the two.
        let picked = self.sel.hold == Hold::Cells;
        let i = if picked {
            self.sel.anchor.block.max(self.sel.head.block)
        } else {
            self.sel.head.block
        };
        // A table held whole, or the room beside one, is not in it.
        let outside = match self.sel.hold {
            Hold::Gap { depth, .. } | Hold::Node(depth) => !self.blocks[i]
                .path
                .iter()
                .take(depth)
                .any(|f| matches!(f, Frame::Table(_))),
            Hold::Text | Hold::Cells => false,
        };
        // With no previous cell, Shift+Tab still reaches the enclosing list.
        if !outside && self.blocks[i].table().is_some() && self.next_cell(i, back) {
            return true;
        }
        if picked {
            return true;
        }
        let (mut cmd, spots) = self.command();
        cmd.tab(back);
        cmd.sync();
        if cmd.tr.steps.is_empty() {
            return false;
        }
        self.record();
        self.adopt(&cmd.tr, &spots, false, (cmd.anchor, cmd.head));
        true
    }

    fn next_cell(&mut self, i: usize, back: bool) -> bool {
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
        self.record();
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
        let Some(&(first, item)) = boxes.get(n) else {
            return;
        };
        let depth = self.blocks[first].path.iter().position(|f| *f == item);
        let depth = depth.expect("in the item") + 1;
        let (mut cmd, spots) = self.command();
        let at = Resolved::new(&cmd.tr.doc, spots[first].0).before(depth);
        let Some(mut like) = node_at(&cmd.tr.doc, at) else {
            return;
        };
        like.checked = !like.checked;
        cmd.tr.set_markup(at, &like);
        self.record();
        let sel = self.sel;
        self.adopt(&cmd.tr, &spots, false, (cmd.anchor, cmd.head));
        self.sel = sel;
    }

    /// ⇧⌘B: Quote, and where no quote can be made or left, TipTap's Bold on the same keys.
    pub fn quote_key(&mut self) {
        let (mut cmd, _) = self.command();
        cmd.format(Format::Quote);
        let quotes = !cmd.tr.steps.is_empty();
        self.format(if quotes { Format::Quote } else { Format::Bold });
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
        if held == Hold::Cells {
            return self.format_cells(format);
        }
        if let Hold::Gap { .. } = held {
            match format {
                Format::Table => self.open_line(),
                // No line is there for these to change.
                Format::Quote | Format::Paragraph | Format::Heading(_) | Format::Code => return,
                _ => {}
            }
        }
        self.record();
        let (sel, i) = (self.sel, self.sel.head.block);
        let block = self.blocks[i].clone();
        self.apply(format);
        let Hold::Node(depth) = held else {
            return;
        };
        if depth != block.path.len() {
            return;
        }
        if block.kind == Kind::Rule && self.blocks[i].kind == Kind::Rule {
            // A rule stays picked inside what now holds it.
            self.sel = sel;
            self.sel.hold = Hold::Node(self.blocks[i].path.len());
        } else if self.blocks[i] != block {
            self.sel = Selection::caret(Pos::new(i, 0));
        } else {
            self.sel = sel;
        }
    }

    /// Over picked cells the table button empties them, lists and quotes reach the head's line
    /// alone, and headings and code do nothing.
    fn format_cells(&mut self, format: Format) {
        match format {
            Format::Table => self.table_over_cells(),
            Format::Paragraph | Format::Heading(_) | Format::Code => {}
            _ => {
                let sel = self.sel;
                self.record();
                self.sel = Selection::caret(sel.head);
                self.apply(format);
                if self.blocks.get(sel.anchor.block).is_some() {
                    self.pick_cells(sel.anchor.block, sel.head.block);
                }
            }
        }
    }

    /// A row of the `/` menu: what was typed goes from the start of the block to the caret,
    /// then the button's work, each a change of its own.
    pub fn take_block(&mut self, format: Format) {
        let at = self.sel.head;
        self.record();
        self.replace(at.block, 0, at.offset, Vec::new());
        self.caret(Pos::new(at.block, 0));
        self.finish();
        self.format(format);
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
        if format == Format::Table {
            self.insert_table();
        } else {
            let whole = self.all_selected;
            let (mut cmd, spots) = self.command();
            cmd.format(format);
            cmd.sync();
            if !cmd.tr.steps.is_empty() {
                self.adopt(&cmd.tr, &spots, whole, (cmd.anchor, cmd.head));
                self.pending = None;
                self.all_selected = whole;
            }
        }
        self.clear_emptied();
        self.finish();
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
        self.record();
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
            self.restyled();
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
                self.restyle(i, from, to, runs);
            }
        }
        self.finish();
    }

    /// TipTap's `insertTable`: three by three with a header row in place of the selection, the
    /// caret in the first cell.
    fn insert_table(&mut self) {
        let whole = self.all_selected;
        let (mut cmd, spots) = self.command();
        let (from, to) = (cmd.anchor.min(cmd.head), cmd.anchor.max(cmd.head));
        let table = new_table();
        replace_with(&mut cmd.tr, from, to, table);
        // The old editor's tables plugin then fills the rows left short; its history does not
        // count that as part of where the change stands.
        fix_tables(&mut cmd.tr.doc, 0, &mut Vec::new());
        let at = near(&cmd.tr.doc, (from + 1).min(size(&cmd.tr.doc.kids)), false);
        self.adopt(&cmd.tr, &spots, whole, (at, at));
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
            // Turning a mark off inside marked text is a change of its own to the old editor,
            // though nothing shows: undo takes it first.
            if !on && self.inside(self.sel.head, get) {
                self.record();
                self.restyled();
                self.hidden = true;
            }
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
        self.record();
        self.restyled();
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
            self.restyle(i, from, to, runs);
        }
    }

    /// Whether `at` is within one piece of text that has the mark, not at its edge or a break's.
    fn inside(&self, at: Pos, has: impl Fn(&Marks) -> bool) -> bool {
        let mut start = 0;
        self.blocks[at.block].runs.iter().any(|r| {
            let from = at.offset.wrapping_sub(start);
            start += r.text.len();
            from > 0
                && from < r.text.len()
                && has(&r.marks)
                && !r.text[..from].ends_with('\n')
                && !r.text[from..].starts_with('\n')
        })
    }

    /// The selected part of each block: block, from, to.
    pub(crate) fn selected_ranges(&self) -> Vec<(usize, usize, usize)> {
        if let Some(cells) = self.picked_cells() {
            let ids: Vec<u32> = (cells.iter().flatten())
                .filter_map(|&i| self.blocks[i].cell())
                .collect();
            return (0..self.blocks.len())
                .filter(|&i| self.blocks[i].cell().is_some_and(|c| ids.contains(&c)))
                .map(|i| (i, 0, self.blocks[i].len()))
                .collect();
        }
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
        if self.sel.hold == Hold::Cells {
            return self.mention_cells();
        }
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
        self.record();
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
            self.record();
            self.blocks
                .push(Rc::new(Block::new(Vec::new(), Kind::Paragraph)));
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
    pub fn step(&self, at: Pos, forward: bool, by_word: bool) -> Pos {
        let at = self.clamp(at);
        let text = self.blocks[at.block].text();
        if forward && at.offset < text.len() {
            let offset = if by_word {
                at.offset + word(text[at.offset..].chars())
            } else {
                next(&text, at.offset)
            };
            return Pos::new(at.block, offset);
        }
        if !forward && at.offset > 0 {
            let offset = if by_word {
                at.offset - word(text[..at.offset].chars().rev())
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

/// TipTap's new table: three by three, with a header row.
pub(crate) fn new_table() -> Node {
    let row = |ty| {
        let cell = Node::of(ty, vec![Node::new(Ty::Paragraph)]);
        Node::of(Ty::Row, vec![cell.clone(), cell.clone(), cell])
    };
    Node::of(
        Ty::Table,
        vec![row(Ty::Header), row(Ty::Cell), row(Ty::Cell)],
    )
}
