//! Where people write: the format bar (FormatBar.tsx), what its buttons do to the text
//! (rich-text.ts `addFormat`) and the message box (Composer.tsx, app.css `.composer`).

use super::controls::{Css, pressable, tap};
use super::icons::{self, Format};
use super::surfaces::glass;
use super::{content::js_space, theme};
use crate::spelling::marked;
use rune::{El, ScrollSpec, TextEdit, Tx, col, el, row, text};

/// FormatBar.tsx `DOC_FORMATS`.
pub const DOC_FORMATS: [Format; 10] = [
    Format::Heading,
    Format::List,
    Format::Checklist,
    Format::Table,
    Format::Quote,
    Format::Code,
    Format::Bold,
    Format::Italic,
    Format::Link,
    Format::Mention,
];

/// FormatBar.tsx `CHAT_FORMATS`.
pub const CHAT_FORMATS: [Format; 7] = [
    Format::Mention,
    Format::Link,
    Format::Bold,
    Format::Italic,
    Format::List,
    Format::Quote,
    Format::Code,
];

/// FormatBar.tsx `FORMAT_NAMES`.
pub fn format_name(kind: Format) -> &'static str {
    match kind {
        Format::Heading => "Heading",
        Format::List => "List",
        Format::Checklist => "Checklist",
        Format::Table => "Table",
        Format::Quote => "Quote",
        Format::Code => "Code",
        Format::Bold => "Bold",
        Format::Italic => "Italic",
        Format::Link => "Link",
        Format::Mention => "Mention",
    }
}

/// Bold, italic, link and mention go inside a line; the rest are blocks of their own.
fn inline(kind: Format) -> bool {
    matches!(
        kind,
        Format::Bold | Format::Italic | Format::Link | Format::Mention
    )
}

/// The buttons' keys are `format-` and the name in lower case.
fn format_key(kind: Format) -> String {
    format!("format-{}", format_name(kind).to_lowercase())
}

/// app.css `.fmt`. `active` is shown pressed. A press leaves the text its focus. `floating`
/// lays it over the bottom of what holds it, wrapping in a narrow window.
pub fn format_bar<S: 'static>(
    kinds: &[Format],
    active: Option<Format>,
    floating: bool,
    add: impl Fn(&mut S, Format, &mut Tx) + Clone + 'static,
) -> El {
    let t = theme();
    let mut bar = row()
        .key("format-bar")
        .role("toolbar")
        .label("Add formatting")
        .flex_wrap()
        .items_center()
        .gap(2.); // app.css .fmt
    let mut last = None;
    for &kind in kinds {
        let parted = last.is_some_and(|last| inline(last) != inline(kind));
        last = Some(kind);
        let separator = parted.then(|| {
            if floating {
                el().w(t.sp_3) // app.css .fmt--floating .fmt-sep
            } else {
                el().w(1.) // app.css .fmt-sep
                    .h(18.) // app.css .fmt-sep
                    .mx(t.sp_2)
                    .fill(t.line_strong)
            }
        });
        let add = add.clone();
        let button = format_button(kind, active == Some(kind))
            .on_press(move |s: &mut S, tx: &mut Tx| add(s, kind, tx));
        bar = bar.child(row().items_center().children(separator).child(button));
    }
    if !floating {
        return bar.min_w(0.).shrink();
    }
    let surface = bar.max_w_full().justify_center().padding(t.sp_1);
    col()
        .key("format-float")
        .left_frac(0.)
        .right_frac(0.)
        .bottom_frac(0.)
        .mb(t.sp_5)
        .items_center()
        .px(t.sp_6)
        .child(glass(surface, t.r, &t.sh_2))
}

fn format_button(kind: Format, on: bool) -> El {
    let t = theme();
    let motion = tap(t);
    let ink = if on { t.ink } else { t.ink_2 };
    let button = pressable(format_key(kind), format_name(kind))
        .checked(on)
        .preserve_focus_on_press(true)
        .gap(6.) // app.css .fmt-b
        .min_h(30.) // app.css .fmt-b
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_group_pointer()
        .hover_fill(t.sunk)
        .hover_motion(motion, motion)
        .child(
            icons::format(kind)
                .color(ink)
                .a11y_hidden()
                .group_color(t.ink)
                .group_motion(motion, motion),
        )
        .child(
            text(format_name(kind))
                .font(t.t_label)
                .color(ink)
                .group_color(t.ink)
                .group_motion(motion, motion),
        );
    if on { button.fill(t.sunk) } else { button }
}

