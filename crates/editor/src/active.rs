//! Which format bar button shows pressed: DocEditor.tsx `activeFormat`, with TipTap's `isActive`.
//! A block counts when the whole selection lies in such blocks, a mark when all the selected text
//! has it.

use crate::{Block, Editor, Frame, Hold, Kind, ListKind, Marks};

/// The pieces the format bar can show pressed, the first that applies winning.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Active {
    Table,
    Checklist,
    List,
    Quote,
    Code,
    Heading,
    Bold,
    Italic,
    Link,
}

const BLOCKS: [Active; 6] = [
    Active::Table,
    Active::Checklist,
    Active::List,
    Active::Quote,
    Active::Code,
    Active::Heading,
];

/// Where each block and container starts and ends, counted as ProseMirror counts: two for a
/// block's ends, its text in UTF-16 units, a rule one.
struct Layout {
    /// Where each block's text starts.
    text: Vec<usize>,
    /// Every node with what kind it is, from and to.
    nodes: Vec<(Active, usize, usize)>,
    size: usize,
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// How far into `block` byte `offset` of its text is, in UTF-16 units.
fn units_to(block: &Block, offset: usize) -> usize {
    let mut left = offset;
    let mut sum = 0;
    for run in &block.runs {
        let take = left.min(run.text.len());
        sum += units(&run.text[..take]);
        left -= take;
    }
    sum
}

fn kind_of(frame: &Frame) -> Option<Active> {
    match frame {
        Frame::Quote(_) => Some(Active::Quote),
        Frame::List {
            kind: ListKind::Task,
            ..
        } => Some(Active::Checklist),
        Frame::List {
            kind: ListKind::Bullet,
            ..
        } => Some(Active::List),
        Frame::Table(_) => Some(Active::Table),
        _ => None,
    }
}

fn layout(blocks: &[std::rc::Rc<Block>]) -> Layout {
    let mut at = 0;
    let mut text = Vec::with_capacity(blocks.len());
    let mut nodes = Vec::new();
    // The open containers: id, what it counts as and where it started.
    let mut open: Vec<(u32, Option<Active>, usize)> = Vec::new();
    let mut close = |open: &mut Vec<(u32, Option<Active>, usize)>, keep: usize, at: &mut usize| {
        while open.len() > keep {
            let (_, kind, from) = open.pop().expect("open");
            *at += 1;
            if let Some(kind) = kind {
                nodes.push((kind, from, *at));
            }
        }
    };
    let mut leaves = Vec::new();
    for block in blocks {
        let keep = open
            .iter()
            .zip(&block.path)
            .take_while(|(o, f)| o.0 == f.id())
            .count();
        close(&mut open, keep, &mut at);
        for frame in &block.path[keep..] {
            open.push((frame.id(), kind_of(frame), at));
            at += 1;
        }
        if block.kind == Kind::Rule {
            text.push(at);
            at += 1;
            continue;
        }
        let from = at;
        text.push(at + 1);
        at += block.runs.iter().map(|r| units(&r.text)).sum::<usize>() + 2;
        match block.kind {
            Kind::Code(_) => leaves.push((Active::Code, from, at)),
            Kind::Heading(_) => leaves.push((Active::Heading, from, at)),
            _ => {}
        }
    }
    close(&mut open, 0, &mut at);
    nodes.extend(leaves);
    Layout {
        text,
        nodes,
        size: at,
    }
}

/// TipTap's `isNodeActive`: the parts of the selection inside nodes of `kind` add up to all of
/// it; a caret only has to be inside one.
fn covers(layout: &Layout, from: usize, to: usize, kind: Active) -> bool {
    let mut met = false;
    let mut sum = 0;
    for &(k, start, end) in &layout.nodes {
        if k == kind && end > from && start < to {
            met = true;
            sum += to.min(end) - from.max(start);
        } else if k == kind && from == to && start < from && from < end {
            met = true;
        }
    }
    met && (from == to || sum >= to - from)
}

fn has(marks: &Marks, mark: Active) -> bool {
    match mark {
        Active::Bold => marks.bold,
        Active::Italic => marks.italic,
        Active::Link => marks.link.is_some(),
        _ => false,
    }
}

impl Editor {
    /// Position in the old editor, including container boundaries and UTF-16 text.
    pub fn document_position(&self, at: crate::Pos) -> usize {
        layout(&self.blocks[..=at.block]).text[at.block]
            + units_to(&self.blocks[at.block], at.offset)
    }

