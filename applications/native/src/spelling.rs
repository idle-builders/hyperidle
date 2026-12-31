//! Which words of a text being written are misspelled, as Chromium marks them in the old editor:
//! asked of the Mac's checker without waiting, one answer for each text, kept until it changes.
//! Nothing shows before the text first had the focus, and the block being typed in keeps only
//! its untouched marks until a space, or a second without a key.

use crate::design::doc::misspelled;
use hyperidle_editor::Block;
use rune::{El, TextEdit, TextStyle, Tx};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Byte ranges of a text's misspelled words.
pub(crate) type Marks = Rc<[Range<usize>]>;
/// Where a check puts what it found: from any thread, late, or never.
pub(crate) type Answer = Box<dyn FnOnce(Vec<Range<usize>>) + Send>;
pub(crate) type Check = fn(&str, Answer);

/// Seconds since the app first asked.
pub(crate) fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// How long after a key the word it typed stays as it is, in seconds.
const SETTLE: f64 = 1.;
type Inbox = Arc<Mutex<Vec<(Arc<str>, Vec<Range<usize>>)>>>;
struct Held {
    block: usize,
    text: Arc<str>,
    marks: Option<Marks>,
}

struct Entry {
    marks: Option<Marks>,
    asked: bool,
}

pub(crate) struct Spelling {
    check: Check,
    on: bool,
    answers: HashMap<Arc<str>, Entry>,
    inbox: Inbox,
    // Enter can leave several lines waiting for the same pause in typing.
    held: Vec<Held>,
    since: Option<f64>,
    version: u64,
}

impl Default for Spelling {
    fn default() -> Self {
        #[cfg(test)]
        return Self::new(tests::CHECK.get());
        #[cfg(not(test))]
        Self::new(mac)
    }
}

impl Spelling {
    pub(crate) fn new(check: Check) -> Self {
        Spelling {
            check,
            on: false,
            answers: HashMap::new(),
            inbox: Inbox::default(),
            held: Vec::new(),
            since: None,
            version: 0,
        }
    }

    /// Another text: it is not checked before it has the focus.
    pub(crate) fn reset(&mut self) {
        *self = Spelling::new(self.check);
    }

    pub(crate) fn focused(&mut self, now: f64) {
        self.since = (!self.held.is_empty()).then_some(now);
        self.version += u64::from(!self.on);
        self.on = true;
    }

    pub(crate) fn blurred(&mut self) {
        self.since = None;
    }

    fn release(&mut self) {
        self.since = None;
        for held in self.held.drain(..) {
            self.version += 1;
            if held.marks.is_some() {
                self.answers.entry(held.text).or_insert(Entry {
                    marks: held.marks,
                    asked: false,
                });
            }
        }
    }

    pub(crate) fn take(&mut self, now: f64) -> u64 {
        if self.since.is_some_and(|since| now - since >= SETTLE) {
            self.release();
        }
        let done = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        for (text, found) in done {
            if let Some(entry) = self.answers.get_mut(&text) {
                if entry.marks.as_deref().unwrap_or_default() != found {
                    entry.marks = (!found.is_empty()).then(|| found.into());
                    self.version += 1;
                }
            }
        }
        self.version
    }

