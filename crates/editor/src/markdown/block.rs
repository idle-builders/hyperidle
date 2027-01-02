//! The block rules of markdown-it, read line by line.

use super::{CellAlign, Line, MAX_NESTING, References, Token, link};

/// Cells a table may make up for short rows.
const MAX_FILLED_CELLS: isize = 0x10000;

/// The rules that may end another block.
#[derive(Clone, Copy)]
enum Ends {
    Paragraph,
    Quote,
    List,
}

struct State<'a> {
    src: &'a str,
    /// Where each line begins, ends, where its first non-blank is, and its indent in columns.
    /// Quotes and lists move these while their content is read.
    begin: Vec<usize>,
    end: Vec<usize>,
    shift: Vec<usize>,
    indent: Vec<isize>,
    /// Columns taken before `begin`, for the width of a tab.
    offset: Vec<usize>,
    block_indent: isize,
    line: usize,
    line_max: usize,
    tight: bool,
    list_indent: isize,
    /// Whether the rules that end a block are asked about a paragraph.
    in_paragraph: bool,
    level: usize,
    tokens: Vec<Token>,
    references: References,
    /// Where each line of the source starts, and what it is.
    starts: Vec<usize>,
    kinds: Vec<Line>,
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// The trim of a block's text, which keeps Unicode spaces.
fn trim(text: &str) -> &str {
    text.trim_matches([' ', '\t', '\n', '\r'])
}

pub(super) fn parse(src: &str) -> (Vec<Token>, References) {
    let s = read(src);
    (s.tokens, s.references)
}

pub(super) fn lines(src: &str) -> Vec<Line> {
    let mut kinds = read(src).kinds;
    kinds.resize(src.split('\n').count(), Line::Text);
    kinds
}

fn read(src: &str) -> State<'_> {
    let mut s = State {
        src,
        begin: Vec::new(),
        end: Vec::new(),
        shift: Vec::new(),
        indent: Vec::new(),
        offset: Vec::new(),
        block_indent: 0,
        line: 0,
        line_max: 0,
        tight: false,
        list_indent: -1,
        in_paragraph: false,
        level: 0,
        tokens: Vec::new(),
        references: References::new(),
        starts: Vec::new(),
        kinds: Vec::new(),
    };
    let bytes = src.as_bytes();
    let (mut start, mut shift, mut indent, mut found) = (0, 0, 0, false);
    for (at, &c) in bytes.iter().enumerate() {
        if !found {
            if is_blank(c) {
                shift += 1;
                indent += if c == b'\t' { 4 - indent % 4 } else { 1 };
                continue;
            }
            found = true;
        }
        if c == b'\n' || at + 1 == bytes.len() {
            let end = if c == b'\n' { at } else { at + 1 };
            s.push_line(start, end, shift, indent);
            (start, shift, indent, found) = (at + 1, 0, 0, false);
        }
    }
    s.line_max = s.begin.len();
    // One line past the last, so that looking there needs no care.
    s.push_line(src.len(), src.len(), 0, 0);
    s.tokenize(0, s.line_max);
    s
}

