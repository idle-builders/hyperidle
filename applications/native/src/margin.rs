//! Think.tsx's comments: the document's thread and the tasks handed off from it, the words each
//! comment is about, and the cards in the margin, level with the first line they are about.

#[path = "comment_change.rs"]
mod change;
#[path = "comment_start.rs"]
mod start;
pub(crate) use start::READ;
use start::{NEW, PICKED};

use super::*;
use crate::comments::{self, Comment, Segments, Task};
use crate::composer::mention::{self, Mentionable};
use crate::design::controls::{self, Kind, Size};
use crate::design::{margin as look, marks, page, surfaces, theme};
use crate::route::Route;
use crate::sidebar_data::task_state;
use crate::sidebar_lists::state_words;
use crate::{app::Session, design::content, timeline};
use hyperidle_editor::{Block, Pos};
use rune::col;
use rune::{PointerEvent, TextEdit};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

const REPLY: &str = "comment-reply";
const PAGE_AT: &str = "comment-page";
const BODY_AT: &str = "comment-body";
const NOT_STARTED: &str = "The comment could not start.";
const NOT_SENT: &str = "It did not send.";

/// What the server answers: the data, or why it refused.
type Answered = Result<Value, Option<String>>;

struct Call(&'static str, Value);
impl Request for Call {
    type Output = Answered;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answered> {
        crate::reader::ask(
            client,
            &session.link,
            &format!("actions/{}", self.0),
            &self.1,
        )
    }
}

/// The save that left with a write has not landed, so the write must not go.
fn unsaved(save: &mut Option<Pending<Answer>>) -> bool {
    save.is_some()
        && !matches!(
            Pending::poll(save, navigation::UNSENT),
            Some(Ok(Some(Ok(_))))
        )
}

/// A comment's message, with its thread made first when the document has none.
struct Send {
    save: Option<Pending<Answer>>,
    thread: Option<String>,
    made: std::sync::mpsc::Sender<()>,
    wake: rune::Waker,
    document: String,
    title: String,
    words: String,
    anchor: Value,
    /// The change proposed with the words.
    change: Option<Value>,
    comment: String,
}

impl Request for Send {
    /// The comment it went to, or why it did not.
    type Output = Result<String, String>;
    fn writes(&self) -> bool {
        true
    }
    fn run(mut self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        // On leaving, the screen can no longer poll the save. The worker runs
        // these writes in order, so its answer is ready when the reply runs.
        if unsaved(&mut self.save) {
            return Err(navigation::UNSENT);
        }
        let refused = |why: Option<String>, or: &str| why.unwrap_or_else(|| or.to_owned());
        let thread = match self.thread {
            Some(thread) => thread,
            None => {
                let host = object([
                    ("kind", "document".into()),
                    ("id", self.document.as_str().into()),
                ]);
                let body = object([("host", host), ("title", self.title.as_str().into())]);
                let made = Call("adjust_thread", body).run(client, session)?;
                match made {
                    Ok(data) => {
                        // The page looks for the new thread before the first message answers.
                        if self.made.send(()).is_ok() {
                            (self.wake)();
                        }
                        data.get("thread")
                            .and_then(|t| string(t, "id"))
                            .ok_or(NOT_STARTED)?
                            .to_owned()
                    }
                    Err(why) => return Ok(Err(refused(why, NOT_STARTED))),
                }
            }
        };
        let fields = [
            ("threadId", thread.as_str().into()),
            ("text", self.words.as_str().into()),
            ("anchor", self.anchor),
        ];
        let change = self.change.map(|change| ("change", change));
        let fields = fields.into_iter().chain(change);
        let body = Value::Object(fields.map(|(k, v)| (k.to_owned(), v)).collect());
        Ok(match Call("send_message", body).run(client, session)? {
            Ok(_) => Ok(self.comment),
            Err(why) => Err(refused(why, NOT_SENT)),
        })
    }
}

/// A comment waiting for the document to be saved before it is sent.
struct Posting {
    field: u64,
    comment: String,
    words: String,
    /// What the covered text should become, when a change to it was typed.
    to: Option<String>,
    /// The selected stretch when Send was pressed, before the document save.
    spot: (usize, usize),
}

/// One block's words that comment `0` is about, as bytes of the drawn text.
type Words = (usize, Range<usize>);

/// Where a comment's text is.
#[derive(Default)]
struct Place {
    /// Bytes of the Markdown.
    range: Option<Range<usize>>,
    words: Vec<Words>,
}

/// The original Markdown offsets and the start of the selection on screen.
struct Picked {
    spot: (usize, usize),
    start: Place,
}

/// The document's thread, read with its tasks.
struct Thread {
    id: String,
    page: Load,
    tasks: Load,
    page_answered: bool,
    tasks_answered: bool,
}

impl Thread {
    // Promise.all waits for both reads. An unreadable reply discards the whole pair.
    fn poll(&mut self) -> bool {
        if self.page.pending() {
            self.page_answered = self.page.poll();
        }
        if self.tasks.pending() {
            self.tasks_answered = self.tasks.poll();
        }
        if self.page_answered && self.tasks_answered {
            self.page_answered = false;
            self.tasks_answered = false;
            return true;
        }
        false
    }
}

pub(super) struct Margin {
    document: String,
    link: Connection,
    wake: rune::Waker,
    /// `search_threads`: which thread is the document's.
    found: Load,
    made: std::sync::mpsc::Receiver<()>,
    created: std::sync::mpsc::Sender<()>,
    thread: Option<Thread>,
    comments: Vec<Comment>,
    tasks: Vec<Task>,
    /// Beside each comment.
    places: Vec<Place>,
    /// The Markdown the places are in.
    spelled: String,
    /// The reading revision `spelled` was made from, so reading does not spell again.
    spelled_rev: Option<u64>,
    pub(super) hidden: bool,
    /// The open comment, or [`NEW`] for the one being written.
    front: Option<String>,
    /// What the open comment covers since it was made or its ends dragged, as a pin's spot.
    held: Option<(usize, usize)>,
    /// Where `held` is.
    front_place: Place,
    /// The words picked, for their `Comment` button.
    picked: Option<Picked>,
    /// How the words of the text are found in `spelled`, until either changes.
    segments: Option<Segments>,
    /// The piece of the text the pointer was last on, and how far down the page it is.
    over: Option<(usize, f32)>,
    /// Where the top of the page is in the window, as the pointer last saw it.
    page_top: f32,
    /// The end of the highlight being dragged.
    drag: Option<u8>,
    /// The chosen row of the box's picker.
    choice: usize,
    /// The comment whose resolving can be undone.
    resolved: Option<String>,
    /// The comment the pointer is on.
    hover: Option<String>,
    say: TextEdit,
    /// What the covered text should become, while a change is proposed with the words.
    to: Option<TextEdit>,
    /// The message whose change waits for the document to be saved before it is applied.
    apply: Option<String>,
    /// A change being applied or dismissed, and whether it writes the text.
    deciding: Option<Pending<change::Settled>>,
    writing_change: bool,
    post: Option<Posting>,
    unanswered: Option<u64>,
    sending: Vec<(u64, Pending<<Send as Request>::Output>)>,
    /// The comment being resolved, or brought back, and the server's answer to come.
    resolving: Option<(String, bool)>,
    answering: Option<Pending<Answered>>,
    /// Where the layout last found things, from the page's top left: each comment's lines, the
    /// height of its card, how far down its card would like to be, and the top of the text.
    lines: HashMap<String, Vec<[f32; 4]>>,
    heights: HashMap<String, f32>,
    /// Think.tsx places cards after a page render. The open field can grow or shrink on
    /// its own between renders, leaving the other cards where they were.
    placed: Option<f32>,
    tops: HashMap<String, f32>,
    /// The start and exclusive end of each piece of the text.
    pieces: Vec<(usize, usize)>,
    /// The others' cursors, the body their places are in, and where each is drawn.
    mates: Vec<cursors::Drawn>,
    mates_in: String,
    mate_places: Vec<Place>,
    body_left: f32,
    body_top: f32,
    body_layout: ([f32; 3], bool),
}

fn read(
    link: &Connection,
    action: &'static str,
    input: Value,
    topics: &[&str],
    wake: rune::Waker,
) -> Load {
    Load::new(link, action, input.to_string(), topics, wake)
}

impl Margin {
    pub(super) fn new(document: &str, link: &Connection, wake: rune::Waker) -> Self {
        let host = object([("kind", "document".into()), ("id", document.into())]);
        let (created, made) = std::sync::mpsc::channel();
        let found = read(
            link,
            "search_threads",
            object([("host", host)]),
            &["conversations"],
            wake.clone(),
        );
        Self {
            document: document.to_owned(),
            link: link.clone(),
            wake,
            found,
            created,
            made,
            thread: None,
            comments: Vec::new(),
            tasks: Vec::new(),
            places: Vec::new(),
            spelled: String::new(),
            spelled_rev: None,
            hidden: false,
            front: None,
            held: None,
            front_place: Place::default(),
            picked: None,
            segments: None,
            over: None,
            page_top: 0.,
            drag: None,
            choice: 0,
            resolved: None,
            hover: None,
            say: TextEdit::default(),
            to: None,
            apply: None,
            deciding: None,
            writing_change: false,
            post: None,
            unanswered: None,
            sending: Vec::new(),
            resolving: None,
            answering: None,
            lines: HashMap::new(),
            heights: HashMap::new(),
            placed: None,
            tops: HashMap::new(),
            pieces: Vec::new(),
            mates: Vec::new(),
            mates_in: String::new(),
            mate_places: Vec::new(),
            body_left: 0.,
            body_top: 0.,
            body_layout: Default::default(),
        }
    }

    pub(super) fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        let thread = self.thread.iter_mut();
        std::iter::once(&mut self.found).chain(thread.flat_map(|t| [&mut t.page, &mut t.tasks]))
    }

    pub(super) fn topics(&self) -> impl Iterator<Item = String> + '_ {
        let thread = self.thread.iter();
        std::iter::once(&self.found)
            .chain(thread.flat_map(|t| [&t.page, &t.tasks]))
            .flat_map(|load| load.topics().iter().cloned())
    }

    fn open_thread(&mut self, id: &str) {
        if self.thread.as_ref().is_some_and(|t| t.id == id) {
            return;
        }
        let topic = format!("thread:{id}");
        let topics = [topic.as_str(), "tasks"];
        let link = &self.link;
        self.thread = Some(Thread {
            page_answered: false,
            tasks_answered: false,
            id: id.to_owned(),
            page: read(
                link,
                "open_thread",
                object([("id", id.into())]),
                &topics,
                self.wake.clone(),
            ),
            tasks: read(
                link,
                "search_tasks",
                object([("threadId", id.into())]),
                &topics,
                self.wake.clone(),
            ),
        });
    }

    /// Takes in what has been read and answered.
    pub(super) fn poll(&mut self) -> Polled {
        let mut polled = Polled::default();
        if self.made.try_recv().is_ok() {
            self.found.reload();
        }
        if self.found.poll() {
            polled.changed = true;
            let id = self
                .found
                .data()
                .and_then(Value::as_array)
                .and_then(|rows| string(rows.first()?, "id"))
                .map(str::to_owned);
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                self.open_thread(&id);
            } else {
                self.thread = None;
            }
        }
        if let Some(thread) = &mut self.thread
            && thread.poll()
        {
            polled.changed = true;
            if thread.tasks.problem().is_none() {
                self.tasks = thread
                    .tasks
                    .data()
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .filter(|t| matches!(t.get("parentTaskId"), None | Some(Value::Null)))
                    .filter_map(task)
                    .collect();
            }
            if thread.page.problem().is_none() {
                let messages = thread
                    .page
                    .data()
                    .and_then(|d| d.get("messages")?.as_array())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                self.comments = comments::comments_of(messages, &self.document);
                if self.front.as_deref() != Some(NEW)
                    && !self
                        .comments
                        .iter()
                        .any(|c| !c.resolved && Some(&c.id) == self.front.as_ref())
                {
                    self.clear_box();
                }
                // Places are beside the comments: they are found again before they are read.
                self.places.clear();
                self.spelled_rev = None;
            }
        }
        if let Some(answer) = Pending::poll(&mut self.answering, navigation::UNSENT)
            && let Some((comment, resolved)) = self.resolving.take()
        {
            polled.changed = true;
            // The old `call` throws when nothing answers, and then nothing changes.
            if answer.is_ok() {
                self.resolved = resolved.then_some(comment);
                if resolved {
                    self.turn_to(None);
                }
                self.reread();
            }
        }
        if let Some(answer) = Pending::poll(&mut self.deciding, navigation::UNSENT) {
            polled.changed = true;
            // Nothing answered: nothing changes, as with resolving.
            if let Ok(done) = answer {
                if done.answered {
                    self.reread();
                }
                polled.settled = Some(done);
            }
        }
        for (field, pending) in std::mem::take(&mut self.sending) {
            let Some(answer) = pending.try_answer(navigation::UNSENT) else {
                self.sending.push((field, pending));
                continue;
            };
            polled.changed = true;
            let same_box = self.say.model_id() == field;
            match answer {
                Ok(Ok(comment)) => {
                    if self.front.as_ref() == Some(&comment) {
                        if same_box {
                            self.say.clear();
                            self.to = None;
                        }
                        self.held = None;
                    } else {
                        self.open(comment);
                    }
                    self.reread();
                    polled.sent = Some(Ok(()));
                }
                Ok(Err(why)) => polled.sent = Some(Err(why)),
                // A rejected fetch never gets past await in Field.post. Only this box
                // stays busy, until it is unmounted.
                Err(_) if same_box => self.unanswered = Some(field),
                Err(_) => (),
            }
        }
        polled
    }

    fn reread(&mut self) {
        if let Some(thread) = &mut self.thread {
            thread.page.reload();
            thread.tasks.reload();
        }
    }

    /// A save the post was waiting for did not go through: the words stay in the box.
    pub(super) fn save_failed(&mut self) {
        self.post = None;
        self.apply = None;
    }

    pub(super) fn save_unanswered(&mut self) {
        if let Some(post) = &self.post {
            self.unanswered = Some(post.field);
        }
        self.save_failed();
    }

    pub(super) fn waits_for_save(&self) -> bool {
        self.post.is_some() || self.apply.is_some()
    }

    /// A change's text is on its way into the document: nothing else is saved meanwhile.
    pub(super) fn applying(&self) -> bool {
        self.writing_change && self.deciding.is_some()
    }

    /// The change of `message` is asked for again, once the newer text is there.
    pub(super) fn apply_again(&mut self, message: String) {
        self.apply = Some(message);
    }

    /// The text is about to read `now`: what is held by its place in it goes to its words there.
    /// What loses its words is let go; a comment waiting to be posted stays in its box.
    pub(super) fn carry(&mut self, now: &str) {
        // The block under the pointer can be another one now, or at another height.
        self.over = None;
        let was = &self.spelled;
        let to = |spot| {
            let words = &was[comments::spot_bytes(was, spot)];
            let found = comments::find_pin(now, words, spot)?;
            Some(comments::spot_units(now, &found))
        };
        self.held = self.held.and_then(to);
        let picked = self.picked.as_ref().and_then(|p| to(p.spot));
        let post = self.post.as_ref().map(|p| to(p.spot));
        match (&mut self.picked, picked) {
            (Some(picked), Some(spot)) => picked.spot = spot,
            _ => self.picked = None,
        }
        if let (Some(posting), Some(spot)) = (&mut self.post, post) {
            match spot {
                Some(spot) => posting.spot = spot,
                None => self.post = None,
            }
        }
    }

    /// Empties the box a comment or reply is written in.
    pub(super) fn clear_box(&mut self) {
        self.choice = 0;
        self.say = TextEdit::default();
        self.to = None;
    }

    fn busy(&self) -> bool {
        self.post.is_some()
            || self
                .sending
                .iter()
                .any(|(field, _)| *field == self.say.model_id())
            || self.unanswered == Some(self.say.model_id())
    }

    /// The comments drawn: none while they are hidden, never a resolved one.
    fn shown(&self) -> impl Iterator<Item = usize> + '_ {
        let hidden = self.hidden;
        (0..self.comments.len()).filter(move |&i| !hidden && !self.comments[i].resolved)
    }

    pub(super) fn typing(&self) -> bool {
        self.say.focused || self.to.as_ref().is_some_and(|field| field.focused)
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Whether anything needs to know where words are.
    fn placing(&self) -> bool {
        !self.comments.is_empty()
            || !self.mates.is_empty()
            || self.picked.is_some()
            || self.front.as_deref() == Some(NEW)
    }

    /// Takes the others' cursors, placed in the server's `body`. True where that is a change.
    pub(super) fn set_mates(&mut self, body: &str, mates: Vec<cursors::Drawn>) -> bool {
        if mates == self.mates && (mates.is_empty() || body == self.mates_in) {
            return false;
        }
        self.mates = mates;
        body.clone_into(&mut self.mates_in);
        true
    }

    fn mate_places(&self) -> impl Iterator<Item = (&str, &Place)> {
        let keys = self.mates.iter().map(|m| m.key.as_str());
        keys.zip(&self.mate_places)
    }

    /// Finds every comment's words in `blocks`, whose Markdown is `self.spelled`.
    fn find(&mut self, blocks: &[Rc<Block>]) {
        let segments = Segments::of(blocks, &self.spelled);
        let spelled = &self.spelled;
        self.places = comments::locate(spelled, &self.comments)
            .into_iter()
            .map(|range| {
                let words = range
                    .as_ref()
                    .and_then(|r| segments.range(r))
                    .map_or_else(Vec::new, |(from, to)| words_between(blocks, from, to));
                Place { range, words }
            })
            .collect();
        self.mate_places = self
            .mates
            .iter()
            .map(|mate| {
                let at = cursors::moved(&self.mates_in, spelled, mate.at);
                let words = segments.place_at(at).map(|p| {
                    let shown = doc::shown_offset(&blocks[p.block], p.offset);
                    (p.block, shown..shown)
                });
                Place {
                    range: None,
                    words: words.into_iter().collect(),
                }
            })
            .collect();
        self.find_front(blocks, &segments);
        self.segments = Some(segments);
    }

    /// Takes the text as it is written, or as it reads when nothing is written.
    pub(super) fn follow_written(&mut self, field: &crate::field::Field) {
        if !self.placing() {
            self.segments = None;
            return;
        }
        self.spelled = field.markdown();
        self.spelled_rev = None;
        self.pieces = doc::piece_ranges(field.blocks());
        self.find(field.blocks());
    }

    pub(super) fn follow_read(&mut self, text: &Text) {
        if !self.placing() {
            self.segments = None;
            return;
        }
        if self.spelled_rev != Some(text.rev) {
            self.spell_read(text);
        }
        self.pieces = doc::piece_ranges(&text.blocks);
        self.find(&text.blocks);
    }

    /// The old page points at the editor's own spelling of the Markdown.
    fn spell_read(&mut self, text: &Text) {
        self.segments = None;
        self.spelled = text.editor.save();
        self.spelled_rev = Some(text.rev);
    }

    /// The editor's spelling of the text the places are in.
    pub(super) fn spelled(&self) -> &str {
        &self.spelled
    }

    /// The words to underline and highlight.
    pub(super) fn marks(&self) -> Rc<[doc::Comment]> {
        let mark = |id: &str, (block, range): &Words, open, bare| doc::Comment {
            block: *block,
            range: range.clone(),
            key: mark_key(id, *block),
            open,
            bare,
            hover: !open && !bare && self.hover.as_deref() == Some(id),
        };
        let picked = self.picked.iter().flat_map(|p| &p.start.words);
        let mut marks: Vec<doc::Comment> = self
            .drawn()
            .flat_map(|(id, place)| {
                let open = self.front.as_deref() == Some(id);
                place.words.iter().map(move |w| mark(id, w, open, false))
            })
            .chain(picked.map(|w| mark(PICKED, w, false, true)))
            .chain(
                self.mate_places()
                    .flat_map(|(id, p)| p.words.iter().map(move |w| mark(id, w, false, true))),
            )
            .collect();
        marks.sort_by_key(|c| c.block);
        marks.into()
    }

    /// Where each card stands: level with its first line, never on top of another. A comment
    /// whose text is gone stands at the top. `None` is the card being written.
    fn cards(&self) -> Vec<(Option<usize>, f32)> {
        let new = (self.front.as_deref() == Some(NEW)).then_some((None, NEW));
        let mut cards: Vec<(Option<usize>, f32)> = self
            .shown()
            .map(|i| (Some(i), self.comments[i].id.as_str()))
            .chain(new)
            .filter_map(|(i, id)| {
                let place = match i {
                    Some(i) => self.region(i),
                    None => Some(&self.front_place),
                };
                let gone = place.is_none_or(|p| p.words.is_empty());
                let top = if gone {
                    self.body_top
                } else {
                    *self.tops.get(id)?
                };
                Some((i, top))
            })
            .collect();
        cards.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut floor = f32::MIN;
        for (i, top) in &mut cards {
            *top = top.max(floor);
            let id = self.card_id(*i);
            let height = self
                .placed
                .filter(|_| self.front.as_deref() == Some(id))
                .or_else(|| self.heights.get(id).copied());
            floor = *top + height.unwrap_or(0.) + look::APART;
        }
        cards
    }

    /// The first Tab stop after the written text, in page order.
    pub(super) fn first_after_text(&self, key: &str) -> bool {
        if self.grip_lines().is_some() {
            return key == start::GRIPS[0];
        }
        if let Some(i) = self.cards().into_iter().filter_map(|(i, _)| i).min() {
            let id = &self.comments[i].id;
            return if self.front.as_ref() == Some(id) {
                key == "comment-also"
            } else {
                key.strip_prefix("open-comment-") == Some(id)
            };
        }
        if self.front.as_deref() == Some(NEW) {
            key == "comment-draft"
        } else if self.resolved.is_some() {
            key == "comment-undo"
        } else if self.add_button().is_some() {
            key == "comment-add"
        } else {
            key == "document-line"
        }
    }

    fn card_id(&self, i: Option<usize>) -> &str {
        i.map_or(NEW, |i| self.comments[i].id.as_str())
    }

    fn open(&mut self, id: String) {
        self.turn_to(Some(id));
    }

    /// The comment whose words are at (`x`, `y`) of the page.
    fn word_at(&self, x: f32, y: f32) -> Option<&str> {
        // ProseMirror orders inline decorations by start, then end. The last
        // decoration supplies data-comment where several cover the same word.
        self.shown()
            .filter(|&i| {
                self.region(i).is_some_and(|p| !p.words.is_empty())
                    && self.lines.get(&self.comments[i].id).is_some_and(|lines| {
                        lines
                            .iter()
                            .any(|[lx, ly, w, h]| x >= *lx && x < lx + w && y >= *ly && y < ly + h)
                    })
            })
            .max_by_key(|&i| self.region(i)?.range.as_ref().map(|r| (r.start, r.end)))
            .map(|i| self.comments[i].id.as_str())
    }

    /// A press on the page: on underlined words it opens their comment, outside the open
    /// comment's card it sends that back.
    fn pressed(&mut self, at: PointerEvent) -> bool {
        if at.x < 0. || at.y < 0. || at.x > at.w || at.y > at.h {
            return false;
        }
        // Any press lets the picked words go; a new selection picks again when released.
        let let_go = self.picked.take().is_some();
        let on_card = at.x >= at.w - look::WIDTH
            && self.cards().iter().any(|&(i, top)| {
                let height = self.heights.get(self.card_id(i));
                at.y >= top && at.y < top + height.copied().unwrap_or(0.)
            });
        if on_card {
            return let_go;
        }
        match self.word_at(at.x, at.y).map(str::to_owned) {
            Some(id) if self.front.as_ref() != Some(&id) => self.open(id),
            Some(_) => return let_go,
            // A press on the page does not give up a comment being written.
            None if self.front.as_deref().is_some_and(|front| front != NEW) => self.turn_to(None),
            None => return let_go,
        }
        true
    }

    fn pointed(&mut self, on: Option<(f32, f32)>) -> bool {
        let hover = on.and_then(|(x, y)| self.word_at(x, y)).map(str::to_owned);
        let changed = hover != self.hover;
        self.hover = hover;
        changed
    }
}

