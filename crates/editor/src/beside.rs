//! A whole piece picked (a rule, a line picked with ⌘) and the caret where no line of text is,
//! before or after rules and tables: ProseMirror's `NodeSelection` and `GapCursor`, on the flat
//! list of blocks. A table picked whole is the text selection of all its cells.

use crate::edit::{next, previous, run};
use crate::paste::places;
use crate::transform::{Resolved, Slice, Tr};
use crate::tree::{Node, Ty};
use crate::{Block, Editor, Frame, Hold, Kind, Marks, Pos, Selection};

/// A place between two blocks: before or after block `block`, `depth` containers deep.
#[derive(Clone, Copy)]
struct Gap {
    block: usize,
    after: bool,
    depth: usize,
}

/// What prosemirror-tables does with an arrow at the edge of a cell, if anything.
enum Out {
    /// It moves the caret on in the text.
    Stays,
    Rule(usize),
    Cell(usize),
}

/// Whether the node that holds block `block` and everything deeper than `from` closes off the
/// text: a rule, or a table or cell somewhere between.
fn shut(block: &Block, from: usize) -> bool {
    block.kind == Kind::Rule
        || block.path[from..]
            .iter()
            .any(|f| matches!(f, Frame::Table(_) | Frame::Cell { .. }))
}

impl Editor {
    /// How many containers blocks `a` and `b` share.
    pub(crate) fn shared(&self, a: usize, b: usize) -> usize {
        let pairs = self.blocks[a].path.iter().zip(&self.blocks[b].path);
        pairs.take_while(|(x, y)| x.id() == y.id()).count()
    }

    fn from_cell(&self, i: usize, forward: bool, vertical: bool) -> Option<Out> {
        let block = &self.blocks[i];
        let table = block.table()?;
        let next = |j: usize| {
            if forward {
                Some(j + 1).filter(|&n| n < self.blocks.len())
            } else {
                j.checked_sub(1)
            }
        };
        let beyond = if vertical {
            let row = |b: &Block| {
                b.path
                    .iter()
                    .find(|f| matches!(f, Frame::Row(_)))
                    .map(Frame::id)
            };
            let (from, to) = self.span(i, table);
            let edge = if forward { to - 1 } else { from };
            if row(block) != row(&self.blocks[edge]) {
                // Up and Down start at the first letter of the same column.
                let (start, end) = self.span(i, row(block)?);
                let cells = |start, end| {
                    (start..end).filter(move |&j: &usize| {
                        j == start || self.blocks[j].cell() != self.blocks[j - 1].cell()
                    })
                };
                let column = cells(start, i + 1).count() - 1;
                let other = if forward { end } else { start.checked_sub(1)? };
                let (start, end) = self.span(other, row(&self.blocks[other])?);
                let cell = cells(start, end).nth(column)?;
                return Some(Out::Cell(cell));
            }
            next(edge)
        } else {
            let (from, to) = self.span(i, block.cell()?);
            if i != if forward { to - 1 } else { from } {
                return None;
            }
            next(i)
        };
        beyond.map(|n| match self.blocks[n].kind {
            Kind::Rule => Out::Rule(n),
            _ => Out::Stays,
        })
    }

    /// The places between block `i - 1` and block `i`, from the first to the last.
    fn slot(&self, i: usize) -> Vec<Gap> {
        let before = |block: usize, depth| Gap {
            block,
            after: false,
            depth,
        };
        let after = |block: usize, depth| Gap {
            block,
            after: true,
            depth,
        };
        if i == 0 {
            return (0..=self.blocks[0].path.len())
                .map(|d| before(0, d))
                .collect();
        }
        if i == self.blocks.len() {
            return (0..=self.blocks[i - 1].path.len())
                .rev()
                .map(|d| after(i - 1, d))
                .collect();
        }
        let shared = self.shared(i - 1, i);
        let out = (shared + 1..=self.blocks[i - 1].path.len()).rev();
        let into = shared + 1..=self.blocks[i].path.len();
        out.map(|d| after(i - 1, d))
            .chain([before(i, shared)])
            .chain(into.map(|d| before(i, d)))
            .collect()
    }

