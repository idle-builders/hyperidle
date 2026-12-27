//! What a conversation holds beside plain words (Thread.tsx `Body`, `Question`, `Review`,
//! `WorkItem`; Apps.tsx `AppCard`, `MadeCard`).

use super::{change_words, element_link, object, redacted, rich, string};
use crate::{
    State,
    app::Session,
    design::{
        content,
        controls::{self, Css, button},
        marks, theme,
    },
    route::{AppRef, Route},
    timeline,
};
use rune::{El, Tx, col, text};
use rune_json::Value;
use std::collections::HashMap;

/// What a message's body starts with, which sets the room above it (app.css margins).
#[derive(Clone, Copy, PartialEq)]
enum Lead {
    /// app.css `.msg-para`: words, spaced only from other words.
    Words,
    /// app.css `.card` and `.reviews`.
    Card,
    /// app.css `.made--inline`.
    App,
}

/// Where the messages are drawn: a conversation page (with its optional document, pins, and
/// comment controls) or the conversation section of a task page.
#[derive(Clone, Copy)]
pub(super) enum Place<'a> {
    Thread { document: Option<&'a str> },
    Task,
}

pub(super) struct Cards<'a> {
    state: &'a State,
    place: Place<'a>,
    people: &'a HashMap<&'a str, marks::Sender<'a>>,
    you: &'a str,
    /// The answer or verdict of each question and review.
    resolving: HashMap<&'a str, &'a Value>,
    /// How many reviews of each task are still open (only used by `WorkItem` on a conversation).
    open_reviews: HashMap<&'a str, usize>,
}

impl<'a> Cards<'a> {
    pub(super) fn new(
        state: &'a State,
        rows: &'a [Value],
        place: Place<'a>,
        people: &'a HashMap<&'a str, marks::Sender<'a>>,
        you: &'a str,
    ) -> Self {
        let mut open_reviews = HashMap::new();
        if matches!(place, Place::Thread { .. }) {
            for row in rows {
                if string(row, "type") == Some("review")
                    && string(row, "resolvedAt").is_none()
                    && let Some(task) = row.get("payload").and_then(|p| string(p, "taskId"))
                {
                    *open_reviews.entry(task).or_insert(0) += 1;
                }
            }
        }
        Self {
            state,
            place,
            people,
            you,
            resolving: timeline::resolving(rows),
            open_reviews,
        }
    }

