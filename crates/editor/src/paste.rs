//! Pasting and copying, as the old editor does them: what the clipboard holds becomes a slice of
//! the document, which the old editor's own handlers or ProseMirror's fitting put in, and then
//! its paste rules run over what changed.

use std::rc::Rc;

use crate::commands::Chord;
use crate::dom::{self, Dom, Element};
use crate::transform::{Resolved, Slice, Step, Tr};
use crate::tree::{Node, Ty, add, append, cut, from_blocks, size, to_blocks};
use crate::{Block, Editor, Hold, Kind, Marks, Pos, Selection, html, links};

/// What the clipboard holds. `plain` is Paste and Match Style.
#[derive(Default, Clone, Copy)]
pub struct Clip<'a> {
    pub html: Option<&'a str>,
    pub text: &'a str,
    /// VS Code's own `vscode-editor-data`.
    pub vscode: Option<&'a str>,
    pub plain: bool,
}

/// Content ranges in block order. Include rules when mapping editor positions.
pub(crate) fn places(doc: &Node, rules: bool) -> Vec<(usize, usize)> {
    fn visit(node: &Node, mut pos: usize, rules: bool, out: &mut Vec<(usize, usize)>) {
        for k in &node.kids {
            let end = pos + k.size();
            if k.ty.textblock() {
                out.push((pos + 1, end - 1));
            } else if k.ty == Ty::Rule {
                if rules {
                    out.push((pos, pos));
                }
            } else {
                visit(k, pos + 1, rules, out);
            }
            pos = end;
        }
    }
    let mut out = Vec::new();
    visit(doc, 0, rules, &mut out);
    out
}

pub(crate) fn to_pos(places: &[(usize, usize)], pos: usize) -> Pos {
    if places.is_empty() {
        return Pos::default();
    }
    let i = places.partition_point(|p| p.0 <= pos).saturating_sub(1);
    let (start, end) = places[i];
    Pos::new(i, pos.min(end).saturating_sub(start))
}

/// The textblock position nearest `pos`, looking first the way `bias` says.
pub(crate) fn near(doc: &Node, pos: usize, back: bool) -> usize {
    let resolved = Resolved::new(doc, pos);
    if resolved.parent().ty.textblock() {
        return pos;
    }
    let blocks = places(doc, false);
    let before = blocks.iter().rev().find(|b| b.1 <= pos).map(|b| b.1);
    let after = blocks.iter().find(|b| b.0 >= pos).map(|b| b.0);
    let (first, second) = if back {
        (before, after)
    } else {
        (after, before)
    };
    first.or(second).unwrap_or(pos)
}

struct Parsed {
    slice: Slice,
    own: bool,
}

/// ProseMirror's `parseFromClipboard`.
fn parse(clip: Clip, context: &Resolved, marks: Marks) -> Option<Parsed> {
    let in_code = context.parent().ty == Ty::Code;
    let html = clip.html.filter(|h| !h.is_empty());
    if html.is_none() && clip.text.is_empty() {
        return None;
    }
    let as_text = !clip.text.is_empty() && (clip.plain || in_code || html.is_none());
    let lines = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    let mut wrappers = String::new();
    let mut opens = None;
    let content = if as_text && in_code {
        let text = lines(clip.text);
        return Some(Parsed {
            slice: Slice::new(vec![Node::text(&text, Marks::default())], 0, 0),
            own: false,
        });
    } else if as_text {
        let text = lines(clip.text);
        let mut parts: Vec<&str> = Vec::new();
        // One paragraph a line; empty lines go together.
        let mut rest = text.split('\n').peekable();
        let mut first = true;
        while let Some(part) = rest.next() {
            if !part.is_empty() || first || rest.peek().is_none() {
                parts.push(part);
            }
            first = false;
        }
        parts
            .into_iter()
            .map(|line| {
                let mut p = Node::new(Ty::Paragraph);
                add(&mut p.kids, Node::text(line, marks.clone()));
                p
            })
            .collect()
    } else {
        let mut body = dom::read(html.unwrap_or(""));
        spaces(&mut body);
        if let Some((a, b, down, context)) = slice_data(&body) {
            for _ in 0..down {
                let at = body.kids.iter().position(|k| matches!(k, Dom::Element(_)));
                let Some(at) = at else { break };
                let Dom::Element(child) = body.kids.swap_remove(at) else {
                    break;
                };
                body = child;
            }
            opens = Some((a, b));
            wrappers = context;
        }
        html::parse(&body, opens.is_some())
    };
    let slice = Slice::max_open(content);
    let slice = match opens {
        Some((a, b)) => add_context(close(slice, a, b), &wrappers),
        None => {
            let slice = Slice::max_open(siblings(slice.content, context));
            let mut start = 0;
            let mut node = slice.content.first();
            while start < slice.open_start && node.is_some_and(|n| !n.ty.isolating()) {
                start += 1;
                node = node.and_then(|n| n.kids.first());
            }
            let mut end = 0;
            let mut node = slice.content.last();
            while end < slice.open_end && node.is_some_and(|n| !n.ty.isolating()) {
                end += 1;
                node = node.and_then(|n| n.kids.last());
            }
            close(slice, start, end)
        }
    };
    Some(Parsed {
        slice,
        own: html.is_some_and(|h| h.contains("data-pm-slice")),
    })
}

/// The spaces a browser wrote as a span of one no-break space.
fn spaces(e: &mut Element) {
    for kid in &mut e.kids {
        let Dom::Element(c) = kid else { continue };
        let lone = c.tag == "span"
            && c.attr("class").is_none()
            && c.attr("style").is_none()
            && matches!(c.kids.as_slice(), [Dom::Text(t)] if t == "\u{a0}");
        if lone {
            *kid = Dom::Text(" ".to_owned());
        } else {
            spaces(c);
        }
    }
}

/// `data-pm-slice`: how open the old editor's own copy is, how many wrappers to step into and
/// what stood around it.
fn slice_data(e: &Element) -> Option<(usize, usize, usize, String)> {
    for kid in &e.kids {
        let Dom::Element(c) = kid else { continue };
        if let Some(data) = c.attr("data-pm-slice") {
            let mut parts = data.splitn(3, ' ');
            let a = parts.next()?.parse().ok()?;
            let b = parts.next()?.parse().ok()?;
            let rest = parts.next()?;
            return Some(match rest.split_once(' ') {
                Some((n, context)) if n.starts_with('-') => {
                    (a, b, n[1..].parse().ok()?, context.to_owned())
                }
                _ => (a, b, 0, rest.to_owned()),
            });
        }
        if let Some(found) = slice_data(c) {
            return Some(found);
        }
    }
    None
}

