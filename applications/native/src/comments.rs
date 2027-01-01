//! How the document page reads its comments out of the document's thread (doc-page.ts). A comment
//! is the messages that share one pin on the document's text; the newest message's pin is what it
//! covers now. A pin keeps the characters it covered and their words, so the text is found again
//! after what is around it changes. Pins count UTF-16 units of the stored Markdown; here every
//! place is a byte of it.

use crate::reader::{redacted, string};
use hyperidle_editor::{Block, Pos};
use serde_json::Value;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// One message of a comment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Said {
    pub id: String,
    pub sender: String,
    pub at: String,
    pub text: String,
    /// The mentions as they are written in `text`.
    pub mentions: Vec<String>,
    mentioned: Vec<String>,
    pub change: Option<Change>,
}

/// A change proposed in a message: `from` is what its pin covered, `to` what it should become.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub from: String,
    pub to: String,
    /// Who settled it, and whether they applied it.
    pub settled: Option<(bool, String)>,
    /// The message's own pin, where the change is looked for.
    label: String,
    spot: (usize, usize),
}

/// How a line of a change is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Line {
    Out,
    Same,
    In,
}

impl Change {
    /// Think.tsx `ChangeBox`: the old lines that are gone, then the new ones, those that were
    /// there before without a sign. Empty new lines are left out.
    pub(crate) fn lines(&self) -> Vec<(Line, &str)> {
        let was: Vec<&str> = self.from.split('\n').collect();
        let now: Vec<&str> = self.to.split('\n').filter(|l| !l.is_empty()).collect();
        let gone = was
            .iter()
            .filter(|l| !now.contains(l))
            .map(|l| (Line::Out, *l));
        let here = now.iter().map(|l| {
            let kind = if was.contains(l) {
                Line::Same
            } else {
                Line::In
            };
            (kind, *l)
        });
        gone.chain(here).collect()
    }

    /// `body` with the change put in where its text is now, or `None` when the text there is no
    /// longer `from` (doc-page.ts `locate`, then `changeAt`).
    pub(crate) fn applied_to(&self, body: &str) -> Option<String> {
        let at = find_pin(body, &self.label, self.spot)?;
        (body[at.clone()] == self.from)
            .then(|| format!("{}{}{}", &body[..at.start], self.to, &body[at.end..]))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Comment {
    pub id: String,
    /// Oldest first.
    pub messages: Vec<Said>,
    /// What the newest pin covers: its words and where they were.
    pub label: String,
    spot: (usize, usize),
    pub resolved: bool,
}

/// The pin a message carries when it is a comment on this document's text.
fn pin_on<'a>(message: &'a Value, document: &str) -> Option<&'a Value> {
    let live = string(message, "type") == Some("plain")
        && !redacted(message)
        && matches!(message.get("deletedAt"), None | Some(Value::Null));
    let anchor = message.get("payload")?.get("anchor")?;
    let reviewed = !matches!(anchor.get("review"), None | Some(Value::Null));
    (live && !reviewed && string(anchor, "part") == Some(document)).then_some(anchor)
}