/// What changed when the margin was polled.
#[derive(Default)]
pub(super) struct Polled {
    pub(super) changed: bool,
    /// What a post came to: sent, or why not.
    pub(super) sent: Option<Result<(), String>>,
    /// What applying or dismissing a change came to.
    pub(super) settled: Option<change::Settled>,
}

fn mark_key(id: &str, block: usize) -> String {
    format!("cm:{id}:{block}")
}

/// The drawn bytes of each block between `from` and `to`.
fn words_between(blocks: &[Rc<Block>], from: Pos, to: Pos) -> Vec<Words> {
    (from.block..=to.block)
        .filter_map(|i| {
            let block: &Block = &blocks[i];
            let start = if i == from.block { from.offset } else { 0 };
            let end = if i == to.block {
                to.offset
            } else {
                block.len()
            };
            let drawn = |at| doc::shown_offset(block, at);
            (start < end).then(|| (i, drawn(start)..drawn(end)))
        })
        .collect()
}

fn task(row: &Value) -> Option<Task> {
    let field = |key| string(row, key).unwrap_or_default().to_owned();
    Some(Task {
        id: string(row, "id")?.to_owned(),
        title: field("title"),
        owner: field("ownerAgentId"),
        state: task_state(row).map_or("", state_words).to_owned(),
        created: field("createdAt"),
    })
}

