//! A small, forgiving HTML reader: clipboard HTML into elements and text, as far as the old
//! editor's schema can tell them apart.

use std::collections::HashMap;

/// Deeper elements are kept beside their parent, so that nothing runs out of stack.
pub(crate) const DEEPEST: usize = 100;

#[derive(Debug)]
pub(crate) enum Dom {
    Text(String),
    Element(Element),
}

#[derive(Debug, Default)]
pub(crate) struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<Dom>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.0 == name)
            .map(|a| a.1.as_str())
    }

    /// The value of a style property, the last one written.
    pub fn style(&self, name: &str) -> Option<String> {
        let style = self.attr("style")?;
        style
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .filter_map(|(k, v)| {
                let k = k.trim().to_ascii_lowercase();
                let v = v
                    .split('!')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if k == name {
                    Some(v)
                } else if k == "font" && matches!(name, "font-weight" | "font-style") {
                    Some(shorthand(&v, name))
                } else {
                    None
                }
            })
            .filter(|v| !v.is_empty())
            .next_back()
    }

    pub fn has_element(&self, tag: &str) -> bool {
        self.kids.iter().any(|k| match k {
            Dom::Element(e) => e.tag == tag || e.has_element(tag),
            Dom::Text(_) => false,
        })
    }
}

/// What the `font` shorthand sets a weight or style to: `normal` when it does not say.
fn shorthand(value: &str, name: &str) -> String {
    let said = value
        .split_whitespace()
        .take_while(|w| !w.contains(['p', '%']) || w.parse::<f32>().is_ok())
        .find(|w| match name {
            "font-weight" => {
                matches!(*w, "bold" | "bolder" | "lighter")
                    || w.len() == 3 && w.bytes().all(|b| b.is_ascii_digit())
            }
            _ => matches!(*w, "italic" | "oblique"),
        });
    said.unwrap_or("normal").to_owned()
}

/// One rule of a style sheet: the compound selectors of a descendant chain, and what it sets.
struct Css {
    chain: Vec<String>,
    body: String,
}

fn sheet(text: &str, rules: &mut Vec<Css>) {
    let mut text = text.replace("<!--", "").replace("-->", "");
    while let Some(start) = text.find("/*") {
        let end = text[start..]
            .find("*/")
            .map_or(text.len(), |i| start + i + 2);
        text.replace_range(start..end, "");
    }
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        let mut depth = 0;
        let close = rest[open..].char_indices().find(|(_, c)| {
            depth += i32::from(*c == '{') - i32::from(*c == '}');
            depth == 0
        });
        let close = close.map_or(rest.len(), |c| open + c.0);
        let selectors = rest[..open].rsplit(';').next().unwrap_or("").trim();
        if !selectors.starts_with('@') {
            let body = rest[open + 1..close].trim();
            for selector in selectors.split(',').take(64) {
                let chain: Vec<String> = selector.split_whitespace().map(str::to_owned).collect();
                if !chain.is_empty() && rules.len() < 2000 {
                    rules.push(Css {
                        chain,
                        body: body.to_owned(),
                    });
                }
            }
        }
        rest = &rest[(close + 1).min(rest.len())..];
    }
}

/// Whether `e` is what one compound selector (`p.a#b`) names.
fn is(e: &Element, selector: &str) -> bool {
    let cut = |s: &str| s.find(['.', '#']).unwrap_or(s.len());
    let tag = &selector[..cut(selector)];
    if !(tag.is_empty() || tag == "*" || tag.eq_ignore_ascii_case(&e.tag)) {
        return false;
    }
    let mut rest = &selector[tag.len()..];
    while let Some(kind) = rest.chars().next() {
        let len = cut(&rest[1..]);
        let name = &rest[1..=len];
        let has = match kind {
            '.' => e
                .attr("class")
                .is_some_and(|c| c.split_whitespace().any(|c| c == name)),
            _ => e.attr("id") == Some(name),
        };
        if !has {
            return false;
        }
        rest = &rest[1 + len..];
    }
    true
}

/// Which rules' last part an element answers to, found once for elements that look alike:
/// pages with thousands of both are common.
type Alike = HashMap<[Option<String>; 3], Vec<usize>>;

