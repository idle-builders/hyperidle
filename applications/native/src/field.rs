//! The text of a document while it is written, in place, as the old editor writes it (TipTap in
//! DocEditor.tsx): the model is `hyperidle_editor`, the drawing is `design::doc`, and the caret,
//! keys, pointer and input methods are here. A page owns a [`Field`] and shows it with [`view`].

pub(crate) mod assist;
pub(crate) mod menu;

use crate::State;
use crate::composer::mention::Mentionable;
use crate::design::{doc, page, theme};
use crate::spelling::{Spelling, now};
use hyperidle_editor::{
    Active, CellPlace, Chord, Clip, Editor, Format, Frame, Hold, Kind, Pos, Toward,
};
use rune::a11y::Action;
use rune::clipboard::ClipboardContent;
use rune::{
    A11yTextAction, Align, Color, Cursor, Drag, El, HighlightLayoutBatch, Ime, Key, KeyEvent, Mods,
    Phase, Side, TextEdit, Tx, col, el,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// The key of the field's element, the one that takes focus.
pub(crate) const KEY: &str = "document-text";
/// Its texts are keyed `{PREFIX}t{block}`.
const PREFIX: &str = "document-text-";
/// The blink of the caret, as Chrome's on the Mac.
const BLINK: Duration = Duration::from_millis(500);
/// The blink of the caret between two pieces (prosemirror-gapcursor's).
const GAP_BLINK: Duration = Duration::from_millis(550);
const ROWS: &str = "document-body-written";
/// How often and how far a drag held past the page scrolls it.
const DRAG_TICK: Duration = Duration::from_millis(16);
const DRAG_STEP: f32 = 15.;
/// How far from the edge the caret is kept when typing scrolls (ProseMirror `scrollMargin`).
const MARGIN: f32 = 5.;

/// The text of a document being written.
pub(crate) struct Field {
    editor: Editor,
    pastes: VecDeque<Rc<RefCell<Paste>>>,
    /// What an input method is composing, shown at the caret but not yet in the text.
    preedit: String,
    /// Where the input method's own cursor is in `preedit`.
    preedit_at: usize,
    /// Where the caret was last drawn, in the window: the candidate window goes there.
    caret: [f32; 4],
    /// How far down the page's content it was then, which scrolling does not change.
    line: Option<f32>,
    /// The horizontal place a run of Up and Down keeps.
    goal: Option<f32>,
    /// Where the pointer of a held drag is.
    drag: Option<[f32; 2]>,
    /// What the press that began a drag took: a place, a word or a paragraph.
    from: Option<(Pos, Pos)>,
    /// The block the last press of a text landed on: a drag picks cells only from one.
    pressed_on: Option<usize>,
    /// The picked rule a press took hold of, to drag to another place.
    moving: Option<Moving>,
    /// The last press: when, where, and how many in a row.
    pressed: (f64, [f32; 2], u32),
    focused: bool,
    /// Another field has had the keyboard since the text did.
    away: bool,
    /// A screen reader is at work.
    reader: doc::Reader,
    /// Where it was told the letters are.
    drawn: assist::Drawn,
    /// The next layout must report fresh letter positions.
    measure: bool,
    /// When the caret last began to show.
    blink: f64,
    /// The block menu and the mention picker.
    pub(crate) menu_choice: menu::Choice,
    menu: menu::State,
    pub(crate) spelling: Rc<RefCell<Spelling>>,
}

impl Default for Field {
    fn default() -> Self {
        Field {
            editor: Editor::load(""),
            pastes: VecDeque::new(),
            preedit: String::new(),
            preedit_at: 0,
            caret: [0.; 4],
            line: None,
            goal: None,
            drag: None,
            from: None,
            pressed_on: None,
            moving: None,
            pressed: (-1., [0.; 2], 0),
            focused: false,
            away: false,
            reader: doc::Reader::Off,
            drawn: Default::default(),
            measure: false,
            blink: 0.,
            menu_choice: Default::default(),
            menu: Default::default(),
            spelling: Default::default(),
        }
    }
}

impl Field {
    fn end_drag(&mut self) {
        self.moving = None;
        self.drag = None;
        self.from = None;
        self.pressed_on = None;
    }

    /// Takes `markdown` as the text, with the caret at its start.
    pub(crate) fn set_text(&mut self, markdown: &str) {
        self.pastes.clear();
        self.editor.open(markdown);
        self.end_drag();
        self.drawn = Default::default();
        self.measure = true;
        self.spelling.borrow_mut().reset();
        self.preedit.clear();
        self.goal = None;
    }

    /// Shift+Tab from the first control below or beside the text.
    pub(crate) fn last_box(&self, tx: &mut Tx) -> bool {
        let Some((n, (_, row))) = doc::boxes(self.blocks()).enumerate().last() else {
            return false;
        };
        to_box(row, n, true, tx);
        true
    }

    /// Another field took the keyboard: Tab back starts the text over, as a browser puts the
    /// caret at the start of text whose selection a field took away.
    pub(crate) fn left_for_a_field(&mut self) {
        self.away = true;
    }

    /// ⌘Z pressed while the text has no focus: see [`Editor::typed`].
    pub(crate) fn undo_unfocused(&mut self) -> bool {
        let undo = !self.focused && self.editor.typed();
        if undo {
            self.editor.undo();
        }
        undo
    }

    /// Takes `markdown` as the text while it is written, as one step that can be undone.
    pub(crate) fn replace(&mut self, markdown: &str) {
        self.editor.replace_all(markdown);
        self.end_drag();
        self.drawn = Default::default();
        self.measure = true;
        self.preedit.clear();
        self.goal = None;
    }

    /// The text has the keyboard.
    pub(crate) fn focused(&self) -> bool {
        self.focused
    }

    pub(crate) fn caret(&self) -> Pos {
        self.editor.selection().head
    }

    /// An input method composes or the pointer holds something: the text is not changed under it.
    pub(crate) fn held_up(&self) -> bool {
        !self.preedit.is_empty() || self.drag.is_some() || self.moving.is_some()
    }

    /// True when the spell checker answered something not yet drawn.
    pub(crate) fn spelled(&self) -> bool {
        self.spelling.borrow().arrived()
    }

    /// The text as the old editor saves it. Written anew at every call: ask when it is needed.
    pub(crate) fn markdown(&self) -> String {
        self.editor.save()
    }

    pub(crate) fn blocks(&self) -> &[Rc<hyperidle_editor::Block>] {
        self.editor.blocks()
    }

    /// The format bar button that shows pressed.
    pub(crate) fn active(&self) -> Option<Active> {
        self.editor.active()
    }

    /// Puts the caret at the start of the text and focuses the field.
    pub(crate) fn focus(&mut self, tx: &mut Tx) {
        let start = self.first_place();
        self.editor.select(start, start);
        tx.focus(KEY, false);
    }

    /// Returns whether the document changed and passes just the edit to the checker.
    fn changed(&self, before: &[Rc<hyperidle_editor::Block>]) -> bool {
        let after = self.editor.blocks();
        let alike = |(a, b): &(&Rc<_>, &Rc<_>)| Rc::ptr_eq(a, b) || a == b;
        let head = before.iter().zip(after).take_while(alike).count();
        if head == before.len() && head == after.len() {
            return false;
        }
        let tail = before[head..]
            .iter()
            .rev()
            .zip(after[head..].iter().rev())
            .take_while(alike)
            .count();
        let texts = |blocks: &[Rc<hyperidle_editor::Block>]| -> Vec<String> {
            let changed = &blocks[head..blocks.len() - tail];
            changed.iter().map(|b| b.text()).collect()
        };
        // A space ends the word at once, as in Chromium.
        let caret = self.editor.selection().head;
        let typed = self.text(caret.block);
        let held = typed[..caret.offset]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace());
        let mut spelling = self.spelling.borrow_mut();
        spelling.prune(after);
        spelling.changed(
            head,
            &texts(before),
            &texts(after),
            held.then_some(caret.block),
            now(),
        );
        true
    }

    fn blink_time(&self) -> Duration {
        match self.editor.selection().hold {
            Hold::Gap { .. } => GAP_BLINK,
            _ => BLINK,
        }
    }

    /// Whether the selection is on a piece or beside one, not in words.
    fn held(&self) -> bool {
        self.editor.selection().hold != Hold::Text
    }

    /// A press just outside the rule or table that starts at block `i`. False when the words
    /// there are to have it.
    fn press_beside(&mut self, i: usize, below: bool) -> bool {
        let block = &self.editor.blocks()[i];
        let rule = block.kind == Kind::Rule;
        // A rule or table of the document itself, not one inside a quote or a list.
        let top = block
            .path
            .first()
            .is_none_or(|f| matches!(f, Frame::Table(_)));
        // Above the first piece is outside the document.
        if i == 0 && !below {
            return true;
        }
        if self.editor.press_beside(i, below) {
            return true;
        }
        // Where no caret can stand, what is past a rule has the press, and so does the first
        // cell of a table pressed from above.
        if rule && (below || top) {
            let blocks = self.editor.blocks();
            // Out of a quote or list the gap before a rule that follows has it.
            if !top && blocks.get(i + 1).is_some_and(|b| b.kind == Kind::Rule) {
                return self.editor.press_beside(i + 1, false);
            }
            if let Some(next) = (i + 1..blocks.len()).find(|&n| blocks[n].kind != Kind::Rule) {
                let at = Pos::new(next, 0);
                self.editor.select(at, at);
                return true;
            }
        }
        if !rule && top && !below {
            let at = Pos::new(i, 0);
            self.editor.select(at, at);
        }
        top || !rule
    }

    fn first_place(&self) -> Pos {
        let blocks = self.editor.blocks();
        Pos::new(
            blocks
                .iter()
                .position(|b| b.kind != Kind::Rule)
                .unwrap_or(0),
            0,
        )
    }

    fn last_place(&self) -> Pos {
        let blocks = self.editor.blocks();
        let last = blocks
            .iter()
            .rposition(|b| b.kind != Kind::Rule)
            .unwrap_or(0);
        Pos::new(last, self.len(last))
    }

    fn len(&self, block: usize) -> usize {
        self.editor.blocks()[block].len()
    }

    fn text(&self, block: usize) -> String {
        self.editor.blocks()[block].text()
    }

    /// The place at byte `shown` of the text drawn for `block`.
    fn place(&self, block: usize, shown: usize) -> Pos {
        Pos::new(
            block,
            doc::block_offset(&self.editor.blocks()[block], shown),
        )
    }

    /// Chrome on the Mac moves one end of a selection with ⌘⇧ and an arrow: the other stays,
    /// and so does which of the two is the anchor.
    fn reach(&mut self, to: Pos, stays: Pos) {
        let sel = self.editor.selection();
        self.reach_as(to, stays, sel.anchor <= sel.head);
    }

    fn reach_as(&mut self, to: Pos, stays: Pos, forward: bool) {
        if (to <= stays) == forward {
            self.editor.select(to, stays);
        } else {
            self.editor.select(stays, to);
        }
    }

    fn same_cell(&self, a: usize, b: usize) -> bool {
        let blocks = self.editor.blocks();
        let cell = |i: usize| {
            blocks[i]
                .path
                .iter()
                .rev()
                .find(|f| matches!(f, Frame::Cell { .. }))
        };
        cell(a) == cell(b)
    }

    /// Takes the drag to the rule at block `i`, or to the room around the table that starts
    /// there. False where the text under the pointer is what it goes to.
    fn drag_over(&mut self, i: usize, beside: bool) -> bool {
        let blocks = self.editor.blocks();
        let rule = blocks[i].kind == Kind::Rule;
        // A drag that began in the table is the table's own.
        let table = blocks[i].table();
        let own = table.is_some() && self.pressed_on.and_then(|p| blocks[p].table()) == table;
        if own || self.editor.selection().hold == Hold::Cells {
            return false;
        }
        let (to, from) = match rule {
            true if i + 1 < self.editor.blocks().len() => (Pos::new(i + 1, 0), self.from),
            false if beside => (Pos::new(i, 0), self.from),
            _ => return false,
        };
        match from {
            // A selection that began before a table stays where it began; before a rule it
            // moves to the words after it.
            Some((start, _)) if start < to && !rule => self.editor.select(start, start),
            Some((start, _)) if start > to => self.editor.select(start, to),
            _ => self.editor.select(to, to),
        }
        true
    }

    fn move_to(&mut self, head: Pos, extend: bool) {
        let anchor = if extend {
            self.editor.selection().anchor
        } else {
            head
        };
        self.editor.select(anchor, head);
    }

    /// The document as one plain text, blocks on lines of their own: what a screen reader
    /// reads, and the place in it of `at`.
    fn flat(&self, at: Pos) -> usize {
        let before = &self.editor.blocks()[..at.block];
        before.iter().map(|b| b.len() + 1).sum::<usize>() + at.offset
    }

    /// The place in the document of byte `at` of that plain text.
    fn unflat(&self, mut at: usize) -> Pos {
        for (i, block) in self.editor.blocks().iter().enumerate() {
            if at <= block.len() {
                return Pos::new(i, at);
            }
            at -= block.len() + 1;
        }
        self.last_place()
    }
}

