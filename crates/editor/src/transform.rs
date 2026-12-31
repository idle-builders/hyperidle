//! ProseMirror's replacing: positions, open slices, how a slice is fitted into a gap
//! (`prosemirror-model`'s `replace` and `prosemirror-transform`'s `Fitter` and `replaceRange`).

use crate::tree::{Node, Ty, add, append, cut, size};

/// Content whose first and last nodes are open `open_start` and `open_end` levels deep.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slice {
    pub content: Vec<Node>,
    pub open_start: usize,
    pub open_end: usize,
}

impl Slice {
    pub fn new(content: Vec<Node>, open_start: usize, open_end: usize) -> Slice {
        Slice {
            content,
            open_start,
            open_end,
        }
    }

    pub fn size(&self) -> usize {
        size(&self.content) - self.open_start - self.open_end
    }

    /// As open at both ends as the content allows.
    pub fn max_open(content: Vec<Node>) -> Slice {
        let start = max_open(&content, true);
        let end = max_open(&content, false);
        Slice::new(content, start, end)
    }
}

fn max_open(content: &[Node], first: bool) -> usize {
    let mut at = content;
    let mut n = 0;
    while let Some(node) = if first { at.first() } else { at.last() } {
        if node.ty.leaf() {
            break;
        }
        n += 1;
        at = &node.kids;
    }
    n
}

/// A position resolved: for each depth, the node, the child index there and where its content
/// starts.
pub(crate) struct Resolved<'a> {
    pub pos: usize,
    path: Vec<(&'a Node, usize, usize)>,
}

impl<'a> Resolved<'a> {
    pub fn new(doc: &'a Node, pos: usize) -> Self {
        let mut path = Vec::new();
        let (mut node, mut start) = (doc, 0);
        loop {
            let mut at = start;
            let mut index = 0;
            let mut inside = None;
            for k in &node.kids {
                let end = at + k.size();
                if pos < end {
                    if pos > at && !k.ty.leaf() {
                        inside = Some((k, at + 1));
                    }
                    break;
                }
                at = end;
                index += 1;
            }
            path.push((node, index, start));
            match inside {
                Some((k, s)) => (node, start) = (k, s),
                None => break,
            }
        }
        Resolved { pos, path }
    }

    pub fn depth(&self) -> usize {
        self.path.len() - 1
    }
    pub fn node(&self, d: usize) -> &'a Node {
        self.path[d].0
    }
    pub fn parent(&self) -> &'a Node {
        self.node(self.depth())
    }
    pub fn index(&self, d: usize) -> usize {
        self.path[d].1
    }
    /// The index of the child after the position at this depth.
    pub fn index_after(&self, d: usize) -> usize {
        let inside = d == self.depth() && self.text_offset() == 0;
        self.path[d].1 + usize::from(!inside)
    }
    pub fn start(&self, d: usize) -> usize {
        self.path[d].2
    }
    pub fn end(&self, d: usize) -> usize {
        self.start(d) + size(&self.node(d).kids)
    }
    /// Just below the position's own depth, this is the position.
    pub fn before(&self, d: usize) -> usize {
        if d > self.depth() {
            self.pos
        } else {
            self.start(d) - 1
        }
    }
    pub fn after(&self, d: usize) -> usize {
        if d > self.depth() {
            self.pos
        } else {
            self.end(d) + 1
        }
    }
    pub fn parent_offset(&self) -> usize {
        self.pos - self.start(self.depth())
    }
    fn text_offset(&self) -> usize {
        let mut at = self.start(self.depth());
        for k in &self.parent().kids {
            if self.pos < at + k.size() {
                return self.pos - at;
            }
            at += k.size();
        }
        0
    }
    /// The child after the position: what is left of it, inside a text.
    pub fn node_after(&self) -> Option<Node> {
        let node = self.parent().kids.get(self.index(self.depth()))?;
        Some(match self.text_offset() {
            0 => node.clone(),
            at => Node::text(&node.text[at..], node.marks.clone()),
        })
    }
    /// The child before the position: what of it comes first, inside a text.
    pub fn node_before(&self) -> Option<Node> {
        let (kids, index) = (&self.parent().kids, self.index(self.depth()));
        match self.text_offset() {
            0 => kids.get(index.checked_sub(1)?).cloned(),
            at => Some(Node::text(
                &kids[index].text[..at],
                kids[index].marks.clone(),
            )),
        }
    }
}

