//! A colleague's changes put into the open document. The text is merged and read by our own
//! reader; only what that says differs is put in place of mine.

use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::rc::Rc;

use hyperidle_domain::merge::{ends, lines, pairs, same};

use crate::{Block, Editor, Frame, Hold, Kind, Pos, Selection, UndoDiff, parse, write};

/// The blocks the text reads as, with the empty line [`Editor::finish`] keeps at the end.
fn read(markdown: &str) -> Vec<Rc<Block>> {
    let mut blocks = parse::parse(markdown).0;
    let last = blocks.last();
    if last.is_none_or(|b| b.kind != Kind::Paragraph || !b.path.is_empty()) {
        blocks.push(Block::new(Vec::new(), Kind::Paragraph));
    }
    blocks.into_iter().map(Rc::new).collect()
}

fn with_id(mut frame: Frame, to: u32) -> Frame {
    match &mut frame {
        Frame::Quote(id) | Frame::Table(id) | Frame::Row(id) => *id = to,
        Frame::List { id, .. } | Frame::Item { id, .. } | Frame::Cell { id, .. } => *id = to,
    }
    frame
}

/// A text read and written once: that an agent writes `*` where I write `-`, that a line ends
/// with a space, or that a list spreads out when it is read, is no change of anybody's.
fn spelled(markdown: &str) -> String {
    write::write(&read(markdown))
}

/// Whether two containers are of one sort, lists of the same kind.
fn alike(a: &Frame, b: &Frame) -> bool {
    match (a, b) {
        (Frame::List { kind: a, .. }, Frame::List { kind: b, .. }) => {
            discriminant(a) == discriminant(b)
        }
        _ => discriminant(a) == discriminant(b),
    }
}

/// Which block of `b` stands for which of `a`, and whether their keys are the same: those in
/// order, and between them by place or by likeness.
fn align<K: PartialEq>(
    a: &[Rc<Block>],
    b: &[Rc<Block>],
    key: impl Fn(&Block) -> K,
) -> Vec<(usize, usize, bool)> {
    let [x, y] = [a, b].map(|doc| doc.iter().map(|block| key(block)).collect::<Vec<_>>());
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (m, n) in same(&x, &y).into_iter().chain([(a.len(), b.len())]) {
        if m - i == n - j {
            out.extend((i..m).zip(j..n).map(|(i, j)| (i, j, false)));
        } else {
            let [x, y] =
                [&a[i..m], &b[j..n]].map(|s| s.iter().map(|b| b.text()).collect::<Vec<_>>());
            let [x, y] = [&x, &y].map(|s| s.iter().map(String::as_str).collect::<Vec<_>>());
            out.extend(pairs(&x, &y).into_iter().map(|p| (i + p.0, j + p.1, false)));
        }
        if m < a.len() {
            out.push((m, n, true));
        }
        (i, j) = (m + 1, n + 1);
    }
    out
}

/// A block as the text says it: no container ids.
fn said(block: &Block) -> (Kind, Vec<crate::Run>, Vec<Frame>) {
    let path = block.path.iter().map(|f| with_id(*f, 0)).collect();
    (block.kind.clone(), block.runs.clone(), path)
}

/// What a block of mine and the same block read back surely share.
fn about(block: &Block) -> (Kind, String, Vec<std::mem::Discriminant<Frame>>) {
    let words = block.text().split_whitespace().collect();
    let path = block.path.iter().map(discriminant).collect();
    (block.kind.clone(), words, path)
}

/// How many containers two blocks share.
fn shared(a: &[Frame], b: &[Frame]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(a, b)| a.id() == b.id())
        .count()
}

/// Whether the document ends with a plain line, every container is one stretch of blocks that
/// agree about it, and every item begins with a line.
fn sound(blocks: &[Rc<Block>]) -> bool {
    let mut seen: HashMap<u32, &[Frame]> = HashMap::new();
    let mut open: &[Frame] = &[];
    let last = blocks.last();
    if last.is_none_or(|b| b.kind != Kind::Paragraph || !b.path.is_empty()) {
        return false;
    }
    blocks.iter().all(|block| {
        let shared = shared(open, &block.path);
        open = &block.path;
        block.path.iter().enumerate().all(|(d, frame)| {
            let holds = &block.path[..=d];
            let begins = d >= shared && matches!(frame, Frame::Item { .. });
            let line = block.path.len() == d + 1 && block.kind == Kind::Paragraph;
            let again = seen.insert(frame.id(), holds);
            (!begins || line) && again.is_none_or(|before| d < shared && before == holds)
        })
    })
}

