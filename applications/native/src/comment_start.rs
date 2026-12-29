//! Think.tsx's start of a comment and the ends of its highlight: the button beside a block or
//! beside picked words, the box a new comment is written in, and the two grips of the open one.

use super::*;
use crate::design::controls::FieldBinding;
use crate::design::doc;
use crate::field::Writes;
use hyperidle_editor::Pos;
use rune::{Drag, Phase, PointerEvent, SelectionChange};
use std::borrow::Borrow;

/// The comment that is being written, and has no messages yet.
pub(super) const NEW: &str = "new";
/// Picked words, marked to be found and not drawn.
pub(super) const PICKED: &str = "picked";
const BUBBLE: &str = "comment-add";
pub(super) const GRIPS: [&str; 2] = ["comment-grip-start", "comment-grip-end"];
/// The text read, keyed `{READ}t{block}`.
pub(crate) const READ: &str = "document-read-";
/// What holds the text, in `margin::body`.
pub(super) const BODY_EL: &str = "document-comment-body";

/// The pointer is on a button or grip of the comments.
pub(super) fn on_control(tx: &Tx) -> bool {
    tx.is_hovered(BUBBLE) || GRIPS.iter().any(|grip| tx.is_hovered(grip))
}

/// The text being read or written.
enum Blocks<'a> {
    Read(&'a [doc::Block]),
    Written(&'a [Rc<doc::Block>]),
}

impl Blocks<'_> {
    fn len(&self, block: usize) -> Option<usize> {
        match self {
            Blocks::Read(b) => b.get(block).map(|b| b.len()),
            Blocks::Written(b) => b.get(block).map(|b| b.len()),
        }
    }

    fn pieces(&self) -> Vec<(usize, usize)> {
        match self {
            Blocks::Read(b) => doc::piece_ranges(b),
            Blocks::Written(b) => doc::piece_ranges(b),
        }
    }

    fn of<'a>(&self, block: usize) -> Option<&doc::Block> {
        match self {
            Blocks::Read(b) => b.get(block),
            Blocks::Written(b) => b.get(block).map(|b| b.borrow()),
        }
    }
}

/// The margin, the text its places are in and how its words are found.
fn text_of<R>(s: &mut State, then: impl FnOnce(&mut Margin, &Blocks, &Segments) -> R) -> Option<R> {
    let p = &mut s.navigation.knowledge;
    let (Some(open), Some(doc)) = (&mut p.open, &p.opened) else {
        return None;
    };
    let m = &mut open.margin;
    let blocks = match &open.editor {
        Some(editor) => {
            // With a reading revision the map is still the one of the text read.
            if m.segments.is_none() || m.spelled_rev.is_some() {
                m.segments = None;
                m.spelled = editor.text.markdown();
                m.spelled_rev = None;
            }
            Blocks::Written(editor.text.blocks())
        }
        None => {
            if m.spelled_rev != Some(doc.rev) {
                m.spell_read(&doc.body, doc.rev);
            }
            Blocks::Read(&doc.blocks)
        }
    };
    let segments = m.segments.take().unwrap_or_else(|| match &blocks {
        Blocks::Read(b) => Segments::of(b, &m.spelled),
        Blocks::Written(b) => Segments::of(b, &m.spelled),
    });
    let result = then(m, &blocks, &segments);
    m.segments = Some(segments);
    Some(result)
}

/// A selection can cover just a paragraph break. Its start still has a line.
fn selection_start(block: &Block, from: Pos) -> Place {
    let at = doc::shown_offset(block, from.offset);
    Place {
        range: None,
        words: vec![(from.block, at..at)],
    }
}

impl Margin {
    /// Finds the words of the stretches that are not a comment's own.
    pub(super) fn find_front<B: Borrow<Block>>(&mut self, blocks: &[B], segments: &Segments) {
        let spelled = &self.spelled;
        let words = |range: &Range<usize>| {
            segments
                .range(range)
                .map_or_else(Vec::new, |(from, to)| words_between(blocks, from, to))
        };
        self.front_place = self.held.map_or_else(Place::default, |spot| {
            let range = comments::spot_bytes(spelled, spot);
            Place {
                words: words(&range),
                range: Some(range),
            }
        });
        if let Some(picked) = &mut self.picked {
            let range = comments::spot_bytes(spelled, picked.spot);
            picked.start.words.clear();
            if let Some((from, _)) = segments.range(&range) {
                picked.start = selection_start(blocks[from.block].borrow(), from);
            }
        }
    }

