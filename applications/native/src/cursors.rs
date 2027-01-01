//! Where others have their cursor in the document being written, and telling them where mine is.
//! Nothing of it is kept: it goes over the live connection only.

use super::*;
use hyperidle_editor::{Block, Pos};
use serde_json::json;

/// Mine is sent at most this often, and again after this long without a move. Seconds.
const SEND_EVERY: f64 = 0.3;
const ALIVE: f64 = 10.;
/// One not heard from for this long is gone, and a name stands this long after a move.
const GONE: f64 = 25.;
const NAMED: f64 = 2.;

/// Where byte `at` of `from` is in `to`: it stays with the unchanged start or end, and else goes
/// to the nearest place in the changed stretch. Always between two letters.
pub(super) fn moved(from: &str, to: &str, at: usize) -> usize {
    let (a, b) = (from.as_bytes(), to.as_bytes());
    let at = from.floor_char_boundary(at.min(a.len()));
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let start = from.floor_char_boundary(start);
    let most = a.len().min(b.len()) - start;
    let pairs = a.iter().rev().zip(b.iter().rev()).take(most);
    let mut end = pairs.take_while(|(x, y)| x == y).count();
    while !from.is_char_boundary(a.len() - end) {
        end -= 1;
    }
    // The end first: a caret that text is put in at stands after it.
    if at >= a.len() - end {
        at + b.len() - a.len()
    } else if at <= start {
        at
    } else {
        to.floor_char_boundary(at.min(b.len() - end))
    }
}

struct Mate {
    user: String,
    /// In [`Cursors::body`]; none before its text is here.
    at: Option<usize>,
    /// A place in a newer version than ours.
    later: Option<(u64, usize)>,
    /// Their line before and after the cursor, as they last said it.
    line: (String, String),
    /// Heard from, and moved, since the clock was last looked at.
    heard: bool,
    stirred: bool,
    seen: f64,
    moved: f64,
}

impl Mate {
    fn put(&mut self, body: &str, at: usize) {
        let at = body.floor_char_boundary(at.min(body.len()));
        let (before, after) = body.split_at(at);
        let before = before.rsplit('\n').next().unwrap_or_default();
        let after = after.split('\n').next().unwrap_or_default();
        if self.at != Some(at) || self.line.0 != before || self.line.1 != after {
            self.line = (before.to_owned(), after.to_owned());
            self.stirred = true;
        }
        self.at = Some(at);
    }
}

/// One cursor to draw.
#[derive(PartialEq)]
pub(super) struct Drawn {
    pub(super) key: String,
    /// A byte of the body as the server has it.
    pub(super) at: usize,
    /// While their name shows.
    pub(super) name: Option<String>,
}

/// The others on the open page.
#[derive(Default)]
pub(super) struct Cursors {
    mates: Vec<Mate>,
    /// The text the places are in.
    version: u64,
    body: String,
}

impl Cursors {
    /// Takes the places along to the server's newer text.
    fn carry(&mut self, version: u64, body: &str) {
        if self.version == version {
            return;
        }
        for mate in &mut self.mates {
            mate.at = mate.at.map(|at| moved(&self.body, body, at));
            if let Some((_, at)) = mate.later.take_if(|(v, _)| *v <= version) {
                mate.put(body, at);
            }
        }
        (self.version, self.body) = (version, body.to_owned());
    }

    /// What `user` said of their cursor. True for one who was not known.
    fn hear(&mut self, version: u64, body: &str, user: &str, at: Option<(u64, usize)>) -> bool {
        self.carry(version, body);
        let Some((of, at)) = at else {
            self.mates.retain(|m| m.user != user);
            return false;
        };
        let known = self.mates.iter().position(|m| m.user == user);
        let i = known.unwrap_or_else(|| {
            self.mates.push(Mate {
                user: user.to_owned(),
                at: None,
                later: None,
                line: Default::default(),
                heard: false,
                stirred: false,
                seen: 0.,
                moved: 0.,
            });
            self.mates.len() - 1
        });
        let mate = &mut self.mates[i];
        mate.heard = true;
        if of > version {
            mate.later = Some((of, at));
        } else if of == version || mate.at.is_none() {
            // A place in an older text is not taken over one that was carried along.
            mate.later = None;
            mate.put(body, at);
        }
        known.is_none()
    }

    /// Those to draw at `now`, and when that next changes by itself.
    fn drawn<'a>(
        &mut self,
        now: f64,
        name: impl Fn(&str) -> Option<&'a str>,
    ) -> (Vec<Drawn>, Option<f64>) {
        for mate in &mut self.mates {
            if std::mem::take(&mut mate.heard) {
                mate.seen = now;
            }
            if std::mem::take(&mut mate.stirred) {
                mate.moved = now;
            }
        }
        self.mates.retain(|m| now < m.seen + GONE);
        let mut next: Option<f64> = None;
        let mut soon = |at: f64| next = Some(next.map_or(at, |next| next.min(at)));
        let drawn = self
            .mates
            .iter()
            .filter_map(|mate| {
                soon(mate.seen + GONE);
                let (at, name) = (mate.at?, name(&mate.user)?);
                let named = now < mate.moved + NAMED;
                if named {
                    soon(mate.moved + NAMED);
                }
                Some(Drawn {
                    key: format!("mate-{}", mate.user),
                    at,
                    name: named.then(|| name.to_owned()),
                })
            })
            .collect();
        (drawn, next)
    }
}

/// What the others were last told of my cursor.
pub(super) struct Told {
    document: String,
    /// The caret, the version and the caret's block then: while they are the same, so is the place.
    seen: Option<(Pos, u64, Rc<Block>)>,
    place: Option<(u64, usize)>,
    when: f64,
}