/// A document with the colleague's changes in it, and where each block of the old one went.
struct Taken {
    blocks: Vec<Rc<Block>>,
    now: Vec<Option<usize>>,
    /// Put together from mine and theirs, not theirs as read.
    spliced: bool,
}

impl Editor {
    /// Puts into the text what others changed from `base`, the Markdown this editor last had in
    /// common with them, to `theirs`, and keeps everything of mine. Returns whether anything
    /// changed. What this alone changes is not to be sent: one text can have two spellings, and
    /// two editors would answer each other's for ever.
    pub fn take_in(&mut self, base: &str, theirs: &str) -> bool {
        let mine = self.save();
        let (from, here) = (spelled(base), spelled(&mine));
        let merged = if here == from {
            theirs.to_owned()
        } else {
            lines(&from, &here, &spelled(theirs))
        };
        if merged == mine {
            return false;
        }
        let taken = self.splice_in(&read(&mine), &read(&merged));
        if taken.blocks == self.blocks {
            return false;
        }
        // Closes the open step, so that typing after this starts its own.
        self.flush_undo();
        let old = std::mem::replace(&mut self.blocks, taken.blocks);
        if taken.spliced {
            self.move_history(&old, &taken.now);
        } else {
            self.undo.clear();
            self.redo.clear();
        }
        self.move_selection(&old, &taken.now);
        // Their words are not mine to make links of.
        self.seen = self.blocks.clone();
        self.revert = None;
        true
    }

    /// Mine with the blocks in which `new` differs from `was`, which is mine as read, put in.
    fn splice_in(&mut self, was: &[Rc<Block>], new: &[Rc<Block>]) -> Taken {
        let old = &self.blocks;
        let mut mine = vec![None; was.len()];
        let mut held = vec![false; old.len()];
        for (k, i, _) in align(old, was, about) {
            (mine[i], held[k]) = (Some(k), true);
        }
        // Block of mine, block of theirs, and whether the text of it is the same.
        let links: Vec<(usize, usize, bool)> = align(was, new, said)
            .into_iter()
            .filter_map(|(i, j, same)| Some((mine[i]?, j, same)))
            .collect();

        // Their containers that correspond to mine take my ids; the others are new.
        let mut ids = HashMap::new();
        let mut taken = HashSet::new();
        for same in [true, false] {
            for &(k, j, _) in links.iter().filter(|l| l.2 == same) {
                for (a, b) in new[j].path.iter().zip(&old[k].path) {
                    if alike(a, b) && !ids.contains_key(&a.id()) && taken.insert(b.id()) {
                        ids.insert(a.id(), b.id());
                    }
                }
            }
        }
        let mut next = self.next_id;
        let theirs: Vec<Rc<Block>> = new
            .iter()
            .map(|block| {
                let mut block = (**block).clone();
                for frame in &mut block.path {
                    let id = ids.entry(frame.id()).or_insert_with(|| {
                        next += 1;
                        next
                    });
                    *frame = with_id(*frame, *id);
                }
                Rc::new(block)
            })
            .collect();
        self.next_id = next;

        // My empty lines, which the text does not hold, each before one of theirs.
        let kept: Vec<(usize, usize)> = links.iter().filter(|l| l.2).map(|l| (l.0, l.1)).collect();
        let lines = (0..old.len())
            .filter(|&k| {
                !held[k]
                    && old[k].is_empty()
                    && old[k].kind == Kind::Paragraph
                    && old[k].table().is_none()
            })
            .map(|k| {
                let at = kept.partition_point(|l| l.0 < k);
                let end = kept.get(at).map_or((old.len(), new.len()), |&l| l);
                // Behind what they put there, but before what takes the place of what follows.
                let replaced = (k + 1..end.0).any(|k| held[k]);
                let before = match replaced {
                    true => at.checked_sub(1).map_or(0, |at| kept[at].1 + 1),
                    false => end.1,
                };
                (before, k)
            });

        let mut lines = lines.peekable();
        let mut blocks = Vec::with_capacity(theirs.len());
        let mut now = vec![None; old.len()];
        let mut at = vec![0; new.len()];
        for (j, block) in theirs.iter().enumerate() {
            while let Some((_, k)) = lines.next_if(|l| l.0 <= j) {
                now[k] = Some(blocks.len());
                blocks.push(old[k].clone());
            }
            at[j] = blocks.len();
            let k = kept
                .binary_search_by_key(&j, |l| l.1)
                .ok()
                .map(|i| kept[i].0);
            blocks.push(match k {
                Some(k) if old[k].path == block.path => old[k].clone(),
                // Only its containers changed: my spaces stay.
                Some(k) => Rc::new(Block {
                    path: block.path.clone(),
                    ..(*old[k]).clone()
                }),
                None => block.clone(),
            });
        }
        for (_, k) in lines {
            now[k] = Some(blocks.len());
            blocks.push(old[k].clone());
        }
        for &(k, j, _) in &links {
            now[k] = Some(at[j]);
        }
        // Read again: what is saved may hold spaces that reading drops.
        let says = |doc: &[Rc<Block>]| {
            read(&write::write(doc))
                .iter()
                .map(|b| said(b))
                .collect::<Vec<_>>()
        };
        if sound(&blocks) && says(&blocks) == says(new) {
            return Taken {
                blocks,
                now,
                spliced: true,
            };
        }
        // Lists that joined, or a container that changed its meaning: theirs as they are.
        let mut now = vec![None; old.len()];
        for (k, j, _) in links {
            now[k] = Some(j);
        }
        Taken {
            blocks: theirs,
            now,
            spliced: false,
        }
    }

