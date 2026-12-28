//! Clipboard HTML into the schema's nodes (ProseMirror's `DOMParser` with the old editor's rules)
//! and nodes back into the HTML the old editor copies.

use std::fmt::Write as _;

use crate::dom::{Dom, Element};
use crate::parse::allowed;
use crate::tree::{Node, Ty, add};
use crate::{Align, Marks};

/// What a tag means to the schema.
enum Rule {
    Block(Node),
    Leaf(Node),
    Mark(Mark),
    Ignore,
    Skip,
}

#[derive(Clone)]
enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
    Link(String, String),
}

fn mark(marks: &Marks, mark: &Mark) -> Marks {
    let mut out = marks.clone();
    if out.code {
        return out;
    }
    match mark {
        Mark::Bold => out.bold = true,
        Mark::Italic => out.italic = true,
        Mark::Strike => out.strike = true,
        Mark::Code => {
            out = Marks {
                code: true,
                ..Marks::default()
            }
        }
        Mark::Link(href, title) => out.link = Some((href.clone(), title.clone())),
    }
    out
}

fn rule(e: &Element) -> Rule {
    let node = Node::new;
    let kind = e.attr("data-type");
    let block = |ty| Rule::Block(node(ty));
    match e.tag.as_str() {
        "p" => block(Ty::Paragraph),
        h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
            let mut n = node(Ty::Heading);
            n.level = h.as_bytes()[1] - b'0';
            Rule::Block(n)
        }
        "blockquote" => block(Ty::Quote),
        "ul" => {
            let mut n = node(if kind == Some("taskList") {
                Ty::TaskList
            } else {
                Ty::Bullet
            });
            n.tight = tight(e);
            Rule::Block(n)
        }
        "ol" => {
            let mut n = node(Ty::Ordered);
            n.tight = tight(e);
            if let Some(start) = e.attr("start") {
                n.start = start.trim().parse().unwrap_or(1).max(1);
            }
            Rule::Block(n)
        }
        "li" if kind == Some("taskItem") => {
            let mut n = node(Ty::TaskItem);
            n.checked = matches!(e.attr("data-checked"), Some("" | "true"));
            Rule::Block(n)
        }
        "li" => block(Ty::Item),
        "pre" => {
            let mut n = node(Ty::Code);
            let class = e.kids.iter().find_map(|k| match k {
                Dom::Element(c) => Some(c.attr("class")),
                Dom::Text(_) => None,
            });
            n.lang = class
                .flatten()
                .and_then(|c| {
                    c.split_whitespace()
                        .find_map(|c| c.strip_prefix("language-"))
                })
                .unwrap_or("")
                .to_owned();
            Rule::Block(n)
        }
        "hr" => Rule::Leaf(node(Ty::Rule)),
        "br" => Rule::Leaf(node(Ty::Break)),
        "table" => block(Ty::Table),
        "tr" => block(Ty::Row),
        tag @ ("td" | "th") => {
            let mut n = node(if tag == "th" { Ty::Header } else { Ty::Cell });
            n.merged = ["colspan", "rowspan"].iter().any(|a| {
                e.attr(a)
                    .and_then(|v| v.parse().ok())
                    .is_some_and(|v: u32| v > 1)
            });
            n.align = match e.style("text-align").as_deref().or(e.attr("align")) {
                Some("center") => Align::Center,
                Some("right") => Align::End,
                _ => Align::Start,
            };
            Rule::Block(n)
        }
        "strong" => Rule::Mark(Mark::Bold),
        "b" if e.style("font-weight").as_deref() != Some("normal") => Rule::Mark(Mark::Bold),
        "em" => Rule::Mark(Mark::Italic),
        "i" if e.style("font-style").as_deref() != Some("normal") => Rule::Mark(Mark::Italic),
        "s" | "del" | "strike" => Rule::Mark(Mark::Strike),
        "code" => Rule::Mark(Mark::Code),
        "a" => match e.attr("href") {
            Some(href) if !href.is_empty() && allowed(href) => Rule::Mark(Mark::Link(
                href.to_owned(),
                e.attr("title").unwrap_or("").to_owned(),
            )),
            _ => Rule::Skip,
        },
        "head" | "noscript" | "object" | "script" | "style" | "title" => Rule::Ignore,
        _ => Rule::Skip,
    }
}

