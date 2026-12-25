mod speech;
use crate::design::controls::{Css, accent, button};
use crate::{
    State,
    app::Command,
    conversation::{Failure, Member, Output, Request},
    draft::{Record, Scope, new_key},
    send::Receipt,
};
use rune::{
    Color, El, Key, KeyEvent, TextEdit, TextStyle, Tx, auto_grow, col, row, text, text_input,
};
#[cfg(target_os = "macos")]
pub(crate) use speech::speech_path;
use std::sync::mpsc::{self, Receiver};

const SAVE_FAILED: &str = "Could not save this message locally.";
const UNKNOWN: &str = "Delivery unknown. Your message may already have been sent.";
const CLEAR_FAILED: &str = "Message delivered. Could not clear the local record.";

#[derive(Default)]
pub struct Composer {
    capture: Option<speech::Capture>,
    speech_problem: Option<String>,
    #[cfg(test)]
    test_helper: Option<std::path::PathBuf>,
    scope: Option<Scope>,
    edit: TextEdit,
    pending: Option<Record>,
    mentions: Mentions,
    checked: bool,
    delivered: bool,
    confirm_discard: bool,
    notice: Option<&'static str>,
}

type SearchReply = Result<Output, Failure>;

#[derive(Default)]
struct Mentions {
    focused: bool,
    dismissed: Option<usize>,
    selected: usize,
    requested: String,
    pending: Option<Receiver<SearchReply>>,
    results: Option<Result<Vec<Member>, Failure>>,
}

impl Mentions {
    fn result(&self, query: &str) -> Option<&Result<Vec<Member>, Failure>> {
        (self.requested == query)
            .then_some(self.results.as_ref())
            .flatten()
    }
}