    fn move_history(&mut self, old: &[Rc<Block>], now: &[Option<usize>]) {
        let new = &self.blocks;
        let map: Vec<Option<usize>> = now
            .iter()
            .zip(old)
            .map(|(&j, block)| j.filter(|&j| new[j] == *block))
            .collect();
        // A step must not bring back a row of a table that has changed.
        let kept: HashSet<usize> = map.iter().flatten().copied().collect();
        let lost = old.iter().zip(&map).filter(|(_, j)| j.is_none());
        let added = new.iter().enumerate().filter(|(j, _)| !kept.contains(j));
        let changed: HashSet<u32> = lost
            .map(|(b, _)| b)
            .chain(added.map(|(_, b)| b))
            .filter_map(|b| b.table())
            .collect();
        for stack in [&mut self.undo, &mut self.redo] {
            rebase(stack, old.to_vec(), new.clone(), map.clone(), &changed);
        }
    }

    fn move_selection(&mut self, old: &[Rc<Block>], now: &[Option<usize>]) {
        let (sel, new) = (self.sel, &self.blocks);
        let place = |p: Pos| match now[p.block] {
            Some(j) => Pos::new(j, moved(p.offset, &old[p.block], &new[j])),
            None => nearest(p, now, new),
        };
        let (anchor, head) = (now[sel.anchor.block], now[sel.head.block]);
        let same = |i: usize, j: usize| new[j] == old[i];
        if !head.is_some_and(|j| same(sel.head.block, j)) {
            self.pending = None;
            self.killing = false;
        }
        let holds = match sel.hold {
            Hold::Text => anchor.is_some() && head.is_some(),
            Hold::Node(_) | Hold::Gap { .. } => head.is_some_and(|j| same(sel.head.block, j)),
            Hold::Cells => anchor
                .zip(head)
                .is_some_and(|(a, h)| new[a].table().is_some() && new[a].table() == new[h].table()),
        };
        let mut moved = Selection {
            anchor: place(sel.anchor),
            head: place(sel.head),
            hold: sel.hold,
        };
        if !holds {
            moved = Selection::caret(moved.head);
        }
        if moved.hold == Hold::Text {
            moved.anchor = self.clamp(moved.anchor);
            moved.head = self.clamp(moved.head);
        }
        if self.all_selected {
            let text = |i: &usize| new[*i].kind != Kind::Rule;
            let first = (0..new.len()).find(text).unwrap_or(0);
            let last = (0..new.len()).rfind(text).unwrap_or(0);
            moved = Selection {
                anchor: Pos::new(first, 0),
                head: Pos::new(last, new[last].len()),
                hold: Hold::Text,
            };
        }
        self.sel = moved;
    }
}