fn close_range(
    content: Vec<Node>,
    first: bool,
    from: usize,
    to: usize,
    depth: usize,
    open_end: usize,
) -> Vec<Node> {
    let mut content = content;
    let at = if first {
        0
    } else {
        content.len().saturating_sub(1)
    };
    let open_end = if content.len() > 1 { 0 } else { open_end };
    let Some(node) = content.get(at) else {
        return content;
    };
    let mut inner = node.kids.clone();
    if depth + 1 < to {
        inner = close_range(inner, first, from, to, depth + 1, open_end);
    }
    if depth >= from {
        if first {
            if let Some(fill) = node.ty.fill(0, &inner, open_end <= depth) {
                inner = append(fill, inner);
            }
        } else if let Some(fill) = node.ty.fill(inner.len(), &[], true) {
            inner = append(inner, fill);
        }
    }
    content[at] = node.copy(inner);
    content
}

/// ProseMirror's `closeSlice`: makes the slice no more open than asked.
fn close(mut slice: Slice, start: usize, end: usize) -> Slice {
    if start < slice.open_start {
        let content = close_range(
            slice.content,
            true,
            start,
            slice.open_start,
            0,
            slice.open_end,
        );
        slice = Slice::new(content, start, slice.open_end);
    }
    if end < slice.open_end {
        let content = close_range(slice.content, false, end, slice.open_end, 0, 0);
        slice = Slice::new(content, slice.open_start, end);
    }
    slice
}

/// Puts back the containers the old editor's copy took away.
fn add_context(slice: Slice, context: &str) -> Slice {
    let size = slice.size();
    if size == 0 {
        return slice;
    }
    // Names and their attributes by turns, innermost last.
    let mut found: Vec<Node> = Vec::new();
    let mut rest = context;
    while let Some(at) = rest.find('"') {
        if found.len() >= dom::DEEPEST {
            return slice;
        }
        let after = &rest[at + 1..];
        let Some(end) = after.find('"') else { break };
        let name = &after[..end];
        rest = &after[end + 1..];
        let ty = match name {
            "bulletList" => Ty::Bullet,
            "orderedList" => Ty::Ordered,
            "listItem" => Ty::Item,
            "taskList" => Ty::TaskList,
            "taskItem" => Ty::TaskItem,
            "blockquote" => Ty::Quote,
            "table" => Ty::Table,
            "tableRow" => Ty::Row,
            "tableCell" => Ty::Cell,
            "tableHeader" => Ty::Header,
            _ => break,
        };
        let mut node = Node::new(ty);
        if let Some(attrs) = rest.strip_prefix(",{") {
            let end = attrs.find('}').unwrap_or(attrs.len());
            let attrs = &attrs[..end];
            node.checked = attrs.contains("\"checked\":true");
            if let Some(at) = attrs.find("\"start\":") {
                let n = attrs[at + 8..].split(|c: char| !c.is_ascii_digit()).next();
                node.start = n.and_then(|n| n.parse().ok()).unwrap_or(1);
            }
            rest = &rest[end + 2..];
        }
        found.push(node);
    }
    let Slice {
        mut content,
        mut open_start,
        mut open_end,
    } = slice;
    for mut node in found.into_iter().rev() {
        node.kids = content;
        content = vec![node];
        open_start += 1;
        open_end += 1;
    }
    Slice::new(content, open_start, open_end)
}

/// ProseMirror's `normalizeSiblings`: top level pieces get wrappers so that they can stand
/// together where they are pasted.
fn siblings(content: Vec<Node>, context: &Resolved) -> Vec<Node> {
    if content.len() < 2 {
        return content;
    }
    'depth: for d in (0..=context.depth()).rev() {
        let parent = context.node(d).ty;
        let mut count = context.index(d);
        let mut last: Vec<Ty> = Vec::new();
        let mut out: Vec<Node> = Vec::new();
        for node in &content {
            let Some(wrap) = parent.wrapping(count, node.ty) else {
                continue 'depth;
            };
            if !wrap.is_empty()
                && !last.is_empty()
                && let Some(prev) = out.last()
                && let Some(joined) = join_sibling(&wrap, &last, node, prev, 0)
            {
                *out.last_mut().expect("a sibling") = joined;
            } else {
                if let Some(prev) = out.last_mut() {
                    *prev = close_right(prev, last.len());
                }
                out.push(wrapped(node.clone(), &wrap, 0));
                count += 1;
                last = wrap;
            }
        }
        return out;
    }
    content
}

fn wrapped(mut node: Node, wrap: &[Ty], from: usize) -> Node {
    for &ty in wrap[from.min(wrap.len())..].iter().rev() {
        node = Node::of(ty, vec![node]);
    }
    node
}

fn join_sibling(
    wrap: &[Ty],
    last: &[Ty],
    node: &Node,
    sibling: &Node,
    depth: usize,
) -> Option<Node> {
    if depth >= wrap.len() || depth >= last.len() || wrap[depth] != last[depth] {
        return None;
    }
    let mut kids = sibling.kids.clone();
    if let Some(inner) = sibling
        .kids
        .last()
        .and_then(|c| join_sibling(wrap, last, node, c, depth + 1))
    {
        *kids.last_mut()? = inner;
        return Some(sibling.copy(kids));
    }
    let child = wrap.get(depth + 1).copied().unwrap_or(node.ty);
    sibling.ty.takes(kids.len(), child).then(|| {
        kids.push(wrapped(node.clone(), wrap, depth + 1));
        sibling.copy(kids)
    })
}

fn close_right(node: &Node, depth: usize) -> Node {
    if depth == 0 {
        return node.clone();
    }
    let mut kids = node.kids.clone();
    if let Some(last) = kids.last_mut() {
        *last = close_right(last, depth - 1);
    }
    if let Some(fill) = node.ty.fill(node.kids.len(), &[], true) {
        kids = append(kids, fill);
    }
    node.copy(kids)
}

fn text_of(node: &Node, out: &mut String) {
    match node.ty {
        Ty::Text => out.push_str(&node.text),
        _ => node.kids.iter().for_each(|k| text_of(k, out)),
    }
}

/// TipTap's `parsePlainTextOrderedListPaste`: lines numbered in order.
fn numbered(text: &str) -> Option<Node> {
    let lines = text.split('\n').filter(|l| !l.trim().is_empty());
    let mut items = Vec::new();
    let mut markers = Vec::new();
    for line in lines {
        let line = line.trim();
        let end = line.find(['.', ')'])?;
        let marker = &line[..end];
        let rest = &line[end + 1..];
        let content = rest.trim_start();
        let spaced = rest.len() > content.len();
        if marker.is_empty() || !spaced || content.is_empty() {
            return None;
        }
        markers.push(marker);
        let mut p = Node::new(Ty::Paragraph);
        add(&mut p.kids, Node::text(content, Marks::default()));
        items.push(Node::of(Ty::Item, vec![p]));
    }
    let first = markers.first()?;
    let numeral = from_roman(first);
    let start = numeral.or_else(|| marker_start(first))?;
    for (i, marker) in markers.iter().enumerate() {
        if !marker_is(
            first,
            marker,
            start.checked_add(i as u64)?,
            numeral.is_some(),
        ) {
            return None;
        }
    }
    let mut list = Node::of(Ty::Ordered, items);
    list.start = start;
    Some(list)
}

