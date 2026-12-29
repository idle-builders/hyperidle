//! Picked table cells, as prosemirror-tables' `CellSelection` holds them: a rectangle from the
//! anchor's cell to the head's. Both ends stand at the start of their cells.

use crate::commands::Chord;
use crate::edit::run;
use crate::paste::{cell_depth, fix_tables, near, picked_html, places};
use crate::transform::{Resolved, Slice, Tr};
use crate::tree::{Node, Ty, from_blocks, size};
use crate::{Editor, Frame, Hold, Kind, Marks, Pos, Selection};

/// The first block of every cell, row by row.
pub(crate) type Cells = Vec<Vec<usize>>;

/// Which way the next cell is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

/// Where the caret goes from picked cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellPlace {
    /// The end of the text before the head's cell.
    Before,
    Start,
    End,
    /// The start of the text after the head's cell.
    After,
}

impl Editor {
    /// Every cell of the table block `i` is in.
    pub(crate) fn grid(&self, i: usize) -> Option<Cells> {
        let table = self.blocks[i].table()?;
        let (from, to) = self.span(i, table);
        let mut rows: Cells = Vec::new();
        let (mut row, mut cell) = (None, None);
        for j in from..to {
            let path = &self.blocks[j].path;
            let depth = path.iter().position(|f| f.id() == table)?;
            let in_row = path.get(depth + 1).map(Frame::id);
            let in_cell = path.get(depth + 2).map(Frame::id);
            if row != in_row {
                rows.push(Vec::new());
                row = in_row;
            }
            if cell != in_cell {
                rows.last_mut()?.push(j);
                cell = in_cell;
            }
        }
        Some(rows)
    }

    /// The row and column of block `i`'s cell.
    pub(crate) fn cell_spot(&self, grid: &Cells, i: usize) -> Option<(usize, usize)> {
        let cell = self.blocks[i].cell()?;
        grid.iter().enumerate().find_map(|(r, row)| {
            let c = row
                .iter()
                .position(|&j| self.blocks[j].cell() == Some(cell));
            Some((r, c?))
        })
    }

    /// The end of the text of block `i`'s cell.
    pub fn cell_end(&self, i: usize) -> Pos {
        let end = self.blocks[i]
            .cell()
            .map_or(i + 1, |cell| self.span(i, cell).1);
        Pos::new(end - 1, self.blocks[end - 1].len())
    }

    /// The cells the selection picks, or none when it is not picked cells.
    pub(crate) fn picked_cells(&self) -> Option<Cells> {
        if self.sel.hold != Hold::Cells {
            return None;
        }
        let grid = self.grid(self.sel.head.block)?;
        let a = self.cell_spot(&grid, self.sel.anchor.block)?;
        let h = self.cell_spot(&grid, self.sel.head.block)?;
        let columns = a.1.min(h.1)..=a.1.max(h.1);
        Some(
            (a.0.min(h.0)..=a.0.max(h.0))
                .map(|r| {
                    let row = &grid[r];
                    columns
                        .clone()
                        .filter_map(|c| row.get(c).copied())
                        .collect()
                })
                .collect(),
        )
    }

    /// Picks the cells from block `a`'s to block `b`'s. False when one table does not hold both.
    pub fn pick_cells(&mut self, a: usize, b: usize) -> bool {
        let blocks = &self.blocks;
        let (Some(one), Some(two)) = (blocks.get(a), blocks.get(b)) else {
            return false;
        };
        let (Some(first), Some(second)) = (one.cell(), two.cell()) else {
            return false;
        };
        if one.table() != two.table() {
            return false;
        }
        let (a, b) = (self.span(a, first).0, self.span(b, second).0);
        self.set_selection(Selection {
            anchor: Pos::new(a, 0),
            head: Pos::new(b, 0),
            hold: Hold::Cells,
        });
        true
    }

