//! A document as the old editor holds it: blocks of styled text, read from and saved as the same
//! Markdown, with the old editor's editing rules. It knows nothing about screens or servers.
//!
//! The document is a flat list of blocks. Each block says which containers it sits in (quote,
//! list and item, table, row and cell); neighbours with the same container id are in the same one.

mod active;
mod beside;
mod cells;
mod commands;
mod dom;
mod edit;
mod history;
mod html;
mod links;
pub mod markdown;
mod parse;
mod paste;
mod structure;
mod transform;
mod tree;
mod write;

use std::rc::Rc;

pub use active::Active;
pub use cells::{CellPlace, Toward};
pub use commands::Chord;
pub use edit::Format;
pub use paste::{Clip, copy_between};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ListKind {
    Bullet,
    Ordered(u64),
    Task,
}

/// Where a table column's words stand. Read and drawn; the old editor never saved it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Frame {
    Quote(u32),
    List {
        id: u32,
        kind: ListKind,
        tight: bool,
    },
    Item {
        id: u32,
        checked: bool,
    },
    Table(u32),
    Row(u32),
    Cell {
        id: u32,
        header: bool,
        align: Align,
        /// Spans other cells: pasted only, and the old editor cannot write such a table.
        merged: bool,
    },
}

impl Frame {
    pub fn id(&self) -> u32 {
        match *self {
            Frame::Quote(id) | Frame::Table(id) | Frame::Row(id) => id,
            Frame::List { id, .. } | Frame::Item { id, .. } | Frame::Cell { id, .. } => id,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Paragraph,
    Heading(u8),
    /// The language written after the opening fence.
    Code(String),
    Rule,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Address and title.
    pub link: Option<(String, String)>,
    /// A `\n` that came with pasted code: shown as a line break, saved as a plain newline.
    pub soft: bool,
}

/// Text with one set of marks. A `\n` outside a code block is a hard line break.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub struct Run {
    pub text: String,
    pub marks: Marks,
}

#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub struct Block {
    pub path: Vec<Frame>,
    pub kind: Kind,
    pub runs: Vec<Run>,
}

impl Block {
    pub(crate) fn new(path: Vec<Frame>, kind: Kind) -> Self {
        Block {
            path,
            kind,
            runs: Vec::new(),
        }
    }

    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(|r| r.text.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_code(&self) -> bool {
        matches!(self.kind, Kind::Code(_))
    }

    pub fn table(&self) -> Option<u32> {
        self.path
            .iter()
            .rev()
            .find(|f| matches!(f, Frame::Table(_)))
            .map(Frame::id)
    }

    pub(crate) fn cell(&self) -> Option<u32> {
        self.path
            .iter()
            .rev()
            .find(|f| matches!(f, Frame::Cell { .. }))
            .map(Frame::id)
    }
}

/// A place in the text: which block, and how many bytes into it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub block: usize,
    pub offset: usize,
}

impl Pos {
    pub fn new(block: usize, offset: usize) -> Self {
        Pos { block, offset }
    }
}

/// What a selection holds besides text. Both ends are then the same place.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Hold {
    #[default]
    Text,
    /// One whole piece of the head's block: the container this deep in its path, or with the
    /// path's length the block itself (a rule, or a line picked with ⌘).
    Node(usize),
    /// The caret where no line of text is: before the head's block, or after it, inside this many
    /// of its containers.
    Gap { depth: usize, after: bool },
    /// A rectangle of table cells, from the anchor's to the head's.
    Cells,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
    pub hold: Hold,
}

impl Selection {
    pub fn caret(at: Pos) -> Self {
        Selection {
            anchor: at,
            head: at,
            hold: Hold::Text,
        }
    }
    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }
    /// A caret in the text: nothing selected and nothing held.
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head && self.hold == Hold::Text
    }
}

struct Snapshot {
    blocks: Vec<Rc<Block>>,
    sel: Selection,
    marked: Vec<(Pos, Pos)>,
    whole: bool,
}

/// One compressed undo/redo step: only the slice of blocks that changed.
struct UndoDiff {
    start: usize,
    old_blocks: Vec<Rc<Block>>,
    new_len: usize,
    sel: Selection,
    marked: Vec<(Pos, Pos)>,
    whole: bool,
}

/// One open document.
pub struct Editor {
    blocks: Vec<Rc<Block>>,
    sel: Selection,
    /// True after `select_all`: deleting or typing replaces the whole document with a plain paragraph.
    all_selected: bool,
    /// Stretches that stay on their words while the text changes (comment highlights).
    marked: Vec<(Pos, Pos)>,
    /// Marks the next typed text takes, when chosen with nothing selected.
    pending: Option<Marks>,
    /// What ⌃Y puts back: the words last cut away by the word or line.
    pub(crate) killed: String,
    /// The next such cut adds to it.
    pub(crate) killing: bool,
    undo: Vec<UndoDiff>,
    redo: Vec<UndoDiff>,
    /// Snapshot at the start of the active undo group, compressed into `undo` when the group ends.
    open_undo: Option<Snapshot>,
    /// The text before the last change, and its time, until the change is put into a step.
    unsettled: Option<(Snapshot, f64)>,
    /// The places the change being made takes, step by step.
    steps: Vec<transform::Map>,
    /// See [`Editor::typed`].
    browsed: bool,
    /// The change being made starts a step of its own.
    closes: bool,
    /// The change being made shows nothing, and undo still counts it.
    hidden: bool,
    /// Where the last change stands.
    last: Vec<(usize, usize)>,
    now: f64,
    changed_at: f64,
    /// The text as typed, before the last mark shortcut; Backspace goes back to it.
    revert: Option<Snapshot>,
    next_id: u32,
    /// The blocks as autolink last saw them.
    seen: Vec<Rc<Block>>,
}