    /// The button shown pressed for the selection, or for what would be typed at the caret.
    pub fn active(&self) -> Option<Active> {
        if self.sel.hold != Hold::Text {
            return self.held_active();
        }
        let (layout, from, to) = self.measure();
        let block = BLOCKS
            .into_iter()
            .find(|&kind| covers(&layout, from, to, kind));
        if block.is_some() {
            return block;
        }
        [Active::Bold, Active::Italic, Active::Link]
            .into_iter()
            .find(|&mark| self.mark_active(mark))
    }

    /// For a picked piece or the gap: what it is in, and what it is.
    fn held_active(&self) -> Option<Active> {
        let block = &self.blocks[self.sel.head.block];
        let (depth, node) = match self.sel.hold {
            Hold::Node(depth) => (depth + 1, depth == block.path.len()),
            Hold::Gap { depth, .. } => (depth, false),
            Hold::Text => (0, false),
        };
        let kind = match block.kind {
            Kind::Code(_) => Some(Active::Code),
            Kind::Heading(_) => Some(Active::Heading),
            _ => None,
        };
        let inside = &block.path[..depth.min(block.path.len())];
        BLOCKS.into_iter().find(|&want| {
            inside.iter().any(|f| kind_of(f) == Some(want)) || node && kind == Some(want)
        })
    }

    /// Whether the whole selection lies in blocks `is` accepts.
    pub(crate) fn covered_by(&self, is: impl Fn(&Block) -> bool) -> bool {
        let (a, b) = (self.sel.start(), self.sel.end());
        (a.block..=b.block).all(|i| is(&self.blocks[i]))
    }

    /// Whether the whole selection lies in containers of `kind`.
    pub(crate) fn active_frame(&self, kind: Active) -> bool {
        let (layout, from, to) = self.measure();
        covers(&layout, from, to, kind)
    }

    fn measure(&self) -> (Layout, usize, usize) {
        let sel = self.sel;
        // Only the blocks the selection is in count: what holds them reaches past both ends.
        let (a, b) = if self.all_selected {
            (0, self.blocks.len() - 1)
        } else {
            (sel.start().block, sel.end().block)
        };
        let layout = layout(&self.blocks[a..=b]);
        let place =
            |p: crate::Pos| layout.text[p.block - a] + units_to(&self.blocks[p.block], p.offset);
        let (from, to) = if self.all_selected {
            (0, layout.size)
        } else {
            (place(sel.start()), place(sel.end()))
        };
        (layout, from, to)
    }

    fn mark_active(&self, mark: Active) -> bool {
        let sel = self.sel;
        if sel.is_empty() && !self.all_selected {
            let marks = self
                .pending
                .clone()
                .unwrap_or_else(|| self.marks_at(sel.head));
            return has(&marks, mark);
        }
        let (mut total, mut matched, mut excluded) = (0, 0, 0);
        for (i, from, to) in self.selected_ranges() {
            let block = &self.blocks[i];
            // Code blocks take no marks.
            if block.is_code() {
                continue;
            }
            for run in crate::edit::slice(&block.runs, from, to) {
                // A line break with no marks is not text.
                if run.text == "\n" && run.marks == Marks::default() {
                    continue;
                }
                let len = units(&run.text);
                total += len;
                if has(&run.marks, mark) {
                    matched += len;
                } else if run.marks.code {
                    excluded += len;
                }
            }
        }
        matched > 0 && matched + excluded >= total
    }
}
