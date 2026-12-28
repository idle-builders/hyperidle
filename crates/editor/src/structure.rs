//! `prosemirror-transform`'s steps that change the shape of the tree (lift, wrap, split, join,
//! change of kind) and the checks that say whether they can.

use crate::transform::{Resolved, Slice, Tr, can_replace};
use crate::tree::{Node, Ty, append, size};

/// Whole children of one node: those the range from `from` to `to` touches, `depth` deep.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Range {
    pub from: usize,
    pub to: usize,
    pub depth: usize,
}

impl Range {
    pub fn start(&self, doc: &Node) -> usize {
        Resolved::new(doc, self.from).before(self.depth + 1)
    }
    pub fn end(&self, doc: &Node) -> usize {
        Resolved::new(doc, self.to).after(self.depth + 1)
    }
    pub fn first(&self, doc: &Node) -> usize {
        Resolved::new(doc, self.from).index(self.depth)
    }
    pub fn last(&self, doc: &Node) -> usize {
        Resolved::new(doc, self.to).index_after(self.depth)
    }
    pub fn parent<'a>(&self, doc: &'a Node) -> &'a Node {
        Resolved::new(doc, self.from).node(self.depth)
    }
}

/// `$from.blockRange($to, pred)`.
pub(crate) fn block_range(
    doc: &Node,
    from: usize,
    to: usize,
    pred: impl Fn(&Node) -> bool,
) -> Option<Range> {
    let (from, to) = (from.min(to), from.max(to));
    let at = Resolved::new(doc, from);
    let inline = at.parent().ty.textblock() || from == to;
    let mut depth = at.depth().checked_sub(usize::from(inline))?;
    loop {
        if to <= at.end(depth) && pred(at.node(depth)) {
            return Some(Range { from, to, depth });
        }
        depth = depth.checked_sub(1)?;
    }
}

/// Whether `ty` may hold exactly these.
pub(crate) fn valid(ty: Ty, kids: &[Node]) -> bool {
    kids.iter().enumerate().all(|(i, k)| ty.takes(i, k.ty))
        && !(ty.needs_child() && kids.is_empty())
}

pub(crate) fn can_replace_with(parent: &Node, from: usize, to: usize, ty: Ty) -> bool {
    can_replace(parent, from, to, &[Node::new(ty)])
}

/// The node that starts at `pos`.
pub(crate) fn node_at(doc: &Node, pos: usize) -> Option<Node> {
    Resolved::new(doc, pos).node_after()
}

/// Calls `f` with each node from `from` to `to` and where it starts; `false` skips its insides.
pub(crate) fn between(
    doc: &Node,
    from: usize,
    to: usize,
    f: &mut impl FnMut(&Node, usize) -> bool,
) {
    fn visit(
        node: &Node,
        start: usize,
        from: usize,
        to: usize,
        f: &mut impl FnMut(&Node, usize) -> bool,
    ) {
        let mut at = start;
        for k in &node.kids {
            let end = at + k.size();
            if end > from && at < to && f(k, at) {
                visit(k, at + 1, from, to, f);
            }
            at = end;
        }
    }
    visit(doc, 0, from, to, f);
}

pub(crate) fn lift_target(doc: &Node, range: &Range) -> Option<usize> {
    let (from, to) = (Resolved::new(doc, range.from), Resolved::new(doc, range.to));
    let parent = from.node(range.depth);
    let content = &parent.kids[from.index(range.depth)..to.index_after(range.depth)];
    let (mut before, mut after) = (0, 0);
    let mut depth = range.depth;
    loop {
        let node = from.node(depth);
        let index = from.index(depth) + before;
        let end = to.index_after(depth) - after;
        if depth < range.depth && can_replace(node, index, end, content) {
            return Some(depth);
        }
        let n = node.kids.len();
        let cut = (index == 0 || can_replace(node, index, n, &[]))
            && (end == n || can_replace(node, 0, end, &[]));
        if depth == 0 || node.ty.isolating() || !cut {
            return None;
        }
        before = usize::from(index > 0);
        after = usize::from(end < n);
        depth -= 1;
    }
}

