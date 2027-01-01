//! Think.tsx's proposed changes: the `ChangeBox` of a message, the change typed with a comment or
//! a reply, and what `Apply` and `Dismiss` do.

use super::*;
use crate::comments::{Change, Line};
use crate::design::controls::FieldBinding;

/// Think.tsx's words where the text a change is for is not there any more.
const TEXT_GONE: &str =
    "The text this change is for has changed since. Propose it again on the new text.";
const DID_NOT_WORK: &str = "That did not work.";

impl Margin {
    /// The words the open comment, or the one being written, covers as they stand.
    fn covered(&self) -> Option<&str> {
        let front = self.front.as_deref()?;
        let place = if front == NEW {
            &self.front_place
        } else {
            self.region(self.comments.iter().position(|c| c.id == front)?)?
        };
        Some(&self.spelled[place.range.clone()?])
    }

    /// What was typed for the covered words, when it differs from them.
    pub(super) fn replacement(&self) -> Option<&str> {
        let to = &self.to.as_ref()?.text;
        (self.covered() != Some(to)).then_some(to)
    }
}

/// `± Propose a change`, where there are words to change.
pub(super) fn offer(m: &Margin, used: bool, reply: bool) -> Option<El> {
    if !used || m.to.is_some() || m.covered().is_none_or(str::is_empty) {
        return None;
    }
    let link = look::link("comment-propose", "± Propose a change")
        .keeps_text_selection()
        .preserve_focus_on_press(true)
        .on_press(|s: &mut State, _: &mut Tx| {
            if let Some(m) = margin(s)
                && let Some(covered) = m.covered()
            {
                let mut typed = TextEdit::default();
                typed.replace_text(covered.to_owned());
                typed.set_caret(typed.text.len());
                m.to = Some(typed);
            }
        });
    // Leaving an empty reply box takes this away, so Tab must not come to it (the old
    // browser goes on to the next card).
    Some(if reply && m.say.text.is_empty() {
        link.tab_index(-1)
    } else {
        link
    })
}

/// The change being proposed: the covered words going, and what comes typed into its line.
pub(super) fn draft(m: &Margin) -> Option<El> {
    let to = m.to.as_ref()?;
    let remove = look::change_remove().on_press(|s: &mut State, _: &mut Tx| {
        if let Some(m) = margin(s) {
            m.to = None;
        }
    });
    let mut parts = vec![look::change_head(Some(remove))];
    let covered = m.covered().into_iter().flat_map(|c| c.split('\n'));
    parts.extend(covered.map(|line| look::line_out(&content::collapse_space(line))));
    parts.push(look::line_typed(to, |input| {
        crate::knowledge::beside_text(input)
            .bind_field(|s: &mut State| margin(s).and_then(|m| m.to.as_mut()))
            // The old line has no keys of its own: Escape and `⌘↵` do nothing in it.
            .on_key_preview(|_: &mut State, event: &rune::KeyEvent, _: &mut Tx| {
                let send = event.mods.cmd || event.mods.ctrl;
                matches!(event.key, rune::Key::Escape)
                    || matches!(event.key, rune::Key::Enter) && send
            })
    }));
    Some(look::change(false, parts).key("comment-change-draft"))
}

/// A message's change: its lines, then `Apply` and `Dismiss`, or who did which.
pub(super) fn posted(message: &str, change: &Change, people: &People) -> El {
    let mut parts = vec![look::change_head(None)];
    parts.extend(change.lines().into_iter().map(|(kind, line)| {
        let line = content::collapse_space(line);
        match kind {
            Line::Out => look::line_out(&line),
            Line::Same => look::line_same(&line),
            Line::In => look::line_in(&line),
        }
    }));
    let foot = match &change.settled {
        Some((applied, by)) => {
            let by = people.name(by);
            let said = if *applied {
                format!("✓ Applied by {by}")
            } else {
                format!("Dismissed by {by}")
            };
            look::change_foot([look::change_said(&said)])
        }
        None => {
            let button = |kind, key: &str, label, apply| {
                let message = message.to_owned();
                controls::btn(kind, Size::Change, format!("{key}-{message}"), label).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        if apply {
                            s.start_apply(&message, tx);
                        } else {
                            s.dismiss_change(&message);
                        }
                    },
                )
            };
            look::change_foot([
                button(Kind::Accent, "comment-apply", "Apply", true),
                button(Kind::Plain, "comment-dismiss", "Dismiss", false),
            ])
        }
    };
    parts.push(foot);
    let dismissed = matches!(change.settled, Some((false, _)));
    look::change(dismissed, parts)
}

