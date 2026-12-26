use super::*;
use crate::design::controls::{Css, button};
use crate::send::{Pin, Point, Receipt};

pub(super) const UNCERTAIN_NOTICE: &str = "Delivery uncertain. Retry sends the same comment.";

pub(super) struct FollowTarget {
    address: Address,
    workspace: String,
    user: String,
    part: String,
    selector: String,
}

#[derive(Default)]
pub(super) struct Annotations {
    pub(super) picking: Option<String>,
    selected: Option<(String, Point)>,
    input: TextEdit,
    pending: Option<Pin>,
    saved: Option<(String, Option<String>)>,
}

impl Annotations {
    pub(super) fn composing(&self) -> bool {
        self.input.preedit().is_some()
    }
    pub(super) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
}

pub(super) fn allowed(card: &Detail, part: &str) -> bool {
    allowed_point(card, part, None)
}
pub(super) fn allowed_point(card: &Detail, part: &str, point: Option<&Point>) -> bool {
    let Content::Review(review) = &card.content else {
        return false;
    };
    let current = match &review.task_round {
        TaskRound::Standalone => review.task_id.is_none(),
        TaskRound::Linked { review_message_id } => {
            review_message_id.as_ref() == Some(&card.message_id)
                && matches!(review.context, TaskContext::Loaded(_))
        }
        _ => false,
    };
    if !current || card.resolved_at.is_some() {
        return false;
    }
    if let Some(Point::Flag(f)) = point {
        return f.part == part && review.flags.contains(f);
    }
    matches!(&review.material,ReviewMaterial::Parts(parts) if parts.iter().any(|p| p.id==part && p.interactive && p.page.is_some()))
}

fn review_scope(workspace: &str, user: &str, thread: &str, message: &str) -> crate::draft::Scope {
    crate::draft::Scope {
        workspace: workspace.into(),
        user: user.into(),
        thread: format!("{}:{thread}{message}", thread.len()),
    }
}

impl State {
    // Evidence lives in the record, so a denied review can be forgotten without its card.
    fn comment_scope(&self) -> Option<(crate::draft::Scope, String)> {
        use sha2::{Digest, Sha256};
        let card = self.you.card.as_ref()?;
        let (workspace, user) = self.you.card_owner.as_ref()?;
        let Content::Review(review) = &card.content else {
            return None;
        };
        let evidence = format!("{:x}", Sha256::digest(review.evidence.as_bytes()));
        Some((
            review_scope(workspace, user, &card.thread_id, &card.message_id),
            evidence,
        ))
    }

    pub(super) fn forget_denied_comment(&mut self, (thread, message): &Address) {
        self.you.annotations = Annotations::default();
        if let Ok(session) = &self.status {
            let _ = review_scope(&session.link.workspace, &session.user, thread, message)
                .clear(&self.profile.join("review-comments"));
        }
    }

    pub(super) fn restore_comment(&mut self) {
        if self.is_historical() {
            return;
        }
        let Some((scope, evidence)) = self.comment_scope() else {
            return;
        };
        let record = match scope.load(&self.profile.join("review-comments")) {
            Ok(Some(record)) => record,
            Ok(None) => return,
            Err(_) => {
                self.you.notice = Some("Couldn’t read saved comment.".into());
                return;
            }
        };
        let Some(card) = self
            .you
            .card
            .as_ref()
            .filter(|c| c.has_current_review_material())
        else {
            return;
        };
        let Content::Review(review) = &card.content else {
            return;
        };
        type Saved = (
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            String,
        );
        let Ok((saved, part, flag, selector, label, text)) =
            serde_json::from_str::<Saved>(&record.text)
        else {
            return;
        };
        if saved != evidence {
            return;
        }
        let point = match (flag, selector) {
            (Some(id), None) => {
                let Some(flag) = review.flags.iter().find(|f| f.id == id && f.part == part) else {
                    return;
                };
                Point::Flag(flag.clone())
            }
            (None, Some(selector))
                if !selector.is_empty() && selector.encode_utf16().count() <= 512 =>
            {
                Point::Element { label, selector }
            }
            _ => return,
        };
        if !allowed_point(card, &part, Some(&point)) {
            return;
        }
        let draft = &mut self.you.annotations;
        if let Some(key) = record.key.clone() {
            draft.pending = Some(Pin {
                key,
                review: card.message_id.clone(),
                part: part.clone(),
                point: point.clone(),
                text: text.clone(),
            });
            self.you.notice = Some(UNCERTAIN_NOTICE.into());
        }
        draft.selected = Some((part, point));
        draft.input = TextEdit::new(&text);
        draft.saved = Some((text, record.key));
    }

