//! app.css `.first*`, `.found*` and what stands on the first-start card.
use super::controls::{Css, pressable};
use super::theme;
use crate::spelling::marked;
use rune::{Align, El, ScrollSpec, TextDecoration, TextEdit, col, el, row, text, text_input};

/// `.first` around `.first-card`: the page moves the window, the card does not.
pub fn page(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let card = col()
        .w_full()
        .max_w(460.) // app.css .first-card
        .gap(t.sp_4)
        .padding(t.sp_7)
        .radius(t.r)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .no_window_drag()
        .child(
            text("HyperIdle")
                .role("heading")
                .level(1)
                .font(t.t_title)
                .color(t.ink),
        )
        .children(parts);
    let card = t.sh_2.iter().fold(card, |card, &s| card.box_shadow(s));
    col()
        .w_full()
        .h_full()
        .fill(t.canvas)
        .window_drag()
        .scroll(ScrollSpec::default())
        .child(col().w_full().grow(1.).center().padding(t.sp_6).child(card))
}

/// `.first-lead`
pub fn lead(words: &str) -> El {
    let t = theme();
    text(words.to_owned())
        .font(t.t_lead)
        .color(t.ink_2)
        .wrap()
        .mt(-t.sp_2)
}

/// `.first-note`
pub fn note(words: &str) -> El {
    super::marks::meta(words)
}

/// `.found-fix` and `.first-card .composer-problem`: a warning, or what was refused.
pub fn said(words: &str) -> El {
    let t = theme();
    text(words.to_owned())
        .font(t.t_meta)
        .color(t.ink_2)
        .wrap()
        .select_text()
}

/// `.first-field input`. The caller adds `.on_edit`.
pub fn input(label: &str, edit: &TextEdit, key: &str, hint: &str) -> El {
    let t = theme();
    let input = text_input(edit, t.t_body)
        .highlight()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(hint, super::tokens::placeholder())
        .color(t.ink)
        .w_full()
        .single_line()
        .align_y(Align::Center)
        .min_h(38.) // app.css .first-field input
        .px(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .fill(t.canvas);
    marked(input, edit, t.t_body, true)
}

/// `.first-field`: the words above their field.
pub fn field(label: &str, input: El) -> El {
    let t = theme();
    col()
        .w_full()
        .gap(t.sp_1)
        .child(text(label.to_owned()).font(t.t_label).color(t.ink_2))
        .child(input)
}

/// CSS keeps the accent border under the pointer even while the button is disabled.
pub fn submit(button: El, pending: bool) -> El {
    row()
        .hover_group_pointer()
        .child(button.off(pending).group_border(theme().accent))
}

/// `.first-acts`
pub fn acts(parts: impl IntoIterator<Item = El>) -> El {
    row()
        .w_full()
        .gap(theme().sp_3)
        .items_center()
        .children(parts)
}

/// `.first-other`: a quiet link, underlined in the line colour.
pub fn other(s: &crate::State, key: &'static str, label: &str) -> El {
    let t = theme();
    let underline = TextDecoration::underline(0..label.len())
        .offset(3.) // app.css .first-other
        .color(if s.first.hovered == Some(key) {
            t.ink_3
        } else {
            t.line_strong
        });
    pressable(key, label)
        .on_hover_change(move |s: &mut crate::State, inside, _| {
            if inside {
                s.first.hovered = Some(key);
            } else if s.first.hovered == Some(key) {
                s.first.hovered = None;
            }
        })
        .justify_start()
        .radius(t.r_sm)
        .child(
            text(label.to_owned())
                .font(t.t_meta)
                .color(t.ink_2)
                .wrap()
                .min_w(0.)
                .shrink()
                .text_decoration(underline),
        )
        .shrink()
}

/// `.found`: a boxed list with its heading.
pub fn found(head: &str, rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .w_full()
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .child(
            col()
                .w_full()
                .px(t.sp_3)
                .py(t.sp_2)
                .corners([t.r_sm, t.r_sm, 0., 0.])
                .fill(t.sunk)
                .child(text(head.to_owned()).font(t.t_label).color(t.ink_3)),
        )
        .children(rows)
}

/// `.found-row`, under the line that parts it from the one above.
pub fn found_row(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .w_full()
        .child(el().w_full().h(t.line_w).fill(t.line))
        .child(
            row()
                .w_full()
                .px(t.sp_3)
                .py(t.sp_2)
                .gap(t.sp_2)
                .items_center()
                .children(parts),
        )
}