fn roman(n: u64) -> String {
    let mut n = n.min(3999);
    let mut out = String::new();
    for (value, numeral) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= value {
            out.push_str(numeral);
            n -= value;
        }
    }
    out
}

fn letters(n: u64) -> String {
    let letter = |i: u64| char::from(b'a' + (i % 26) as u8);
    if n <= 26 {
        return letter(n.saturating_sub(1)).to_string();
    }
    let first = ((n - 1) / 26).saturating_sub(1);
    format!("{}{}", letter(first), letter(n - 1))
}

fn from_roman(marker: &str) -> Option<u64> {
    let lower = marker.to_ascii_lowercase();
    if lower.len() > 15 || !lower.bytes().all(|c| b"ivxlcdm".contains(&c)) {
        return None;
    }
    let upper = marker.to_ascii_uppercase();
    (1..4000).find(|&n| {
        let r = roman(n);
        (marker == lower && r == lower) || (marker == upper && r.to_ascii_uppercase() == upper)
    })
}

fn marker_start(marker: &str) -> Option<u64> {
    if marker.bytes().all(|b| b.is_ascii_digit()) {
        return marker.parse().ok().filter(|&n| n >= 1);
    }
    let lower = marker.to_ascii_lowercase();
    let same = marker == lower || marker == marker.to_ascii_uppercase();
    let b = lower.as_bytes();
    if !same || !(1..=2).contains(&b.len()) || !b.iter().all(u8::is_ascii_lowercase) {
        return None;
    }
    let value = |c: u8| u64::from(c - b'a');
    Some(match b.len() {
        1 => value(b[0]) + 1,
        _ => (value(b[0]) + 1) * 26 + value(b[1]) + 1,
    })
}

fn marker_is(first: &str, marker: &str, n: u64, is_roman: bool) -> bool {
    if first.bytes().all(|b| b.is_ascii_digit()) {
        return marker == n.to_string();
    }
    let upper = first == first.to_ascii_uppercase();
    let expected = if is_roman { roman(n) } else { letters(n) };
    marker
        == if upper {
            expected.to_ascii_uppercase()
        } else {
            expected
        }
}

/// The depth of the cell around the position.
pub(crate) fn cell_depth(at: &Resolved) -> Option<usize> {
    (1..=at.depth())
        .rev()
        .find(|&d| matches!(at.node(d).ty, Ty::Cell | Ty::Header))
}

/// prosemirror-tables' `pastedCells`: the rows of cells a slice stands for, if it is one.
fn pasted_cells(slice: &Slice) -> Option<Vec<Vec<Node>>> {
    let mut content = &slice.content;
    let (mut start, mut end) = (slice.open_start, slice.open_end);
    while content.len() == 1 && ((start > 0 && end > 0) || content[0].ty == Ty::Table) {
        start = start.saturating_sub(1);
        end = end.saturating_sub(1);
        content = &content[0].kids;
    }
    let mut rows: Vec<Vec<Node>> = match content.first()?.ty {
        Ty::Row => content.iter().map(|r| r.kids.clone()).collect(),
        Ty::Cell | Ty::Header => vec![content.clone()],
        _ => return None,
    };
    for row in &mut rows {
        for cell in row {
            if cell.kids.is_empty() {
                *cell = Node::filled(cell.ty);
            }
        }
    }
    let width = rows.iter().map(Vec::len).max().filter(|&w| w > 0)?;
    for row in &mut rows {
        row.resize(width, Node::filled(Ty::Cell));
    }
    Some(rows)
}

/// prosemirror-tables' `insertCells`: the pasted cells go over the table from the cell the
/// caret is in, and the table grows to take them. Returns the first and last cell's text.
fn insert_cells(doc: &mut Node, at: usize, cells: Vec<Vec<Node>>) -> Option<(usize, usize)> {
    let resolved = Resolved::new(doc, at);
    let depth = cell_depth(&resolved)?;
    let table_depth = depth - 2;
    let (top, left) = (resolved.index(table_depth), resolved.index(depth - 1));
    let path: Vec<usize> = (0..table_depth).map(|d| resolved.index(d)).collect();
    let table_start = resolved.before(table_depth);
    let mut table = resolved.node(table_depth).clone();
    let (height, width) = (cells.len(), cells[0].len());
    let columns = table
        .kids
        .iter()
        .map(|r| r.kids.len())
        .max()?
        .max(left + width);
    for row in &mut table.kids {
        let ty = match row.kids.last() {
            Some(c) if c.ty == Ty::Header => Ty::Header,
            _ => Ty::Cell,
        };
        row.kids.resize(columns, Node::filled(ty));
    }
    while table.kids.len() < top + height {
        let last = table.kids.last()?;
        let row = (0..columns)
            .map(|i| match last.kids[i].ty {
                Ty::Header => Node::filled(Ty::Header),
                _ => Node::filled(Ty::Cell),
            })
            .collect();
        table.kids.push(Node::of(Ty::Row, row));
    }
    for (r, row) in cells.into_iter().enumerate() {
        for (c, cell) in row.into_iter().enumerate() {
            table.kids[top + r].kids[left + c] = cell;
        }
    }
    let text = |table: &Node, row: usize, column: usize, last: bool| {
        let before_row: usize = table.kids[..row].iter().map(Node::size).sum();
        let before_cell: usize = table.kids[row].kids[..column].iter().map(Node::size).sum();
        let cell = &table.kids[row].kids[column];
        let start = table_start + 1 + before_row + 1 + before_cell;
        if last {
            start + cell.size() - 2
        } else {
            start + 2
        }
    };
    let from = text(&table, top, left, false);
    let to = text(&table, top + height - 1, left + width - 1, true);
    let mut node = doc;
    for i in path {
        node = &mut node.kids[i];
    }
    *node = table;
    Some((from, to))
}

/// Rows of a table are made as long as its longest (prosemirror-tables' `fixTables`).
pub(crate) fn fix_tables(node: &mut Node, pos: usize, tr_steps: &mut Vec<(usize, usize)>) {
    if node.ty.textblock() {
        return;
    }
    let width = if node.ty == Ty::Table && !merged(node) {
        node.kids.iter().map(|r| r.kids.len()).max().unwrap_or(0)
    } else {
        0
    };
    let first = node.kids.iter().position(|r| r.kids.len() < width);
    let last = node.kids.iter().rposition(|r| r.kids.len() < width);
    let mut at = pos;
    for (i, k) in node.kids.iter_mut().enumerate() {
        if k.kids.len() < width {
            let ty = k.kids.first().map_or(Ty::Cell, |c| c.ty);
            let cells = vec![Node::filled(ty); width - k.kids.len()];
            // The one short row at the top, or under it, is filled from its start.
            let front = (i == 0 || first == i.checked_sub(1)) && last == Some(i);
            let place = if front { at + 1 } else { at + k.size() - 1 };
            tr_steps.push((place, size(&cells)));
            let index = if front { 0 } else { k.kids.len() };
            k.kids.splice(index..index, cells);
        }
        if !k.ty.leaf() {
            fix_tables(k, at + 1, tr_steps);
        }
        at += k.size();
    }
}

