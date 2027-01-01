//! What typing calls up in a document (DocEditor.tsx): `/` at the start of a text opens the block
//! menu, `@` the mention picker. ↑↓ choose, ↵ and Tab take, Escape closes it for that place.

use super::*;
use crate::composer::mention::{self, Mentionable};
use crate::design::{
    compose::{self, DOC_FORMATS},
    icons,
    marks::{AvatarSize, avatar},
    surfaces::{self, PickerKey},
};

/// The key of the highlight that stands where what was typed begins.
pub(super) const AT: &str = doc::MENU_AT;

#[derive(Default)]
pub(crate) struct Choice {
    /// Where Escape closed it, counted over the whole text.
    pub(super) closed: Option<usize>,
    /// The chosen row. It is kept while typing and from one opening to the next, as in the old
    /// app; only taking a row puts it back.
    active: usize,
}

#[derive(Default)]
pub(super) struct State {
    /// Where what was typed begins, and its left and bottom from the corner of the field.
    place: Option<(Pos, [f32; 2])>,
    /// How tall the page must be for all of it to be scrolled to.
    pub(super) reach: f32,
}

#[derive(Clone)]
enum Row {
    Block(icons::Format),
    Person(Mentionable),
}

/// What is being typed at the caret.
struct Typed {
    from: Pos,
    block: bool,
    query: String,
}

pub(super) struct Menu {
    from: Pos,
    rows: Vec<Row>,
}

/// The editor's piece for a format bar button or a block of the menu.
pub(crate) fn format_of(kind: icons::Format) -> Option<Format> {
    Some(match kind {
        icons::Format::Heading => Format::Heading(2),
        icons::Format::List => Format::List,
        icons::Format::Checklist => Format::Checklist,
        icons::Format::Table => Format::Table,
        icons::Format::Quote => Format::Quote,
        icons::Format::Code => Format::Code,
        icons::Format::Bold => Format::Bold,
        icons::Format::Italic => Format::Italic,
        icons::Format::Link | icons::Format::Mention => return None,
    })
}

impl Field {
    /// A `/` with only word characters after it from the start of the text, or an `@name`, right
    /// before the caret. What an input method composes counts, as it does in a browser.
    fn typed(&self) -> Option<Typed> {
        let sel = self.editor.selection();
        let block = &self.editor.blocks()[sel.head.block];
        if !sel.is_empty() || block.kind == Kind::Rule {
            return None;
        }
        let mut before = block.text();
        before.truncate(sel.head.offset);
        // A line break is a sign of its own to the old editor, not a space. One byte for one
        // byte, so that places stay.
        if !block.is_code() {
            before = before.replace('\n', "\u{1}");
        }
        before.push_str(&self.preedit[..self.preedit.floor_char_boundary(self.preedit_at)]);
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if let Some(query) = before.strip_prefix('/').filter(|q| q.chars().all(word)) {
            return Some(Typed {
                from: Pos::new(sel.head.block, 0),
                block: true,
                query: query.to_owned(),
            });
        }
        let (at, query) = mention::typed_mention(&before, before.len())?;
        Some(Typed {
            from: Pos::new(sel.head.block, at),
            block: false,
            query: query.to_owned(),
        })
    }

    /// Where what is being typed begins, whether or not anything is offered for it.
    pub(super) fn typed_from(&self) -> Option<Pos> {
        self.typed().map(|typed| typed.from)
    }

    /// What is offered for what is being typed; none when nothing is.
    pub(super) fn menu(&self, people: impl FnOnce() -> Vec<Mentionable>) -> Option<Menu> {
        let typed = self.typed()?;
        if self
            .menu_choice
            .closed
            .is_some_and(|at| at == self.editor.document_position(typed.from))
        {
            return None;
        }
        let rows: Vec<Row> = if typed.block {
            let query = typed.query.to_lowercase();
            DOC_FORMATS[..6]
                .iter()
                .filter(|&&kind| {
                    compose::format_name(kind)
                        .to_lowercase()
                        .starts_with(&query)
                })
                .map(|&kind| Row::Block(kind))
                .collect()
        } else {
            let mut people = people();
            people.retain(|m| !m.program);
            mention::matching(people, &typed.query)
                .into_iter()
                .map(Row::Person)
                .collect()
        };
        (!rows.is_empty()).then_some(Menu {
            from: typed.from,
            rows,
        })
    }