    /// Whether the caret, or the selection's head, is where its cell's text ends that way.
    pub fn at_cell_edge(&self, forward: bool) -> bool {
        let head = self.sel.head;
        let Some(cell) = self.blocks[head.block].cell() else {
            return false;
        };
        let (from, to) = self.span(head.block, cell);
        self.sel.hold == Hold::Text
            && if forward {
                head == Pos::new(to - 1, self.blocks[to - 1].len())
            } else {
                head == Pos::new(from, 0)
            }
    }

    /// ⇧ with an arrow: the cell next to the head's joins the picked ones. With none there,
    /// picked cells become the head's words. False where the key is the text's own.
    pub fn extend_cells(&mut self, side: Toward) -> bool {
        let head = self.sel.head.block;
        let Some(grid) = self.grid(head) else {
            return false;
        };
        let Some((r, c)) = self.cell_spot(&grid, head) else {
            return false;
        };
        let next = match side {
            Toward::Left => c.checked_sub(1).map(|c| (r, c)),
            Toward::Right => Some((r, c + 1)),
            Toward::Up => r.checked_sub(1).map(|r| (r, c)),
            Toward::Down => Some((r + 1, c)),
        };
        let next = next.and_then(|(r, c)| grid.get(r)?.get(c).copied());
        let picked = self.sel.hold == Hold::Cells;
        match next {
            Some(next) => {
                let anchor = if picked { self.sel.anchor.block } else { head };
                self.pick_cells(anchor, next)
            }
            None if picked => {
                let end = self.cell_end(head);
                self.select(Pos::new(head, 0), end);
                true
            }
            None => false,
        }
    }

    /// An arrow from picked cells: the caret beside or in the head's.
    pub fn leave_cells(&mut self, place: CellPlace) {
        let head = self.sel.head.block;
        let at = match place {
            CellPlace::Before => self.step(Pos::new(head, 0), false, false),
            CellPlace::Start => Pos::new(head, 0),
            CellPlace::End => self.cell_end(head),
            CellPlace::After => self.step(self.cell_end(head), true, false),
        };
        self.select(at, at);
    }

    /// Whether `cells` are every cell of their table.
    fn all_picked(&self, cells: &Cells) -> bool {
        let size = |cells: &Cells| cells.iter().map(Vec::len).sum::<usize>();
        self.grid(self.sel.head.block)
            .is_some_and(|grid| size(&grid) == size(cells))
    }

    /// Whether block `i`'s cell holds one empty line.
    fn empty_cell(&self, i: usize) -> bool {
        let block = &self.blocks[i];
        block.kind == Kind::Paragraph && block.is_empty() && self.cell_end(i) == Pos::new(i, 0)
    }

    /// Leaves one empty line in each of `cells`, or `table` in the one at `select`, and the
    /// caret there.
    fn empty_cells(&mut self, cells: &Cells, select: usize, table: Option<Node>) {
        let doc = from_blocks(&self.blocks);
        let spots = places(&doc, true);
        let mut tr = Tr::new(doc.clone());
        let mut start = 0;
        for &i in cells.iter().flatten().rev() {
            let at = Resolved::new(&doc, spots[i].0);
            let Some(depth) = cell_depth(&at) else {
                continue;
            };
            let mut node = Node::new(Ty::Paragraph);
            if i == select {
                start = at.start(depth);
                if let Some(table) = &table {
                    node = table.clone();
                }
            }
            // An empty cell takes no change: one would keep the step from joining the last.
            if self.empty_cell(i) && node.ty == Ty::Paragraph {
                continue;
            }
            let slice = Slice::new(vec![node], 0, 0);
            tr.replace(at.start(depth), at.end(depth), &slice);
        }
        let caret = if table.is_some() {
            fix_tables(&mut tr.doc, 0, &mut Vec::new());
            // prosemirror-tables' table button looks for its caret from where the cell stood
            // before the others were emptied.
            near(&tr.doc, (start + 2).min(size(&tr.doc.kids)), false)
        } else {
            tr.map(start, false) + 1
        };
        self.adopt(&tr, &spots, false, (caret, caret));
    }