fn tight(e: &Element) -> bool {
    e.attr("data-tight") == Some("true") || !e.has_element("p")
}

/// The marks an element's styles add or take away.
fn styled(e: &Element, marks: &Marks) -> Marks {
    let mut out = marks.clone();
    if e.attr("style").is_none() {
        return out;
    }
    if let Some(weight) = e.style("font-weight") {
        let heavy = weight.len() > 2
            && weight.bytes().all(|b| b.is_ascii_digit())
            && weight.as_bytes()[0] >= b'5';
        if weight == "400" || weight == "normal" {
            out.bold = false;
        } else if heavy || weight == "bold" || weight == "bolder" {
            out = mark(&out, &Mark::Bold);
        }
    }
    match e.style("font-style").as_deref() {
        Some("normal") => out.italic = false,
        Some("italic") => out = mark(&out, &Mark::Italic),
        _ => {}
    }
    let lined = |v: Option<String>| v.is_some_and(|v| v.contains("line-through"));
    if lined(e.style("text-decoration")) || lined(e.style("text-decoration-line")) {
        out = mark(&out, &Mark::Strike);
    }
    out
}

fn block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "canvas"
            | "dd"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "li"
            | "noscript"
            | "ol"
            | "output"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "tfoot"
            | "ul"
    )
}

fn inline_parent(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr"
            | "acronym"
            | "b"
            | "cite"
            | "code"
            | "del"
            | "em"
            | "i"
            | "ins"
            | "kbd"
            | "label"
            | "output"
            | "q"
            | "ruby"
            | "s"
            | "samp"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "time"
            | "u"
            | "tt"
            | "var"
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Collapse,
    Keep,
    Full,
}

struct Context {
    node: Option<Node>,
    solid: bool,
    /// Children seen, once the content has started.
    matched: Option<usize>,
    /// Cut open on the left, as the first nodes of a pasted piece are: what they must begin with
    /// may be missing.
    open_left: bool,
    content: Vec<Node>,
    space: Space,
    marks: Marks,
}

impl Context {
    fn new(node: Option<Node>, solid: bool, space: Space, open_left: bool) -> Context {
        Context {
            node,
            solid,
            matched: (!open_left).then_some(0),
            open_left,
            content: Vec::new(),
            space,
            marks: Marks::default(),
        }
    }

    /// The wrappers that let `ty` stand here.
    fn wrapping(&mut self, ty: Ty) -> Option<Vec<Ty>> {
        let Some(holder) = self.node.as_ref().map(|n| n.ty) else {
            return Some(Vec::new());
        };
        if self.matched.is_none() {
            if let Some(fill) = holder.fill(0, &[Node::new(ty)], false) {
                self.matched = Some(fill.len());
            } else {
                let wrap = holder.wrapping(0, ty)?;
                self.matched = Some(0);
                return Some(wrap);
            }
        }
        holder.wrapping(self.matched?, ty)
    }

    fn finish(mut self, open_end: bool) -> (Option<Node>, Vec<Node>) {
        if self.space == Space::Collapse
            && let Some(last) = self.content.last_mut()
            && last.ty == Ty::Text
        {
            let trimmed = last.text.trim_end_matches([' ', '\t', '\r', '\n', '\u{c}']);
            last.text.truncate(trimmed.len());
            if last.text.is_empty() {
                self.content.pop();
            }
        }
        if let Some(node) = &self.node
            && !open_end
            && self.matched.is_some()
            && let Some(mut fill) = node.ty.fill(self.content.len(), &[], true)
        {
            self.content.append(&mut fill);
        }
        match self.node {
            Some(node) => {
                let marks = self.marks;
                let mut node = node.copy(self.content);
                node.marks = marks;
                (Some(node), Vec::new())
            }
            None => (None, self.content),
        }
    }
}

