//! Backspace and Delete: joining blocks, and what stands in the way of it.

use super::*;

impl Cmd {
    /// `deleteSelection`.
    pub fn delete_selection(&mut self) -> bool {
        if self.empty() {
            return false;
        }
        let (from, to) = (self.from(), self.to());
        self.tr.delete_range(from, to);
        let at = self.tr.steps[self.seen..]
            .iter()
            .fold(from, |p, s| s.map(p, true));
        self.caret_near(at, false);
        true
    }

    pub(super) fn cut_before(&self, pos: usize) -> Option<usize> {
        let at = self.at(pos);
        if at.parent().ty.isolating() {
            return None;
        }
        for d in (0..at.depth()).rev() {
            if at.index(d) > 0 {
                return Some(at.before(d + 1));
            }
            if at.node(d).ty.isolating() {
                break;
            }
        }
        None
    }

    pub(super) fn cut_after(&self, pos: usize) -> Option<usize> {
        let at = self.at(pos);
        if at.parent().ty.isolating() {
            return None;
        }
        for d in (0..at.depth()).rev() {
            if at.index(d) + 1 < at.node(d).kids.len() {
                return Some(at.after(d + 1));
            }
            if at.node(d).ty.isolating() {
                break;
            }
        }
        None
    }

    /// Deletes where that makes the document smaller.
    pub(super) fn shrink(&mut self, from: usize, to: usize) -> bool {
        let mut tried = Tr::new(self.tr.doc.clone());
        tried.delete(from, to);
        let shrinks = size(&tried.doc.kids) < size(&self.tr.doc.kids);
        if shrinks {
            self.tr.delete(from, to);
        }
        shrinks
    }

    pub(super) fn join_backward(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        if self.at(pos).parent_offset() > 0 {
            return false;
        }
        let Some(cut) = self.cut_before(pos) else {
            let range = block_range(self.doc(), pos, pos, |_| true);
            return self.lift_range(range);
        };
        let before = self.at(cut).node_before().expect("a node before the cut");
        if self.delete_barrier(cut, true) {
            return true;
        }
        let at = Resolved::new(&self.tr.doc, pos);
        let (depth, empty) = (at.depth(), at.parent().kids.is_empty());
        if empty {
            let ends: Vec<(usize, usize, usize)> = (1..=depth)
                .rev()
                .map(|d| (at.before(d), at.after(d), at.node(d - 1).kids.len()))
                .collect();
            let into_text = textblock_at(&before, false, false);
            for (i, &(from, to, siblings)) in ends.iter().enumerate() {
                if self.shrink(from, to) {
                    let at = self.tr.steps.last().expect("a step").map(cut, false);
                    if into_text {
                        let found = self.find_from(at, true);
                        self.select_found(found);
                    } else {
                        let node = cut - before.size();
                        self.caret(node);
                        self.node = Some(node);
                    }
                    return true;
                }
                if i + 1 == ends.len() || siblings > 1 {
                    break;
                }
            }
        }
        if before.ty.leaf() && self.at(cut).depth() + 1 == depth {
            self.tr.delete(cut - before.size(), cut);
            return true;
        }
        false
    }

    pub(super) fn join_forward(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let at = self.at(pos);
        if at.parent_offset() < size(&at.parent().kids) {
            return false;
        }
        let Some(cut) = self.cut_after(pos) else {
            return false;
        };
        let after = self.at(cut).node_after().expect("a node after the cut");
        if self.delete_barrier(cut, false) {
            return true;
        }
        let at = Resolved::new(&self.tr.doc, pos);
        let (depth, empty) = (at.depth(), at.parent().kids.is_empty());
        if empty {
            let (from, to) = (at.before(depth), at.after(depth));
            if self.shrink(from, to) {
                let at = self.tr.steps.last().expect("a step").map(cut, true);
                if textblock_at(&after, true, false) {
                    let found = self.find_from(at, false);
                    self.select_found(found);
                } else {
                    self.caret(at);
                    self.node = Some(at);
                }
                return true;
            }
        }
        if after.ty.leaf() && self.at(cut).depth() + 1 == depth {
            self.tr.delete(cut, cut + after.size());
            return true;
        }
        false
    }

    pub(super) fn join_maybe_clear(&mut self, cut: usize) -> bool {
        let at = self.at(cut);
        let index = at.index(at.depth());
        let (Some(before), Some(after)) = (at.node_before(), at.node_after()) else {
            return false;
        };
        if before.ty.leaf() || !before.ty.compatible(after.ty) {
            return false;
        }
        if before.kids.is_empty() && can_replace(at.parent(), index - 1, index, &[]) {
            self.tr.delete(cut - before.size(), cut);
            return true;
        }
        if !can_replace(at.parent(), index, index + 1, &[])
            || !(after.ty.textblock() || can_join(self.doc(), cut))
        {
            return false;
        }
        self.tr.join(cut, 1);
        true
    }

