//! Judge.tsx: a review on a page of its own, in place of its conversation
//! (`/conversations/<thread>?review=<id>`). Its rounds, what was decided, what it rests on, its
//! parts and a comment on the whole thing.

#[cfg(target_os = "macos")]
mod live;
mod parts;
mod pins;
mod rounds;
mod spots;

use crate::composer::Place;
use crate::design::controls::FieldBinding;
use crate::design::controls::{Css, accent, button, pressable, tool};
use crate::design::marks::{list_bullet, tight_col};
use crate::design::{compose, content, marks, page, surfaces, theme};
use crate::load::Load;
use crate::navigation::{Pending, dispatch};
use crate::reader::{self, object, string};
use crate::route::Route;
use crate::{State, timeline};
use rounds::{PinState, first_sentence, flags_before, next_round_of, pins_of, round_of, rounds_of};
use rune::{Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text};
use serde_json::Value;

const NOT_THERE: &str = "It is not in this conversation.";
const NOT_SENT: &str = "It did not send.";

/// ReviewPart.tsx `DEVICES`.
const DEVICES: [(&str, f32); 3] = [("Desktop", 1280.), ("Tablet", 834.), ("Phone", 390.)];

/// Composer.tsx as Judge.tsx sets it up.
const OVERALL: Place = Place {
    label: "Overall comment",
    placeholder: "Comment on the whole thing, or @someone…",
    picker_head: "Hand to",
    picker_keys: ("hand on", "keep it"),
    start_picking: false,
};

/// The review on screen.
pub(crate) struct Open {
    pub(crate) thread: String,
    review: String,
    view: Load,
    people: Load,
    /// Read once the review is known, since it names the task.
    me: Load,
    tasks: Load,
    /// `view`'s messages, oldest first and without deleted ones.
    messages: Vec<Value>,
    /// Counts changes to `messages` or `people` (memo key for the questions list).
    pins_rev: u64,
    shown: parts::Shown,
    /// The part that has the whole window, by slot.
    wide: Option<String>,
    /// The width a page is shown at there.
    device: f32,
    pub(crate) point: pins::Pointing,
    /// `Try again` has been pressed.
    tried: bool,
    rejecting: bool,
    reason: TextEdit,
    reason_height: f32,
    /// Why the last thing sent from here did not go.
    pub(crate) problem: Option<String>,
    /// Verdicts on their way, and whether each rejects.
    sending: Vec<(bool, Option<Pending<Option<String>>>)>,
}

impl Open {
    fn is(&self, thread: &str, review: &str) -> bool {
        self.thread == thread && self.review == review
    }

    /// Reads it again: something here was just sent.
    pub(crate) fn reread(&mut self) {
        self.view.reload();
    }

    pub(crate) fn reread_all(&mut self) {
        self.view.reload();
        self.people.reload();
        self.me.reload();
        self.tasks.reload();
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        self.view.changed(topic);
        self.people.changed(topic);
        self.tasks.changed(topic);
    }

    pub(crate) fn topics(&self) -> Vec<String> {
        [&self.view, &self.people, &self.tasks]
            .into_iter()
            .flat_map(|load| load.topics().iter().cloned())
            .collect()
    }

    /// The review asked for, once it has been read.
    fn round(&self) -> Option<&Value> {
        round_of(&self.messages, &self.review)
    }

    /// Every read has answered.
    #[cfg(test)]
    pub(crate) fn loaded(&self) -> bool {
        !self.view.pending()
            && !self.people.pending()
            && !self.me.pending()
            && !self.tasks.pending()
    }

    /// The reply box belongs on the page.
    pub(crate) fn has_box(&self) -> bool {
        self.view.problem().is_none() && self.round().is_some()
    }
}

fn payload(message: &Value) -> &Value {
    static NONE: Value = Value::Null;
    message.get("payload").unwrap_or(&NONE)
}

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn id(message: &Value) -> &str {
    string(message, "id").unwrap_or_default()
}

