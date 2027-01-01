//! Think.tsx while a document is written: its title, its text or an app's page, and how they save
//! themselves.

use super::*;
use crate::design::controls::FieldBinding;
use crate::design::{compose, icons, page};
use crate::field::{self, Field};
use crate::spelling::marked;
use hyperidle_domain::js_space;
use hyperidle_editor::Active;
use rune::TextEdit;
use std::borrow::Cow;
use std::num::NonZeroU8;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// While typed into, a Markdown document is sent at most this often, in seconds.
const TYPE_EVERY: f64 = 0.3;
const TITLE: &str = "document-title";
const SOURCE: &str = "document-source";
const LINK: &str = "document-link";
/// doc-page.ts `UNTITLED`.
pub(crate) const UNTITLED: &str = "Untitled";

/// One `edit_document` write that reads the version from `base` when it runs, and advances it
/// when the server accepts. A save queued on leaving after an in-flight save builds on the version
/// the first made, so typing while a save is out never looks like someone else's change.
pub(super) struct Edit {
    pub(super) base: Arc<AtomicU64>,
    pub(super) id: String,
    pub(super) title: Option<String>,
    pub(super) body: Option<String>,
    /// Sets `status: "active"`.
    pub(super) publish: bool,
}

impl Request for Edit {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let version = self.base.load(Ordering::Relaxed);
        let fields = [
            ("id", Some(Value::from(self.id))),
            ("version", Some(version.into())),
            ("title", self.title.map(Value::from)),
            ("body", self.body.map(Value::from)),
            ("status", self.publish.then(|| "active".into())),
        ];
        let body = fields
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)));
        let answer = Write("edit_document", Value::Object(body.collect())).run(client, session)?;
        if let Some(Ok(next)) = answer {
            self.base.fetch_max(next, Ordering::Relaxed);
        }
        Ok(answer)
    }
}

/// The page while it is written.
pub(super) struct Editor {
    app: bool,
    pub(super) title: TextEdit,
    /// The person changed the title since it was last sent. Only their own changes set this and
    /// [`Self::dirty`]: comparing texts instead would have two editors that spell one text
    /// differently answer each other for ever.
    pub(super) titled: bool,
    pub(super) text: Field,
    pub(super) source: TextEdit,
    /// The person changed the text since it was last sent, or an app's page since it was saved.
    pub(super) dirty: bool,
    /// When what was typed in a Markdown document is sent next, on the clock of the window.
    pub(super) due: Option<f64>,
    /// The earliest time for the send after the last.
    next: f64,
    /// The box for a link's address, while it is open.
    link: Option<TextEdit>,
}

impl Editor {
    pub(super) fn new(doc: &DocumentView) -> Self {
        let mut editor = Self {
            app: doc.app,
            title: TextEdit::default(),
            titled: false,
            text: Field::default(),
            source: TextEdit::default(),
            dirty: false,
            due: None,
            next: 0.,
            link: None,
        };
        if doc.app {
            replace_source(&mut editor.source, &doc.body);
        } else {
            editor.text.set_text(&doc.body);
            editor.follow(doc);
        }
        editor
    }

    /// The page is an app's.
    pub(super) fn app(&self) -> bool {
        self.app
    }

    /// Follows the document until it is typed in. A new document's title is empty; an app's page
    /// follows until the source is typed in.
    pub(super) fn follow(&mut self, doc: &DocumentView) {
        if self.app {
            if !self.dirty && self.source.text != doc.body {
                replace_source(&mut self.source, &doc.body);
            }
        } else if !self.titled {
            let title = if untitled(doc) { "" } else { &doc.title };
            // A space typed after the last word is not what a colleague changed.
            if self.title.text.trim_matches(js_space) != title {
                self.title.replace_text(title);
            }
        }
    }

    /// The turn to send a Markdown document is taken: the next waits.
    pub(super) fn turn(&mut self, now: f64) {
        self.due = None;
        self.next = now + TYPE_EVERY;
    }

    /// The text, or an app's page, as it stands.
    fn body(&self) -> Cow<'_, str> {
        if self.app {
            Cow::Borrowed(&self.source.text)
        } else {
            Cow::Owned(self.text.markdown())
        }
    }

    /// What is to be written over `body`: what the person changed in a Markdown document, and an
    /// app's page that differs. An empty or blank title is never sent.
    pub(super) fn diff(&self, body: &str) -> (Option<String>, Option<String>) {
        let title = (!self.app && self.titled)
            .then(|| self.title.text.trim_matches(js_space))
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        let body = self
            .dirty
            .then(|| self.body())
            .filter(|b| !self.app || *b != body)
            .map(Cow::into_owned);
        (title, body)
    }

    /// An app's page was saved as `body`: nothing is left of it unless more was typed since.
    pub(super) fn saved(&mut self, body: Option<&str>) {
        if self.app && body.is_some_and(|sent| self.body() == sent) {
            self.dirty = false;
        }
    }
}

