//! The document as a tree, with the old editor's schema: what each node may hold. Pasting and
//! copying work on this shape, as the old editor does.

use std::borrow::Borrow;
use std::collections::{HashSet, VecDeque};

use crate::parse::merge;
use crate::{Align, Block, Frame, Kind, ListKind, Marks, Run};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Ty {
    Paragraph,
    Quote,
    Bullet,
    Code,
    Doc,
    Break,
    Heading,
    Rule,
    Item,
    Ordered,
    Text,
    TaskList,
    TaskItem,
    Table,
    Cell,
    Header,
    Row,
}

use Ty::*;

/// The schema's order, which decides what wraps a node that does not fit.
const ALL: [Ty; 17] = [
    Paragraph, Quote, Bullet, Code, Doc, Break, Heading, Rule, Item, Ordered, Text, TaskList,
    TaskItem, Table, Cell, Header, Row,
];

impl Ty {
    pub fn textblock(self) -> bool {
        matches!(self, Paragraph | Heading | Code)
    }
    pub fn leaf(self) -> bool {
        matches!(self, Break | Rule | Text)
    }
    pub fn inline(self) -> bool {
        matches!(self, Break | Text)
    }
    fn block(self) -> bool {
        matches!(
            self,
            Paragraph | Quote | Bullet | Code | Heading | Rule | Ordered | TaskList | Table
        )
    }
    pub fn isolating(self) -> bool {
        matches!(self, Table | Cell | Header)
    }
    /// Kept around pasted content that goes into an empty place.
    pub fn defining(self) -> bool {
        matches!(self, Item | TaskItem | Quote | Heading | Code)
    }

    /// Whether `child` may stand as child number `at`.
    pub fn takes(self, at: usize, child: Ty) -> bool {
        match self {
            Doc | Quote | Cell | Header => child.block(),
            Item | TaskItem if at == 0 => child == Paragraph,
            Item | TaskItem => child.block(),
            Bullet | Ordered => child == Item,
            TaskList => child == TaskItem,
            Table => child == Row,
            Row => matches!(child, Cell | Header),
            Paragraph | Heading => child.inline(),
            Code => child == Text,
            _ => false,
        }
    }

    pub fn needs_child(self) -> bool {
        matches!(
            self,
            Doc | Quote | Cell | Header | Item | TaskItem | Bullet | Ordered | TaskList | Table
        )
    }

    pub fn compatible(self, other: Ty) -> bool {
        self == other || ALL.iter().any(|&t| self.takes(0, t) && other.takes(0, t))
    }

    /// The children that have to go in front of `next`, after `at` children, for all to fit.
    /// With `end` the node must also be complete after them.
    pub fn fill(self, at: usize, next: &[Node], end: bool) -> Option<Vec<Node>> {
        let fits = |first: Option<Node>| {
            let lead = usize::from(first.is_some());
            let all = first.iter().chain(next);
            let ok = all.enumerate().all(|(i, n)| self.takes(at + i, n.ty));
            (ok && !(end && self.needs_child() && at + lead + next.len() == 0))
                .then(|| first.into_iter().collect::<Vec<_>>())
        };
        fits(None).or_else(|| {
            let ty = match self {
                Doc | Quote | Cell | Header | Item | TaskItem => Paragraph,
                Bullet | Ordered => Item,
                TaskList => TaskItem,
                Table => Row,
                _ => return None,
            };
            (at == 0).then(|| fits(Some(Node::filled(ty)))).flatten()
        })
    }