    /// Whether the caret can stand there (prosemirror-gapcursor's `valid`).
    fn stands(&self, gap: Gap) -> bool {
        let Gap {
            block,
            after,
            depth,
        } = gap;
        let parent = &self.blocks[block].path[..depth];
        if matches!(
            parent.last(),
            Some(Frame::List { .. } | Frame::Table(_) | Frame::Row(_))
        ) {
            return false;
        }
        // The block on each side of the gap, if the text has one.
        let next = block + usize::from(after);
        let sides = [
            next.checked_sub(1),
            (next < self.blocks.len()).then_some(next),
        ];
        sides.into_iter().all(|side| {
            let Some(side) = side else { return true };
            let path = &self.blocks[side].path;
            let inside = parent
                .iter()
                .zip(path)
                .take_while(|(a, b)| a.id() == b.id())
                .count();
            // At the edge of a table or a cell, or beside something closed.
            parent[inside..]
                .iter()
                .any(|f| matches!(f, Frame::Table(_) | Frame::Cell { .. }))
                || shut(&self.blocks[side], inside)
        })
    }

    pub(crate) fn hold(&mut self, at: Pos, hold: Hold) {
        self.set_selection(Selection {
            anchor: at,
            head: at,
            hold,
        });
    }

    fn hold_gap(&mut self, gap: Gap) {
        let hold = Hold::Gap {
            depth: gap.depth,
            after: gap.after,
        };
        self.hold(Pos::new(gap.block, 0), hold);
    }

    /// Picks block `i` whole.
    fn hold_block(&mut self, i: usize) {
        let depth = self.blocks[i].path.len();
        self.hold(Pos::new(i, 0), Hold::Node(depth));
    }

    /// A click on a rule, or with ⌘ on any line: it is picked whole, and picked again, what it is
    /// in.
    pub fn pick(&mut self, i: usize) {
        let i = i.min(self.blocks.len() - 1);
        let sel = self.sel;
        if let Hold::Node(depth) = sel.hold
            && depth > 0
        {
            let (from, to) = self.node_span(sel.head.block, depth);
            if (from..to).contains(&i) {
                // A list holds only items: the one above is picked.
                let above = depth - 1;
                let (first, end) = self.node_span(from, above);
                // A picked cell is the table's own selection of its text.
                if let Some(Frame::Cell { .. }) = self.blocks[first].path.get(above) {
                    let to = Pos::new(end - 1, self.blocks[end - 1].len());
                    return self.select(Pos::new(first, 0), to);
                }
                return self.hold(Pos::new(first, 0), Hold::Node(above));
            }
        }
        self.hold_block(i);
    }

    /// A picked rule dragged to before or after the text of `block`, as ProseMirror drops a
    /// node: out of whatever takes no rule there, and picked where it lands.
    pub fn move_rule(&mut self, block: usize, after: bool) {
        if !matches!(self.sel.hold, Hold::Node(_))
            || self.blocks[self.sel.head.block].kind != Kind::Rule
        {
            return;
        }
        let (doc, from, to) = self.selected();
        let spots = places(&doc, true);
        let Some(spot) = spots.get(block) else { return };
        let at = Resolved::new(&doc, spot.0);
        let mut depth = at.depth();
        if depth == 0 {
            return;
        }
        let pos = loop {
            let pos = if after {
                at.after(depth)
            } else {
                at.before(depth)
            };
            let place = Resolved::new(&doc, pos);
            if depth == 1
                || place
                    .parent()
                    .ty
                    .takes(place.index(place.depth()), Ty::Rule)
            {
                break pos;
            }
            depth -= 1;
        };
        if (from..=to).contains(&pos) {
            return;
        }
        let mut tr = Tr::new(doc);
        tr.replace_range(from, to, &Slice::default());
        let pos = tr.map(pos, false);
        tr.replace(pos, pos, &Slice::new(vec![Node::new(Ty::Rule)], 0, 0));
        let landed = places(&tr.doc, true).partition_point(|s| s.0 < pos);
        self.take_tree(tr, (pos, pos));
        self.hold_block(landed.min(self.blocks.len() - 1));
    }

    /// The blocks of the piece at `depth` that block `i` is in.
    pub(crate) fn node_span(&self, i: usize, depth: usize) -> (usize, usize) {
        match self.blocks[i].path.get(depth) {
            Some(frame) => self.span(i, frame.id()),
            None => (i, i + 1),
        }
    }

    /// A click just outside the rule or table that starts at block `i`: the caret before it, or
    /// below a table after it, where one can stand.
    pub fn press_beside(&mut self, i: usize, below: bool) -> bool {
        let block = &self.blocks[i];
        let after = below && block.kind != Kind::Rule;
        let (at, depth) = match block.path.iter().position(|f| matches!(f, Frame::Table(_))) {
            Some(depth) if block.kind != Kind::Rule => {
                let (from, to) = self.node_span(i, depth);
                (if after { to } else { from }, depth)
            }
            _ => (i, block.path.len()),
        };
        let found = self
            .slot(at)
            .into_iter()
            .find(|g| g.depth == depth && self.stands(*g));
        if let Some(gap) = found {
            self.hold_gap(gap);
        }
        found.is_some()
    }

