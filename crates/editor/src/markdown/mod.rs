//! Markdown as the old reader, markdown-it, reads it: its default rules without HTML, with
//! tables and strike. The blocks come first, as a flat list; [`Document::inline`] then reads the
//! text of one block, when every link definition is known.

mod block;
mod inline;
mod link;
mod punct;

use std::{cell::Cell, collections::HashMap};

/// Containers and links nested deeper than this are not read.
const MAX_NESTING: usize = 100;

/// How much text the uses of link definitions may come to. Each use repeats the whole address, so
/// that a short message could otherwise fill the memory; past this, they stay words.
const MAX_REPEATED: usize = 4 << 20;

/// An address and a title.
type References = HashMap<String, (String, String)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug)]
pub enum Token {
    QuoteOpen,
    QuoteClose,
    /// `start` is set for a numbered list. `tight`: no paragraph shows as one anywhere inside.
    ListOpen {
        start: Option<u32>,
        tight: bool,
    },
    ListClose,
    ItemOpen,
    ItemClose,
    TableOpen,
    TableClose,
    RowOpen {
        header: bool,
    },
    RowClose,
    Cell {
        header: bool,
        align: CellAlign,
        content: String,
    },
    /// `hidden`: the paragraph of a tight list item, which shows as its text alone.
    Paragraph {
        content: String,
        hidden: bool,
    },
    Heading {
        level: u8,
        content: String,
    },
    /// `info` is what follows the fence, `text` ends with its line end.
    Code {
        info: String,
        text: String,
    },
    Rule,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Style {
    Italic,
    Bold,
    Strike,
}

#[derive(Debug)]
pub enum Inline {
    /// Never empty; a line end that breaks nothing is a `\n` in it.
    Text(String),
    Code(String),
    Break,
    Open(Style),
    Close(Style),
    Link {
        href: String,
        title: String,
    },
    LinkEnd,
    Image,
}

pub struct Document {
    pub tokens: Vec<Token>,
    references: References,
    /// What is left of `MAX_REPEATED`.
    left: Cell<usize>,
}

/// What a line of a text is, as far as a merge of lines must know. `at`: how many bytes of it
/// belong to the quotes and lists around; `cells`: how many its table has beside one another;
/// `spaces`: what is left of a tab that is cut there.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Line {
    Text,
    Header { at: usize, cells: usize },
    Dashes { at: usize, cells: usize },
    Row { at: usize, cells: usize },
    Code { at: usize, spaces: usize },
}

/// What each line of `markdown` is, its lines parted by `\n`.
pub fn lines(markdown: &str) -> Vec<Line> {
    block::lines(&markdown.replace('\r', " "))
}

pub fn parse(markdown: &str) -> Document {
    let source = markdown
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', "\u{fffd}");
    let (tokens, references) = block::parse(&source);
    Document {
        tokens,
        references,
        left: Cell::new(MAX_REPEATED),
    }
}

impl Document {
    /// The pieces of one block's text. `smart` turns straight quotes, `--` and `...` into the
    /// typographer's characters.
    pub fn inline(&self, content: &str, smart: bool) -> Vec<Inline> {
        inline::parse(content, &self.references, &self.left, smart)
    }
}

use link::unescape;

/// What JavaScript calls white space.
fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// The language a fence names: the first word after it.
pub fn language(info: &str) -> String {
    unescape(info)
        .trim_matches(is_js_space)
        .split(is_js_space)
        .next()
        .unwrap_or("")
        .to_owned()
}