    pub(super) fn save_comment(&mut self) -> io::Result<()> {
        let draft = &self.you.annotations;
        let Some((part, point)) = &draft.selected else {
            return Ok(());
        };
        let key = draft.pending.as_ref().map(|p| &p.key);
        if draft.input.preedit().is_some()
            || draft
                .saved
                .as_ref()
                .is_some_and(|(text, k)| text == &draft.input.text && k.as_ref() == key)
            || (draft.saved.is_none() && draft.input.text.is_empty())
        {
            return Ok(());
        }
        let (scope, evidence) = self.comment_scope().ok_or(ErrorKind::InvalidInput)?;
        let dir = self.profile.join("review-comments");
        if draft.input.text.is_empty() {
            if draft.saved.is_some() {
                scope.clear(&dir)?;
            }
            self.you.annotations.saved = None;
        } else {
            match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => File::open(&self.profile)?.sync_all()?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let (flag, selector) = match point {
                Point::Flag(f) => (Some(&f.id), None),
                Point::Element { selector, .. } => (None, Some(selector)),
            };
            let record = Record {
                key: key.cloned(),
                text: serde_json::to_string(&(
                    evidence,
                    part,
                    flag,
                    selector,
                    point.label(),
                    &draft.input.text,
                ))?,
            };
            scope.save(&dir, &record)?;
            self.you.annotations.saved = Some((draft.input.text.clone(), record.key));
        }
        Ok(())
    }

    fn clear_comment(&mut self) -> bool {
        if let Some((scope, _)) = self.comment_scope()
            && scope.clear(&self.profile.join("review-comments")).is_err()
        {
            self.you.notice = Some("Couldn’t remove saved comment.".into());
            return false;
        }
        self.you.annotations = Annotations::default();
        true
    }

    pub(super) fn collect_point(&mut self) -> bool {
        let panel = &mut self.you;
        let Some(view) = panel.preview.as_ref() else {
            return false;
        };
        if !view.closed() {
            return false;
        }
        if let Some(id) = panel.annotations.picking.take()
            && panel.annotations.selected.is_none()
            && let Some(point) = view.point()
            && panel.card.as_ref().is_some_and(|c| allowed(c, &id))
            && panel.newer_rounds.is_empty()
        {
            panel.annotations.selected = Some((
                id,
                Point::Element {
                    label: point.label,
                    selector: point.selector,
                },
            ));
        }
        panel.preview = None;
        true
    }

    fn send_pin(
        &mut self,
        source: &std::sync::Weak<Detail>,
        workspace: &str,
        user: &str,
        part_id: &str,
    ) {
        let Some(expected) = source.upgrade() else {
            return;
        };
        if !self.you.open
            || !self.navigation.is_home()
            || !same_identity(&self.status, workspace, user)
            || self
                .you
                .card_owner
                .as_ref()
                .is_some_and(|(ws, u)| !same_identity(&self.status, ws, u))
            || self.you.blocked
            || self.you.reply.is_some()
            || self.is_historical()
        {
            return;
        }
        let Some(card) = self
            .you
            .card
            .clone()
            .filter(|current| Arc::ptr_eq(current, &expected))
        else {
            return;
        };
        let historical = self.is_historical();
        let draft = &mut self.you.annotations;
        let Some((part, point)) = &draft.selected else {
            return;
        };
        if part != part_id
            || !allowed_point(&card, part, Some(point))
            || draft.input.preedit().is_some()
            || !valid_text(&draft.input.text)
        {
            return;
        }
        let retry = draft.pending.is_some();
        if !retry {
            let Ok(key) = crate::draft::new_key() else {
                self.you.notice = Some("Couldn’t prepare comment.".into());
                return;
            };
            draft.pending = Some(Pin {
                key,
                review: card.message_id.clone(),
                part: part.clone(),
                point: point.clone(),
                text: draft.input.text.clone(),
            });
        }
        let pin = draft.pending.clone().unwrap();
        if self.save_comment().is_err() {
            if !retry {
                self.you.annotations.pending = None;
            }
            self.you.notice = Some("Couldn’t save comment for retry. Nothing sent.".into());
            return;
        }
        self.act_you(Action::Comment(card, pin, retry, historical));
        if self.you.reply.is_none() {
            if !retry {
                self.you.annotations.pending = None;
                self.you.notice = Some("Couldn’t send comment.".into());
            } else {
                self.you.notice = Some(UNCERTAIN_NOTICE.into());
            }
        }
    }