    /// Where ← or → goes from a picked piece, from the gap, or from the end of a text towards a
    /// rule or table. False where the text's own movement does it.
    pub fn arrow(&mut self, forward: bool) -> bool {
        let head = self.sel.head;
        let edge = if forward {
            self.blocks[head.block].len()
        } else {
            0
        };
        let inside = self.sel.hold == Hold::Text && (!self.sel.is_empty() || head.offset != edge);
        !inside && self.leave(forward, false)
    }

    /// As [`Editor::arrow`], from a caret that is leaving its block: for ↑ and ↓ from the first or
    /// last line (`vertical`), at any letter.
    pub fn leave(&mut self, forward: bool, vertical: bool) -> bool {
        let sel = self.sel;
        let i = sel.head.block;
        // The place between two blocks the search starts in, and how far along it.
        let (at, from) = match sel.hold {
            Hold::Text => {
                if !sel.is_empty() {
                    return false;
                }
                // prosemirror-tables goes first: from a cell it looks for the next place in the
                // text's order, or above and below the table.
                match self.from_cell(i, forward, vertical) {
                    Some(Out::Stays) => return false,
                    Some(Out::Cell(cell)) => {
                        let at = Pos::new(cell, 0);
                        self.select(at, at);
                        return true;
                    }
                    Some(Out::Rule(rule)) => {
                        self.hold_block(rule);
                        return true;
                    }
                    None => {}
                }
                (i + usize::from(forward), None)
            }
            Hold::Cells => return false,
            Hold::Node(depth) => {
                let (from, to) = self.node_span(i, depth);
                (if forward { to } else { from }, None)
            }
            Hold::Gap { depth, after } => (i + usize::from(after), Some((depth, after))),
        };
        let mut slot = self.slot(at);
        if !forward {
            slot.reverse();
        }
        // A picked piece has the places beside it, not those inside what it was in.
        let outer = match sel.hold {
            Hold::Node(depth) => depth,
            _ => usize::MAX,
        };
        let start = match from {
            Some((depth, after)) => slot
                .iter()
                .position(|g| {
                    g.depth == depth && (g.after == after || g.block + usize::from(g.after) == at)
                })
                .map_or(slot.len(), |p| p + 1),
            None => 0,
        };
        let found = slot[start..]
            .iter()
            .copied()
            .find(|&g| g.depth <= outer && self.stands(g));
        if let Some(gap) = found {
            self.hold_gap(gap);
            return true;
        }
        let next = if forward {
            (at < self.blocks.len()).then_some(at)
        } else {
            at.checked_sub(1)
        };
        let Some(next) = next else {
            // Past the end of the document a picked line of words gets its caret back.
            let edge = if forward { at.checked_sub(1) } else { Some(0) };
            if let (Hold::Node(_), Some(edge)) = (sel.hold, edge)
                && self.blocks[edge].kind != Kind::Rule
            {
                let end = if forward { self.blocks[edge].len() } else { 0 };
                self.select(Pos::new(edge, end), Pos::new(edge, end));
                return true;
            }
            return sel.hold != Hold::Text;
        };
        if self.blocks[next].kind == Kind::Rule {
            self.hold_block(next);
            return true;
        }
        if sel.hold == Hold::Text {
            return false;
        }
        let at = Pos::new(next, if forward { 0 } else { self.blocks[next].len() });
        self.select(at, at);
        true
    }
}

impl Editor {
    /// Backspace (or Delete) where no line is: the piece before (or after) is picked.
    pub(crate) fn pick_beside(&mut self, forward: bool) {
        let Hold::Gap { depth, after } = self.sel.hold else {
            return;
        };
        let at = self.sel.head.block + usize::from(after);
        let next = if forward { Some(at) } else { at.checked_sub(1) };
        let Some(next) = next.filter(|&n| n < self.blocks.len()) else {
            return;
        };
        // Only a piece in the same container as the gap.
        let parent = &self.blocks[self.sel.head.block].path[..depth];
        let inside =
            |p: &[Frame]| p.len() >= depth && parent.iter().zip(p).all(|(a, b)| a.id() == b.id());
        if !inside(&self.blocks[next].path) {
            return;
        }
        let (from, to) = self.node_span(next, depth);
        if matches!(self.blocks[next].path.get(depth), Some(Frame::Table(_))) {
            let end = Pos::new(to - 1, self.blocks[to - 1].len());
            self.select(Pos::new(from, 0), end);
        } else {
            self.hold(Pos::new(from, 0), Hold::Node(depth));
        }
    }