/// The state of an app that holds fields: the one with focus takes the input method and blinks.
pub(crate) trait Writes: Sized + 'static {
    fn writing(&mut self) -> &mut Option<Target<Self>>;

    /// Who the mention picker offers.
    fn people(&self) -> Vec<Mentionable> {
        Vec::new()
    }

    /// A key or the pointer was let go of in the field: `places` are the words selected.
    fn released(&mut self, _places: Option<(Pos, Pos)>, _tx: &mut Tx) {}

    /// The piece `n` of the text, for what wants to know the pointer is on it.
    fn block(piece: El, _n: usize) -> El {
        piece
    }
}

impl Writes for State {
    fn writing(&mut self) -> &mut Option<Target<Self>> {
        &mut self.navigation.writing
    }

    fn people(&self) -> Vec<Mentionable> {
        self.navigation.knowledge.people()
    }

    fn released(&mut self, places: Option<(Pos, Pos)>, tx: &mut Tx) {
        self.pick(places, tx);
    }

    fn block(piece: El, n: usize) -> El {
        piece.on_pointer_move_local(move |s: &mut State, at, tx: &mut Tx| {
            s.pointed_at_block(n, at, tx)
        })
    }
}

/// Tells the app what is selected, unless a drag is still making the selection.
fn report<S: Writes>(state: &mut S, target: Target<S>, tx: &mut Tx) {
    let Some(f) = (target.field)(state).filter(|f| f.drag.is_none()) else {
        return;
    };
    let sel = f.editor.selection();
    // A picked piece has no words a comment could be about.
    // Picked cells tell of the words of the head's.
    let places = match sel.hold {
        Hold::Text => (!sel.is_empty()).then(|| (sel.start(), sel.end())),
        Hold::Cells => Some((sel.head, f.editor.cell_end(sel.head.block))).filter(|(a, b)| a < b),
        _ => None,
    }
    .filter(|_| f.preedit.is_empty());
    state.released(places, tx);
}

/// A picked rule held by the pointer.
#[derive(Clone, Copy)]
struct Moving {
    /// Where it was taken, and the block it is.
    at: [f32; 2],
    rule: usize,
    /// The pointer has gone far enough to be a drag.
    dragged: bool,
    /// Where it would land: before or after this block.
    to: Option<(usize, bool)>,
}

/// Where a field is in the app's state, and who hears its text change.
pub(crate) struct Target<S> {
    field: fn(&mut S) -> Option<&mut Field>,
    changed: fn(&mut S, &mut Tx),
}

impl<S> Clone for Target<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S> Copy for Target<S> {}

/// Does `act` to the field, and tells `changed` if the text is not what it was.
fn edit<S: 'static>(
    state: &mut S,
    target: Target<S>,
    tx: &mut Tx,
    act: impl FnOnce(&mut Field, &mut Tx),
) {
    let Some(field) = (target.field)(state) else {
        return;
    };
    field.editor.set_time(now());
    // Holding the old blocks makes every change a new block.
    let before = field.editor.blocks().to_vec();
    act(field, tx);
    if field.changed(&before) {
        field.measure = true;
        (target.changed)(state, tx);
    }
}

/// What a button beside the field does to its text: the field takes the focus and shows its
/// caret.
pub(crate) fn apply<S: Writes>(
    state: &mut S,
    field: fn(&mut S) -> Option<&mut Field>,
    changed: fn(&mut S, &mut Tx),
    tx: &mut Tx,
    act: impl FnOnce(&mut Editor),
) {
    let target = Target { field, changed };
    edit(state, target, tx, |f, tx| {
        act(&mut f.editor);
        f.goal = None;
        f.blink = now();
        tx.focus(KEY, false);
        follow(tx, target, true);
    });
}

/// Puts into the text what others wrote from `base` to `theirs`, and keeps the caret's line where
/// it is on the screen.
pub(crate) fn take_in<S: Writes>(
    state: &mut S,
    field: fn(&mut S) -> Option<&mut Field>,
    changed: fn(&mut S, &mut Tx),
    tx: &mut Tx,
    base: &str,
    theirs: &str,
) {
    let target = Target { field, changed };
    let Some(f) = field(state) else {
        return;
    };
    let before = f.editor.blocks().to_vec();
    // A menu closed with Escape stays closed, wherever its text moves.
    let shut = f
        .typed_from()
        .is_some_and(|at| f.menu_choice.closed == Some(f.editor.document_position(at)));
    if !f.editor.take_in(base, theirs) {
        return;
    }
    f.end_drag();
    f.drawn = Default::default();
    f.measure = true;
    f.goal = None;
    f.changed(&before);
    if shut {
        f.menu_choice.closed = f.typed_from().map(|at| f.editor.document_position(at));
    }
    let Some(was) = f.line.filter(|_| f.focused) else {
        return;
    };
    place_menu(tx, target);
    after_layout(tx, move |s: &mut S, batch, tx| {
        let Some(caret) = read_caret(&batch) else {
            return;
        };
        let by = caret.viewport[1] + caret.scroll - was;
        if by.abs() > 0.5 {
            tx.scroll_by_f64(page::SCROLL, None, Some(f64::from(by)));
        }
        arrived(s, target, caret, |_, _, _| {}, tx);
    });
}

