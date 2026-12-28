//! List items: splitting, lifting, sinking, turning lists on and off, and the list keymaps.

use super::*;

impl Cmd {
    pub(super) fn split_list_item(&mut self, item: Ty) -> bool {
        let (from, to) = (self.from(), self.to());
        let doc = self.tr.doc.clone();
        let (f, t) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
        let d = f.depth();
        if d < 2 || f.start(d) != t.start(t.depth()) || f.node(d - 1).ty != item {
            return false;
        }
        if f.parent().kids.is_empty() && f.node(d - 1).kids.len() == f.index_after(d - 1) {
            if d == 2 || f.node(d - 3).ty != item || f.index(d - 2) != f.node(d - 2).kids.len() - 1
            {
                return false;
            }
            let before = if f.index(d - 1) > 0 {
                1
            } else if f.index(d - 2) > 0 {
                2
            } else {
                3
            };
            let mut wrap = Vec::new();
            for level in (d - 3..=d - before).rev() {
                wrap = vec![f.node(level).copy(wrap)];
            }
            let after = if f.index_after(d - 1) < f.node(d - 2).kids.len() {
                1
            } else if f.index_after(d - 2) < f.node(d - 3).kids.len() {
                2
            } else {
                3
            };
            wrap.push(Node::of(item, vec![Node::new(Ty::Paragraph)]));
            let start = f.before(d - (before - 1));
            let end = f.after(d - after);
            self.tr
                .replace(start, end, &Slice::new(wrap, 4 - before, 0));
            let empty = places(self.doc(), false)
                .into_iter()
                .find(|s| s.0 > start && s.0 == s.1);
            if let Some((at, _)) = empty {
                self.caret(at);
            }
            return true;
        }
        let next = (to == f.end(d)).then(|| Node::new(Ty::Paragraph));
        let at_start = f.parent_offset() == 0 && f.index(d - 1) == 0;
        let item_start = f.before(d - 1);
        if from < to {
            self.tr.delete(from, to);
        }
        let mut trailing = Node::new(item);
        trailing.checked = at_start && f.node(d - 1).checked;
        let types = [Some(trailing), next];
        if !can_split(self.doc(), from, 2, &[]) {
            return false;
        }
        self.tr.split(from, 2, &types);
        if at_start {
            let id = node_at(self.doc(), item_start).map_or(0, |n| n.id);
            let mut first = Node::new(item);
            first.id = id;
            self.tr.set_markup(item_start, &first);
        }
        true
    }

    pub(super) fn item_range(&mut self, item: Ty) -> Option<Range> {
        let (from, to) = (self.from(), self.to());
        block_range(self.doc(), from, to, |n| {
            n.kids.first().is_some_and(|k| k.ty == item)
        })
    }

    pub(super) fn lift_list_item(&mut self, item: Ty) -> bool {
        let Some(range) = self.item_range(item) else {
            return false;
        };
        let doc = self.tr.doc.clone();
        let (f, t) = (
            Resolved::new(&doc, range.from),
            Resolved::new(&doc, range.to),
        );
        if range.depth == 0 {
            return false;
        }
        if f.node(range.depth - 1).ty == item {
            // Out to the list around.
            let end = range.end(&doc);
            let end_of_list = t.end(range.depth);
            let first = self.tr.steps.len();
            let mut range = range;
            if end < end_of_list {
                let list = f.node(range.depth).copy(Vec::new());
                let wrap = vec![Node::of(item, vec![list])];
                self.tr.around(
                    end - 1,
                    end_of_list,
                    end,
                    end_of_list,
                    &Slice::new(wrap, 1, 0),
                    1,
                );
                range.to = end_of_list;
            }
            let Some(target) = lift_target(self.doc(), &range) else {
                return false;
            };
            self.tr.lift(&range, target);
            let mapped = self.tr.steps[first..]
                .iter()
                .fold(end, |p, s| s.map(p, false));
            let after = mapped - 1;
            let at = self.at(after);
            if at
                .node_before()
                .zip(at.node_after())
                .is_some_and(|(a, b)| a.ty == b.ty)
                && can_join(self.doc(), after)
            {
                self.tr.join(after, 1);
            }
            return true;
        }
        self.lift_out_of_list(&range)
    }