fn joinable(before: &Node, after: &Node) -> bool {
    after.ty.compatible(before.ty)
}

/// Puts `slice` in place of what is between `from` and `to`.
pub(crate) fn replace(doc: &Node, from: usize, to: usize, slice: &Slice) -> Node {
    let (from, to) = (Resolved::new(doc, from), Resolved::new(doc, to));
    outer(&from, &to, slice, 0)
}

fn outer(from: &Resolved, to: &Resolved, slice: &Slice, depth: usize) -> Node {
    let (index, node) = (from.index(depth), from.node(depth));
    if index == to.index(depth) && depth < from.depth() - slice.open_start {
        let mut kids = node.kids.clone();
        kids[index] = outer(from, to, slice, depth + 1);
        node.copy(kids)
    } else if slice.content.is_empty() {
        node.copy(two_way(from, to, depth))
    } else if slice.open_start == 0
        && slice.open_end == 0
        && from.depth() == depth
        && to.depth() == depth
    {
        let kids = &from.parent().kids;
        let head = cut(kids, 0, from.parent_offset());
        let head = append(head, slice.content.iter().cloned());
        node.copy(append(head, cut(kids, to.parent_offset(), size(kids))))
    } else {
        // The slice inside copies of the nodes around `from`, so that both its sides line up.
        let extra = from.depth() - slice.open_start;
        let mut wrapped = from.node(extra).copy(slice.content.clone());
        for d in (0..extra).rev() {
            wrapped = from.node(d).copy(vec![wrapped]);
        }
        let start = slice.open_start + extra;
        let end = size(&wrapped.kids) - slice.open_end - extra;
        let start = Resolved::new(&wrapped, start);
        let end = Resolved::new(&wrapped, end);
        node.copy(three_way(from, &start, &end, to, depth))
    }
}

/// Adds the children of `$end.node(depth)` between the two positions.
fn range(start: Option<&Resolved>, end: Option<&Resolved>, depth: usize, out: &mut Vec<Node>) {
    let around = end.or(start).expect("a side");
    let node = around.node(depth);
    let mut first = 0;
    let last = end.map_or(node.kids.len(), |e| e.index(depth));
    if let Some(s) = start {
        first = s.index(depth);
        if s.depth() > depth {
            first += 1;
        } else if s.text_offset() > 0 {
            if let Some(n) = s.node_after() {
                add(out, n);
            }
            first += 1;
        }
    }
    for i in first..last {
        add(out, node.kids[i].clone());
    }
    if let Some(e) = end
        && e.depth() == depth
        && e.text_offset() > 0
        && let Some(n) = e.node_before()
    {
        add(out, n);
    }
}

fn two_way(from: &Resolved, to: &Resolved, depth: usize) -> Vec<Node> {
    let mut content = Vec::new();
    range(None, Some(from), depth, &mut content);
    if from.depth() > depth {
        let node = from.node(depth + 1);
        add(&mut content, node.copy(two_way(from, to, depth + 1)));
    }
    range(Some(to), None, depth, &mut content);
    content
}

fn three_way(
    from: &Resolved,
    start: &Resolved,
    end: &Resolved,
    to: &Resolved,
    depth: usize,
) -> Vec<Node> {
    let joined = |a: &Resolved, b: &Resolved| {
        (a.depth() > depth && b.depth() > depth && joinable(a.node(depth + 1), b.node(depth + 1)))
            .then(|| a.node(depth + 1).clone())
    };
    let open_start = joined(from, start);
    let open_end = joined(end, to);
    let mut content = Vec::new();
    range(None, Some(from), depth, &mut content);
    match (&open_start, &open_end) {
        (Some(a), Some(b)) if start.index(depth) == end.index(depth) && joinable(a, b) => {
            add(
                &mut content,
                a.copy(three_way(from, start, end, to, depth + 1)),
            );
        }
        _ => {
            if let Some(a) = &open_start {
                add(&mut content, a.copy(two_way(from, start, depth + 1)));
            }
            range(Some(start), Some(end), depth, &mut content);
            if let Some(b) = &open_end {
                add(&mut content, b.copy(two_way(end, to, depth + 1)));
            }
        }
    }
    range(Some(to), None, depth, &mut content);
    content
}

/// The stretches one change took out: where each started, how long it was and how long what took
/// its place is.
pub(crate) type Map = [(usize, usize, usize); 2];