fn merged(table: &Node) -> bool {
    table.kids.iter().any(|r| r.kids.iter().any(|c| c.merged))
}

/// Compare positions lazily. A long paragraph needs one entry, not one per byte.
fn symbols(doc: &Node) -> impl DoubleEndedIterator<Item = (u32, &Marks)> + Clone {
    fn visit<'a>(node: &'a Node, out: &mut Vec<(u32, &'a Node)>) {
        for k in &node.kids {
            out.push((256 + k.ty as u32, k));
            if !k.ty.leaf() {
                visit(k, out);
                out.push((1024, k));
            }
        }
    }
    let mut nodes = Vec::new();
    visit(doc, &mut nodes);
    nodes.into_iter().flat_map(|(code, n)| {
        let token = (n.ty != Ty::Text).then_some(code);
        token
            .into_iter()
            .chain(n.text.bytes().map(u32::from))
            .map(move |v| (v, &n.marks))
    })
}

/// Where `new` first differs from `old`, and where the difference ends in each.
pub(crate) fn changed(old: &Node, new: &Node) -> Option<(usize, usize, usize)> {
    let (a, b) = (symbols(old), symbols(new));
    let from = a.clone().zip(b.clone()).take_while(|(x, y)| x == y).count();
    let (was, is) = (size(&old.kids), size(&new.kids));
    if from == is && from == was {
        return None;
    }
    let same = a.rev().zip(b.rev()).take_while(|(x, y)| x == y).count();
    Some((from, was - same, is - same))
}

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Link,
    Strike,
    Italic,
    Code,
    Bold,
}

/// A match of a rule: the whole of it and the part that keeps the mark.
struct Found {
    start: usize,
    end: usize,
    keep: (usize, usize),
    href: String,
}

/// `(?:^|\s)(F(?!\s+F)([^f]+)F(?!\s+F))`, as the old editor's mark rules read.
fn fenced(text: &str, fence: &str, out: &mut Vec<Found>) {
    let one = &fence[..1];
    let again = |s: &str| {
        let after = s.trim_start();
        after.len() < s.len() && after.starts_with(fence)
    };
    let mut at = 0;
    while at <= text.len() {
        if !text.is_char_boundary(at) {
            at += 1;
            continue;
        }
        let lead = text[at..].chars().next();
        let opens = [
            (at == 0).then_some(at),
            lead.filter(|c| c.is_whitespace())
                .map(|c| at + c.len_utf8()),
        ];
        let found = opens.into_iter().flatten().find_map(|open| {
            let inner = text[open..].strip_prefix(fence)?;
            if again(inner) {
                return None;
            }
            let len = inner.find(one).unwrap_or(inner.len());
            let after = inner[len..].strip_prefix(fence)?;
            if len == 0 || again(after) {
                return None;
            }
            let keep = (open + fence.len(), open + fence.len() + len);
            Some(Found {
                start: at,
                end: keep.1 + fence.len(),
                keep,
                href: String::new(),
            })
        });
        match found {
            Some(f) => {
                at = f.end;
                out.push(f);
            }
            None => at += 1,
        }
    }
}

fn matches(rule: Rule, text: &str) -> Vec<Found> {
    let mut out = Vec::new();
    match rule {
        Rule::Bold => {
            fenced(text, "**", &mut out);
            fenced(text, "__", &mut out);
            out.sort_by_key(|f| f.start);
        }
        Rule::Italic => {
            fenced(text, "*", &mut out);
            fenced(text, "_", &mut out);
            out.sort_by_key(|f| f.start);
        }
        Rule::Strike => fenced(text, "~~", &mut out),
        Rule::Code => {
            let mut at = 0;
            while let Some(open) = text[at..].find('`').map(|i| at + i) {
                let len = text[open + 1..].find('`');
                let close = len.map(|l| open + 1 + l);
                match close {
                    Some(close) if close > open + 1 && !text[close + 1..].starts_with('`') => {
                        if !text[..open].ends_with('`') {
                            out.push(Found {
                                start: open,
                                end: close + 1,
                                keep: (open + 1, close),
                                href: String::new(),
                            });
                        }
                        at = close + 1;
                    }
                    _ => at = open + 1,
                }
            }
        }
        Rule::Link => {
            for (start, end, href) in links::find(text) {
                if links::auto(&text[start..end]) && crate::parse::allowed(&text[start..end]) {
                    out.push(Found {
                        start,
                        end,
                        keep: (start, end),
                        href,
                    });
                }
            }
        }
    }
    out
}

/// A block's content, handed out from its start on, so that many matches cost one walk.
struct Pieces<'a> {
    kids: &'a [Node],
    /// The next node, and the bytes of it already handed out.
    next: usize,
    used: usize,
    at: usize,
}

impl Pieces<'_> {
    /// What lies from here to byte `to` of the block.
    fn upto(&mut self, to: usize) -> Vec<Node> {
        let mut out = Vec::new();
        while self.at < to
            && let Some(k) = self.kids.get(self.next)
        {
            let left = k.size() - self.used;
            let take = left.min(to - self.at);
            if k.ty == Ty::Text {
                let text = &k.text[self.used..self.used + take];
                add(&mut out, Node::text(text, k.marks.clone()));
            } else {
                out.push(k.clone());
            }
            self.at += take;
            self.used += take;
            if take == left {
                self.next += 1;
                self.used = 0;
            }
        }
        out
    }
}

fn set_mark(rule: Rule, href: &str, m: &mut Marks) {
    match rule {
        Rule::Code => {
            *m = Marks {
                code: true,
                ..Marks::default()
            }
        }
        _ if m.code => {}
        Rule::Link => m.link = Some((href.to_owned(), String::new())),
        Rule::Bold => m.bold = true,
        Rule::Italic => m.italic = true,
        Rule::Strike => m.strike = true,
    }
}

/// One rule over every textblock that the paste changed.
struct Pass {
    rule: Rule,
    /// What the paste changed, in the document before the rule ran.
    changed: (usize, usize),
    /// What the fences took so far, and where, in the document as it is after.
    removed: usize,
    steps: Vec<(usize, usize)>,
}