fn apply(e: &mut Element, rules: &[Css], above: &mut Vec<Element>, alike: &mut Alike) {
    for kid in &mut e.kids {
        let Dom::Element(c) = kid else { continue };
        let mut added = String::new();
        let of = |name: &str| {
            let found = c.attrs.iter().find(|a| a.0 == name);
            found.map(|a| a.1.clone())
        };
        let like = [Some(c.tag.clone()), of("class"), of("id")];
        let found = alike.entry(like).or_insert_with(|| {
            let answers = |i: &usize| {
                let last = rules[*i].chain.last().expect("a selector");
                is(c, last)
            };
            (0..rules.len()).filter(answers).collect()
        });
        for rule in found.iter().map(|&i| &rules[i]) {
            let outer = &rule.chain[..rule.chain.len() - 1];
            let mut wanted = outer.iter().rev().peekable();
            for a in above.iter().rev() {
                if wanted.peek().is_some_and(|w| is(a, w)) {
                    wanted.next();
                }
            }
            if wanted.peek().is_none() {
                added.push(';');
                added.push_str(&rule.body);
            }
        }
        if !added.is_empty() {
            match c.attrs.iter_mut().find(|a| a.0 == "style") {
                Some(style) => style.1.push_str(&added),
                None => c.attrs.push(("style".to_owned(), added)),
            }
        }
        above.push(Element {
            tag: c.tag.clone(),
            attrs: c.attrs.clone(),
            kids: Vec::new(),
        });
        apply(c, rules, above, alike);
        above.pop();
    }
}

fn void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Tags that end an open paragraph.
fn ends_paragraph(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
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
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

fn formatting(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "b" | "code" | "em" | "font" | "i" | "s" | "small" | "strike" | "strong" | "u"
    )
}

struct Builder {
    /// The open elements, outermost first.
    open: Vec<Element>,
}

impl Builder {
    fn text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let top = self.open.last_mut().expect("the root");
        // Loose text in a table is put outside it by browsers, and the table rows skip it.
        if matches!(
            top.tag.as_str(),
            "table" | "tbody" | "thead" | "tfoot" | "tr"
        ) && text.trim().is_empty()
        {
            return;
        }
        match top.kids.last_mut() {
            Some(Dom::Text(last)) => last.push_str(&text),
            _ => top.kids.push(Dom::Text(text)),
        }
    }

    fn pop(&mut self) -> Option<Element> {
        if self.open.len() < 2 {
            return None;
        }
        let done = self.open.pop()?;
        let copy = Element {
            tag: done.tag.clone(),
            attrs: done.attrs.clone(),
            kids: Vec::new(),
        };
        self.open.last_mut()?.kids.push(Dom::Element(done));
        Some(copy)
    }

    /// Closes elements up to the innermost one of `tags`, unless a `stop` comes first.
    fn close(&mut self, tags: &[&str], stop: &[&str]) {
        let found = self
            .open
            .iter()
            .skip(1)
            .rposition(|e| tags.contains(&e.tag.as_str()) || stop.contains(&e.tag.as_str()));
        let Some(i) = found.map(|i| i + 1) else {
            return;
        };
        if tags.contains(&self.open[i].tag.as_str()) {
            while self.open.len() > i {
                self.pop();
            }
        }
    }

    fn start(&mut self, element: Element, closed: bool) {
        let tag = element.tag.as_str();
        if ends_paragraph(tag) {
            self.close(&["p"], &["td", "th", "li", "blockquote", "table", "button"]);
        }
        match tag {
            "li" => self.close(&["li"], &["ul", "ol", "table"]),
            "tr" => self.close(&["tr"], &["table"]),
            "td" | "th" => self.close(&["td", "th"], &["tr", "table"]),
            "thead" | "tbody" | "tfoot" => self.close(&["thead", "tbody", "tfoot"], &["table"]),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let top = &self.open.last().expect("the root").tag;
                if top.len() == 2 && top.starts_with('h') && top != "hr" {
                    self.pop();
                }
            }
            "a" => self.close(&["a"], &["table"]),
            _ => {}
        }
        if void(tag) || closed || self.open.len() >= DEEPEST {
            let top = self.open.last_mut().expect("the root");
            top.kids.push(Dom::Element(element));
        } else {
            self.open.push(element);
        }
    }

    fn end(&mut self, tag: &str) {
        if tag == "br" {
            return self.start(element("br"), true);
        }
        let heading = ["h1", "h2", "h3", "h4", "h5", "h6"];
        let is = |e: &Element| {
            e.tag == tag || (heading.contains(&tag) && heading.contains(&e.tag.as_str()))
        };
        let Some(at) = self.open.iter().skip(1).rposition(is).map(|i| i + 1) else {
            if tag == "p" {
                self.start(element("p"), true);
            }
            return;
        };
        // Formatting left open inside goes on after this end.
        let mut again = Vec::new();
        while self.open.len() > at {
            let done = self.pop();
            if let Some(done) = done
                && self.open.len() > at
                && formatting(&done.tag)
                && formatting(tag)
            {
                again.push(done);
            }
        }
        while let Some(e) = again.pop() {
            self.open.push(e);
        }
    }
}