    /// Where the comment `i` stands: at the ends that were dragged while it is open.
    pub(super) fn region(&self, i: usize) -> Option<&Place> {
        let dragged = self.held.is_some() && self.front.as_ref() == Some(&self.comments[i].id);
        if dragged {
            Some(&self.front_place)
        } else {
            self.places.get(i)
        }
    }

    /// The comments highlighted or underlined, the one being written last.
    pub(super) fn drawn(&self) -> impl Iterator<Item = (&str, &Place)> {
        let new = (self.front.as_deref() == Some(NEW)).then_some((NEW, &self.front_place));
        self.shown()
            .filter_map(|i| Some((self.comments[i].id.as_str(), self.region(i)?)))
            .chain(new)
    }

    /// Opens `front`, or nothing: the box and the dragged ends go with what was open.
    pub(super) fn turn_to(&mut self, front: Option<String>) {
        self.front = front;
        self.held = None;
        self.hover = None;
        self.clear_box();
        self.drag = None;
        self.placed = None;
    }

    /// The pointer moved over the piece `n` of the text, `top` down the window.
    fn over_block(&mut self, n: usize, top: f32) -> bool {
        let next = Some((n, top - self.page_top));
        let changed = self.over != next;
        self.over = next;
        changed
    }

    /// Where the picked words' button and the block's stand, down the page.
    pub(super) fn add_button(&self) -> Option<El> {
        let button = if self.picked.is_some() {
            let line = self.lines.get(PICKED)?.first()?;
            let top = line[1] + look::ABOVE;
            look::add(BUBBLE, "Comment", Some("Comment"))
                .keeps_text_selection()
                .preserve_focus_on_press(true)
                .on_press(|s: &mut State, tx: &mut Tx| s.comment_on_picked(tx))
                .pin(None, Some(top), None, None)
        } else {
            let (n, top) = self.over?;
            look::add(BUBBLE, "Comment on this block", None)
                .help("Comment")
                .on_press(move |s: &mut State, tx: &mut Tx| s.comment_on_block(n, tx))
                .pin(None, Some(top), None, None)
        };
        // app.css `.cm-add`: just right of the text, which ends a card and a gap short of the
        // page's edge.
        let t = theme();
        Some(button.left_frac(1.).ml(t.sp_2 - t.sp_6 - look::WIDTH))
    }

    pub(super) fn grip_lines(&self) -> Option<(&[f32; 4], &[f32; 4])> {
        let id = self.front.as_deref()?;
        let lines = self.lines.get(id)?;
        self.drawn()
            .any(|(drawn, _)| drawn == id)
            .then_some((lines.first()?, lines.last()?))
    }

    /// The two ends of the open comment's highlight, level with the letters.
    pub(super) fn grips(&self) -> Vec<El> {
        let front = self.front.as_deref();
        let Some((first, last)) = self.grip_lines() else {
            return Vec::new();
        };
        // The piece each end's block is in.
        let words = front.and_then(|id| self.drawn().find(|d| d.0 == id));
        let words = words.map_or(&[][..], |(_, place)| &place.words);
        let piece = |word: Option<&Words>| {
            let block = word.map_or(0, |w| w.0);
            let piece = self.pieces.iter().find(|p| p.1 > block);
            doc::wash(piece.map_or(0, |p| p.0))
        };
        let washes = [piece(words.first()), piece(words.last())];
        [(0, first, first[0]), (1, last, last[0] + last[2])]
            .into_iter()
            .zip(washes)
            .map(|((end, line, x), wash)| {
                let [_, y, _, h] = *line;
                // `height: 1.35em; vertical-align: text-bottom`; `h` is the line's own.
                let height = 1.35 * h / LINE_PER_EM;
                let bottom = y + h - 1.;
                // The knob extends past the line. Only its six pixels take a drag there.
                let draggable = |el: El| {
                    el.cursor(rune::Cursor::ResizeEw)
                        .keeps_text_selection()
                        .preserve_focus_on_press(true)
                        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
                            s.drag_grip(end as u8, drag, tx)
                        })
                };
                look::grip(GRIPS[end], end == 1, height, wash, draggable)
                    .pin(Some(x - look::GRIP / 2.), Some(bottom - height), None, None)
                    .paint_order(1)
            })
            .collect()
    }
}