struct Parser {
    nodes: Vec<Context>,
    open: usize,
    needs_block: bool,
    keep_space: bool,
}

/// Where a DOM text stands.
struct At<'a> {
    parent: &'a str,
    before: Option<&'a Dom>,
}

impl Parser {
    fn top(&mut self) -> &mut Context {
        &mut self.nodes[self.open]
    }

    fn text(&mut self, value: &str, marks: &Marks, at: At) {
        let top = &self.nodes[self.open];
        let space = match top.space {
            Space::Full => Space::Full,
            s if self.keep_space || s == Space::Keep => Space::Keep,
            _ => Space::Collapse,
        };
        let inline = match &top.node {
            Some(n) => n.ty.textblock(),
            None => match top.content.first() {
                Some(n) => n.ty.inline(),
                None => !block_tag(at.parent),
            },
        };
        let white = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{c}');
        if space != Space::Full && !inline && value.chars().all(white) {
            return;
        }
        let mut text = value.to_owned();
        if space == Space::Collapse {
            text = String::with_capacity(value.len());
            for c in value.chars() {
                if !white(c) {
                    text.push(c);
                } else if !text.ends_with(' ') {
                    text.push(' ');
                }
            }
            if text.starts_with(' ') && self.open == self.nodes.len() - 1 {
                let before = self.nodes[self.open].content.last();
                let after_break = matches!(at.before, Some(Dom::Element(e)) if e.tag == "br");
                if after_break || before.is_none_or(|n| n.ty == Ty::Text && n.text.ends_with(white))
                {
                    text.remove(0);
                }
            }
        } else if space == Space::Keep {
            // Line breaks become line breaks where they can stand, else spaces.
            if text.contains('\n') && self.top().wrapping(Ty::Break).is_some() {
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        self.insert(Node::new(Ty::Break), marks, true);
                    }
                    if !line.is_empty() {
                        self.insert(
                            Node::text(line, Marks::default()),
                            marks,
                            line.trim().is_empty(),
                        );
                    }
                }
                return;
            }
            text = text.replace('\n', " ");
        }
        if !text.is_empty() {
            let cautious = text.trim().is_empty();
            self.insert(Node::text(&text, Marks::default()), marks, cautious);
        }
    }

    fn element(&mut self, e: &Element, marks: &Marks, last: bool, parent: &str) {
        let keep = self.keep_space;
        if e.tag == "pre" || e.style("white-space").is_some_and(|w| w.contains("pre")) {
            self.keep_space = true;
        }
        // A trailing `<br>` of a block is what browsers put there to hold the line.
        let rule = if e.tag == "br" && last && !inline_parent(parent) {
            Rule::Ignore
        } else {
            rule(e)
        };
        match rule {
            Rule::Ignore => {
                if e.tag == "br" && self.top().node.as_ref().is_none_or(|n| !n.ty.textblock()) {
                    let marks = marks.clone();
                    self.find_place(Ty::Text, &marks, true);
                }
            }
            Rule::Skip => {
                let block = block_tag(&e.tag);
                let mut target = None;
                let old_needs = self.needs_block;
                if block {
                    let inline = self.top().content.first().is_some_and(|n| n.ty.inline());
                    if inline && self.open > 0 {
                        self.open -= 1;
                    }
                    target = Some(self.open);
                    if self.top().node.is_none() {
                        self.needs_block = true;
                    }
                }
                let marks = styled(e, marks);
                self.all(e, &marks);
                if let Some(t) = target {
                    self.sync(t);
                }
                self.needs_block = old_needs;
            }
            Rule::Leaf(node) => {
                let marks = styled(e, marks);
                if !self.insert(node, &marks, e.tag == "br")
                    && e.tag == "br"
                    && self.top().node.as_ref().is_some_and(|n| n.ty.textblock())
                {
                    self.text(
                        "\n",
                        &marks,
                        At {
                            parent,
                            before: None,
                        },
                    );
                }
            }
            Rule::Mark(m) => {
                let marks = mark(&styled(e, marks), &m);
                self.all(e, &marks);
            }
            Rule::Block(node) => {
                let marks = styled(e, marks);
                let preserve = (node.ty == Ty::Code).then_some(Space::Full);
                let entered = self.find_place(node.ty, &marks, false);
                let mut inner = marks;
                let mut started = None;
                if let Some(marks) = entered {
                    inner = self.enter(node, marks, true, preserve);
                    started = Some(self.open);
                }
                let content = match e.tag.as_str() {
                    "li" if e.attr("data-type") == Some("taskItem") => e
                        .kids
                        .iter()
                        .find_map(|k| match k {
                            Dom::Element(c) if c.tag == "div" => Some(c),
                            _ => None,
                        })
                        .unwrap_or(e),
                    _ => e,
                };
                self.all(content, &inner);
                if let Some(at) = started
                    && self.sync(at)
                {
                    self.open = self.open.saturating_sub(1);
                }
            }
        }
        self.keep_space = keep;
    }

    fn all(&mut self, parent: &Element, marks: &Marks) {
        let list = |t: &str| matches!(t, "ul" | "ol");
        // Lists written straight inside lists belong to the item above (`normalizeList`).
        let mut moved: Vec<(usize, &Element)> = Vec::new();
        let mut kids: Vec<&Dom> = parent.kids.iter().collect();
        if list(&parent.tag) {
            let mut item: Option<usize> = None;
            let mut out: Vec<&Dom> = Vec::new();
            for kid in kids {
                match kid {
                    Dom::Element(e) if list(&e.tag) && item.is_some() => {
                        moved.push((item.expect("an item"), e));
                        continue;
                    }
                    Dom::Element(e) if e.tag == "li" => item = Some(out.len()),
                    Dom::Element(_) => item = None,
                    Dom::Text(_) => {}
                }
                out.push(kid);
            }
            kids = out;
        }
        let count = kids.len();
        for (i, kid) in kids.iter().enumerate() {
            match kid {
                Dom::Text(t) => self.text(
                    t,
                    marks,
                    At {
                        parent: &parent.tag,
                        before: i.checked_sub(1).map(|i| kids[i]),
                    },
                ),
                Dom::Element(e) => {
                    let after: Vec<&Element> =
                        moved.iter().filter(|m| m.0 == i).map(|m| m.1).collect();
                    if after.is_empty() {
                        self.element(e, marks, i + 1 == count, &parent.tag);
                    } else {
                        let joined = join(e, &after);
                        self.element(&joined, marks, i + 1 == count, &parent.tag);
                    }
                }
            }
        }
    }

    /// Makes room for a node of this type, leaving and opening wrappers as needed.
    fn find_place(&mut self, ty: Ty, marks: &Marks, cautious: bool) -> Option<Marks> {
        let mut route: Option<(Vec<Ty>, usize)> = None;
        let mut penalty = 0;
        for depth in (0..=self.open).rev() {
            if let Some(found) = self.nodes[depth].wrapping(ty)
                && route
                    .as_ref()
                    .is_none_or(|r| r.0.len() > found.len() + penalty)
            {
                let done = found.is_empty();
                route = Some((found, depth));
                if done {
                    break;
                }
            }
            if self.nodes[depth].solid {
                if cautious {
                    break;
                }
                penalty += 2;
            }
        }
        let (route, at) = route?;
        self.sync(at);
        let mut marks = marks.clone();
        for ty in route {
            marks = self.enter(Node::new(ty), marks, false, None);
        }
        Some(marks)
    }

    fn insert(&mut self, mut node: Node, marks: &Marks, cautious: bool) -> bool {
        let mut marks = marks.clone();
        if node.ty.inline() && self.needs_block && self.top().node.is_none() {
            marks = self.enter(Node::new(Ty::Paragraph), marks, false, None);
        }
        let Some(marks) = self.find_place(node.ty, &marks, cautious) else {
            return false;
        };
        self.close_extra(false);
        let top = self.top();
        if let Some(n) = top.matched.as_mut() {
            *n += 1;
        }
        let code = top.node.as_ref().is_some_and(|n| n.ty == Ty::Code);
        if node.ty.inline() && !code {
            node.marks = marks;
        }
        add(&mut top.content, node);
        true
    }

    fn enter(&mut self, node: Node, marks: Marks, solid: bool, preserve: Option<Space>) -> Marks {
        self.close_extra(false);
        let ty = node.ty;
        let top = self.top();
        if let Some(n) = top.matched.as_mut() {
            *n += 1;
        }
        let space = preserve.unwrap_or(match ty {
            Ty::Code => Space::Full,
            _ => top.space,
        });
        // Marks on a block in inline context do not apply; they go to the text inside.
        let open_left = top.open_left && top.content.is_empty();
        self.nodes
            .push(Context::new(Some(node), solid, space, open_left));
        self.open += 1;
        marks
    }

    fn close_extra(&mut self, open_end: bool) {
        while self.nodes.len() > self.open + 1 {
            let context = self.nodes.pop().expect("a context");
            let (node, _) = context.finish(open_end);
            if let (Some(node), Some(parent)) = (node, self.nodes.last_mut()) {
                add(&mut parent.content, node);
            }
        }
    }

    fn sync(&mut self, to: usize) -> bool {
        if to <= self.open {
            if self.keep_space {
                for c in &mut self.nodes[to + 1..=self.open] {
                    if c.space == Space::Collapse {
                        c.space = Space::Keep;
                    }
                }
            }
            self.open = to;
            true
        } else {
            false
        }
    }
}