    pub(crate) fn arrived(&self) -> bool {
        !self
            .inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    pub(crate) fn block(&mut self, i: usize, text: &str) -> Option<Marks> {
        if !self.on || text.is_empty() {
            return None;
        }
        if let Some(held) = self
            .held
            .iter()
            .rev()
            .find(|h| h.block == i && &*h.text == text)
        {
            return held.marks.clone();
        }
        let marks = match self.answers.get(text) {
            Some(entry) if entry.asked => return entry.marks.clone(),
            Some(entry) => entry.marks.clone(),
            None if text.trim().is_empty() => return None,
            None => None,
        };
        let key: Arc<str> = text.into();
        self.answers.insert(
            key.clone(),
            Entry {
                marks: marks.clone(),
                asked: true,
            },
        );
        let inbox = self.inbox.clone();
        (self.check)(
            text,
            Box::new(move |found| {
                inbox
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((key, found));
            }),
        );
        marks
    }

    /// Retire old revisions, never a pending answer for a block still in the document.
    pub(crate) fn prune(&mut self, blocks: &[Rc<Block>]) {
        if self.answers.len() > blocks.len() + 4096 {
            let live: std::collections::HashSet<_> = blocks.iter().map(|b| b.text()).collect();
            self.answers.retain(|text, _| live.contains(&**text));
        }
    }

    /// For one text: forgets old revisions now and then.
    fn keep(&mut self, text: &str) {
        if self.answers.len() > 64 {
            self.answers.retain(|held, _| &**held == text);
        }
    }

    pub(crate) fn changed(
        &mut self,
        first: usize,
        old: &[String],
        new: &[String],
        typed: Option<usize>,
        now: f64,
    ) {
        if !self.on {
            return;
        }
        let newline = old.is_empty() && new.len() == 1 && new[0].is_empty();
        let mut next = None;
        // A split or join can only preserve words at the two edges of the edit.
        for (j, text) in new.iter().enumerate() {
            if j != 0 && j + 1 != new.len() && typed != Some(first + j) {
                continue;
            }
            let mut kept = Vec::new();
            for (i, source) in old.iter().enumerate() {
                if !(i == 0 && j == 0 || i + 1 == old.len() && j + 1 == new.len()) {
                    continue;
                }
                let marks = match self
                    .held
                    .iter()
                    .find(|h| h.block == first + i && &*h.text == source)
                {
                    Some(h) => h.marks.as_ref(),
                    None => self
                        .answers
                        .get(source.as_str())
                        .and_then(|entry| entry.marks.as_ref()),
                };
                if let Some(marks) = marks {
                    kept.extend(carry(source, marks, text));
                }
            }
            kept.sort_by_key(|r| r.start);
            kept.dedup();
            let marks: Option<Marks> = (!kept.is_empty()).then(|| kept.into());
            if typed == Some(first + j) {
                next = Some(Held {
                    block: first + j,
                    text: text.as_str().into(),
                    marks,
                });
            } else if marks.is_some() && !self.answers.contains_key(text.as_str()) {
                self.answers.insert(
                    text.as_str().into(),
                    Entry {
                        marks,
                        asked: false,
                    },
                );
            }
        }
        self.held.retain(|h| h.block < first);
        if let Some(held) = next {
            self.held.push(held);
            self.since = Some(now);
        } else if !newline {
            self.release();
        }
    }
}

/// Those of `marks` of `old` that are words untouched at the start or end of `new`, where
/// they are there.
fn carry(old: &str, marks: &[Range<usize>], new: &str) -> Vec<Range<usize>> {
    if marks.is_empty() {
        return Vec::new();
    }
    let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
        a.take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum()
    };
    let head = same(&mut old.chars().zip(new.chars()));
    let tail = same(&mut old.chars().rev().zip(new.chars().rev()));
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut kept = Vec::new();
    for mark in marks {
        if mark.end <= head && !letter(new[mark.end..].chars().next()) {
            kept.push(mark.clone());
        }
        if mark.start + tail >= old.len() {
            let start = new.len() - (old.len() - mark.start);
            if !letter(new[..start].chars().next_back()) {
                kept.push(start..start + mark.len());
            }
        }
    }
    kept
}

/// A text field that is not a document: every `<input>` and `<textarea>` of the old app.
struct Plain {
    visible: bool,
    text: String,
    focused: bool,
    /// The hold the poll has asked to be woken for.
    woken: Option<f64>,
    spelling: Spelling,
}

thread_local! {
    static PLAIN: RefCell<HashMap<u64, Plain>> = RefCell::default();
}

/// Keep only fields drawn in the preceding view.
pub(crate) fn begin_frame() {
    PLAIN.with_borrow_mut(|fields| fields.retain(|_, f| std::mem::take(&mut f.visible)));
}