    /// Writes a row in place of what was typed for it.
    fn take(&mut self, from: Pos, row: &Row) {
        match row {
            Row::Block(kind) => {
                if let Some(format) = format_of(*kind) {
                    self.editor.take_block(format);
                }
            }
            Row::Person(m) => self.editor.take_mention(from.offset, &m.name),
        }
        self.menu_choice.active = 0;
        self.goal = None;
    }

    pub(super) fn menu_placed(&mut self, from: Pos, offset: [f32; 2]) {
        self.menu.place = Some((from, offset));
    }
}

/// The keys an open menu takes before the text, whatever is held with them. None: not one of them.
pub(super) fn key(f: &mut Field, menu: Menu, key: &Key) -> Option<bool> {
    let asked = surfaces::picker_key(key, f.menu_choice.active, menu.rows.len(), true)?;
    Some(match asked {
        PickerKey::Choose(next) => {
            f.menu_choice.active = next;
            false
        }
        PickerKey::Pick(at) => {
            f.take(menu.from, &menu.rows[at]);
            true
        }
        PickerKey::Close => {
            f.menu_choice.closed = Some(f.editor.document_position(menu.from));
            false
        }
    })
}

/// app.css `.doc-menu`: under the line what was typed begins on, moving with the text.
pub(super) fn view<S: Writes>(
    of: &Field,
    target: Target<S>,
    people: impl FnOnce() -> Vec<Mentionable>,
) -> Option<El> {
    let menu = of.menu(people)?;
    let (from, [x, y]) = of.menu.place?;
    if from != menu.from {
        return None;
    }
    let t = theme();
    let chosen = of.menu_choice.active.min(menu.rows.len() - 1);
    let blocks = matches!(menu.rows[0], Row::Block(_));
    let rows = menu.rows.into_iter().enumerate().map(|(i, row)| {
        let entry = match &row {
            Row::Block(kind) => surfaces::block_row(
                format!("block-{}", compose::format_name(*kind).to_lowercase()),
                i == chosen,
                icons::format(*kind).color(t.ink_2).a11y_hidden(),
                compose::format_name(*kind),
            ),
            Row::Person(m) => surfaces::picker_row(
                format!("mention-{}", m.id),
                i == chosen,
                avatar(m.face, &m.initials, AvatarSize::Message),
                &m.name,
                &m.what,
                m.load,
            ),
        };
        entry.on_press(move |s: &mut S, tx: &mut Tx| {
            edit(s, target, tx, |f, tx| {
                // Not while an input method holds words that would then be written again.
                if !f.preedit.is_empty() {
                    return;
                }
                f.take(from, &row);
                f.blink = now();
                tx.focus(KEY, false);
                follow(tx, target, true);
            });
        })
    });
    let list = if blocks {
        surfaces::block_picker(rows)
    } else {
        surfaces::picker("Mention", rows, Some(("mention", "close")), false)
    };
    Some(
        col()
            .key("doc-menu")
            .absolute(x, y + 4.) // DocEditor.tsx `menuAt`
            .w(340.) // app.css .doc-menu
            .raise()
            .on_layout_tx(move |_: &mut S, [_, top, _, height], tx: &mut Tx| {
                tx.live_only();
                tx.read_layout(page::DOC, move |s: &mut S, page, tx| {
                    // The scroller's own space under the page comes on top.
                    let reach = page.map(|[_, y, ..]| top + height - y - theme().sp_6);
                    match (reach, (target.field)(s)) {
                        (Some(reach), Some(f)) if (f.menu.reach - reach).abs() > 0.5 => {
                            f.menu.reach = reach;
                        }
                        _ => tx.live_only(),
                    }
                });
            })
            .child(list),
    )
}
