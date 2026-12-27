//! A document as the old editor holds it: blocks of styled text, read from and saved as the same
//! Markdown, with the old editor's editing rules. It knows nothing about screens or servers.
//!
//! The document is a flat list of blocks. Each block says which containers it sits in (quote,
//! list and item, table, row and cell); neighbours with the same container id are in the same one.

mod active;
mod edit;
mod parse;
mod write;

use std::rc::Rc;

pub use active::Active;
pub use edit::Format;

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
    },
}

impl Frame {
    pub fn id(&self) -> u32 {
        match *self {
            Frame::Quote(id) | Frame::Table(id) | Frame::Row(id) => id,
            Frame::List { id, .. } | Frame::Item { id, .. } | Frame::Cell { id, .. } => id,
        }
    }

    pub(crate) fn set_id(&mut self, new: u32) {
        match self {
            Frame::Quote(id) | Frame::Table(id) | Frame::Row(id) => *id = new,
            Frame::List { id, .. } | Frame::Item { id, .. } | Frame::Cell { id, .. } => *id = new,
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

    /// Where the innermost list item of this block is in `path`.
    pub(crate) fn item(&self) -> Option<usize> {
        self.path
            .iter()
            .rposition(|f| matches!(f, Frame::Item { .. }))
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn caret(at: Pos) -> Self {
        Selection {
            anchor: at,
            head: at,
        }
    }
    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

struct Snapshot {
    blocks: Vec<Rc<Block>>,
    sel: Selection,
    marked: Vec<(Pos, Pos)>,
}

/// One compressed undo/redo step: only the slice of blocks that changed.
struct UndoDiff {
    start: usize,
    old_blocks: Vec<Rc<Block>>,
    new_len: usize,
    sel: Selection,
    marked: Vec<(Pos, Pos)>,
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
    undo: Vec<UndoDiff>,
    redo: Vec<UndoDiff>,
    /// Snapshot at the start of the active undo group, compressed into `undo` when the group ends.
    open_undo: Option<Snapshot>,
    /// The next change joins the last undo step.
    grouping: bool,
    now: f64,
    changed_at: f64,
    /// The text as typed, before the last mark shortcut; Backspace goes back to it.
    revert: Option<Snapshot>,
    next_id: u32,
    copied: Option<(String, Vec<Block>)>,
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
            undo: Vec::new(),
            redo: Vec::new(),
            open_undo: None,
            grouping: false,
            now: 0.0,
            changed_at: 0.0,
            revert: None,
            next_id,
            copied: None,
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
        let last = self.blocks.iter().rposition(|b| b.kind != Kind::Rule);
        let last = last.unwrap_or(0);
        self.sel = Selection::caret(self.clamp(Pos::new(last, self.blocks[last].len())));
        self.push_diff(before);
        self.redo.clear();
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

    /// The person put the caret somewhere. Ends the current undo step.
    pub fn select(&mut self, anchor: Pos, head: Pos) {
        let sel = Selection {
            anchor: self.clamp(anchor),
            head: self.clamp(head),
        };
        if sel != self.sel {
            self.flush_undo();
            self.sel = sel;
            self.all_selected = false;
            self.pending = None;
            self.revert = None;
        } else {
            self.all_selected = false;
        }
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

    pub fn redo(&mut self) {
        self.flush_undo();
        if let Some(diff) = self.redo.pop() {
            let inv = self.apply_diff(diff);
            self.undo.push(inv);
        }
    }

    fn apply_diff(&mut self, diff: UndoDiff) -> UndoDiff {
        let (cur_sel, cur_marked) = (self.sel, self.marked.clone());
        let old_len = diff.old_blocks.len();
        let replaced: Vec<Rc<Block>> = self
            .blocks
            .splice(diff.start..diff.start + diff.new_len, diff.old_blocks)
            .collect();
        self.sel = diff.sel;
        self.marked = diff.marked;
        self.all_selected = false;
        self.grouping = false;
        self.pending = None;
        self.revert = None;
        UndoDiff {
            start: diff.start,
            old_blocks: replaced,
            new_len: old_len,
            sel: cur_sel,
            marked: cur_marked,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            blocks: self.blocks.clone(),
            sel: self.sel,
            marked: self.marked.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.open_undo = None;
        (self.blocks, self.sel, self.marked) = (s.blocks, s.sel, s.marked);
        self.all_selected = false;
        self.grouping = false;
        self.pending = None;
        self.revert = None;
    }

    /// Compresses `open_undo` against `self.blocks` into a minimal `UndoDiff`, dropping no-ops.
    fn flush_undo(&mut self) {
        self.grouping = false;
        let Some(before) = self.open_undo.take() else {
            return;
        };
        self.push_diff(before);
    }

    fn push_diff(&mut self, before: Snapshot) {
        let same = |a: &Rc<Block>, b: &Rc<Block>| Rc::ptr_eq(a, b) || a == b;
        let mut p = 0;
        let min = before.blocks.len().min(self.blocks.len());
        while p < min && same(&before.blocks[p], &self.blocks[p]) {
            p += 1;
        }
        let mut s = 0;
        while p + s < min
            && same(
                &before.blocks[before.blocks.len() - 1 - s],
                &self.blocks[self.blocks.len() - 1 - s],
            )
        {
            s += 1;
        }
        if p + s == before.blocks.len() && before.blocks.len() == self.blocks.len() {
            return;
        }
        self.undo.push(UndoDiff {
            start: p,
            old_blocks: before.blocks[p..before.blocks.len() - s].to_vec(),
            new_len: self.blocks.len() - p - s,
            sel: before.sel,
            marked: before.marked,
        });
    }

    /// Call before changing the text.
    fn record(&mut self) {
        if self.open_undo.is_none() || !self.grouping || self.now - self.changed_at > 0.5 {
            self.flush_undo();
            self.open_undo = Some(self.snapshot());
        }
        self.redo.clear();
        self.grouping = true;
        self.changed_at = self.now;
        self.revert = None;
    }

    /// Starts a standalone undo step that does not join the previous edit.
    fn record_step(&mut self) {
        self.grouping = false;
        self.record();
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
    fn first_text(&self, from: usize) -> Pos {
        let block = (from..self.blocks.len())
            .chain((0..from).rev())
            .find(|&i| self.blocks[i].kind != Kind::Rule)
            .unwrap_or(0);
        Pos { block, offset: 0 }
    }
}