/// One change, and how positions move with it: the stretches taken out, as where each started,
/// how long it was and how long what took its place is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    ranges: Map,
    /// Where what was put in ends, as the old editor places the caret.
    end: usize,
}

impl Step {
    pub fn map(&self, pos: usize, right: bool) -> usize {
        let (mut old, mut new) = (0, 0);
        for (start, was, is) in self.ranges {
            if (was, is) == (0, 0) {
                continue;
            }
            if start > pos {
                break;
            }
            if pos <= start + was {
                let after = match () {
                    _ if was == 0 => right,
                    _ if pos == start => false,
                    _ if pos == start + was => true,
                    _ => right,
                };
                return start + new - old + if after { is } else { 0 };
            }
            old += was;
            new += is;
        }
        pos + new - old
    }

    pub fn end(&self) -> usize {
        self.end
    }

    pub fn places(&self) -> Map {
        self.ranges
    }
}

/// The change that takes this one back.
pub(crate) fn inverted(map: &Map) -> Map {
    let (mut old, mut new) = (0, 0);
    map.map(|(start, was, is)| {
        if (was, is) == (0, 0) {
            return (0, 0, 0);
        }
        let at = start + new - old;
        (old, new) = (old + was, new + is);
        (at, is, was)
    })
}

/// The document and the changes made to it.
pub(crate) struct Tr {
    pub doc: Node,
    pub steps: Vec<Step>,
}

impl Tr {
    pub fn new(doc: Node) -> Tr {
        Tr {
            doc,
            steps: Vec::new(),
        }
    }

    /// A change of marks: a step that moves nothing.
    pub fn note_marks(&mut self) {
        self.note(0, 0, 0);
    }

    pub fn note_insert(&mut self, at: usize, size: usize) {
        self.note(at, at, size);
    }

    /// A deletion the paste rules made on their own.
    pub fn note_delete(&mut self, from: usize, to: usize) {
        self.note(from, to, 0);
    }

    pub fn note(&mut self, from: usize, to: usize, size: usize) {
        self.steps.push(Step {
            ranges: [(from, to - from, size), (0, 0, 0)],
            end: from + size,
        });
    }

    /// The two ends of a node, each put back as it was.
    pub fn ends(&mut self, from: usize, to: usize) {
        self.steps.push(Step {
            ranges: [(from, 1, 1), (to - 1, 1, 1)],
            end: from,
        });
    }

    pub fn map(&self, pos: usize, right: bool) -> usize {
        self.steps.iter().fold(pos, |p, s| s.map(p, right))
    }

    /// Replaces exactly, as the fitting finds it.
    pub fn replace(&mut self, from: usize, to: usize, slice: &Slice) {
        if from == to && slice.size() == 0 {
            return;
        }
        if fits_trivially(&self.doc, from, to, slice) {
            return self.plain(from, to, slice);
        }
        let Some(fit) = Fitter::fit(&self.doc, from, to, slice.clone()) else {
            return;
        };
        match fit {
            Fit::Plain(to, slice) => self.plain(from, to, &slice),
            Fit::Around {
                to,
                gap_from,
                gap_to,
                slice,
                insert,
            } => self.around(from, to, gap_from, gap_to, &slice, insert),
        }
    }

    /// ProseMirror's `ReplaceAroundStep`: `slice` in place of `from..to`, with what stood in the
    /// gap moved to `insert` in it.
    pub fn around(
        &mut self,
        from: usize,
        to: usize,
        gap_from: usize,
        gap_to: usize,
        slice: &Slice,
        insert: usize,
    ) {
        let gap = cut_flat(&self.doc, gap_from, gap_to);
        let size = slice.size();
        let slice = insert_at(slice, insert, gap);
        self.doc = replace(&self.doc, from, to, &slice);
        self.steps.push(Step {
            ranges: [
                (from, gap_from - from, insert),
                (gap_to, to - gap_to, size - insert),
            ],
            end: from + insert,
        });
    }

    pub fn plain(&mut self, from: usize, to: usize, slice: &Slice) {
        self.doc = replace(&self.doc, from, to, slice);
        self.note(from, to, slice.size());
    }

    pub fn delete(&mut self, from: usize, to: usize) {
        self.replace(from, to, &Slice::default());
    }

