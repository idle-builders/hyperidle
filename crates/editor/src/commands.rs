//! The keys and buttons that change the shape of the document: TipTap's commands and keymaps
//! over ProseMirror's, on the node tree.

use crate::paste::{near, places};
use crate::structure::{
    Range, between, block_range, can_change, can_join, can_replace_with, can_split, find_wrapping,
    join_point, lift_target, node_at, valid,
};
use crate::transform::{Resolved, Slice, Tr, can_replace};
use crate::tree::{Node, Ty, size};
use crate::{Editor, Format, Hold};

mod joining;
mod lists;

/// Which keys a Backspace or Delete came with: each keymap of the old editor knows its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chord {
    Plain,
    Command,
    /// Option or Control.
    Other,
}

fn is_list(ty: Ty) -> bool {
    matches!(ty, Ty::Bullet | Ty::Ordered | Ty::TaskList)
}

/// A new list, as the schema makes one: task lists alone are loose.
pub(crate) fn new_list(ty: Ty) -> Node {
    let mut list = Node::new(ty);
    list.tight = ty != Ty::TaskList;
    list
}

/// A change in the making: the tree with its steps, and the selection that moves along.
pub(crate) struct Cmd {
    pub tr: Tr,
    pub anchor: usize,
    pub head: usize,
    /// A whole node picked instead.
    pub node: Option<usize>,
    /// The selection is one whole node, which stays picked while it is there.
    picked: bool,
    /// How many of the steps the selection has moved through.
    seen: usize,
}

impl Cmd {
    pub fn new(doc: Node, anchor: usize, head: usize) -> Cmd {
        Cmd {
            tr: Tr::new(doc),
            anchor,
            head,
            node: None,
            picked: false,
            seen: 0,
        }
    }

    fn doc(&self) -> &Node {
        &self.tr.doc
    }