/// app.css `.doc-text` `var(--t-lead)`: how tall a line is for a letter's size.
const LINE_PER_EM: f32 = 1.6;

/// The box a new comment is written in (Think.tsx, the `Field` of `NEW`).
pub(super) fn new_box(state: &State, m: &Margin) -> El {
    let note = look::note("Drag the ends of the highlight to change what this covers.");
    let input = controls::growing(
        &m.say,
        NEW_BOX,
        "Comment, or @mention someone",
        false,
        |field| bind(field),
    );
    let picker = mention_picker(state, m);
    let cancel = controls::btn(Kind::Plain, Size::Small, "comment-cancel", "Cancel").on_press(
        |s: &mut State, tx: &mut Tx| {
            if let Some(m) = margin(s) {
                m.turn_to(None);
            }
            measure(s, tx);
        },
    );
    let post = send_button(m, "Comment");
    let acts = look::field_acts([cancel, post]);
    let under = [
        picker,
        change::draft(m),
        change::offer(m, true, false),
        Some(note),
        Some(acts),
    ];
    look::field(keys(input, true), under)
}

/// The box a reply is written in: one line until it is used.
pub(super) fn reply_box(state: &State, m: &Margin) -> El {
    let used = m.say.focused || !m.say.text.is_empty() || m.to.is_some();
    let input = controls::growing(&m.say, REPLY, "Reply…", !used, |field| bind(field));
    let picker = mention_picker(state, m);
    let acts = used.then(|| look::field_acts([send_button(m, "Reply")]));
    let under = [picker, change::draft(m), change::offer(m, used, true), acts];
    look::field(keys(input, false), under)
}

/// Not `comment-new`: that is the new comment's card.
const NEW_BOX: &str = "comment-draft";

fn bind(field: El) -> El {
    crate::knowledge::beside_text(field)
        .bind_field(|s: &mut State| margin(s).map(|m| &mut m.say))
        .on_input_change(|s: &mut State, _: &mut Tx| {
            if let Some(m) = margin(s) {
                m.choice = 0;
            }
        })
}

fn send_button(m: &Margin, label: &str) -> El {
    let words = !m.say.text.trim_matches(content::js_space).is_empty();
    let ready = (words || m.replacement().is_some()) && !m.busy();
    let send = controls::btn(Kind::Accent, Size::Small, "comment-send", label)
        .keeps_text_selection()
        .on_press(State::post_comment);
    send.off(!ready)
}

/// Who the `@` being typed in the box offers, when one is.
fn offered(people: Vec<Mentionable>, say: &TextEdit) -> Option<(usize, Vec<Mentionable>)> {
    if !say.focused {
        return None;
    }
    let caret = say.range().0;
    let (at, query) = mention::typed_mention(&say.text, caret)?;
    let mut people = people;
    people.retain(|m| !m.program);
    let options = mention::matching(people, query);
    (!options.is_empty()).then_some((at, options))
}

/// Writes `@name ` where it was being typed; the caret goes to the end, as a text area's does
/// when its words are set.
fn take(m: &mut Margin, at: usize, name: &str) {
    let caret = m.say.range().0.max(at);
    let text = format!("{}@{name} {}", &m.say.text[..at], &m.say.text[caret..]);
    m.say.replace_text(text);
    let end = m.say.text.len();
    m.say.set_caret(end);
}

fn mention_picker(state: &State, m: &Margin) -> Option<El> {
    let (at, options) = offered(state.people(), &m.say)?;
    let chosen = m.choice.min(options.len() - 1);
    let rows = options.into_iter().enumerate().map(|(i, who)| {
        let name = who.name.clone();
        surfaces::picker_row(
            format!("comment-mention-{}", who.id),
            i == chosen,
            marks::avatar(who.face, &who.initials, marks::AvatarSize::Message),
            &who.name,
            &who.what,
            who.load,
        )
        // Leaving the box closes the picker, so Tab must not come to its rows (the old
        // browser goes on past them).
        .tab_index(-1)
        .on_press(move |s: &mut State, _: &mut Tx| {
            if let Some(m) = margin(s) {
                take(m, at, &name);
            }
        })
    });
    Some(surfaces::picker("Mention", rows, None, true))
}

