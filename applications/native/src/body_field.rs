//! The text of a document while it is written: today one plain field holding the Markdown. The
//! page asks it only for its Markdown, to take the caret, to be given text, and to say when it was
//! changed, so the in-place editor can take its place.

use crate::State;
use crate::design::{controls::Css, theme};
use rune::{El, TextEdit, Tx, text_input};

const KEY: &str = "document-text";

#[derive(Default)]
pub(super) struct Field(TextEdit);

impl Field {
    pub(super) fn set_text(&mut self, text: &str) {
        self.0.text = text.into();
        self.0.set_caret(0);
    }

    pub(super) fn markdown(&self) -> &str {
        &self.0.text
    }

    /// Puts the caret at the start of the text.
    pub(super) fn focus(&mut self, tx: &mut Tx) {
        self.0.set_caret(0);
        tx.focus(KEY, false);
    }
}

/// `field` finds the text while it is being written; `changed` hears every change of it.
pub(super) fn view(
    text: &Field,
    field: fn(&mut State) -> Option<&mut Field>,
    changed: fn(&mut State, &mut Tx),
) -> El {
    let t = theme();
    crate::design::doc::edit_block(
        text_input(&text.0, t.t_lead)
            .highlight()
            .key(KEY)
            .label("The document's text")
            .color(t.ink)
            .w_full()
            .no_focus_ring()
            .return_inserts_newline(true)
            .on_edit_opt(move |s: &mut State| field(s).map(|f| &mut f.0))
            .on_input_change(changed),
    )
}