fn element(tag: &str) -> Element {
    Element {
        tag: tag.to_owned(),
        ..Default::default()
    }
}

/// The document's body; what a browser leaves out of it (head, scripts, styles) is dropped.
pub(crate) fn read(html: &str) -> Element {
    let html = html
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "");
    let mut b = Builder {
        open: vec![element("body")],
    };
    let mut rules = Vec::new();
    let mut rest = html.as_str();
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            b.text(entities(rest));
            break;
        };
        b.text(entities(&rest[..at]));
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.find('>').map_or("", |i| &rest[i + 1..]);
        } else if let Some(end) = rest.strip_prefix("</") {
            let name = tag_name(end);
            rest = end.find('>').map_or("", |i| &end[i + 1..]);
            if !name.is_empty() {
                b.end(&name);
            }
        } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let (element, closed, after) = start_tag(&rest[1..]);
            rest = after;
            if matches!(
                element.tag.as_str(),
                "script" | "style" | "title" | "textarea" | "noscript" | "template" | "xmp"
            ) {
                let close = format!("</{}", element.tag);
                let at = find_ignoring_case(rest, &close);
                if element.tag == "style" {
                    sheet(&rest[..at.unwrap_or(rest.len())], &mut rules);
                }
                rest = at.map_or("", |i| &rest[i..]);
                continue;
            }
            if matches!(element.tag.as_str(), "html" | "body" | "head" | "meta") {
                continue;
            }
            // A newline right after `<pre>` is not part of it.
            if element.tag == "pre" {
                rest = rest.strip_prefix('\n').unwrap_or(rest);
            }
            b.start(element, closed);
        } else {
            b.text("<".to_owned());
            rest = &rest[1..];
        }
    }
    while b.pop().is_some() {}
    let mut body = b.open.pop().expect("the root");
    if !rules.is_empty() {
        apply(&mut body, &rules, &mut Vec::new(), &mut Alike::new());
    }
    body
}

fn find_ignoring_case(text: &str, what: &str) -> Option<usize> {
    let (t, w) = (text.as_bytes(), what.as_bytes());
    (0..t.len().checked_sub(w.len())? + 1).find(|&i| t[i..i + w.len()].eq_ignore_ascii_case(w))
}

fn tag_name(from: &str) -> String {
    from.chars()
        .take_while(|&c| !c.is_whitespace() && c != '>' && c != '/')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The tag after its `<`: the element, whether it closed itself, and what follows.
fn start_tag(from: &str) -> (Element, bool, &str) {
    let tag = tag_name(from);
    let mut rest = &from[from
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(from.len())..];
    let mut e = element(&tag);
    loop {
        rest = rest.trim_start();
        let Some(c) = rest.chars().next() else {
            return (e, false, rest);
        };
        if c == '>' {
            return (e, false, &rest[1..]);
        }
        if let Some(after) = rest.strip_prefix("/>") {
            return (e, true, after);
        }
        if c == '/' {
            rest = &rest[1..];
            continue;
        }
        let end = rest[c.len_utf8()..]
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))
            .map_or(rest.len(), |i| i + c.len_utf8());
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let mut value = String::new();
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|&q| q == '"' || q == '\'');
            let (raw, next) = match quote {
                Some(q) => after[1..].split_once(q).unwrap_or((&after[1..], "")),
                None => {
                    let end = after
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(after.len());
                    after.split_at(end)
                }
            };
            value = entities(raw);
            rest = next;
        }
        if e.attr(&name).is_none() && e.attrs.len() < 64 {
            e.attrs.push((name, value));
        }
    }
}