impl Pass {
    /// `pos` is where `node`'s content starts. False when a match meets code, which calls the
    /// whole rule off.
    fn run(&mut self, node: &mut Node, mut pos: usize) -> bool {
        for k in &mut node.kids {
            let size = k.size();
            let (from, to) = self.changed;
            if pos < to && pos + size > from && !k.ty.leaf() {
                if !k.ty.textblock() {
                    if !self.run(k, pos + 1) {
                        return false;
                    }
                } else if k.ty != Ty::Code && !self.block(k, pos) {
                    return false;
                }
            }
            pos += size;
        }
        true
    }

    fn block(&mut self, block: &mut Node, pos: usize) -> bool {
        let mut text = String::new();
        for k in &block.kids {
            match k.ty {
                Ty::Text => text.push_str(&k.text),
                // A line break is one byte here and no space to the rules.
                _ => text.push('\u{1}'),
            }
        }
        let (from, to) = self.changed;
        let mut a = from.saturating_sub(pos).min(text.len());
        let mut b = to.saturating_sub(pos).min(text.len());
        while !text.is_char_boundary(a) {
            a -= 1;
        }
        while !text.is_char_boundary(b) {
            b += 1;
        }
        if a >= b {
            return true;
        }
        let found = matches(self.rule, &text[a..b]);
        if found.is_empty() {
            return true;
        }
        let mut pieces = Pieces {
            kids: &block.kids,
            next: 0,
            used: 0,
            at: 0,
        };
        let mut out: Vec<Node> = Vec::new();
        // Where the block's content starts now.
        let base = pos - self.removed + 1;
        let mut gone = 0;
        let mut done = 0;
        for f in found {
            let (start, end) = (a + f.start, a + f.end);
            let keep = (a + f.keep.0, a + f.keep.1);
            if start < done {
                continue;
            }
            done = end;
            // The fences go; spaces before the opening one stay.
            let matched = &text[start..];
            let lead = start + matched.len() - matched.trim_start().len();
            out = append(out, pieces.upto(lead));
            pieces.upto(keep.0);
            let mut kept = pieces.upto(keep.1);
            let tail = pieces.upto(end);
            // Code takes no other mark, and the rule is off when it meets some.
            if self.rule != Rule::Code && kept.iter().chain(&tail).any(|k| k.marks.code) {
                return false;
            }
            for k in &mut kept {
                set_mark(self.rule, &f.href, &mut k.marks);
            }
            out = append(out, kept);
            if end > keep.1 {
                let tail = base + keep.1 - gone;
                self.steps.push((tail, tail + (end - keep.1)));
            }
            if keep.0 > lead {
                let head = base + lead - gone;
                self.steps.push((head, head + (keep.0 - lead)));
            }
            gone += (keep.0 - lead) + (end - keep.1);
        }
        out = append(out, pieces.upto(usize::MAX));
        block.kids = out;
        self.removed += gone;
        true
    }
}

/// TipTap's paste rules, over what the paste changed.
fn run_rules(old: &Node, tr: &mut Tr) {
    fn possible(node: &Node, rule: Rule) -> bool {
        match node.ty {
            Ty::Text => match rule {
                Rule::Link => node.text.contains(['.', ':', '@']),
                Rule::Italic | Rule::Bold => node.text.contains(['*', '_']),
                Rule::Strike => node.text.contains('~'),
                Rule::Code => node.text.contains('`'),
            },
            Ty::Code => false,
            _ => node.kids.iter().any(|k| possible(k, rule)),
        }
    }
    for rule in [
        Rule::Link,
        Rule::Strike,
        Rule::Italic,
        Rule::Code,
        Rule::Bold,
    ] {
        if !possible(&tr.doc, rule) {
            continue;
        }
        let Some((from, _, to)) = changed(old, &tr.doc) else {
            return;
        };
        if from == to {
            return;
        }
        let mut pass = Pass {
            rule,
            changed: (from.saturating_sub(1), to.saturating_sub(1)),
            removed: 0,
            steps: Vec::new(),
        };
        let mut edited = tr.doc.clone();
        if !pass.run(&mut edited, 0) {
            continue;
        }
        for (a, b) in pass.steps {
            tr.note_delete(a, b);
        }
        tr.doc = edited;
    }
}

/// Whether any of these words may be a link.
fn takes_link(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n.ty {
        Ty::Text => !n.marks.code,
        Ty::Code => false,
        _ => takes_link(&n.kids),
    })
}

/// A selection dragged to the very start of another cell stays in its own (prosemirror-tables'
/// `normalizeSelection`).
fn in_cell(doc: &Node, from: usize, to: usize) -> (usize, usize) {
    let (f, t) = (Resolved::new(doc, from), Resolved::new(doc, to));
    let cell = |at: &Resolved| cell_depth(at).map(|depth| at.before(depth));
    if cell(&f) != cell(&t) && t.parent_offset() == 0 {
        // Only the border between two cells is covered: nothing is selected.
        if from == f.end(f.depth()) && to - from <= 6 {
            return (from, from);
        }
        (f.start(f.depth()), f.end(f.depth()))
    } else {
        (from, to)
    }
}

/// The slice of one node, which the old editor puts in as a node.
fn single(slice: &Slice) -> Option<&Node> {
    (slice.open_start == 0 && slice.open_end == 0 && slice.content.len() == 1)
        .then(|| &slice.content[0])
}

fn insert_point(doc: &Node, pos: usize, ty: Ty) -> Option<usize> {
    let at = Resolved::new(doc, pos);
    let fits = |d: usize, index: usize| at.node(d).ty.takes(index, ty);
    if fits(at.depth(), at.index(at.depth())) {
        return Some(pos);
    }
    if at.parent_offset() == 0 {
        for d in (0..at.depth()).rev() {
            if fits(d, at.index(d)) {
                return Some(at.before(d + 1));
            }
            if at.index(d) > 0 {
                return None;
            }
        }
    }
    if at.parent_offset() == size(&at.parent().kids) {
        for d in (0..at.depth()).rev() {
            if fits(d, at.index_after(d)) {
                return Some(at.after(d + 1));
            }
            if at.index_after(d) < at.node(d).kids.len() {
                return None;
            }
        }
    }
    None
}

/// Puts a node in place of the selection; returns where the caret goes.
pub(crate) fn replace_with(tr: &mut Tr, mut from: usize, mut to: usize, node: Node) -> usize {
    if !node.ty.inline()
        && from == to
        && !Resolved::new(&tr.doc, from).parent().kids.is_empty()
        && let Some(point) = insert_point(&tr.doc, from, node.ty)
    {
        (from, to) = (point, point);
    }
    let back = node.ty.inline();
    let before = tr.steps.len();
    tr.replace_range(from, to, &Slice::new(vec![node], 0, 0));
    caret_after(tr, before, back, from)
}