    fn at(&self, pos: usize) -> Resolved<'_> {
        Resolved::new(&self.tr.doc, pos)
    }

    /// Moves the selection through the steps made since it was last set.
    pub fn sync(&mut self) {
        if self.seen == self.tr.steps.len() {
            return;
        }
        let steps = &self.tr.steps[self.seen..];
        let map = |p| steps.iter().fold(p, |p, s| s.map(p, true));
        let (anchor, head) = (map(self.anchor), map(self.head));
        self.seen = self.tr.steps.len();
        let from = anchor.min(head);
        if self.picked
            && let Some(node) = node_at(&self.tr.doc, from)
            && !node.ty.inline()
        {
            (self.anchor, self.head) = (from, from + node.size());
            return;
        }
        self.picked = false;
        if anchor == head {
            self.caret_near(anchor, false);
        } else {
            self.anchor = near(&self.tr.doc, anchor, false);
            self.head = near(&self.tr.doc, head, false);
        }
    }

    fn from(&mut self) -> usize {
        self.sync();
        self.anchor.min(self.head)
    }

    fn to(&mut self) -> usize {
        self.sync();
        self.anchor.max(self.head)
    }

    fn empty(&mut self) -> bool {
        self.from() == self.to()
    }

    /// The caret, when nothing is selected.
    fn cursor(&mut self) -> Option<usize> {
        let from = self.from();
        (from == self.to() && self.at(from).parent().ty.textblock()).then_some(from)
    }

    fn select(&mut self, from: usize, to: usize) {
        (self.anchor, self.head, self.node) = (from, to, None);
        self.picked = false;
        self.seen = self.tr.steps.len();
    }

    fn caret(&mut self, pos: usize) {
        self.select(pos, pos);
    }

    /// `Selection.near`, towards `back`: a text to stand in, or a rule to pick.
    fn caret_near(&mut self, pos: usize, back: bool) {
        if self.at(pos).parent().ty.textblock() {
            return self.caret(pos);
        }
        let found = self
            .find_from(pos, back)
            .or_else(|| self.find_from(pos, !back));
        self.select_found(found);
    }

    /// `Selection.findFrom`: the next place to stand from `pos`; a rule is picked.
    fn find_from(&self, pos: usize, back: bool) -> Option<(usize, bool)> {
        let spots = places(self.doc(), true);
        let found = if back {
            spots.iter().rev().find(|s| s.1 <= pos).map(|s| (s.1, *s))
        } else {
            spots.iter().find(|s| s.0 >= pos).map(|s| (s.0, *s))
        };
        found.map(|(at, spot)| {
            (
                at,
                spot.0 == spot.1 && self.at(at).node_after().is_some_and(|n| n.ty == Ty::Rule),
            )
        })
    }

    fn select_found(&mut self, found: Option<(usize, bool)>) {
        match found {
            Some((pos, true)) => {
                self.caret(pos);
                self.node = Some(pos);
            }
            Some((pos, false)) => self.caret(pos),
            None => {}
        }
    }

    /// Whether some node of these holds the selection (`isNodeActive`).
    fn active(&mut self, is: impl Fn(&Node) -> bool) -> bool {
        let (from, to) = (self.from(), self.to());
        if from == to {
            let at = self.at(from);
            return (1..=at.depth()).any(|d| is(at.node(d)));
        }
        let mut matched = 0;
        between(self.doc(), from, to, &mut |node, pos| {
            if !node.ty.inline() && is(node) {
                matched += to.min(pos + node.size()) - from.max(pos);
            }
            true
        });
        matched >= to - from
    }

    /// `findParentNode`: the innermost holder of the selection's start that passes, and where
    /// it starts.
    fn parent(&mut self, is: impl Fn(Ty) -> bool) -> Option<(usize, usize, Ty)> {
        let from = self.from();
        let at = self.at(from);
        (1..=at.depth())
            .rev()
            .find(|&d| is(at.node(d).ty))
            .map(|d| (at.before(d), d, at.node(d).ty))
    }

    fn block_range(&mut self) -> Option<Range> {
        let (from, to) = (self.from(), self.to());
        block_range(self.doc(), from, to, |_| true)
    }

    // ---- prosemirror-commands ----

    fn lift_range(&mut self, range: Option<Range>) -> bool {
        let Some(range) = range else {
            return false;
        };
        let Some(target) = lift_target(self.doc(), &range) else {
            return false;
        };
        self.tr.lift(&range, target);
        true
    }

    fn lift(&mut self) -> bool {
        let range = self.block_range();
        self.lift_range(range)
    }

    /// `exitCode`: a new paragraph after the code block.
    fn exit_code(&mut self) -> bool {
        let (from, to) = (self.from(), self.to());
        let at = self.at(from);
        if at.parent().ty != Ty::Code || to > at.end(at.depth()) {
            return false;
        }
        let d = at.depth();
        let after = at.index_after(d - 1);
        if !can_replace_with(at.node(d - 1), after, after, Ty::Paragraph) {
            return false;
        }
        let pos = at.after(d);
        self.tr
            .replace(pos, pos, &Slice::new(vec![Node::new(Ty::Paragraph)], 0, 0));
        self.caret_near(pos, false);
        true
    }

    fn lift_empty_block(&mut self) -> bool {
        let Some(pos) = self.cursor() else {
            return false;
        };
        let at = self.at(pos);
        if !at.parent().kids.is_empty() {
            return false;
        }
        let d = at.depth();
        if d > 1 && at.after(d) != at.end(d - 1) {
            let before = at.before(d);
            if can_split(self.doc(), before, 1, &[]) {
                self.tr.split(before, 1, &[]);
                return true;
            }
        }
        let range = block_range(self.doc(), pos, pos, |_| true);
        self.lift_range(range)
    }

    // ---- TipTap ----

    fn split_block(&mut self) -> bool {
        let (from, to) = (self.from(), self.to());
        let (f, t) = (self.at(from), self.at(to));
        if !f.parent().ty.textblock() {
            return false;
        }
        let d = f.depth();
        let at_end = t.parent_offset() == size(&t.parent().kids);
        let paragraph = Some(Node::new(Ty::Paragraph));
        let mut types = if at_end && d > 0 {
            vec![paragraph.clone()]
        } else {
            Vec::new()
        };
        // The document with the selection gone, where there is one.
        let scratch = (from < to).then(|| {
            let mut scratch = Tr::new(self.tr.doc.clone());
            scratch.delete_range(from, to);
            scratch
        });
        let split_at = scratch.as_ref().map_or(from, |s| s.map(from, true));
        let left = scratch.as_ref().map_or(&self.tr.doc, |s| &s.doc);
        // The block the words began in turns into a paragraph.
        let retype = !at_end && f.parent_offset() == 0 && f.parent().ty != Ty::Paragraph;
        let mut can = can_split(left, split_at, 1, &types);
        if types.is_empty()
            && !can
            && can_split(left, split_at, 1, std::slice::from_ref(&paragraph))
        {
            can = true;
            types = vec![paragraph];
        }
        if !can {
            return false;
        }
        // Where that block went with the words, the old command fails on what stands there.
        if retype && let Some(scratch) = &scratch {
            let before = scratch.map(f.before(d), true);
            if node_at(&scratch.doc, before).is_some_and(|n| !n.ty.textblock()) {
                return false;
            }
        }
        // Kept as they stand before the change, for the block the words began in.
        let above = retype.then(|| (f.before(d), f.node(d - 1).clone()));
        let first = self.tr.steps.len();
        if from < to {
            self.tr.delete_range(from, to);
        }
        let map = |tr: &Tr, p| tr.steps[first..].iter().fold(p, |p, s| s.map(p, true));
        let pos = map(&self.tr, from);
        self.tr.split(pos, 1, &types);
        if let Some((start, holder)) = above {
            let before = map(&self.tr, start);
            let index = self.at(before).index(self.at(before).depth());
            if can_replace_with(&holder, index, index + 1, Ty::Paragraph) {
                let before = map(&self.tr, start);
                self.tr.set_markup(before, &Node::new(Ty::Paragraph));
            }
        }
        true
    }

    pub fn clear_nodes(&mut self) -> bool {
        let (from, to) = (self.from(), self.to());
        let first = self.tr.steps.len();
        let mut found = Vec::new();
        between(self.doc(), from, to, &mut |node, pos| {
            if !node.ty.inline() {
                found.push((pos, node.size(), node.ty.textblock()));
            }
            true
        });
        for (pos, len, textblock) in found {
            let map = |p| self.tr.steps[first..].iter().fold(p, |p, s| s.map(p, true));
            let (a, b) = (map(pos), map(pos + len));
            let Some(range) = block_range(self.doc(), a, b, |_| true) else {
                continue;
            };
            let target = lift_target(self.doc(), &range);
            if textblock {
                self.tr
                    .set_markup(range.start(self.doc()), &Node::new(Ty::Paragraph));
            }
            if let Some(target) = target {
                self.tr.lift(&range, target);
            }
        }
        true
    }

    fn set_node(&mut self, like: &Node) {
        let (from, to) = (self.from(), self.to());
        if !self.can_set(from, to, like) {
            self.clear_nodes();
        }
        let (from, to) = (self.from(), self.to());
        if self.can_set(from, to, like) {
            self.tr.set_block_type(from, to, like);
        }
    }

    fn can_set(&self, from: usize, to: usize, like: &Node) -> bool {
        let mut can = false;
        between(self.doc(), from, to, &mut |node, pos| {
            if node.ty.textblock() && !node.same_markup(like) {
                can |= node.ty == like.ty || can_change(self.doc(), pos, like.ty);
            }
            !can && !node.ty.textblock()
        });
        can
    }

    /// A format bar button or its key.
    pub fn format(&mut self, format: Format) {
        match format {
            Format::Paragraph => self.set_node(&Node::new(Ty::Paragraph)),
            Format::Heading(level) => {
                let mut heading = Node::new(Ty::Heading);
                heading.level = level;
                if self.active(|n| n.ty == Ty::Heading && n.level == level) {
                    self.set_node(&Node::new(Ty::Paragraph));
                } else {
                    self.set_node(&heading);
                }
            }
            Format::Code => {
                if self.active(|n| n.ty == Ty::Code) {
                    self.set_node(&Node::new(Ty::Paragraph));
                } else {
                    self.set_node(&Node::new(Ty::Code));
                }
            }
            Format::Quote => {
                if self.active(|n| n.ty == Ty::Quote) {
                    self.lift();
                } else if let Some(range) = self.block_range()
                    && let Some(wrap) = find_wrapping(self.doc(), &range, Ty::Quote, &range)
                {
                    self.tr
                        .wrap(&range, wrap.into_iter().map(Node::new).collect());
                }
            }
            Format::List => self.toggle_list(Ty::Bullet),
            Format::Numbered => self.toggle_list(Ty::Ordered),
            Format::Checklist => self.toggle_list(Ty::TaskList),
            _ => unreachable!("not a change of shape"),
        }
    }

    // ---- the keys ----

    pub fn enter(&mut self) -> bool {
        let (from, to) = (self.from(), self.to());
        let at = self.at(from);
        let code = at.parent().ty == Ty::Code && to <= at.end(at.depth());
        if code && from == to {
            let text: String = at.parent().kids.iter().map(|k| k.text.as_str()).collect();
            if at.parent_offset() == text.len() && text.ends_with("\n\n") {
                self.tr.delete(from - 2, from);
                return self.exit_code();
            }
        }
        if self.split_list_item(Ty::TaskItem) || self.split_list_item(Ty::Item) {
            return true;
        }
        if code {
            let newline = Node::text("\n", Default::default());
            self.tr.replace(from, to, &Slice::new(vec![newline], 0, 0));
            self.caret(from + 1);
            return true;
        }
        self.lift_empty_block() || self.split_block()
    }

    // ---- input rules ----

    /// `wrappingInputRule`, once its words are gone.
    pub fn wrap_rule(&mut self, pos: usize, node: Node) -> bool {
        let Some(range) = block_range(self.doc(), pos, pos, |_| true) else {
            return false;
        };
        let Some(wrap) = find_wrapping(self.doc(), &range, node.ty, &range) else {
            return false;
        };
        let wrap = wrap
            .into_iter()
            .map(|ty| match () {
                _ if ty == node.ty => node.clone(),
                _ if is_list(ty) => new_list(ty),
                _ => Node::new(ty),
            })
            .collect();
        self.tr.wrap(&range, wrap);
        let before = self.at(pos - 1).node_before();
        if before.is_some_and(|b| {
            b.ty == node.ty
                && (node.ty != Ty::Ordered || b.kids.len() as u64 + b.start == node.start)
        }) && can_join(self.doc(), pos - 1)
        {
            self.tr.join(pos - 1, 1);
        }
        true
    }

    /// `textblockTypeInputRule`, before its words are gone.
    pub fn type_rule(&mut self, from: usize, to: usize, node: &Node) -> bool {
        let at = self.at(from);
        let d = at.depth();
        if d == 0
            || !can_replace_with(
                at.node(d - 1),
                at.index(d - 1),
                at.index_after(d - 1),
                node.ty,
            )
        {
            return false;
        }
        self.tr.delete(from, to);
        self.tr.set_block_type(from, from, node);
        self.caret(from);
        true
    }
}

fn textblock_at(node: &Node, start: bool, only: bool) -> bool {
    let mut node = Some(node);
    while let Some(n) = node {
        if n.ty.textblock() {
            return true;
        }
        if only && n.kids.len() != 1 {
            return false;
        }
        node = if start { n.kids.first() } else { n.kids.last() };
    }
    false
}

impl Editor {
    /// The document as a tree to change, with the selection in it.
    pub(crate) fn command(&self) -> Cmd {
        let (doc, from, to) = self.selected();
        let backward = self.sel.head < self.sel.anchor;
        let (anchor, head) = if backward { (to, from) } else { (from, to) };
        let mut cmd = Cmd::new(doc, anchor, head);
        cmd.picked = matches!(self.sel.hold, Hold::Node(_));
        cmd
    }
}