/// The names browsers know that turn up in copied text; a number covers the rest.
const NAMED: &str = "amp & lt < gt > quot \" apos ' nbsp \u{a0} ndash – mdash — hellip … \
copy © reg ® trade ™ lsquo ‘ rsquo ’ sbquo ‚ ldquo “ rdquo ” bdquo „ euro € pound £ yen ¥ \
cent ¢ deg ° plusmn ± times × divide ÷ middot · bull • laquo « raquo » sect § para ¶ \
larr ← uarr ↑ rarr → darr ↓ harr ↔ frac12 ½ frac14 ¼ frac34 ¾ sup2 ² sup3 ³ iexcl ¡ \
iquest ¿ shy \u{ad} ensp \u{2002} emsp \u{2003} thinsp \u{2009} zwnj \u{200c} zwj \u{200d} \
lrm \u{200e} rlm \u{200f} Agrave À Aacute Á Acirc Â Atilde Ã Auml Ä Aring Å AElig Æ \
Ccedil Ç Egrave È Eacute É Ecirc Ê Euml Ë Igrave Ì Iacute Í Icirc Î Iuml Ï Ntilde Ñ \
Ograve Ò Oacute Ó Ocirc Ô Otilde Õ Ouml Ö Oslash Ø Ugrave Ù Uacute Ú Ucirc Û Uuml Ü \
Yacute Ý szlig ß agrave à aacute á acirc â atilde ã auml ä aring å aelig æ ccedil ç \
egrave è eacute é ecirc ê euml ë igrave ì iacute í icirc î iuml ï ntilde ñ ograve ò \
oacute ó ocirc ô otilde õ ouml ö oslash ø ugrave ù uacute ú ucirc û uuml ü yacute ý \
yuml ÿ";

const LEGACY: [&str; 10] = [
    "amp", "lt", "gt", "quot", "nbsp", "copy", "reg", "deg", "pound", "yen",
];

fn named(name: &str) -> Option<&'static str> {
    let mut words = NAMED.split(' ');
    while let (Some(n), Some(value)) = (words.next(), words.next()) {
        if n == name {
            return Some(value);
        }
    }
    None
}

fn entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let (digits, radix) = match rest.strip_prefix('#') {
            Some(n) => match n.strip_prefix(['x', 'X']) {
                Some(hex) => (Some(hex), 16),
                None => (Some(n), 10),
            },
            None => (None, 0),
        };
        if let Some(digits) = digits {
            let len = digits
                .find(|c: char| !c.is_digit(radix))
                .unwrap_or(digits.len());
            if len > 0 {
                let code = u32::from_str_radix(&digits[..len], radix).unwrap_or(u32::MAX);
                out.push(match code {
                    0x80..=0x9f => windows_1252(code),
                    0 => '\u{fffd}',
                    _ => char::from_u32(code).unwrap_or('\u{fffd}'),
                });
                rest = &digits[len..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
                continue;
            }
        }
        let len = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        match named(&rest[..len]) {
            Some(value) if rest[len..].starts_with(';') => {
                out.push_str(value);
                rest = &rest[len + 1..];
            }
            // The oldest names need no semicolon.
            _ => match LEGACY
                .iter()
                .find_map(|n| rest.strip_prefix(n).map(|after| (*n, after)))
            {
                Some((n, after)) => {
                    out.push_str(named(n).expect("a name"));
                    rest = after;
                }
                None => out.push('&'),
            },
        }
    }
    out.push_str(rest);
    out
}

fn windows_1252(code: u32) -> char {
    const TABLE: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    TABLE[(code - 0x80) as usize]
}