/// The field, drawn as [`doc::body`] draws the text. `field` finds it in the state; `changed`
/// hears every change of its text, not of the caret. The second result is the minimum page
/// height needed to scroll to the bottom of a visible menu.
pub(crate) fn view<S: Writes>(
    state: &S,
    of: &Field,
    field: fn(&mut S) -> Option<&mut Field>,
    changed: fn(&mut S, &mut Tx),
    comments: Rc<[doc::Comment]>,
) -> (El, f32) {
    let target = Target { field, changed };
    let blocks = of.editor.blocks();
    let tick = move |mark: El, n: usize| {
        mark.key(format!("{PREFIX}check{n}"))
            .cursor(Cursor::Default)
            // Tab reaches the boxes, as the old page's own.
            .focusable(true)
            .on_press(move |s: &mut S, tx: &mut Tx| {
                // The old box takes the focus to the editor as it ticks.
                tx.focus(KEY, false);
                edit(s, target, tx, |f, _| f.editor.check(n));
            })
    };
    let version = of.spelling.borrow_mut().take(now());
    let spelled = of.spelling.clone();
    let write = doc::Writing {
        prefix: PREFIX,
        selection: of.editor.selection(),
        focused: of.focused,
        caret: (((now() - of.blink) / of.blink_time().as_secs_f64()) as u64).is_multiple_of(2),
        preedit: of.preedit.clone(),
        preedit_at: of.preedit_at,
        reader: of.reader,
        drop: of.moving.and_then(|m| m.to),
        comments,
        menu: of.typed_from(),
        tick: Box::new(tick),
        over: Box::new(S::block),
        pointer: Box::new(move |area, grip| {
            area.on_drag(move |s: &mut S, drag, tx| {
                let left = drag.window_point()[0] - drag.x + doc::past_grip() + 1.;
                pointer(s, target, drag, grip.then_some(left), tx);
            })
        }),
        spelling: Box::new(move |i, text| spelled.borrow_mut().block(i, text)),
        spelled: version,
    };
    let input = of.focused.then(|| {
        let [x, y, _, h] = of.caret;
        // Where the input method puts its candidates.
        el().size(1., h)
            .ime_cursor()
            .anchored_rect([x, y, 1., h], Side::Bottom, Align::Start, -h)
            .anchored_flip(false)
            .anchored_shift(false)
    });
    // The drawn rows take drags above the transparent field used by the screen reader.
    let text = doc::region(KEY)
        .focusable(true)
        .no_focus_ring()
        .cursor(Cursor::Text)
        .on_key(move |s: &mut S, event, tx| key(s, target, event, tx))
        .on_focus_change(move |s: &mut S, on, tx| focus_changed(s, target, on, tx))
        .on_secondary_press(move |_: &mut S, at, tx| {
            tx.focus(KEY, false);
            point(tx, at.x, at.y, move |s: &mut S, hit, tx| {
                let Some((block, offset)) = hit else { return };
                let Some(f) = (target.field)(s) else { return };
                let at = f.place(block, offset);
                let selected = f.editor.selection();
                if !selected.is_empty() && selected.start() <= at && at <= selected.end() {
                    return;
                }
                let word = word_at(&f.text(block), at.offset);
                f.editor
                    .select(Pos::new(block, word.start), Pos::new(block, word.end));
                f.blink = now();
                f.goal = None;
                follow(tx, target, false);
                report(s, target, tx);
            });
        })
        .children((of.reader != doc::Reader::Off).then(|| assist::hidden(of, target)))
        .child(
            doc::written::<S>(ROWS, blocks.to_vec(), doc::piece_ranges(blocks), write)
                .on_drag(move |s: &mut S, drag, tx| pointer(s, target, drag, None, tx)),
        )
        .children(input);
    // What scrolls or changes size moves the letters.
    let text = if of.reader == doc::Reader::Letters {
        text.on_layout_tx(move |_: &mut S, _, tx: &mut Tx| assist::measure(tx, field))
    } else {
        text
    };
    let menu = menu::view(of, target, || state.people());
    let reach = if menu.is_some() { of.menu.reach } else { 0. };
    (col().w_full().child(text).children(menu), reach)
}

/// What a screen reader or another assistive program asks of the text.
fn assist<S: Writes>(
    state: &mut S,
    target: Target<S>,
    action: A11yTextAction,
    tx: &mut Tx,
) -> bool {
    let mut done = true;
    edit(state, target, tx, |f, tx| {
        match action {
            A11yTextAction::SetTextSelection { anchor, focus } => {
                let (anchor, head) = (f.unflat(anchor), f.unflat(focus));
                f.editor.select(anchor, head);
            }
            A11yTextAction::ReplaceSelectedText { text } => f.editor.paste(&text),
            _ => {
                done = false;
                return;
            }
        }
        follow(tx, target, true);
    });
    done
}

fn focus_changed<S: Writes>(state: &mut S, target: Target<S>, on: bool, tx: &mut Tx) {
    if !on {
        *state.writing() = None;
    }
    let Some(field) = (target.field)(state) else {
        return;
    };
    field.pastes.clear();
    field.focused = on;
    if on {
        if std::mem::take(&mut field.away) && tx.focus_visible() {
            let start = field.first_place();
            field.editor.select(start, start);
        }
        field.spelling.borrow_mut().focused(now());
    } else {
        field.end_drag();
        field.spelling.borrow_mut().blurred();
    }
    field.blink = now();
    field.measure |= !field.preedit.is_empty();
    field.preedit.clear();
    let blink = field.blink_time();
    *state.writing() = on.then_some(target);
    if on {
        tx.wake_after(blink);
        // The candidate window stands where the caret is drawn.
        follow(tx, target, false);
    }
}

/// What the field with focus does as time passes: the caret blinks and a held drag scrolls.
/// True while there is one.
pub(crate) fn tick<S: Writes>(state: &mut S, tx: &mut Tx) -> bool {
    let Some(target) = *state.writing() else {
        return false;
    };
    let Some(field) = (target.field)(state).filter(|f| f.focused) else {
        *state.writing() = None;
        return false;
    };
    if let Some(at) = field.drag {
        drag_on(tx, target, at);
        tx.wake_after(DRAG_TICK);
    }
    // To the blink's next turn: every poll asks, and all of them then fall on one wake.
    let blink = field.blink_time().as_secs_f64();
    let left = blink - (now() - field.blink) % blink;
    tx.wake_after(Duration::from_secs_f64(left));
    true
}

/// The input method, for `App::on_ime`: it speaks to the field with focus.
pub(crate) fn ime<S: Writes>(state: &mut S, event: &Ime, tx: &mut Tx) -> bool {
    let Some(target) = *state.writing() else {
        return false;
    };
    if (target.field)(state).is_none_or(|f| !f.focused) {
        *state.writing() = None;
        return false;
    }
    let mut heard = true;
    edit(state, target, tx, |f, tx| {
        match event {
            Ime::Preedit(composing, cursor, _) => {
                // Composing over a selection takes its place.
                if !composing.is_empty() && f.held() {
                    f.editor.line_to_compose();
                } else if !composing.is_empty() && !f.editor.selection().is_empty() {
                    f.editor.delete();
                }
                f.preedit = composing.clone();
                f.preedit_at = cursor.map_or(composing.len(), |c| c.1);
            }
            Ime::Commit(committed) => {
                f.preedit.clear();
                f.editor.type_text(committed);
            }
            Ime::Disabled => f.preedit.clear(),
            _ => {
                heard = false;
                return;
            }
        }
        f.measure = true;
        f.blink = now();
        follow(tx, target, true);
    });
    heard
}

/// Where the caret is drawn, then `then` with the field, its place in the window and in the
/// page's scroll area, and that area's height.
fn with_caret<S: 'static>(
    tx: &mut Tx,
    target: Target<S>,
    then: impl FnOnce(&mut S, Caret, &mut Tx) + 'static,
) {
    after_layout(tx, move |s: &mut S, batch, tx| {
        match read_caret(&batch) {
            Some(caret) => arrived(s, target, caret, then, tx),
            // Too far from the window to be drawn: bring its piece there first.
            None => {
                let Some(f) = (target.field)(s) else { return };
                let head = f.editor.selection().head.block;
                let pieces = doc::piece_ranges(f.editor.blocks());
                let Some(n) = pieces.iter().position(|p| (p.0..p.1).contains(&head)) else {
                    return;
                };
                tx.scroll_into_view(doc::row_key(ROWS, n));
                after_layout(tx, move |s: &mut S, batch, tx| {
                    if let Some(caret) = read_caret(&batch) {
                        arrived(s, target, caret, then, tx);
                    }
                });
            }
        }
    });
}

/// Runs `then` once what was just changed or scrolled is laid out, with what is drawn of the
/// caret.
fn after_layout<S: 'static>(
    tx: &mut Tx,
    then: impl FnOnce(&mut S, HighlightLayoutBatch, &mut Tx) + 'static,
) {
    tx.read_highlights_after_layout(page::SCROLL, [doc::CARET], then);
}

fn read_caret(batch: &HighlightLayoutBatch) -> Option<Caret> {
    let found = batch.highlights.first()?.as_ref()?;
    let view = batch.viewport_rect?;
    Some(Caret {
        window: found.window_rect,
        viewport: found.viewport_rect,
        height: view[3],
        scroll: batch.scroll_offset[1],
        max: batch.scroll_max[1],
    })
}

