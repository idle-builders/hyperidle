//! The inline rules of markdown-it: one pass over a block's text, then the pairing of `*`, `_`
//! and `~~`.

use std::{cell::Cell, collections::HashMap};

use super::{Inline, MAX_NESTING, References, Style, link, punct};

/// A `*`, `_` or `~~` that may open or close.
struct Delimiter {
    marker: u8,
    /// Length of its whole run, for the rule of three; none for `~~`.
    length: usize,
    /// The text piece it is.
    at: usize,
    /// The delimiter that closes it.
    end: Option<usize>,
    open: bool,
    close: bool,
}

struct State<'a> {
    src: &'a str,
    references: &'a References,
    left: &'a Cell<usize>,
    smart: bool,
    pos: usize,
    max: usize,
    level: usize,
    /// Text read and not yet made a piece.
    pending: String,
    out: Vec<Inline>,
    /// The delimiter lists: one for the block and one for each link's words.
    delimiters: Vec<Vec<Delimiter>>,
    list: usize,
    outer: Vec<usize>,
    /// Where the token starting at a place ends, once it has been stepped over.
    skipped: Vec<usize>,
    /// For each length of a run of backticks, the last place one was seen.
    backticks: HashMap<usize, usize>,
    backticks_read: bool,
    single_quote: Option<usize>,
    double_quote: bool,
    /// Where the block's last `]` and last backtick are.
    last_closer: usize,
    last_backtick: usize,
    /// The pieces that are the `~` left of an odd run.
    odd_tildes: Vec<usize>,
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

fn is_white(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{b}'
            | '\u{c}'
            | '\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{2000}'..='\u{200a}'
    )
}

fn is_punctuation(c: char) -> bool {
    let code = u32::from(c);
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    let at = punct::RANGES.partition_point(|r| r.1 < code);
    punct::RANGES.get(at).is_some_and(|r| r.0 <= code)
}

pub(super) fn parse(
    src: &str,
    references: &References,
    left: &Cell<usize>,
    smart: bool,
) -> Vec<Inline> {
    let mut s = State {
        src,
        references,
        left,
        smart,
        pos: 0,
        max: src.len(),
        level: 0,
        pending: String::new(),
        out: Vec::new(),
        delimiters: vec![Vec::new()],
        list: 0,
        outer: Vec::new(),
        skipped: Vec::new(),
        backticks: HashMap::new(),
        backticks_read: false,
        single_quote: None,
        double_quote: false,
        last_closer: src.rfind(']').unwrap_or(0),
        last_backtick: src.rfind('`').unwrap_or(0),
        odd_tildes: Vec::new(),
    };
    s.tokenize();
    s.pair();
    // Adjacent texts are one, and no text is empty.
    let mut out: Vec<Inline> = Vec::with_capacity(s.out.len());
    for piece in s.out {
        match (out.last_mut(), piece) {
            (Some(Inline::Text(last)), Inline::Text(next)) => last.push_str(&next),
            (_, Inline::Text(next)) if next.is_empty() => {}
            (_, piece) => out.push(piece),
        }
    }
    out
}