    pub(super) fn received_pin(
        &mut self,
        result: Option<Receipt>,
        card: Option<Detail>,
        resolution: Option<Resolution>,
        tx: &mut Tx,
    ) {
        if matches!(result, Some(Receipt::Sent)) && !self.clear_comment() {
            return;
        }
        if card.is_some() {
            self.you.resolution = resolution;
            self.set_you_card(card);
        }
        self.you.notice = Some(match result {
            Some(Receipt::Sent) => {
                self.you.annotations = Annotations::default();
                if let Some((thread, _)) = self.you.address.clone() {
                    self.refresh_after_send(&thread, false, tx)
                }
                "Comment sent.".into()
            }
            Some(Receipt::Unknown) => UNCERTAIN_NOTICE.into(),
            Some(Receipt::Refused(reason)) => {
                self.you.annotations.pending = None;
                reason.into()
            }
            Some(Receipt::Denied) => {
                self.clear_comment();
                self.you.annotations = Annotations::default();
                if let Some((thread, _)) = self.you.address.clone() {
                    self.refresh_after_send(&thread, false, tx)
                }
                self.you.current = false;
                "Comment unavailable.".into()
            }
            None => {
                if self
                    .you
                    .card
                    .as_ref()
                    .is_some_and(|c| c.resolved_at.is_some())
                {
                    match &self.you.resolution {
                        Some(res) => {
                            format!("Already resolved by {}: {}", res.author_name, res.summary)
                        }
                        None => "This request was already resolved.".into(),
                    }
                } else {
                    "This request changed. Check the current version.".into()
                }
            }
        })
    }
}

pub(super) fn view(
    panel: &Panel,
    session: &Session,
    card: &Arc<Detail>,
    part: &asks::TextPart,
    mut content: El,
) -> El {
    if !panel.newer_rounds.is_empty()
        || !allowed(card, &part.id)
        || session.user.is_empty()
        || panel
            .card_owner
            .as_ref()
            .is_some_and(|(ws, u)| ws != &session.link.workspace || u != &session.user)
    {
        return content;
    }
    let draft = &panel.annotations;
    let enabled = panel.reply.is_none() && !panel.blocked;
    let source = Arc::downgrade(card);
    let id = part.id.clone();
    let (workspace, user) = (session.link.workspace.clone(), session.user.clone());
    let show = {
        let (source, id, workspace, user) =
            (source.clone(), id.clone(), workspace.clone(), user.clone());
        move |s: &mut State, follow: bool| {
            let Some(card) = source.upgrade() else { return };
            if s.is_historical() || !allowed(&card, &id) || s.you.reply.is_some() || s.you.blocked {
                return;
            }
            let Some(html) = s
                .preview_html(&source, &workspace, &user, &id)
                .map(str::to_owned)
            else {
                return;
            };
            let html = &html;
            let next = if follow {
                let Some(selector) = s
                    .you
                    .annotations
                    .selected
                    .as_ref()
                    .filter(|(which, _)| which == &id)
                    .and_then(|(_, point)| match point {
                        Point::Element { selector, .. } => Some(selector.clone()),
                        _ => None,
                    })
                else {
                    return;
                };
                s.you.annotations.picking = None;
                s.you.preview = None;
                hyperidle_viewer::Window::follow(html, &selector)
            } else {
                if s.you.annotations.selected.is_some() {
                    return;
                }
                s.you.annotations.picking = None;
                s.you.preview = None;
                let window = hyperidle_viewer::Window::pick(html);
                if window.is_some() {
                    s.you.annotations.picking = Some(id.clone());
                }
                window
            };
            s.you.preview = next;
            if s.you.preview.is_some() {
                if s.you.notice.as_deref() == Some(PREVIEW_ERROR) {
                    s.you.notice = None;
                }
            } else {
                s.you.notice = Some(PREVIEW_ERROR.into())
            }
        }
    };
    let Some((which, point)) = &draft.selected else {
        return content.child(
            button(format!("pin-{}", part.id), "Comment on element")
                .off(!enabled)
                .focusable(enabled)
                .on_press(move |s: &mut State| show(s, false)),
        );
    };
    if which != &part.id || !matches!(point, Point::Element { .. }) {
        return content;
    }
    content = content.child(
        button("pin-show", "Show element")
            .off(!enabled)
            .focusable(enabled)
            .on_press(move |s: &mut State| show(s, true)),
    );
    editor(panel, session, card, content)
}