/// The keys of the box: the picker's first, then `⌘↵` sends and, in a new comment, Escape
/// gives it up.
fn keys(field: El, new: bool) -> El {
    field.on_key_preview(move |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| {
        let people = s.people();
        if let Some(m) = margin(s)
            && let Some((at, options)) = offered(people, &m.say)
            && let Some(asked) = surfaces::picker_key(&event.key, m.choice, options.len(), false)
        {
            match asked {
                surfaces::PickerKey::Choose(next) => {
                    m.choice = next;
                    return true;
                }
                surfaces::PickerKey::Pick(i) => {
                    take(m, at, &options[i].name);
                    return true;
                }
                surfaces::PickerKey::Close => {}
            }
        }
        match event.key {
            rune::Key::Enter if event.mods.cmd || event.mods.ctrl => s.post_comment(),
            rune::Key::Escape if new => {
                if let Some(m) = margin(s) {
                    m.turn_to(None);
                }
                measure(s, tx);
            }
            // A textarea ignores Escape: the words and the keyboard stay.
            rune::Key::Escape => {}
            _ => return false,
        }
        true
    })
}

impl State {
    /// Think.tsx `compose`: a new comment covers `text`; what was picked is let go.
    fn compose(&mut self, spot: (usize, usize), tx: &mut Tx) {
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        if open.margin.front.as_deref() != Some(NEW) {
            open.margin.turn_to(Some(NEW.to_owned()));
        }
        open.margin.held = Some(spot);
        open.margin.picked = None;
        // ProseMirror restores the editor selection when the picked-words button
        // preserves focus. Typing still replaces those words until the box is focused.
        tx.clear_text_selection();
        self.place_comments(tx);
    }

    fn comment_on_picked(&mut self, tx: &mut Tx) {
        if let Some(picked) = margin(self).and_then(|m| m.picked.take()) {
            self.compose(picked.spot, tx);
        }
    }

    /// Think.tsx `blockRange`: the whole of the piece `n`; nothing for one with no words.
    fn comment_on_block(&mut self, n: usize, tx: &mut Tx) {
        let range = text_of(self, |m, blocks, segments| {
            let &(from, to) = blocks.pieces().get(n)?;
            let last = to.checked_sub(1)?;
            segments
                .text(Pos::new(from, 0), Pos::new(last, blocks.len(last)?))
                .map(|range| comments::spot_units(&m.spelled, &range))
        });
        if let Some(Some(range)) = range {
            self.compose(range, tx);
        }
    }

    /// Keeps the words picked for their button: `None` when the selection holds none.
    pub(crate) fn pick(&mut self, places: Option<(Pos, Pos)>, tx: &mut Tx) {
        let Some((from, to)) = places else {
            if let Some(m) = margin(self) {
                m.picked = None;
                m.lines.remove(PICKED);
            }
            return;
        };
        // Text edits refresh the map. Extending a selection only changes the picked words.
        let changed = text_of(self, |m, blocks, segments| {
            let spot = segments
                .text(from, to)
                .map(|r| comments::spot_units(&m.spelled, &r));
            if m.picked.as_ref().map(|p| p.spot) == spot {
                return false;
            }
            m.picked = spot.zip(blocks.of(from.block)).map(|(spot, block)| Picked {
                spot,
                start: selection_start(block, from),
            });
            m.lines.remove(PICKED);
            true
        });
        if changed == Some(true) {
            measure(self, tx);
        }
    }