impl State<'_> {
    fn at(&self, pos: usize) -> u8 {
        self.src.as_bytes().get(pos).copied().unwrap_or(0)
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            let text = std::mem::take(&mut self.pending);
            self.out.push(Inline::Text(text));
        }
    }

    fn push(&mut self, piece: Inline) {
        self.flush();
        self.out.push(piece);
    }

    /// One token at `pos`; `silent` only steps over it.
    fn rule(&mut self, silent: bool) -> bool {
        match self.at(self.pos) {
            b'\n' => self.newline(silent),
            b'\\' => self.escape(silent),
            b'`' => self.backtick(silent),
            b'~' => !silent && self.strike(),
            b'*' | b'_' => !silent && self.emphasis(),
            b'[' => self.link(silent),
            b'!' => self.image(silent),
            b'<' => self.autolink(silent),
            b'&' => self.entity(silent),
            b'.' | b'-' | b'\'' | b'"' => self.smart && !silent && self.typography(),
            _ => false,
        }
    }

    fn tokenize(&mut self) {
        let end = self.max;
        while self.pos < end {
            if self.text(false) || self.level < MAX_NESTING && self.rule(false) {
                continue;
            }
            let c = self.src[self.pos..].chars().next().unwrap_or('\0');
            self.pending.push(c);
            self.pos += c.len_utf8();
        }
        self.flush();
    }

    /// Steps over one token.
    fn skip(&mut self) {
        let pos = self.pos;
        if self.skipped.is_empty() {
            self.skipped = vec![0; self.src.len()];
        } else if self.skipped[pos] != 0 {
            self.pos = self.skipped[pos];
            return;
        }
        let mut found = false;
        if self.level < MAX_NESTING {
            self.level += 1;
            found = self.text(true) || self.rule(true);
            self.level -= 1;
        } else {
            self.pos = self.max;
        }
        if !found {
            self.pos += 1;
            while !self.src.is_char_boundary(self.pos.min(self.src.len())) {
                self.pos += 1;
            }
        }
        self.skipped[pos] = self.pos;
    }

    /// The characters no rule starts at.
    fn text(&mut self, silent: bool) -> bool {
        let smart = self.smart;
        let special =
            |c: &u8| b"\n!#$%&*+-:<=>@[\\]^_`{}~".contains(c) || smart && b".'\"".contains(c);
        let rest = &self.src.as_bytes()[self.pos..self.max.max(self.pos)];
        let length = rest.iter().position(special).unwrap_or(rest.len());
        if length == 0 {
            return false;
        }
        // Only a byte below 128 ends a run, so a cut is never inside a character.
        let mut end = self.pos + length;
        while !self.src.is_char_boundary(end) {
            end += 1;
        }
        if !silent {
            self.pending.push_str(&self.src[self.pos..end]);
        }
        self.pos = end;
        true
    }

    fn newline(&mut self, silent: bool) -> bool {
        if !silent {
            let spaces = self.pending.len() - self.pending.trim_end_matches(' ').len();
            if spaces >= 2 {
                self.pending.truncate(self.pending.len() - spaces);
                self.push(Inline::Break);
            } else {
                self.pending.truncate(self.pending.len() - spaces);
                self.pending.push('\n');
            }
        }
        self.pos += 1;
        while self.pos < self.max && is_blank(self.at(self.pos)) {
            self.pos += 1;
        }
        true
    }

    fn escape(&mut self, silent: bool) -> bool {
        let mut pos = self.pos + 1;
        if pos >= self.max {
            return false;
        }
        let Some(c) = self.src[pos..].chars().next() else {
            return false;
        };
        if c == '\n' {
            if !silent {
                self.push(Inline::Break);
            }
            pos += 1;
            while pos < self.max && is_blank(self.at(pos)) {
                pos += 1;
            }
            self.pos = pos;
            return true;
        }
        if !silent {
            // Before a space the `\` is itself, so that two spaces can still break the line.
            let text = match c {
                ' ' => "\\".to_owned(),
                c if c.is_ascii_punctuation() => c.to_string(),
                c => format!("\\{c}"),
            };
            self.push(Inline::Text(text));
        }
        self.pos = if c == ' ' { pos } else { pos + c.len_utf8() };
        true
    }

    fn backtick(&mut self, silent: bool) -> bool {
        let start = self.pos;
        let mut pos = start + 1;
        while pos < self.max && self.at(pos) == b'`' {
            pos += 1;
        }
        let length = pos - start;
        if !(self.backticks_read && self.backticks.get(&length).is_none_or(|&at| at <= start)) {
            let mut end = pos;
            while let Some(found) = self.src.get(end..).and_then(|rest| rest.find('`')) {
                let from = end + found;
                end = from + 1;
                while end < self.max && self.at(end) == b'`' {
                    end += 1;
                }
                if end - from == length {
                    if !silent {
                        let code = self.src[pos..from].replace('\n', " ");
                        // One space is taken from each side, if something stays between them.
                        let trimmed = code
                            .strip_prefix(' ')
                            .and_then(|c| c.strip_suffix(' '))
                            .filter(|c| !c.is_empty() && !c.contains(['\u{2028}', '\u{2029}']));
                        let code = trimmed.unwrap_or(&code).to_owned();
                        self.push(Inline::Code(code));
                    }
                    self.pos = end;
                    return true;
                }
                self.backticks.insert(end - from, from);
            }
            self.backticks_read = true;
        }
        if !silent {
            self.pending.push_str(&self.src[start..pos]);
        }
        self.pos += length;
        true
    }

    /// The run of the marker at `pos`: its length, and whether it can open and close.
    fn run(&self, split_words: bool) -> (usize, bool, bool) {
        let marker = self.at(self.pos);
        let mut end = self.pos;
        while end < self.max && self.at(end) == marker {
            end += 1;
        }
        let before = self.src[..self.pos].chars().next_back().unwrap_or(' ');
        let after = self.src[..self.max]
            .get(end..)
            .and_then(|rest| rest.chars().next())
            .unwrap_or(' ');
        let (before_mark, after_mark) = (is_punctuation(before), is_punctuation(after));
        let (before_space, after_space) = (is_white(before), is_white(after));
        let left = !after_space && (!after_mark || before_space || before_mark);
        let right = !before_space && (!before_mark || after_space || after_mark);
        (
            end - self.pos,
            left && (split_words || !right || before_mark),
            right && (split_words || !left || after_mark),
        )
    }

    fn delimiter(&mut self, marker: u8, length: usize, text: &str, open: bool, close: bool) {
        self.push(Inline::Text(text.to_owned()));
        self.delimiters[self.list].push(Delimiter {
            marker,
            length,
            at: self.out.len() - 1,
            end: None,
            open,
            close,
        });
    }

    /// A run that can neither open nor close is text like any other.
    fn inert(&mut self, length: usize) {
        self.pending
            .push_str(&self.src[self.pos..self.pos + length]);
        self.pos += length;
    }

    fn strike(&mut self) -> bool {
        let (length, open, close) = self.run(true);
        if length < 2 {
            return false;
        }
        if !open && !close {
            self.inert(length);
            return true;
        }
        if length % 2 == 1 {
            self.push(Inline::Text("~".into()));
            self.odd_tildes.push(self.out.len() - 1);
        }
        for _ in 0..length / 2 {
            self.delimiter(b'~', 0, "~~", open, close);
        }
        self.pos += length;
        true
    }

    fn emphasis(&mut self) -> bool {
        let marker = self.at(self.pos);
        let (length, open, close) = self.run(marker == b'*');
        if !open && !close {
            self.inert(length);
            return true;
        }
        let text = if marker == b'*' { "*" } else { "_" };
        for _ in 0..length {
            self.delimiter(marker, length, text, open, close);
        }
        self.pos += length;
        true
    }

    /// The `]` that closes the `[` at `start`; a link may hold no other link.
    fn label_end(&mut self, start: usize, no_links: bool) -> Option<usize> {
        // No `]` left, no label: without this a run of `[` is scanned from each of them.
        // Not before a backtick, whose scan leaves notes that change what comes later.
        if start >= self.last_closer && start >= self.last_backtick {
            return None;
        }
        let old = self.pos;
        self.pos = start + 1;
        let mut level = 1;
        let mut found = None;
        while self.pos < self.max {
            let marker = self.at(self.pos);
            if marker == b']' {
                level -= 1;
                if level == 0 {
                    found = Some(self.pos);
                    break;
                }
            }
            let before = self.pos;
            self.skip();
            if marker == b'[' {
                if before + 1 == self.pos {
                    level += 1;
                } else if no_links {
                    break;
                }
            }
        }
        self.pos = old;
        found
    }

    fn skip_space(&self, mut pos: usize) -> usize {
        while pos < self.max && (is_blank(self.at(pos)) || self.at(pos) == b'\n') {
            pos += 1;
        }
        pos
    }

    /// `(address "title")` at `pos`, an `(`: the address, the title, where the `)` should be,
    /// and whether it is there.
    fn destination(&self, pos: usize) -> Option<(String, String, usize)> {
        let mut pos = self.skip_space(pos + 1);
        if pos >= self.max {
            return None;
        }
        let (mut href, mut title) = (String::new(), String::new());
        if let Some((address, end)) = link::destination(self.src, pos, self.max) {
            let address = link::normalize(&address);
            if link::allowed(&address) {
                href = address;
                pos = end;
            }
        }
        let after = pos;
        pos = self.skip_space(pos);
        let found = link::title(self.src, pos, self.max, None);
        if pos < self.max && after != pos && found.ok {
            title = found.text;
            pos = self.skip_space(found.end);
        }
        Some((href, title, pos))
    }

    /// The definition named by `[label]`, `[]` or nothing after a link's words.
    fn defined(
        &mut self,
        mut pos: usize,
        words: (usize, usize),
    ) -> Option<(String, String, usize)> {
        if self.references.is_empty() {
            return None;
        }
        let mut name = "";
        if pos < self.max && self.at(pos) == b'[' {
            let start = pos + 1;
            match self.label_end(pos, false) {
                Some(end) => {
                    name = &self.src[start..end];
                    pos = end + 1;
                }
                None => pos = words.1 + 1,
            }
        } else {
            pos = words.1 + 1;
        }
        if name.is_empty() {
            name = &self.src[words.0..words.1];
        }
        let (href, title) = self.references.get(&link::label(name))?;
        let left = self.left.get().checked_sub(href.len() + title.len())?;
        self.left.set(left);
        Some((href.clone(), title.clone(), pos))
    }

    fn link(&mut self, silent: bool) -> bool {
        let max = self.max;
        let words = self.pos + 1;
        let Some(end) = self.label_end(self.pos, true) else {
            return false;
        };
        let mut pos = end + 1;
        let mut inline = None;
        if pos < max && self.at(pos) == b'(' {
            let Some((href, title, close)) = self.destination(pos) else {
                return false;
            };
            if close < max && self.at(close) == b')' {
                inline = Some((href, title, close + 1));
            }
            // Where a failed `(…)` stopped, a definition's label is looked for.
            // markdown-it steps past one UTF-16 unit. A surrogate pair cannot
            // expose a following '[' in that single step.
            pos = match self.src[close..].chars().next() {
                Some(c) if c.len_utf16() == 1 => close + c.len_utf8(),
                _ => max,
            };
        }
        let Some((href, title, pos)) = inline.or_else(|| self.defined(pos, (words, end))) else {
            return false;
        };
        if !silent {
            self.pos = words;
            self.max = end;
            self.push(Inline::Link { href, title });
            self.level += 1;
            self.outer.push(self.list);
            self.list = self.delimiters.len();
            self.delimiters.push(Vec::new());
            self.tokenize();
            self.list = self.outer.pop().unwrap_or(0);
            self.level -= 1;
            self.push(Inline::LinkEnd);
        }
        self.pos = pos;
        self.max = max;
        true
    }

    /// An image is no part of a document; only where it ends matters.
    fn image(&mut self, silent: bool) -> bool {
        if self.at(self.pos + 1) != b'[' {
            return false;
        }
        let words = self.pos + 2;
        let Some(end) = self.label_end(self.pos + 1, false) else {
            return false;
        };
        let pos = end + 1;
        let found = if pos < self.max && self.at(pos) == b'(' {
            self.destination(pos)
                .filter(|d| d.2 < self.max && self.at(d.2) == b')')
                .map(|d| d.2 + 1)
        } else {
            self.defined(pos, (words, end)).map(|d| d.2)
        };
        let Some(pos) = found else {
            return false;
        };
        if !silent {
            self.push(Inline::Image);
        }
        self.pos = pos;
        true
    }

    /// `<scheme:…>` and `<name@host>`.
    fn autolink(&mut self, silent: bool) -> bool {
        let start = self.pos;
        let mut pos = start;
        loop {
            pos += 1;
            if pos >= self.max || self.at(pos) == b'<' {
                return false;
            }
            if self.at(pos) == b'>' {
                break;
            }
        }
        let url = &self.src[start + 1..pos];
        let scheme = url.split_once(':').is_some_and(|(scheme, rest)| {
            (2..=32).contains(&scheme.len())
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c))
                && !rest.bytes().any(|c| c <= b' ')
        });
        let address = if scheme {
            url.to_owned()
        } else if is_email(url) {
            format!("mailto:{url}")
        } else {
            return false;
        };
        let href = link::normalize(&address);
        if !link::allowed(&href) {
            return false;
        }
        if !silent {
            let title = String::new();
            self.push(Inline::Link { href, title });
            self.push(Inline::Text(link::readable(url)));
            self.push(Inline::LinkEnd);
        }
        self.pos = pos + 1;
        true
    }

    fn entity(&mut self, silent: bool) -> bool {
        let start = self.pos;
        if start + 1 >= self.max {
            return false;
        }
        let numeric = self.at(start + 1) == b'#';
        let from = start + 1 + usize::from(numeric);
        let hex = numeric && matches!(self.at(from), b'x' | b'X');
        let digits = from + usize::from(hex);
        let mut end = digits;
        let limit = match (numeric, hex) {
            (false, _) => 32,
            (true, true) => 6,
            (true, false) => 7,
        };
        while end - digits <= limit && {
            let c = self.at(end);
            if numeric && !hex {
                c.is_ascii_digit()
            } else if numeric {
                c.is_ascii_hexdigit()
            } else {
                c.is_ascii_alphanumeric()
            }
        } {
            end += 1;
        }
        let length = end - digits;
        if length == 0 || length > limit || self.at(end) != b';' {
            return false;
        }
        let decoded = if numeric {
            let radix = if hex { 16 } else { 10 };
            let code = u32::from_str_radix(&self.src[digits..end], radix).unwrap_or(0);
            link::numbered(code).unwrap_or('\u{fffd}').to_string()
        } else {
            if length < 2 || !self.at(digits).is_ascii_alphabetic() {
                return false;
            }
            match link::named(&self.src[digits..=end]) {
                Some(value) => value.to_owned(),
                None => return false,
            }
        };
        if !silent {
            // A piece of its own: its spaces break no line.
            self.push(Inline::Text(decoded));
        }
        self.pos = end + 1;
        true
    }

    /// `...`, `--`, `---` and straight quotes as a typographer writes them.
    fn typography(&mut self) -> bool {
        let c = self.at(self.pos);
        let mut end = self.pos + 1;
        while end < self.max && self.at(end) == c {
            end += 1;
        }
        let count = end - self.pos;
        match c {
            b'.' if count >= 3 => {
                self.pending.push('…');
                end = self.pos + 3;
            }
            b'-' if count >= 2 => {
                let (em, en) = match count % 6 {
                    0 | 3 => (count / 3, 0),
                    2 | 4 => (0, count / 2),
                    1 => (count / 3 - 1, 2),
                    _ => (count / 3, 1),
                };
                self.pending.push_str(&"—".repeat(em));
                self.pending.push_str(&"–".repeat(en));
            }
            b'\'' | b'"' => {
                self.quote(c);
                end = self.pos + 1;
            }
            _ => return false,
        }
        self.pos = end;
        true
    }

    fn quote(&mut self, quote: u8) {
        let before = self.src[..self.pos].chars().next_back();
        let after = self.src[self.pos + 1..self.max].chars().next();
        let can_open = after.is_some_and(|next| !next.is_whitespace())
            && before.is_none_or(|prev| {
                prev.is_whitespace()
                    || is_punctuation(prev) && (quote != b'\'' || !matches!(prev, ']' | ')'))
            });
        let can_close = before.is_some_and(|prev| !prev.is_whitespace())
            && after.is_none_or(|next| next.is_whitespace() || is_punctuation(next));
        if quote == b'"' {
            let closing = can_close && self.double_quote;
            self.double_quote = !closing && (self.double_quote || can_open);
            self.pending.push(if closing { '”' } else { '“' });
            return;
        }
        if let (Some(at), true) = (self.single_quote, can_close) {
            if let Some(Inline::Text(open)) = self.out.get_mut(at) {
                *open = "‘".into();
            }
            self.single_quote = None;
            self.pending.push('’');
        } else if can_open {
            // A piece of its own, so that it can be turned round.
            self.push(Inline::Text("’".into()));
            self.single_quote = Some(self.out.len() - 1);
        } else {
            self.pending.push('’');
        }
    }

    /// Matches openers with closers, then turns them into the pieces they stand for.
    fn pair(&mut self) {
        let mut lone = Vec::new();
        for list in &mut self.delimiters {
            match_up(list);
        }
        // Strikes before emphasis, in every list.
        for list in &self.delimiters {
            for opener in list.iter().filter(|d| d.marker == b'~') {
                let Some(end) = opener.end else {
                    continue;
                };
                let closer = list[end].at;
                self.out[opener.at] = Inline::Open(Style::Strike);
                self.out[closer] = Inline::Close(Style::Strike);
                if self.odd_tildes.binary_search(&(closer - 1)).is_ok() {
                    lone.push(closer - 1);
                }
            }
        }
        // A `~` left of an odd run goes after the strikes that close behind it.
        while let Some(at) = lone.pop() {
            let mut end = at + 1;
            while matches!(self.out.get(end), Some(Inline::Close(Style::Strike))) {
                end += 1;
            }
            self.out.swap(at, end - 1);
        }
        for list in &self.delimiters {
            let mut i = list.len();
            while i > 0 {
                i -= 1;
                let opener = &list[i];
                if opener.marker == b'~' {
                    continue;
                }
                let Some(end) = opener.end else {
                    continue;
                };
                let closer = list[end].at;
                // Two pairs, one right inside the other, are bold.
                let bold = i > 0
                    && list[i - 1].end == Some(end + 1)
                    && list[i - 1].marker == opener.marker
                    && list[i - 1].at + 1 == opener.at
                    && list[end + 1].at == closer + 1;
                let style = if bold { Style::Bold } else { Style::Italic };
                self.out[opener.at] = Inline::Open(style);
                self.out[closer] = Inline::Close(style);
                if bold {
                    self.out[list[i - 1].at] = Inline::Text(String::new());
                    self.out[list[end + 1].at] = Inline::Text(String::new());
                    i -= 1;
                }
            }
        }
    }
}

