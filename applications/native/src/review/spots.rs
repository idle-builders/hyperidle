//! ReviewPart.tsx `quote`, `textPositions` and `Image`: what pointing at a part stores, byte for
//! byte as the old page sends it.

use crate::design::content::js_space;
use crate::design::doc;
use crate::reader::object;
use serde_json::Value;
use std::ops::Range;
use std::rc::Rc;

/// A few words for what was pointed at, in quotes. The old page counts and cuts in UTF-16 units.
pub fn quote(words: &str) -> String {
    // One unit past the limit says that there is more: the rest is never read.
    let units: Vec<u16> = words
        .split(js_space)
        .filter(|w| !w.is_empty())
        .enumerate()
        .flat_map(|(n, word)| (n > 0).then_some(" ").into_iter().chain([word]))
        .flat_map(str::encode_utf16)
        .take(41)
        .collect();
    if units.len() > 40 {
        format!("“{}…”", String::from_utf16_lossy(&units[..39]))
    } else {
        format!("“{}”", String::from_utf16_lossy(&units))
    }
}

/// A number as the old page writes it: a whole one has no point.
fn number(value: f64) -> Value {
    if value.fract() == 0. {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

pub fn line(file: &str, line: Option<&Value>, removed: bool) -> Value {
    let mut spot = vec![("kind".into(), "line".into()), ("file".into(), file.into())];
    if let Some(line) = line {
        spot.push(("line".into(), line.clone()));
    }
    if removed {
        spot.push(("removed".into(), Value::Bool(true)));
    }
    Value::Object(spot.into_iter().collect())
}

pub fn figure(label: &str) -> Value {
    object([("kind", "figure".into()), ("label", label.into())])
}

pub fn item(item: &str) -> Value {
    object([("kind", "item".into()), ("item", item.into())])
}

pub fn range(start: usize, end: usize) -> Value {
    object([
        ("kind", "range".into()),
        ("start", Value::from(start as i64)),
        ("end", Value::from(end as i64)),
    ])
}

/// The box dragged over an image, `[x, y, x2, y2]` in fractions of what was dragged over:
/// `[x, y, w, h]`.
pub fn dragged([x, y, x2, y2]: [f64; 4]) -> [f64; 4] {
    [x.min(x2), y.min(y2), (x2 - x).abs(), (y2 - y).abs()]
}

/// The region a drag points at: a small one around it when it is hardly a box.
pub fn region(drag: [f64; 4]) -> Value {
    let [mut x, mut y, mut w, mut h] = dragged(drag);
    if w < 0.02 || h < 0.02 {
        x = (x - 0.025).clamp(0., 0.95);
        y = (y - 0.025).clamp(0., 0.95);
        (w, h) = (0.05, 0.05);
    }
    object([
        ("kind", "region".into()),
        ("x", number(x)),
        ("y", number(y)),
        ("w", number(w)),
        ("h", number(h)),
    ])
}

/// One run of letters in a text as it is drawn, and where it stands in the source.
pub struct Word {
    block: usize,
    /// Bytes of the block's own text.
    at: Range<usize>,
    /// UTF-16 units of the source.
    md: Range<usize>,
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Every word of `blocks`, found in `source` one after the other. A word ends where the look
/// of the letters changes, as it does in the old editor.
pub fn words(blocks: &[Rc<doc::Block>], source: &str) -> Vec<Word> {
    let mut found = Vec::new();
    let (mut from, mut from_units) = (0, 0);
    for (block, shown) in blocks.iter().enumerate() {
        let mut start = 0;
        for run in &shown.runs {
            let mut rest = run.text.as_str();
            let mut at = start;
            while let Some(first) = rest.find(|c| !js_space(c)) {
                let word = &rest[first..];
                let len = word.find(js_space).unwrap_or(word.len());
                let word = &word[..len];
                at += first;
                if let Some(here) = source[from..].find(word) {
                    let md = from_units + units(&source[from..from + here]);
                    let end = md + units(word);
                    found.push(Word {
                        block,
                        at: at..at + len,
                        md: md..end,
                    });
                    from += here + len;
                    from_units = end;
                }
                at += len;
                rest = &rest[first + len..];
            }
            start += run.text.len();
        }
    }
    found
}

/// A place in the text as drawn: a block and a byte of its own text.
pub type Place = (usize, usize);

/// The stretch of the source that the words selected between `from` and `to` stand in.
pub fn stretch(
    blocks: &[Rc<doc::Block>],
    words: &[Word],
    from: Place,
    to: Place,
) -> Option<Range<usize>> {
    let selected = |w: &&Word| (w.block, w.at.end) > from && (w.block, w.at.start) < to;
    let first = words.iter().find(selected)?;
    let last = words.iter().rev().find(selected)?;
    let between = |block: usize, range: Range<usize>| units(&blocks[block].text()[range]);
    let mut start = first.md.start;
    if from.0 == first.block && from.1 > first.at.start {
        start += between(from.0, first.at.start..from.1);
    }
    let mut end = last.md.end;
    if to.0 == last.block && to.1 < last.at.end {
        end -= between(to.0, to.1..last.at.end);
    }
    (start < end).then_some(start..end)
}

/// The last letter of the source's `start..end` as drawn: its block and its bytes there.
pub fn last_letter(
    blocks: &[Rc<doc::Block>],
    words: &[Word],
    start: usize,
    end: usize,
) -> Option<(usize, Range<usize>)> {
    let last = words
        .iter()
        .rev()
        .find(|w| w.md.end > start && w.md.start < end)?;
    let word = &blocks[last.block].text()[last.at.clone()];
    let wanted = end.min(last.md.end) - last.md.start;
    let mut seen = 0;
    let letter = word.char_indices().find(|(_, c)| {
        seen += c.len_utf16();
        seen >= wanted
    });
    let (at, letter) = letter?;
    let at = last.at.start + at;
    Some((last.block, at..at + letter.len_utf8()))
}