    /// `replaceRange`: like `replace`, but keeps the nodes around the content that define it.
    pub fn replace_range(&mut self, from: usize, to: usize, slice: &Slice) {
        if slice.size() == 0 {
            return self.delete_range(from, to);
        }
        if fits_trivially(&self.doc, from, to, slice) {
            return self.plain(from, to, slice);
        }
        let doc = self.doc.clone();
        let (f, t) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
        let mut targets: Vec<isize> = covered(&f, &t).iter().map(|&d| d as isize).collect();
        if targets.last() == Some(&0) {
            targets.pop();
        }
        let mut preferred = -(f.depth() as isize + 1);
        targets.insert(0, preferred);
        let mut pos = f.pos.wrapping_sub(1);
        for d in (1..=f.depth()).rev() {
            let ty = f.node(d).ty;
            if ty.defining() || ty.isolating() {
                break;
            }
            if targets.contains(&(d as isize)) {
                preferred = d as isize;
            } else if f.before(d) == pos {
                targets.insert(1, -(d as isize));
            }
            pos = pos.wrapping_sub(1);
        }
        let first_target = targets.iter().position(|&d| d == preferred).unwrap_or(0);
        let mut left: Vec<&Node> = Vec::new();
        let mut content = &slice.content;
        for i in 0..=slice.open_start {
            let Some(node) = content.first() else { break };
            left.push(node);
            if i == slice.open_start {
                break;
            }
            content = &node.kids;
        }
        let mut depth = slice.open_start;
        for d in (0..depth).rev() {
            let node = left[d];
            let def = node.ty.defining();
            if def && !node.same_markup(f.node((preferred.unsigned_abs()).max(1) - 1)) {
                depth = d;
            } else if def || !node.ty.textblock() {
                break;
            }
        }
        for j in (0..=slice.open_start).rev() {
            let open = (j + depth + 1) % (slice.open_start + 1);
            let Some(insert) = left.get(open) else {
                continue;
            };
            for i in 0..targets.len() {
                let mut target = targets[(i + first_target) % targets.len()];
                let mut expand = true;
                if target < 0 {
                    expand = false;
                    target = -target;
                }
                let target = target as usize;
                if target == 0 || target > f.depth() + 1 {
                    continue;
                }
                let (parent, index) = (f.node(target - 1), f.index(target - 1));
                if can_replace(parent, index, index, std::slice::from_ref(*insert)) {
                    let end = if expand { t.after(target) } else { to };
                    let content = close_fragment(&slice.content, 0, slice.open_start, open, None);
                    let closed = Slice::new(content, open, slice.open_end);
                    return self.replace(f.before(target), end, &closed);
                }
            }
        }
        let before = self.steps.len();
        let (mut from, mut to) = (from, to);
        for i in (0..targets.len()).rev() {
            self.replace(from, to, slice);
            if self.steps.len() > before {
                break;
            }
            let d = targets[i];
            if d <= 0 || d as usize > f.depth() || d as usize > t.depth() {
                continue;
            }
            from = f.before(d as usize);
            to = t.after(d as usize);
        }
    }

    pub fn delete_range(&mut self, from: usize, to: usize) {
        let doc = self.doc.clone();
        let (mut from, mut to) = (from, to);
        let (mut f, mut t) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
        if f.parent().ty.textblock()
            && t.parent().ty.textblock()
            && f.start(f.depth()) != t.start(t.depth())
            && f.parent_offset() == 0
            && t.parent_offset() == 0
        {
            let mut shared = 0;
            while shared < f.depth().min(t.depth()) && f.index(shared) == t.index(shared) {
                shared += 1;
            }
            let isolated = (shared + 1..=f.depth()).any(|d| f.node(d).ty.isolating())
                || (shared + 1..=t.depth()).any(|d| t.node(d).ty.isolating());
            if !isolated {
                for d in (1..=f.depth()).rev() {
                    if from != f.start(d) {
                        break;
                    }
                    from = f.before(d);
                }
                for d in (1..=t.depth()).rev() {
                    if to != t.start(d) {
                        break;
                    }
                    to = t.before(d);
                }
                (f, t) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
            }
        }
        let depths = covered(&f, &t);
        for (i, &d) in depths.iter().enumerate() {
            let last = i == depths.len() - 1;
            let valid_end = !f.node(d).ty.needs_child();
            if (last && d == 0) || valid_end {
                return self.delete(f.start(d), t.end(d));
            }
            if d > 0
                && (last || can_replace(f.node(d - 1), f.index(d - 1), t.index_after(d - 1), &[]))
            {
                return self.delete(f.before(d), t.after(d));
            }
        }
        for d in 1..=f.depth().min(t.depth()) {
            if from - f.start(d) == f.depth() - d
                && to > f.end(d)
                && t.end(d) - to != t.depth() - d
                && f.start(d - 1) == t.start(d - 1)
                && can_replace(f.node(d - 1), f.index(d - 1), t.index(d - 1), &[])
            {
                return self.delete(f.before(d), to);
            }
        }
        self.delete(from, to);
    }
}