#[cfg(test)]
#[path = "margin_tests.rs"]
mod tests;

fn margin(s: &mut State) -> Option<&mut Margin> {
    s.navigation.knowledge.open.as_mut().map(|o| &mut o.margin)
}

/// Asks the layout where the underlined words and the top of the text are, once they are drawn.
pub(super) fn measure(state: &State, tx: &mut Tx) {
    let Some(open) = &state.navigation.knowledge.open else {
        return;
    };
    let m = &open.margin;
    read_positions(m, tx, true);
}

fn read_positions(m: &Margin, tx: &mut Tx, place: bool) {
    if !m.placing() {
        return;
    }
    let mut keys = vec![PAGE_AT.to_owned(), BODY_AT.to_owned()];
    let picked = m.picked.as_ref().map(|p| (PICKED, &p.start));
    let found: Vec<(String, usize)> = m
        .drawn()
        .chain(picked)
        .chain(m.mate_places())
        .map(|(id, place)| {
            let words = &place.words;
            keys.extend(words.iter().map(|(block, _)| mark_key(id, *block)));
            (id.to_owned(), words.len())
        })
        .collect();
    tx.read_highlights_after_layout(
        page::SCROLL,
        keys,
        move |s: &mut State, batch, tx: &mut Tx| {
            let Some(m) = margin(s) else {
                return;
            };
            let (Some(view), Some(Some(at)), Some(Some(text))) = (
                batch.viewport_rect,
                batch.highlights.first(),
                batch.highlights.get(1),
            ) else {
                return tx.live_only();
            };
            let [left, top, ..] = at.window_rect;
            let body_top = text.window_rect[1] - top;
            let mut rest = batch.highlights[2..].iter();
            let mut changed = std::mem::replace(&mut m.body_top, body_top) != body_top;
            let body_left = text.window_rect[0] - left;
            changed |= std::mem::replace(&mut m.body_left, body_left) != body_left;
            // read_layout sees the last commit. Ask here, after this page render,
            // so a reply that just arrived is part of the height.
            if place && let Some(id) = m.front.clone() {
                tx.read_layout(format!("comment-{id}"), move |s: &mut State, rect, tx| {
                    if let Some(m) = margin(s)
                        && m.front.as_ref() == Some(&id)
                        && let Some([_, _, _, height]) = rect
                        && m.placed.replace(height) != Some(height)
                    {
                        return;
                    }
                    tx.live_only();
                });
            }
            for (id, count) in found {
                let words: Vec<_> = rest.by_ref().take(count).collect();
                let lines: Vec<[f32; 4]> = words
                    .iter()
                    .flat_map(|w| w.iter().flat_map(|w| &w.lines))
                    .map(|[x, y, w, h]| [x + view[0] - left, y + view[1] - top, *w, *h])
                    .collect();
                // Its first words may be scrolled out of what is drawn: the card stays.
                if place
                    && let Some(Some(first)) = words.first()
                    && let Some(line) = first.lines.first()
                {
                    let level = line[1] + view[1] - top - look::ABOVE;
                    changed |= m.tops.insert(id.clone(), level) != Some(level);
                }
                if m.lines.get(&id).map_or(&[][..], Vec::as_slice) != lines {
                    m.lines.insert(id, lines);
                    changed = true;
                }
            }
            if !changed {
                tx.live_only();
            }
        },
    );
}