impl Tr {
    /// Takes the range out of the nodes around it, down to depth `target`.
    pub fn lift(&mut self, range: &Range, target: usize) {
        let doc = self.doc.clone();
        let (from, to) = (
            Resolved::new(&doc, range.from),
            Resolved::new(&doc, range.to),
        );
        let gap_from = from.before(range.depth + 1);
        let gap_to = to.after(range.depth + 1);
        let (mut start, mut end) = (gap_from, gap_to);
        let (mut before, mut open_start): (Vec<Node>, usize) = (Vec::new(), 0);
        let mut splitting = false;
        for d in (target + 1..=range.depth).rev() {
            if splitting || from.index(d) > 0 {
                splitting = true;
                before = vec![from.node(d).copy(before)];
                open_start += 1;
            } else {
                start -= 1;
            }
        }
        let (mut after, mut open_end): (Vec<Node>, usize) = (Vec::new(), 0);
        splitting = false;
        for d in (target + 1..=range.depth).rev() {
            if splitting || to.after(d + 1) < to.end(d) {
                splitting = true;
                after = vec![to.node(d).copy(after)];
                open_end += 1;
            } else {
                end += 1;
            }
        }
        let insert = size(&before) - open_start;
        before.extend(after);
        let slice = Slice::new(before, open_start, open_end);
        self.around(start, end, gap_from, gap_to, &slice, insert);
    }

    /// Puts the range inside `wrappers`, outermost first.
    pub fn wrap(&mut self, range: &Range, wrappers: Vec<Node>) {
        let deep = wrappers.len();
        let mut content: Vec<Node> = Vec::new();
        for mut wrapper in wrappers.into_iter().rev() {
            wrapper.kids = content;
            content = vec![wrapper];
        }
        let (start, end) = (range.start(&self.doc), range.end(&self.doc));
        let slice = Slice::new(content, 0, 0);
        self.around(start, end, start, end, &slice, deep);
    }

    /// Gives the node at `pos` the kind and attributes of `like`, with what it holds.
    pub fn set_markup(&mut self, pos: usize, like: &Node) {
        self.put(pos, like, false);
        self.marked_up(pos);
    }

    /// A change of kind moves nothing; its place is the node's two ends.
    fn marked_up(&mut self, pos: usize) {
        if let Some(node) = node_at(&self.doc, pos) {
            self.ends(pos, pos + node.size());
        }
    }

    fn put(&mut self, pos: usize, like: &Node, converting: bool) {
        let Some(node) = node_at(&self.doc, pos) else {
            return;
        };
        let mut new = like.copy(node.kids.clone());
        new.id = node.id;
        if converting {
            convert(&mut new);
        } else if new.ty != Ty::Code && node.ty == Ty::Code {
            // Code's newlines stay newlines in the text.
            for k in &mut new.kids {
                k.marks.soft = k.text.contains('\n');
            }
        }
        fn put(node: &mut Node, pos: usize, new: Node) {
            let mut at = 0;
            for k in &mut node.kids {
                let end = at + k.size();
                if pos == at {
                    *k = new;
                    return;
                }
                if pos < end {
                    return put(k, pos - at - 1, new);
                }
                at = end;
            }
        }
        put(&mut self.doc, pos, new);
    }

    /// Splits `depth` nodes at `pos`. The later halves take the kinds in `types`, outermost first.
    pub fn split(&mut self, pos: usize, depth: usize, types: &[Option<Node>]) {
        let doc = self.doc.clone();
        let at = Resolved::new(&doc, pos);
        let (mut before, mut after): (Vec<Node>, Vec<Node>) = (Vec::new(), Vec::new());
        for i in (0..depth).rev() {
            let node = at.node(at.depth() - (depth - 1 - i));
            before = vec![node.copy(before)];
            let mut next = match types.get(i).and_then(Option::as_ref) {
                Some(like) => like.copy(after),
                None => node.copy(after),
            };
            next.id = 0;
            after = vec![next];
        }
        before.extend(after);
        self.plain(pos, pos, &Slice::new(before, depth, depth));
    }