    pub(super) fn lift_out_of_list(&mut self, range: &Range) -> bool {
        let doc = self.tr.doc.clone();
        let list = range.parent(&doc).clone();
        let (start_index, end_index) = (range.first(&doc), range.last(&doc));
        let (start, end) = (range.start(&doc), range.end(&doc));
        let first = self.tr.steps.len();
        // The items become one.
        let mut pos = end;
        for i in (start_index + 1..end_index).rev() {
            pos -= list.kids[i].size();
            self.tr.delete(pos - 1, pos + 1);
        }
        let now = Resolved::new(&self.tr.doc, start);
        let Some(item) = now.node_after() else {
            return false;
        };
        let mapped = self.tr.steps[first..]
            .iter()
            .fold(end, |p, s| s.map(p, true));
        if mapped != start + item.size() {
            return false;
        }
        let (at_start, at_end) = (start_index == 0, end_index == list.kids.len());
        let d = now.depth();
        let parent = now.node(d - 1);
        let index = now.index(d - 1);
        let mut replacement = item.kids.clone();
        if !at_end {
            replacement.push(list.clone());
        }
        if !can_replace(
            parent,
            index + usize::from(!at_start),
            index + 1,
            &replacement,
        ) {
            return false;
        }
        let from = now.pos;
        let to = from + item.size();
        let mut around = Vec::new();
        if !at_start {
            around.push(list.copy(Vec::new()));
        }
        let insert = around.len();
        if !at_end {
            let mut rest = list.copy(Vec::new());
            rest.id = 0;
            around.push(rest);
        }
        let slice = Slice::new(around, usize::from(!at_start), usize::from(!at_end));
        self.tr.around(
            from - usize::from(at_start),
            to + usize::from(at_end),
            from + 1,
            to - 1,
            &slice,
            insert,
        );
        true
    }

    pub(super) fn sink_list_item(&mut self, item: Ty) -> bool {
        let Some(range) = self.item_range(item) else {
            return false;
        };
        let doc = self.tr.doc.clone();
        let index = range.first(&doc);
        if index == 0 {
            return false;
        }
        let parent = range.parent(&doc);
        let before = &parent.kids[index - 1];
        if before.ty != item {
            return false;
        }
        let nested = before.kids.last().is_some_and(|k| k.ty == parent.ty);
        let inner = if nested {
            vec![Node::new(item)]
        } else {
            Vec::new()
        };
        let mut list = new_list(parent.ty);
        list.kids = inner;
        let slice = Slice::new(
            vec![Node::of(item, vec![list])],
            if nested { 3 } else { 1 },
            0,
        );
        let (start, end) = (range.start(&doc), range.end(&doc));
        self.tr.around(
            start - if nested { 3 } else { 1 },
            end,
            start,
            end,
            &slice,
            1,
        );
        true
    }

    /// `wrapInList`.
    pub(super) fn wrap_in_list(&mut self, list: Ty) -> bool {
        let Some(range) = self.block_range() else {
            return false;
        };
        let doc = self.tr.doc.clone();
        let (from, to) = (self.from(), self.to());
        let (f, t) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
        let mut range = range;
        let mut outer = range;
        let mut join = false;
        if range.depth >= 2 && f.node(range.depth - 1).ty.compatible(list) && range.first(&doc) == 0
        {
            // Under the item before.
            if f.index(range.depth - 1) == 0 {
                return false;
            }
            let insert = range.start(&doc) - 2;
            outer = Range {
                from: insert,
                to: insert,
                depth: range.depth,
            };
            if range.last(&doc) < range.parent(&doc).kids.len() {
                range.to = t.end(range.depth);
            }
            join = true;
        }
        let Some(wrap) = find_wrapping(&doc, &outer, list, &range) else {
            return false;
        };
        let (start, end) = (range.start(&doc), range.end(&doc));
        let deep = wrap.len();
        let found = wrap.iter().rposition(|&ty| ty == list).map_or(0, |i| i + 1);
        let mut content: Vec<Node> = Vec::new();
        for ty in wrap.into_iter().rev() {
            let mut node = if is_list(ty) {
                new_list(ty)
            } else {
                Node::new(ty)
            };
            node.kids = content;
            content = vec![node];
        }
        let join_size = if join { 2 } else { 0 };
        self.tr.around(
            start - join_size,
            end,
            start,
            end,
            &Slice::new(content, 0, 0),
            deep,
        );
        let split_depth = deep - found;
        let mut split_at = start + deep - join_size;
        let parent = range.parent(&doc);
        for (i, child) in parent.kids[range.first(&doc)..range.last(&doc)]
            .iter()
            .enumerate()
        {
            if i > 0 && can_split(self.doc(), split_at, split_depth, &[]) {
                self.tr.split(split_at, split_depth, &[]);
                split_at += 2 * split_depth;
            }
            split_at += child.size();
        }
        true
    }

    pub(super) fn join_list_back(&mut self, list: Ty) {
        if let Some((pos, _, _)) = self.parent(|ty| ty == list)
            && self.at(pos).node_before().is_some_and(|n| n.ty == list)
            && can_join(self.doc(), pos)
        {
            self.tr.join(pos, 1);
        }
    }