/// What applying or dismissing came to.
pub(crate) struct Settled {
    /// The version and text the document was written with.
    pub written: Option<(u64, String)>,
    pub refused: Option<Refusal>,
    /// The thread answered, so it is read again.
    pub answered: bool,
    /// The message whose change it was.
    pub message: String,
}

/// `edit_document` when the change is applied, then `adjust_thread` `message.change`.
struct Settle {
    save: Option<Pending<Answer>>,
    edit: Option<(writing::Edit, String)>,
    thread: String,
    message: String,
}

impl Request for Settle {
    type Output = Settled;
    fn writes(&self) -> bool {
        true
    }
    fn run(mut self, client: &Client, session: &Session) -> navigation::Result<Settled> {
        // As with a comment: on leaving, the save that is still out goes first.
        if unsaved(&mut self.save) {
            return Err(navigation::UNSENT);
        }
        let mut done = Settled {
            written: None,
            refused: None,
            answered: false,
            message: self.message.clone(),
        };
        let state = if let Some((edit, body)) = self.edit {
            match edit.run(client, session)? {
                Some(Ok(version)) => done.written = Some((version, body)),
                Some(Err(why)) => {
                    done.refused = Some(why);
                    return Ok(done);
                }
                None => return Ok(done),
            }
            "applied"
        } else {
            "dismissed"
        };
        let message = object([("id", self.message.into()), ("change", state.into())]);
        let body = object([("id", self.thread.into()), ("message", message)]);
        // Nothing answering leaves the message as it was.
        if let Ok(answer) = Call("adjust_thread", body).run(client, session) {
            done.answered = true;
            done.refused = answer.err().map(|why| Refusal {
                why: why.unwrap_or_else(|| DID_NOT_WORK.to_owned()),
                stale: false,
                theirs: None,
            });
        }
        Ok(done)
    }
}

impl State {
    /// `Apply`: the document is saved first, then the change goes into it.
    fn start_apply(&mut self, message: &str, tx: &mut Tx) {
        let Some(m) = margin(self) else {
            return;
        };
        if m.deciding.is_some() || m.waits_for_save() {
            return;
        }
        m.apply = Some(message.to_owned());
        self.step_save();
        measure(self, tx);
    }

    fn dismiss_change(&mut self, message: &str) {
        let Some(m) = margin(self) else {
            return;
        };
        let (Some(thread), None) = (&m.thread, &m.deciding) else {
            return;
        };
        let settle = Settle {
            save: None,
            edit: None,
            thread: thread.id.clone(),
            message: message.to_owned(),
        };
        let pending = self.dispatch_call(settle);
        if let Some(m) = margin(self) {
            m.writing_change = false;
            m.deciding = pending;
        }
    }

    /// Finds the change's text in the document as it was saved and writes it over.
    pub(super) fn apply_change(&mut self, message: &str, save: Option<Pending<Answer>>) {
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        let m = &open.margin;
        let change = m
            .comments
            .iter()
            .flat_map(|c| &c.messages)
            .find(|said| said.id == message)
            .and_then(|said| said.change.as_ref());
        let (Some(change), Some(thread)) = (change, &m.thread) else {
            return;
        };
        let Some(body) = change.applied_to(&m.spelled) else {
            open.problem = Some(TEXT_GONE.to_owned());
            return;
        };
        let edit = writing::Edit {
            base: Arc::clone(&open.version),
            id: open.id.clone(),
            title: None,
            body: Some(body.clone()),
            publish: false,
        };
        let settle = Settle {
            save,
            edit: Some((edit, body)),
            thread: thread.id.clone(),
            message: message.to_owned(),
        };
        let pending = self.dispatch_call(settle);
        if let Some(open) = &mut self.navigation.knowledge.open {
            if pending.is_none() {
                open.problem = Some(navigation::UNSENT.into());
            }
            open.margin.writing_change = true;
            open.margin.deciding = pending;
        }
    }
}
