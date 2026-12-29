//! The document as an assistive program knows it: one unseen text field over the drawn text, whose
//! letters stand where the drawn ones do.

use super::*;
use doc::Reader;
use rune::{MarkRange, TextGeometryLine};
use std::collections::HashMap;

/// Past this many bytes Rune takes the places of a field's letters from its own layout, not
/// from the app (`RUN_MAX_BYTES`): nothing is measured then.
const MOST: usize = 64 * 1024;

/// What the layout finds the letters of block `i` by.
pub(crate) fn letters_key(i: usize) -> String {
    format!("letters{i}")
}

/// One drawn line of a block: where the caret goes before each of its letters and after the last
/// of them.
#[derive(PartialEq)]
struct Line {
    y: f32,
    h: f32,
    carets: Vec<f32>,
}

/// Only the blocks in the latest layout, indexed by their place in the document.
#[derive(Default)]
pub(super) struct Drawn(HashMap<usize, Vec<Line>>);

impl Drawn {
    /// Rune needs the complete text, including lines outside the viewport. Until a
    /// block is measured after an edit, its previous stops may belong to different text.
    fn append(
        &self,
        places: &mut Vec<TextGeometryLine>,
        i: usize,
        start: usize,
        text: &str,
        last: bool,
        rule: bool,
    ) {
        let letters = text.chars().count();
        let lines = self
            .0
            .get(&i)
            .filter(|lines| lines.iter().map(|l| l.carets.len() - 1).sum::<usize>() == letters);
        let end = start + text.len() + usize::from(!last);
        let Some(lines) = lines else {
            let y = places.last().map_or(0., |p| p.rect[1] + p.rect[3]);
            places.push(TextGeometryLine {
                range: start..end,
                rect: [0., y, 0., if rule { 2. } else { 0. }],
                carets: vec![0.; letters + 1 + usize::from(!last)],
            });
            return;
        };
        let mut from = start;
        for (n, line) in lines.iter().enumerate() {
            let mut carets = line.carets.clone();
            let to = if n + 1 == lines.len() {
                if !last {
                    carets.extend(carets.last().copied());
                }
                end
            } else {
                text[from - start..]
                    .char_indices()
                    .nth(carets.len() - 1)
                    .map_or(start + text.len(), |(b, _)| from + b)
            };
            let (lo, hi) = carets
                .iter()
                .fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
            places.push(TextGeometryLine {
                range: from..to,
                rect: [lo, line.y, hi - lo, line.h],
                carets,
            });
            from = to;
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}

/// A reader can arrive or leave even when the editor does not have focus.
pub(crate) fn poll<S: Writes>(
    state: &mut S,
    tx: &mut Tx,
    field: fn(&mut S) -> Option<&mut Field>,
) -> bool {
    let Some(f) = field(state) else { return false };
    let active = tx.assistive_technology();
    let switched = active != (f.reader != Reader::Off);
    if switched || (active && f.measure) {
        f.reader = if !active {
            Reader::Off
        } else {
            let bytes: usize = f.blocks().iter().map(|b| b.len() + 1).sum();
            if bytes.saturating_sub(1) + f.preedit.len() > MOST {
                Reader::Text
            } else {
                Reader::Letters
            }
        };
        f.measure = f.reader == Reader::Letters;
        if f.measure {
            measure(tx, field);
        } else {
            f.drawn = Drawn::default();
        }
    }
    switched
}

/// Measures what is drawn of the letters, once what was just changed or scrolled is laid out.
pub(super) fn measure<S: Writes>(tx: &mut Tx, find: fn(&mut S) -> Option<&mut Field>) {
    tx.read_layout(KEY, move |s: &mut S, field, tx| {
        tx.live_only();
        let found = find(s).filter(|f| f.reader == Reader::Letters).zip(field);
        let Some((f, [left, top, ..])) = found else {
            return;
        };
        let keys: Vec<String> = (0..f.blocks().len()).map(letters_key).collect();
        tx.read_highlights_after_layout(page::SCROLL, keys, move |s: &mut S, batch, tx| {
            let found = find(s).zip(batch.viewport_rect);
            let Some((f, view)) = found else {
                return;
            };
            let mut drawn = HashMap::new();
            for (i, hit) in batch.highlights.iter().enumerate() {
                let Some(hit) = hit else {
                    continue;
                };
                let mut lines: Vec<Line> = Vec::new();
                for &[x, y, _, h] in &hit.lines {
                    let (x, y) = (x + view[0] - left, y + view[1] - top);
                    match lines.last_mut() {
                        Some(line) if (line.y - y).abs() < 1. => line.carets.push(x),
                        last => {
                            // The last letter of a wrapped line ends where it begins.
                            if let Some(line) = last {
                                line.carets.extend(line.carets.last().copied());
                            }
                            lines.push(Line {
                                y,
                                h,
                                carets: vec![x],
                            });
                        }
                    }
                }
                drawn.insert(i, lines);
            }
            let pending = std::mem::take(&mut f.measure);
            if !pending && f.drawn.0 == drawn {
                tx.live_only();
            } else {
                f.drawn.0 = drawn;
            }
        });
    });
}

impl Field {
    /// The selection as it is told. A piece held whole is all of it, and the caret beside a
    /// piece is at its start or its end.
    fn told_selection(&self) -> (Pos, Pos) {
        let sel = self.editor.selection();
        let (depth, after) = match sel.hold {
            Hold::Text => return (sel.anchor, sel.head),
            Hold::Node(depth) => (depth, None),
            Hold::Gap { depth, after } => (depth, Some(after)),
            Hold::Cells => return (sel.head, self.editor.cell_end(sel.head.block)),
        };
        let blocks = self.editor.blocks();
        let (mut first, mut last) = (sel.head.block, sel.head.block);
        let piece = |i: usize| blocks[i].path.get(depth).map(Frame::id);
        if let Some(id) = piece(first) {
            while first > 0 && piece(first - 1) == Some(id) {
                first -= 1;
            }
            while last + 1 < blocks.len() && piece(last + 1) == Some(id) {
                last += 1;
            }
        }
        let (start, end) = (Pos::new(first, 0), Pos::new(last, self.len(last)));
        match after {
            None => (start, end),
            Some(false) => (start, start),
            Some(true) => (end, end),
        }
    }

    /// The document as one text, with headings, links and the places of its lines.
    fn told(&self) -> (TextEdit, Vec<TextGeometryLine>) {
        let blocks = self.editor.blocks();
        let head = self.editor.selection().head;
        let mut value = String::new();
        let mut kinds = Vec::new();
        let mut links = Vec::new();
        let mut places = Vec::new();
        for (i, block) in blocks.iter().enumerate() {
            let start = value.len();
            for run in &block.runs {
                value.push_str(&run.text);
            }
            if head.block == i && !self.preedit.is_empty() {
                value.insert_str(start + head.offset, &self.preedit);
            }
            let end = value.len();
            let last = i + 1 == blocks.len();
            if !last {
                value.push('\n');
            }
            let text = &value[start..end];
            kinds.push(match block.kind {
                Kind::Heading(level) => rune::Block::Heading(level),
                _ => rune::Block::Paragraph,
            });
            kinds.resize(
                kinds.len() + text.matches('\n').count(),
                rune::Block::Paragraph,
            );
            let mut at = 0;
            for run in &block.runs {
                let mut range = at..at + run.text.len();
                at = range.end;
                let Some((href, _)) = &run.marks.link else {
                    continue;
                };
                if head.block == i && range.end > head.offset {
                    if range.start >= head.offset {
                        range.start += self.preedit.len();
                    }
                    range.end += self.preedit.len();
                }
                links.push(MarkRange::new(
                    start + range.start..start + range.end,
                    rune::Mark::Link(href.to_string()),
                ));
            }

            if self.reader == Reader::Letters {
                self.drawn
                    .append(&mut places, i, start, text, last, block.kind == Kind::Rule);
            }
        }
        let mut all = TextEdit::new(value);
        all.set_blocks(kinds);
        all.set_marks(links);
        let (anchor, head) = self.told_selection();
        let composed = self.preedit_at.min(self.preedit.len());
        all.set_selection(self.flat(anchor) + composed, self.flat(head) + composed);
        (all, places)
    }
}

/// The whole document as one editable text field for assistive programs. It is not seen.
pub(super) fn hidden<S: Writes>(of: &Field, target: Target<S>) -> El {
    let (all, places) = of.told();
    let field = rune::text_input(&all, theme().t_lead)
        .key(format!("{PREFIX}all"))
        .color(Color::TRANSPARENT)
        // Rune skips geometry-only changes. Tell the reader when the boxes are ready.
        .busy(of.measure)
        .text_geometry(places)
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .a11y_text_actions(&[Action::SetTextSelection, Action::ReplaceSelectedText])
        .on_a11y_text_action(move |s: &mut S, action, tx| assist(s, target, action, tx));
    if of.focused {
        field.a11y_focused()
    } else {
        field
    }
}