fn caret_after(tr: &Tr, before: usize, back: bool, from: usize) -> usize {
    match tr.steps.last() {
        Some(step) if tr.steps.len() > before => near(&tr.doc, step.end(), back),
        _ => near(&tr.doc, from, false),
    }
}

impl Editor {
    pub fn paste(&mut self, text: &str) {
        self.paste_clip(Clip {
            text,
            ..Clip::default()
        });
    }

    pub fn paste_clip(&mut self, clip: Clip) {
        if self.sel.hold == Hold::Cells {
            return self.paste_cells(clip);
        }
        let whole = self.all_selected;
        let (doc, spots, from, to) = self.selected();
        let context = Resolved::new(&doc, from);
        let marks = self.marks_at(self.sel.start());
        let parsed = parse(clip, &context, marks);
        let own = parsed.as_ref().map(|p| p.own);
        let slice = parsed.map(|p| p.slice).unwrap_or_default();
        let in_code = context.parent().ty == Ty::Code;
        let mut tr = Tr::new(doc.clone());
        let mut select = None;
        let caret;
        let mut rules = false;
        let text = clip.text;
        let language = clip.vscode.and_then(vscode_language);
        let empty = from == to;
        // Over code, which takes no link, the address is pasted like any words.
        let linked = (!empty && takes_link(&cut(&doc.kids, from, to))).then(|| {
            let mut words = String::new();
            slice.content.iter().for_each(|n| text_of(n, &mut words));
            let found = links::find(&words).into_iter().next();
            found
                .filter(|(a, b, _)| *a == 0 && *b == words.len() && links::auto(&words))
                .map(|(_, _, href)| href)
        });
        let numbers = (clip.html.is_none_or(|h| h.trim().is_empty()) && !text.is_empty())
            .then(|| numbered(text))
            .flatten();
        if let Some(language) = language.filter(|_| !in_code && !text.is_empty()) {
            let mut code = Node::new(Ty::Code);
            code.lang = language;
            add(
                &mut code.kids,
                Node::text(
                    &text.replace("\r\n", "\n").replace('\r', "\n"),
                    Marks::default(),
                ),
            );
            let mut at = replace_with(&mut tr, from, to, code);
            if Resolved::new(&tr.doc, at).parent().ty != Ty::Code {
                at = near(&tr.doc, at.saturating_sub(2), false);
            }
            caret = at;
        } else if let Some(href) = linked.flatten() {
            let ranges = self.selected_ranges();
            self.record();
            self.restyled();

            for (i, a, b) in ranges {
                if self.blocks[i].is_code() {
                    continue;
                }
                let block = Rc::make_mut(&mut self.blocks[i]);
                for run in crate::edit::split_runs(&mut block.runs, a, b) {
                    set_mark(Rule::Link, &href, &mut run.marks);
                }
                crate::parse::merge(&mut block.runs);
            }
            return;
        } else if let Some(list) = numbers {
            caret = replace_with(&mut tr, from, to, list);
        } else if let Some(cells) = cell_depth(&context).and_then(|_| pasted_cells(&slice)) {
            let Some((a, b)) = insert_cells(&mut tr.doc, from, cells) else {
                return;
            };
            tr.note_delete(0, 0);
            select = Some((a, b));
            caret = b;
        } else {
            let Some(own) = own else { return };
            // A paste with no supported content leaves the gap where it was.
            if slice.content.is_empty() && matches!(self.sel.hold, Hold::Gap { .. }) {
                return;
            }
            rules = !own;
            caret = match single(&slice) {
                Some(node) => {
                    let mut node = node.clone();
                    if node.ty.inline() && clip.plain {
                        node.marks = self.marks_at(self.sel.start());
                    }
                    replace_with(&mut tr, from, to, node)
                }
                None => {
                    // Where the caret goes: after inline content, else before the next.
                    let mut last = slice.content.last();
                    let mut parent = None;
                    for _ in 0..slice.open_end {
                        parent = last;
                        last = last.and_then(|n| n.kids.last());
                    }
                    let back = match last {
                        Some(n) => n.ty.inline(),
                        None => parent.is_some_and(|p| p.ty.textblock()),
                    };
                    let before = tr.steps.len();
                    tr.replace_range(from, to, &slice);
                    caret_after(&tr, before, back, from)
                }
            };
        }
        let mut caret = caret;
        if rules {
            let before = tr.steps.len();
            run_rules(&doc, &mut tr);
            for step in &tr.steps[before..] {
                caret = step.map(caret, true);
            }
        }
        let mut padded = Vec::new();
        fix_tables(&mut tr.doc, 0, &mut padded);
        let shift = |p: usize| {
            padded
                .iter()
                .fold(p, |p, &(at, n)| if p >= at { p + n } else { p })
        };
        let select = select.unwrap_or((caret, caret));
        let select = (shift(select.0), shift(select.1));
        for (at, n) in padded {
            tr.note_insert(at, n);
        }
        self.take_tree(tr, &spots, whole, select);
    }

    /// prosemirror-tables' `handlePaste` over picked cells: the pasted ones, or anything else
    /// as one, repeat or are cut to fill the rectangle.
    fn paste_cells(&mut self, clip: Clip) {
        let Some(picked) = self.picked_cells() else {
            return;
        };
        let (rows, columns) = (picked.len(), picked[0].len());
        let doc = from_blocks(&self.blocks);
        let spots = places(&doc, true);
        let start = spots[picked[0][0]].0;
        let context = Resolved::new(&doc, start);
        let Some(parsed) = parse(clip, &context, Marks::default()) else {
            return;
        };
        let cells = pasted_cells(&parsed.slice).unwrap_or_else(|| {
            let mut kids = parsed.slice.content.clone();
            if kids.first().is_none_or(|n| n.ty.inline()) {
                kids = vec![Node::of(Ty::Paragraph, kids)];
            }
            vec![vec![Node::of(Ty::Cell, kids)]]
        });
        let cells: Vec<Vec<Node>> = (0..rows)
            .map(|r| {
                let row = &cells[r % cells.len()];
                (0..columns).map(|c| row[c % row.len()].clone()).collect()
            })
            .collect();
        let ends = [self.sel.anchor.block, self.sel.head.block].map(|i| {
            picked.iter().enumerate().find_map(|(r, row)| {
                let cell = self.blocks[i].cell();
                let c = row.iter().position(|&j| self.blocks[j].cell() == cell)?;
                Some((r, c))
            })
        });
        let mut tr = Tr::new(doc.clone());
        if insert_cells(&mut tr.doc, start, cells).is_none() {
            return;
        }
        tr.note_delete(0, 0);
        fix_tables(&mut tr.doc, 0, &mut Vec::new());
        let first = picked[0][0];
        self.take_tree(tr, &spots, false, (start, start));
        let Some(grid) = self.grid(first) else {
            return;
        };
        let Some((top, left)) = self.cell_spot(&grid, first) else {
            return;
        };
        if let [Some(a), Some(h)] = ends {
            let at = |(r, c): (usize, usize)| grid.get(top + r)?.get(left + c).copied();
            if let Some((a, h)) = at(a).zip(at(h)) {
                self.pick_cells(a, h);
            }
        }
    }