/// Where the caret of a block that is gone goes: the end of what stands before it.
fn nearest(at: Pos, map: &[Option<usize>], new: &[Rc<Block>]) -> Pos {
    match map[..at.block.min(map.len())].iter().rev().find_map(|&j| j) {
        Some(j) => Pos::new(j, new[j].len()),
        None => Pos::new(0, 0),
    }
}

/// The same letter in a block whose words may have changed.
fn moved(offset: usize, was: &Block, is: &Block) -> usize {
    let (was, is) = (was.text(), is.text());
    let (start, end) = ends(&was, &is);
    let mut to = if offset <= start {
        offset
    } else if offset >= was.len() - end {
        is.len() - was.len().saturating_sub(offset)
    } else {
        // A code block can change on both sides of an untouched line.
        if was.contains('\n') {
            let [a, b] = [&was, &is].map(|s| s.split('\n').collect::<Vec<_>>());
            let line = was.as_bytes()[..offset]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
            if let Some((_, j)) = same(&a, &b).into_iter().find(|&(i, _)| i == line) {
                let before = |lines: &[&str]| lines.iter().map(|s| s.len() + 1).sum::<usize>();
                return offset - before(&a[..line]) + before(&b[..j]);
            }
        }
        offset.min(is.len() - end)
    };
    to = to.min(is.len());
    while !is.is_char_boundary(to) {
        to -= 1;
    }
    to
}

/// Moves the steps of one stack, the nearest first, from the text `old` to the text `new`, where
/// `map` says which block of `new` each block of `old` is, unchanged. A step that would touch what
/// changed is dropped with all beyond it.
fn rebase(
    stack: &mut Vec<UndoDiff>,
    mut old: Vec<Rc<Block>>,
    mut new: Vec<Rc<Block>>,
    mut map: Vec<Option<usize>>,
    changed: &HashSet<u32>,
) {
    for i in (0..stack.len()).rev() {
        let step = &mut stack[i];
        let (start, len, back) = (step.start, step.new_len, step.old_blocks.len());
        let to = if len > 0 {
            map[start].filter(|&to| (0..len).all(|k| map[start + k] == Some(to + k)))
        } else if start == 0 {
            Some(0)
        } else {
            map[start - 1]
                .map(|j| j + 1)
                .or_else(|| map.get(start).copied().flatten())
        };
        // Typing in one surviving cell cannot restore a row or change the table shape.
        let text_only = len == 1
            && back == 1
            && old[start].path == step.old_blocks[0].path
            && old[start].kind == step.old_blocks[0].kind;
        let mut touched = step.old_blocks.iter().chain(&old[start..start + len]);
        let Some(to) = to.filter(|_| {
            text_only || !touched.any(|b| b.table().is_some_and(|t| changed.contains(&t)))
        }) else {
            stack.drain(..=i);
            return;
        };
        old.splice(start..start + len, step.old_blocks.iter().cloned());
        new.splice(to..to + len, step.old_blocks.iter().cloned());
        if !sound(&new) {
            stack.drain(..=i);
            return;
        }
        let shift = |j: &Option<usize>| j.map(|j| if j < to { j } else { j + back - len });
        map = (map[..start].iter().map(shift))
            .chain((0..back).map(|k| Some(to + k)))
            .chain(map[start + len..].iter().map(shift))
            .collect();
        step.start = to;
        let kept = map.get(step.sel.head.block).copied().flatten().is_some()
            && map.get(step.sel.anchor.block).copied().flatten().is_some();
        let place = |p: Pos| match map.get(p.block).copied().flatten() {
            Some(j) => Pos::new(j, p.offset),
            None => nearest(p, &map, &new),
        };
        step.sel = Selection {
            anchor: place(step.sel.anchor),
            head: place(step.sel.head),
            hold: if kept { step.sel.hold } else { Hold::Text },
        };
    }
}