    /// Takes `markdown` as a new text. What Control+Y puts back stays, as the Mac keeps it.
    pub fn open(&mut self, markdown: &str) {
        let killed = std::mem::take(&mut self.killed);
        *self = Editor::load(markdown);
        self.killed = killed;
    }

    /// An input method starts at a picked piece or at the gap: a line takes its place.
    pub fn line_to_compose(&mut self) {
        self.type_text(" ");
        self.backspace();
    }

    /// ⌃T: the two letters around the caret change places, within their line, as Chromium does.
    pub fn transpose(&mut self) {
        if !self.sel.is_empty() {
            return;
        }
        let Pos { block: i, offset } = self.sel.head;
        let text = self.blocks[i].text();
        let line = text[..offset].rfind('\n').map_or(0, |n| n + 1);
        if offset == line {
            return;
        }
        let at_end = text[offset..].chars().next().is_none_or(|c| c == '\n');
        let (from, to) = if at_end {
            let middle = previous(&text, offset);
            if middle <= line {
                return;
            }
            (previous(&text, middle), offset)
        } else {
            (previous(&text, offset), next(&text, offset))
        };
        // Only two code units of UTF-16: no emoji, no joined accent.
        let pair = &text[from..to];
        if pair.encode_utf16().count() != 2 || pair.chars().count() != 2 {
            return;
        }
        let marks = self.marks_at(Pos::new(i, next(&text, from)));
        let turned: String = pair.chars().rev().collect();
        self.record();
        self.replace(i, from, to, run(&turned, marks));
        self.caret(Pos::new(i, to));
        self.killing = false;
        self.finish();
    }

    /// Takes the text from the caret to `to` in its line away, and keeps it for ⌃Y (⌥⌫, ⌥⌦, ⌘⌫).
    pub fn kill(&mut self, to: Pos) {
        let head = self.sel.head;
        let to = self.clamp(to);
        if !self.sel.is_empty() || to.block != head.block {
            return;
        }
        let block = &self.blocks[head.block];
        let text = block.text();
        // A word or a line ends with its own line; at its edge only the break goes.
        let at = head.offset;
        let (from, to) = if to.offset < at {
            let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
            let edge = if line == at { at - 1 } else { line };
            (to.offset.max(edge), at)
        } else {
            let line = text[at..].find('\n').map_or(text.len(), |n| at + n);
            let edge = if line == at { at + 1 } else { line };
            (at, to.offset.min(edge))
        };
        if from >= to {
            return;
        }
        let mut taken = text[from..to].to_owned();
        if !block.is_code() {
            // A line break is a piece of its own, with no text.
            taken.retain(|c| c != '\n');
        }
        if !self.killing {
            self.killed.clear();
        }
        self.killed.push_str(&taken);
        let first = next(&text, from);
        let marks = self.marks_at(Pos::new(head.block, first));
        self.record();
        self.replace(head.block, from, to, Vec::new());
        self.caret(Pos::new(head.block, from));
        // What is typed or put back next looks like what went.
        self.pending = Some(marks);
        self.killing = true;
        self.finish();
    }

    /// ⌃Y: puts back what was last cut away by the word or line.
    pub fn yank(&mut self) {
        let lines = self.killed.clone();
        if lines.is_empty() {
            return;
        }
        self.killing = false;
        let rule_next = self
            .blocks
            .get(self.sel.head.block + 1)
            .is_some_and(|b| b.kind == Kind::Rule);
        match self.sel.hold {
            Hold::Text => {}
            // Inside a quote or list, or between rules, the words stay on their own line.
            Hold::Node(depth)
                if (rule_next
                    || depth > 0 && self.blocks[self.sel.head.block].kind == Kind::Rule)
                    && !lines.contains('\n') =>
            {
                return self.type_held(&lines, Marks::default());
            }
            Hold::Node(_) => self.delete_held(),
            Hold::Gap { .. } => self.open_line(),
            Hold::Cells => return,
        }
        let marks = self.pending.take();
        self.record();
        self.delete_selected();
        let at = self.sel.head;
        let marks = marks.unwrap_or_else(|| self.marks_at(at));
        if self.blocks[at.block].is_code() {
            self.replace(
                at.block,
                at.offset,
                at.offset,
                run(&lines, Marks::default()),
            );
            self.caret(Pos::new(at.block, at.offset + lines.len()));
        } else {
            let mut at = at;
            for (n, line) in lines.split('\n').enumerate() {
                if n > 0 {
                    self.split(at.block, at.offset);
                    at = Pos::new(at.block + 1, 0);
                }
                self.replace(at.block, at.offset, at.offset, run(line, marks.clone()));
                at.offset += line.len();
            }
            self.caret(at);
        }
        self.finish();
    }
}