    pub(super) fn join_list_forward(&mut self, list: Ty) {
        if let Some((_, depth, _)) = self.parent(|ty| ty == list) {
            let from = self.from();
            let after = self.at(from).after(depth);
            if self.at(after).node_after().is_some_and(|n| n.ty == list)
                && can_join(self.doc(), after)
            {
                self.tr.join(after, 1);
            }
        }
    }

    pub(super) fn toggle_list(&mut self, list: Ty) {
        let item = if list == Ty::TaskList {
            Ty::TaskItem
        } else {
            Ty::Item
        };
        let Some(range) = self.block_range() else {
            return;
        };
        let around = self.parent(is_list);
        let end = size(&self.doc().kids);
        let whole = self.from() == 0
            && self.to() == end
            && self.doc().kids.len() == 1
            && is_list(self.doc().kids[0].ty);
        let inside = around.is_some_and(|(_, d, _)| range.depth >= 1 && range.depth <= d + 1);
        let current = around.map(|(pos, _, ty)| (pos, ty));
        let current = current.or_else(|| whole.then(|| (0, self.doc().kids[0].ty)));
        if (inside || whole)
            && let Some((pos, ty)) = current
        {
            if ty == list {
                if whole {
                    let last = self.doc().kids[0].size() - 1;
                    let (a, b) = (near(self.doc(), 1, false), near(self.doc(), last, true));
                    self.select(a, b);
                }
                self.lift_list_item(item);
                return;
            }
            let like = new_list(list);
            let fits = node_at(self.doc(), pos)
                .is_some_and(|n| n.kids.iter().enumerate().all(|(i, k)| list.takes(i, k.ty)));
            if fits {
                self.tr.set_markup(pos, &like);
                self.join_list_back(list);
                self.join_list_forward(list);
                return;
            }
        }
        let range = self.block_range().expect("a range");
        let inner = range;
        if find_wrapping(self.doc(), &range, list, &inner).is_none() {
            self.clear_nodes();
        }
        self.wrap_in_list(list);
        self.join_list_back(list);
        self.join_list_forward(list);
    }