fn said(message: &Value) -> Said {
    let payload = message.get("payload");
    let refs = payload
        .and_then(|p| p.get("refs"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mentions = refs.iter().filter(|r| string(r, "kind") == Some("mention"));
    let field = |m: &Value, key| string(m, key).unwrap_or_default().to_owned();
    Said {
        id: field(message, "id"),
        sender: field(message, "senderId"),
        at: field(message, "createdAt"),
        text: payload.map(|p| field(p, "text")).unwrap_or_default(),
        mentions: mentions.clone().map(|r| field(r, "sourceText")).collect(),
        mentioned: mentions.map(|r| field(r, "identityId")).collect(),
        change: None,
    }
}

fn change_of(message: &Value, label: &str, spot: (usize, usize)) -> Option<Change> {
    let change = message.get("payload")?.get("change")?;
    let settled = change.get("settled").and_then(|s| {
        let applied = string(s, "state")? == "applied";
        Some((applied, string(s, "by").unwrap_or_default().to_owned()))
    });
    Some(Change {
        from: string(change, "from")?.to_owned(),
        to: string(change, "to")?.to_owned(),
        settled,
        label: label.to_owned(),
        spot,
    })
}

/// `open_thread`'s messages in any order; comments come in the order they were started.
pub(crate) fn comments_of(messages: &[Value], document: &str) -> Vec<Comment> {
    let mut sorted: Vec<&Value> = messages.iter().collect();
    sorted.sort_by_key(|m| string(m, "createdAt").unwrap_or_default());
    let mut comments: Vec<Comment> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for message in sorted {
        let Some(anchor) = pin_on(message, document) else {
            continue;
        };
        let Some(id) = string(anchor, "id") else {
            continue;
        };
        let i = *at.entry(id).or_insert_with(|| {
            comments.push(Comment {
                id: id.to_owned(),
                messages: Vec::new(),
                label: String::new(),
                spot: (0, 0),
                resolved: !matches!(message.get("resolvedAt"), None | Some(Value::Null)),
            });
            comments.len() - 1
        });
        let label = string(anchor, "label").unwrap_or_default();
        let number = |spot: &Value, key| Some(spot.get(key)?.as_u64()? as usize);
        let spot = anchor
            .get("spot")
            .filter(|s| string(s, "kind") == Some("range"))
            .and_then(|s| Some((number(s, "start")?, number(s, "end")?)));
        let comment = &mut comments[i];
        comment.label = label.to_owned();
        comment.spot = spot.unwrap_or_else(|| (0, utf16(label)));
        let change = change_of(message, label, comment.spot);
        comment.messages.push(Said {
            change,
            ..said(message)
        });
    }
    comments
}

pub(crate) fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte `units` UTF-16 units after byte `from` of `text`; its end when it is shorter.
fn advance(text: &str, from: usize, units: usize) -> usize {
    let (at, split) = position(text, from, units);
    if split { at + 4 } else { at }
}

// A stale offset can land between the two UTF-16 units of a character. Keep the
// preceding byte boundary and the spare unit for distance and the next pin.
fn position(text: &str, from: usize, units: usize) -> (usize, bool) {
    const STRIDE: usize = 64;
    let (mut at, mut left) = (from, units);
    while left > 0 {
        // In plain stretches a byte is a unit, and they are passed a stride at a time.
        let plain = text.as_bytes().get(at..at + STRIDE);
        if left >= STRIDE && plain.is_some_and(<[u8]>::is_ascii) {
            (at, left) = (at + STRIDE, left - STRIDE);
        } else if let Some(c) = text[at..].chars().next() {
            if left < c.len_utf16() {
                return (at, true);
            }
            (at, left) = (at + c.len_utf8(), left - c.len_utf16());
        } else {
            break;
        }
    }
    (at, false)
}

/// A pin's UTF-16 spot as bytes of `text`.
pub(crate) fn spot_bytes(text: &str, spot: (usize, usize)) -> Range<usize> {
    let start = advance(text, 0, spot.0);
    start..advance(text, 0, spot.1).max(start)
}

/// Bytes of `text` as a pin's UTF-16 spot.
pub(crate) fn spot_units(text: &str, range: &Range<usize>) -> (usize, usize) {
    let start = utf16(&text[..range.start]);
    (start, start + utf16(&text[range.clone()]))
}

/// The nearest occurrence by UTF-16 distance, earlier on ties. Only the last
/// match on the left and the first on the right can win, even for overlapping words.
fn nearest(body: &str, words: &str, (at, split): (usize, bool)) -> Option<usize> {
    let right = if split { at + 4 } else { at };
    let end = body.floor_char_boundary(at.saturating_add(words.len()));
    // Edits usually move a pin just a few bytes. Search locally first. A
    // UTF-16 unit takes at most three bytes, so no farther match can win
    // once the window covers three times the best distance.
    let mut reach = 256;
    loop {
        let from = body.floor_char_boundary(at.saturating_sub(reach));
        let to = body.ceil_char_boundary((right + reach + words.len()).min(body.len()));
        let before = body[from..end].rfind(words).map(|i| from + i);
        let after = body[right..to].find(words).map(|i| right + i);
        let best = before
            .into_iter()
            .chain(after)
            .map(|i| {
                let distance = if i <= at {
                    utf16(&body[i..at])
                } else {
                    utf16(&body[right..i])
                };
                (distance, i)
            })
            .min();
        if (from == 0 && to == body.len())
            || best.is_some_and(|(distance, _)| distance <= reach / 3)
        {
            return best.map(|(_, i)| i);
        }
        reach *= 4;
    }
}

/// Where the text of a pin is in `body` now: at the pinned spot, or else at the nearest copy of
/// its words.
pub(crate) fn find_pin(body: &str, label: &str, spot: (usize, usize)) -> Option<Range<usize>> {
    let was = position(body, 0, spot.0);
    pin_near(body, label, was, spot.1.saturating_sub(spot.0))
}

/// [`find_pin`] when the pinned spot is already known as byte `was`, `length` units long.
fn pin_near(body: &str, label: &str, was: (usize, bool), length: usize) -> Option<Range<usize>> {
    let (at, split) = was;
    if !split && body[at..].starts_with(label) && utf16(label) <= length {
        return Some(at..advance(body, at, length));
    }
    let found = nearest(body, label, was)?;
    Some(found..advance(body, found, length.max(utf16(label))))
}

/// Where each comment's text is in `body` now, or `None` when it is gone.
pub(crate) fn locate(body: &str, comments: &[Comment]) -> Vec<Option<Range<usize>>> {
    // The pinned spots are reached in one walk down the text.
    let mut order: Vec<usize> = (0..comments.len()).collect();
    order.sort_by_key(|&i| comments[i].spot.0);
    let mut found = vec![None; comments.len()];
    let (mut byte, mut units) = (0, 0);
    for i in order {
        let comment = &comments[i];
        let (start, end) = comment.spot;
        let was = position(body, byte, start - units);
        byte = was.0;
        units = start - usize::from(was.1);
        let length = end.saturating_sub(start);
        found[i] = pin_near(body, &comment.label, was, length).or_else(|| {
            let mut applied = comment
                .messages
                .iter()
                .rev()
                .filter_map(|m| m.change.as_ref())
                .filter(|c| matches!(c.settled, Some((true, _))) && !c.to.is_empty())
                .map(|c| c.to.as_str());
            applied.find_map(|to| nearest(body, to, was).map(|at| at..at + to.len()))
        });
    }
    found
}

/// One run of the editor's words: where it is in the document and where the same characters are
/// in the Markdown.
#[derive(Clone, Copy, Debug)]
struct Segment {
    block: usize,
    offset: usize,
    md: usize,
    length: usize,
}

/// The editor's runs of text, each found in the Markdown after the one before.
pub(crate) struct Segments(Vec<Segment>);

impl Segments {
    pub(crate) fn of(blocks: &[Rc<Block>], md: &str) -> Self {
        let mut out = Vec::new();
        let mut from = 0;
        for (block, b) in blocks.iter().enumerate() {
            let mut offset = 0;
            for run in &b.runs {
                let text = run.text.as_str();
                if !text.is_empty()
                    && text != "\n"
                    && let Some(at) = md[from..].find(text)
                {
                    let md = from + at;
                    out.push(Segment {
                        block,
                        offset,
                        md,
                        length: text.len(),
                    });
                    from = md + text.len();
                }
                offset += text.len();
            }
        }
        Segments(out)
    }

    fn place(s: &Segment, md: usize) -> Pos {
        Pos::new(s.block, s.offset + (md - s.md))
    }

    /// The place of byte `at` of the Markdown; between runs it moves into the run on its side.
    fn across(&self, at: usize, start: bool) -> Option<Pos> {
        // The first run that has not ended before `at`.
        let i = self.0.partition_point(|s| s.md + s.length < at);
        match self.0.get(i).filter(|s| s.md <= at) {
            Some(s) => Some(Self::place(s, at)),
            None if start => self.0.get(i).map(|s| Self::place(s, s.md)),
            None => self.0[..i].last().map(|s| Self::place(s, s.md + s.length)),
        }
    }

    /// The byte of the Markdown at a place; between runs it moves into the run on its side.
    fn md(&self, at: Pos, start: bool) -> Option<usize> {
        let ends = |s: &Segment| (s.block, s.offset + s.length);
        // The first run that has not ended before `at`.
        let i = self.0.partition_point(|s| ends(s) < (at.block, at.offset));
        let inside = self
            .0
            .get(i)
            .filter(|s| (s.block, s.offset) <= (at.block, at.offset));
        match inside {
            Some(s) => Some(s.md + at.offset - s.offset),
            None if start => self.0.get(i).map(|s| s.md),
            None => self.0[..i].last().map(|s| s.md + s.length),
        }
    }

    /// The byte of the Markdown at or next to a place.
    pub(crate) fn byte_at(&self, at: Pos) -> Option<usize> {
        self.md(at, false).or_else(|| self.md(at, true))
    }

    /// The place at or next to a byte of the Markdown.
    pub(crate) fn place_at(&self, md: usize) -> Option<Pos> {
        self.across(md, false).or_else(|| self.across(md, true))
    }

    /// Two places in the document as a stretch of the Markdown (doc-page.ts `toMd`).
    pub(crate) fn text(&self, from: Pos, to: Pos) -> Option<Range<usize>> {
        let (start, end) = (self.md(from, true)?, self.md(to, false)?);
        (start < end).then_some(start..end)
    }

    /// A stretch of the Markdown as places in the document.
    pub(crate) fn range(&self, md: &Range<usize>) -> Option<(Pos, Pos)> {
        let from = self.across(md.start, true)?;
        let to = self.across(md.end, false)?;
        (from < to).then_some((from, to))
    }
}

/// A task handed off from a comment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Task {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub state: String,
    pub created: String,
}

/// The tasks handed off from the comment `open`: a task sits in the comment that last named its
/// owner before it was made, or else in the comment last spoken in before it.
pub(crate) fn tasks_in<'a>(comments: &[Comment], tasks: &'a [Task], open: &str) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|task| {
            let home = comments
                .iter()
                .flat_map(|c| c.messages.iter().map(move |m| (c, m)))
                .filter(|(_, m)| m.at <= task.created)
                // Of equals, the last one wins.
                .max_by_key(|(_, m)| (m.mentioned.contains(&task.owner), &m.at));
            home.is_some_and(|(c, _)| c.id == open)
        })
        .collect()
}

#[cfg(test)]
#[path = "comments_tests.rs"]
mod tests;