    /// The tree becomes the document as one step to undo.
    pub(crate) fn take_tree(
        &mut self,
        tr: Tr,
        spots: &[(usize, usize)],
        whole: bool,
        select: (usize, usize),
    ) {
        self.record();
        self.adopt(&tr, spots, whole, select);
        self.clear_emptied();
        self.pending = None;
    }

    /// Puts the changed tree in place of the document, highlights kept on their words.
    pub(crate) fn adopt(
        &mut self,
        tr: &Tr,
        spots: &[(usize, usize)],
        whole: bool,
        select: (usize, usize),
    ) {
        let marked: Vec<(usize, usize)> = self
            .marked
            .iter()
            .map(|&(a, b)| {
                let a = tr.map(spots[a.block].0 + a.offset, true);
                (a, tr.map(spots[b.block].0 + b.offset, false).max(a))
            })
            .collect();
        let mut next = self.next_id;
        let mut blocks = to_blocks(&tr.doc, &mut next);
        self.next_id = next;
        if blocks.is_empty() {
            blocks.push(crate::Block::new(Vec::new(), crate::Kind::Paragraph));
        }
        // A block that did not change stays the same one, so that undo stores little.
        let mut kept = std::mem::take(&mut self.blocks).into_iter().peekable();
        self.blocks = blocks
            .into_iter()
            .map(|b| match kept.next_if(|o| **o == b) {
                Some(o) => o,
                None => Rc::new(b),
            })
            .collect();
        self.steps.extend(tr.steps.iter().map(Step::places));
        if !tr.steps.is_empty() {
            self.pending = None;
        }
        let after = places(&tr.doc, true);
        self.marked = if whole {
            Vec::new()
        } else {
            marked
                .into_iter()
                .map(|(a, b)| (to_pos(&after, a), to_pos(&after, b)))
                .collect()
        };
        self.sel = Selection {
            anchor: to_pos(&after, select.0),
            head: to_pos(&after, select.1),
            hold: Hold::Text,
        };
        self.all_selected = false;
        self.finish();
    }

    /// The selection as the old editor puts it on the clipboard: plain text and HTML.
    pub fn copy(&self) -> Option<(String, String)> {
        if self.sel.hold == Hold::Cells {
            return self.copy_cells();
        }
        if self.sel.hold != Hold::Text {
            // The picked node alone, with nothing of what it is in.
            let (doc, _, from, to) = self.selected();
            let mut alone = Node::new(Ty::Doc);
            alone.kids = cut_node(&doc, from, to)?;
            let end = size(&alone.kids);
            return Some(serialize(&alone, 0, end));
        }
        if self.all_selected {
            let doc = from_blocks(&self.blocks);
            return Some(serialize(&doc, 0, size(&doc.kids)));
        }
        if self.sel.is_empty() {
            return None;
        }
        let (doc, a, b) = selected_blocks(&self.blocks, self.sel.start(), self.sel.end());
        let (from, to) = in_cell(&doc, a, b);
        (from < to).then(|| serialize(&doc, from, to))
    }

    /// `copy`, and takes the selection away.
    pub fn cut(&mut self) -> Option<(String, String)> {
        if self.sel.hold == Hold::Cells {
            let copied = self.copy_cells();
            self.delete_cells(Chord::Other);
            return copied;
        }
        let (doc, spots, from, to) = self.selected();
        if from >= to {
            return None;
        }
        let copied = serialize(&doc, from, to);
        let whole = self.all_selected;

        // TipTap clears the containers too when all of the text went.
        let texts_before = places(&doc, false);
        let mut tr = Tr::new(doc);
        tr.delete_range(from, to);
        let all = texts_before.first().is_some_and(|t| from <= t.0)
            && texts_before.last().is_some_and(|t| to >= t.1);
        let mut left = String::new();
        text_of(&tr.doc, &mut left);
        if all && left.is_empty() && size(&tr.doc.kids) <= 4 {
            tr.doc.kids = vec![Node::new(Ty::Paragraph)];
        }
        let mut caret = caret_after(&tr, 0, false, from).min(size(&tr.doc.kids));
        let mut padded = Vec::new();
        fix_tables(&mut tr.doc, 0, &mut padded);
        for (at, n) in padded {
            caret += if caret >= at { n } else { 0 };
            tr.note_insert(at, n);
        }
        self.take_tree(tr, &spots, whole, (caret, caret));
        Some(copied)
    }

    /// The document as a tree, and the selection's ends in it.
    pub(crate) fn selected(&self) -> (Node, Vec<(usize, usize)>, usize, usize) {
        let doc = from_blocks(&self.blocks);
        let spots = places(&doc, true);
        let tree = |p: Pos| spots[p.block].0 + p.offset;
        let (from, to) = if self.all_selected {
            (0, size(&doc.kids))
        } else if self.sel.hold != Hold::Text {
            self.held_range(&doc, &spots)
        } else {
            in_cell(&doc, tree(self.sel.start()), tree(self.sel.end()))
        };
        (doc, spots, from, to)
    }
}

impl Editor {
    /// Where the picked piece starts and ends in the tree, or twice the place of the gap.
    fn held_range(&self, doc: &Node, spots: &[(usize, usize)]) -> (usize, usize) {
        let i = self.sel.head.block;
        let at = Resolved::new(doc, spots[i].0);
        // A rule's place is before it, a text's inside it.
        let rule = self.blocks[i].kind == Kind::Rule;
        let range = |depth: usize| {
            if rule && depth == at.depth() {
                (spots[i].0, spots[i].0 + 1)
            } else {
                (at.before(depth + 1), at.after(depth + 1))
            }
        };
        match self.sel.hold {
            Hold::Text | Hold::Cells => (spots[i].0, spots[i].0),
            Hold::Node(depth) => range(depth),
            Hold::Gap { depth, after } => {
                let (from, to) = range(depth);
                let at = if after { to } else { from };
                (at, at)
            }
        }
    }

    /// Takes the picked piece away (ProseMirror's `deleteSelection`); the next one, or the line
    /// after it, is selected.
    pub(crate) fn delete_held(&mut self) {
        let (doc, spots, from, to) = self.selected();
        let mut tr = Tr::new(doc);
        tr.replace_range(from, to, &Slice::default());
        let at = tr.map(from, false);
        let after = places(&tr.doc, true);
        // A rule that follows is picked in turn.
        let rule = after.iter().position(|p| p.0 >= at);
        let caret = near(&tr.doc, at, false);
        self.take_tree(tr, &spots, false, (caret, caret));
        if let Some(i) = rule.filter(|&i| self.blocks[i].kind == Kind::Rule) {
            self.pick(i);
        }
    }