/// The page's handlers: a press and the pointer find the underlined words.
pub(super) fn watch(page: El) -> El {
    page.on_any_press(|s: &mut State, _, at, tx: &mut Tx| {
        // The comment buttons and the grips are of the comments, not presses on the page.
        if start::on_control(tx) {
            return;
        }
        if margin(s).is_some_and(|m| m.pressed(at)) {
            measure(s, tx);
        }
    })
    .on_pointer_move_local(|s: &mut State, at, tx: &mut Tx| {
        let Some(m) = margin(s) else {
            return tx.live_only();
        };
        // Before the pieces of the text hear it: where they are is counted from here.
        m.page_top = at.window_y - at.y;
        if !m.pointed(Some((at.x, at.y))) {
            tx.live_only();
        }
    })
    .on_selection_change(|s: &mut State, change, tx: &mut Tx| s.selection_picked(change, tx))
}

/// A marker at the top of the page, and one at the top of the text for where the text starts.
pub(super) fn page_marker() -> El {
    look::marker(PAGE_AT)
}

/// Read the places again when the text changes size or scale.
pub(super) fn body(text: El) -> El {
    col()
        .key("document-comment-body")
        .w_full()
        .child(look::marker(BODY_AT))
        .child(text)
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx: &mut Tx| {
            // Scrolling moves both the text and the margin by the same amount.
            // The title wraps only while reading, so changing mode can move
            // the text without changing its size.
            let Some(open) = &mut s.navigation.knowledge.open else {
                return tx.live_only();
            };
            let layout = ([w, h, tx.scale()], open.editor.is_some());
            if open.margin.body_layout != layout {
                let previous = std::mem::replace(&mut open.margin.body_layout, layout);
                // The browser reflows the text on resize. The absolute card tops stay
                // where the last render put them until the page renders again.
                if previous.0[0] != 0. && previous.1 == layout.1 && previous.0[0] != w {
                    read_positions(&open.margin, tx, false);
                } else {
                    measure(s, tx);
                }
            } else {
                tx.live_only();
            }
        })
}

