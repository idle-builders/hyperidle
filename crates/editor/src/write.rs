//! Blocks to Markdown: a port of what the old editor saves with (prosemirror-markdown with
//! tiptap-markdown's changes), so that the same document gives the same bytes.

use std::rc::Rc;

use crate::{Block, Frame, Kind, ListKind, Marks};

enum Node<'a> {
    Leaf(&'a Block),
    Branch(Frame, Vec<Node<'a>>),
}

/// The blocks as a tree: neighbours sharing a container id are its children.
fn tree(blocks: &[Rc<Block>], depth: usize) -> Vec<Node<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < blocks.len() {
        let Some(&frame) = blocks[i].path.get(depth) else {
            out.push(Node::Leaf(&blocks[i]));
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < blocks.len()
            && blocks[j]
                .path
                .get(depth)
                .is_some_and(|f| f.id() == frame.id())
        {
            j += 1;
        }
        out.push(Node::Branch(frame, tree(&blocks[i..j], depth + 1)));
        i = j;
    }
    out
}

fn has_words(node: &Node) -> bool {
    match node {
        Node::Leaf(b) => b.runs.iter().any(|r| !r.text.trim().is_empty()),
        Node::Branch(_, children) => children.iter().any(has_words),
    }
}

pub(crate) fn write(blocks: &[Rc<Block>]) -> String {
    let mut w = Writer::default();
    w.content(&tree(blocks, 0));
    w.out
}

/// What has been closed and waits for its blank line: a list of one kind, or anything else.
type Closed = Option<std::mem::Discriminant<ListKind>>;

#[derive(Default)]
struct Writer {
    out: String,
    delim: String,
    closed: Option<Closed>,
    tight: bool,
    at_block_start: bool,
    in_table: bool,
    autolink: bool,
    /// Open marks whose delimiters may have to move inwards: delimiter, start, end.
    inlines: Vec<(&'static str, usize, Option<usize>)>,
}

#[derive(Clone, PartialEq)]
enum Mark {
    Link(String, String),
    Bold,
    Code,
    Italic,
    Strike,
}

impl Mark {
    fn of(m: &Marks) -> Vec<Mark> {
        let mut out = Vec::new();
        if let Some((href, title)) = &m.link {
            out.push(Mark::Link(href.clone(), title.clone()));
        }
        out.extend(m.bold.then_some(Mark::Bold));
        out.extend(m.code.then_some(Mark::Code));
        out.extend(m.italic.then_some(Mark::Italic));
        out.extend(m.strike.then_some(Mark::Strike));
        out
    }
    /// May be opened and closed in another order.
    fn mixable(&self) -> bool {
        matches!(self, Mark::Link(..) | Mark::Bold | Mark::Italic)
    }
    fn delimiter(&self) -> Option<&'static str> {
        match self {
            Mark::Bold => Some("**"),
            Mark::Italic => Some("*"),
            Mark::Strike => Some("~~"),
            _ => None,
        }
    }
}

/// One piece of a line: text with one set of marks, or a hard break.
#[derive(Clone)]
struct Inline {
    text: String,
    marks: Vec<Mark>,
    br: bool,
}

fn inlines(block: &Block) -> Vec<Inline> {
    let mut out = Vec::new();
    for run in &block.runs {
        let marks = Mark::of(&run.marks);
        if run.marks.soft {
            out.push(Inline {
                text: run.text.clone(),
                marks,
                br: false,
            });
            continue;
        }
        for (i, part) in run.text.split('\n').enumerate() {
            if i > 0 {
                out.push(Inline {
                    text: String::new(),
                    marks: marks.clone(),
                    br: true,
                });
            }
            if !part.is_empty() {
                out.push(Inline {
                    text: part.to_owned(),
                    marks: marks.clone(),
                    br: false,
                });
            }
        }
    }
    // Words of the same marks are one node to the old writer, which escapes each of its lines
    // the same way.
    out.dedup_by(|next, first| {
        let one = !next.br && !first.br && next.marks == first.marks;
        if one {
            first.text.push_str(&next.text);
        }
        one
    });
    out
}

impl Writer {
    fn at_blank(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n')
    }

    fn flush_close(&mut self, size: usize) {
        if self.closed.take().is_none() {
            return;
        }
        if !self.at_blank() {
            self.out.push('\n');
        }
        for _ in 1..size {
            self.out.push_str(self.delim.trim_end());
            self.out.push('\n');
        }
    }

    fn put(&mut self, content: &str) {
        self.flush_close(2);
        if !self.delim.is_empty() && self.at_blank() {
            self.out.push_str(&self.delim);
        }
        self.out.push_str(content);
    }

    fn ensure_new_line(&mut self) {
        if !self.at_blank() {
            self.out.push('\n');
        }
    }

    fn close(&mut self) {
        self.closed = Some(None);
    }

    fn text(&mut self, text: &str, escape: bool) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.put("");
            if escape {
                let line = esc(line, self.at_block_start);
                self.out.push_str(&line);
            } else {
                if line.starts_with('[') && self.out.ends_with('!') && !self.out.ends_with("\\!") {
                    self.out.pop();
                    self.out.push_str("\\!");
                }
                self.out.push_str(line);
            }
        }
    }

    fn content(&mut self, nodes: &[Node]) {
        let mut ordered_before = 0;
        for node in nodes {
            let ordered = matches!(
                node,
                Node::Branch(
                    Frame::List {
                        kind: ListKind::Ordered(_),
                        ..
                    },
                    _
                )
            );
            self.node(node, ordered_before);
            ordered_before = if ordered { ordered_before + 1 } else { 0 };
            self.trim_marks();
        }
    }

    fn node(&mut self, node: &Node, ordered_before: usize) {
        match node {
            Node::Leaf(b) => {
                match &b.kind {
                    Kind::Paragraph => self.line(&inlines(b), true),
                    Kind::Heading(level) => {
                        self.put(&format!("{} ", "#".repeat(*level as usize)));
                        self.line(&inlines(b), false);
                    }
                    Kind::Code(lang) => {
                        self.put(&format!("```{lang}\n"));
                        self.text(&b.text(), false);
                        self.ensure_new_line();
                        self.put("```");
                    }
                    Kind::Rule => self.put("---"),
                }
                self.close();
            }
            Node::Branch(Frame::Quote(_), children) => {
                self.put("> ");
                let old = self.delim.clone();
                self.delim.push_str("> ");
                self.content(children);
                self.delim = old;
                self.close();
            }
            Node::Branch(Frame::List { kind, tight, .. }, items) => {
                self.list(*kind, *tight, items, ordered_before)
            }
            Node::Branch(Frame::Table(_), rows) => self.table(rows),
            Node::Branch(_, children) => self.content(children),
        }
    }

    fn list(&mut self, kind: ListKind, tight: bool, items: &[Node], ordered_before: usize) {
        let this = Some(std::mem::discriminant(&kind));
        if self.closed == Some(this) {
            self.flush_close(3);
        } else if self.tight {
            self.flush_close(1);
        }
        let tight = tight && kind != ListKind::Task;
        let outer = std::mem::replace(&mut self.tight, tight);
        for (i, item) in items.iter().enumerate() {
            if i > 0 && tight {
                self.flush_close(1);
            }
            let Node::Branch(frame, children) = item else {
                continue;
            };
            let (first, indent) = match kind {
                ListKind::Ordered(start) => {
                    let width = (start + items.len() as u64 - 1).to_string().len();
                    let sep = if ordered_before % 2 == 1 { ") " } else { ". " };
                    (
                        format!("{:>width$}{sep}", start + i as u64),
                        " ".repeat(width + 2),
                    )
                }
                _ => ("- ".to_owned(), "  ".to_owned()),
            };
            let old = self.delim.clone();
            self.put(&first);
            self.delim.push_str(&indent);
            if kind == ListKind::Task {
                let checked = matches!(frame, Frame::Item { checked: true, .. });
                self.put(if checked { "[x] " } else { "[ ] " });
            }
            self.content(children);
            self.delim = old;
            self.close();
        }
        self.tight = outer;
        self.closed = Some(this);
    }

    fn table(&mut self, rows: &[Node]) {
        // A table the simple form cannot hold is lost: the old editor writes only its name.
        let simple = rows.iter().enumerate().all(|(i, row)| {
            let Node::Branch(_, cells) = row else { return false };
            cells.iter().all(|cell| {
                matches!(cell, Node::Branch(Frame::Cell { header, merged: false, .. }, c) if *header == (i == 0) && c.len() == 1)
            })
        });
        if !simple {
            self.put("[table]");
            self.close();
            return;
        }
        self.in_table = true;
        for (i, row) in rows.iter().enumerate() {
            let Node::Branch(_, cells) = row else {
                continue;
            };
            self.put("| ");
            for (j, cell) in cells.iter().enumerate() {
                if j > 0 {
                    self.put(" | ");
                }
                let Node::Branch(_, content) = cell else {
                    continue;
                };
                if let Some(first) = content.first().filter(|n| has_words(n)) {
                    self.cell(first);
                }
            }
            self.put(" |");
            self.ensure_new_line();
            if i == 0 {
                self.put(&format!("| {} |", vec!["---"; cells.len()].join(" | ")));
                self.ensure_new_line();
            }
        }
        self.close();
        self.in_table = false;
    }

    /// What a cell holds, as if it were its line: a list or quote made in a cell is written
    /// without its marker.
    fn cell(&mut self, first: &Node) {
        match first {
            // Code's own line breaks stay as they are.
            Node::Leaf(b) if b.is_code() => {
                let mut b = (*b).clone();
                b.runs.iter_mut().for_each(|r| r.marks.soft = true);
                self.line(&inlines(&b), true);
            }
            Node::Leaf(b) => self.line(&inlines(b), true),
            Node::Branch(Frame::List { kind, .. }, items) => {
                for item in items {
                    let Node::Branch(frame, children) = item else {
                        continue;
                    };
                    if *kind == ListKind::Task {
                        let checked = matches!(frame, Frame::Item { checked: true, .. });
                        self.put(if checked { "[x] " } else { "[ ] " });
                    }
                    self.content(children);
                    self.close();
                }
            }
            Node::Branch(_, children) => self.content(children),
        }
    }

    fn line(&mut self, nodes: &[Inline], from_block_start: bool) {
        self.at_block_start = from_block_start;
        let mut active: Vec<Mark> = Vec::new();
        let mut trailing = String::new();
        for index in 0..=nodes.len() {
            let mut node = nodes.get(index).cloned();
            let mut marks = node.as_ref().map(|n| n.marks.clone()).unwrap_or_default();
            if node.as_ref().is_some_and(|n| n.br) {
                marks.retain(|m| {
                    nodes.get(index + 1).is_some_and(|next| {
                        next.marks.contains(m) && (next.br || !next.text.trim().is_empty())
                    })
                });
            }
            // Code is written around its own text, so it goes last and is never left open.
            let code = marks.contains(&Mark::Code);
            if code {
                marks.retain(|m| *m != Mark::Code);
                marks.push(Mark::Code);
            }
            let mut len = marks.len() - usize::from(code);
            // Keep the order of marks already open (prosemirror-markdown renderInline).
            for i in 0..len {
                if !marks[i].mixable() {
                    break;
                }
                if let Some(j) = active
                    .iter()
                    .take_while(|m| m.mixable())
                    .position(|m| *m == marks[i])
                {
                    if i > j {
                        let mark = marks.remove(i);
                        marks.insert(j, mark);
                    } else if j > i {
                        let mark = marks.remove(i);
                        marks.insert((j - 1).min(len - 1), mark);
                    }
                }
            }
            let mut keep = 0;
            while keep < active.len().min(len) && marks[keep] == active[keep] {
                keep += 1;
            }
            let mut leading = std::mem::take(&mut trailing);
            // Spaces at the edge of bold, italic and strike go outside them.
            if let Some(n) = node.as_mut().filter(|n| !n.br) {
                if marks
                    .iter()
                    .any(|m| m.delimiter().is_some() && !active[..keep].contains(m))
                {
                    let lead = n.text.len() - n.text.trim_start().len();
                    if lead > 0 {
                        leading.push_str(&n.text[..lead]);
                        n.text.drain(..lead);
                    }
                }
                if (0..marks.len()).any(|i| {
                    marks[i].delimiter().is_some() && !mark_ahead(nodes, index + 1, &marks[..=i])
                }) {
                    let end = n.text.trim_end().len();
                    trailing = n.text.split_off(end);
                }
                if n.text.is_empty() {
                    node = None;
                    len = active.len();
                }
            }
            if node.is_some() || index == nodes.len() {
                while keep < active.len() {
                    let mark = active.pop().expect("an open mark");
                    self.mark(&mark, false, nodes, index);
                }
            }
            if !leading.is_empty() {
                self.text(&leading, true);
            }
            let Some(n) = node else { continue };
            while active.len() < len {
                let add = marks[active.len()].clone();
                active.push(add.clone());
                self.mark(&add, true, nodes, index);
                self.at_block_start = false;
            }
            if n.br {
                if nodes[index + 1..].iter().any(|n| !n.br) {
                    self.put(if self.in_table { "[hardBreak]" } else { "\\\n" });
                }
                self.trim_marks();
            } else if code {
                let ticks = longest_ticks(&n.text);
                let pad = if ticks > 0 { " " } else { "" };
                let fence = "`".repeat(ticks + 1);
                self.text(&format!("{fence}{pad}{}{pad}{fence}", n.text), false);
            } else {
                if n.text.contains(['<', '>']) {
                    let text = n.text.replace('<', "&lt;").replace('>', "&gt;");
                    self.text(&text, true);
                } else {
                    self.text(&n.text, true);
                }
                self.trim_marks();
            }
            self.at_block_start = false;
        }
        self.at_block_start = false;
    }

    fn mark(&mut self, mark: &Mark, open: bool, nodes: &[Inline], index: usize) {
        if let Some(d) = mark.delimiter() {
            if open {
                self.inlines.push((d, self.out.len(), None));
            } else if let Some(top) = self.inlines.last_mut() {
                top.2 = Some(self.out.len());
            }
        }
        let s = match mark {
            Mark::Link(href, title) => {
                if open {
                    self.autolink = plain_url(href, title, nodes, index);
                    if self.autolink {
                        "<".to_owned()
                    } else {
                        "[".to_owned()
                    }
                } else if std::mem::take(&mut self.autolink) {
                    ">".to_owned()
                } else {
                    let href = href
                        .replace('(', "\\(")
                        .replace(')', "\\)")
                        .replace('"', "\\\"");
                    let title = match title.as_str() {
                        "" => String::new(),
                        t => format!(" \"{}\"", t.replace('"', "\\\"")),
                    };
                    format!("]({href}{title})")
                }
            }
            _ => mark.delimiter().unwrap_or("").to_owned(),
        };
        self.text(&s, false);
    }

    /// Moves a closed mark's delimiters inwards until they count as delimiters.
    fn trim_marks(&mut self) {
        let Some(&(delim, start, Some(end))) = self.inlines.last() else {
            return;
        };
        if start == 0 || end == 0 {
            return;
        }
        self.inlines.pop();
        let n = delim.len();
        if start > self.out.len()
            || end > self.out.len()
            || !self.out.is_char_boundary(start)
            || !self.out.is_char_boundary(end)
        {
            return;
        }
        let mut from = start;
        while let Some(c) = self.out[from..]
            .chars()
            .next()
            .filter(|c| c.is_whitespace())
        {
            from += c.len_utf8();
        }
        let mut to = end;
        if to < from
            || from + n > self.out.len()
            || to + n > self.out.len()
            || !self.out.is_char_boundary(from + n)
            || !self.out.is_char_boundary(to + n)
        {
            return;
        }
        while from + n < to && !flanking(&self.out, from).0 {
            if !self.out.is_char_boundary(from + n) {
                break;
            }
            let Some(c) = self.out[from + n..].chars().next() else {
                break;
            };
            if from + n + c.len_utf8() > self.out.len() {
                break;
            }
            self.out
                .replace_range(from..from + n + c.len_utf8(), &format!("{c}{delim}"));
            from += c.len_utf8();
        }
        while from + n < to && !flanking(&self.out, to).1 {
            if !self.out.is_char_boundary(to)
                || to + n > self.out.len()
                || !self.out.is_char_boundary(to + n)
            {
                break;
            }
            let Some(c) = self.out[..to].chars().next_back() else {
                break;
            };
            self.out
                .replace_range(to - c.len_utf8()..to + n, &format!("{delim}{c}"));
            to -= c.len_utf8();
        }
        if to >= from
            && to - from < n + 1
            && to + n <= self.out.len()
            && self.out.is_char_boundary(from)
            && self.out.is_char_boundary(to + n)
        {
            self.out.replace_range(from..to + n, "");
        }
    }
}