fn replace_source(edit: &mut TextEdit, body: &str) {
    let mut buf = String::with_capacity(TextEdit::editing_capacity(body.len()));
    buf.push_str(body);
    edit.replace_text(buf);
    edit.set_caret(0);
}

/// A new document still says it has no name and no text.
pub(super) fn untitled(doc: &DocumentView) -> bool {
    doc.title == UNTITLED && doc.body.is_empty()
}

fn writing(s: &mut State) -> Option<&mut Editor> {
    s.navigation.knowledge.open.as_mut()?.editor.as_mut()
}

/// Something was typed: `what` says where, and a Markdown document is sent when it is its turn.
fn typed(s: &mut State, tx: &mut Tx, what: fn(&mut Editor)) {
    let Some(open) = &mut s.navigation.knowledge.open else {
        return;
    };
    let Some(editor) = &mut open.editor else {
        return;
    };
    what(editor);
    if !editor.app {
        let due = editor.due.unwrap_or_else(|| tx.clock().max(editor.next));
        editor.due = Some(due);
        tx.wake_at(due);
    }
}

/// The title as it is written, in the look of the title (app.css `.page-title--edit`).
pub(super) fn title(editor: &Editor, icon: Option<&str>) -> El {
    let t = theme();
    let style = page::title_style();
    let field = rune::text_input(&editor.title, style)
        .highlight()
        .key(TITLE)
        .label("Title")
        .placeholder(UNTITLED, t.ink_3)
        .color(t.ink)
        .single_line()
        .no_focus_ring()
        .grow(1.)
        .shrink()
        // Tab still reaches the title when CSS gives it no room beside the icon.
        .min_w(1.);
    let field = marked(field, &editor.title, style, true)
        .bind_field(|s: &mut State| editor_title(s))
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            typed(s, tx, |e| e.titled = true);
            margin::measure(s, tx);
        })
        .on_submit(|s: &mut State, tx: &mut Tx| {
            if let Some(editor) = writing(s) {
                editor.text.focus(tx);
            }
        });
    let field = beside_text(field);
    row()
        .gap(style.size * 0.3) // app.css `.page-title--row`
        .mb(t.sp_3)
        .max_w(page::MEASURE)
        .children(icon.map(|icon| text(icon.to_owned()).font(style).color(t.ink)))
        .child(field)
}

fn editor_title(s: &mut State) -> Option<&mut TextEdit> {
    writing(s).map(|e| &mut e.title)
}

/// The text as it is written.
pub(super) fn body(state: &State, editor: &Editor, comments: Rc<[doc::Comment]>) -> (El, f32) {
    field::view(state, &editor.text, text_field, text_changed, comments)
}

pub(super) fn reader(s: &mut State, tx: &mut Tx) -> bool {
    field::assist::poll(s, tx, text_field)
}

pub(super) fn text_field(s: &mut State) -> Option<&mut Field> {
    writing(s).filter(|e| !e.app).map(|e| &mut e.text)
}

pub(super) fn text_changed(s: &mut State, tx: &mut Tx) {
    typed(s, tx, |e| e.dirty = true);
    if let Some(open) = &mut s.navigation.knowledge.open {
        open.typed = true;
    }
    s.place_comments(tx);
}

/// Keys from elsewhere on the page that still need the written text.
pub(super) fn page_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.key == rune::Key::Tab
        && event.mods.shift
        && !event.mods.alt
        && !event.mods.cmd
        && let Some(key) = tx.focused()
        && let Some(open) = &s.navigation.knowledge.open
        && let Some(editor) = &open.editor
        && open.margin.first_after_text(key)
    {
        return editor.text.last_box(tx);
    }
    // Chrome takes ⌘Z to the text once the person has typed or deleted there, and
    // keeps the focus where it is. Its ⇧⌘Z finds nothing.
    let undo = !event.mods.shift && event.key == rune::Key::Command('z');
    if !undo || !text_field(s).is_some_and(Field::undo_unfocused) {
        return false;
    }
    text_changed(s, tx);
    true
}

/// `field` is one of the page's other fields.
pub(crate) fn beside_text(field: El) -> El {
    field.chain_on_focus_change(|s: &mut State, on, tx| match text_field(s).filter(|_| on) {
        Some(text) => text.left_for_a_field(),
        None => tx.live_only(),
    })
}

/// The line under the text: a press starts a new one at its end.
pub(super) fn append_line() -> El {
    page::append_line().on_press(|s: &mut State, tx: &mut Tx| {
        field::apply(s, text_field, text_changed, tx, |e| e.append_line());
    })
}

