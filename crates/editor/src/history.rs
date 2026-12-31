//! Which changes the old editor's history takes as one step to undo, by the places its steps
//! change (`prosemirror-history`).

use std::rc::Rc;

use crate::paste::changed;
use crate::transform::Map;
use crate::tree::from_blocks;
use crate::{Block, Kind};

/// How many blocks are the same at the start and at the end.
pub(crate) fn common(a: &[Rc<Block>], b: &[Rc<Block>]) -> (usize, usize) {
    let same = |a: &Rc<Block>, b: &Rc<Block>| Rc::ptr_eq(a, b) || a == b;
    let min = a.len().min(b.len());
    let start = (0..min).take_while(|&i| same(&a[i], &b[i])).count();
    let end = (0..min - start)
        .take_while(|&i| same(&a[a.len() - 1 - i], &b[b.len() - 1 - i]))
        .count();
    (start, end)
}

/// Where the text of block `i` starts in the document tree.
pub(crate) fn text_start(blocks: &[Rc<Block>], i: usize) -> usize {
    let (mut pos, mut open) = (0, &[][..]);
    for (n, block) in blocks[..=i].iter().enumerate() {
        let shared = open
            .iter()
            .zip(&block.path)
            .take_while(|(a, b): &(&crate::Frame, &crate::Frame)| a.id() == b.id())
            .count();
        // Containers that end, and those that begin.
        pos += open.len() - shared + block.path.len() - shared;
        if n < i {
            pos += match block.kind {
                Kind::Rule => 1,
                _ => 2 + block.len(),
            };
        }
        open = &block.path;
    }
    pos + 1
}

/// The one change that turns `a` into `b`, for what was not made with steps.
pub(crate) fn between(a: &[Rc<Block>], b: &[Rc<Block>]) -> Option<Map> {
    let (old, new) = (from_blocks(a), from_blocks(b));
    let (from, mut was, mut is) = changed(&old, &new)?;
    // Where the same thing stands twice, the two ends may meet.
    let over = from.saturating_sub(was.min(is));
    (was, is) = (was + over, is + over);
    Some([(from, was - from, is - from), (0, 0, 0)])
}

/// Where the last of these changes that moved anything stands afterwards.
pub(crate) fn ranges(steps: &[Map]) -> Vec<(usize, usize)> {
    let moved = |map: &&Map| map.iter().any(|r| (r.1, r.2) != (0, 0));
    let Some(map) = steps.iter().rev().find(moved) else {
        return Vec::new();
    };
    let (mut old, mut new) = (0, 0);
    map.iter()
        .filter(|r| (r.1, r.2) != (0, 0))
        .map(|&(start, was, is)| {
            let from = start + new - old;
            (old, new) = (old + was, new + is);
            (from, from + is)
        })
        .collect()
}

/// Whether a change touches where the last one stands (`isAdjacentTo`).
pub(crate) fn adjacent(map: &Map, last: &[(usize, usize)]) -> bool {
    map.iter()
        .filter(|r| (r.1, r.2) != (0, 0))
        .any(|&(start, was, _)| last.iter().any(|&(a, b)| start <= b && start + was >= a))
}

/// The length of the document tree.
pub(crate) fn length(blocks: &[Rc<Block>]) -> usize {
    let last = blocks.len() - 1;
    let block = &blocks[last];
    // A rule is one place; other blocks end with their text and a closing one.
    let rest = match block.kind {
        Kind::Rule => 0,
        _ => block.len() + 1,
    };
    text_start(blocks, last) + rest + block.path.len()
}