/// Gives each opener its closer.
fn match_up(delimiters: &mut [Delimiter]) {
    // Per marker, kind of closer and length, the place no opener is found before.
    let mut bottom: HashMap<(u8, usize), isize> = HashMap::new();
    // How far back each delimiter may jump over those already settled.
    let mut jumps: Vec<usize> = Vec::with_capacity(delimiters.len());
    // The first delimiter of the closer's run.
    let mut header = 0;
    let mut last_at = None;
    for closer in 0..delimiters.len() {
        jumps.push(0);
        let (marker, length, at) = {
            let d = &delimiters[closer];
            (d.marker, d.length, d.at)
        };
        if delimiters[header].marker != marker || last_at.is_none_or(|last| last + 1 != at) {
            header = closer;
        }
        last_at = Some(at);
        if !delimiters[closer].close {
            continue;
        }
        let key = (
            marker,
            usize::from(delimiters[closer].open) * 3 + length % 3,
        );
        let lowest = bottom.get(&key).copied().unwrap_or(-1);
        let mut opener = header as isize - jumps[header] as isize - 1;
        let mut lowest_here = Some(opener);
        while opener > lowest {
            let i = opener as usize;
            opener -= jumps[i] as isize + 1;
            let d = &delimiters[i];
            if d.marker != marker || !d.open || d.end.is_some() {
                continue;
            }
            // A run that can both open and close pairs only if the two lengths do not add up
            // to a multiple of three.
            let odd = (d.close || delimiters[closer].open)
                && (d.length + length) % 3 == 0
                && (d.length % 3 != 0 || length % 3 != 0);
            if odd {
                continue;
            }
            let jump = if i > 0 && !delimiters[i - 1].open {
                jumps[i - 1] + 1
            } else {
                0
            };
            jumps[closer] = closer - i + jump;
            jumps[i] = jump;
            delimiters[closer].open = false;
            delimiters[i].end = Some(closer);
            delimiters[i].close = false;
            lowest_here = None;
            last_at = None;
            break;
        }
        if let Some(lowest) = lowest_here {
            let open = delimiters[closer].open;
            bottom.insert((marker, usize::from(open) * 3 + length % 3), lowest);
        }
    }
}

/// What may stand as an address between `<` and `>`.
fn is_email(text: &str) -> bool {
    let Some((name, host)) = text.split_once('@') else {
        return false;
    };
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c))
        && host.split('.').all(label)
}
