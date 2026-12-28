//! app.css `.pal-*`: the parts of Find or ask inside [`super::surfaces::palette`].

use super::controls::{self, Css, pressable};
use super::surfaces::ruled;
use super::{marks, theme};
use rune::{El, ScrollSpec, Span, SpanBox, TextEdit, col, el, row, text, text_input};
use std::ops::Range;

/// `.pal-top`: the switch, the field and the key that closes it.
pub fn top(modes: El, field: El) -> El {
    let t = theme();
    ruled(row(), [0., 0., t.line_w, 0.])
        .key("find-top")
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_4)
        .py(t.sp_3)
        .child(modes.self_center())
        .child(field)
        .child(controls::kbd("esc").self_center())
}

/// `.pal-in`: large words with no box around them.
pub fn field(edit: &TextEdit, key: &str, label: &str, placeholder: &str) -> El {
    let t = theme();
    text_input(edit, super::tokens::find_input())
        .highlight()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(placeholder, super::tokens::placeholder())
        .color(t.ink)
        .single_line()
        .no_focus_ring()
        .grow(1.)
        .min_w(0.)
}

/// `.pal-body`: the list, one to 1.1 of the preview.
pub fn body(list: impl IntoIterator<Item = El>, preview: El) -> El {
    let t = theme();
    // A scroller counts for nothing across a row, so the column around it takes the height of
    // what it holds.
    let rows = col()
        .key("find-list")
        .role("listbox")
        .label("Found")
        .shrink()
        .min_h(0.)
        .padding(t.sp_2)
        .scroll(ScrollSpec::default())
        .children(list);
    let list = ruled(col(), [0., t.line_w, 0., 0.])
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .child(rows);
    row()
        .key("find-body")
        .shrink()
        .min_h(0.)
        .items_stretch()
        .child(list)
        // As in a grid, the preview's padding is inside its share, not on top of it.
        .child(
            col()
                .grow(1.1) // app.css .pal-body
                .min_w(0.)
                .min_h(0.)
                .child(preview.h_full().shrink()),
        )
}

/// `.pal-askrow`: the way to Ask, above what was found.
pub fn ask_row(key: &str, agent: &str, query: &str) -> El {
    let t = theme();
    let said = format!("Ask {agent} about “{query}”");
    pressable(key, &said)
        .justify_start()
        .gap(t.sp_2)
        .w_full()
        .min_h(36.) // app.css .pal-askrow
        .px(t.sp_3)
        .radius(t.r_sm)
        .hover_fill(t.accent_soft)
        .child(
            text("↳")
                .font(super::tokens::find_arrow(t.t_body))
                .color(t.accent),
        )
        .child(
            text(said)
                .font(t.t_body)
                .color(t.accent)
                .wrap()
                .grow(1.)
                .shrink()
                .min_w(0.),
        )
        .child(controls::kbd("Tab").self_center())
}

/// `.pal-group`
pub fn group(name: &str) -> El {
    let t = theme();
    el().px(t.sp_3)
        .pt(t.sp_3)
        .pb(t.sp_1)
        .child(text(name.to_owned()).font(t.t_label).color(t.ink_3))
}

/// `.pal-hit`: what was found and where it lives.
pub fn hit(key: impl Into<String>, title: &str, place: &str, selected: bool) -> El {
    let t = theme();
    let fill = if selected { t.sunk } else { t.sunk.alpha(0.) };
    let lines = col()
        .grow(1.)
        .min_w(0.)
        .children(
            (!title.is_empty())
                .then(|| text(title.to_owned()).font(t.t_strong).color(t.ink).wrap()),
        )
        .child(
            text(place.to_owned())
                .font(t.t_meta)
                .color(t.ink_3)
                .wrap()
                .mt(2.), // app.css .pal-hit-w
        );
    pressable(key, &format!("{title} {place}"))
        .role("option")
        .a11y_selected(selected)
        .w_full()
        .px(t.sp_3)
        .py(t.sp_2)
        .radius(t.r_sm)
        .fill(fill)
        .child(lines)
}

/// `.pal-none`
pub fn none(words: &str) -> El {
    let t = theme();
    el().key("find-none")
        .padding(t.sp_3)
        .child(text(words.to_owned()).font(t.t_meta).color(t.ink_3).wrap())
}