    /// The nodes to put around `child` so that it can stand as child `at` (ProseMirror's
    /// `findWrapping`, outermost first).
    pub fn wrapping(self, at: usize, child: Ty) -> Option<Vec<Ty>> {
        if self.takes(at, child) {
            return Some(Vec::new());
        }
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([Vec::<Ty>::new()]);
        while let Some(path) = queue.pop_front() {
            let (holder, index) = path.last().map_or((self, at), |&t| (t, 0));
            if holder.takes(index, child) {
                return Some(path);
            }
            for &t in &ALL {
                if !t.leaf() && t != Doc && holder.takes(index, t) && seen.insert(t) {
                    let mut next = path.clone();
                    next.push(t);
                    queue.push_back(next);
                }
            }
        }
        None
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Node {
    pub ty: Ty,
    /// The id the node's frame had; 0 for a new one.
    pub id: u32,
    pub level: u8,
    pub start: u64,
    pub lang: String,
    pub checked: bool,
    pub tight: bool,
    pub align: Align,
    /// A table cell that spans others; the old editor cannot write such a table.
    pub merged: bool,
    pub marks: Marks,
    pub text: String,
    pub kids: Vec<Node>,
}

impl Node {
    pub fn new(ty: Ty) -> Node {
        Node {
            ty,
            id: 0,
            level: 1,
            start: 1,
            lang: String::new(),
            checked: false,
            tight: true,
            align: Align::Start,
            merged: false,
            marks: Marks::default(),
            text: String::new(),
            kids: Vec::new(),
        }
    }

    pub fn filled(ty: Ty) -> Node {
        let mut node = Node::new(ty);
        if let Some(kids) = ty.fill(0, &[], true) {
            node.kids = kids;
        }
        node
    }

    pub fn of(ty: Ty, kids: Vec<Node>) -> Node {
        Node {
            kids,
            ..Node::new(ty)
        }
    }

    pub fn text(text: &str, marks: Marks) -> Node {
        Node {
            text: text.to_owned(),
            marks,
            ..Node::new(Text)
        }
    }

    pub fn copy(&self, kids: Vec<Node>) -> Node {
        Node {
            ty: self.ty,
            id: self.id,
            level: self.level,
            start: self.start,
            lang: self.lang.clone(),
            checked: self.checked,
            tight: self.tight,
            align: self.align,
            merged: self.merged,
            marks: self.marks.clone(),
            text: String::new(),
            kids,
        }
    }

    pub fn same_markup(&self, other: &Node) -> bool {
        self.ty == other.ty
            && self.level == other.level
            && self.start == other.start
            && self.lang == other.lang
            && self.checked == other.checked
    }

    pub fn size(&self) -> usize {
        match self.ty {
            Text => self.text.len(),
            Break | Rule => 1,
            _ => 2 + size(&self.kids),
        }
    }
}

pub(crate) fn size(nodes: &[Node]) -> usize {
    nodes.iter().map(Node::size).sum()
}

/// Adds `node` at the end, joining text of the same marks.
pub(crate) fn add(to: &mut Vec<Node>, node: Node) {
    if node.ty == Text {
        if node.text.is_empty() {
            return;
        }
        if let Some(last) = to.last_mut()
            && last.ty == Text
            && last.marks == node.marks
        {
            last.text.push_str(&node.text);
            return;
        }
    }
    to.push(node);
}

pub(crate) fn append(mut a: Vec<Node>, b: impl IntoIterator<Item = Node>) -> Vec<Node> {
    for node in b {
        add(&mut a, node);
    }
    a
}

/// The content between two positions.
pub(crate) fn cut(nodes: &[Node], from: usize, to: usize) -> Vec<Node> {
    let mut out = Vec::new();
    let mut at = 0;
    for n in nodes {
        let end = at + n.size();
        if end > from && at < to {
            if at >= from && end <= to {
                out.push(n.clone());
            } else if n.ty == Text {
                let a = from.saturating_sub(at);
                let b = n.text.len().min(to - at);
                out.push(Node::text(&n.text[a..b], n.marks.clone()));
            } else {
                let a = from.saturating_sub(at + 1);
                let b = (to - at - 1).min(n.size() - 2);
                out.push(n.copy(cut(&n.kids, a, b.max(a))));
            }
        }
        at = end;
    }
    out
}

/// The document's blocks as a tree.
pub(crate) fn from_blocks(blocks: &[impl Borrow<Block>]) -> Node {
    Node::of(Doc, group(blocks, 0))
}

fn group(blocks: &[impl Borrow<Block>], depth: usize) -> Vec<Node> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < blocks.len() {
        let block = blocks[i].borrow();
        let Some(&frame) = block.path.get(depth) else {
            out.push(leaf(block));
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < blocks.len()
            && blocks[j]
                .borrow()
                .path
                .get(depth)
                .is_some_and(|f| f.id() == frame.id())
        {
            j += 1;
        }
        let kids = group(&blocks[i..j], depth + 1);
        let task = |b: &Block| {
            matches!(
                b.path.get(depth.wrapping_sub(1)),
                Some(Frame::List {
                    kind: ListKind::Task,
                    ..
                })
            )
        };
        let mut node = Node::of(Quote, kids);
        node.id = frame.id();
        match frame {
            Frame::Quote(_) => {}
            Frame::List { kind, tight, .. } => {
                node.tight = tight;
                node.ty = match kind {
                    ListKind::Bullet => Bullet,
                    ListKind::Ordered(start) => {
                        node.start = start;
                        Ordered
                    }
                    ListKind::Task => TaskList,
                };
            }
            Frame::Item { checked, .. } => {
                node.ty = if task(block) { TaskItem } else { Item };
                node.checked = checked;
            }
            Frame::Table(_) => node.ty = Table,
            Frame::Row(_) => node.ty = Row,
            Frame::Cell {
                header,
                align,
                merged,
                ..
            } => {
                node.ty = if header { Header } else { Cell };
                node.align = align;
                node.merged = merged;
            }
        }
        out.push(node);
        i = j;
    }
    out
}

fn leaf(block: &Block) -> Node {
    let mut node = Node::new(match block.kind {
        Kind::Paragraph => Paragraph,
        Kind::Heading(level) => {
            let mut n = Node::new(Heading);
            n.level = level;
            n.kids = inlines(&block.runs, false);
            return n;
        }
        Kind::Code(ref lang) => {
            let mut n = Node::new(Code);
            n.lang = lang.clone();
            n.kids = inlines(&block.runs, true);
            return n;
        }
        Kind::Rule => Rule,
    });
    node.kids = inlines(&block.runs, false);
    node
}

fn inlines(runs: &[Run], code: bool) -> Vec<Node> {
    let mut out = Vec::new();
    for run in runs {
        if code {
            add(&mut out, Node::text(&run.text, Marks::default()));
            continue;
        }
        if run.marks.soft {
            add(&mut out, Node::text(&run.text, run.marks.clone()));
            continue;
        }
        for (i, part) in run.text.split('\n').enumerate() {
            if i > 0 {
                let mut br = Node::new(Break);
                br.marks = run.marks.clone();
                out.push(br);
            }
            add(&mut out, Node::text(part, run.marks.clone()));
        }
    }
    out
}

/// The tree back as blocks. A node keeps its id unless another already has it.
pub(crate) fn to_blocks(doc: &Node, next_id: &mut u32) -> Vec<Block> {
    let mut out = Vec::new();
    let mut used = HashSet::new();
    walk(&doc.kids, &mut Vec::new(), &mut used, next_id, &mut out);
    out
}

fn walk(
    nodes: &[Node],
    path: &mut Vec<Frame>,
    used: &mut HashSet<u32>,
    next_id: &mut u32,
    out: &mut Vec<Block>,
) {
    for n in nodes {
        if n.ty.textblock() || n.ty == Rule {
            let kind = match n.ty {
                Heading => Kind::Heading(n.level),
                Code => Kind::Code(n.lang.clone()),
                Rule => Kind::Rule,
                _ => Kind::Paragraph,
            };
            let mut block = Block::new(path.clone(), kind);
            for k in &n.kids {
                let mut push = |text: &str, soft: bool| {
                    let mut marks = k.marks.clone();
                    marks.soft = soft;
                    block.runs.push(Run {
                        text: text.to_owned(),
                        marks,
                    });
                };
                if k.ty == Break {
                    push("\n", false);
                } else if n.ty == Code {
                    push(&k.text, false);
                } else {
                    for (i, part) in k.text.split('\n').enumerate() {
                        if i > 0 {
                            push("\n", true);
                        }
                        push(part, false);
                    }
                }
            }
            merge(&mut block.runs);
            out.push(block);
            continue;
        }
        let mut id = n.id;
        if id == 0 || !used.insert(id) {
            *next_id += 1;
            id = *next_id;
            used.insert(id);
        }
        let list = |kind| Frame::List {
            id,
            kind,
            tight: n.tight,
        };
        path.push(match n.ty {
            Quote => Frame::Quote(id),
            Bullet => list(ListKind::Bullet),
            Ordered => list(ListKind::Ordered(n.start)),
            TaskList => list(ListKind::Task),
            Item | TaskItem => Frame::Item {
                id,
                checked: n.checked,
            },
            Table => Frame::Table(id),
            Row => Frame::Row(id),
            _ => Frame::Cell {
                id,
                header: n.ty == Header,
                align: n.align,
                merged: n.merged,
            },
        });
        walk(&n.kids, path, used, next_id, out);
        path.pop();
    }
}