    fn document(&self) -> Option<&'a str> {
        match self.place {
            Place::Thread { document } => document,
            Place::Task => None,
        }
    }

    fn on_task(&self) -> bool {
        matches!(self.place, Place::Task)
    }

    /// One sender's block: its messages one under the other. The task page wraps each message
    /// by itself, so there its words are not spaced from the last one's.
    pub(super) fn body(&self, rows: &[&Value]) -> El {
        let t = theme();
        let mut body = col().w_full();
        let mut after_words = false;
        for (i, row) in rows.iter().enumerate() {
            let (mut item, lead) = self.message(row, i == 0);
            if lead == Lead::Words && after_words && !self.on_task() {
                item = item.mt(t.sp_2);
            }
            after_words = lead == Lead::Words;
            body = body.child(item);
        }
        body
    }

    /// The person this window is signed in as, if it is.
    fn session(&self) -> Option<&Session> {
        let session = self.state.status.as_ref().ok();
        session.filter(|s| !s.user.is_empty())
    }

    /// One message inside its sender's block.
    fn message(&self, row: &Value, first: bool) -> (El, Lead) {
        let t = theme();
        let state = self.state;
        let id = string(row, "id").unwrap_or_default();
        let mut item = col().key(format!("message-{id}")).w_full().gap(t.sp_2);
        let words = |words: String| {
            text(words)
                .key(format!("body-{id}"))
                .font(t.t_lead)
                .color(t.ink_2)
                .w_full()
                .wrap()
                .select_text()
        };
        // app.css `.card` and `.reviews`: a margin, which the block's own takes in when first.
        let above = if first { t.sp_4 - t.sp_2 } else { t.sp_4 };
        let session = self.session();
        let thread = string(row, "threadId").unwrap_or_default();
        let mut lead = Lead::Words;
        if redacted(row) {
            item = item.child(content::msg_gone());
        } else if let Some(payload) = row.get("payload") {
            match string(row, "type") {
                // What a huddle says is its fold.
                Some("huddle") => {}
                Some("questionnaire") => {
                    lead = Lead::Card;
                    item = item.child(self.question(row, payload).mt(above));
                }
                Some("review") => {
                    lead = Lead::Card;
                    item = item.child(
                        self.sized(content::reviews([self.review(row, payload)]))
                            .mt(above),
                    );
                }
                _ if string(payload, "format") == Some("html") => {
                    lead = Lead::App;
                    let page = string(payload, "text").unwrap_or_default();
                    let mut card =
                        self.sized(content::app_card(format!("detail-{id}"), page, true));
                    if let Some(session) = session.cloned() {
                        let app = AppRef::Message {
                            thread: thread.to_owned(),
                            id: id.to_owned(),
                        };
                        card = card.on_press(move |s: &mut State, tx: &mut Tx| {
                            if s.status.as_ref().ok() == Some(&session) {
                                s.open_app(app.clone(), tx);
                            }
                        });
                    }
                    item = item.child(card);
                }
                _ => match self.document().and_then(|_| change_words(payload)) {
                    Some(change) => item = item.child(words(change)),
                    None => item = item.child(rich(payload, id)),
                },
            }
        }
        if let Place::Thread { document } = self.place {
            // A proposed change to the document this conversation is about is decided here.
            if let Some(document) = document
                && let Some(session) = session
                && row
                    .get("payload")
                    .is_some_and(|p| p.get("change").is_some())
                && let Some(change) = crate::discussion::Proposal::read(&object([
                    ("documentId", document.into()),
                    ("message", row.clone()),
                ]))
            {
                for (key, label, apply) in [
                    ("apply-change", "Apply change", true),
                    ("dismiss-change", "Dismiss change", false),
                ] {
                    let (thread, id) = (thread.to_owned(), id.to_owned());
                    let (change, owner) = (change.clone(), session.clone());
                    let enabled = self.state.reader.comment.idle();
                    item = item.child(
                        button(format!("{key}-{id}"), label)
                            .off(!enabled)
                            .focusable(enabled)
                            .on_press(move |s: &mut State| {
                                if s.status.as_ref().ok() == Some(&owner) {
                                    s.request_comment(
                                        crate::discussion::Action::Decide(
                                            thread.clone(),
                                            id.clone(),
                                            change.clone(),
                                            apply,
                                        ),
                                        thread.clone(),
                                        id.clone(),
                                    );
                                }
                            }),
                    );
                }
            }
            #[cfg(target_os = "macos")]
            if let Some((review, part, label, selector)) = element_link(row)
                && let Some(session) = session
            {
                let fields = (
                    review.to_owned(),
                    part.to_owned(),
                    label.to_owned(),
                    selector.to_owned(),
                );
                let (thread, id) = (thread.to_owned(), id.to_owned());
                let user = session.user.clone();
                let workspace = session.link.workspace.clone();
                item = item.child(
                    button(
                        format!("jump-pin-{id}"),
                        &format!("Show {label} in preview"),
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if s.navigation.is_home()
                            && !s.you.open
                            && !s.conversation.open
                            && !s.find.active
                            && s.status.as_ref().is_ok_and(|now| {
                                now.user == user && now.link.workspace == workspace
                            })
                            && s.reader.message_row(&thread, &id).and_then(element_link)
                                == Some((&fields.0, &fields.1, &fields.2, &fields.3))
                        {
                            s.follow_element(
                                (thread.clone(), fields.0.clone()),
                                fields.1.clone(),
                                fields.3.clone(),
                                tx,
                            );
                        }
                    }),
                );
            }
            item = crate::discussion::comment(state, row, item);
        }
        (item, lead)
    }

    /// app.css `.card`, `.reviews`, `.made`: `var(--w-measure)` inside `.msg-body` uses `--t-lead`.
    fn sized(&self, card: El) -> El {
        if !self.on_task() {
            return card;
        }
        let t = theme();
        card.max_w(t.measure(t.t_lead))
    }

    fn name(&self, id: &str) -> &str {
        self.people.get(id).map_or("", |p| p.name)
    }

    /// Thread.tsx `Question`: picking an option answers it, then the card shows the choice.
    fn question(&self, row: &Value, payload: &Value) -> El {
        let t = theme();
        let field = |key| string(row, key).unwrap_or_default();
        let (id, sender, thread) = (field("id"), field("senderId"), field("threadId"));
        let by = self.resolving.get(id).copied();
        let answer = by
            .filter(|by| string(by, "type") == Some("answer"))
            .and_then(|by| string(by.get("payload")?, "option"));
        let answered_by = by.map_or("", |by| {
            let sender = string(by, "senderId").unwrap_or_default();
            if sender == self.you {
                "you"
            } else {
                self.name(sender)
            }
        });
        let open = string(row, "resolvedAt").is_none();
        let yours = sender == self.you;
        let asker_is_agent = !self.people.get(sender).is_some_and(|p| p.human);
        let chip = if open && !yours {
            marks::Chip::Flag
        } else {
            marks::Chip::Quiet
        };
        let state = match (open, asker_is_agent) {
            (false, _) => "Answered",
            (true, true) => "Stuck",
            (true, false) => "Needs input",
        };
        let mut parts = vec![
            content::card_head([marks::chip(chip, state)]),
            content::card_question(string(payload, "title").unwrap_or_default()),
        ];
        if let Some(question) = string(payload, "question").filter(|q| !q.is_empty()) {
            parts.push(content::card_why(content::rich_text(
                &format!("why-{id}"),
                question,
                &[],
                t.t_body,
                t.ink_2,
                super::follow,
            )));
        }
        let options: Vec<&str> = payload
            .get("options")
            .and_then(Value::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        if !options.is_empty() {
            let session = self.session();
            parts.push(content::card_opts(options.iter().enumerate().map(
                |(i, &o)| {
                    let chosen = answer == Some(o);
                    let key = format!("opt-{id}-{i}");
                    let opt = content::opt(
                        key,
                        o,
                        chosen,
                        !open || yours,
                        chosen.then_some(answered_by),
                    );
                    let Some(session) = session.cloned() else {
                        return opt;
                    };
                    let (thread, id, option) = (thread.to_owned(), id.to_owned(), o.to_owned());
                    opt.on_press(move |s: &mut State| {
                        if s.status.as_ref().ok() == Some(&session) {
                            s.answer_question(&thread, &id, &option);
                        }
                    })
                },
            )));
        }
        let card = content::card(parts).key(format!("question-{id}"));
        self.sized(card)
    }

    /// Thread.tsx `Review`.
    fn review(&self, row: &Value, payload: &Value) -> El {
        let field = |key| string(row, key).unwrap_or_default();
        let (id, sender, thread) = (field("id"), field("senderId"), field("threadId"));
        let verdict = self
            .resolving
            .get(id)
            .filter(|by| string(by, "type") == Some("verdict"))
            .and_then(|by| by.get("payload"));
        let open = string(row, "resolvedAt").is_none();
        let named = string(payload, "reviewer").filter(|r| !r.is_empty());
        let reviewer = named.and_then(|r| self.people.get(r));
        let yours = open && sender != self.you && named.is_none_or(|r| r == self.you);
        let quiet = |words| marks::chip(marks::Chip::Quiet, words);
        let owner = if !open {
            let rejected = verdict.and_then(|v| string(v, "decision")) == Some("reject");
            vec![quiet(if rejected { "Rejected" } else { "Approved" })]
        } else if yours {
            vec![marks::chip(marks::Chip::Flag, "Needs review")]
        } else if let Some(reviewer) = reviewer {
            let face = if reviewer.human {
                marks::Face::Person
            } else {
                marks::Face::Other
            };
            let clock = self.state.clock();
            let told = timeline::clock(field("createdAt"), clock.now_ms, clock.utc_offset_secs);
            vec![
                marks::avatar(
                    face,
                    &marks::initials(reviewer.name),
                    marks::AvatarSize::Message,
                ),
                content::review_note(&format!("{} · told {told}", reviewer.name)),
            ]
        } else {
            vec![quiet("Needs review")]
        };
        let mut parts = vec![content::review_head(
            quiet("Review"),
            string(payload, "title").unwrap_or_default(),
            owner,
        )];
        let strings = |key| {
            payload
                .get(key)
                .and_then(Value::as_array)
                .unwrap_or_default()
        };
        let first = strings("reasoning").first().and_then(Value::as_str);
        if let Some(first) = first.filter(|f| !f.is_empty()) {
            parts.push(content::review_first(first));
        }
        let of_kind = |kind| {
            strings("parts")
                .iter()
                .filter(move |p| string(p, "kind") == Some(kind))
        };
        let files: usize = of_kind("code")
            .map(|p| {
                p.get("files")
                    .and_then(Value::as_array)
                    .map_or(0, <[_]>::len)
            })
            .sum();
        if files > 0 {
            let noun = if files == 1 { "file" } else { "files" };
            parts.push(content::review_meta(&format!("{files} {noun} changed")));
        }
        let preview = of_kind("preview").next().and_then(|p| string(p, "url"));
        if let Some(url) = preview.filter(|u| !u.is_empty()) {
            let page = self.state.reader.thumbs.thumb(id, url);
            parts.push(content::review_thumb(page).key(format!("thumb-{id}")));
        }
        let key = format!("open-request-{id}");
        // app.css `.review-foot` is a flex row whose `.btn` has no `flex-shrink: 0` or `nowrap`,
        // so beside a long verdict note `Look at it` shrinks and wraps to two lines.
        let mut look = if yours {
            controls::accent(key, "Look at it")
        } else {
            controls::button_in_words(key, "Look at it")
        }
        .shrink();
        if let Some(session) = self.session().cloned() {
            let address = (thread.to_owned(), id.to_owned());
            let in_task = self.on_task();
            look = look.on_press(move |s: &mut State, tx: &mut Tx| {
                let still = if in_task {
                    s.navigation.work.message_row(&address.0, &address.1)
                } else {
                    s.reader.message_row(&address.0, &address.1)
                };
                if s.status.as_ref().ok() == Some(&session)
                    && still.is_some_and(|r| !redacted(r) && string(r, "type") == Some("review"))
                {
                    s.open_card(address.clone(), tx);
                }
            });
        }
        let note = if !open {
            verdict
                .and_then(|v| string(v, "note"))
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
        } else if yours {
            None
        } else {
            Some(match reviewer {
                Some(r) => format!(
                    "Needs review by {}",
                    r.name.split(' ').next().unwrap_or_default()
                ),
                None => "Needs review".into(),
            })
        };
        let mut foot = vec![look];
        foot.extend(note.map(|n| content::review_note(&n)));
        parts.push(content::review_foot(foot));
        content::review(!yours, parts).key(format!("review-{id}"))
    }

    /// Thread.tsx `WorkItem`, with who is on the task.
    pub(super) fn task(
        &self,
        task: &Value,
        sessions: &[Value],
        first_name: &dyn Fn(&str) -> String,
    ) -> El {
        let id = string(task, "id").unwrap_or_default();
        let owner = string(task, "ownerAgentId")
            .filter(|o| !o.is_empty())
            .or_else(|| {
                let on_it = sessions.iter().find(|s| string(s, "taskId") == Some(id))?;
                string(on_it, "agentId")
            })
            .map_or_else(|| "Nobody".into(), first_name);
        let state = timeline::work_state(task, self.open_reviews.get(id).copied().unwrap_or(0));
        let title = string(task, "title").unwrap_or_default();
        let task = Route::task(id);
        content::work_item(format!("task-{id}"), title, &owner, state).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.go(task.clone(), tx);
            },
        )
    }

    /// Apps.tsx `MadeCard`: an app opens beside the page, a document as its page.
    pub(super) fn made(&self, doc: &Value) -> El {
        let id = string(doc, "id").unwrap_or_default().to_owned();
        let app = string(doc, "format") == Some("html");
        let title = string(doc, "title").unwrap_or_default();
        let body = string(doc, "body").unwrap_or_default();
        content::made_card(format!("made-{id}"), title, app, body).on_press(
            move |s: &mut State, tx: &mut Tx| {
                if app {
                    s.open_app(AppRef::Document(id.clone()), tx);
                } else {
                    s.go(Route::document(id.clone()), tx);
                }
            },
        )
    }
}