pub(crate) fn can_replace(parent: &Node, from: usize, to: usize, new: &[Node]) -> bool {
    let after = parent.kids.get(to..).unwrap_or(&[]);
    let all = new.iter().chain(after);
    let mut n = from;
    for k in all {
        if !parent.ty.takes(n, k.ty) {
            return false;
        }
        n += 1;
    }
    n > 0 || !parent.ty.needs_child()
}

fn covered(f: &Resolved, t: &Resolved) -> Vec<usize> {
    let mut out = Vec::new();
    for d in (0..=f.depth().min(t.depth())).rev() {
        let start = f.start(d);
        if start + (f.depth() - d) < f.pos
            || t.end(d) > t.pos + (t.depth() - d)
            || f.node(d).ty.isolating()
            || t.node(d).ty.isolating()
        {
            break;
        }
        if start == t.start(d)
            || (d == f.depth()
                && d == t.depth()
                && f.parent().ty.textblock()
                && t.parent().ty.textblock()
                && d > 0
                && t.start(d - 1) + 1 == start)
        {
            out.push(d);
        }
    }
    out
}

fn close_fragment(
    fragment: &[Node],
    depth: usize,
    old_open: usize,
    new_open: usize,
    parent: Option<&Node>,
) -> Vec<Node> {
    let mut out = fragment.to_vec();
    if depth < old_open
        && let Some(first) = out.first()
    {
        let kids = close_fragment(&first.kids, depth + 1, old_open, new_open, Some(first));
        out[0] = first.copy(kids);
    }
    if depth > new_open
        && let Some(parent) = parent
    {
        out = close_ends(parent.ty, out, true, true);
    }
    out
}

/// Fills a node's content so that it stands on its own at the start and, with `end`, at the end.
fn close_ends(ty: Ty, mut content: Vec<Node>, start: bool, end: bool) -> Vec<Node> {
    if start && let Some(mut fill) = ty.fill(0, &content, false) {
        fill.append(&mut content);
        content = fill;
    }
    if end && let Some(mut fill) = ty.fill(content.len(), &[], true) {
        content.append(&mut fill);
    }
    content
}

fn fits_trivially(doc: &Node, from: usize, to: usize, slice: &Slice) -> bool {
    if slice.open_start > 0 || slice.open_end > 0 {
        return false;
    }
    let (f, t) = (Resolved::new(doc, from), Resolved::new(doc, to));
    if f.start(f.depth()) != t.start(t.depth()) {
        return false;
    }
    let parent = f.parent();
    if parent.ty.textblock() {
        return slice.content.iter().all(|n| parent.ty.takes(0, n.ty));
    }
    can_replace(
        parent,
        f.index(f.depth()),
        t.index(t.depth()),
        &slice.content,
    )
}

fn cut_flat(doc: &Node, from: usize, to: usize) -> Vec<Node> {
    let f = Resolved::new(doc, from);
    let start = f.start(f.depth());
    cut(&f.parent().kids, from - start, to - start)
}

fn insert_at(slice: &Slice, pos: usize, what: Vec<Node>) -> Slice {
    fn go(content: &[Node], pos: usize, what: &[Node]) -> Vec<Node> {
        let mut at = 0;
        for (i, k) in content.iter().enumerate() {
            let end = at + k.size();
            if pos > at && pos < end && !k.ty.leaf() {
                let mut out = content.to_vec();
                out[i] = k.copy(go(&k.kids, pos - at - 1, what));
                return out;
            }
            at = end;
        }
        let head = cut(content, 0, pos);
        let head = append(head, what.iter().cloned());
        append(head, cut(content, pos, size(content)))
    }
    Slice::new(
        go(&slice.content, pos + slice.open_start, &what),
        slice.open_start,
        slice.open_end,
    )
}