fn sender(message: &Value) -> &str {
    string(message, "senderId").unwrap_or_default()
}

/// The task a review is of: the one whose parent was not read with it.
fn task_of(tasks: &Load) -> Option<&Value> {
    let all = tasks.data()?.as_array()?;
    all.iter().find(|task| {
        let parent = string(task, "parentTaskId");
        !all.iter()
            .any(|other| string(other, "id") == parent && parent.is_some())
    })
}

impl State {
    /// Puts a review on screen. The one already there stays as it is.
    pub(crate) fn show_review(&mut self, thread: String, review: String, tx: &mut Tx) {
        let open = self.navigation.review.as_ref();
        if open.is_some_and(|open| open.is(&thread, &review)) {
            return;
        }
        let Ok(session) = &self.status else {
            return;
        };
        let wake = self
            .wake
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        let input = object([("id", thread.as_str().into())]).to_string();
        let topic = format!("thread:{thread}");
        let view = Load::new(&session.link, "open_thread", input, &[&topic], wake.clone());
        let people = Load::new(
            &session.link,
            "search_users",
            r#"{"runs":true}"#,
            &["users"],
            wake.clone(),
        );
        let me = Load::new(&session.link, "open_user", "{}", &[], wake.clone());
        let input = object([("threadId", thread.as_str().into())]);
        let tasks = Load::new(
            &session.link,
            "search_tasks",
            input.to_string(),
            &["tasks"],
            wake.clone(),
        );
        self.save_edit();
        self.suspend_composer();
        tx.clear_text_selection();
        self.navigation.review = Some(Box::new(Open {
            thread,
            review,
            view,
            people,
            me,
            tasks,
            messages: Vec::new(),
            pins_rev: 0,
            shown: parts::Shown::new(wake),
            point: pins::Pointing::default(),
            wide: None,
            device: DEVICES[0].1,
            tried: false,
            rejecting: false,
            reason: TextEdit::default(),
            reason_height: surfaces::REASON_HEIGHT,
            problem: None,
            sending: Vec::new(),
        }));
    }

    pub(crate) fn poll_review(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        let heard = self.poll_pages();
        #[cfg(not(target_os = "macos"))]
        let heard = false;
        let (Ok(session), Some(open)) = (&self.status, &mut self.navigation.review) else {
            return heard;
        };
        for load in [
            &mut open.view,
            &mut open.people,
            &mut open.me,
            &mut open.tasks,
        ] {
            load.reconnect(&session.link);
        }
        let mut changed = open.people.poll();
        if changed {
            open.pins_rev += 1;
        }
        // What a preview page says changes none of the questions.
        changed |= heard;
        changed |= open.me.poll();
        changed |= open.tasks.poll();
        for (rejects, pending) in &mut open.sending {
            match Pending::poll(pending, "") {
                Some(Ok(refused)) => {
                    if refused.is_none() {
                        open.view.reload();
                        open.rejecting &= !*rejects;
                    }
                    open.problem = refused;
                    changed = true;
                }
                // No answer: the old page says nothing.
                Some(Err(_)) => changed = true,
                None => {}
            }
        }
        open.sending.retain(|(_, pending)| pending.is_some());
        changed |= open.poll_replies();
        changed |= open.shown.poll();
        if !open.view.poll() {
            return changed;
        }
        let messages = open
            .view
            .data()
            .map(|data| timeline::messages(list(data, "messages")))
            .unwrap_or_default();
        let was = std::mem::replace(&mut open.messages, messages);
        open.pins_rev += 1;
        let round = round_of(&open.messages, &open.review);
        let task = round
            .and_then(|r| string(payload(r), "taskId"))
            .filter(|id| !id.is_empty());
        match task {
            Some(id) => open.tasks.set_query(
                object([("ids", Value::Array(vec![id.into()]))]),
                format!("task:{id}"),
            ),
            None => open.tasks.set_query(
                object([("threadId", open.thread.as_str().into())]),
                "tasks".into(),
            ),
        }
        let Some(round) = round.filter(|_| open.view.problem().is_none()) else {
            open.point.unmount();
            #[cfg(target_os = "macos")]
            open.shown.stop_pages();
            if self.composer.is_any_review() {
                self.suspend_composer();
            }
            return true;
        };
        open.tried = false;
        // The parts read before stay while they are the same: a comment changes none of them.
        let parts = list(payload(round), "parts");
        let read = round_of(&was, &open.review).map(|r| list(payload(r), "parts"));
        if read != Some(parts) {
            open.shown.read(parts);
        }
        if open.wide.is_some() && wide_part(open).is_none() {
            self.less_space();
            return true;
        }
        #[cfg(target_os = "macos")]
        open.shown.run_pages(
            list(payload(round), "parts"),
            open.wide.as_deref(),
            &session.link.endpoint.to_string(),
        );
        open.keep_box();
        if open.wide.is_none() {
            let (thread, review) = (open.thread.clone(), open.review.clone());
            self.open_review_composer(&thread, &review, OVERALL);
        }
        true
    }