    /// Think.tsx `pickWords` for the text read: what was let go of over the text.
    pub(super) fn selection_picked(&mut self, change: &SelectionChange, tx: &mut Tx) {
        if change.dragging() || !(tx.is_hovered(BODY_EL) || tx.is_hovered("comment-column")) {
            return;
        }
        let reading = self
            .navigation
            .knowledge
            .open
            .as_ref()
            .is_some_and(|o| o.editor.is_none());
        if !reading {
            return;
        }
        let selected = change.selection().and_then(|selection| {
            let doc = self.navigation.knowledge.opened.as_ref()?;
            let texts = selection.texts().iter().filter(|t| t.is_selected());
            let place = |key: Option<&str>, byte: usize| {
                let block: usize = key?.strip_prefix(READ)?.strip_prefix('t')?.parse().ok()?;
                let drawn = doc.blocks.get(block)?;
                Some(Pos::new(block, doc::block_offset(drawn, byte)))
            };
            let mut ends: Vec<(Pos, Pos)> = Vec::new();
            let mut all = texts.map(|t| {
                (
                    place(t.key(), t.range().start),
                    place(t.key(), t.range().end),
                )
            });
            // Where the press began must be in the text.
            let first = all.next()?;
            let mut last = first;
            for end in all {
                last = end;
                if let (Some(a), Some(b)) = end {
                    ends.push((a, b));
                }
            }
            let anchor = if selection.backward() { last } else { first };
            anchor.0?;
            if let (Some(a), Some(b)) = first {
                ends.push((a, b));
            }
            let from = ends.iter().map(|e| e.0).min()?;
            let to = ends.iter().map(|e| e.1).max()?;
            Some((from, to))
        });
        // Tab clears Rune's text highlight. Think.tsx only samples the selection on a
        // release in the text, so the button keeps the range while focus walks the cards.
        if selected.is_some() || !tx.focus_visible() {
            self.pick(selected, tx);
        }
    }

    /// Think.tsx's drag effect: the end follows the character under the pointer, never past
    /// the other end.
    fn drag_grip(&mut self, end: u8, drag: &mut Drag, tx: &mut Tx) {
        let writing = self
            .navigation
            .knowledge
            .open
            .as_ref()
            .is_some_and(|o| o.editor.is_some());
        let Some(m) = margin(self) else {
            return;
        };
        match drag.phase {
            Phase::Down => {
                m.drag = Some(end);
                measure(self, tx);
                // The text read keeps no pointer of its own; the text written does.
                if !writing {
                    tx.set_cursor(Some(rune::Cursor::ResizeEw));
                }
            }
            Phase::Up => {
                m.drag = None;
                measure(self, tx);
                tx.set_cursor(None);
            }
            _ => {
                let [x, y] = drag.window_point();
                tx.read_layout(BODY_EL, move |_: &mut State, body, tx| {
                    let inside = body.is_some_and(|[bx, by, w, h]| {
                        x >= bx && x < bx + w && y >= by && y < by + h
                    });
                    if inside {
                        tx.text_at_in(BODY_EL, x, y, true, move |s: &mut State, hit, tx| {
                            let found = hit.and_then(|hit| {
                                let key = hit.key()?.rsplit('/').next()?;
                                let (_, block) = key.rsplit_once("-t")?;
                                Some((block.parse().ok()?, hit.offset()))
                            });
                            if let Some((block, offset)) = found {
                                s.end_at(end, block, offset, tx);
                            }
                        });
                    }
                });
            }
        }
    }

    /// Moves an end to the character at `drawn` of the drawn text of `block`.
    fn end_at(&mut self, end: u8, block: usize, drawn: usize, tx: &mut Tx) {
        let moved = text_of(self, |m, blocks, segments| {
            let of = blocks.of(block)?;
            let offset = doc::block_offset(of, drawn);
            let next = of.text().get(offset..)?.chars().next()?.len_utf8();
            let under = segments.text(Pos::new(block, offset), Pos::new(block, offset + next))?;
            let spot = m.held.or_else(|| {
                let front = m.front.as_ref()?;
                let i = m.comments.iter().position(|c| &c.id == front)?;
                let range = m.places.get(i)?.range.as_ref()?;
                Some(comments::spot_units(&m.spelled, range))
            })?;
            let at = comments::utf16(&m.spelled[..under.start]);
            let next = if end == 0 {
                (at.min(spot.1.saturating_sub(1)), spot.1)
            } else {
                (spot.0, at.max(spot.0 + 1))
            };
            if next == spot {
                return None;
            }
            m.held = Some(next);
            match blocks {
                Blocks::Read(b) => m.find_front(b, segments),
                Blocks::Written(b) => m.find_front(b, segments),
            }
            Some(())
        });
        if moved == Some(Some(())) {
            measure(self, tx);
        }
    }

    /// The pointer over a piece of the text; [`field::Writes::block`] hangs it on each.
    pub(crate) fn pointed_at_block(&mut self, n: usize, at: PointerEvent, tx: &mut Tx) {
        if margin(self).is_some_and(|m| m.over_block(n, at.window_y - at.y)) {
            measure(self, tx);
        } else {
            tx.live_only();
        }
    }
}