/// `Hide comments` and `Show comments`, once there is one.
pub(super) fn toggle(m: &Margin) -> Option<El> {
    if m.comments.is_empty() && !m.hidden {
        return None;
    }
    let label = if m.hidden {
        "Show comments"
    } else {
        "Hide comments"
    };
    let button = controls::tool_with("document-comments", crate::design::icons::bubble(), label);
    Some(button.on_press(|s: &mut State, tx: &mut Tx| {
        if let Some(m) = margin(s) {
            m.hidden = !m.hidden;
            if m.front.as_deref() != Some(NEW) {
                m.clear_box();
            }
            m.hover = None;
        }
        measure(s, tx);
    }))
}

/// Who is who in the margin.
struct People<'a> {
    you: &'a str,
    users: HashMap<&'a str, &'a Value>,
}

impl People<'_> {
    fn name(&self, id: &str) -> &str {
        if id == self.you {
            return "You";
        }
        let name = self.users.get(id).and_then(|u| string(u, "name"));
        name.map_or("Someone", |name| name.split(' ').next().unwrap_or(name))
    }

    fn full_name(&self, id: &str) -> &str {
        let user = self.users.get(id);
        user.and_then(|u| string(u, "name")).unwrap_or_default()
    }

    fn avatar(&self, id: &str) -> El {
        let user = self.users.get(id);
        let name = self.full_name(id);
        let face = if user.and_then(|u| string(u, "kind")) == Some("human") {
            marks::Face::Person
        } else {
            marks::Face::Other
        };
        marks::avatar(face, &marks::initials(name), marks::AvatarSize::Small)
    }
}