impl Editor {
    pub fn load(markdown: &str) -> Self {
        let (blocks, next_id) = parse::parse(markdown);
        let mut editor = Editor {
            blocks: blocks.into_iter().map(Rc::new).collect(),
            sel: Selection::default(),
            all_selected: false,
            marked: Vec::new(),
            pending: None,
            killed: String::new(),
            killing: false,
            undo: Vec::new(),
            redo: Vec::new(),
            open_undo: None,
            unsettled: None,
            steps: Vec::new(),
            browsed: false,
            closes: false,
            hidden: false,
            last: Vec::new(),
            now: 0.0,
            changed_at: 0.0,
            revert: None,
            next_id,
            seen: Vec::new(),
        };
        editor.finish();
        editor.sel = Selection::caret(editor.first_text(0));
        editor
    }

    /// Puts `markdown` in place of the whole text as one step that can be undone, with the caret
    /// at its end, as the old editor's `setContent` does.
    pub fn replace_all(&mut self, markdown: &str) {
        self.flush_undo();
        let before = self.snapshot();
        let fresh = Editor::load(markdown);
        self.blocks = fresh.blocks;
        self.next_id = self.next_id.max(fresh.next_id);
        self.marked.clear();
        self.all_selected = false;
        self.pending = None;
        self.revert = None;
        self.killing = false;
        let last = self.blocks.iter().rposition(|b| b.kind != Kind::Rule);
        let last = last.unwrap_or(0);
        self.sel = Selection::caret(self.clamp(Pos::new(last, self.blocks[last].len())));
        let after = self.snapshot();
        self.push_diff(before, &after);
        self.redo.clear();
        self.steps.clear();
    }

    pub fn save(&self) -> String {
        write::write(&self.blocks)
    }

    pub fn blocks(&self) -> &[Rc<Block>] {
        &self.blocks
    }

    pub fn selection(&self) -> Selection {
        self.sel
    }

    /// Whether the selection is words of one block: not empty, a piece, or all of it.
    pub fn within_a_block(&self) -> bool {
        let sel = self.sel;
        let text = sel.hold == Hold::Text && !self.all_selected;
        text && !sel.is_empty() && sel.anchor.block == sel.head.block
    }

    /// The person put the caret somewhere.
    pub fn select(&mut self, anchor: Pos, head: Pos) {
        let (mut anchor, mut head) = (self.clamp(anchor), self.clamp(head));
        // The old tables take no words from one cell, or from outside, to another's start: from a
        // cell's end to the next one is a caret, and anything else the whole of the first piece.
        let (from, to) = (anchor.min(head), anchor.max(head));
        let (one, two) = (&self.blocks[from.block], &self.blocks[to.block]);
        if from != to && to.offset == 0 && one.cell() != two.cell() {
            let next = from.offset == one.len() && to.block == from.block + 1;
            if next && one.table() == two.table() {
                (anchor, head) = (from, from);
            } else {
                (anchor, head) = (Pos::new(from.block, 0), Pos::new(from.block, one.len()));
            }
        }
        self.set_selection(Selection {
            anchor,
            head,
            hold: Hold::Text,
        });
    }

    pub(crate) fn set_selection(&mut self, sel: Selection) {
        if sel != self.sel {
            self.sel = sel;
            self.pending = None;
            self.revert = None;
            self.killing = false;
        }
        self.all_selected = false;
    }

    pub fn marked(&self) -> &[(Pos, Pos)] {
        &self.marked
    }

    pub fn mark(&mut self, from: Pos, to: Pos) {
        let range = (self.clamp(from), self.clamp(to));
        self.marked.push(range);
    }

    /// The time in seconds. Changes more than half a second apart are separate undo steps.
    pub fn set_time(&mut self, seconds: f64) {
        self.now = seconds;
    }

    pub fn undo(&mut self) {
        self.flush_undo();
        if let Some(diff) = self.undo.pop() {
            let inv = self.apply_diff(diff);
            self.redo.push(inv);
        }
    }

    /// How many steps undo and redo hold, to compare with the old editor's history.
    pub fn depths(&mut self) -> (usize, usize) {
        self.settle();
        let open = usize::from(self.open_undo.is_some());
        (self.undo.len() + open, self.redo.len())
    }