/// What `.pal-prev` says of the hit picked; `mark` is the found letters in `snippet`.
pub struct Preview<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub place: &'a str,
    pub snippet: &'a str,
    pub mark: Range<usize>,
}

/// `.pal-prev`
pub fn preview(of: Option<Preview>) -> El {
    let t = theme();
    let panel = col()
        .key("find-preview")
        .scroll(ScrollSpec::default())
        .min_w(0.)
        .min_h(0.)
        .padding(t.sp_5);
    let Some(of) = of else {
        return panel;
    };
    let line = |words: &str, font, color| text(words.to_owned()).font(font).color(color).wrap();
    let mut said = col()
        .gap(t.sp_2)
        .child(line(of.kind, t.t_label, t.ink_3))
        .child(if of.title.is_empty() {
            el()
        } else {
            line(of.title, t.t_title, t.ink).role("heading").level(3)
        })
        .child(line(of.place, t.t_meta, t.ink_3));
    if !of.snippet.is_empty() {
        let mut snippet = line(of.snippet, t.t_body, t.ink_2);
        if !of.mark.is_empty() {
            let mark = SpanBox::new().bg(t.hit).pad(2.).vpad(0.).radius(3.); // app.css .pal-prev-s mark
            snippet = snippet
                .spans(vec![
                    rune::Span::new(of.mark.start, of.mark.end).color(t.ink),
                ])
                .span_box(of.mark, mark);
        }
        said = said.child(snippet.mt(t.sp_2));
    }
    panel
        .child(said)
        .child(el().grow(1.).min_h(t.sp_2))
        .child(line("↵ open", t.t_meta, t.ink_3))
}

/// `.pal-who`: the agent whose answer is still to come.
pub fn answering(name: &str) -> El {
    let t = theme();
    let strong = Span::new(0, name.len()).weight(600.).color(t.ink); // app.css .pal-who b
    let face = marks::avatar(
        marks::Face::Other,
        &marks::initials(name),
        marks::AvatarSize::Message,
    );
    let said = text(format!("{name} is answering"))
        .font(t.t_meta)
        .color(t.ink_3)
        .spans(vec![strong])
        .wrap()
        .shrink();
    row()
        .key("ask-waiting")
        .items_center()
        .gap(t.sp_2)
        .child(face)
        .child(said)
}

/// `.pal-src`: what the answers named, under its heading.
pub fn sources(rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let head = text("Sources").font(t.t_label).color(t.ink_3).mb(t.sp_1);
    col().gap(2.).child(head).children(rows) // app.css .pal-src
}

/// `.pal-src-row`
pub fn source(key: String, kind: &str, title: &str) -> El {
    let t = theme();
    let kind_word = text(kind.to_owned()).font(t.t_label).color(t.ink_3);
    let title_word = text(super::content::collapse_space(title))
        .font(t.t_body)
        .color(t.ink)
        .wrap()
        .shrink()
        .min_w(0.);
    pressable(key, &format!("{kind} {title}"))
        .justify_start()
        .gap(t.sp_2)
        .w_full()
        .min_h(30.) // app.css .pal-src-row
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .child(el().min_w(64.).child(kind_word)) // app.css .pal-src-sp
        .child(title_word)
}

/// `.pal-foot`: the keys and what each does, `saved` (`.pal-saved`) at the far side from them.
pub fn foot(saved: Option<&str>, keys: &[(&str, &str)]) -> El {
    let t = theme();
    let line = ruled(row(), [t.line_w, 0., 0., 0.])
        .key("find-foot")
        .items_center()
        .gap(t.sp_5)
        .px(t.sp_4)
        .py(t.sp_2);
    let saved = saved.map(|words| {
        let said = text(words.to_owned()).font(t.t_meta).color(t.ink_2);
        el().grow(1.).child(said)
    });
    line.children(saved)
        .children(keys.iter().map(|&(key, does)| {
            row()
                .items_center()
                .gap(t.sp_1)
                .child(controls::kbd(key).self_center())
                .child(text(does.to_owned()).font(t.t_meta).color(t.ink_3))
        }))
}