/// Marks what `edit` holds, as Chromium does in the old field `field` stands for: found once the
/// field has the focus, and a field of one line shows them only while it has it.
pub(crate) fn marked(field: El, edit: &TextEdit, style: TextStyle, one_line: bool) -> El {
    let marks = PLAIN.with_borrow_mut(|fields| {
        let field = if edit.focused {
            fields
                .entry(edit.model_id())
                .or_insert_with(|| Plain::new(edit, Spelling::default()))
        } else {
            fields.get_mut(&edit.model_id())?
        };
        field.visible = true;
        field.draw(edit, one_line, now())
    });
    match marks {
        Some(marks) => {
            field.text_decorations(marks.iter().map(|r| misspelled(r.clone(), style, false)))
        }
        None => field,
    }
}

/// For the app's poll: true when a field's marks changed. A word just typed is looked at when
/// its time is up.
pub(crate) fn tick(tx: &mut Tx) -> bool {
    PLAIN.with_borrow_mut(|fields| {
        let now = now();
        let mut changed = false;
        for field in fields.values_mut() {
            let spelling = &mut field.spelling;
            let before = spelling.version;
            changed |= spelling.take(now) != before;
            if let Some(since) = spelling.since
                && field.woken != Some(since)
            {
                field.woken = Some(since);
                tx.wake_after(Duration::from_secs_f64((since + SETTLE - now).max(0.)));
            }
        }
        changed
    })
}

impl Plain {
    fn new(edit: &TextEdit, spelling: Spelling) -> Self {
        Plain {
            visible: true,
            text: edit.text.clone(),
            focused: false,
            woken: None,
            spelling,
        }
    }

    fn draw(&mut self, edit: &TextEdit, one_line: bool, now: f64) -> Option<Marks> {
        let waiting = self.spelling.since.is_some();
        if edit.focused != self.focused {
            self.focused = edit.focused;
            if edit.focused {
                self.spelling.focused(now);
            } else {
                self.spelling.blurred();
            }
        }
        if self.text != edit.text {
            if edit.focused {
                // A space ends the word at once.
                let typed = edit.text[..edit.focus.min(edit.text.len())]
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace());
                let old = std::slice::from_ref(&self.text);
                let new = std::slice::from_ref(&edit.text);
                self.spelling.changed(0, old, new, typed.then_some(0), now);
            } else {
                // Put in by the app: not looked at before the field has the focus again.
                self.spelling.reset();
            }
            self.text.clone_from(&edit.text);
        }
        // Typing or returning to an unfinished word starts the timer.
        if !waiting && self.spelling.since.is_some() {
            crate::local::wake();
        }
        self.spelling.take(now);
        self.spelling.keep(&self.text);
        if one_line && !edit.focused {
            return None;
        }
        self.spelling.block(0, &edit.text)
    }
}

#[cfg(any(test, not(target_os = "macos")))]
fn never(_: &str, _: Answer) {}

#[cfg(not(target_os = "macos"))]
use never as mac;

/// The Mac's checker, which answers on a queue of its own and wakes the window.
#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
fn mac(text: &str, answer: Answer) {
    let own = text.to_owned();
    hyperidle_spell::check(text, move |found| {
        answer(bytes(&own, found.into_iter()));
        crate::local::wake();
    });
}

/// AppKit counts in UTF-16: `places` (start, length) in the bytes of `text`. What does not fall
/// on letters of `text` is left out.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bytes(text: &str, places: impl Iterator<Item = (usize, usize)>) -> Vec<Range<usize>> {
    let mut places = places.peekable();
    // Without a place, or where a unit is a byte, there is nothing to count.
    if places.peek().is_none() {
        return Vec::new();
    }
    if text.is_ascii() {
        return places
            .filter_map(|(start, length)| {
                let end = start.checked_add(length)?;
                (length > 0 && end <= text.len()).then_some(start..end)
            })
            .collect();
    }
    let mut at = Vec::with_capacity(text.len() + 1);
    for (i, c) in text.char_indices() {
        // The second half of a pair is inside its letter.
        at.push(Some(i));
        at.extend(std::iter::repeat_n(None, c.len_utf16() - 1));
    }
    at.push(Some(text.len()));
    places
        .filter_map(|(start, length)| {
            let end = start.checked_add(length)?;
            let range = (*at.get(start)?)?..(*at.get(end)?)?;
            (!range.is_empty()).then_some(range)
        })
        .collect()
}

#[cfg(test)]
#[path = "spelling_tests.rs"]
mod tests;