fn arrived<S: 'static>(
    s: &mut S,
    target: Target<S>,
    caret: Caret,
    then: impl FnOnce(&mut S, Caret, &mut Tx),
    tx: &mut Tx,
) {
    if let Some(field) = (target.field)(s) {
        field.caret = caret.window;
        field.line = Some(caret.viewport[1] + caret.scroll);
    }
    then(s, caret, tx);
}

#[derive(Clone, Copy)]
struct Caret {
    window: [f32; 4],
    viewport: [f32; 4],
    height: f32,
    scroll: f32,
    max: f32,
}

/// Looks where the caret is, and with `reveal` scrolls the page just enough to show it.
fn follow<S: Writes>(tx: &mut Tx, target: Target<S>, reveal: bool) {
    place_menu(tx, target);
    if !reveal {
        // Only the place of a drawn caret is wanted: nothing moves.
        return after_layout(tx, move |s: &mut S, batch, tx| {
            if let Some(caret) = read_caret(&batch) {
                arrived(s, target, caret, |_, _, _| {}, tx);
            }
        });
    }
    with_caret(tx, target, move |_, caret, tx| {
        let [_, y, _, h] = caret.viewport;
        let to = if y < 0. {
            MARGIN
        } else if y + h > caret.height {
            caret.height - h - MARGIN
        } else {
            return;
        };
        // Nothing to do where the page ends that way already.
        if (y > to && caret.scroll >= caret.max) || (y < to && caret.scroll <= 0.) {
            return;
        }
        tx.scroll_key_to(doc::CARET, to);
        // Where it really went: the ends of the page stop the scroll.
        with_caret(tx, target, |_, _, _| {});
    });
}

/// Once what was just changed is laid out, where the menu for what is being typed stands.
fn place_menu<S: Writes>(tx: &mut Tx, target: Target<S>) {
    tx.read_layout(KEY, move |s: &mut S, field, tx| {
        report(s, target, tx);
        tx.read_layout(menu::AT, move |s: &mut S, at, _| {
            let (Some(field), Some(at), Some(f)) = (field, at, (target.field)(s)) else {
                return;
            };
            if let Some(from) = f.typed_from() {
                f.menu_placed(from, [at[0] - field[0], at[1] + at[3] - field[1]]);
            }
        });
    });
}

/// What a key does when it is not typed text.
enum Act {
    /// Nothing of ours: the app, the page or the focus order takes it.
    Pass,
    /// Done, and the caret is to be shown.
    Done,
    /// Done elsewhere or later: nothing to scroll to now.
    Later,
}

fn key<S: Writes>(state: &mut S, target: Target<S>, event: &KeyEvent, tx: &mut Tx) -> bool {
    let menu = (target.field)(state)
        .filter(|f| f.preedit.is_empty() && f.typed_from().is_some())
        .is_some()
        .then(|| state.people());
    let mut taken = true;
    edit(state, target, tx, |f, tx| {
        if let Some(paste) = f.pastes.back()
            && waits(event)
        {
            paste.borrow_mut().keys.push(event.clone());
            return;
        }
        let offered = menu.and_then(|people| f.menu(|| people));
        if let Some(menu) = offered
            && let Some(took) = menu::key(f, menu, &event.key)
        {
            f.blink = now();
            if took {
                follow(tx, target, true);
            }
            return;
        }
        let on_box = tx.focused().and_then(box_number);
        let boxed = on_box.and_then(|n| doc::boxes(f.blocks()).nth(n));
        match act(f, target, event, tx) {
            Act::Pass => taken = next_box(f, on_box, event, tx),
            Act::Done => {
                f.blink = now();
                follow(tx, target, true);
                if let Some((item, _)) = boxed {
                    keep_box(f, item, tx);
                }
            }
            Act::Later => f.blink = now(),
        }
    });
    taken
}

fn box_number(key: &str) -> Option<usize> {
    key.strip_prefix(PREFIX)?
        .strip_prefix("check")?
        .parse()
        .ok()
}

/// Focuses the `n`th task's box, bringing its piece into the window first: only pieces near the
/// window are built, and Tab reaches every box of the old page.
fn to_box(row: usize, n: usize, ring: bool, tx: &mut Tx) {
    tx.scroll_into_view(doc::row_key(ROWS, row));
    tx.focus_when_shown(format!("{PREFIX}check{n}"), ring);
}

/// Tab that nothing in the text takes goes from the text to the first box, and from a box to the
/// next or the one before.
fn next_box(f: &Field, on_box: Option<usize>, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Mods {
        shift, alt, cmd, ..
    } = event.mods;
    if event.key != Key::Tab || alt || cmd {
        return false;
    }
    let to = match on_box {
        Some(n) if shift => n.checked_sub(1),
        Some(n) => Some(n + 1),
        None => (!shift && tx.focused() == Some(KEY)).then_some(0),
    };
    let Some(n) = to else { return false };
    let Some((_, row)) = doc::boxes(f.blocks()).nth(n) else {
        return false;
    };
    to_box(row, n, true, tx);
    true
}

/// A key on a box changed the text: the old box keeps the keys if it is still there, and drops
/// them if it is gone.
fn keep_box(f: &Field, item: u32, tx: &mut Tx) {
    match doc::boxes(f.blocks())
        .enumerate()
        .find(|(_, (id, _))| *id == item)
    {
        Some((n, (_, row))) => to_box(row, n, tx.focus_visible(), tx),
        None => tx.blur(),
    }
}

/// What is pressed right after ⌘V comes after what it pastes.
fn waits(event: &KeyEvent) -> bool {
    let edits = matches!(
        event.key,
        Key::Text(_)
            | Key::Enter
            | Key::Backspace
            | Key::Delete
            | Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
    );
    edits && !event.mods.cmd && !event.mods.ctrl
}

/// Whether the key is the browser's own work in a text, which a box does not get: keys on it reach
/// the old editor's keymap, and what Chrome types within a block or yanks over a selection.
fn browsers(f: &Field, event: &KeyEvent) -> bool {
    let sel = f.editor.selection();
    let head = sel.head;
    // The keymap deletes a selection and joins blocks; a letter is the browser's to delete.
    let back = sel.is_empty() && head.offset > 0;
    let forth = sel.is_empty() && head.offset < f.len(head.block);
    match &event.key {
        Key::Backspace => back,
        Key::Delete => forth,
        Key::Text(t) if event.mods.ctrl && !event.mods.cmd => match t.as_str() {
            "h" => back,
            "d" => forth,
            "y" => sel.is_empty(),
            _ => true,
        },
        // The old keymap types over a selection only when it is not words of one block.
        Key::Text(_) => sel.is_empty() || f.editor.within_a_block(),
        Key::Left | Key::Right | Key::Up | Key::Down => true,
        _ => false,
    }
}

/// What the arrows and the Mac's Emacs keys do with picked cells, and ⇧ with an arrow at a
/// cell's edge.
fn cells_key(f: &mut Field, event: &KeyEvent) -> Option<Act> {
    let Mods {
        shift,
        alt,
        cmd,
        ctrl,
        ..
    } = event.mods;
    let side = match event.key {
        Key::Left => Some(Toward::Left),
        Key::Right => Some(Toward::Right),
        Key::Up => Some(Toward::Up),
        Key::Down => Some(Toward::Down),
        _ => None,
    };
    if f.editor.selection().hold != Hold::Cells {
        // Up and Down are looked up on the drawn lines first.
        let side = side.filter(|s| {
            shift && !alt && !cmd && !ctrl && !matches!(s, Toward::Up | Toward::Down)
        })?;
        let edge = f.editor.at_cell_edge(side == Toward::Right);
        return (edge && f.editor.extend_cells(side)).then_some(Act::Done);
    }
    if let Key::Text(t) = &event.key
        && ctrl
        && !cmd
    {
        let place = match t.to_ascii_lowercase().as_str() {
            "a" => CellPlace::Start,
            "e" => CellPlace::End,
            "f" | "n" => CellPlace::After,
            "b" | "p" => CellPlace::Before,
            "t" => return Some(Act::Done),
            _ => return None,
        };
        f.editor.leave_cells(place);
        return Some(Act::Done);
    }
    let side = side.filter(|_| !ctrl)?;
    let forward = matches!(side, Toward::Right | Toward::Down);
    if shift && !cmd {
        f.editor.extend_cells(side);
        return Some(Act::Done);
    }
    let place = match side {
        Toward::Up | Toward::Down if cmd && !shift => {
            let to = if forward {
                f.last_place()
            } else {
                f.first_place()
            };
            return Some(go(f, to, false));
        }
        Toward::Up | Toward::Down if cmd => return None,
        Toward::Left | Toward::Right if cmd || alt => match forward {
            true => CellPlace::After,
            false => CellPlace::Before,
        },
        _ if forward => CellPlace::Start,
        _ => CellPlace::Before,
    };
    f.editor.leave_cells(place);
    Some(Act::Done)
}