/// Whether the delimiter run starting at `at` can open, and can close.
fn flanking(s: &str, at: usize) -> (bool, bool) {
    let Some(marker) = s[at..].chars().next() else {
        return (false, false);
    };
    let last = s[..at].chars().next_back().unwrap_or(' ');
    let next = s[at..].chars().find(|&c| c != marker).unwrap_or(' ');
    let punct = |c: char| {
        c.is_ascii_punctuation() || (!c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace())
    };
    let left = !next.is_whitespace() && (!punct(next) || last.is_whitespace() || punct(last));
    let right = !last.is_whitespace() && (!punct(last) || next.is_whitespace() || punct(next));
    (left, right)
}

fn mark_ahead(nodes: &[Inline], mut index: usize, marks: &[Mark]) -> bool {
    while let Some(next) = nodes.get(index) {
        if !next.br {
            return next.marks.len() >= marks.len()
                && marks.iter().all(|m| next.marks[..marks.len()].contains(m));
        }
        index += 2;
    }
    false
}

fn longest_ticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

fn plain_url(href: &str, title: &str, nodes: &[Inline], index: usize) -> bool {
    let scheme = href.split_once(':').is_some_and(|(s, _)| {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    let Some(node) = nodes.get(index) else {
        return false;
    };
    let is_link = |m: &Mark| matches!(m, Mark::Link(h, t) if h == href && t == title);
    title.is_empty()
        && scheme
        && !node.br
        && node.text == href
        && node.marks.last().is_some_and(is_link)
        && nodes
            .get(index + 1)
            .is_none_or(|next| !next.marks.iter().any(is_link))
}

fn esc(s: &str, start_of_line: bool) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut prev: Option<char> = None;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let inside_word =
            c == '_' && prev.is_some_and(word) && chars.peek().copied().is_some_and(word);
        if "`*\\~[]_".contains(c) && !inside_word {
            out.push('\\');
        }
        out.push(c);
        prev = Some(c);
    }
    if !start_of_line {
        return out;
    }
    if out.starts_with("+ ") || out.starts_with(['-', '*', '>']) {
        out.insert(0, '\\');
    }
    let indent = out.len() - out.trim_start().len();
    let hashes = out[indent..].len() - out[indent..].trim_start_matches('#').len();
    if (1..=6).contains(&hashes)
        && out[indent + hashes..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        out.insert(indent, '\\');
    }
    let digits = out[indent..].len()
        - out[indent..]
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    let after = &out[indent + digits..];
    if digits > 0
        && let Some(space) = after.strip_prefix('.').and_then(|a| a.chars().next())
        && space.is_whitespace()
    {
        out.replace_range(
            indent + digits..indent + digits + 1 + space.len_utf8(),
            "\\. ",
        );
    }
    out
}