/// What stands beside the text, in the order the old page has it, which Tab walks.
pub(super) struct Beside {
    /// The grips of the open comment.
    pub grips: Vec<El>,
    pub column: El,
    /// The receipt of a resolved comment and the comment button.
    pub over: Vec<El>,
    /// app.css: the button stands over the waiting comments and under the open card.
    pub under_card: bool,
    /// How far down the cards reach.
    pub reach: f32,
}

pub(super) fn view(state: &State, open: &Open) -> Beside {
    let m = &open.margin;
    fn rows(load: &Load) -> HashMap<&str, &Value> {
        load.data()
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|u| Some((string(u, "id")?, u)))
            .collect()
    }
    let you = open
        .me
        .data()
        .and_then(|me| me.get("user"))
        .and_then(|u| string(u, "id"))
        .unwrap_or_default();
    let people = People {
        you,
        users: rows(&open.users),
    };
    let mut reach = 0f32;
    let mut furthest = 0f32;
    let mut placed = m.cards();
    // The old cards stand in the comments' own order, the new one last; down the page they
    // never overlap.
    placed.sort_by_key(|(i, _)| i.unwrap_or(usize::MAX));
    let slots: Vec<El> = placed
        .into_iter()
        .map(|(i, top)| {
            let id = m.card_id(i).to_owned();
            let slot = look::card(format!("comment-{id}"), top - reach);
            reach = top + m.heights.get(&id).copied().unwrap_or(0.);
            furthest = furthest.max(reach);
            let slot = match i.map(|i| &m.comments[i]) {
                None => look::open_card(slot).child(start::new_box(state, m)),
                Some(comment) if m.front.as_ref() == Some(&id) => {
                    let tasks = comments::tasks_in(&m.comments, &m.tasks, &id);
                    look::open_card(slot).children(thread_view(state, m, comment, &tasks, &people))
                }
                Some(comment) => slot.child(summary(comment, &people)),
            };
            slot.on_layout_tx(move |s: &mut State, [_, _, _, h], tx: &mut Tx| {
                if let Some(m) = margin(s)
                    && m.heights.get(&id) != Some(&h)
                {
                    m.heights.insert(id.clone(), h);
                    if m.front.as_ref() == Some(&id) {
                        m.placed.get_or_insert(h);
                    }
                } else {
                    tx.live_only();
                }
            })
        })
        .collect();
    let column = look::column(slots).min_h(furthest);
    let mut over = Vec::new();
    if m.resolved.is_some() {
        let undo = look::undo().on_press(|s: &mut State, tx: &mut Tx| {
            let comment = margin(s).and_then(|m| m.resolved.clone());
            if let Some(comment) = comment {
                resolve(s, &comment, false, tx);
            }
        });
        over.push(look::receipt(m.body_top, undo));
    }
    over.extend(m.add_button());
    let mut grips = m.grips();
    let edge = m.body_left + m.body_layout.0[0];
    for mate in &m.mates {
        if let Some(&[x, y, _, h]) = m.lines.get(&mate.key).and_then(|lines| lines.first()) {
            grips.extend(look::cursor(
                &mate.key,
                [x, y, h],
                edge,
                mate.name.as_deref(),
            ));
        }
    }
    Beside {
        grips,
        column,
        over,
        under_card: m.front.is_some(),
        reach: furthest,
    }
}