pub(super) fn mention_query(edit: &TextEdit) -> Option<(usize, &str)> {
    let (start, end) = edit.range();
    if start != end || edit.is_composing() {
        return None;
    }
    let before = &edit.text[..start];
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if !before[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
        || query.len() > 100
        || query.chars().any(char::is_control)
        || query.starts_with(char::is_whitespace)
        || query
            .chars()
            .zip(query.chars().skip(1))
            .any(|(a, b)| a.is_whitespace() && b.is_whitespace())
    {
        return None;
    }
    Some((at, query))
}

pub(super) fn insert_mention(edit: &mut TextEdit, at: usize, handle: &str) {
    edit.undo_group(|edit| {
        let (_, focus) = edit.range();
        let end = focus + usize::from(edit.text[focus..].starts_with(' '));
        edit.set_selection(at, end);
        edit.insert(&format!("@{handle} "));
    });
}

pub(super) fn format_text(edit: &mut TextEdit, kind: &str) -> bool {
    if edit.is_composing()
        || !matches!(
            kind,
            "bold" | "italic" | "link" | "code" | "list" | "quote" | "mention"
        )
    {
        return false;
    }
    edit.undo_group(|edit| {
        let (start, end) = edit.range();
        match kind {
            "bold" | "italic" => {
                let delim = if kind == "bold" { "**" } else { "*" };
                let selected = &edit.text[start..end];
                let value = format!("{delim}{selected}{delim}");
                edit.insert(&value);
                edit.set_selection(start + delim.len(), end + delim.len());
            }
            "link" => {
                let selected = &edit.text[start..end];
                let value = format!("[{selected}](https://)");
                let caret = if start == end {
                    start + 1
                } else {
                    start + value.len() - 1
                };
                edit.insert(&value);
                edit.set_selection(caret, caret);
            }
            "code" => {
                let selected = &edit.text[start..end];
                if selected.contains('\n') {
                    let lead = if start > 0 && !edit.text[..start].ends_with('\n') {
                        "\n"
                    } else {
                        ""
                    };
                    let trail = if end < edit.text.len() && !edit.text[end..].starts_with('\n') {
                        "\n"
                    } else {
                        ""
                    };
                    let value = format!("{lead}```\n{selected}\n```{trail}");
                    let inner = start + lead.len() + 4;
                    edit.insert(&value);
                    edit.set_selection(inner, inner + (end - start));
                } else {
                    let value = format!("`{selected}`");
                    edit.insert(&value);
                    edit.set_selection(start + 1, end + 1);
                }
            }
            "list" | "quote" => {
                let prefix = if kind == "list" { "- " } else { "> " };
                let line_start = edit.text[..start].rfind('\n').map_or(0, |i| i + 1);
                let span_end = if start < end && edit.text[..end].ends_with('\n') {
                    end - 1
                } else {
                    end
                };
                let block = &edit.text[line_start..span_end];
                let mut lines = 0usize;
                let value = block
                    .split('\n')
                    .map(|line| {
                        lines += 1;
                        format!("{prefix}{line}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let added = lines * prefix.len();
                edit.set_selection(line_start, span_end);
                edit.insert(&value);
                edit.set_selection(start + prefix.len(), end + added);
            }
            "mention" => {
                let gap = if start > 0
                    && !edit.text[..start]
                        .chars()
                        .next_back()
                        .is_some_and(char::is_whitespace)
                {
                    " "
                } else {
                    ""
                };
                let selected = &edit.text[start..end];
                let value = format!("{gap}@{selected}");
                edit.insert(&value);
            }
            _ => unreachable!(),
        }
    });
    true
}

fn format_shortcut(event: &KeyEvent) -> Option<&'static str> {
    let no_extra = !event.mods.alt
        && !event.mods.shift
        && if cfg!(any(target_os = "macos", target_os = "ios")) {
            !event.mods.ctrl
        } else {
            !event.mods.logo
        };
    if !no_extra {
        return None;
    }
    match &event.key {
        Key::Command('b') if event.mods.cmd || event.mods.is_empty() => Some("bold"),
        Key::Command('i') if event.mods.cmd || event.mods.is_empty() => Some("italic"),
        Key::Command('k') if event.mods.cmd || event.mods.is_empty() => Some("link"),
        Key::Text(k) if event.mods.cmd && k.eq_ignore_ascii_case("b") => Some("bold"),
        Key::Text(k) if event.mods.cmd && k.eq_ignore_ascii_case("i") => Some("italic"),
        Key::Text(k) if event.mods.cmd && k.eq_ignore_ascii_case("k") => Some("link"),
        _ => None,
    }
}

impl Composer {
    #[cfg(target_os = "macos")]
    pub(crate) fn unsaved(&self) -> bool {
        self.edit.is_composing() || self.notice == Some(SAVE_FAILED)
    }

    pub(crate) fn recording(&self) -> bool {
        self.capture.is_some()
    }
    #[cfg(test)]
    pub(crate) fn draft_text(&self) -> &str {
        &self.edit.text
    }

    pub(crate) fn can_focus_draft(&self) -> bool {
        self.scope.is_some() && self.pending.is_none() && self.capture.is_none()
    }

    fn active_mention(&self) -> Option<(usize, &str)> {
        if self.capture.is_some() {
            return None;
        }
        let (at, query) = mention_query(&self.edit)?;
        (self.pending.is_none() && self.mentions.dismissed != Some(at)).then_some((at, query))
    }
}

impl State {
    pub fn poll_mentions(&mut self, tx: &Tx) -> bool {
        let composer = &mut self.composer;
        if let Some(at) = composer.mentions.dismissed
            && composer.edit.text.as_bytes().get(at) != Some(&b'@')
        {
            composer.mentions.dismissed = None;
        }
        let focused = self.navigation.is_home()
            && tx.focus_within("message-draft-scroll")
            && self.reader.can_compose()
            && !self.reader.controls.open
            && !self.conversation.open
            && !self.find.active
            && !self.tasks.is_open()
            && !self.you.open;
        let mut changed = composer.mentions.focused != focused;
        composer.mentions.focused = focused;
        let query = if focused {
            composer
                .active_mention()
                .map(|(_, query)| query.trim().to_owned())
        } else {
            None
        };
        let mentions = &mut composer.mentions;
        if let Some(pending) = &mentions.pending {
            let result = match pending.try_recv() {
                Ok(Ok(Output::Members(members))) => Ok(members),
                Err(mpsc::TryRecvError::Empty) => return changed,
                _ => Err(Failure::Unavailable),
            };
            mentions.pending = None;
            mentions.selected = 0;
            mentions.results = Some(result);
            changed = true;
        }
        let query = query.unwrap_or_default();
        if query == mentions.requested {
            return changed;
        }
        mentions.selected = 0;
        mentions.requested = query.clone();
        mentions.results = None;
        if !query.is_empty() {
            if let (Ok(session), Some(commands)) = (&self.status, &self.commands)
                && !session.user.is_empty()
            {
                let (reply, response) = mpsc::channel();
                if commands
                    .send(Command::Conversation(
                        session.clone(),
                        Request::SearchMentions(query),
                        reply,
                    ))
                    .is_ok()
                {
                    mentions.pending = Some(response);
                } else {
                    mentions.results = Some(Err(Failure::Unavailable));
                }
            } else {
                mentions.results = Some(Err(Failure::Unavailable));
            }
        }
        true
    }

    fn mention_key(&mut self, event: &KeyEvent) -> bool {
        let composer = &mut self.composer;
        let Some((at, query)) = composer.active_mention() else {
            return false;
        };
        if event.mods.cmd
            || event.mods.ctrl
            || event.mods.alt
            || event.mods.shift
            || event.mods.logo
        {
            return false;
        }
        if event.key == Key::Escape {
            composer.mentions.dismissed = Some(at);
            composer.mentions.selected = 0;
            return true;
        }
        let Some(Ok(options)) = composer.mentions.result(query.trim()) else {
            return false;
        };
        if options.is_empty() {
            return false;
        }
        let selected = composer.mentions.selected.min(options.len() - 1);
        match event.key {
            Key::Down => composer.mentions.selected = (selected + 1) % options.len(),
            Key::Up => composer.mentions.selected = (selected + options.len() - 1) % options.len(),
            Key::Enter | Key::Tab => {
                insert_mention(&mut composer.edit, at, options[selected].mention_handle());
                composer.mentions.dismissed = Some(at);
                composer.mentions.selected = 0;
                self.save_edit();
            }
            _ => return false,
        }
        true
    }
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

    pub(crate) fn seed_question(&mut self, scope: Scope, question: String) {
        if self.composer.scope.as_ref() != Some(&scope)
            || self.composer.pending.is_some()
            || self.composer.capture.is_some()
        {
            return;
        }
        if self.composer.edit.text.is_empty() {
            self.composer.edit = TextEdit::new(question);
            self.save_edit();
            self.submit_message();
        } else if self.composer.edit.text == question {
            self.submit_message();
        }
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
        self.composer.capture = None;
        self.composer.speech_problem = None;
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
            self.composer.mentions = Mentions::default();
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
        if let Some(at) = composer.mentions.dismissed
            && mention_query(&composer.edit).is_none_or(|(current, _)| current != at)
        {
            composer.mentions.dismissed = None;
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
            && self.composer.capture.is_none()
            && self.delivery.is_none()
            && self.composer.scope.is_some()
            && self.composer.pending.is_none()
            && !self.composer.edit.is_composing()
            && valid_text(&self.composer.edit.text)
    }

    pub(crate) fn submit_message(&mut self) {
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
        composer.mentions = Mentions::default();
        composer.pending = Some(record.clone());
        composer.speech_problem = None;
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
                self.messages.reset();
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
                if self.navigation.is_home()
                    && self.reader.can_compose()
                    && !self.reader.controls.open
                    && !self.tasks.is_open()
                    && !self.conversation.open
                    && !self.find.active
                    && !self.you.open
                {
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
        let mut formats = row().gap(5.);
        for (kind, label) in [
            ("mention", "Mention"),
            ("link", "Link"),
            ("bold", "Bold"),
            ("italic", "Italic"),
            ("list", "List"),
            ("quote", "Quote"),
            ("code", "Code"),
        ] {
            formats = formats.child(button(format!("format-{kind}"), label).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    if s.composer.scope.is_none()
                        || s.composer.pending.is_some()
                        || s.composer.capture.is_some()
                    {
                        return;
                    }
                    if format_text(&mut s.composer.edit, kind) {
                        if kind == "mention" {
                            s.composer.mentions.dismissed = None;
                        }
                        s.save_edit();
                    }
                    tx.focus("message-draft", false);
                },
            ));
        }
        if composer.capture.is_none() {
            panel = panel.child(formats);
        }
        panel = panel
            .child(
                auto_grow(
                    text_input(&composer.edit, TextStyle::new(15., 400.))
                        .highlight()
                        .key("message-draft")
                        .label("Message")
                        .placeholder("Write a message…", muted)
                        .return_inserts_newline(true)
                        .indent_with_tab(false)
                        .on_edit_opt(|s: &mut State| {
                            (s.composer.scope.is_some()
                                && s.composer.pending.is_none()
                                && s.composer.capture.is_none())
                            .then_some(&mut s.composer.edit)
                        })
                        .on_key_preview(|s: &mut State, event, tx| {
                            if s.composer.scope.is_none()
                                || s.composer.pending.is_some()
                                || s.composer.capture.is_some()
                            {
                                return false;
                            }
                            if s.mention_key(event) {
                                return true;
                            }
                            if !s.composer.edit.is_composing()
                                && let Some(kind) = format_shortcut(event)
                            {
                                if !tx.key_repeat() && format_text(&mut s.composer.edit, kind) {
                                    s.save_edit();
                                }
                                return true;
                            }
                            false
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
                speech::controls(state, row().gap(8.)).child(
                    accent("send-message", "Send")
                        .focusable(enabled)
                        .off(!enabled)
                        .on_press(|s: &mut State| s.submit_message()),
                ),
            );
        if composer.mentions.focused
            && let Some((_, query)) = composer.active_mention()
        {
            let mentions = &composer.mentions;
            if let Some(Ok(options)) = mentions.result(query.trim())
                && !options.is_empty()
            {
                let selected = mentions.selected.min(options.len() - 1);
                let mut list = col().key("agent-mentions").gap(3.);
                for (index, member) in options.iter().enumerate() {
                    let marker = if index == selected { "› " } else { "  " };
                    list = list.child(
                        text(format!("{marker}{}", member.mention_label()))
                            .key(format!("agent-mention-{}", member.id)),
                    );
                }
                panel = panel.child(list);
            } else {
                let label = if query.trim().is_empty() {
                    "Type a name or program."
                } else {
                    match mentions.result(query.trim()) {
                        Some(Ok(_)) => "No matching people, agents, or programs.",
                        Some(Err(_)) => "Mention search unavailable.",
                        None => "Searching mentions…",
                    }
                };
                panel = panel.child(text(label).color(muted).key("agent-mention-status"));
            }
        }
        if composer.edit.text.encode_utf16().count() > 16_384 {
            panel = panel.child(text("Message is too long.").color(muted));
        }
        if let Some(reason) = &composer.speech_problem {
            panel = panel.child(
                text(reason.clone())
                    .color(muted)
                    .wrap()
                    .key("speech-problem"),
            );
        }
    } else if let Some(record) = &composer.pending {
        panel = panel.child(
            col()
                .h(44.)
                .w_full()
                .scroll(rune::ScrollSpec::default())
                .child(text(record.text.clone()).wrap().select_text()),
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
                            .off(state.delivery.is_some())
                            .on_press(|s: &mut State| s.retry_message()),
                    )
                    .child(
                        button("discard-message", label)
                            .off(state.delivery.is_some())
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