    pub fn join(&mut self, pos: usize, depth: usize) {
        self.plain(pos - depth, pos + depth, &Slice::default());
        let at = Resolved::new(&self.doc, pos - depth);
        if at.parent().ty.textblock() {
            let (before, like) = (at.before(at.depth()), at.parent().copy(Vec::new()));
            self.put(before, &like, true);
        }
    }

    /// Makes the textblocks from `from` to `to` the kind of `like` where their parents take it.
    pub fn set_block_type(&mut self, from: usize, to: usize, like: &Node) {
        let mut found = Vec::new();
        between(&self.doc, from, to, &mut |node, pos| {
            if node.ty.textblock() && !node.same_markup(like) {
                found.push(pos);
            }
            !node.ty.textblock()
        });
        for pos in found {
            if can_change(&self.doc, pos, like.ty) {
                let Some(node) = node_at(&self.doc, pos) else {
                    continue;
                };
                let code = node.ty == Ty::Code;
                // The old editor's steps, in its order: undo groups by the first and the last.
                // Line breaks and newlines take each other's place, a step for each.
                let breaks = if (like.ty == Ty::Code) == code {
                    Vec::new()
                } else {
                    line_breaks(&node, pos)
                };
                if like.ty == Ty::Code {
                    self.note_each(&breaks);
                    if node.kids.iter().any(|k| k.marks != Default::default()) {
                        self.note_marks();
                    }
                }
                self.put(pos, like, true);
                self.marked_up(pos);
                if code {
                    self.note_each(&breaks);
                }
            }
        }
    }

    fn note_each(&mut self, places: &[usize]) {
        for &at in places {
            self.note(at, at + 1, 1);
        }
    }
}

/// Where the line breaks and newlines of the textblock at `pos` stand.
fn line_breaks(node: &Node, pos: usize) -> Vec<usize> {
    let (mut at, mut places) = (pos + 1, Vec::new());
    for k in &node.kids {
        match k.ty {
            Ty::Break => places.push(at),
            _ => places.extend(k.text.match_indices('\n').map(|m| at + m.0)),
        }
        at += k.size();
    }
    places
}

pub(crate) fn can_change(doc: &Node, pos: usize, ty: Ty) -> bool {
    let at = Resolved::new(doc, pos);
    let index = at.index(at.depth());
    can_replace_with(at.parent(), index, index + 1, ty)
}

/// What a textblock cannot hold becomes what it can: code takes only plain text, the others have
/// a line break where code has a newline. No position moves.
pub(crate) fn convert(block: &mut Node) {
    let code = block.ty == Ty::Code;
    let mut kids = Vec::new();
    for k in std::mem::take(&mut block.kids) {
        if code {
            let text = if k.ty == Ty::Break { "\n" } else { &k.text };
            kids = append(kids, [Node::text(text, Default::default())]);
        } else if k.ty == Ty::Text && k.text.contains('\n') {
            for (i, part) in k.text.split('\n').enumerate() {
                if i > 0 {
                    kids.push(Node::new(Ty::Break));
                }
                kids = append(kids, [Node::text(part, k.marks.clone())]);
            }
        } else {
            kids = append(kids, [k]);
        }
    }
    block.kids = kids;
}