fn join(item: &Element, lists: &[&Element]) -> Element {
    fn copy(e: &Element) -> Element {
        Element {
            tag: e.tag.clone(),
            attrs: e.attrs.clone(),
            kids: e
                .kids
                .iter()
                .map(|k| match k {
                    Dom::Text(t) => Dom::Text(t.clone()),
                    Dom::Element(e) => Dom::Element(copy(e)),
                })
                .collect(),
        }
    }
    let mut out = copy(item);
    out.kids.extend(lists.iter().map(|l| Dom::Element(copy(l))));
    out
}

/// What an element holds, as the children of an open slice. `space` keeps spaces and line breaks,
/// as for plain text and the old editor's own HTML.
pub(crate) fn parse(body: &Element, keep_space: bool) -> Vec<Node> {
    let space = if keep_space {
        Space::Keep
    } else {
        Space::Collapse
    };
    let mut parser = Parser {
        nodes: vec![Context::new(None, true, space, true)],
        open: 0,
        needs_block: false,
        keep_space: false,
    };
    parser.all(body, &Marks::default());
    parser.open = 0;
    parser.close_extra(true);
    let root = parser.nodes.pop().expect("the top");
    root.finish(true).1
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

fn attribute(value: &str, out: &mut String) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

/// The tags around a run of text, outermost first, as the schema orders marks.
fn tags(m: &Marks) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    if let Some((href, title)) = &m.link {
        let mut open =
            "a target=\"_blank\" rel=\"noopener noreferrer nofollow\" href=\"".to_owned();
        attribute(if allowed(href) { href } else { "" }, &mut open);
        open.push('"');
        if !title.is_empty() {
            open.push_str(" title=\"");
            attribute(title, &mut open);
            open.push('"');
        }
        out.push((open, "a"));
    }
    for (on, tag) in [
        (m.bold, "strong"),
        (m.code, "code"),
        (m.italic, "em"),
        (m.strike, "s"),
    ] {
        if on {
            out.push((tag.to_owned(), tag));
        }
    }
    out
}

