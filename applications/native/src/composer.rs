pub mod mention;
mod speech;
use crate::design::compose::{self, CHAT_FORMATS, MessageBox};
use crate::design::content::js_space;
use crate::design::controls::FieldBinding;
use crate::design::controls::{Css, Kind, Size, btn, button};
use crate::design::marks::{AvatarSize, avatar};
use crate::design::surfaces::{self, PickerKey};
use crate::{
    State,
    app::Command,
    draft::{Record, Scope, new_key},
    send::Receipt,
};
use mention::Mentionable;
use rune::{El, InputCause, Key, KeyEvent, TextEdit, Tx, col, row, text};
#[cfg(target_os = "macos")]
pub(crate) use speech::speech_path;
use std::sync::mpsc::{self, Receiver};

const SAVE_FAILED: &str = "Could not save this message locally.";
const UNKNOWN: &str = "Delivery unknown. Your message may already have been sent.";
const CLEAR_FAILED: &str = "Message delivered. Could not clear the local record.";
pub(crate) const FIELD: &str = "message-draft";
/// What a first start's box holds.
const GREETING: &str = "@claude ";

/// What differs between the places a message is written (Composer.tsx's props).
#[derive(Clone, Copy)]
pub struct Place {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub picker_head: &'static str,
    /// What Return and Escape do in the picker.
    pub picker_keys: (&'static str, &'static str),
    /// Open with the picker showing everyone, before anything is typed.
    pub start_picking: bool,
}

/// Thread.tsx: the reply under a conversation.
impl Default for Place {
    fn default() -> Self {
        Self {
            label: "Reply",
            placeholder: "Reply, or @someone…",
            picker_head: "Hand to",
            picker_keys: ("hand off", "keep it"),
            start_picking: false,
        }
    }
}

/// Where the box writes: an existing conversation, or a new one not yet created.
#[derive(Default)]
enum Target {
    #[default]
    None,
    Thread {
        scope: Scope,
        /// The box holds what a first start put there, which is not the person's draft.
        greeted: bool,
    },
    /// Judge.tsx's overall comment: writes to `scope.thread`, keeps no draft on disk, and stays
    /// separate from the conversation's own box and from other rounds.
    Review { scope: Scope, review: String },
    New {
        scope: Scope,
        visit: u64,
        /// Why a new conversation did not start, as the page says it.
        problem: Option<String>,
        attempt: Option<crate::conversation::new::Attempt>,
    },
}

impl Target {
    fn scope(&self) -> Option<&Scope> {
        match self {
            Self::None => None,
            Self::Thread { scope, .. } | Self::Review { scope, .. } | Self::New { scope, .. } => {
                Some(scope)
            }
        }
    }

    /// Whether what is typed is kept on disk.
    fn persisted(&self) -> bool {
        matches!(self, Self::Thread { .. })
    }
}

#[derive(Default)]
pub struct Composer {
    capture: Option<speech::Capture>,
    speech_problem: Option<String>,
    #[cfg(test)]
    test_helper: Option<std::path::PathBuf>,
    target: Target,
    place: Place,
    edit: TextEdit,
    pending: Option<Record>,
    /// The `@` Escape closed the picker for.
    closed_at: Option<usize>,
    /// The picker's chosen row.
    active: usize,
    /// The text after the person's last change, which an undo is told apart from.
    last_text: String,
    /// The picker shows everyone without an `@` typed.
    opening: bool,
    checked: bool,
    delivered: bool,
    confirm_discard: bool,
    notice: Option<&'static str>,
}

impl Composer {
    #[cfg(target_os = "macos")]
    pub(crate) fn unsaved(&self) -> bool {
        self.edit.is_composing() || self.notice == Some(SAVE_FAILED)
    }

    pub(crate) fn stop_recording(&mut self) {
        self.capture = None;
    }

    pub(crate) fn recording(&self) -> bool {
        self.capture.is_some()
    }

    pub(crate) fn text(&self) -> &str {
        &self.edit.text
    }

    pub(crate) fn scope(&self) -> Option<&Scope> {
        self.target.scope()
    }