pub(super) fn flag_view(
    panel: &Panel,
    session: &Session,
    card: &Arc<Detail>,
    flag: &asks::Flag,
    content: El,
) -> El {
    let target = Point::Flag(flag.clone());
    if !panel.newer_rounds.is_empty()
        || session.user.is_empty()
        || !allowed_point(card, &flag.part, Some(&target))
    {
        return content;
    }
    if let Some((_, point)) = &panel.annotations.selected {
        return if point == &target {
            editor(panel, session, card, content)
        } else {
            content
        };
    }
    let source = Arc::downgrade(card);
    let (ws, user) = (session.link.workspace.clone(), session.user.clone());
    let part = flag.part.clone();
    let enabled = panel.reply.is_none() && !panel.blocked;
    content.child(
        button(format!("flag-reply-{}", flag.id), "Reply to flag")
            .off(!enabled)
            .focusable(enabled)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if !s.you.open
                    || !s.navigation.is_home()
                    || s.you.blocked
                    || s.you.reply.is_some()
                    || s.is_historical()
                    || !same_identity(&s.status, &ws, &user)
                    || !s.you.card_matches_session(&s.status)
                    || s.you.annotations.selected.is_some()
                    || !s
                        .you
                        .card
                        .as_ref()
                        .is_some_and(|c| source.upgrade().is_some_and(|e| Arc::ptr_eq(c, &e)))
                {
                    return;
                }
                s.you.annotations.picking = None;
                s.you.annotations.selected = Some((part.clone(), target.clone()));
                tx.focus("pin-text", false);
            }),
    )
}

fn editor(panel: &Panel, session: &Session, card: &Arc<Detail>, mut content: El) -> El {
    let draft = &panel.annotations;
    let Some((part, point)) = &draft.selected else {
        return content;
    };
    let enabled = panel.reply.is_none() && !panel.blocked;
    let source = Arc::downgrade(card);
    let id = part.clone();
    let (workspace, user) = (session.link.workspace.clone(), session.user.clone());
    let ready = enabled && valid_text(&draft.input.text) && draft.input.preedit().is_none();
    let (edit_src, edit_ws, edit_user, edit_id) =
        (source.clone(), workspace.clone(), user.clone(), id.clone());
    let (send_src, send_ws, send_user, send_id) =
        (source.clone(), workspace.clone(), user.clone(), id.clone());
    let (cancel_src, cancel_ws, cancel_user, cancel_id) = (source, workspace, user, id);
    content = content
        .child(text(format!("Comment on {}", point.label())).wrap())
        .child(
            rune::text_input(&draft.input, rune::TextStyle::new(15., 400.))
                .highlight()
                .key("pin-text")
                .w_full()
                .label("Comment")
                .return_inserts_newline(true)
                .on_edit_opt(move |s: &mut State| {
                    (s.you.open
                        && s.navigation.is_home()
                        && !s.you.blocked
                        && !s.is_historical()
                        && s.you.annotations.pending.is_none()
                        && s.you.reply.is_none()
                        && same_identity(&s.status, &edit_ws, &edit_user)
                        && s.you
                            .card_owner
                            .as_ref()
                            .is_none_or(|(ws, u)| same_identity(&s.status, ws, u))
                        && s.you.card.as_ref().is_some_and(|c| {
                            edit_src.upgrade().is_some_and(|e| Arc::ptr_eq(c, &e))
                        })
                        && s.you
                            .annotations
                            .selected
                            .as_ref()
                            .is_some_and(|(p, _)| p == &edit_id))
                    .then_some(&mut s.you.annotations.input)
                }),
        );
    if draft.input.text.encode_utf16().count() > 2048 {
        content = content.child(text("Comment is too long."));
    }
    content = content
        .child(
            button(
                "pin-send",
                if draft.pending.is_some() {
                    "Retry same comment"
                } else {
                    "Send comment"
                },
            )
            .off(!ready)
            .focusable(ready)
            .on_press(move |s: &mut State| s.send_pin(&send_src, &send_ws, &send_user, &send_id)),
        )
        .child(
            button("pin-cancel", "Cancel comment")
                .off(!enabled)
                .focusable(enabled)
                .on_press(move |s: &mut State| {
                    if !s.you.open
                        || !s.navigation.is_home()
                        || s.you.blocked
                        || s.you.reply.is_some()
                        || !same_identity(&s.status, &cancel_ws, &cancel_user)
                        || s.you
                            .card_owner
                            .as_ref()
                            .is_some_and(|(ws, u)| !same_identity(&s.status, ws, u))
                        || !s.you.card.as_ref().is_some_and(|c| {
                            cancel_src.upgrade().is_some_and(|e| Arc::ptr_eq(c, &e))
                        })
                        || !s
                            .you
                            .annotations
                            .selected
                            .as_ref()
                            .is_some_and(|(p, _)| p == &cancel_id)
                    {
                        return;
                    }
                    let had_pending = s.you.annotations.pending.is_some();
                    if !s.clear_comment() {
                        return;
                    }
                    s.you.preview = None;
                    if had_pending {
                        s.you.notice = Some(
                            "Comment canceled. An earlier attempt may already have arrived.".into(),
                        );
                    }
                }),
        );
    if draft.pending.is_some() {
        content = content.child(text("A canceled comment may already have arrived.").wrap());
    }
    content
}