    /// `hoistBranchingNestedList`: Delete before a nested list whose items have their own.
    pub(super) fn hoist(&mut self, item: Ty) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let at = self.at(pos);
        if at.parent_offset() < size(&at.parent().kids) {
            return false;
        }
        let Some(d) = (1..=at.depth()).rev().find(|&d| at.node(d).ty == item) else {
            return false;
        };
        let Some(next) = at.node(d).kids.get(at.index(d) + 1) else {
            return false;
        };
        let list = if item == Ty::TaskItem {
            next.ty == Ty::TaskList
        } else {
            matches!(next.ty, Ty::Bullet | Ty::Ordered)
        };
        if !list || !next.kids.iter().any(|k| k.ty == item && k.kids.len() > 1) {
            return false;
        }
        let nested = at.after(at.depth());
        let Some(after) = self.at(nested).node_after() else {
            return false;
        };
        let insert = at.after(d);
        self.tr.delete(nested, nested + after.size());
        let insert = self.tr.steps.last().expect("a step").map(insert, true);
        self.tr
            .replace(insert, insert, &Slice::new(after.kids, 0, 0));
        self.caret(pos);
        true
    }

    /// TipTap's list keymap for Delete at the end of an item.
    pub(super) fn list_delete(&mut self, item: Ty) -> bool {
        let (from, to) = (self.from(), self.to());
        // All of the selection in such items, however deep they stand.
        let held = self.active(|n| n.ty == item);
        let at = self.at(from);
        let Some(d) = (1..=at.depth()).rev().find(|&d| at.node(d).ty == item) else {
            return false;
        };
        // The old keymap asks where the selection's anchor is, not where it starts, and whether
        // the items hold all of it.
        let end = self.anchor + 1 == at.end(d);
        if !end || (from < to && to <= at.end(at.depth())) || !held {
            return false;
        }
        // The old editor looks four places on for the next list.
        let start = from - (at.depth() - d);
        let next_depth = Some(start + 4)
            .filter(|&p| p <= size(&self.doc().kids))
            .map(|p| {
                let at = self.at(p);
                (1..=at.depth())
                    .rev()
                    .find(|&d| at.node(d).ty == item)
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        if next_depth > d {
            let there = near(self.doc(), (from + 4).min(size(&self.doc().kids)), false);
            self.caret(there);
            // A chain keeps what it changed, and its keys are passed on if any part failed.
            let lifted = self.active(|n| n.ty == item) && self.lift();
            return self.join_backward() && lifted;
        }
        if next_depth > 0 && next_depth < d {
            let forward = self.join_forward();
            return self.join_backward() && forward;
        }
        let Some(point) = join_point(self.doc(), from, 1) else {
            return false;
        };
        let at = self.at(point);
        // Both pairs have to join: the old join throws otherwise, and changes nothing.
        let joins = at.node_before().zip(at.node_after()).is_some_and(|(a, b)| {
            let (Some(last), Some(first)) = (a.kids.last(), b.kids.first()) else {
                return false;
            };
            let inner = [&last.kids[..], &first.kids[..]].concat();
            let outer = [&a.kids[..], &b.kids[1..]].concat();
            !a.ty.isolating()
                && !b.ty.isolating()
                && first.ty.compatible(last.ty)
                && valid(last.ty, &inner)
                && valid(a.ty, &outer)
        });
        if !joins {
            return false;
        }
        self.tr.join(point, 2);
        true
    }

    /// TipTap's list keymap for Backspace.
    pub(super) fn list_backspace(&mut self, item: Ty) -> bool {
        let (from, to) = (self.from(), self.to());
        if from < to {
            return false;
        }
        let in_item = self.active(|n| n.ty == item);
        let at = self.at(from);
        if !in_item {
            let lists: &[Ty] = if item == Ty::TaskItem {
                &[Ty::TaskList]
            } else {
                &[Ty::Bullet, Ty::Ordered]
            };
            let before = Resolved::new(&self.tr.doc, from.saturating_sub(2));
            if at.depth() == 0 || !lists.contains(&before.parent().ty) {
                return false;
            }
            // The line moves into the last item of the list before it, and joins its text.
            let (start, end) = (at.before(at.depth()), at.after(at.depth()));
            let list = Resolved::new(&self.tr.doc, start - 1);
            let mut last = None;
            let begin = list.start(list.depth());
            between(
                list.parent(),
                0,
                size(&list.parent().kids),
                &mut |node, pos| {
                    if node.ty == item {
                        last = Some(pos);
                    }
                    true
                },
            );
            let Some(last) = last else {
                return false;
            };
            let inside = Resolved::new(&self.tr.doc, begin + last + 1);
            let target = inside.end(inside.depth());
            let block = at.parent().clone();
            let first = self.tr.steps.len();
            self.tr.delete_range(start, end);
            let target = self.tr.steps[first..]
                .iter()
                .fold(target, |p, s| s.map(p, true));
            self.tr
                .replace(target, target, &Slice::new(vec![block], 0, 0));
            self.caret_near(target - 1, true);
            self.join_forward();
            return true;
        }
        if at.parent_offset() > 0 || at.depth() < 1 {
            return false;
        }
        let d = at.depth() - 1;
        if at.node(d).ty != item || at.index(d) != 0 {
            return false;
        }
        self.lift_list_item(item)
    }

    /// Tab or Shift+Tab outside tables.
    pub fn tab(&mut self, back: bool) -> bool {
        if !back {
            for item in [Ty::Item, Ty::TaskItem] {
                if self.move_into_list(item) {
                    return true;
                }
            }
            // The task item's keys come first, even in a plain list inside one.
            return self.sink_list_item(Ty::TaskItem) || self.sink_list_item(Ty::Item);
        }
        self.lift_list_item(Ty::TaskItem) || self.lift_list_item(Ty::Item)
    }

    /// The list keymap's Tab: a line after a list goes into its last item.
    pub(super) fn move_into_list(&mut self, item: Ty) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let doc = self.tr.doc.clone();
        let at = Resolved::new(&doc, pos);
        let d = at.depth();
        if at.parent_offset() > 0 || d == 0 || (1..=d).any(|i| at.node(i).ty == item) {
            return false;
        }
        let Some(previous) = at
            .index(d - 1)
            .checked_sub(1)
            .map(|i| &at.node(d - 1).kids[i])
        else {
            return false;
        };
        let lists: &[Ty] = if item == Ty::TaskItem {
            &[Ty::TaskList]
        } else {
            &[Ty::Bullet, Ty::Ordered]
        };
        let Some(last) = previous
            .kids
            .last()
            .filter(|_| lists.contains(&previous.ty))
        else {
            return false;
        };
        let block = at.parent().clone();
        let n = last.kids.len();
        if last.ty != item || !can_replace(last, n, n, std::slice::from_ref(&block)) {
            return false;
        }
        let (start, end) = (at.before(d), at.after(d));
        self.tr.delete(start, end);
        self.tr
            .replace(start - 2, start - 2, &Slice::new(vec![block], 0, 0));
        self.caret(start - 1);
        true
    }
}