    /// Judge.tsx `More space`: one part takes the whole window.
    fn more_space(&mut self, slot: String) {
        let Some(open) = self.navigation.review.as_deref_mut() else {
            return;
        };
        open.wide = Some(slot);
        open.point.close();
        open.point.unmount();
        self.restart_pages();
        // The box for the whole review goes with its page, and what was not sent with it.
        if self.composer.is_any_review() {
            self.suspend_composer();
        }
    }

    /// `Done` there.
    fn less_space(&mut self) {
        let Some(open) = self.navigation.review.as_deref_mut() else {
            return;
        };
        open.wide = None;
        open.point.unmount();
        let (thread, review) = (open.thread.clone(), open.review.clone());
        self.restart_pages();
        self.open_review_composer(&thread, &review, OVERALL);
    }

    /// The old page is built anew on the way in and out, so its pages start afresh.
    fn restart_pages(&mut self) {
        #[cfg(target_os = "macos")]
        if let (Ok(session), Some(open)) = (&self.status, &mut self.navigation.review) {
            open.shown.stop_pages();
            if let Some(round) = round_of(&open.messages, &open.review) {
                let parts = list(payload(round), "parts");
                let ours = session.link.endpoint.to_string();
                open.shown.run_pages(parts, open.wide.as_deref(), &ours);
            }
            open.keep_box();
        }
    }

    fn send_verdict(&mut self, rejects: bool) {
        let (Ok(session), Some(commands), Some(open)) =
            (&self.status, &self.commands, &mut self.navigation.review)
        else {
            return;
        };
        let note = open.reason.text.trim_matches(content::js_space).to_owned();
        if rejects && note.is_empty() {
            return;
        }
        let mut verdict = vec![
            (
                "decision".into(),
                if rejects { "reject" } else { "approve" }.into(),
            ),
            ("resolvesMessageId".into(), open.review.as_str().into()),
        ];
        if rejects {
            verdict.push(("note".into(), note.into()));
        }
        let body = object([
            ("threadId", open.thread.as_str().into()),
            ("verdict", Value::Object(verdict.into_iter().collect())),
        ]);
        let write = reader::Write::message(body, NOT_SENT);
        if let Some(pending) = dispatch(commands, session, write) {
            open.sending.push((rejects, Some(pending)));
        }
    }
}

/// What the page calls people: `You`, a first name or `Someone`.
struct Names<'a> {
    you: &'a str,
    people: std::collections::HashMap<&'a str, marks::Sender<'a>>,
}

impl Names<'_> {
    fn first(&self, id: &str) -> String {
        if id == self.you {
            return "You".into();
        }
        self.people.get(id).map_or_else(
            || "Someone".into(),
            |p| p.name.split(' ').next().unwrap_or_default().to_owned(),
        )
    }

    /// `you` in the middle of a line.
    fn inside(&self, id: &str) -> String {
        if id == self.you {
            "you".into()
        } else {
            self.first(id)
        }
    }
}