/// ⇧↑ or ⇧↓ that lands outside the head's cell picks cells instead. False where the text is
/// stretched as usual.
fn into_cells(f: &mut Field, to: Pos, extend: bool) -> bool {
    let sel = f.editor.selection();
    if !extend || sel.hold != Hold::Text || f.same_cell(sel.head.block, to.block) {
        return false;
    }
    let down = to > sel.head;
    if f.editor
        .extend_cells(if down { Toward::Down } else { Toward::Up })
    {
        return true;
    }
    // At a table's top or bottom Chrome reaches the previous or next cell in
    // reading order. ProseMirror then normalizes a selection ending at its start.
    let i = sel.head.block;
    let Some(table) = f.editor.blocks()[i].table() else {
        return false;
    };
    let edge = Pos::new(i, if down { f.len(i) } else { 0 });
    let next = f.editor.step(edge, down, false);
    if next == edge || f.editor.blocks()[next.block].table() != Some(table) {
        return false;
    }
    f.move_to(next, true);
    true
}

/// The keys as the old window's: the Mac's text keys, TipTap's own shortcuts, and typing.
fn act<S: Writes>(f: &mut Field, target: Target<S>, event: &KeyEvent, tx: &mut Tx) -> Act {
    let Mods {
        shift,
        alt,
        cmd,
        ctrl,
        ..
    } = event.mods;
    let head = f.editor.selection().head;
    if event.key == Key::Escape && f.moving.is_some() {
        f.end_drag();
        tx.cancel_pointer();
        return Act::Done;
    }
    if !f.focused && browsers(f, event) {
        return Act::Pass;
    }
    if !matches!(event.key, Key::Up | Key::Down) {
        f.goal = None;
    }
    if let Some(act) = cells_key(f, event) {
        return act;
    }
    let letter = match &event.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(t) => t.chars().next().map(|c| c.to_ascii_lowercase()),
        _ => None,
    };
    if ctrl && !cmd {
        // The Mac's Emacs keys. Control+K is the app's Find, as in the old window.
        return match letter {
            Some('a') => go(f, Pos::new(head.block, 0), shift),
            Some('e') => go(f, Pos::new(head.block, f.len(head.block)), shift),
            Some('f') => sideways(f, true, alt, shift),
            Some('b') => sideways(f, false, alt, shift),
            Some('n') => vertical(f, target, true, shift, tx),
            Some('p') => vertical(f, target, false, shift, tx),
            Some('v') => page_move(f, target, true, shift, tx),
            Some('d') => remove(f, target, true, alt, false, false, tx),
            Some('h') => remove(f, target, false, alt, false, false, tx),
            Some('t') => {
                f.editor.transpose();
                Act::Done
            }
            Some('y') => {
                f.editor.yank();
                Act::Done
            }
            _ => match &event.key {
                Key::Backspace if alt => remove(f, target, false, true, false, true, tx),
                Key::Left => line_edge(f, target, false, shift, tx),
                Key::Right => line_edge(f, target, true, shift, tx),
                Key::Up | Key::Down => scroll_page(event.key == Key::Down, tx),
                _ => Act::Pass,
            },
        };
    }
    match &event.key {
        Key::Text(t) if !cmd => {
            f.editor.type_text(t);
            Act::Done
        }
        Key::Enter if shift || cmd => {
            f.editor.line_break();
            Act::Done
        }
        Key::Enter => {
            f.editor.enter();
            Act::Done
        }
        Key::Backspace => remove(f, target, false, alt, cmd, true, tx),
        // ⌘ with forward delete does nothing in the old window.
        Key::Delete if cmd => Act::Later,
        Key::Delete => remove(f, target, true, alt, false, true, tx),
        Key::Tab if !cmd && !alt => {
            if f.editor.tab(shift) {
                Act::Done
            } else {
                Act::Pass
            }
        }
        Key::Left | Key::Right => {
            let forward = event.key == Key::Right;
            // A picked piece and the gap know no extending.
            if !cmd && !alt && (!shift || f.held()) && f.editor.arrow(forward) {
                return Act::Done;
            }
            // Beside a line break, a word or a stretched line is only the break, as in Chrome.
            // In code the line keys stay on their line.
            let at = head.offset;
            let text = f.text(head.block);
            let broken = match forward {
                true => text[at..].starts_with('\n'),
                false => text[..at].ends_with('\n'),
            };
            let code = matches!(f.editor.blocks()[head.block].kind, Kind::Code(_));
            if broken && (alt && !cmd || cmd && shift && !code) {
                let to = if forward { at + 1 } else { at - 1 };
                return go(f, Pos::new(head.block, to), shift);
            }
            if cmd {
                line_edge(f, target, forward, shift, tx)
            } else {
                sideways(f, forward, alt, shift)
            }
        }
        Key::Up | Key::Down => {
            let down = event.key == Key::Down;
            if cmd {
                let to = if down {
                    f.last_place()
                } else {
                    f.first_place()
                };
                let sel = f.editor.selection();
                if shift && !sel.is_empty() {
                    let stays = if down { sel.start() } else { sel.end() };
                    f.reach(to, stays);
                    Act::Done
                } else {
                    go(f, to, shift)
                }
            } else if alt && shift {
                paragraph(f, target, down, tx)
            } else if f.held() && !alt {
                f.editor.leave(down, true);
                Act::Done
            } else {
                // Without Shift a selection is left from the end the arrow points to.
                let sel = f.editor.selection();
                let collapsed = !shift && !sel.is_empty();
                let from = match down {
                    _ if !collapsed => head,
                    true => sel.end(),
                    false => sel.start(),
                };
                if alt {
                    // One place on, then to that line's end: from an end of a line, the next one's.
                    let at = if collapsed {
                        from
                    } else {
                        f.editor.step(from, down, false)
                    };
                    let text = f.text(at.block);
                    let edge = if down {
                        text[at.offset..]
                            .find('\n')
                            .map_or(text.len(), |i| at.offset + i)
                    } else {
                        text[..at.offset].rfind('\n').map_or(0, |i| i + 1)
                    };
                    go(f, Pos::new(at.block, edge), false)
                } else if collapsed {
                    // Chrome takes the line from that end, and the column from the head.
                    with_caret(tx, target, move |s: &mut S, caret, tx| {
                        let Some(f) = (target.field)(s) else { return };
                        f.goal.get_or_insert(caret.window[0]);
                        f.move_to(from, false);
                        vertical(f, target, down, false, tx);
                    });
                    Act::Later
                } else {
                    vertical(f, target, down, shift, tx)
                }
            }
        }
        // The Mac scrolls with these, and with Shift selects to an end of the text.
        Key::Home | Key::End if shift => {
            let to = if event.key == Key::End {
                f.last_place()
            } else {
                f.first_place()
            };
            go(f, to, true)
        }
        Key::Home => {
            tx.scroll_to(page::SCROLL, 0., 0.);
            Act::Later
        }
        Key::End => {
            tx.scroll_to_bottom(page::SCROLL);
            Act::Later
        }
        Key::PageUp | Key::PageDown => {
            let down = event.key == Key::PageDown;
            if shift || alt {
                page_move(f, target, down, shift, tx)
            } else {
                scroll_page(down, tx)
            }
        }
        Key::Command(c) => command(f, target, c.to_ascii_lowercase(), shift, alt, tx),
        _ => Act::Pass,
    }
}

fn command<S: Writes>(
    f: &mut Field,
    target: Target<S>,
    c: char,
    shift: bool,
    alt: bool,
    tx: &mut Tx,
) -> Act {
    let format = match (c, shift, alt) {
        ('a', false, false) => {
            f.editor.select_all();
            return Act::Later;
        }
        ('z', false, false) => {
            f.editor.undo();
            return Act::Done;
        }
        ('z', true, false) | ('y', false, false) => {
            f.editor.redo();
            return Act::Done;
        }
        ('c' | 'x', false, false) => {
            let copied = if c == 'x' {
                f.editor.cut()
            } else {
                f.editor.copy()
            };
            if let Some((text, html)) = copied {
                // Chromium's mark, without which other apps misread the letters.
                let html = format!("<meta charset='utf-8'>{html}");
                tx.copy_rich(ClipboardContent::new(text).with_html(html));
            }
            return Act::Done;
        }
        // ⌘V, and Paste and Match Style as ⇧⌘V or ⌥⇧⌘V.
        ('v', false, false) | ('v' | '◊', true, _) => {
            paste(f, target, shift, tx);
            return Act::Later;
        }
        // TipTap's shortcuts. The keys name what they type with Shift or Option held.
        ('b', false, false) => Format::Bold,
        ('i', false, false) => Format::Italic,
        ('e', false, false) => Format::InlineCode,
        ('s', true, false) => Format::Strike,
        ('b', true, false) => {
            f.editor.quote_key();
            return Act::Done;
        }
        ('7' | '&', true, false) => Format::Numbered,
        ('8' | '*', true, false) => Format::List,
        ('9' | '(', true, false) => Format::Checklist,
        ('0' | 'º', false, true) => Format::Paragraph,
        ('1' | '¡', false, true) => Format::Heading(1),
        ('2' | '™', false, true) => Format::Heading(2),
        ('3' | '£', false, true) => Format::Heading(3),
        ('4' | '¢', false, true) => Format::Heading(4),
        ('5' | '∞', false, true) => Format::Heading(5),
        ('6' | '§', false, true) => Format::Heading(6),
        ('c' | 'ç', false, true) => Format::Code,
        _ => return Act::Pass,
    };
    f.editor.format(format);
    Act::Done
}

#[derive(Default)]
struct Paste {
    content: ClipboardContent,
    html: Option<String>,
    vscode: Option<String>,
    plain: bool,
    remaining: u8,
    keys: Vec<KeyEvent>,
}