enum Fit {
    Plain(usize, Slice),
    Around {
        to: usize,
        gap_from: usize,
        gap_to: usize,
        slice: Slice,
        insert: usize,
    },
}

struct Fittable {
    slice_depth: usize,
    frontier_depth: usize,
    inject: Vec<Node>,
    wrap: Vec<Ty>,
}

/// Places a slice into a gap, a piece at a time. `frontier` is the open right side of what is
/// placed: each node's type and how many children it has.
struct Fitter<'a> {
    from: Resolved<'a>,
    to: Resolved<'a>,
    unplaced: Slice,
    frontier: Vec<(Ty, usize)>,
    placed: Vec<Node>,
}

fn content_at(content: &[Node], depth: usize) -> &[Node] {
    let mut at = content;
    for _ in 0..depth {
        at = at.first().map_or(&[][..], |n| &n.kids);
    }
    at
}

fn drop_from(content: &[Node], depth: usize, count: usize) -> Vec<Node> {
    if depth == 0 {
        return content[count.min(content.len())..].to_vec();
    }
    let mut out = content.to_vec();
    if let Some(first) = content.first() {
        out[0] = first.copy(drop_from(&first.kids, depth - 1, count));
    }
    out
}

fn add_to(content: &mut Vec<Node>, depth: usize, what: Vec<Node>) {
    if depth == 0 {
        let old = std::mem::take(content);
        *content = append(old, what);
    } else if let Some(last) = content.last_mut() {
        add_to(&mut last.kids, depth - 1, what);
    }
}

fn close_node_start(node: &Node, open_start: usize, open_end: isize) -> Node {
    if open_start == 0 {
        return node.clone();
    }
    let mut kids = node.kids.clone();
    if open_start > 1
        && let Some(first) = kids.first()
    {
        let inner = if kids.len() == 1 { open_end - 1 } else { 0 };
        kids[0] = close_node_start(first, open_start - 1, inner);
    }
    node.copy(close_ends(node.ty, kids, true, open_end <= 0))
}

impl<'a> Fitter<'a> {
    fn fit(doc: &'a Node, from: usize, to: usize, slice: Slice) -> Option<Fit> {
        let from = Resolved::new(doc, from);
        let to = Resolved::new(doc, to);
        let frontier = (0..=from.depth())
            .map(|i| (from.node(i).ty, from.index_after(i)))
            .collect();
        let mut placed = Vec::new();
        for i in (1..=from.depth()).rev() {
            placed = vec![from.node(i).copy(placed)];
        }
        let mut fitter = Fitter {
            from,
            to,
            unplaced: slice,
            frontier,
            placed,
        };
        while fitter.unplaced.size() > 0 {
            match fitter.find() {
                Some(fit) => fitter.place(fit),
                None => {
                    if !fitter.open_more() {
                        fitter.drop_node();
                    }
                }
            }
        }
        let move_inline = fitter.must_move_inline();
        let placed_size = size(&fitter.placed) - fitter.depth() - fitter.from.depth();
        let start = fitter.from.depth();
        let target = match move_inline {
            Some(pos) => Resolved::new(doc, pos),
            None => Resolved::new(doc, fitter.to.pos),
        };
        let target = fitter.close(doc, target)?;
        let target = Resolved::new(doc, target);
        let mut content = fitter.placed;
        let (mut open_start, mut open_end) = (start, target.depth());
        while open_start > 0 && open_end > 0 && content.len() == 1 {
            content = content.remove(0).kids;
            open_start -= 1;
            open_end -= 1;
        }
        let slice = Slice::new(content, open_start, open_end);
        if let Some(pos) = move_inline {
            return Some(Fit::Around {
                to: pos,
                gap_from: fitter.to.pos,
                gap_to: fitter.to.end(fitter.to.depth()),
                slice,
                insert: placed_size,
            });
        }
        (slice.size() > 0 || fitter.from.pos != fitter.to.pos)
            .then(|| Fit::Plain(target.pos, slice))
    }

    fn depth(&self) -> usize {
        self.frontier.len() - 1
    }