/// What a format bar button writes: the new text, and where the caret goes or what stays
/// selected, in bytes.
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// rich-text.ts `addFormat`: what a button does around the selection `start..end`.
pub fn add_format(text: &str, start: usize, end: usize, kind: Format) -> Edit {
    let wrap = match kind {
        Format::Bold => Some(("**", "**")),
        Format::Italic => Some(("*", "*")),
        Format::Code => Some(("`", "`")),
        Format::Link => Some(("[", "](https://)")),
        _ => None,
    };
    if let Some((open, close)) = wrap {
        let next = [&text[..start], open, &text[start..end], close, &text[end..]].concat();
        let link = kind == Format::Link;
        let caret = if link {
            end + open.len() + close.len() - 1
        } else {
            end + open.len()
        };
        let (start, end) = if link || start == end {
            (caret, caret)
        } else {
            (start + open.len(), end + open.len())
        };
        return Edit {
            text: next,
            start,
            end,
        };
    }
    let prefix = match kind {
        Format::List => Some("- "),
        Format::Quote => Some("> "),
        _ => None,
    };
    if let Some(prefix) = prefix {
        // As `lastIndexOf("\n", start - 1)`, which looks at the first character when `start`
        // is zero.
        let before = if start == 0 {
            &text[..text.ceil_char_boundary(1)]
        } else {
            &text[..start]
        };
        let line = before.rfind('\n').map_or(0, |at| at + 1);
        return Edit {
            text: [&text[..line], prefix, &text[line..]].concat(),
            start: start + prefix.len(),
            end: end + prefix.len(),
        };
    }
    if kind != Format::Mention {
        return Edit {
            text: text.to_owned(),
            start,
            end,
        };
    }
    // A mention starts a word, so it opens the picker.
    let inside = text[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !js_space(c));
    let gap = if inside { " " } else { "" };
    let caret = start + gap.len() + 1;
    Edit {
        text: [&text[..start], gap, "@", &text[end..]].concat(),
        start: caret,
        end: caret,
    }
}

/// [`add_format`] on a field, as one step to undo.
pub fn apply_format(edit: &mut TextEdit, kind: Format) {
    let (start, end) = edit.range();
    let next = add_format(&edit.text, start, end, kind);
    if next.text == edit.text && next.start == start && next.end == end {
        return;
    }
    edit.undo_group(|edit| {
        edit.set_selection(0, edit.text.len());
        edit.insert(&next.text);
        edit.set_selection(next.start, next.end);
    });
}

/// app.css `.composer-box textarea`: the text of a message box. The caller binds it and its keys.
pub fn message_field(edit: &TextEdit, key: &str, label: &str, placeholder: &str) -> El {
    let t = theme();
    let field = rune::text_input(edit, t.t_body)
        .highlight()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(placeholder, t.ink_3)
        .color(t.ink)
        .w_full()
        .min_h(40.) // app.css .composer-box textarea
        .px(t.sp_4)
        .py(t.sp_2)
        .wrap_anywhere()
        .return_inserts_newline(true)
        .indent_with_tab(false)
        .no_focus_ring();
    marked(field, edit, t.t_body, false)
}

/// What a [`message_box`] holds.
pub struct MessageBox {
    /// A [`message_field`], bound, keyed `key`.
    pub field: El,
    pub bar: El,
    /// Record, where the computer can write down speech.
    pub record: Option<El>,
    pub send: El,
    /// What goes over the box: the mention picker.
    pub above: Vec<El>,
    /// What went wrong, under the box: [`problem`]s.
    pub problem: Vec<El>,
}

/// app.css `.lnk-url`: where a link's address is typed. Its frame is
/// [`super::surfaces::doc_link_box`].
pub fn link_field(edit: &TextEdit, key: &str) -> El {
    let t = theme();
    let field = rune::text_input(edit, t.t_meta)
        .highlight()
        .key(key.to_owned())
        .label("Link address")
        .placeholder("Paste or type a link…", super::tokens::placeholder())
        .color(t.ink_3)
        .w_full()
        .single_line()
        .no_focus_ring();
    marked(field, edit, t.t_meta, true)
}

/// app.css `.composer`: the message on top, the format bar, Record and Send under it. It grows
/// with the text from 40 to 160 and then scrolls.
pub fn message_box(key: &str, parts: MessageBox) -> El {
    let t = theme();
    let scroll = col()
        .key(format!("{key}-scroll"))
        .w_full()
        .min_h(40.) // app.css .composer-box textarea
        .max_h(160.) // app.css .composer-box textarea
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(parts.field);
    let acts = row()
        .items_center()
        .gap(t.sp_3)
        .children(parts.record)
        .child(parts.send);
    let under = row()
        .items_center()
        .justify_between()
        .gap(t.sp_3)
        .px(t.sp_2)
        .pt(t.sp_1)
        .pb(t.sp_2)
        .child(parts.bar)
        .child(acts);
    let frame = col()
        .key("composer-box")
        .w_full()
        .radius(t.r)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .fill(t.surface)
        .focus_within_ring(t.line_w, -t.line_w, t.ink_3) // app.css .composer-box:focus-within
        .child(scroll)
        .child(under);
    composer(parts.above.into_iter().chain([frame]).chain(parts.problem))
}

/// app.css `.composer`: the bar under a conversation. A box inside a page takes
/// [`bare`] off it.
pub fn composer(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key("composer")
        .w_full()
        .py(t.sp_4)
        .px(t.sp_6)
        .border_sides([t.line_w, 0., 0., 0.], t.line)
        .border_layout()
        .children(parts)
}

/// app.css `.task-reply .composer` and `.overall .composer`: no line and no padding.
pub fn bare(composer: El) -> El {
    composer
        .border_sides([0., 0., 0., 0.], theme().line)
        .px(0.)
        .py(0.)
}

/// app.css `.composer-problem`: what went wrong, under the box.
pub fn problem(said: &str) -> El {
    let t = theme();
    text(said.to_owned())
        .font(t.t_meta)
        .color(t.ink_2)
        .wrap()
        .pt(t.sp_2)
        .px(t.sp_6)
}