/// The link box, then the format bar over the bottom of the page: app.css gives both the same
/// `z-index`, so a bar of two lines covers the box.
pub(super) fn tools(editor: &Editor) -> impl Iterator<Item = El> {
    let pressed = editor.text.active().map(|active| match active {
        Active::Table => icons::Format::Table,
        Active::Checklist => icons::Format::Checklist,
        Active::List => icons::Format::List,
        Active::Quote => icons::Format::Quote,
        Active::Code => icons::Format::Code,
        Active::Heading => icons::Format::Heading,
        Active::Bold => icons::Format::Bold,
        Active::Italic => icons::Format::Italic,
        Active::Link => icons::Format::Link,
    });
    let bar = compose::format_bar(&compose::DOC_FORMATS, pressed, true, add_format);
    editor.link.as_ref().map(link_box).into_iter().chain([bar])
}

/// DocEditor.tsx `addFormat`, and the Link button, which only asks for the address.
fn add_format(s: &mut State, kind: icons::Format, tx: &mut Tx) {
    if kind == icons::Format::Link {
        if let Some(editor) = writing(s)
            && editor.link.is_none()
        {
            editor.link = Some(TextEdit::default());
            tx.focus_when_shown(LINK, false);
            margin::measure(s, tx);
        }
        return;
    }
    let format = field::menu::format_of(kind);
    close_link(s);
    field::apply(s, text_field, text_changed, tx, |e| match format {
        Some(format) => e.format(format),
        None => e.mention(),
    });
}

fn close_link(s: &mut State) {
    if let Some(editor) = writing(s) {
        editor.link = None;
    }
}

/// Leaving the window blurs the link box in the old app, closing it with nothing focused.
pub(crate) fn window_blur(s: &mut State, tx: &mut Tx) {
    if let Some(editor) = writing(s)
        && editor.link.take().is_some()
    {
        tx.blur();
    }
}

/// Think.tsx `LinkBox`: Return takes a typed address, Return on nothing, Escape and leaving
/// the box close it without one.
fn link_box(edit: &TextEdit) -> El {
    let field = compose::link_field(edit, LINK)
        .bind_field(|s: &mut State| writing(s).and_then(|e| e.link.as_mut()))
        .on_submit(|s: &mut State, tx: &mut Tx| {
            let typed = writing(s).and_then(|e| e.link.take());
            let href = typed.map_or_else(String::new, |t| t.text.trim_matches(js_space).to_owned());
            if href.is_empty() {
                tx.blur();
            } else {
                field::apply(s, text_field, text_changed, tx, |e| e.set_link(&href));
            }
        })
        .on_focus_change(|s: &mut State, on, tx| {
            if on {
                tx.scroll_into_view("doc-link-box");
            } else {
                close_link(s);
                margin::measure(s, tx);
            }
        });
    crate::design::surfaces::doc_link_box(beside_text(field)).on_key_preview(
        |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| {
            let escape = event.key == rune::Key::Escape;
            if escape {
                close_link(s);
                margin::measure(s, tx);
                tx.blur();
            }
            escape
        },
    )
}

/// app.css `.app-source`: an app's page, as tall as what is left of the screen.
pub(super) fn source(editor: &Editor) -> El {
    let t = theme();
    let field = rune::text_input(&editor.source, t.t_data)
        // A browser's `tab-size`; the library's own is 4.
        .mono_tab_columns(NonZeroU8::new(8).expect("8 is not zero"))
        .highlight()
        .key(SOURCE)
        .label("The app's page")
        .color(t.ink)
        .w_full()
        .grow(1.)
        .padding(t.sp_4)
        .no_focus_ring()
        .reveal_caret_on_focus(true)
        .return_inserts_newline(true)
        .bind_field(|s: &mut State| writing(s).map(|e| &mut e.source))
        .on_input_change(|s: &mut State, tx: &mut Tx| typed(s, tx, |e| e.dirty = true));
    el().key("document-source-space")
        .w_full()
        .grow(1.)
        .shrink()
        .min_h(0.)
        .px(t.sp_6)
        .py(t.sp_5)
        .child(
            col()
                .key("document-source-box")
                .w_full()
                .h_full()
                .radius(t.r)
                .border(t.line_w, t.line)
                .border_layout()
                // app.css `:focus-visible`, which a text area shows however it got the keyboard.
                .focus_within_ring(2. * t.line_w, 2. * t.line_w, t.accent)
                .fill(t.surface)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(field),
        )
}

/// Focuses the title of a new document.
pub(super) fn focus_title(tx: &mut Tx) {
    tx.focus_when_shown(TITLE, false);
}