/// The nodes as HTML.
pub(crate) fn write(nodes: &[Node], out: &mut String) {
    let mut open: Vec<(String, &'static str)> = Vec::new();
    for node in nodes {
        let want = tags(&node.marks);
        let same = open.iter().zip(&want).take_while(|(a, b)| a == b).count();
        while open.len() > same {
            let (_, tag) = open.pop().expect("an open mark");
            let _ = write!(out, "</{tag}>");
        }
        for tag in want.into_iter().skip(same) {
            let _ = write!(out, "<{}>", tag.0);
            open.push(tag);
        }
        one(node, out);
    }
    while let Some((_, tag)) = open.pop() {
        let _ = write!(out, "</{tag}>");
    }
}

fn wrap(open: &str, tag: &str, node: &Node, out: &mut String) {
    let _ = write!(out, "<{open}>");
    write(&node.kids, out);
    let _ = write!(out, "</{tag}>");
}

fn one(node: &Node, out: &mut String) {
    let tight = if node.tight {
        " class=\"tight\" data-tight=\"true\""
    } else {
        ""
    };
    match node.ty {
        Ty::Text => escape(&node.text, out),
        Ty::Break => out.push_str("<br>"),
        Ty::Rule => out.push_str("<hr>"),
        Ty::Paragraph => wrap("p", "p", node, out),
        Ty::Heading => {
            let h = format!("h{}", node.level);
            wrap(&h, &h, node, out);
        }
        Ty::Code => {
            out.push_str("<pre><code");
            if !node.lang.is_empty() {
                out.push_str(" class=\"language-");
                attribute(&node.lang, out);
                out.push('"');
            }
            out.push('>');
            write(&node.kids, out);
            out.push_str("</code></pre>");
        }
        Ty::Quote => wrap("blockquote", "blockquote", node, out),
        Ty::Bullet => wrap(&format!("ul{tight}"), "ul", node, out),
        Ty::Ordered => {
            let tag_start = if node.start == 1 {
                String::new()
            } else {
                format!(" start=\"{}\"", node.start)
            };
            wrap(&format!("ol{tight}{tag_start}"), "ol", node, out);
        }
        Ty::TaskList => wrap(
            &format!("ul{tight} data-type=\"taskList\""),
            "ul",
            node,
            out,
        ),
        Ty::Item => wrap("li", "li", node, out),
        Ty::TaskItem => {
            let (checked, box_) = if node.checked {
                ("true", " checked=\"checked\"")
            } else {
                ("false", "")
            };
            let _ = write!(
                out,
                "<li data-checked=\"{checked}\" data-type=\"taskItem\"><label><input \
                 type=\"checkbox\"{box_}><span></span></label><div>"
            );
            write(&node.kids, out);
            out.push_str("</div></li>");
        }
        Ty::Table => {
            let columns = node.kids.first().map_or(0, |r| r.kids.len());
            let _ = write!(
                out,
                "<table style=\"min-width: {}px;\"><colgroup>",
                columns * 25
            );
            for _ in 0..columns {
                out.push_str("<col style=\"min-width: 25px;\">");
            }
            out.push_str("</colgroup><tbody>");
            write(&node.kids, out);
            out.push_str("</tbody></table>");
        }
        Ty::Row => wrap("tr", "tr", node, out),
        Ty::Cell => wrap("td", "td", node, out),
        Ty::Header => wrap("th", "th", node, out),
        Ty::Doc => write(&node.kids, out),
    }
}

/// The text between two positions, as the old editor copies it: a blank line at every block
/// that starts after `from`.
pub(crate) fn text_between(nodes: &[Node], from: usize, to: usize, start: usize, out: &mut String) {
    let mut at = start;
    for n in nodes {
        let end = at + n.size();
        if end > from && at < to {
            if !n.ty.inline() && at > from {
                out.push_str("\n\n");
            }
            match n.ty {
                Ty::Text => {
                    let a = from.saturating_sub(at);
                    let b = n.text.len().min(to - at);
                    out.push_str(&n.text[a..b]);
                }
                Ty::Break => out.push('\n'),
                _ => text_between(&n.kids, from, to, at + 1, out),
            }
        }
        at = end;
    }
}