impl State {
    /// A cursor of someone else arrived.
    pub(crate) fn cursor_heard(&mut self, document: &str, user: &str, at: Option<(u64, usize)>) {
        let mine = self.status.as_ref().is_ok_and(|s| s.user == user);
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return;
        };
        let written = open.editor.as_ref().is_some_and(|e| !e.app());
        if mine || !written || open.id != document || doc.id != open.id {
            return;
        }
        // Whoever joins is told where mine is at once.
        if open.cursors.hear(doc.version, &doc.body, user, at)
            && let Some(told) = &mut p.told
        {
            (told.seen, told.place) = (None, None);
        }
    }

    /// The live connection was lost: theirs may have moved or gone, and mine is to be said again.
    pub(crate) fn cursors_lost(&mut self) {
        let p = &mut self.navigation.knowledge;
        p.told = None;
        if let Some(open) = &mut p.open {
            open.cursors = Default::default();
        }
    }

    /// Draws the others' cursors and tells mine. True where what is drawn changed.
    pub(crate) fn poll_cursors(&mut self, tx: &mut Tx) -> bool {
        let changed = self.show_cursors(tx);
        self.tell_cursor(tx);
        changed
    }

    fn show_cursors(&mut self, tx: &mut Tx) -> bool {
        let p = &mut self.navigation.knowledge;
        let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
            return false;
        };
        let (drawn, next) = if open.editor.as_ref().is_some_and(|e| !e.app()) {
            open.cursors.carry(doc.version, &doc.body);
            let users = open.users.data().and_then(Value::as_array);
            open.cursors.drawn(tx.clock(), |id| {
                let user = users?.iter().find(|u| string(u, "id") == Some(id))?;
                string(user, "name")
            })
        } else {
            open.cursors = Default::default();
            Default::default()
        };
        if let Some(next) = next {
            tx.wake_at(next);
        }
        let changed = open.margin.set_mates(&doc.body, drawn);
        if changed {
            self.place_comments(tx);
        }
        changed
    }

    /// Mine is told while the text of a Markdown document has the keyboard in a focused window.
    fn tell_cursor(&mut self, tx: &mut Tx) {
        let shown = self.navigation.destination == Destination::Knowledge;
        let p = &mut self.navigation.knowledge;
        let here = p.open.as_ref().zip(p.opened.as_ref()).and_then(|(o, d)| {
            let text = &o.editor.as_ref().filter(|e| !e.app())?.text;
            (shown && !p.away && d.id == o.id && text.focused()).then_some((o, d, text))
        });
        let Some((open, doc, text)) = here else {
            if let Some(told) = p.told.take() {
                let gone = json!({"type":"cursor","document":told.document});
                if let Some(live) = &self.live {
                    live.order(crate::live::Order::Send(gone.to_string()));
                }
            }
            return;
        };
        let now = tx.clock();
        let told = p.told.take().filter(|t| t.document == open.id);
        let mut told = told.unwrap_or_else(|| Told {
            document: open.id.clone(),
            seen: None,
            place: None,
            when: f64::MIN,
        });
        let caret = text.caret();
        let blocks = text.blocks();
        let block = &blocks[caret.block];
        let same = told.seen.as_ref().is_some_and(|(at, version, was)| {
            *at == caret && *version == doc.version && Rc::ptr_eq(was, block)
        });
        let alive = now >= told.when + ALIVE;
        let mut frame = None;
        if now < told.when + SEND_EVERY {
            if !same {
                tx.wake_at(told.when + SEND_EVERY);
            }
        } else if !same || alive {
            told.seen = Some((caret, doc.version, Rc::clone(block)));
            let spelled = text.markdown();
            let at = crate::comments::Segments::of(blocks, &spelled).byte_at(caret);
            let place = (doc.version, moved(&spelled, &doc.body, at.unwrap_or(0)));
            if alive || told.place != Some(place) {
                (told.place, told.when) = (Some(place), now);
                frame = Some(json!({"type":"cursor","document":told.document,
                    "version":place.0,"at":place.1}));
            }
        }
        if told.place.is_some() {
            tx.wake_at(told.when + ALIVE);
        }
        p.told = Some(told);
        if let Some(frame) = frame {
            // The server takes it only from one who follows the typing: that goes out first.
            self.show_live();
            if let Some(live) = &self.live {
                live.order(crate::live::Order::Send(frame.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_place_goes_along_with_the_text_around_it() {
        // `|` is the place.
        for (from, to, expected) in [
            ("one |two", "one two more", "one |two more"),
            ("one |two", "zero one two", "zero one |two"),
            ("one| two", "one two", "one| two"),
            // Typed at the caret: after it.
            ("one| two", "one, more two", "one, more| two"),
            ("|", "typed|", "typed|"),
            ("aa|", "aaa", "aaa|"),
            // Inside what changed.
            ("a bcd|ef g", "a X g", "a X| g"),
            ("a b|cdef g", "a XYZW g", "a X|YZW g"),
            ("a bcdef| g", "a X g", "a X| g"),
            // Never inside a letter.
            ("grü|n", "grün!", "grü|n!"),
            ("a ü|ü z", "a € z", "a |€ z"),
            ("né|e", "nèe", "nè|e"),
            ("🙂|x", "🙃x", "🙃|x"),
            ("ab|c", "", "|"),
        ] {
            let cut = |marked: &str| {
                let at = marked.find('|');
                (marked.replace('|', ""), at.unwrap_or(0))
            };
            let (from, at) = cut(from);
            let (text, _) = cut(to);
            let got = moved(&from, &text, at);
            let mut shown = text.clone();
            shown.insert(got, '|');
            let expected = if expected.contains('|') {
                expected.to_owned()
            } else {
                format!("{expected}|")
            };
            assert_eq!(shown, expected, "{from:?} at {at} -> {text:?}");
        }
    }
}