    pub fn redo(&mut self) {
        // An unavailable redo leaves the current typing group open.
        if self.redo.is_empty() {
            return;
        }
        self.flush_undo();
        if let Some(diff) = self.redo.pop() {
            let inv = self.apply_diff(diff);
            self.undo.push(inv);
        }
    }

    fn apply_diff(&mut self, diff: UndoDiff) -> UndoDiff {
        let (cur_sel, cur_marked) = (self.sel, self.marked.clone());
        let whole = self.all_selected;
        let old_len = diff.old_blocks.len();
        let replaced: Vec<Rc<Block>> = self
            .blocks
            .splice(diff.start..diff.start + diff.new_len, diff.old_blocks)
            .collect();
        self.seen = self.blocks.clone();
        self.sel = diff.sel;
        self.marked = diff.marked;
        self.all_selected = diff.whole;
        self.pending = None;
        self.revert = None;
        self.killing = false;
        UndoDiff {
            start: diff.start,
            old_blocks: replaced,
            new_len: old_len,
            sel: cur_sel,
            marked: cur_marked,
            whole,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            blocks: self.blocks.clone(),
            sel: self.sel,
            marked: self.marked.clone(),
            whole: self.all_selected,
        }
    }

    /// Takes a Markdown shortcut back (TipTap's `undoInputRule`): its steps the other way round,
    /// then the typed words put in again.
    fn restore(&mut self, typed: Snapshot) {
        let mut steps: Vec<transform::Map> =
            self.steps.iter().rev().map(transform::inverted).collect();
        self.record();
        (self.blocks, self.sel, self.marked) = (typed.blocks, typed.sel, typed.marked);
        let at = history::text_start(&self.blocks, self.sel.head.block) + self.sel.head.offset;
        steps.push([(at.saturating_sub(1), 1, 1), (0, 0, 0)]);
        self.steps = steps;
        self.seen = self.blocks.clone();
        self.all_selected = false;
        self.pending = None;
    }

    /// Closes the open undo step.
    fn flush_undo(&mut self) {
        self.settle();
        self.last.clear();
        if let Some(before) = self.open_undo.take() {
            let after = self.snapshot();
            self.push_diff(before, &after);
        }
    }

    /// Puts the last change into the open step, or starts one with it, as the old editor's
    /// history does: a change joins when it comes within half a second and touches the last one.
    fn settle(&mut self) {
        let closes = std::mem::take(&mut self.closes);
        let hidden = std::mem::take(&mut self.hidden);
        let mut steps = std::mem::take(&mut self.steps);
        let Some((before, at)) = self.unsettled.take() else {
            return;
        };
        let (same, _) = history::common(&before.blocks, &self.blocks);
        let same = same == before.blocks.len() && same == self.blocks.len();
        if same && !hidden && steps.iter().all(|map| *map == [(0, 0, 0); 2]) {
            return;
        }
        if steps.is_empty() {
            steps.extend(history::between(&before.blocks, &self.blocks));
        }
        self.redo.clear();
        let joins = !closes
            && at - self.changed_at <= 0.5
            && steps
                .first()
                .is_some_and(|map| history::adjacent(map, &self.last));
        if !joins && let Some(open) = self.open_undo.take() {
            self.push_diff(open, &before);
        }
        self.open_undo.get_or_insert(before);
        (self.last, self.changed_at) = (history::ranges(&steps), at);
    }

    /// Compresses the step from `before` to `after` into a minimal `UndoDiff`.
    fn push_diff(&mut self, before: Snapshot, after: &Snapshot) {
        let (p, s) = history::common(&before.blocks, &after.blocks);
        self.undo.push(UndoDiff {
            start: p,
            old_blocks: before.blocks[p..before.blocks.len() - s].to_vec(),
            new_len: after.blocks.len() - p - s,
            sel: before.sel,
            marked: before.marked,
            whole: before.whole,
        });
        // The old history's depth, with its slack.
        if self.undo.len() > 120 {
            self.undo.drain(..self.undo.len() - 100);
        }
    }

    /// Call before changing the text.
    fn record(&mut self) {
        self.settle();
        self.unsettled = Some((self.snapshot(), self.now));
        self.revert = None;
    }

    /// Starts a change that does not join the one before (`closeHistory`).
    fn record_step(&mut self) {
        self.record();
        self.closes = true;
    }

    /// A change of marks alone: it has a step, which moves nothing.
    fn restyled(&mut self) {
        self.steps.push([(0, 0, 0); 2]);
    }

    fn clamp(&self, p: Pos) -> Pos {
        let block = p.block.min(self.blocks.len() - 1);
        if self.blocks[block].kind == Kind::Rule {
            return self.first_text(block);
        }
        let text = self.blocks[block].text();
        let mut offset = p.offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        Pos { block, offset }
    }

    /// The start of the first block at or after `from` that holds text.
    pub(crate) fn first_text(&self, from: usize) -> Pos {
        let block = (from..self.blocks.len())
            .chain((0..from).rev())
            .find(|&i| self.blocks[i].kind != Kind::Rule)
            .unwrap_or(0);
        Pos { block, offset: 0 }
    }
}