    fn find(&self) -> Option<Fittable> {
        let mut start = self.unplaced.open_start;
        let mut cur = &self.unplaced.content;
        let mut open_end = self.unplaced.open_end;
        for d in 0..start {
            let Some(node) = cur.first() else { break };
            if cur.len() > 1 {
                open_end = 0;
            }
            if node.ty.isolating() && open_end <= d {
                start = d;
                break;
            }
            cur = &node.kids;
        }
        for pass in 1..=2 {
            let top = if pass == 1 {
                start
            } else {
                self.unplaced.open_start
            };
            for slice_depth in (0..=top).rev() {
                let (parent, fragment) = if slice_depth > 0 {
                    let parent = content_at(&self.unplaced.content, slice_depth - 1).first()?;
                    (Some(parent), &parent.kids[..])
                } else {
                    (None, &self.unplaced.content[..])
                };
                let first = fragment.first();
                for frontier_depth in (0..=self.depth()).rev() {
                    let (ty, count) = self.frontier[frontier_depth];
                    let found = |inject, wrap| {
                        Some(Fittable {
                            slice_depth,
                            frontier_depth,
                            inject,
                            wrap,
                        })
                    };
                    if pass == 1 {
                        match first {
                            Some(first) => {
                                if ty.takes(count, first.ty) {
                                    return found(Vec::new(), Vec::new());
                                }
                                if let Some(inject) =
                                    ty.fill(count, std::slice::from_ref(first), false)
                                {
                                    return found(inject, Vec::new());
                                }
                            }
                            None => {
                                if parent.is_some_and(|p| ty.compatible(p.ty)) {
                                    return found(Vec::new(), Vec::new());
                                }
                            }
                        }
                    } else if let Some(first) = first
                        && let Some(wrap) = ty.wrapping(count, first.ty)
                    {
                        return found(Vec::new(), wrap);
                    }
                    if parent.is_some_and(|p| ty.takes(count, p.ty)) {
                        break;
                    }
                }
            }
        }
        None
    }

    fn open_more(&mut self) -> bool {
        let Slice {
            content,
            open_start,
            open_end,
        } = &self.unplaced;
        if max_open(content, true) <= *open_start {
            return false;
        }
        let more = self.unplaced.size() > 1 && max_open(content, false) > *open_end;
        self.unplaced.open_start += 1;
        self.unplaced.open_end += usize::from(more);
        true
    }

    fn drop_node(&mut self) {
        let Slice {
            content,
            open_start,
            open_end,
        } = &self.unplaced;
        let (open_start, open_end) = (*open_start, *open_end);
        let inner = content_at(content, open_start);
        self.unplaced = if inner.len() <= 1 && open_start > 0 {
            let at_end = size(content) - open_start <= open_start + size(inner);
            Slice::new(
                drop_from(content, open_start - 1, 1),
                open_start - 1,
                if at_end { open_start - 1 } else { open_end },
            )
        } else {
            Slice::new(drop_from(content, open_start, 1), open_start, open_end)
        };
    }

    fn place(&mut self, fit: Fittable) {
        while self.depth() > fit.frontier_depth {
            self.close_frontier();
        }
        for ty in fit.wrap {
            self.open_frontier(Node::new(ty));
        }
        let slice = std::mem::take(&mut self.unplaced);
        let parent = (fit.slice_depth > 0).then(|| {
            content_at(&slice.content, fit.slice_depth - 1)
                .first()
                .expect("an open node")
        });
        let fragment = parent.map_or(&slice.content[..], |p| &p.kids);
        let open_start = slice.open_start.saturating_sub(fit.slice_depth);
        let mut taken = 0;
        let mut add = fit.inject;
        let (ty, count) = self.frontier[fit.frontier_depth];
        let mut count = count + add.len();
        let mut open_end = (size(fragment) + fit.slice_depth) as isize
            - (size(&slice.content) as isize - slice.open_end as isize);
        while taken < fragment.len() {
            let next = &fragment[taken];
            if !ty.takes(count, next.ty) {
                break;
            }
            taken += 1;
            if taken > 1 || open_start == 0 || size(&next.kids) > 0 || next.ty.leaf() {
                count += 1;
                let mut node = close_node_start(
                    next,
                    if taken == 1 { open_start } else { 0 },
                    if taken == fragment.len() {
                        open_end
                    } else {
                        -1
                    },
                );
                if ty == Ty::Code {
                    node.marks = Default::default();
                }
                add.push(node);
            }
        }
        let to_end = taken == fragment.len();
        if !to_end {
            open_end = -1;
        }
        add_to(&mut self.placed, fit.frontier_depth, add);
        self.frontier[fit.frontier_depth].1 = count;
        if to_end
            && open_end < 0
            && parent.is_some_and(|p| p.ty == self.frontier[self.depth()].0)
            && self.frontier.len() > 1
        {
            self.close_frontier();
        }
        let mut cur = fragment;
        for _ in 0..open_end.max(0) {
            let Some(node) = cur.last() else { break };
            self.frontier.push((node.ty, node.kids.len()));
            cur = &node.kids;
        }
        self.unplaced = if !to_end {
            Slice::new(
                drop_from(&slice.content, fit.slice_depth, taken),
                slice.open_start,
                slice.open_end,
            )
        } else if fit.slice_depth == 0 {
            Slice::default()
        } else {
            Slice::new(
                drop_from(&slice.content, fit.slice_depth - 1, 1),
                fit.slice_depth - 1,
                if open_end < 0 {
                    slice.open_end
                } else {
                    fit.slice_depth - 1
                },
            )
        };
    }