fn words(words: impl Into<String>, font: rune::TextStyle, color: rune::Color) -> El {
    text(words.into())
        .font(font)
        .color(color)
        .wrap()
        .shrink()
        .select_text()
}

/// One line that ends in `…` when there is no room for it.
fn line(words: &str, font: rune::TextStyle, color: rune::Color) -> El {
    text(words.to_owned())
        .font(font)
        .color(color)
        .truncate()
        .shrink()
        .select_text()
}

fn strong() -> rune::TextStyle {
    crate::design::Theme::semibold(theme().t_strong)
}

/// Inline `.since-h` / `.overall-h` sits in a block whose line-box strut is `--t-body`.
fn box_heading() -> rune::TextStyle {
    let mut font = strong();
    font.line_height = theme().t_body.line_height;
    font
}

fn back_chip(thread: &str) -> El {
    let back = Route::conversation(thread.to_owned());
    // A chip holds itself to the top of its row; this one is centred with the line.
    row().child(marks::chip_button("review-back", "Thread").on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.go(back.clone(), tx);
        },
    ))
}

/// app.css `.rev-head`.
fn head_frame() -> El {
    let t = theme();
    row()
        .key("review-head")
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_6)
        .py(t.sp_4)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
}

/// app.css `.rev-scroll`.
fn scroll_frame(key: &str) -> El {
    let t = theme();
    page::scrolls_by_keys(format!("review-scroll-{key}"))
        .w_full()
        .grow(1.)
        .min_h(0.)
        .px(t.sp_6)
        .pt(t.sp_6)
        .pb(t.sp_9)
        .fill(t.sunk)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

/// app.css `.rev-scroll` around `.rev-in`.
fn scrolled(key: &str, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    scroll_frame(key).items_center().child(
        col()
            .key("review-in")
            .w_full()
            .max_w(1240.) // app.css .rev-in
            .gap(t.sp_5)
            .children(parts),
    )
}

/// A bordered box on the grey page.
fn panel(key: &str, line: rune::Color) -> El {
    let t = theme();
    col()
        .key(key.to_owned())
        .w_full()
        .radius(t.r)
        .border(t.line_w, line)
        .border_layout()
        .fill(t.surface)
}

fn open(state: &mut State) -> Option<&mut Open> {
    state.navigation.review.as_deref_mut()
}

fn decision_approved(v: &Value) -> bool {
    string(payload(v), "decision") == Some("approve")
}

/// Everything resolved for one render of the review page.
struct ShownReview<'a> {
    open: &'a Open,
    you: &'a str,
    names: Names<'a>,
    rounds: Vec<&'a Value>,
    review: &'a Value,
    from: &'a str,
    resolving: std::collections::HashMap<&'a str, &'a Value>,
    verdict: Option<&'a Value>,
    approved: bool,
    unanswered: usize,
    reviewer: Option<&'a str>,
    yours: bool,
    next: Option<&'a Value>,
    task: Option<&'a Value>,
}

impl<'a> ShownReview<'a> {
    fn verdict_of(&self, message: &Value) -> Option<&'a Value> {
        let verdict = *self.resolving.get(id(message))?;
        (string(verdict, "type") == Some("verdict")).then_some(verdict)
    }

    fn open_pins(&self, round: &Value, index: usize, approved: bool) -> usize {
        pins_of(
            round,
            &self.open.messages,
            flags_before(&self.rounds, index),
            approved,
        )
        .iter()
        .filter(|p| p.state == PinState::Open)
        .count()
    }

    fn look_at(&self, message: &str) -> impl Fn(&mut State, &mut Tx) + 'static {
        let route = Route::review(self.open.thread.clone(), message.to_owned());
        move |s: &mut State, tx: &mut Tx| {
            s.go(route.clone(), tx);
        }
    }
}