/// Ask for every form in the same frame. A later frame may already see another copy.
/// Only the requesting field holds the queue, which it drops on blur or document change.
fn paste<S: Writes>(field: &mut Field, target: Target<S>, plain: bool, tx: &mut Tx) {
    let request = Rc::new(RefCell::new(Paste {
        plain,
        remaining: 3,
        ..Default::default()
    }));
    field.pastes.push_back(request.clone());
    let received = move |s: &mut S, tx: &mut Tx, request: &RefCell<Paste>| {
        let mut paste = request.borrow_mut();
        paste.remaining -= 1;
        if paste.remaining != 0 {
            return;
        }
        drop(paste);
        edit(s, target, tx, |f, tx| {
            while let Some(next) = f.pastes.pop_front_if(|p| p.borrow().remaining == 0) {
                let paste = next.borrow();
                f.editor.paste_clip(Clip {
                    html: paste.html.as_deref().or(paste.content.html()),
                    text: paste.content.text(),
                    vscode: paste.vscode.as_deref(),
                    plain: paste.plain,
                });
                for event in &paste.keys {
                    act(f, target, event, tx);
                }
                follow(tx, target, true);
            }
        });
    };
    let content = request.clone();
    tx.read_clipboard(move |s: &mut S, data, tx| {
        content.borrow_mut().content = data.clone();
        received(s, tx, &content);
    });
    let html = request.clone();
    tx.read_clipboard_format("text/html", move |s: &mut S, data, tx| {
        html.borrow_mut().html = data.and_then(clipboard_html);
        received(s, tx, &html);
    });
    tx.read_clipboard_format(CHROMIUM_DATA, move |s: &mut S, data, tx| {
        request.borrow_mut().vscode =
            data.and_then(|data| chromium_data(&data, "vscode-editor-data"));
        received(s, tx, &request);
    });
}