fn summary(comment: &Comment, people: &People) -> El {
    let mut who: Vec<&str> = Vec::new();
    for said in &comment.messages {
        if !who.contains(&said.sender.as_str()) {
            who.push(&said.sender);
        }
    }
    let count = comment.messages.len();
    let count = format!(
        "{count} {}",
        if count == 1 { "comment" } else { "comments" }
    );
    let last = comment.messages.last().map(|said| {
        let words = if said.text.is_empty() {
            "proposed a change"
        } else {
            &said.text
        };
        format!("{}: {words}", people.name(&said.sender))
    });
    let avatars = who.iter().map(|id| people.avatar(id)).collect();
    // The old button's name takes in the letters on its faces.
    let faces: String = who
        .iter()
        .map(|id| format!("{} ", marks::initials(people.full_name(id))))
        .collect();
    let id = comment.id.clone();
    look::summary(format!("open-comment-{id}"), &faces, avatars, &count, last).on_press(
        move |s: &mut State, tx: &mut Tx| {
            if let Some(m) = margin(s) {
                m.open(id.clone());
            }
            measure(s, tx);
        },
    )
}

/// An open comment: who said what, then a reply box.
fn thread_view(
    state: &State,
    m: &Margin,
    comment: &Comment,
    tasks: &[&Task],
    people: &People,
) -> Vec<El> {
    let t = theme();
    let clock = state.clock();
    let id = comment.id.clone();
    let also = look::also("comment-also", "Also in Conversations").on_press(
        |s: &mut State, tx: &mut Tx| {
            let thread = margin(s).and_then(|m| Some(m.thread.as_ref()?.id.clone()));
            if let Some(thread) = thread {
                s.go(Route::conversation(thread), tx);
            }
        },
    );
    let resolve_it = look::head_button("comment-resolve", "✓ Resolve", "✓ Resolve")
        .on_press(move |s: &mut State, tx: &mut Tx| resolve(s, &id, true, tx));
    let close = look::head_button("comment-close", "×", "Close comment").on_press(
        |s: &mut State, tx: &mut Tx| {
            if let Some(m) = margin(s) {
                m.turn_to(None);
            }
            measure(s, tx);
        },
    );
    let mut parts = vec![look::head(also, resolve_it, close)];
    parts.extend(comment.messages.iter().map(|said| {
        let body = (!said.text.is_empty()).then(|| {
            let mentions: Vec<&str> = said.mentions.iter().map(String::as_str).collect();
            let key = format!("comment-text-{}", said.id);
            content::prose(content::rich_text(
                &key,
                &said.text,
                &mentions,
                t.t_body,
                t.ink,
                crate::reader::follow,
            ))
        });
        let time = timeline::clock(&said.at, clock.now_ms, clock.utc_offset_secs);
        let message = look::message(
            people.avatar(&said.sender),
            people.name(&said.sender),
            &time,
            body,
        )
        .key(format!("comment-message-{}", said.id));
        match &said.change {
            Some(proposed) => look::turn(message, change::posted(&said.id, proposed, people)),
            None => message,
        }
    }));
    parts.extend(tasks.iter().map(|task| {
        let who = people.name(&task.owner).to_owned();
        let id = task.id.clone();
        look::task(
            format!("comment-task-{id}"),
            &task.title,
            &format!("{who} · {}", task.state),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.follow(&format!("/work/{id}"), tx))
    }));
    parts.push(start::reply_box(state, m).key("comment-field"));
    parts
}