    /// Whether it has a place to write into.
    pub(crate) fn is_open(&self) -> bool {
        self.target.scope().is_some()
    }

    pub(crate) fn starts(&self) -> bool {
        matches!(self.target, Target::New { .. })
    }

    pub(crate) fn is_any_review(&self) -> bool {
        matches!(self.target, Target::Review { .. })
    }

    pub(crate) fn is_review(&self, thread: &str, review: &str) -> bool {
        matches!(
            &self.target,
            Target::Review { scope, review: open } if scope.thread == thread && open == review
        )
    }

    pub(crate) fn new_visit(&self) -> Option<u64> {
        match &self.target {
            Target::New { visit, .. } => Some(*visit),
            _ => None,
        }
    }

    pub(crate) fn new_problem(&self) -> Option<&str> {
        match &self.target {
            Target::New { problem, .. } => problem.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn set_new_problem(&mut self, words: Option<String>) {
        if let Target::New { problem, .. } = &mut self.target {
            *problem = words;
        }
    }

    pub(crate) fn new_attempt(&self) -> Option<&crate::conversation::new::Attempt> {
        match &self.target {
            Target::New { attempt, .. } => attempt.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn set_new_attempt(&mut self, next: Option<crate::conversation::new::Attempt>) {
        if let Target::New { attempt, .. } = &mut self.target {
            *attempt = next;
        }
    }

    #[cfg(test)]
    pub(crate) fn edit_range(&self) -> (usize, usize) {
        self.edit.range()
    }

    #[cfg(test)]
    pub(crate) fn draft_text(&self) -> &str {
        &self.edit.text
    }

    #[cfg(test)]
    pub(crate) fn edit(&self) -> &TextEdit {
        &self.edit
    }

    #[cfg(test)]
    pub(crate) fn edit_mut(&mut self) -> &mut TextEdit {
        &mut self.edit
    }

    #[cfg(test)]
    pub(crate) fn set_test_scope(&mut self, scope: Scope) {
        self.target = Target::Thread {
            scope,
            greeted: false,
        };
    }

    #[cfg(test)]
    pub(crate) fn set_test_helper(&mut self, path: std::path::PathBuf) {
        self.test_helper = Some(path);
    }

    /// The `@` being typed, unless its picker was closed.
    fn typed(&self) -> Option<(usize, &str)> {
        mention::typed_mention(&self.edit.text, self.edit.range().0)
            .filter(|(at, _)| self.closed_at != Some(*at))
    }

    /// What the picker is asked for.
    fn query(&self) -> Option<&str> {
        self.typed()
            .map(|(_, query)| query)
            .or_else(|| self.opening.then_some(""))
    }
}

impl State {
    /// Who the picker offers now; none while it is closed.
    fn mention_options(&self) -> Vec<Mentionable> {
        match self.composer.query() {
            Some(query) => mention::matching(self.mentionables(), query),
            None => Vec::new(),
        }
    }

    /// Everyone who can be @mentioned, and the agent programs.
    pub(crate) fn mentionables(&self) -> Vec<Mentionable> {
        let (Ok(session), Some(sidebar)) = (&self.status, &self.sidebar) else {
            return Vec::new();
        };
        let Some(people) = sidebar.data.people() else {
            return Vec::new();
        };
        mention::mentionables(people, &session.user)
    }

    fn pick_mention(&mut self, name: &str, tx: &mut Tx) {
        let composer = &mut self.composer;
        let caret = composer.edit.range().0;
        let typed = composer.typed().map(|(at, _)| at);
        let from = typed.unwrap_or(caret);
        let inside = composer.edit.text[..from]
            .chars()
            .next_back()
            .is_some_and(|c| !js_space(c));
        let lead = if typed.is_none() && inside { " " } else { "" };
        composer.edit.set_selection(from, caret);
        composer.edit.insert(&format!("{lead}@{name} "));
        composer.edit.clear_history();
        composer.active = 0;
        composer.closed_at = Some(from + lead.len());
        composer.opening = false;
        self.save_edit();
        tx.focus(FIELD, false);
    }

    /// The person typed, pasted, cut or undid something.
    fn typed_in_box(&mut self, cause: Option<InputCause>) {
        let composer = &mut self.composer;
        textarea_edit(&mut composer.edit, &composer.last_text, cause);
        composer.last_text.clone_from(&composer.edit.text);
        composer.active = 0;
        composer.opening = false;
        // Escape closes the picker for that one `@`; once it is gone, a new one opens it again.
        if mention::typed_mention(&composer.edit.text, composer.edit.range().0).is_none() {
            composer.closed_at = None;
        }
        self.save_edit();
    }

    /// The keys of the box: the open picker's first, then Return, which sends.
    fn box_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.unknown_delivery() {
            return false;
        }
        let sends = event.key == Key::Enter && !event.mods.shift;
        if self.composer.edit.is_composing() {
            return false;
        }
        let options = self.mention_options();
        match surfaces::picker_key(&event.key, self.composer.active, options.len(), true) {
            Some(PickerKey::Choose(next)) => self.composer.active = next,
            Some(PickerKey::Pick(at)) => self.pick_mention(&options[at].name, tx),
            Some(PickerKey::Close) => {
                let composer = &mut self.composer;
                composer.closed_at = composer.typed().map(|(at, _)| at);
                composer.opening = false;
            }
            None if sends => self.submit_message(),
            None if event.key == Key::Escape => return true,
            None => return self.composer.capture.is_none() && self.textarea_key(event),
        }
        true
    }

    /// Where a Mac textarea moves or deletes differently from Rune's field. Returns whether the
    /// key is used up; a move only sets where Rune starts from.
    fn textarea_key(&mut self, event: &KeyEvent) -> bool {
        let edit = &mut self.composer.edit;
        let (from, to) = edit.range();
        let mods = event.mods;
        let control = |letter: &str| {
            mods.ctrl && !mods.cmd && !mods.alt && matches!(&event.key, Key::Text(t) if t == letter)
        };
        // Chromium drops the insert command in Control+O, leaving only moveBackward.
        if control("o") {
            let at = if from == to {
                rune::edit::prev_char(&edit.text, from)
            } else {
                from
            };
            edit.set_selection(at, at);
            return true;
        }
        if mods.cmd && event.key == Key::Delete {
            return true;
        }
        if control("t") && from == to {
            transpose(edit);
            self.typed_in_box(Some(InputCause::Typed));
            return true;
        }
        let line = |i: usize| edit.text.as_bytes().get(i) == Some(&b'\n');
        let back = event.key == Key::Backspace;
        if (back || event.key == Key::Delete) && (mods.alt || mods.cmd) && from == to {
            // At a line's edge only the line break goes.
            let gone = if back {
                from.checked_sub(1)
            } else {
                Some(from)
            };
            let Some(at) = gone.filter(|&at| line(at)) else {
                return false;
            };
            edit.set_selection(at, at + 1);
            edit.insert("");
            self.typed_in_box(Some(InputCause::Delete));
            return true;
        }
        // A word move does not cross a line's edge: Left stays, Right goes to the next line.
        let focus = edit.focus;
        if mods.alt && event.key == Key::Left && focus.checked_sub(1).is_some_and(line) {
            return true;
        }
        if mods.alt && event.key == Key::Right && line(focus) {
            let anchor = if mods.shift { edit.anchor } else { focus + 1 };
            edit.set_selection(anchor, focus + 1);
            return true;
        }
        // Shift+Home and Shift+End pick up to the document's ends, not the line's.
        if mods.shift && !mods.cmd && matches!(event.key, Key::Home | Key::End) {
            let to_end = event.key == Key::End;
            let anchor = if to_end { from } else { to };
            let end = if to_end { edit.text.len() } else { 0 };
            edit.set_selection(anchor, end);
            return true;
        }
        if from == to {
            return false;
        }
        let forwards = match &event.key {
            Key::Right | Key::Down if mods.cmd => Some(true),
            Key::Left | Key::Up if mods.cmd => Some(false),
            _ if control("e") => Some(true),
            _ if control("a") => Some(false),
            _ => None,
        };
        // With Shift, a move to a line's or the text's end keeps the far end of what is picked.
        if mods.shift {
            if let Some(forwards) = forwards {
                let (anchor, focus) = if forwards { (from, to) } else { (to, from) };
                edit.set_selection(anchor, focus);
            }
            return false;
        }
        // Without it, a move starts from one end of what is picked, not on it.
        let at = match &event.key {
            Key::Left | Key::Right if mods.alt => Some(focus),
            Key::Right if mods.cmd => Some(focus),
            Key::Down | Key::End => Some(to),
            Key::Home => Some(from),
            _ if control("n") => Some(to),
            _ => forwards.map(|forwards| if forwards { to } else { from }),
        };
        if let Some(at) = at {
            edit.set_selection(at, at);
        }
        false
    }

    fn delivery_for(&self, scope: &Scope) -> Option<&Delivery> {
        self.deliveries.iter().find(|d| d.scope == *scope)
    }

    /// What is on its way from this conversation.
    fn current_delivery(&self) -> Option<&Delivery> {
        self.delivery_for(self.composer.scope()?)
    }

    /// A message was sent off and its fate is not known: only then is the saved copy shown.
    fn unknown_delivery(&self) -> bool {
        self.composer.pending.is_some()
            && (self.composer.checked || !self.current_delivery().is_some_and(|d| !d.lookup))
    }
}

/// What the old textarea does to its text and undo steps that Rune's field does not.
fn textarea_edit(edit: &mut TextEdit, before: &str, cause: Option<InputCause>) {
    match cause {
        // Undoing a deletion picks what came back.
        Some(InputCause::Undo) => {
            let (from, to) = edit.range();
            let back = edit.text.len().saturating_sub(before.len());
            if back > 0 && from == to {
                let without = |a: usize| {
                    (edit.text.get(..a))
                        .zip(edit.text.get(a + back..))
                        .is_some_and(|(head, tail)| before.strip_prefix(head) == Some(tail))
                };
                if let Some(a) = [from.checked_sub(back), Some(from)]
                    .into_iter()
                    .flatten()
                    .find(|a| without(*a))
                {
                    edit.set_selection(a, a + back);
                }
            }
        }
        Some(InputCause::Redo) => {}
        _ => {
            // A textarea's value has no carriage returns.
            if edit.text.contains('\r') {
                let caret = edit.text[..edit.range().0].replace("\r\n", "\n").len();
                let text = edit.text.replace("\r\n", "\n").replace('\r', "\n");
                edit.amend_text(text);
                edit.set_selection(caret, caret);
            }
            // React writes defaultValue after each change. In Chrome only the first two
            // letters typed into an empty box share an undo step.
            if cause != Some(InputCause::Typed) || !before.is_empty() {
                edit.break_history_group();
            }
        }
    }
}

/// Control+T in a Mac textarea: the two letters around the caret change places.
fn transpose(edit: &mut TextEdit) {
    let caret = edit.range().0;
    let text = &edit.text;
    let end = if text[caret..].is_empty() || text[caret..].starts_with('\n') {
        caret
    } else {
        rune::edit::next_char(text, caret)
    };
    let mid = rune::edit::prev_char(text, end);
    let start = rune::edit::prev_char(text, mid);
    let pair = &text[start..end];
    // Chromium exchanges exactly two UTF-16 units, never part of a grapheme.
    if start == mid || pair.contains('\n') || pair.encode_utf16().count() != 2 {
        return;
    }
    let swapped = format!("{}{}", &text[mid..end], &text[start..mid]);
    edit.set_selection(start, end);
    edit.insert(&swapped);
}

/// A message going out, or being looked up: at most one per conversation.
pub struct Delivery {
    scope: Scope,
    record: Record,
    lookup: bool,
    /// Its draft is kept on disk.
    persisted: bool,
    response: Receiver<Receipt>,
}

/// Which page on screen currently holds the reply box, and which thread it writes to.
pub(crate) enum BoxPage<'a> {
    Conversation(&'a str),
    New,
    Task(&'a str),
    Review(&'a str),
}

// The window owns every local record change. The HTTP worker only returns receipts.
impl State {
    pub(crate) fn box_page(&self) -> Option<BoxPage<'_>> {
        if self.find.active {
            return None;
        }
        match self.navigation.destination {
            crate::navigation::Destination::Home => {
                if let Some(review) = &self.navigation.review {
                    review.has_box().then(|| BoxPage::Review(&review.thread))
                } else if self.on_new_page() {
                    Some(BoxPage::New)
                } else {
                    self.reader
                        .thread_id()
                        .filter(|_| self.reader.can_compose())
                        .map(BoxPage::Conversation)
                }
            }
            crate::navigation::Destination::Work => {
                self.navigation.work.reply_thread().map(BoxPage::Task)
            }
            _ => None,
        }
    }

    pub fn open_composer(&mut self, thread: &str) {
        self.open_composer_in(thread, Place::default());
    }

    pub(crate) fn open_composer_in(&mut self, thread: &str, place: Place) {
        let Ok(session) = &self.status else { return };
        let scope = session.scope(thread);
        if !matches!(&self.composer.target, Target::Thread { scope: open, .. } if open == &scope) {
            if !self.composer.starts() {
                self.save_edit();
            }
            self.composer = Composer {
                place,
                opening: place.start_picking,
                ..Composer::default()
            };
            match scope.load(&self.profile) {
                Ok(Some(record)) => {
                    self.composer.edit = TextEdit::new(record.text.clone());
                    if record.key.is_some() {
                        self.composer.pending = Some(record);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    self.composer.notice =
                        Some(if error.kind() == std::io::ErrorKind::InvalidData {
                            "Unreadable draft was moved aside in the local profile."
                        } else {
                            "Could not load the local draft. Reopen the conversation to try again."
                        });
                    if error.kind() != std::io::ErrorKind::InvalidData {
                        return;
                    }
                }
            }
            self.composer.target = Target::Thread {
                scope,
                greeted: false,
            };
        }
        self.reconcile_composer();
    }

    /// Opens the overall-comment box on a review: starts empty, writes no draft to disk, and
    /// never shares text with the conversation's own reply box or another round.
    pub(crate) fn open_review_composer(&mut self, thread: &str, review: &str, place: Place) {
        let Ok(session) = &self.status else { return };
        let scope = session.scope(thread);
        if matches!(
            &self.composer.target,
            Target::Review {
                scope: open_scope,
                review: open_review,
            } if open_scope == &scope && open_review == review
        ) {
            return;
        }
        if !self.composer.starts() {
            self.save_edit();
        }
        self.composer = Composer {
            place,
            opening: place.start_picking,
            target: Target::Review {
                scope,
                review: review.to_owned(),
            },
            ..Composer::default()
        };
    }

    /// Opens the box for a conversation not yet created (no disk draft).
    pub(crate) fn open_new_composer(&mut self, place: Place, visit: u64) {
        let Ok(session) = &self.status else { return };
        self.composer = Composer {
            place,
            opening: place.start_picking,
            target: Target::New {
                scope: session.scope(""),
                visit,
                problem: None,
                attempt: None,
            },
            ..Composer::default()
        };
    }

    /// Whether `thread`'s reply box is on the page currently on screen and has been read.
    fn stands(&self, thread: &str) -> bool {
        matches!(
            self.box_page(),
            Some(BoxPage::Conversation(open) | BoxPage::Task(open) | BoxPage::Review(open))
                if open == thread
        )
    }

    /// Whether the box on screen is one that has been read.
    fn box_stands(&self) -> bool {
        self.composer
            .scope()
            .is_some_and(|s| self.stands(&s.thread))
    }

    pub fn reconcile_composer(&mut self) {
        if self.box_stands()
            && !self.composer.checked
            && let Some(scope) = self.composer.target.scope().cloned()
            && let Some(record) = self.composer.pending.clone()
        {
            self.start_delivery(scope, record, true);
        }
    }

    pub fn suspend_composer(&mut self) {
        self.composer = Composer::default();
    }

    pub(crate) fn save_edit(&mut self) {
        let composer = &mut self.composer;
        if composer.edit.is_composing() || composer.pending.is_some() {
            return;
        }
        let Target::Thread { scope, greeted } = &mut composer.target else {
            return;
        };
        *greeted &= composer.edit.text == GREETING;
        if *greeted {
            return;
        }
        let record = Record {
            text: composer.edit.text.clone(),
            key: None,
        };
        let result = if record.text.is_empty() {
            scope.clear(&self.profile)
        } else {
            scope.save(&self.profile, &record)
        };
        composer.notice = result.err().map(|_| SAVE_FAILED);
    }

    /// Whether Send can be pressed.
    fn can_send(&self) -> bool {
        self.composer.capture.is_none()
            && self.current_delivery().is_none()
            && self.composer.is_open()
            && self.composer.pending.is_none()
            && !(self.composer.starts() && self.navigation.places.starting.is_some())
            && !self.composer.edit.text.trim_matches(js_space).is_empty()
    }

    /// Thread.tsx `ThreadPage` with `firstStart`: the loaded, empty conversation offers an agent.
    pub(crate) fn greet(&mut self) -> bool {
        let composer = &mut self.composer;
        if let Target::Thread { greeted, .. } = &mut composer.target
            && composer.edit.text.is_empty()
        {
            composer.edit = TextEdit::new(GREETING);
            composer.edit.set_selection(GREETING.len(), GREETING.len());
            *greeted = true;
            return true;
        }
        false
    }

    pub(crate) fn submit_message(&mut self) {
        if !self.can_send() || self.composer.edit.is_composing() {
            return;
        }
        if self.composer.starts() {
            return self.start_conversation();
        }
        let persisted = self.composer.target.persisted();
        let composer = &mut self.composer;
        let scope = composer.scope().cloned().unwrap();
        let Ok(key) = new_key() else {
            composer.notice = Some(SAVE_FAILED);
            return;
        };
        let record = Record {
            text: composer.edit.text.trim_matches(js_space).to_owned(),
            key: Some(key),
        };
        if persisted && scope.save(&self.profile, &record).is_err() {
            composer.notice = Some(SAVE_FAILED);
            return;
        }
        composer.pending = Some(record.clone());
        composer.notice = None;
        self.start_delivery(scope, record, false);
    }

    fn start_delivery(&mut self, scope: Scope, record: Record, lookup: bool) {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return;
        };
        if self.delivery_for(&scope).is_some() || session.scope(&scope.thread) != scope {
            return;
        }
        let (reply, response) = mpsc::channel();
        if commands
            .send(Command::Deliver(
                session.clone(),
                scope.clone(),
                record.clone(),
                lookup,
                reply,
            ))
            .is_ok()
        {
            self.deliveries.push(Delivery {
                scope,
                record,
                lookup,
                persisted: self.composer.target.persisted(),
                response,
            });
        } else {
            self.composer.notice =
                Some("Connection unavailable. Reopen the conversation to check delivery.");
        }
    }

    fn retry_message(&mut self) {
        if self.box_stands()
            && self.composer.checked
            && let Some(scope) = self.composer.target.scope().cloned()
            && let Some(record) = self.composer.pending.clone()
        {
            self.composer.confirm_discard = false;
            self.start_delivery(scope, record, self.composer.delivered);
        }
    }

    fn discard_message(&mut self) {
        if !self.box_stands() || self.current_delivery().is_some() || !self.composer.checked {
            return;
        }
        let composer = &mut self.composer;
        if !composer.confirm_discard {
            composer.confirm_discard = true;
            return;
        }
        let place = composer.place;
        match &composer.target {
            Target::Thread { scope, .. } => {
                if scope.clear(&self.profile).is_ok() {
                    self.composer = Composer {
                        target: Target::Thread {
                            scope: scope.clone(),
                            greeted: false,
                        },
                        place,
                        ..Composer::default()
                    };
                } else {
                    composer.notice = Some(SAVE_FAILED);
                }
            }
            Target::Review { scope, review } => {
                self.composer = Composer {
                    target: Target::Review {
                        scope: scope.clone(),
                        review: review.clone(),
                    },
                    place,
                    ..Composer::default()
                };
            }
            _ => {}
        }
    }

    /// Says why a reply did not go, on the page its box stands on.
    fn say_reply(&mut self, thread: &str, problem: Option<String>) {
        match self.box_page() {
            Some(BoxPage::Task(open)) if open == thread => self.navigation.work.say_reply(problem),
            Some(BoxPage::Conversation(open)) if open == thread => self.reader.problem = problem,
            Some(BoxPage::Review(open)) if open == thread => {
                if let Some(review) = &mut self.navigation.review {
                    review.problem = problem;
                }
            }
            _ => {}
        }
    }

    pub fn poll_delivery(&mut self, tx: &mut Tx) -> bool {
        let mut finished = false;
        for delivery in std::mem::take(&mut self.deliveries) {
            let receipt = match delivery.response.try_recv() {
                Ok(receipt) => receipt,
                Err(mpsc::TryRecvError::Empty) => {
                    self.deliveries.push(delivery);
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => Receipt::Unknown,
            };
            self.finish_delivery(delivery, receipt, tx);
            finished = true;
        }
        finished
    }

    fn finish_delivery(&mut self, delivery: Delivery, receipt: Receipt, tx: &mut Tx) {
        let Delivery {
            scope,
            record,
            lookup,
            persisted,
            ..
        } = delivery;
        if !self
            .status
            .as_ref()
            .is_ok_and(|session| session.scope(&scope.thread) == scope)
        {
            return;
        }
        let visible = self.composer.scope() == Some(&scope)
            && !self.composer.starts()
            && self.composer.target.persisted() == persisted
            && self.composer.pending.as_ref() == Some(&record);
        let had_saved_copy = visible && (lookup || self.composer.checked);
        if receipt == Receipt::Denied {
            let cleared = !persisted || scope.clear(&self.profile).is_ok();
            if self.composer.scope() == Some(&scope)
                && self.composer.target.persisted() == persisted
            {
                self.composer = Composer {
                    target: std::mem::take(&mut self.composer.target),
                    place: self.composer.place,
                    notice: (!cleared).then_some(SAVE_FAILED),
                    ..Composer::default()
                };
                // A conversation that is gone says so itself.
                self.refresh_after_send(&scope.thread);
            }
            return;
        }
        if persisted && scope.load(&self.profile).ok().flatten().as_ref() != Some(&record) {
            if visible {
                self.composer.notice = Some(SAVE_FAILED);
                self.composer.checked = true;
            }
            return;
        }
        if visible && receipt == Receipt::Sent {
            self.composer.delivered = true;
        }
        let delivered = visible && self.composer.delivered || receipt == Receipt::Sent;
        let mut settled = false;
        let notice = if delivered {
            settled = !persisted || scope.clear(&self.profile).is_ok();
            if visible {
                self.say_reply(&scope.thread, None);
            }
            self.refresh_after_send(&scope.thread);
            (!settled).then_some(CLEAR_FAILED)
        } else if let Receipt::Refused(reason) = receipt {
            let text = if visible {
                self.composer.edit.text.clone()
            } else {
                record.text
            };
            settled = !persisted
                || scope
                    .save(&self.profile, &Record { text, key: None })
                    .is_ok();
            if visible {
                self.say_reply(&scope.thread, Some(reason));
            }
            (!settled).then_some(SAVE_FAILED)
        } else {
            Some(UNKNOWN)
        };
        if visible {
            self.composer.notice = notice;
            self.composer.checked = lookup || delivered;
            if settled {
                self.composer.pending = None;
                if delivered {
                    self.composer.delivered = false;
                    self.composer.edit.replace_text("");
                    self.composer.last_text.clear();
                    self.composer.closed_at = None;
                    self.composer.active = 0;
                }
                // The saved copy took the box's place, and its focus with it.
                if had_saved_copy && self.stands(&scope.thread) {
                    tx.focus(FIELD, false);
                }
            } else if !lookup {
                self.reconcile_composer();
            }
        }
    }
}

/// Composer.tsx: the box a message is written in. While a sent message's fate is unknown,
/// its saved copy stands there instead.
pub fn view(state: &State) -> El {
    view_in(state, state.composer.place.placeholder)
}

/// [`view`] with words of the page's own in the empty box.
pub(crate) fn view_in(state: &State, placeholder: &str) -> El {
    let composer = &state.composer;
    let t = crate::design::theme();
    let problem = composer
        .confirm_discard
        .then_some(UNKNOWN)
        .or(composer.notice);
    if let Some(record) = composer
        .pending
        .as_ref()
        .filter(|_| composer.is_open() && state.unknown_delivery())
    {
        let mut panel = col().w_full().gap(t.sp_1).child(
            col()
                .h(44.)
                .w_full()
                .scroll(rune::ScrollSpec::default())
                .child(text(record.text.clone()).wrap().select_text()),
        );
        let busy = state.current_delivery();
        if let Some(delivery) = busy {
            panel = panel.child(
                text(if delivery.lookup {
                    "Checking delivery…"
                } else {
                    "Sending…"
                })
                .color(t.ink_3),
            );
        } else if composer.delivered {
            panel = panel.child(
                button("retry-clear", "Check delivery").on_press(|s: &mut State| s.retry_message()),
            );
        } else if composer.checked {
            let label = if composer.confirm_discard {
                "Discard local copy"
            } else {
                "Discard…"
            };
            panel = panel.child(
                row()
                    .gap(t.sp_2)
                    .child(
                        button("retry-message", "Retry")
                            .on_press(|s: &mut State| s.retry_message()),
                    )
                    .child(
                        button("discard-message", label)
                            .on_press(|s: &mut State| s.discard_message()),
                    ),
            );
        }
        return compose::composer([panel].into_iter().chain(problem.map(compose::problem)));
    }
    if !composer.is_open() {
        return col().w_full().children(problem.map(compose::problem));
    }

    let place = composer.place;
    let enabled = state.can_send();
    let bar = compose::format_bar(
        &CHAT_FORMATS,
        None,
        false,
        |s: &mut State, kind, tx: &mut Tx| {
            if !s.composer.is_open() || s.composer.edit.is_composing() {
                return;
            }
            compose::apply_format(&mut s.composer.edit, kind);
            s.composer.edit.clear_history();
            s.composer.closed_at = None;
            s.composer.active = 0;
            s.save_edit();
            tx.focus(FIELD, false);
        },
    );
    let field = compose::message_field(&composer.edit, FIELD, place.label, placeholder)
        .read_only(composer.capture.is_some())
        .bind_field(|s: &mut State| {
            (s.composer.is_open() && !s.unknown_delivery()).then_some(&mut s.composer.edit)
        })
        .on_key_preview(|s: &mut State, event, tx| s.box_key(event, tx))
        .on_input_change(|s: &mut State, tx| s.typed_in_box(tx.input_cause()));
    let send = btn(Kind::Accent, Size::Composer, "send-message", "Send")
        .focusable(enabled)
        .on_press(|s: &mut State| s.submit_message());
    let send = send.off(!enabled);

    let options = state.mention_options();
    let picker = (!options.is_empty()).then(|| {
        let chosen = composer.active.min(options.len() - 1);
        let rows = options.into_iter().enumerate().map(|(i, m)| {
            let mark = avatar(m.face, &m.initials, AvatarSize::Message);
            let key = format!("mention-{}", m.id);
            surfaces::picker_row(key, i == chosen, mark, &m.name, &m.what, m.load)
                .on_press(move |s: &mut State, tx: &mut Tx| s.pick_mention(&m.name, tx))
        });
        surfaces::picker(place.picker_head, rows, Some(place.picker_keys), false)
    });
    let speech = composer
        .speech_problem
        .as_ref()
        .map(|said| compose::problem(said).key("speech-problem"));
    compose::message_box(
        FIELD,
        MessageBox {
            field,
            bar,
            record: speech::record_button(state),
            send,
            above: picker.into_iter().collect(),
            problem: speech
                .into_iter()
                .chain(problem.map(compose::problem))
                .collect(),
        },
    )
}