impl State {
    pub(crate) fn follow_element(
        &mut self,
        address: Address,
        part: String,
        selector: String,
        tx: &mut Tx,
    ) {
        let Ok(session) = &self.status else {
            return;
        };
        if session.user.is_empty() {
            return;
        }
        let (workspace, user) = (session.link.workspace.clone(), session.user.clone());
        self.open_card(address.clone(), tx);
        if self.you.address.as_ref() == Some(&address) && self.you.reply.is_some() {
            self.you.follow_element = Some(FollowTarget {
                address,
                workspace,
                user,
                part,
                selector,
            });
        }
    }

    pub(super) fn reveal_element(&mut self) {
        let Some(target) = self.you.follow_element.take() else {
            return;
        };
        if !self.you.open
            || !self.navigation.is_home()
            || !same_identity(&self.status, &target.workspace, &target.user)
            || self
                .you
                .card_owner
                .as_ref()
                .is_some_and(|(ws, u)| !same_identity(&self.status, ws, u))
        {
            return;
        }
        let html = self
            .you
            .card
            .as_ref()
            .filter(|card| {
                card.thread_id == target.address.0 && card.message_id == target.address.1
            })
            .and_then(|card| {
                let Content::Review(review) = &card.content else {
                    return None;
                };
                let ReviewMaterial::Parts(parts) = &review.material else {
                    return None;
                };
                parts
                    .iter()
                    .find(|p| p.id == target.part && p.interactive)?
                    .page
                    .as_deref()
            })
            .map(str::to_owned);
        self.you.annotations.picking = None;
        self.you.preview = None;
        self.you.preview = html
            .as_deref()
            .and_then(|page| hyperidle_viewer::Window::follow(page, &target.selector));
        if self.you.preview.is_none() {
            self.you.notice = Some("This preview is unavailable.".into())
        }
    }
}

#[cfg(test)]
impl Annotations {
    pub(crate) fn set_test_selection(
        &mut self,
        part: &str,
        selector: &str,
        label: &str,
        text: &str,
    ) {
        self.selected = Some((
            part.into(),
            Point::Element {
                selector: selector.into(),
                label: label.into(),
            },
        ));
        self.input = TextEdit::new(text);
    }
    pub(crate) fn clear_test_text(&mut self) {
        self.input = TextEdit::default();
    }
    pub(crate) fn pending_key(&self) -> Option<&str> {
        self.pending.as_ref().map(|p| p.key.as_str())
    }
}
