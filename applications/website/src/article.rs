//! One document page: its Markdown as HTML, and its title.

use std::collections::{BTreeMap, HashSet};

use hyperidle_editor::markdown::{self, CellAlign, Inline, Style, Token};

use crate::{Result, highlight, links};

fn text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn attribute(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => text(out, c.encode_utf8(&mut [0; 4])),
        }
    }
}

/// Starts `tag` on a line of its own.
fn block(out: &mut String, tag: &str) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(tag);
}

/// A heading's anchor, from its words as they show.
fn slug(pieces: &[Inline], used: &mut HashSet<String>) -> (String, String) {
    let words: String = pieces
        .iter()
        .filter_map(|p| match p {
            Inline::Text(t) | Inline::Code(t) => Some(t.replace('\n', " ")),
            Inline::Break => Some(" ".into()),
            _ => None,
        })
        .collect();
    let slug: String = words
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect();
    let mut unique = slug.clone();
    let mut n = 0;
    while !used.insert(unique.clone()) {
        n += 1;
        unique = format!("{slug}-{n}");
    }
    (unique, words)
}

struct Page<'a> {
    source: &'a str,
    base: &'a str,
    files: &'a BTreeMap<String, String>,
    out: String,
}

impl Page<'_> {
    fn inline(&mut self, pieces: Vec<Inline>) -> Result<()> {
        for piece in pieces {
            let out = &mut self.out;
            match piece {
                Inline::Text(t) => text(out, &t),
                Inline::Code(code) => {
                    out.push_str("<code>");
                    text(out, &code);
                    out.push_str("</code>");
                }
                Inline::Break => out.push_str("<br />\n"),
                Inline::Open(style) => out.push_str(match style {
                    Style::Italic => "<em>",
                    Style::Bold => "<strong>",
                    Style::Strike => "<del>",
                }),
                Inline::Close(style) => out.push_str(match style {
                    Style::Italic => "</em>",
                    Style::Bold => "</strong>",
                    Style::Strike => "</del>",
                }),
                Inline::Link { href, title } => {
                    let href = self.target(href)?;
                    self.out.push_str("<a href=\"");
                    attribute(&mut self.out, &href);
                    if !title.is_empty() {
                        self.out.push_str("\" title=\"");
                        attribute(&mut self.out, &title);
                    }
                    self.out.push_str("\">");
                }
                Inline::LinkEnd => out.push_str("</a>"),
                Inline::Image => {
                    return Err(format!("Images are not supported: {}", self.source).into());
                }
            }
        }
        Ok(())
    }

    /// Where a link leads on the site.
    fn target(&self, raw: String) -> Result<String> {
        let Some(url) = links::href(&raw, self.source, self.base) else {
            return Ok(raw);
        };
        if let Some(id) = url
            .strip_prefix(self.base)
            .and_then(|s| s.strip_prefix("docs/"))
        {
            let id = id
                .split(['?', '#'])
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if !self.files.contains_key(id) {
                return Err(format!("Broken link in {} to {raw}", self.source).into());
            }
        }
        Ok(url)
    }
}

/// The page's title, its first heading of the top level, and its body.
pub fn render(
    md: &str,
    source: &str,
    base: &str,
    files: &BTreeMap<String, String>,
) -> Result<(String, String)> {
    let document = markdown::parse(md);
    let mut page = Page {
        source,
        base,
        files,
        out: String::new(),
    };
    let mut anchors = HashSet::new();
    let mut title = None;
    let mut ordered = Vec::new();
    for token in &document.tokens {
        match token {
            Token::QuoteOpen => block(&mut page.out, "<blockquote>\n"),
            Token::QuoteClose => page.out.push_str("</blockquote>\n"),
            Token::ListOpen { start, .. } => {
                ordered.push(start.is_some());
                match start {
                    None => block(&mut page.out, "<ul>\n"),
                    Some(1) => block(&mut page.out, "<ol>\n"),
                    Some(n) => block(&mut page.out, &format!("<ol start=\"{n}\">\n")),
                }
            }
            Token::ListClose => page.out.push_str(if ordered.pop() == Some(true) {
                "</ol>\n"
            } else {
                "</ul>\n"
            }),
            Token::ItemOpen => block(&mut page.out, "<li>"),
            Token::ItemClose => page.out.push_str("</li>\n"),
            Token::TableOpen => page.out.push_str("<div class=\"table-wrap\"><table>"),
            Token::TableClose => page.out.push_str("</tbody></table>\n</div>"),
            Token::RowOpen { header } => {
                page.out
                    .push_str(if *header { "<thead><tr>" } else { "<tr>" })
            }
            // The header is the first row, and the only one of its kind.
            Token::RowClose => page.out.push_str(if page.out.ends_with("</th>") {
                "</tr></thead><tbody>\n"
            } else {
                "</tr>\n"
            }),
            Token::Cell {
                header,
                align,
                content,
            } => {
                let tag = if *header { "th" } else { "td" };
                page.out.push('<');
                page.out.push_str(tag);
                page.out.push_str(match align {
                    CellAlign::None => ">",
                    CellAlign::Left => " style=\"text-align: left\">",
                    CellAlign::Center => " style=\"text-align: center\">",
                    CellAlign::Right => " style=\"text-align: right\">",
                });
                page.inline(document.inline(content, true))?;
                page.out.push_str(&format!("</{tag}>"));
            }
            Token::Paragraph { content, hidden } => {
                if !hidden {
                    block(&mut page.out, "<p>");
                }
                page.inline(document.inline(content, true))?;
                if !hidden {
                    page.out.push_str("</p>\n");
                }
            }
            Token::Heading { level, content } => {
                let pieces = document.inline(content, true);
                let (anchor, words) = slug(&pieces, &mut anchors);
                if *level == 1 && title.is_none() {
                    title = Some(words);
                }
                block(&mut page.out, &format!("<h{level} id=\""));
                attribute(&mut page.out, &anchor);
                page.out.push_str("\">");
                page.inline(pieces)?;
                page.out.push_str(&format!("</h{level}>\n"));
            }
            Token::Code { info, text } => {
                let language = markdown::language(info);
                page.out.push_str(&highlight::block(&language, text));
            }
            Token::Rule => block(&mut page.out, "<hr />\n"),
        }
    }
    Ok((title.unwrap_or_else(|| links::id(source)), page.out))
}
