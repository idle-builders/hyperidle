use crate::{
    State,
    app::Command,
    draft::{Record, Scope, new_key},
    reader::button,
    send::Receipt,
};
use rune::{Color, El, TextEdit, TextStyle, Tx, auto_grow, col, row, text, text_input};
use std::sync::mpsc::{self, Receiver};

const SAVE_FAILED: &str = "Could not save this message locally.";
const UNKNOWN: &str = "Delivery unknown. Your message may already have been sent.";
const CLEAR_FAILED: &str = "Message delivered. Could not clear the local record.";

#[derive(Default)]
pub struct Composer {
    scope: Option<Scope>,
    edit: TextEdit,
    pending: Option<Record>,
    checked: bool,
    delivered: bool,
    confirm_discard: bool,
    notice: Option<&'static str>,
}

pub struct Delivery {
    scope: Scope,
    record: Record,
    lookup: bool,
    response: Receiver<Receipt>,
}

pub fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.encode_utf16().count() <= 16_384
}

// The window owns every local record change. The HTTP worker only returns receipts.
impl State {
    pub fn open_composer(&mut self, thread: &str) {
        let Ok(session) = &self.status else { return };
        let scope = session.scope(thread);
        if self.composer.scope.as_ref() != Some(&scope) {
            self.composer = Composer::default();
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
            self.composer.scope = Some(scope);
        }
        self.reconcile_composer();
    }

    pub fn reconcile_composer(&mut self) {
        if self.reader.can_compose()
            && !self.composer.checked
            && let (Some(scope), Some(record)) = (&self.composer.scope, &self.composer.pending)
        {
            self.start_delivery(scope.clone(), record.clone(), true);
        }
    }

    pub fn suspend_composer(&mut self, next: &crate::app::Status) {
        let same = match next {
            Ok(session) if !session.user.is_empty() => {
                self.composer.scope.as_ref().is_some_and(|scope| {
                    scope.workspace == session.link.workspace && scope.user == session.user
                })
            }
            Err(message) => {
                *message != "Workspace identity changed. Close and reopen this window to reconnect."
            }
            _ => false,
        };
        if same {
            self.composer.checked = false;
            self.composer.confirm_discard = false;
        } else {
            self.composer = Composer::default();
        }
    }

    pub(crate) fn save_edit(&mut self) {
        let composer = &mut self.composer;
        if composer.edit.is_composing() || composer.pending.is_some() {
            return;
        }
        if let Some(scope) = &composer.scope {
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
    }

    fn can_send(&self) -> bool {
        self.reader.can_compose()
            && self.delivery.is_none()
            && self.composer.scope.is_some()
            && self.composer.pending.is_none()
            && !self.composer.edit.is_composing()
            && valid_text(&self.composer.edit.text)
    }

    fn submit_message(&mut self) {
        if !self.can_send() {
            return;
        }
        let composer = &mut self.composer;
        let scope = composer.scope.clone().unwrap();
        let Ok(key) = new_key() else {
            composer.notice = Some(SAVE_FAILED);
            return;
        };
        let record = Record {
            text: composer.edit.text.clone(),
            key: Some(key),
        };
        if scope.save(&self.profile, &record).is_err() {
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
        if self.delivery.is_some() || session.scope(&scope.thread) != scope {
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
            self.delivery = Some(Delivery {
                scope,
                record,
                lookup,
                response,
            });
        } else {
            self.composer.notice =
                Some("Connection unavailable. Reopen the conversation to check delivery.");
        }
    }

    fn retry_message(&mut self) {
        if self.reader.can_compose()
            && self.composer.checked
            && let (Some(scope), Some(record)) = (&self.composer.scope, &self.composer.pending)
        {
            self.composer.confirm_discard = false;
            self.start_delivery(scope.clone(), record.clone(), self.composer.delivered);
        }
    }

    fn discard_message(&mut self) {
        if !self.reader.can_compose() || self.delivery.is_some() || !self.composer.checked {
            return;
        }
        let composer = &mut self.composer;
        let Some(scope) = &composer.scope else { return };
        if !composer.confirm_discard {
            composer.confirm_discard = true;
            return;
        }
        if scope.clear(&self.profile).is_ok() {
            self.composer = Composer {
                scope: Some(scope.clone()),
                ..Composer::default()
            };
        } else {
            composer.notice = Some(SAVE_FAILED);
        }
    }

    pub fn poll_delivery(&mut self, tx: &mut Tx) -> bool {
        let Some(delivery) = &self.delivery else {
            return false;
        };
        let receipt = match delivery.response.try_recv() {
            Ok(receipt) => receipt,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Receipt::Unknown,
        };
        let Delivery {
            scope,
            record,
            lookup,
            ..
        } = self.delivery.take().unwrap();
        if !self
            .status
            .as_ref()
            .is_ok_and(|session| session.scope(&scope.thread) == scope)
        {
            return true;
        }
        let visible = self.composer.scope.as_ref() == Some(&scope)
            && self.composer.pending.as_ref() == Some(&record);
        if receipt == Receipt::Denied {
            let cleared = scope.clear(&self.profile).is_ok();
            if self.reader.is_thread(&scope.thread) {
                self.composer = Composer::default();
                if lookup {
                    self.suspend_reader();
                    tx.clear_text_selection();
                } else {
                    self.thread_denied(cleared);
                }
            }
            return true;
        }
        if scope.load(&self.profile).ok().flatten().as_ref() != Some(&record) {
            if visible {
                self.composer.notice = Some(SAVE_FAILED);
                self.composer.checked = true;
            }
            return true;
        }
        if visible && receipt == Receipt::Sent {
            self.composer.delivered = true;
        }
        let delivered = visible && self.composer.delivered || receipt == Receipt::Sent;
        let mut settled = false;
        let notice = if delivered {
            settled = scope.clear(&self.profile).is_ok();
            self.refresh_after_send(&scope.thread, !lookup && visible, tx);
            (!settled).then_some(CLEAR_FAILED)
        } else if let Receipt::Refused(message) = receipt {
            settled = scope
                .save(
                    &self.profile,
                    &Record {
                        text: record.text,
                        key: None,
                    },
                )
                .is_ok();
            Some(if settled { message } else { SAVE_FAILED })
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
                    self.composer.edit = TextEdit::default();
                }
                if self.reader.can_compose() {
                    tx.focus("message-draft", false);
                }
            } else if !lookup {
                self.reconcile_composer();
            }
        }
        true
    }
}