fn verdict_view(ctx: &ShownReview) -> El {
    let t = theme();
    let mut act = row()
        .key("review-verdict")
        .role("region")
        .label("Verdict")
        .items_center()
        .gap(t.sp_3);
    let said = |words: String| marks::chip(marks::Chip::Quiet, &words);
    if ctx.verdict.is_none() && ctx.unanswered > 0 {
        act = act.child(words(format!("{} open", ctx.unanswered), t.t_meta, t.wait));
    }
    match ctx.verdict {
        Some(_) if ctx.approved => {
            let closed = ctx
                .task
                .is_some_and(|task| string(task, "state") == Some("done"));
            let comments = if ctx.unanswered == 1 {
                "comment"
            } else {
                "comments"
            };
            let line = [
                Some("Approved".into()),
                closed.then(|| "work item closed".into()),
                (ctx.unanswered > 0).then(|| format!("{} unanswered {comments}", ctx.unanswered)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<String>>()
            .join(" · ");
            act.child(said(line))
        }
        Some(_) => act.child(said(format!(
            "Rejected · sent to {}",
            ctx.names.first(ctx.from)
        ))),
        None if ctx.yours => act
            .child(
                button("review-reject", "Reject")
                    .expanded(ctx.open.rejecting)
                    .on_press(|s: &mut State| {
                        if let Some(open) = self::open(s) {
                            open.rejecting = true;
                        }
                    }),
            )
            .child(
                accent("review-approve", "Approve").on_press(|s: &mut State| s.send_verdict(false)),
            ),
        None => act.child(said(match ctx.reviewer {
            Some(r) => format!("Needs review by {}", ctx.names.first(r)),
            None => "Needs review".into(),
        })),
    }
}

fn header_view(ctx: &ShownReview) -> El {
    let t = theme();
    let numbered =
        (ctx.rounds.len() > 1 || ctx.next.is_some()).then(|| format!("round {}", ctx.rounds.len()));
    let stage = [
        Some("Review"),
        string(ctx.review, "stage"),
        numbered.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let title = string(ctx.review, "title").unwrap_or_default();
    let raised_by = [
        ctx.names.people.get(ctx.from).map(|p| p.name),
        ctx.task.and_then(|task| string(task, "title")),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");

    // app.css `.rev-head`: the chip and the stage keep their width, so a narrow window pushes
    // the verdict off the edge rather than drawing it over them.
    let mut header = head_frame()
        .child(back_chip(&ctx.open.thread))
        .child(text(stage).font(t.t_label).color(t.ink_3).select_text())
        .child(page::head_title(title).help(title.to_owned()).select_text())
        // The title and byline shrink in proportion to their text widths. Extra space
        // after the byline pushes the verdict right (.rev-act's auto margin).
        .child(
            line(&raised_by, t.t_meta, t.ink_3)
                .grow(1.)
                .min_w(0.)
                .flex_basis(rune::text::measure(&raised_by, &[], t.t_meta, None).0),
        )
        .child(verdict_view(ctx));
    if ctx.open.rejecting && ctx.verdict.is_none() {
        header = header.child(surfaces::reject(
            &ctx.open.reason,
            &ctx.names.first(ctx.from),
            ctx.open.reason_height,
            |field| field.bind_field(|s: &mut State| self::open(s).map(|open| &mut open.reason)),
            |s: &mut State, height, _| {
                if let Some(open) = self::open(s) {
                    open.reason_height = height;
                }
            },
            |s: &mut State, _| {
                if let Some(open) = self::open(s) {
                    open.rejecting = false;
                }
            },
            |s: &mut State, _| s.send_verdict(true),
        ));
    }
    header
}

fn previous_round_view(ctx: &ShownReview) -> Option<El> {
    let [.., previous, _] = ctx.rounds[..] else {
        return None;
    };
    let t = theme();
    let number = ctx.rounds.len() - 1;
    let decided = ctx.verdict_of(previous);
    let head = match decided {
        Some(v) => format!(
            "Round {number} · {} by {}",
            if decision_approved(v) {
                "approved"
            } else {
                "rejected"
            },
            ctx.names.inside(sender(v))
        ),
        None => format!("Round {number} · not decided"),
    };
    let note = decided
        .and_then(|v| string(payload(v), "note"))
        .filter(|n| !n.is_empty())
        .map(|n| format!("\"{}\"", first_sentence(n)));
    let there = ctx.open_pins(
        previous,
        ctx.rounds.len() - 2,
        decided.is_some_and(decision_approved),
    );
    let left = match there {
        0 => "No questions open there".into(),
        1 => "1 question still open there".into(),
        n => format!("{n} questions still open there"),
    };
    let meta = format!("{left} · open round {number} ›");
    let label = [Some(head.as_str()), note.as_deref(), Some(meta.as_str())]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    Some(
        tight_col()
            .key("review-previous")
            .role("button")
            .label(label)
            .focusable(true)
            .press_on_return()
            .items_start()
            .w_full()
            .px(t.sp_4)
            .py(t.sp_3)
            .radius(t.r)
            .border(t.line_w, t.line_strong)
            .border_dash(3., 3.)
            .border_layout()
            .hover_fill(t.surface)
            .child(words(head, t.t_label, t.ink_3))
            .children(note.map(|note| words(note, t.t_body, t.ink_2)))
            .child(words(meta, t.t_meta, t.ink_3))
            .on_press(ctx.look_at(id(previous))),
    )
}

fn rejected_view(ctx: &ShownReview) -> Option<El> {
    let v = ctx.verdict.filter(|_| !ctx.approved)?;
    let t = theme();
    let by_you = sender(v) == ctx.you;
    let who = if by_you {
        "You".into()
    } else {
        ctx.names.first(sender(v))
    };
    let head = format!(
        "{who} rejected this · {}'s session has {} reason",
        ctx.names.first(ctx.from),
        if by_you { "your" } else { "the" }
    );
    let after = match ctx.next {
        Some(next) => {
            let number = ctx.rounds.len() + 1;
            let answered = format!(
                "{} answered with round {number} · open round {number} ›",
                ctx.names.first(ctx.from)
            );
            pressable("review-next", &answered)
                .justify_start()
                .child(words(answered.clone(), t.t_meta, t.ink_3))
                .on_press(ctx.look_at(id(next)))
        }
        None => words(
            format!("{} answers in this thread.", ctx.names.first(ctx.from)),
            t.t_meta,
            t.ink_3,
        ),
    };
    Some(
        panel("review-rejected", t.line_strong)
            .px(t.sp_5)
            .py(t.sp_4)
            .gap(t.sp_2)
            .child(words(head, t.t_label, t.ink_3))
            .child(
                words(
                    string(payload(v), "note").unwrap_or_default(),
                    t.t_body,
                    t.ink,
                )
                .max_w(t.measure(t.t_body)),
            )
            .child(after),
    )
}

fn changed_view(ctx: &ShownReview) -> Option<El> {
    let changed = list(ctx.review, "changed");
    if changed.is_empty() {
        return None;
    }
    let t = theme();
    let items = changed.iter().filter_map(Value::as_str).map(|item| {
        row()
            .items_start()
            .child(list_bullet())
            .child(words(item, t.t_body, t.ink_2).min_w(0.))
    });
    Some(
        panel("review-changed", t.line)
            .px(t.sp_5)
            .py(t.sp_4)
            .child(words(
                format!("Changed since round {}", ctx.rounds.len() - 1),
                box_heading(),
                t.ink,
            ))
            .child(col().mt(t.sp_2).children(items)),
    )
}

fn loop_view(task: &Value) -> Option<El> {
    let closes: Vec<_> = list(task, "doneWhen")
        .iter()
        .map(content::to_close)
        .collect();
    let reasons: Vec<_> = list(task, "reasons")
        .iter()
        .map(content::to_reason)
        .collect();
    if closes.is_empty() && reasons.is_empty() {
        return None;
    }
    let t = theme();
    let left = (!closes.is_empty())
        .then(|| content::closes(content::Place::Review, "How this closes", &closes));
    let right = (!reasons.is_empty()).then(|| content::reasons(content::Place::Review, &reasons));
    Some(
        el().key("review-loop")
            .equal_columns(2)
            .w_full()
            .gap(t.sp_6)
            .py(t.sp_4)
            .border_sides([t.line_w, 0., t.line_w, 0.], t.line)
            .border_layout()
            .child(col().min_w(0.).children(left))
            .child(col().min_w(0.).children(right)),
    )
}

fn overall_view(state: &State, open: &Open) -> Option<El> {
    if !state.composer.is_review(&open.thread, &open.review) {
        return None;
    }
    let t = theme();
    Some(
        panel("review-overall", t.line)
            .padding(t.sp_5)
            .gap(t.sp_3)
            .child(words("Anything overall?", box_heading(), t.ink))
            .child(compose::bare(crate::composer::view_in(
                state,
                OVERALL.placeholder,
            ))),
    )
}

fn names_of(open: &Open) -> Names<'_> {
    let you = open
        .me
        .data()
        .and_then(|m| string(m.get("user")?, "id"))
        .unwrap_or_default();
    let people = open.people.data().and_then(Value::as_array);
    Names {
        you,
        people: reader::people_of(people.map(Vec::as_slice).unwrap_or_default()),
    }
}

/// The part that has the whole window, while the review still has it.
fn wide_part(open: &Open) -> Option<(usize, String, &Value)> {
    let wide = open.wide.as_deref()?;
    let parts = list(payload(open.round()?), "parts");
    parts::slots(parts)
        .enumerate()
        .find(|(_, (slot, _))| slot == wide)
        .map(|(index, (slot, part))| (index, slot, part))
}

/// app.css `.wide`: one part over the whole window.
pub(crate) fn wide(state: &State, cx: &Cx<State>) -> Option<El> {
    let t = theme();
    let (Ok(_), Some(open)) = (&state.status, &state.navigation.review) else {
        return None;
    };
    if open.view.problem().is_some() {
        return None;
    }
    let (index, slot, part) = wide_part(open)?;
    let round = open.round()?;
    let preview = string(part, "kind") == Some("preview");
    let names = names_of(open);
    let pins = open.pins();
    let layer = pins::Layer {
        cx,
        open,
        pins: &pins,
        names: &names,
    };

    let of = |field| string(part, field).unwrap_or_default();
    let mut bar = row()
        .key("wide-bar")
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_5)
        .py(t.sp_3)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .child(text(of("label").to_owned()).font(t.t_label).color(t.ink_3))
        .child(line(&open.shown.title(index, part), t.t_meta, t.ink_3));
    #[cfg(target_os = "macos")]
    {
        // The desktop window's own buttons are in this corner, and the bar moves the window.
        bar = bar.pl(crate::window_state::BUTTONS_END).window_drag();
    }
    if preview {
        let tools = DEVICES.iter().map(|&(name, width)| {
            tool(format!("review-device-{name}"), name, open.device == width).on_press(
                move |s: &mut State| {
                    if let Some(open) = self::open(s) {
                        open.device = width;
                    }
                },
            )
        });
        bar = bar.child(row().grow(1.)).child(
            row()
                .items_center()
                .gap(t.sp_1)
                .no_window_drag()
                .children(tools),
        );
    }
    let bar = bar.child(row().grow(1.)).child(
        row()
            .no_window_drag()
            .child(button("review-done", "Done").on_press(|s: &mut State| s.less_space())),
    );

    let shown = col()
        .key(format!("wide-part-{slot}"))
        .radius(t.r)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .box_shadow(t.sh_1[0])
        .child(open.shown.body(id(round), index, &slot, part, &layer, true));
    let shown = if preview {
        shown.w(open.device + 2. * t.line_w).max_w_full()
    } else {
        shown.w_full()
    };
    Some(
        col()
            .key("review-wide")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .fill(t.canvas)
            .on_background_press(|_: &mut State| {})
            .child(bar)
            .child(
                page::scrolls_by_keys("wide-body")
                    .w_full()
                    .grow(1.)
                    .min_h(0.)
                    .padding(t.sp_5)
                    .items_center()
                    .fill(t.sunk)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(shown),
            ),
    )
}

pub(crate) fn view(state: &State, cx: &Cx<State>, base: El) -> El {
    let t = theme();
    let (Ok(_), Some(open)) = (&state.status, &state.navigation.review) else {
        return base;
    };
    let page = col().key("review").w_full().h_full().min_h(0.);
    let problem = open.view.problem();
    let rounds = rounds_of(&open.messages, &open.review);
    let round = match (problem, rounds.last()) {
        (None, Some(round)) => *round,
        (None, None) if open.view.data().is_none() => return base.child(page),
        _ => {
            let failed = surfaces::failed(
                "review-failed",
                "This review",
                open.view.reason().unwrap_or(NOT_THERE),
                open.tried,
                |s: &mut State, _| {
                    if let Some(open) = self::open(s) {
                        open.tried = true;
                        open.view.reload();
                    }
                },
            );
            return base.child(
                page.child(head_frame().child(back_chip(&open.thread)))
                    .child(scroll_frame("failed").child(failed)),
            );
        }
    };

    // Judge.tsx: the wide view replaces the whole page.
    if wide_part(open).is_some() {
        return base.child(page);
    }
    let names = names_of(open);
    let review = payload(round);
    let round_id = id(round);
    let from = sender(round);
    let resolving = timeline::resolving(&open.messages);
    let verdict = resolving
        .get(round_id)
        .copied()
        .filter(|v| string(v, "type") == Some("verdict"));
    let approved = verdict.is_some_and(decision_approved);
    let pins = pins_of(
        round,
        &open.messages,
        flags_before(&rounds, rounds.len() - 1),
        approved,
    );
    let unanswered = pins.iter().filter(|p| p.state == PinState::Open).count();
    let reviewer = string(review, "reviewer").filter(|r| !r.is_empty());
    let yours = from != names.you && reviewer.is_none_or(|r| r == names.you);
    let next = next_round_of(&open.messages, round_id);
    let task = task_of(&open.tasks);

    let ctx = ShownReview {
        open,
        you: names.you,
        names,
        rounds,
        review,
        from,
        resolving,
        verdict,
        approved,
        unanswered,
        reviewer,
        yours,
        next,
        task,
    };

    let mut body = Vec::new();
    body.extend(previous_round_view(&ctx));
    body.extend(rejected_view(&ctx));
    for said in list(review, "reasoning").iter().filter_map(Value::as_str) {
        body.push(words(said, t.t_lead, t.ink_2).max_w(t.measure(t.t_lead)));
    }
    body.extend(changed_view(&ctx));
    body.extend(task.and_then(loop_view));
    let layer = pins::Layer {
        cx,
        open,
        pins: &pins,
        names: &ctx.names,
    };
    body.extend(open.shown.view(round_id, list(review, "parts"), &layer));
    body.extend(pins::questions(round_id, open.pins_rev, &pins, &ctx.names));
    body.extend(overall_view(state, open));

    let sent = open
        .problem
        .as_ref()
        .filter(|why| !why.is_empty())
        .map(|problem| {
            // app.css .composer-problem
            row()
                .key("review-problem")
                .w_full()
                .px(t.sp_6)
                .pt(t.sp_2)
                .child(words(problem.clone(), t.t_meta, t.ink_2))
        });
    base.child(
        page.child(header_view(&ctx))
            .children(sent)
            .child(scrolled(round_id, body)),
    )
}

#[cfg(test)]
mod tests;