    /// Text typed at a picked piece or at the gap takes its place (ProseMirror's
    /// `replaceSelectionWith`).
    pub(crate) fn type_held(&mut self, text: &str, marks: Marks) {
        let (doc, spots, from, to) = self.selected();
        let mut tr = Tr::new(doc);
        let node = Node::text(text, marks);
        let caret = replace_with(&mut tr, from, to, node);
        self.take_tree(tr, &spots, false, (caret, caret));
        self.shortcut(text);
        self.finish();
    }

    /// ⇧↵ there: a line that holds a break.
    pub(crate) fn break_held(&mut self) {
        let (doc, spots, from, to) = self.selected();
        let mut tr = Tr::new(doc);
        let caret = replace_with(&mut tr, from, to, Node::new(Ty::Break));
        self.take_tree(tr, &spots, false, (caret, caret));
    }

    /// Enter there: an empty line after the piece, or before it when it comes first
    /// (ProseMirror's `createParagraphNear`).
    pub(crate) fn open_line(&mut self) {
        let (doc, spots, from, to) = self.selected();
        let (start, end) = (Resolved::new(&doc, from), Resolved::new(&doc, to));
        let first =
            start.parent_offset() == 0 && end.index_after(end.depth()) < end.parent().kids.len();
        let side = if first { from } else { to };
        let parent = Resolved::new(&doc, side).parent().ty;
        // A list takes only items.
        if !parent.takes(1, Ty::Paragraph) {
            return;
        }
        let mut tr = Tr::new(doc);
        tr.replace(
            side,
            side,
            &Slice::new(vec![Node::new(Ty::Paragraph)], 0, 0),
        );
        self.take_tree(tr, &spots, false, (side + 1, side + 1));
    }
}

/// The node that stands at `from..to`.
fn cut_node(doc: &Node, from: usize, to: usize) -> Option<Vec<Node>> {
    let at = Resolved::new(doc, from);
    (from < to).then(|| at.node_after().into_iter().collect())
}

/// The clipboard's HTML of the table that is all of `doc`, however deep it lies: the table
/// itself when `whole`, else its rows, as prosemirror-tables' `content` gives them.
pub(crate) fn picked_html(doc: &Node, whole: bool) -> Option<String> {
    let mut table = doc.kids.first()?;
    while table.ty != Ty::Table {
        table = table.kids.first()?;
    }
    if whole {
        let alone = Node::of(Ty::Doc, vec![table.clone()]);
        return Some(serialize(&alone, 1, table.size() - 1).1);
    }
    let mut rows = String::new();
    html::write(&table.kids, &mut rows);
    Some(format!(
        "<table data-pm-slice=\"1 1 -2 []\"><tbody>{rows}</tbody></table>"
    ))
}

/// The plain text and HTML of `from..to` in a document that is only read.
pub fn copy_between(blocks: &[Block], from: Pos, to: Pos) -> (String, String) {
    let (doc, a, b) = selected_blocks(blocks, from, to);
    serialize(&doc, a, b)
}

// Each block already carries all its ancestors, even deep inside a list or table.
fn selected_blocks(
    blocks: &[impl std::borrow::Borrow<Block>],
    from: Pos,
    to: Pos,
) -> (Node, usize, usize) {
    let doc = from_blocks(&blocks[from.block..=to.block]);
    let spots = places(&doc, true);
    (
        doc,
        spots[0].0 + from.offset,
        spots[to.block - from.block].0 + to.offset,
    )
}

/// ProseMirror's `serializeForClipboard` of the range `from..to`.
fn serialize(doc: &Node, from: usize, to: usize) -> (String, String) {
    let (f, t) = (Resolved::new(doc, from), Resolved::new(doc, to));
    let mut text = String::new();
    html::text_between(&doc.kids, from, to, 0, &mut text);
    // The old editor's copy holds the parents down from the top.
    let (mut open_start, mut open_end) = (f.depth(), t.depth());
    let mut content = cut(&doc.kids, from, to);
    let mut names: Vec<String> = Vec::new();
    while open_start > 1 && open_end > 1 && content.len() == 1 && content[0].kids.len() == 1 {
        open_start -= 1;
        open_end -= 1;
        let node = content.remove(0);
        names.push(format!("\"{}\",{}", name(node.ty), attributes(&node)));
        content = node.kids;
    }
    let mut out = String::new();
    html::write(&content, &mut out);
    let mut wrappers = 0;
    let need: &[&str] = match content.first().map(|n| n.ty) {
        Some(Ty::Row) => &["table", "tbody"],
        Some(Ty::Cell | Ty::Header) => &["table", "tbody", "tr"],
        _ => &[],
    };
    for tag in need.iter().rev() {
        out = format!("<{tag}>{out}</{tag}>");
        wrappers += 1;
    }
    let slice = if wrappers > 0 {
        format!(" -{wrappers}")
    } else {
        String::new()
    };
    let data = format!(
        " data-pm-slice=\"{open_start} {open_end}{slice} [{}]\"",
        names.join(",").replace('"', "&quot;")
    );
    // A table's own width comes after; elsewhere the data is the last attribute.
    if let Some(rest) = out.strip_prefix("<table") {
        out = format!("<table{data}{rest}");
    } else if out.starts_with('<')
        && let Some(end) = out.find('>')
    {
        out.insert_str(end, &data);
    }
    (text, out)
}

fn name(ty: Ty) -> &'static str {
    match ty {
        Ty::Bullet => "bulletList",
        Ty::Ordered => "orderedList",
        Ty::Item => "listItem",
        Ty::TaskList => "taskList",
        Ty::TaskItem => "taskItem",
        Ty::Quote => "blockquote",
        Ty::Table => "table",
        Ty::Row => "tableRow",
        Ty::Cell => "tableCell",
        Ty::Header => "tableHeader",
        _ => "paragraph",
    }
}

fn attributes(node: &Node) -> String {
    match node.ty {
        Ty::Bullet => format!("{{\"tight\":{}}}", node.tight),
        Ty::Ordered => format!(
            "{{\"tight\":{},\"start\":{},\"type\":null}}",
            node.tight, node.start
        ),
        Ty::TaskItem => format!("{{\"checked\":{}}}", node.checked),
        Ty::Cell | Ty::Header => {
            "{\"colspan\":1,\"rowspan\":1,\"colwidth\":null,\"align\":null}".to_owned()
        }
        _ => "{}".to_owned(),
    }
}

/// The language in VS Code's clipboard data: the `mode` of its JSON.
fn vscode_language(data: &str) -> Option<String> {
    let rest = &data[data.find("\"mode\"")? + 6..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mode = &rest[..rest.find('"')?];
    (!mode.is_empty()).then(|| mode.to_owned())
}