/// AppKit normally returns UTF-8. A custom text/html offer can carry UTF-16 bytes.
fn clipboard_html(raw: Vec<u8>) -> Option<String> {
    let decode = match raw.as_slice() {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => {
            let mut html = String::from_utf8(raw).ok()?;
            if html.starts_with('\u{feff}') {
                html.remove(0);
            }
            return Some(html);
        }
    };
    let units = raw[2..].chunks_exact(2).map(|b| decode([b[0], b[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

/// Where Chromium apps keep the forms a web page named itself.
const CHROMIUM_DATA: &str = "org.chromium.web-custom-data";

/// One named form out of it: its length, then how many, then each name and value as a
/// length and that many UTF-16 units, filled up to four bytes.
fn chromium_data(data: &[u8], wanted: &str) -> Option<String> {
    let number = |at: usize| {
        let bytes = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
    };
    let word = |at: &mut usize| {
        let size = number(*at)?.checked_mul(2)?;
        let start = *at + 4;
        let bytes = data.get(start..start.checked_add(size)?)?;
        *at = start + size.next_multiple_of(4);
        let units = bytes.chunks_exact(2);
        Some(units.map(|pair| u16::from_le_bytes([pair[0], pair[1]])))
    };
    let mut at = 8;
    for _ in 0..number(4)? {
        let (name, value) = (word(&mut at)?, word(&mut at)?);
        if name.eq(wanted.encode_utf16()) {
            return Some(String::from_utf16_lossy(&value.collect::<Vec<_>>()));
        }
    }
    None
}

fn go(f: &mut Field, to: Pos, extend: bool) -> Act {
    f.move_to(to, extend);
    Act::Done
}

/// Left and Right: a character or a word.
fn sideways(f: &mut Field, forward: bool, word: bool, extend: bool) -> Act {
    let sel = f.editor.selection();
    // Chrome stretches no selection back past a checkbox, and by a letter none on past one.
    let at = sel.head;
    let stuck = match forward {
        false => at.offset == 0 && f.editor.after_box(at.block),
        true => !word && at.offset == f.len(at.block) && f.editor.after_box(at.block + 1),
    };
    if extend && stuck {
        return Act::Done;
    }
    // Nor out of a table: from its last cell's end nothing moves, and from its first cell's start
    // the caret goes to the line before. The old tables lose no words there.
    let blocks = f.editor.blocks();
    let table = blocks[at.block].table();
    let cell = |i: usize| blocks.get(i).is_some_and(|b| b.table() == table);
    if extend && table.is_some() {
        if forward && !cell(at.block + 1) && at.offset == f.len(at.block) {
            return Act::Done;
        }
        if !forward && !word && at.offset == 0 && at.block > 0 && !cell(at.block - 1) {
            let before = f.editor.step(at, false, false);
            return go(f, before, false);
        }
    }
    // ⇧⌥ at a block's edge only crosses to the next one.
    let edge = if forward { f.len(sel.head.block) } else { 0 };
    let word = word && !(extend && sel.head.offset == edge);
    let to = if !extend && !sel.is_empty() && !word {
        if forward { sel.end() } else { sel.start() }
    } else {
        f.editor.step(sel.head, forward, word)
    };
    // With no word further on, Chrome leaves a selection as it is, though not behind a box.
    if word && !extend && !stuck && to == sel.head {
        return Act::Done;
    }
    go(f, to, extend)
}

/// Backspace and Delete: a character, a word, or back to the start of the drawn line.
fn remove<S: Writes>(
    f: &mut Field,
    target: Target<S>,
    forward: bool,
    word: bool,
    line: bool,
    // The Mac keeps what a word or a line takes, for Control+Y.
    kills: bool,
    tx: &mut Tx,
) -> Act {
    let sel = f.editor.selection();
    let head = sel.head;
    if line && sel.is_empty() && head.offset > 0 {
        with_caret(tx, target, move |_, caret, tx| {
            let [_, y, _, h] = caret.window;
            let id = format!("{PREFIX}t{}", head.block);
            tx.text_offset_at(id, 0., y + h / 2., move |s: &mut S, offset, tx| {
                edit(s, target, tx, |f, tx| {
                    let Some(at) = offset.map(|o| f.place(head.block, o)) else {
                        return;
                    };
                    // At a line's start only the break before it goes.
                    let at = Pos::new(head.block, at.offset.min(head.offset - 1));
                    f.editor.kill(at);
                    follow(tx, target, true);
                });
            });
        });
        return Act::Later;
    }
    if word && sel.is_empty() {
        let to = f.editor.step(head, forward, true);
        // At the end of a block a word is the join, as one character is.
        if to.block == head.block && to.offset != head.offset {
            if kills {
                f.editor.kill(to);
                return Act::Done;
            }
            f.editor.select(head, to);
        }
    }
    // Option and Control have no part in the old editor's list keys, ⌘ some.
    let chord = match () {
        _ if word || !kills => Chord::Other,
        _ if line => Chord::Command,
        _ => Chord::Plain,
    };
    if forward {
        f.editor.delete_with(chord)
    } else {
        f.editor.backspace_with(chord)
    }
    Act::Done
}

/// ⌘← and ⌘→: the far ends of the line the caret is drawn on.
fn line_edge<S: Writes>(
    f: &mut Field,
    target: Target<S>,
    end: bool,
    extend: bool,
    tx: &mut Tx,
) -> Act {
    let sel = f.editor.selection();
    // Chrome on the Mac moves from a selection's start, and only ⇧ with ⌘→ from its end. The
    // other end stays, and so does which of the two is the anchor.
    let from = match (sel.is_empty(), end && extend) {
        (true, _) => sel.head,
        (false, true) => sel.end(),
        (false, false) => sel.start(),
    };
    let stays = (extend && !sel.is_empty()).then(|| if end { sel.start() } else { sel.end() });
    let forward = sel.anchor <= sel.head;
    if !sel.is_empty() {
        f.move_to(from, false);
    }
    let block = from.block;
    with_caret(tx, target, move |_, caret, tx| {
        let [_, y, _, h] = caret.window;
        let x = if end { 100_000. } else { 0. };
        let id = format!("{PREFIX}t{block}");
        tx.text_offset_at(id, x, y + h / 2., move |s: &mut S, offset, tx| {
            let Some((f, offset)) = (target.field)(s).zip(offset) else {
                return;
            };
            let mut at = f.place(block, offset);
            // The end of a wrapped line is also the start of the next, where the caret would be
            // drawn: stop before the space.
            if end && at.offset < f.len(block) && f.text(block)[..at.offset].ends_with(' ') {
                at.offset -= 1;
            }
            match stays {
                // `forward` is how the selection stood before it was folded to look up the line.
                Some(other) => f.reach_as(at, other, forward),
                None => f.move_to(at, extend),
            }
            follow(tx, target, true);
        });
    });
    Act::Later
}

/// Up and Down: the text under or over the caret, in this block or the next one.
fn vertical<S: Writes>(
    f: &mut Field,
    target: Target<S>,
    down: bool,
    extend: bool,
    tx: &mut Tx,
) -> Act {
    let block = f.editor.selection().head.block;
    with_caret(tx, target, move |s: &mut S, caret, tx| {
        let [x, y, _, h] = caret.window;
        let Some(f) = (target.field)(s) else { return };
        let x = *f.goal.get_or_insert(x);
        probe(tx, target, block, down, extend, [x, y, h], 0);
    });
    Act::Later
}

/// Looks for another line `lines` further than the next one: table cells and code blocks have
/// room around their text where the nearest text is still the caret's own.
fn probe<S: Writes>(
    tx: &mut Tx,
    target: Target<S>,
    block: usize,
    down: bool,
    extend: bool,
    at: [f32; 3],
    lines: u8,
) {
    let [x, y, h] = at;
    let off = h * (0.5 + f32::from(lines));
    let to_y = if down { y + h + off } else { y - off };
    tx.text_at_in(ROWS, x, to_y, true, move |s: &mut S, hit, tx| {
        let found = hit.and_then(|hit| {
            let found = block_of(hit.key()?)?;
            let [_, top, _, height] = hit.rect();
            let inside = (top..=top + height).contains(&to_y);
            // Only text on a later (or earlier) line will do: not the cell beside, and not
            // this block again when the probe has left it.
            let good = if found == block {
                inside
            } else if down {
                found > block && top > y + h / 2.
            } else {
                found < block && top + height < y + h / 2.
            };
            good.then_some((found, inside.then(|| hit.offset())))
        });
        let leaves = found.is_none_or(|f| f.0 != block);
        if leaves && (found.is_some() || lines >= 3) && !extend && left(s, target, down, tx) {
            return;
        }
        // A caret leaves a cell of a table for the start of the one under or over it.
        if !extend
            && let Some(f) = (target.field)(s)
            && f.editor.selection().is_empty()
            && let Some(to) = f.editor.cell_step(block, down)
            && found.is_none_or(|at| !f.same_cell(at.0, block))
        {
            f.move_to(to, false);
            follow(tx, target, true);
            return;
        }
        if let Some((found, Some(offset))) = found {
            arrive(s, target, found, offset, extend, tx);
        } else if let Some((found, None)) = found {
            let id = format!("{PREFIX}t{found}");
            tx.text_offset_on_edge_line(id, down, x, move |s: &mut S, offset, tx| {
                if let Some(offset) = offset {
                    arrive(s, target, found, offset, extend, tx);
                }
            });
        } else if lines < 3 {
            probe(tx, target, block, down, extend, at, lines + 1);
        } else {
            beyond(s, target, block, down, extend, true, x, tx);
        }
    });
}

/// From the first or last line, ↑ and ↓ go to the rule or the gap that stands there.
fn left<S: Writes>(s: &mut S, target: Target<S>, down: bool, tx: &mut Tx) -> bool {
    let Some(f) = (target.field)(s) else {
        return false;
    };
    if !f.editor.leave(down, true) {
        return false;
    }
    f.blink = now();
    follow(tx, target, true);
    true
}

/// Nothing on screen that way: the next block, or the far end of this one.
fn beyond<S: Writes>(
    s: &mut S,
    target: Target<S>,
    block: usize,
    down: bool,
    extend: bool,
    // An arrow that may pick cells.
    arrows: bool,
    x: f32,
    tx: &mut Tx,
) {
    let Some(f) = (target.field)(s) else { return };
    let here = Pos::new(block, if down { f.len(block) } else { 0 });
    let next = f.editor.step(here, down, false);
    let sel = f.editor.selection();
    // ⇧↑ and ⇧↓ pick cells; ⌥⇧ with them is the browser's own.
    if arrows && into_cells(f, next, extend) {
        return follow(tx, target, true);
    }
    if next.block == block {
        f.move_to(vertical_target(sel, here, extend), extend);
        follow(tx, target, true);
        return;
    }
    f.move_to(vertical_target(sel, next, extend), extend);
    let id = format!("{PREFIX}t{}", next.block);
    tx.text_offset_on_edge_line(id, down, x, move |s: &mut S, offset, tx| {
        if let Some(offset) = offset
            && let Some(f) = (target.field)(s)
        {
            f.move_to(
                vertical_target(sel, f.place(next.block, offset), extend),
                extend,
            );
            follow(tx, target, true);
        }
    });
}

/// A vertical selection shrinks to its anchor before changing direction.
fn vertical_target(sel: hyperidle_editor::Selection, at: Pos, extend: bool) -> Pos {
    if extend && sel.head != sel.anchor && (sel.head < sel.anchor) != (at < sel.anchor) {
        sel.anchor
    } else {
        at
    }
}

/// Puts the caret at a place of a drawn text and shows it.
fn arrive<S: Writes>(
    s: &mut S,
    target: Target<S>,
    block: usize,
    offset: usize,
    extend: bool,
    tx: &mut Tx,
) {
    let Some(f) = (target.field)(s) else { return };
    let to = vertical_target(f.editor.selection(), f.place(block, offset), extend);
    if !into_cells(f, to, extend) {
        f.move_to(to, extend);
    }
    follow(tx, target, true);
}

/// Option+Shift+Up and Down: to the paragraph before or after, at the same place across.
fn paragraph<S: Writes>(f: &mut Field, target: Target<S>, down: bool, tx: &mut Tx) -> Act {
    let Pos { block, offset } = f.editor.selection().head;
    let text = f.text(block);
    let rest = if down {
        &text[offset..]
    } else {
        &text[..offset]
    };
    if rest.contains('\n') {
        return vertical(f, target, down, true, tx);
    }
    with_caret(tx, target, move |s: &mut S, caret, tx| {
        let [x, ..] = caret.window;
        beyond(s, target, block, down, true, false, x, tx);
    });
    Act::Later
}

/// Page Up and Page Down alone move the page, not the caret.
fn scroll_page(down: bool, tx: &mut Tx) -> Act {
    tx.scroll_page(page::SCROLL, if down { 1 } else { -1 });
    Act::Later
}

/// Moves the page and the caret a page.
fn page_move<S: Writes>(
    _: &mut Field,
    target: Target<S>,
    down: bool,
    extend: bool,
    tx: &mut Tx,
) -> Act {
    with_caret(tx, target, move |_, was, tx| {
        // Chrome's page: nearly all of the height.
        let page = (was.height * 0.875).max(was.height - 40.);
        let step = if down { page } else { -page };
        let to = (was.scroll + step).clamp(0., was.max);
        tx.scroll_to_instant(page::SCROLL, 0., to);
        // What the page could not move, the caret moves on the screen.
        let rest = step - (to - was.scroll);
        // Looked for only once the page stands where it was sent.
        after_layout(tx, move |_: &mut S, _, tx| {
            with_caret_at(tx, target, was, rest, extend);
        });
    });
    Act::Later
}

fn with_caret_at<S: Writes>(tx: &mut Tx, target: Target<S>, was: Caret, rest: f32, extend: bool) {
    let [x, y, _, h] = was.window;
    point(tx, x, y + h / 2. + rest, move |s: &mut S, hit, tx| {
        let Some((f, (block, offset))) = (target.field)(s).zip(hit) else {
            return;
        };
        let to = f.place(block, offset);
        f.move_to(to, extend);
        follow(tx, target, true);
    });
}

/// The block and the place in its drawn text nearest to a point of the window.
fn point<S: 'static>(
    tx: &mut Tx,
    x: f32,
    y: f32,
    then: impl FnOnce(&mut S, Option<(usize, usize)>, &mut Tx) + 'static,
) {
    tx.text_at_in(ROWS, x, y, true, move |s: &mut S, hit, tx| {
        let found = hit.and_then(|hit| Some((block_of(hit.key()?)?, hit)));
        let Some((block, hit)) = found else {
            return then(s, None, tx);
        };
        let [_, top, _, height] = hit.rect();
        if (top..=top + height).contains(&y) {
            return then(s, Some((block, hit.offset())), tx);
        }
        // Between two texts Rune gives an end of one: the old editor keeps the place across.
        let id = format!("{PREFIX}t{block}");
        tx.text_offset_on_edge_line(id, y < top, x, move |s: &mut S, offset, tx| {
            then(s, offset.map(|offset| (block, offset)), tx);
        });
    });
}

/// The block whose text a key names.
fn block_of(key: &str) -> Option<usize> {
    let name = key.rsplit('/').next()?;
    name.strip_prefix(PREFIX)?.strip_prefix('t')?.parse().ok()
}

/// What a letter or mark is to a double click: a word goes on over letters and digits, and over
/// an apostrophe, point or comma between two of them.
pub(crate) fn word_at(text: &str, at: usize) -> Range<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let letter = |i: usize| {
        chars
            .get(i)
            .is_some_and(|c| c.1.is_alphanumeric() || c.1 == '_')
    };
    let inside = |i: usize| {
        letter(i)
            || chars.get(i).is_some_and(|c| {
                let number = |j: usize| chars.get(j).is_some_and(|c| c.1.is_numeric());
                let between = i > 0 && letter(i - 1) && letter(i + 1);
                between
                    && (matches!(c.1, '\'' | '’' | '.' | ':')
                        || (c.1 == ',' && number(i - 1) && number(i + 1)))
            })
    };
    let space = |i: usize| chars.get(i).is_some_and(|c| c.1.is_whitespace());
    let Some(i) = chars
        .iter()
        .position(|c| c.0 >= at)
        .or(chars.len().checked_sub(1))
    else {
        return 0..0;
    };
    let same: &dyn Fn(usize) -> bool = if inside(i) {
        &inside
    } else if space(i) {
        &space
    } else {
        &|j| j == i
    };
    let (mut from, mut to) = (i, i + 1);
    while from > 0 && same(from - 1) {
        from -= 1;
    }
    while to < chars.len() && same(to) {
        to += 1;
    }
    chars[from].0..chars.get(to).map_or(text.len(), |c| c.0)
}

/// A press or drag on the text, or on a handle, which is taken as at `left`, where its block's
/// text begins.
fn pointer<S: Writes>(
    state: &mut S,
    target: Target<S>,
    drag: &mut Drag,
    left: Option<f32>,
    tx: &mut Tx,
) {
    let inside = (0. ..=drag.w).contains(&drag.x) && (0. ..=drag.h).contains(&drag.y);
    if drag.phase == Phase::Up {
        if inside && !drag.cancelled && !drag.escaped {
            drop_rule(state, target, tx);
        }
        if let Some(f) = (target.field)(state) {
            f.end_drag();
        }
        report(state, target, tx);
        return;
    }
    let down = drag.phase == Phase::Down;
    let shift = tx.mods().shift;
    let [x, y] = drag.window_point();
    let x = left.map_or(x, |left| x.max(left));
    if !down && (target.field)(state).is_none_or(|f| f.drag.is_none()) {
        return;
    }
    if !down && drag_rule(state, target, [x, y], inside, tx) {
        return;
    }
    let Some(f) = (target.field)(state) else {
        return;
    };
    if down {
        f.end_drag();
    }
    // Counted here: Rune's own count starts again after any frame between the presses.
    if down {
        let at = now();
        let (when, [lx, ly], count) = f.pressed;
        let again = at - when <= tx.double_click_interval() && (x - lx).hypot(y - ly) < 4.;
        f.pressed = (at, [x, y], if again { count + 1 } else { 1 });
    }
    f.drag = Some([x, y]);
    tx.wake_after(DRAG_TICK);
    select_to(tx, target, x, y, down.then_some(shift));
}

/// Takes the picked rule after the pointer. False when none is held.
fn drag_rule<S: Writes>(
    state: &mut S,
    target: Target<S>,
    [x, y]: [f32; 2],
    inside: bool,
    tx: &mut Tx,
) -> bool {
    let Some(f) = (target.field)(state) else {
        return false;
    };
    let last = f.editor.blocks().len() - 1;
    let Some(held) = &mut f.moving else {
        return false;
    };
    held.dragged |= (x - held.at[0]).hypot(y - held.at[1]) >= 4.;
    if !inside {
        held.to = None;
    } else if held.dragged {
        tx.text_at_in(ROWS, x, y, true, move |s: &mut S, hit, _| {
            let Some(f) = (target.field)(s) else { return };
            let to = hit.and_then(|hit| {
                let block = block_of(hit.key()?)?;
                let [_, top, _, height] = hit.rect();
                // Over the first line and under the last is outside the text, where nothing is
                // dropped.
                let out = block == last && y > top + height || block == 0 && y < top;
                let after = hit.offset() * 2 > f.len(block);
                (!out).then_some((block, after))
            });
            if let Some(held) = &mut f.moving {
                held.to = to;
            }
        });
    }
    true
}

/// Lets go of a held rule: moved where it was dragged, or picked again where it was only
/// pressed.
fn drop_rule<S: Writes>(state: &mut S, target: Target<S>, tx: &mut Tx) {
    let Some(held) = (target.field)(state).and_then(|f| f.moving.take()) else {
        return;
    };
    edit(state, target, tx, |f, tx| {
        f.editor.set_time(now());
        match held.to {
            _ if !held.dragged => f.editor.pick(held.rule),
            Some((block, after)) => f.editor.move_rule(block, after),
            None => {}
        }
        follow(tx, target, false);
    });
}

/// A first press picks a rule or a gap. Further presses and drags extend the text selection.
fn select_to<S: Writes>(tx: &mut Tx, target: Target<S>, x: f32, y: f32, down: Option<bool>) {
    let cmd = tx.mods().cmd;
    tx.element_at_in(ROWS, x, y, move |s: &mut S, picked, tx| {
        // Where the press is, and for the room beside a piece on which side of it.
        let spot = picked.and_then(|p| match *p.data::<doc::Spot>()? {
            doc::Spot::Rule(i) => Some((i, None)),
            doc::Spot::Left(i) => Some((i, Some(true))),
            doc::Spot::Near(i) => {
                let [_, top, _, height] = p.rect();
                let out = y < top + doc::REACH || y >= top + height - doc::REACH;
                out.then_some((i, Some(y >= top + height / 2.)))
            }
        });
        let Some(f) = (target.field)(s) else { return };
        // A drag that ends on a rule, or in the room around it or a table, ends where the old
        // browser's does: at the start of the words there.
        if let (None, Some((i, side))) = (down, spot)
            && f.drag_over(i, side.is_some())
        {
            f.goal = None;
            f.blink = now();
            return follow(tx, target, false);
        }
        let first = down == Some(false) && f.pressed.2 == 1;
        if first && let Some((i, side)) = spot {
            let taken = match side {
                None => {
                    // A rule already picked may be dragged: it is picked again, what it is
                    // in, only where the press is let go.
                    let sel = f.editor.selection();
                    if matches!(sel.hold, Hold::Node(_)) && sel.head.block == i {
                        f.moving = Some(Moving {
                            at: [x, y],
                            rule: i,
                            dragged: false,
                            to: None,
                        });
                    } else {
                        f.editor.pick(i);
                    }
                    true
                }
                Some(below) => f.press_beside(i, below),
            };
            if taken {
                f.from = None;
                f.goal = None;
                f.blink = now();
                return follow(tx, target, false);
            }
        }
        point(tx, x, y, move |s: &mut S, hit, tx| {
            let Some((block, offset)) = hit else { return };
            if first && cmd {
                let Some(f) = (target.field)(s) else { return };
                f.editor.pick(block);
                f.from = None;
                f.blink = now();
                follow(tx, target, false);
            } else {
                extend(s, target, block, offset, down, tx);
            }
        });
    });
}

/// The selection of a press or a drag that is at byte `offset` of the text drawn for `block`.
fn extend<S: Writes>(
    s: &mut S,
    target: Target<S>,
    block: usize,
    offset: usize,
    down: Option<bool>,
    tx: &mut Tx,
) {
    let Some(f) = (target.field)(s) else { return };
    let clicks = f.pressed.2;
    f.editor.set_time(now());
    let at = f.place(block, offset);
    f.goal = None;
    f.blink = now();
    let (from, to) = match clicks {
        1 => (at, at),
        2 => {
            let word = word_at(&f.text(block), at.offset);
            (Pos::new(block, word.start), Pos::new(block, word.end))
        }
        _ => (Pos::new(block, 0), Pos::new(block, f.len(block))),
    };
    if down.is_some() {
        f.pressed_on = Some(block);
    }
    if cells_pointed(f, block, down) {
        return follow(tx, target, false);
    }
    if let Some(shift) = down {
        let anchor = f.editor.selection().anchor;
        f.from = Some(if shift { (anchor, anchor) } else { (from, to) });
    }
    // A drag that was pressed beside the text, on a rule or at a gap, only puts the caret.
    let Some((start, end)) = f.from else {
        f.editor.select(to, to);
        return follow(tx, target, false);
    };
    let (anchor, head) = if from < start {
        (end, from)
    } else {
        (start, to.max(end))
    };
    f.editor.select(anchor, head);
    follow(tx, target, false);
}

/// The presses and drags that pick cells, as prosemirror-tables takes them: a drag from one
/// cell into another, ⇧ with a press on another, and three presses in one.
fn cells_pointed(f: &mut Field, block: usize, down: Option<bool>) -> bool {
    let sel = f.editor.selection();
    let anchor = sel.anchor.block;
    let picked = sel.hold == Hold::Cells;
    let taken = match down {
        Some(true) if picked => {
            f.editor.pick_cells(anchor, block) || f.editor.pick_cells(anchor, anchor)
        }
        Some(true) => !f.same_cell(anchor, block) && f.editor.pick_cells(anchor, block),
        Some(false) => f.pressed.2 >= 3 && f.editor.pick_cells(block, block),
        // Out of the table the last cell stays.
        None if picked => {
            f.editor.pick_cells(anchor, block);
            true
        }
        // Only a drag that was pressed in a cell picks them.
        None => f
            .pressed_on
            .is_some_and(|start| !f.same_cell(start, block) && f.editor.pick_cells(start, block)),
    };
    if taken && down.is_some() {
        let anchor = f.editor.selection().anchor;
        f.from = Some((anchor, anchor));
    }
    taken
}

/// A drag held past the page's top or foot scrolls it on: Rune only does inside the window.
fn drag_on<S: Writes>(tx: &mut Tx, target: Target<S>, [x, y]: [f32; 2]) {
    with_caret(tx, target, move |_, caret, tx| {
        let top = caret.window[1] - caret.viewport[1];
        let foot = top + caret.height;
        let step = if y < top {
            -DRAG_STEP
        } else if y > foot {
            DRAG_STEP
        } else {
            return;
        };
        let to = (caret.scroll + step).clamp(0., caret.max);
        tx.scroll_to_instant(page::SCROLL, 0., to);
        after_layout(tx, move |_: &mut S, _, tx| {
            select_to(tx, target, x, y.clamp(top + 1., foot - 1.), None);
        });
    });
}

#[cfg(test)]
#[path = "field_tests.rs"]
mod tests;