fn resolve(s: &mut State, id: &str, resolved: bool, tx: &mut Tx) {
    let Some(m) = margin(s) else {
        return;
    };
    let (Some(thread), Some(comment)) = (&m.thread, m.comments.iter().find(|c| c.id == id)) else {
        return;
    };
    if m.answering.is_some() {
        return;
    }
    let message = object([
        ("id", comment.messages[0].id.as_str().into()),
        ("resolved", resolved.into()),
    ]);
    let body = object([("id", thread.id.as_str().into()), ("message", message)]);
    let id = id.to_owned();
    let pending = s.dispatch_call(Call("adjust_thread", body));
    if let Some(m) = margin(s) {
        m.resolving = Some((id, resolved));
        m.answering = pending;
    }
    measure(s, tx);
}

impl State {
    fn dispatch_call<R: Request>(&self, call: R) -> Option<Pending<R::Output>> {
        match (&self.status, &self.commands) {
            (Ok(session), Some(commands)) => navigation::dispatch(commands, session, call),
            _ => None,
        }
    }

    /// `⌘↵` or `Reply`: the document is saved first, then the message goes.
    fn post_comment(&mut self) {
        let Some(m) = margin(self) else {
            return;
        };
        let words = m
            .say
            .text
            .trim_matches(hyperidle_domain::js_space)
            .to_owned();
        let to = m.replacement().map(str::to_owned);
        let empty = words.is_empty() && to.is_none();
        let waiting = m.busy() || m.waits_for_save();
        let (Some(comment), false) = (m.front.clone(), waiting || empty) else {
            return;
        };
        let spot = m.held.or_else(|| {
            let i = m.comments.iter().position(|c| c.id == comment)?;
            let range = m.places.get(i)?.range.as_ref()?;
            Some(comments::spot_units(&m.spelled, range))
        });
        let Some(spot) = spot else {
            return;
        };
        m.post = Some(Posting {
            field: m.say.model_id(),
            comment,
            words,
            to,
            spot,
        });
        self.step_save();
    }

    /// What waited for the save goes on, carrying the pending save along if the page is closing.
    pub(super) fn after_save(&mut self, save: Option<Pending<Answer>>) {
        if let Some(message) = margin(self).and_then(|m| m.apply.take()) {
            self.apply_change(&message, save);
        } else {
            self.send_comment(save);
        }
    }

    fn send_comment(&mut self, save: Option<Pending<Answer>>) {
        let Some(open) = &mut self.navigation.knowledge.open else {
            return;
        };
        let Some(doc) = &self.navigation.knowledge.opened else {
            return;
        };
        let m = &mut open.margin;
        let Some(post) = m.post.take() else {
            return;
        };
        let (start, end) = post.spot;
        let covered = &m.spelled[comments::spot_bytes(&m.spelled, post.spot)];
        let id = match post.comment.as_str() {
            NEW => crate::draft::new_key().expect("system randomness"),
            id => id.to_owned(),
        };
        let label = crate::reader::prefix(covered, 128);
        let spot = object([
            ("kind", "range".into()),
            ("start", (start as u64).into()),
            ("end", (end as u64).into()),
        ]);
        let anchor = object([
            ("id", id.as_str().into()),
            ("part", m.document.as_str().into()),
            ("label", label.into()),
            ("spot", spot),
        ]);
        let change = post
            .to
            .map(|to| object([("from", covered.into()), ("to", to.into())]));
        let send = Send {
            made: m.created.clone(),
            wake: m.wake.clone(),
            save,
            thread: m.thread.as_ref().map(|t| t.id.clone()),
            document: m.document.clone(),
            title: doc.title.clone(),
            words: post.words,
            anchor,
            change,
            comment: id,
        };
        let pending = self.dispatch_call(send);
        if let Some(open) = &mut self.navigation.knowledge.open {
            if let Some(pending) = pending {
                open.margin.sending.push((post.field, pending));
            } else {
                open.problem = Some(navigation::UNSENT.into());
            }
        }
    }
}