    /// Text typed over picked cells empties them and goes into the head's.
    pub(crate) fn type_cells(&mut self, text: &str) {
        let Some(cells) = self.picked_cells() else {
            return;
        };
        let head = self.sel.head.block;
        let marks = self.pending.take().unwrap_or_default();
        self.record();
        self.empty_cells(&cells, head, None);
        let at = self.sel.head;
        self.replace(at.block, 0, 0, run(text, marks));
        self.caret(Pos::new(at.block, text.len()));
        self.shortcut(text);
        self.finish();
    }

    /// Backspace, Delete and their kind. The Mac's other delete keys leave the caret in the
    /// head's cell; the old keymap's own keep the cells picked.
    pub(crate) fn delete_cells(&mut self, chord: Chord) {
        let Some(cells) = self.picked_cells() else {
            return;
        };
        let (anchor, head) = (self.sel.anchor.block, self.sel.head.block);
        // TipTap takes the whole table away when all of its cells are picked.
        if chord != Chord::Other && self.all_picked(&cells) {
            self.record();
            if let Some(table) = self.blocks[head].table() {
                let (from, to) = self.span(head, table);
                for i in (from..to).rev() {
                    self.remove(i);
                }
                self.caret(self.first_text(from));
            }
            self.finish();
            return;
        }
        // With nothing in them there is nothing to do, and no step to undo.
        if chord != Chord::Other && cells.iter().flatten().all(|&i| self.empty_cell(i)) {
            return;
        }
        let ids = [anchor, head].map(|i| self.blocks[i].cell());
        self.record();
        self.empty_cells(&cells, head, None);
        if chord != Chord::Other {
            let [a, h] = ids.map(|id| self.blocks.iter().position(|b| b.cell() == id));
            if let Some((a, h)) = a.zip(h) {
                self.pick_cells(a, h);
            }
        }
    }

    /// Return empties the cells and splits the head's line; ⇧↵ only empties them.
    pub(crate) fn enter_cells(&mut self, split: bool) {
        let Some(cells) = self.picked_cells() else {
            return;
        };
        let head = self.sel.head.block;
        self.record();
        self.empty_cells(&cells, head, None);
        if split {
            let at = self.sel.head.block;
            let block = (*self.blocks[at]).clone();
            self.insert(at + 1, block);
            self.caret(Pos::new(at + 1, 0));
            self.finish();
        }
    }

    /// The table button over picked cells empties them and puts a new table in the head's.
    pub(crate) fn table_over_cells(&mut self) {
        let Some(cells) = self.picked_cells() else {
            return;
        };
        let head = self.sel.head.block;
        self.record();
        self.empty_cells(&cells, head, Some(crate::edit::new_table()));
        self.finish();
    }

    /// The Mention button replaces what the head's cell holds.
    pub(crate) fn mention_cells(&mut self) {
        let head = self.sel.head.block;
        self.record();
        self.empty_cells(&vec![vec![head]], head, None);
        let at = self.sel.head.block;
        self.replace(at, 0, 0, run("@", Marks::default()));
        self.caret(Pos::new(at, 1));
        self.finish();
    }

    /// Copy of picked cells: the rows of the rectangle.
    pub(crate) fn copy_cells(&self) -> Option<(String, String)> {
        let cells = self.picked_cells()?;
        let ids: Vec<u32> = cells
            .iter()
            .flatten()
            .filter_map(|&i| self.blocks[i].cell())
            .collect();
        let blocks: Vec<&crate::Block> = self
            .blocks
            .iter()
            .filter(|b| b.cell().is_some_and(|c| ids.contains(&c)))
            .map(|b| &**b)
            .collect();
        // Every line of them, empty ones too, with a line between.
        let text: Vec<String> = blocks.iter().map(|b| b.text()).collect();
        let html = picked_html(&from_blocks(&blocks), self.all_picked(&cells))?;
        Some((text.join("\n\n"), html))
    }
}