    /// `deleteBarrier`: what stands between two nodes is taken down, one way or another.
    pub(super) fn delete_barrier(&mut self, cut: usize, back: bool) -> bool {
        let at = self.at(cut);
        let index = at.index(at.depth());
        let (before, after) = (
            at.node_before().expect("before the cut"),
            at.node_after().expect("after the cut"),
        );
        let depth = at.depth();
        let isolated = before.ty.isolating() || after.ty.isolating();
        let can_delete_after = !isolated && can_replace(at.parent(), index, index + 1, &[]);
        if !isolated && self.join_maybe_clear(cut) {
            return true;
        }
        // The node after moves into the one before.
        if can_delete_after
            && !before.ty.leaf()
            && let Some(around) = before.ty.wrapping(before.kids.len(), after.ty)
        {
            let end = cut + after.size();
            let deep = around.len();
            let mut wrap = Vec::new();
            for ty in around.into_iter().rev() {
                wrap = vec![Node::of(ty, wrap)];
            }
            let wrap = vec![before.copy(wrap)];
            self.tr
                .around(cut - 1, end, cut, end, &Slice::new(wrap, 1, 0), deep);
            let join_at = end + 2 * deep;
            if self
                .at(join_at)
                .node_after()
                .is_some_and(|n| n.ty == before.ty)
                && can_join(self.doc(), join_at)
            {
                self.tr.join(join_at, 1);
            }
            return true;
        }
        let selected = !(after.ty.isolating() || (!back && isolated));
        if let Some((found, false)) = selected.then(|| self.find_from(cut, false)).flatten() {
            let range = block_range(self.doc(), found, found, |_| true);
            if let Some(range) = range
                && let Some(target) = lift_target(self.doc(), &range)
                && target >= depth
            {
                self.tr.lift(&range, target);
                return true;
            }
        }
        if can_delete_after
            && textblock_at(&after, true, true)
            && textblock_at(&before, false, false)
        {
            let mut wrap = vec![&before];
            while let Some(last) = wrap.last().filter(|n| !n.ty.textblock()) {
                wrap.push(last.kids.last().expect("a child"));
            }
            let holder = *wrap.last().expect("a node");
            let mut text = &after;
            let mut after_depth = 1;
            while !text.ty.textblock() {
                text = &text.kids[0];
                after_depth += 1;
            }
            let n = holder.kids.len();
            if can_replace(holder, n, n, &text.kids) {
                let mut end = Vec::new();
                for node in wrap.iter().rev() {
                    end = vec![node.copy(end)];
                }
                let to = cut + after.size();
                let slice = Slice::new(end, wrap.len(), 0);
                self.tr.around(
                    cut - wrap.len(),
                    to,
                    cut + after_depth,
                    to - after_depth,
                    &slice,
                    0,
                );
                return true;
            }
        }
        false
    }

    pub(super) fn select_node_backward(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        if self.at(pos).parent_offset() > 0 {
            return false;
        }
        let Some(cut) = self.cut_before(pos) else {
            return false;
        };
        let Some(node) = self.at(cut).node_before() else {
            return false;
        };
        self.caret(cut - node.size());
        self.node = Some(cut - node.size());
        true
    }

    pub(super) fn select_node_forward(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let at = self.at(pos);
        if at.parent_offset() < size(&at.parent().kids) {
            return false;
        }
        let Some(cut) = self.cut_after(pos) else {
            return false;
        };
        self.caret(cut);
        self.node = Some(cut);
        true
    }

    pub(super) fn delete_current_node(&mut self) -> bool {
        let head = self.from();
        let at = self.at(head);
        if !at.parent().kids.is_empty() {
            return false;
        }
        let ty = at.parent().ty;
        let Some(d) = (1..=at.depth()).rev().find(|&d| at.node(d).ty == ty) else {
            return false;
        };
        let (from, to) = (at.before(d), at.after(d));
        self.tr.delete(from, to);
        true
    }

    /// TipTap's Backspace at the start of a line in or after a quote.
    pub(super) fn quote_backspace(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let doc = self.tr.doc.clone();
        let at = Resolved::new(&doc, pos);
        let d = at.depth();
        if at.parent_offset() > 0 || d == 0 {
            return false;
        }
        let parent = at.node(d - 1);
        let index = at.index(d - 1);
        if index == 0 {
            return false;
        }
        if parent.ty == Ty::Quote {
            return self.lift();
        }
        let previous = &parent.kids[index - 1];
        if previous.ty != Ty::Quote || !previous.kids.last().is_some_and(|k| k.ty.textblock()) {
            return false;
        }
        let target = at.before(d) - 2;
        let content = at.parent().kids.clone();
        let len = size(&content);
        self.tr
            .replace(target, at.after(d), &Slice::new(content, 0, 0));
        self.caret(target + len);
        true
    }

    pub fn backspace(&mut self, chord: Chord) -> bool {
        if chord != Chord::Other {
            // Both kinds of item have their turn.
            let item = self.list_backspace(Ty::Item);
            let task = self.list_backspace(Ty::TaskItem);
            if item || task {
                return true;
            }
        }
        if chord == Chord::Plain {
            let code = self.cursor().filter(|&p| {
                let at = self.at(p);
                at.parent().ty == Ty::Code && (p == 1 || at.parent().kids.is_empty())
            });
            if code.is_some() {
                return self.clear_nodes();
            }
        }
        if chord == Chord::Plain && self.quote_backspace() {
            return true;
        }
        let at_start = self.cursor().is_some_and(|p| {
            let at = self.at(p);
            p == 1 && at.parent().kids.is_empty() && at.parent().ty != Ty::Paragraph
        });
        if at_start {
            return self.clear_nodes();
        }
        self.delete_selection() || self.join_backward() || self.select_node_backward()
    }

    pub fn delete(&mut self, chord: Chord) -> bool {
        if chord != Chord::Other {
            if self.hoist(Ty::Item) || self.hoist(Ty::TaskItem) {
                return true;
            }
            let item = self.list_delete(Ty::Item);
            let task = self.list_delete(Ty::TaskItem);
            if item || task {
                return true;
            }
        }
        self.delete_selection()
            || self.delete_current_node()
            || self.join_forward()
            || self.select_node_forward()
    }
}