impl State<'_> {
    fn push_line(&mut self, begin: usize, end: usize, shift: usize, indent: isize) {
        self.begin.push(begin);
        self.end.push(end);
        self.shift.push(shift);
        self.indent.push(indent);
        self.offset.push(0);
        self.starts.push(begin);
        self.kinds.push(Line::Text);
    }

    fn at(&self, pos: usize) -> u8 {
        self.src.as_bytes().get(pos).copied().unwrap_or(0)
    }

    /// Where the text of a line starts.
    fn first(&self, line: usize) -> usize {
        self.begin[line] + self.shift[line]
    }

    fn is_empty(&self, line: usize) -> bool {
        self.first(line) >= self.end[line]
    }

    /// A line indented four columns past its container, which only code may start with.
    fn over_indented(&self, line: usize) -> bool {
        self.indent[line] - self.block_indent >= 4
    }

    fn skip_blanks(&self, mut pos: usize) -> usize {
        while is_blank(self.at(pos)) {
            pos += 1;
        }
        pos
    }

    fn skip(&self, mut pos: usize, c: u8) -> usize {
        while pos < self.src.len() && self.at(pos) == c {
            pos += 1;
        }
        pos
    }

    /// Where a line goes on after up to `indent` columns, and how many those were.
    fn after(&self, line: usize, indent: isize, last: usize) -> (usize, isize) {
        let start = self.begin[line];
        let (mut first, mut column) = (start, 0);
        while first < last && column < indent {
            let c = self.at(first);
            if c == b'\t' {
                column += 4 - (column + self.offset[line] as isize) % 4;
            } else if c == b' ' || first < start + self.shift[line] {
                column += 1;
            } else {
                break;
            }
            first += 1;
        }
        (first, column)
    }

    fn mark_code(&mut self, from: usize, to: usize, indent: isize) {
        for line in from..to {
            let (first, column) = self.after(line, indent, self.end[line]);
            self.kinds[line] = Line::Code {
                at: first - self.starts[line],
                spaces: (column - indent).max(0) as usize,
            };
        }
    }

    /// The lines `from..to` without up to `indent` columns of each.
    fn lines(&self, from: usize, to: usize, indent: isize, keep_last_end: bool) -> String {
        let mut out = String::new();
        for line in from..to {
            let last = if line + 1 < to || keep_last_end {
                (self.end[line] + 1).min(self.src.len())
            } else {
                self.end[line]
            };
            let (first, column) = self.after(line, indent, last);
            // A tab cut in two leaves its other columns as spaces.
            for _ in indent..column {
                out.push(' ');
            }
            out.push_str(self.src.get(first..last).unwrap_or(""));
        }
        out
    }

    fn tokenize(&mut self, start: usize, end: usize) {
        let mut line = start;
        let mut had_empty = false;
        while line < end {
            while line < self.line_max && self.is_empty(line) {
                line += 1;
            }
            self.line = line;
            if line >= end || self.indent[line] < self.block_indent {
                break;
            }
            if self.level >= MAX_NESTING {
                self.line = end;
                break;
            }
            let _ = self.table(line, end, false)
                || self.code(line, end)
                || self.fence(line, end, false)
                || self.quote(line, end, false)
                || self.rule(line, false)
                || self.list(line, end, false)
                || self.reference(line)
                || self.heading(line, false)
                || self.underlined(line, end)
                || self.paragraph(line, end);
            self.tight = !had_empty;
            if self.is_empty(self.line - 1) {
                had_empty = true;
            }
            line = self.line;
            if line < end && self.is_empty(line) {
                had_empty = true;
                line += 1;
                self.line = line;
            }
        }
    }

    /// Whether a rule that may end this kind of block starts at `line`.
    fn ends(&mut self, ends: Ends, line: usize, end: usize) -> bool {
        matches!(ends, Ends::Paragraph) && self.table(line, end, true)
            || self.fence(line, end, true)
            || self.quote(line, end, true)
            || self.rule(line, true)
            || !matches!(ends, Ends::List)
                && (self.list(line, end, true) || self.heading(line, true))
    }

    fn open(&mut self, token: Token) {
        self.level += 1;
        self.tokens.push(token);
    }

    fn close(&mut self, token: Token) {
        self.level -= 1;
        self.tokens.push(token);
    }

    /// The cells of a table line: split at `|`, a `\|` being a `|` in a cell.
    fn cells(&self, line: usize) -> Vec<String> {
        let text = self
            .src
            .get(self.first(line)..self.end[line])
            .unwrap_or("")
            .trim_matches(super::is_js_space);
        let bytes = text.as_bytes();
        let mut cells = Vec::new();
        let mut current = String::new();
        let mut last = 0;
        for (pos, &c) in bytes.iter().enumerate() {
            if c != b'|' {
                continue;
            }
            if pos > 0 && bytes[pos - 1] == b'\\' {
                current.push_str(&text[last..pos - 1]);
                last = pos;
            } else {
                current.push_str(&text[last..pos]);
                cells.push(std::mem::take(&mut current));
                last = pos + 1;
            }
        }
        current.push_str(&text[last..]);
        cells.push(current);
        if cells.first().is_some_and(String::is_empty) {
            cells.remove(0);
        }
        if cells.last().is_some_and(String::is_empty) {
            cells.pop();
        }
        cells
    }

    fn table(&mut self, start: usize, end: usize, silent: bool) -> bool {
        if start + 2 > end {
            return false;
        }
        let second = start + 1;
        if self.indent[second] < self.block_indent || self.over_indented(second) {
            return false;
        }
        // The line of dashes under the header.
        let mut pos = self.first(second);
        if pos + 1 >= self.end[second] {
            return false;
        }
        let (a, b) = (self.at(pos), self.at(pos + 1));
        if !b"|-:".contains(&a) || !(b"|-:".contains(&b) || is_blank(b)) || a == b'-' && is_blank(b)
        {
            return false;
        }
        pos += 2;
        while pos < self.end[second] {
            if !b"|-: \t".contains(&self.at(pos)) {
                return false;
            }
            pos += 1;
        }
        let columns: Vec<&str> = self.src[self.first(second)..self.end[second]]
            .split('|')
            .collect();
        let mut aligns = Vec::new();
        for (i, column) in columns.iter().enumerate() {
            let column = column.trim_matches(super::is_js_space);
            if column.is_empty() {
                if i == 0 || i == columns.len() - 1 {
                    continue;
                }
                return false;
            }
            let dashes = column.strip_prefix(':').unwrap_or(column);
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            if dashes.is_empty() || dashes.bytes().any(|c| c != b'-') {
                return false;
            }
            aligns.push(match (column.starts_with(':'), column.ends_with(':')) {
                (true, true) => CellAlign::Center,
                (false, true) => CellAlign::Right,
                (true, false) => CellAlign::Left,
                _ => CellAlign::None,
            });
        }
        if self.over_indented(start)
            || !self
                .src
                .get(self.first(start)..self.end[start])
                .is_some_and(|line| line.contains('|'))
        {
            return false;
        }
        let header = self.cells(start);
        if header.is_empty() || header.len() != aligns.len() {
            return false;
        }
        if silent {
            return true;
        }
        let outer = std::mem::replace(&mut self.in_paragraph, false);
        self.tokens.push(Token::TableOpen);
        let cells = aligns.len();
        let at = |s: &Self, line: usize| s.first(line) - s.starts[line];
        self.kinds[start] = Line::Header {
            at: at(self, start),
            cells,
        };
        self.kinds[second] = Line::Dashes {
            at: at(self, second),
            cells,
        };
        self.row(&header, &aligns, true);
        let mut filled: isize = 0;
        let mut line = start + 2;
        while line < end {
            if self.indent[line] < self.block_indent || self.ends(Ends::Quote, line, end) {
                break;
            }
            let cells = self.cells(line);
            let blank = self
                .src
                .get(self.first(line)..self.end[line])
                .unwrap_or("")
                .trim_matches(super::is_js_space)
                .is_empty();
            if blank || self.over_indented(line) {
                break;
            }
            filled += aligns.len() as isize - cells.len() as isize;
            if filled > MAX_FILLED_CELLS {
                break;
            }
            self.row(&cells, &aligns, false);
            self.kinds[line] = Line::Row {
                at: at(self, line),
                cells: aligns.len(),
            };
            line += 1;
        }
        self.tokens.push(Token::TableClose);
        self.in_paragraph = outer;
        self.line = line;
        true
    }

    fn row(&mut self, cells: &[String], aligns: &[CellAlign], header: bool) {
        self.tokens.push(Token::RowOpen { header });
        for (i, &align) in aligns.iter().enumerate() {
            let content = cells
                .get(i)
                .map_or("", |c| c.trim_matches(super::is_js_space));
            self.tokens.push(Token::Cell {
                header,
                align,
                content: content.to_owned(),
            });
        }
        self.tokens.push(Token::RowClose);
    }

    /// Lines indented by four columns.
    fn code(&mut self, start: usize, end: usize) -> bool {
        if !self.over_indented(start) {
            return false;
        }
        let mut next = start + 1;
        let mut last = next;
        while next < end {
            if self.is_empty(next) {
                next += 1;
            } else if self.over_indented(next) {
                next += 1;
                last = next;
            } else {
                break;
            }
        }
        self.line = last;
        self.mark_code(start, last, 4 + self.block_indent);
        let text = self.lines(start, last, 4 + self.block_indent, false) + "\n";
        self.tokens.push(Token::Code {
            info: String::new(),
            text,
        });
        true
    }

    fn fence(&mut self, start: usize, end: usize, silent: bool) -> bool {
        let mut pos = self.first(start);
        let mut max = self.end[start];
        if self.over_indented(start) || pos + 3 > max {
            return false;
        }
        let marker = self.at(pos);
        if marker != b'~' && marker != b'`' {
            return false;
        }
        let after = self.skip(pos, marker);
        let length = after - pos;
        if length < 3 {
            return false;
        }
        let info = &self.src[after..max];
        if marker == b'`' && info.contains('`') {
            return false;
        }
        if silent {
            return true;
        }
        let mut line = start;
        let mut closed = false;
        loop {
            line += 1;
            if line >= end {
                break;
            }
            pos = self.first(line);
            max = self.end[line];
            if pos < max && self.indent[line] < self.block_indent {
                break;
            }
            if self.at(pos) != marker || self.over_indented(line) {
                continue;
            }
            let after = self.skip(pos, marker);
            if after - pos < length || self.skip_blanks(after) < max {
                continue;
            }
            closed = true;
            break;
        }
        let info = info.to_owned();
        self.line = line + usize::from(closed);
        self.mark_code(start + 1, line, self.indent[start]);
        let text = self.lines(start + 1, line, self.indent[start], true);
        self.tokens.push(Token::Code { info, text });
        true
    }

    fn quote(&mut self, start: usize, end: usize, silent: bool) -> bool {
        if self.over_indented(start) || self.at(self.first(start)) != b'>' {
            return false;
        }
        if silent {
            return true;
        }
        let line_max = self.line_max;
        let outer = std::mem::replace(&mut self.in_paragraph, false);
        let mut saved = Vec::new();
        let mut last_empty = false;
        let mut next = start;
        while next < end {
            let outdented = self.indent[next] < self.block_indent;
            let mut pos = self.first(next);
            let max = self.end[next];
            if pos >= max {
                break;
            }
            let old = (
                self.begin[next],
                self.offset[next],
                self.indent[next],
                self.shift[next],
            );
            if self.at(pos) == b'>' && !outdented {
                pos += 1;
                let mut initial = self.indent[next] + 1;
                // One blank after `>` belongs to the marker; a tab may belong only in part.
                let (mut spaced, mut tab_left) = (false, false);
                if self.at(pos) == b' ' {
                    pos += 1;
                    initial += 1;
                    spaced = true;
                } else if self.at(pos) == b'\t' {
                    spaced = true;
                    if (self.offset[next] as isize + initial) % 4 == 3 {
                        pos += 1;
                        initial += 1;
                    } else {
                        tab_left = true;
                    }
                }
                saved.push(old);
                self.begin[next] = pos;
                let mut column = initial;
                while pos < max && is_blank(self.at(pos)) {
                    column += if self.at(pos) == b'\t' {
                        4 - (column + self.offset[next] as isize + isize::from(tab_left)) % 4
                    } else {
                        1
                    };
                    pos += 1;
                }
                last_empty = pos >= max;
                self.offset[next] = (self.indent[next] + 1 + isize::from(spaced)) as usize;
                self.indent[next] = column - initial;
                self.shift[next] = pos - self.begin[next];
                next += 1;
                continue;
            }
            if last_empty {
                break;
            }
            if self.ends(Ends::Quote, next, end) {
                // Nothing inside may run on into the line that ended the quote.
                self.line_max = next;
                if self.block_indent != 0 {
                    saved.push(old);
                    self.indent[next] -= self.block_indent;
                }
                break;
            }
            saved.push(old);
            // A line that carries on a paragraph without its `>`.
            self.indent[next] = -1;
            next += 1;
        }
        let block_indent = std::mem::replace(&mut self.block_indent, 0);
        self.open(Token::QuoteOpen);
        self.tokenize(start, next);
        self.close(Token::QuoteClose);
        self.line_max = line_max;
        self.in_paragraph = outer;
        for (i, (begin, offset, indent, shift)) in saved.into_iter().enumerate() {
            let line = start + i;
            self.begin[line] = begin;
            self.offset[line] = offset;
            self.indent[line] = indent;
            self.shift[line] = shift;
        }
        self.block_indent = block_indent;
        true
    }

    /// Three or more `*`, `-` or `_` alone on a line.
    fn rule(&mut self, line: usize, silent: bool) -> bool {
        let max = self.end[line];
        let mut pos = self.first(line);
        let marker = self.at(pos);
        if self.over_indented(line) || !b"*-_".contains(&marker) {
            return false;
        }
        let mut count = 0;
        while pos < max {
            let c = self.at(pos);
            if c == marker {
                count += 1;
            } else if !is_blank(c) {
                return false;
            }
            pos += 1;
        }
        if count < 3 {
            return false;
        }
        if !silent {
            self.line = line + 1;
            self.tokens.push(Token::Rule);
        }
        true
    }

    /// Where the marker of a bullet item ends.
    fn bullet(&self, line: usize) -> Option<usize> {
        let pos = self.first(line);
        if !matches!(self.at(pos), b'*' | b'-' | b'+') {
            return None;
        }
        (pos + 1 >= self.end[line] || is_blank(self.at(pos + 1))).then_some(pos + 1)
    }

    /// Where the marker of a numbered item ends: up to nine digits, then `.` or `)`.
    fn number(&self, line: usize) -> Option<usize> {
        let start = self.first(line);
        let max = self.end[line];
        if start + 1 >= max || !self.at(start).is_ascii_digit() {
            return None;
        }
        let mut pos = start + 1;
        loop {
            if pos >= max {
                return None;
            }
            let c = self.at(pos);
            pos += 1;
            if c.is_ascii_digit() {
                if pos - start >= 10 {
                    return None;
                }
            } else if c == b')' || c == b'.' {
                break;
            } else {
                return None;
            }
        }
        (pos >= max || is_blank(self.at(pos))).then_some(pos)
    }

    fn list(&mut self, start: usize, end: usize, silent: bool) -> bool {
        if self.over_indented(start)
            || self.list_indent >= 0
                && self.indent[start] - self.list_indent >= 4
                && self.indent[start] < self.block_indent
        {
            return false;
        }
        let interrupting = silent && self.in_paragraph && self.indent[start] >= self.block_indent;
        let mut number = None;
        let mut after = if let Some(after) = self.number(start) {
            let value: u32 = self.src[self.first(start)..after - 1].parse().unwrap_or(1);
            if interrupting && value != 1 {
                return false;
            }
            number = Some(value);
            after
        } else if let Some(after) = self.bullet(start) {
            after
        } else {
            return false;
        };
        // An empty item does not interrupt a paragraph.
        if interrupting && self.skip_blanks(after) >= self.end[start] {
            return false;
        }
        if silent {
            return true;
        }
        let marker = self.at(after - 1);
        let at = self.tokens.len();
        self.open(Token::ListOpen {
            start: number,
            tight: true,
        });
        let mut tight = true;
        let mut next = start;
        let mut after_empty = false;
        let outer = std::mem::replace(&mut self.in_paragraph, false);
        while next < end {
            let max = self.end[next];
            let mut pos = after;
            let initial = self.indent[next] + (after - self.first(next)) as isize;
            let mut column = initial;
            while pos < max && is_blank(self.at(pos)) {
                column += if self.at(pos) == b'\t' {
                    4 - (column + self.offset[next] as isize) % 4
                } else {
                    1
                };
                pos += 1;
            }
            let content = pos;
            let mut spaces = if content >= max { 1 } else { column - initial };
            if spaces > 4 {
                spaces = 1;
            }
            self.open(Token::ItemOpen);
            let (old_tight, old_shift, old_indent) =
                (self.tight, self.shift[next], self.indent[next]);
            let old_list_indent = std::mem::replace(&mut self.list_indent, self.block_indent);
            self.block_indent = initial + spaces;
            self.tight = true;
            self.shift[next] = content - self.begin[next];
            self.indent[next] = column;
            if content >= max && next + 1 < self.begin.len() && self.is_empty(next + 1) {
                // An empty item followed by a blank line ends there.
                self.line = (next + 2).min(end);
            } else {
                self.tokenize(next, end);
            }
            if !self.tight || after_empty {
                tight = false;
            }
            after_empty = self.line - next > 1 && self.is_empty(self.line - 1);
            self.block_indent = self.list_indent;
            self.list_indent = old_list_indent;
            self.shift[next] = old_shift;
            self.indent[next] = old_indent;
            self.tight = old_tight;
            self.close(Token::ItemClose);
            next = self.line;
            if next >= end
                || self.indent[next] < self.block_indent
                || self.over_indented(next)
                || self.ends(Ends::List, next, end)
            {
                break;
            }
            let found = if number.is_some() {
                self.number(next)
            } else {
                self.bullet(next)
            };
            match found {
                Some(found) if self.at(found - 1) == marker => after = found,
                _ => break,
            }
        }
        self.close(Token::ListClose);
        self.line = next;
        self.in_paragraph = outer;
        self.tighten(at, tight);
        true
    }

    /// Hides the paragraphs of a tight list's own items, and notes whether any paragraph shows.
    fn tighten(&mut self, at: usize, tight: bool) {
        let mut depth = 0;
        let mut shown = false;
        for token in &mut self.tokens[at..] {
            match token {
                Token::QuoteOpen | Token::ListOpen { .. } | Token::ItemOpen => depth += 1,
                Token::QuoteClose | Token::ListClose | Token::ItemClose => depth -= 1,
                Token::Paragraph { hidden, .. } => {
                    if tight && depth == 2 {
                        *hidden = true;
                    }
                    shown |= !*hidden;
                }
                _ => {}
            }
        }
        if let Token::ListOpen { tight, .. } = &mut self.tokens[at] {
            *tight = !shown;
        }
    }

    /// The next line of a link definition, if it may go on there.
    fn definition_goes_on(&mut self, line: usize) -> Option<usize> {
        let end = self.line_max;
        if line >= end || self.is_empty(line) {
            return None;
        }
        let lazy = self.indent[line] - self.block_indent > 3 || self.indent[line] < 0;
        if !lazy {
            let outer = std::mem::replace(&mut self.in_paragraph, false);
            let ended = self.ends(Ends::Paragraph, line, end);
            self.in_paragraph = outer;
            if ended {
                return None;
            }
        }
        Some(self.first(line))
    }

    /// `[label]: address "title"`.
    fn reference(&mut self, start: usize) -> bool {
        const LABEL: usize = 999;
        let src = self.src;
        let line_end = |s: &State, line: usize| (s.end[line] + 1).min(src.len());
        let mut pos = self.first(start);
        let mut next = start + 1;
        if self.over_indented(start) || self.at(pos) != b'[' {
            return false;
        }
        let mut max = line_end(self, start);
        let mut label = String::new();
        pos += 1;
        let mut from = pos;
        let label_end = loop {
            if pos >= max || label.len() + pos - from > LABEL * 4 {
                return false;
            }
            let mut c = self.at(pos);
            if c == b'[' {
                return false;
            }
            if c == b']' {
                break pos;
            }
            if c == b'\\' {
                pos += 1;
                c = self.at(pos);
            }
            if c == b'\n' && pos < max {
                let Some(on) = self.definition_goes_on(next) else {
                    return false;
                };
                label.push_str(&src[from..max]);
                pos = on;
                from = on;
                max = line_end(self, next);
                next += 1;
                continue;
            }
            pos += 1;
        };
        if self.at(label_end + 1) != b':' {
            return false;
        }
        label.push_str(&src[from..label_end]);
        if label.len() > LABEL && label.chars().count() > LABEL {
            return false;
        }

        // Spaces and line ends before and after the address.
        macro_rules! skip_space {
            () => {
                while pos < max {
                    if self.at(pos) == b'\n' {
                        let Some(on) = self.definition_goes_on(next) else {
                            break;
                        };
                        pos = on;
                        max = line_end(self, next);
                        next += 1;
                    } else if is_blank(self.at(pos)) {
                        pos += 1;
                    } else {
                        break;
                    }
                }
            };
        }
        pos = label_end + 2;
        skip_space!();
        let Some((address, after)) = link::destination(src, pos, max) else {
            return false;
        };
        let href = link::normalize(&address);
        if !link::allowed(&href) {
            return false;
        }
        pos = after;
        let (address_end, address_max, address_line) = (pos, max, next);
        skip_space!();
        let title_start = pos;
        let mut title = link::title(src, pos, max, None);
        while title.goes_on {
            let Some(on) = self.definition_goes_on(next) else {
                break;
            };
            pos = on;
            max = line_end(self, next);
            next += 1;
            title = link::title(src, pos, max, Some(title));
        }
        let mut text = if title_start != address_end && title.ok {
            pos = title.end;
            title.text
        } else {
            (pos, max, next) = (address_end, address_max, address_line);
            String::new()
        };
        while pos < max && is_blank(self.at(pos)) {
            pos += 1;
        }
        if pos < max && self.at(pos) != b'\n' && !text.is_empty() {
            // Something follows the title: the definition ends with the address.
            text.clear();
            (pos, max, next) = (address_end, address_max, address_line);
            while pos < max && is_blank(self.at(pos)) {
                pos += 1;
            }
        }
        if pos < max && self.at(pos) != b'\n' {
            return false;
        }
        let label = link::label(&label);
        if label.is_empty() {
            return false;
        }
        self.references.entry(label).or_insert((href, text));
        self.line = next;
        true
    }

    fn heading(&mut self, line: usize, silent: bool) -> bool {
        let mut pos = self.first(line);
        let max = self.end[line];
        if self.over_indented(line) || self.at(pos) != b'#' || pos >= max {
            return false;
        }
        let mut level = 1;
        pos += 1;
        while self.at(pos) == b'#' && pos < max && level <= 6 {
            level += 1;
            pos += 1;
        }
        if level > 6 || pos < max && !is_blank(self.at(pos)) {
            return false;
        }
        if silent {
            return true;
        }
        // A closing run of `#` is not text.
        let text = self.src[pos..max].trim_end_matches([' ', '\t']);
        let bare = text.trim_end_matches('#');
        let text = if bare.len() < text.len() && bare.ends_with([' ', '\t']) {
            bare
        } else {
            text
        };
        let content = trim(text).to_owned();
        self.line = line + 1;
        self.tokens.push(Token::Heading { level, content });
        true
    }

    /// A paragraph with a line of `=` or `-` under it.
    fn underlined(&mut self, start: usize, end: usize) -> bool {
        if self.over_indented(start) {
            return false;
        }
        let outer = std::mem::replace(&mut self.in_paragraph, true);
        let mut level = 0;
        let mut next = start + 1;
        while next < end && !self.is_empty(next) {
            if self.indent[next] - self.block_indent > 3 {
                next += 1;
                continue;
            }
            if self.indent[next] >= self.block_indent {
                let pos = self.first(next);
                let marker = self.at(pos);
                if pos < self.end[next]
                    && (marker == b'-' || marker == b'=')
                    && self.skip_blanks(self.skip(pos, marker)) >= self.end[next]
                {
                    level = if marker == b'=' { 1 } else { 2 };
                    break;
                }
            }
            if self.indent[next] >= 0 && self.ends(Ends::Paragraph, next, end) {
                break;
            }
            next += 1;
        }
        self.in_paragraph = outer;
        if level == 0 {
            return false;
        }
        let content = trim(&self.lines(start, next, self.block_indent, false)).to_owned();
        self.line = next + 1;
        self.tokens.push(Token::Heading { level, content });
        true
    }

    fn paragraph(&mut self, start: usize, end: usize) -> bool {
        let outer = std::mem::replace(&mut self.in_paragraph, true);
        let mut next = start + 1;
        while next < end && !self.is_empty(next) {
            let lazy = self.indent[next] - self.block_indent > 3 || self.indent[next] < 0;
            if !lazy && self.ends(Ends::Paragraph, next, end) {
                break;
            }
            next += 1;
        }
        let content = trim(&self.lines(start, next, self.block_indent, false)).to_owned();
        self.line = next;
        self.tokens.push(Token::Paragraph {
            content,
            hidden: false,
        });
        self.in_paragraph = outer;
        true
    }
}