    fn open_frontier(&mut self, node: Node) {
        let depth = self.depth();
        self.frontier[depth].1 += 1;
        self.frontier.push((node.ty, node.kids.len()));
        add_to(&mut self.placed, depth, vec![node]);
    }

    fn close_frontier(&mut self) {
        let Some((ty, count)) = self.frontier.pop() else {
            return;
        };
        if let Some(fill) = ty.fill(count, &[], true)
            && !fill.is_empty()
        {
            let depth = self.frontier.len();
            add_to(&mut self.placed, depth, fill);
        }
    }

    /// What has to be added for the content after `$to` to follow the node at `depth`.
    fn after_fits(
        &self,
        to: &Resolved,
        depth: usize,
        level: usize,
        open: bool,
    ) -> Option<Vec<Node>> {
        let (ty, count) = self.frontier[level];
        let node = to.node(depth);
        let index = if open {
            to.index_after(depth)
        } else {
            to.index(depth)
        };
        if index == node.kids.len() && !ty.compatible(node.ty) {
            return None;
        }
        let rest = &node.kids[index.min(node.kids.len())..];
        let fit = ty.fill(count, rest, true)?;
        let marked = ty == Ty::Code && rest.iter().any(|n| n.marks != Default::default());
        (!marked).then_some(fit)
    }

    fn must_move_inline(&self) -> Option<usize> {
        if !self.to.parent().ty.textblock() {
            return None;
        }
        let top = self.frontier[self.depth()].0;
        if !top.textblock()
            || self
                .after_fits(&self.to, self.to.depth(), self.depth(), false)
                .is_none()
            || (self.to.depth() == self.depth()
                && self
                    .close_level(&self.to)
                    .is_some_and(|c| c.0 == self.depth()))
        {
            return None;
        }
        let mut depth = self.to.depth();
        let mut after = self.to.after(depth);
        while depth > 1 {
            depth -= 1;
            if after != self.to.end(depth) {
                break;
            }
            after += 1;
        }
        Some(after)
    }

    /// The frontier level `$to` can be joined at, what to add there and where to go on from.
    fn close_level(&self, to: &Resolved) -> Option<(usize, Vec<Node>, usize)> {
        'scan: for i in (0..=self.depth().min(to.depth())).rev() {
            let drop_inner = i < to.depth() && to.end(i + 1) == to.pos + (to.depth() - (i + 1));
            let Some(fit) = self.after_fits(to, i, i, drop_inner) else {
                continue;
            };
            for d in (0..i).rev() {
                match self.after_fits(to, d, d, true) {
                    Some(m) if m.is_empty() => {}
                    _ => continue 'scan,
                }
            }
            let next = if drop_inner { to.after(i + 1) } else { to.pos };
            return Some((i, fit, next));
        }
        None
    }

    fn close(&mut self, doc: &Node, to: Resolved) -> Option<usize> {
        let (depth, fit, next) = self.close_level(&to)?;
        while self.depth() > depth {
            self.close_frontier();
        }
        if !fit.is_empty() {
            add_to(&mut self.placed, depth, fit);
        }
        let to = Resolved::new(doc, next);
        for d in depth + 1..=to.depth() {
            let node = to.node(d);
            let fill = node
                .ty
                .fill(0, &node.kids[to.index(d).min(node.kids.len())..], true)?;
            self.open_frontier(node.copy(fill));
        }
        Some(next)
    }
}