pub(crate) fn can_split(doc: &Node, pos: usize, depth: usize, types: &[Option<Node>]) -> bool {
    let at = Resolved::new(doc, pos);
    let Some(base) = at.depth().checked_sub(depth) else {
        return false;
    };
    let parent = at.parent();
    let index = at.index(at.depth());
    let inner = types.last().and_then(Option::as_ref).unwrap_or(parent);
    let rest = crate::tree::cut(&parent.kids, at.parent_offset(), size(&parent.kids));
    if parent.ty.isolating()
        || !can_replace(parent, index, parent.kids.len(), &[])
        || !valid(inner.ty, &rest)
    {
        return false;
    }
    let mut d = at.depth();
    let mut i = depth as isize - 2;
    while d > base + 1 {
        d -= 1;
        let node = at.node(d);
        let index = at.index(d);
        if node.ty.isolating() {
            return false;
        }
        let mut rest = node.kids[index..].to_vec();
        let over = |i: isize| usize::try_from(i).ok().and_then(|i| types.get(i)?.clone());
        if let Some(first) = over(i + 1) {
            rest[0] = first;
        }
        let after = over(i).map_or(node.ty, |n| n.ty);
        if !can_replace(node, index + 1, node.kids.len(), &[]) || !valid(after, &rest) {
            return false;
        }
        i -= 1;
    }
    let index = at.index_after(base);
    let ty = types
        .first()
        .and_then(Option::as_ref)
        .map_or_else(|| at.node(base + 1).ty, |n| n.ty);
    can_replace_with(at.node(base), index, index, ty)
}

fn joinable(before: Option<&Node>, after: Option<&Node>) -> bool {
    let (Some(a), Some(b)) = (before, after) else {
        return false;
    };
    !a.ty.leaf() && a.ty.compatible(b.ty) && can_replace(a, a.kids.len(), a.kids.len(), &b.kids)
}

pub(crate) fn can_join(doc: &Node, pos: usize) -> bool {
    let at = Resolved::new(doc, pos);
    let index = at.index(at.depth());
    joinable(at.node_before().as_ref(), at.node_after().as_ref())
        && can_replace(at.parent(), index, index + 1, &[])
}

/// The nearest place at or around `pos`, towards `dir`, where two nodes can be joined.
pub(crate) fn join_point(doc: &Node, pos: usize, dir: isize) -> Option<usize> {
    let at = Resolved::new(doc, pos);
    let mut pos = pos;
    let mut d = at.depth();
    loop {
        let mut index = at.index(d);
        let (before, after) = if d == at.depth() {
            (at.node_before(), at.node_after())
        } else if dir > 0 {
            index += 1;
            (
                Some(at.node(d + 1).clone()),
                at.node(d).kids.get(index).cloned(),
            )
        } else {
            let before = index.checked_sub(1).and_then(|i| at.node(d).kids.get(i));
            (before.cloned(), Some(at.node(d + 1).clone()))
        };
        if before.as_ref().is_some_and(|b| !b.ty.textblock())
            && joinable(before.as_ref(), after.as_ref())
            && can_replace(at.node(d), index, index + 1, &[])
        {
            return Some(pos);
        }
        if d == 0 {
            return None;
        }
        pos = if dir < 0 { at.before(d) } else { at.after(d) };
        d -= 1;
    }
}

/// `findWrapping`: the nodes to put around `range` so that it stands in a `ty`, with `inner`
/// saying which children go in.
pub(crate) fn find_wrapping(doc: &Node, range: &Range, ty: Ty, inner: &Range) -> Option<Vec<Ty>> {
    let parent = range.parent(doc);
    let (first, last) = (range.first(doc), range.last(doc));
    let mut around = parent.ty.wrapping(first, ty)?;
    let outer = around.first().copied().unwrap_or(ty);
    if !can_replace_with(parent, first, last, outer) {
        return None;
    }
    let parent = inner.parent(doc);
    let (first, last) = (inner.first(doc), inner.last(doc));
    let inside = ty.wrapping(0, parent.kids[first].ty)?;
    let holder = inside.last().copied().unwrap_or(ty);
    if !valid(holder, &parent.kids[first..last]) {
        return None;
    }
    around.push(ty);
    around.extend(inside);
    Some(around)
}