pub fn view(state: &State) -> El {
    let composer = &state.composer;
    let muted = Color::srgb(0x655e53);
    let mut panel = col().w_full().gap(5.);
    if composer.scope.is_some() && composer.pending.is_none() {
        let enabled = state.can_send();
        panel = panel
            .child(
                auto_grow(
                    text_input(&composer.edit, TextStyle::new(15., 400.))
                        .key("message-draft")
                        .label("Message")
                        .placeholder("Write a message…", muted)
                        .return_inserts_newline(true)
                        .indent_with_tab(false)
                        .on_edit_opt(|s: &mut State| {
                            (s.composer.scope.is_some() && s.composer.pending.is_none())
                                .then_some(&mut s.composer.edit)
                        })
                        .on_input_change(|s: &mut State, _| s.save_edit())
                        .on_submit(|s: &mut State, _| s.submit_message())
                        .color(Color::srgb(0x282622))
                        .w_full(),
                    2,
                    5,
                )
                .key("message-draft-scroll"),
            )
            .child(
                row().gap(8.).child(
                    button("send-message", "Send")
                        .focusable(enabled)
                        .disabled(!enabled)
                        .on_press(|s: &mut State| s.submit_message()),
                ),
            );
        if composer.edit.text.encode_utf16().count() > 16_384 {
            panel = panel.child(text("Message is too long.").color(muted));
        }
    } else if let Some(record) = &composer.pending {
        panel = panel.child(
            col()
                .h(44.)
                .w_full()
                .scroll(rune::ScrollSpec::default())
                .child(text(record.text.clone()).wrap().selectable(true)),
        );
        let busy = state
            .delivery
            .as_ref()
            .filter(|delivery| Some(&delivery.scope) == composer.scope.as_ref());
        if let Some(delivery) = busy {
            panel = panel.child(
                text(if delivery.lookup {
                    "Checking delivery…"
                } else {
                    "Sending…"
                })
                .color(muted),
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
                    .gap(8.)
                    .child(
                        button("retry-message", "Retry")
                            .disabled(state.delivery.is_some())
                            .on_press(|s: &mut State| s.retry_message()),
                    )
                    .child(
                        button("discard-message", label)
                            .disabled(state.delivery.is_some())
                            .on_press(|s: &mut State| s.discard_message()),
                    ),
            );
        }
    }
    if let Some(notice) = composer
        .confirm_discard
        .then_some(UNKNOWN)
        .or(composer.notice)
    {
        panel = panel.child(text(notice).color(muted).wrap());
    }
    panel
}
