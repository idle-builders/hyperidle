//! The comments beside a document (app.css `.mg`, `.sum`, `.tv`, `.fld`, `.cm-*`): a waiting
//! comment as one faded summary, the open one as a card, the box a reply is written in and a
//! proposed change (`.chg`). A button is returned without its `.on_press`.

use super::controls::{self, Css, pressable};
use super::{theme, tokens};
use crate::spelling::marked;
use rune::{Align, El, TextDecoration, TextEdit, col, el, row, text};

/// app.css `.mg`: a card stands this much above its line's box (the old page took 6 from the top
/// of the letters, which stand 3 into it), and this far under the one before.
pub const ABOVE: f32 = 3.;
pub const APART: f32 = 8.;

/// app.css `.mg`.
pub const WIDTH: f32 = 272.;

/// Someone else's cursor in the text: its width, and the size of the name over it.
const CURSOR: f32 = 2.;
const NAME_SIZE: f32 = 10.;
const NAME_LINE: f32 = 14.;

/// Someone else's cursor at (`x`, `y`) of the page: a bar as tall as the line, and their name over
/// it while `name` is given, kept left of `edge`. It takes no press and is not read aloud.
pub fn cursor(key: &str, [x, y, h]: [f32; 3], edge: f32, name: Option<&str>) -> Vec<El> {
    let t = theme();
    let bar = el().key(key.to_owned()).size(CURSOR, h).fill(t.ink_2).pin(
        Some(x - CURSOR / 2.),
        Some(y),
        None,
        None,
    );
    let name = name.map(|name| {
        let mut font = t.t_label;
        (font.size, font.line_height) = (NAME_SIZE, NAME_LINE);
        // The room before it gives way where the name would pass the edge.
        row()
            .w(edge)
            .pin(Some(0.), Some(y - NAME_LINE), None, None)
            .child(el().w(x - CURSOR / 2.).shrink().min_w(0.))
            .child(
                row()
                    .px(t.sp_1)
                    .radius(t.r_sm)
                    .fill(t.ink_2)
                    .child(words(name, font, t.surface)),
            )
    });
    std::iter::once(bar)
        .chain(name)
        // It jumps to its place, as a caret does.
        .map(|part| part.instant_changes().paint_order(1).inert().a11y_hidden())
        .collect()
}

/// Keep cards in flow so the page can scroll to a growing reply on the first frame.
pub fn column(cards: Vec<El>) -> El {
    col()
        .instant_changes()
        .key("comment-column")
        // app.css `.mg`: right of the text, past the page's room for it.
        .ml(theme().sp_6)
        .w(WIDTH)
        .children(cards)
}

pub fn card(key: String, gap: f32) -> El {
    col().key(key).w_full().mt(gap)
}

/// app.css `.mg--on`: the open comment's card.
pub fn open_card(slot: El) -> El {
    let t = theme();
    let card = t.sh_2.iter().fold(slot, |card, &s| card.box_shadow(s));
    // app.css `.mg--on`: `z-index: 2`, over the waiting cards it grows across.
    card.paint_order(2)
        .padding(t.sp_3)
        .gap(t.sp_3)
        .radius(t.r)
        .fill(t.surface)
        .border(t.line_w, t.line)
        .border_layout()
}

fn words(said: impl Into<String>, font: rune::TextStyle, ink: rune::Color) -> El {
    text(said.into()).font(font).color(ink)
}

/// app.css `.sum` in the margin: who is in it, how many, and the latest on up to two lines.
pub fn summary(
    key: String,
    faces: &str,
    avatars: Vec<El>,
    count: &str,
    last: Option<String>,
) -> El {
    let t = theme();
    let label = match &last {
        Some(last) => format!("{faces}{count} {last}"),
        None => format!("{faces}{count}"),
    };
    let head = row()
        .items_center()
        .gap(t.sp_2)
        .child(row().gap(3.).children(avatars)) // app.css .sum-avs
        .child(words(count, t.t_label, t.ink_2));
    let inside = col()
        .w_full()
        .gap(t.sp_2)
        .padding(t.sp_2)
        .child(head)
        .children(last.map(|last| words(last, t.t_meta, t.ink_3).wrap().max_lines(2).w_full()))
        .group_opacity(0.75, 1.); // app.css .mg .sum
    pressable(key, &label)
        .justify_start()
        .w_full()
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_group()
        .hover_motion(controls::tap(t), controls::tap(t))
        .child(inside)
}

/// app.css `.tv-turn`: a message with the change it proposes.
pub fn turn(message: El, change: El) -> El {
    col().gap(theme().sp_2).child(message).child(change)
}

/// app.css `.tv-head`: where the thread also is, then what can be done with the comment.
pub fn head(also: El, resolve: El, close: El) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_1)
        .child(el().grow(1.).min_w(0.).child(also))
        .child(resolve)
        .child(close)
}

/// app.css `.tv-where`: underlined under the pointer.
pub fn also(key: &str, label: &str) -> El {
    let t = theme();
    let said = |ink| words(label, t.t_meta, ink).truncate().min_w(0.).shrink();
    underlined_on_hover(key, label, said(t.ink_3), said(t.ink))
        .justify_start()
        .max_w_full()
}

/// A button whose words take another ink and a line under them while the pointer is on it.
fn underlined_on_hover(key: &str, label: &str, plain: El, hovered: El) -> El {
    let instant = rune::Anim::INSTANT;
    pressable(key, label)
        .self_start()
        .hover_group_pointer()
        .child(plain.group_opacity(1., 0.).group_motion(instant, instant))
        .child(
            hovered
                .text_decoration(underline(label))
                .a11y_hidden()
                .absolute(0., 0.)
                .max_w_full()
                .group_opacity(0., 1.)
                .group_motion(instant, instant),
        )
}

/// app.css `.tv-btn`.
pub fn head_button(key: &str, label: &str, said: &str) -> El {
    let t = theme();
    pressable(key, said)
        .min_h(26.) // app.css .tv-btn
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_group()
        .child(
            words(label, t.t_label, t.ink_2)
                .group_color(t.ink)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
        )
}

/// app.css `.tv-msg`: an avatar, then who, when and the words.
pub fn message(avatar: El, who: &str, at: &str, body: Option<El>) -> El {
    let t = theme();
    let mut name = t.t_label;
    name.weight = 600.; // app.css .tv-who b
    let line = row()
        .items_baseline()
        .gap(t.sp_2)
        .child(words(who, name, t.ink))
        .child(words(at, t.t_meta, t.ink_3));
    row().items_start().gap(t.sp_2).child(avatar).child(
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .child(line)
            .children(body.map(|body| el().mt(2.).child(body))), // app.css .tv-text
    )
}

/// app.css `.cm-task`: a task handed off from the comment.
pub fn task(key: String, title: &str, who: &str) -> El {
    let t = theme();
    let underline = TextDecoration::underline(0..title.len())
        .offset(3.) // app.css .cm-task-t
        .color(t.line_strong);
    pressable(key, &format!("Task {title} {who}"))
        .flex_wrap()
        .justify_start()
        .items_baseline()
        .gaps(0., t.sp_2)
        .ml(30.) // app.css .cm-task
        .child(words("Task", t.t_meta, t.ink_3))
        .child(
            words(title, t.t_label, t.ink)
                .wrap()
                .text_decoration(underline),
        )
        .child(words(who, t.t_meta, t.ink_3).wrap())
}

/// app.css `.fld`: the box, then what stands under it (the picker, the note, the buttons).
pub fn field(input: El, under: impl IntoIterator<Item = Option<El>>) -> El {
    col()
        .w_full()
        .gap(theme().sp_2)
        .child(input)
        .children(under.into_iter().flatten())
}

/// app.css `.fld-note`.
pub fn note(said: &str) -> El {
    let t = theme();
    words(said, t.t_meta, t.ink_3).wrap().w_full()
}

/// app.css `.fld-acts`.
pub fn field_acts(buttons: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_2)
        .child(words("⌘↵ to send", t.t_meta, t.ink_3).grow(1.))
        .children(buttons)
}

/// app.css `.blk-add.cm-add`: the button beside a block, or beside picked words. `words` is what
/// stands next to the speech bubble.
pub fn add(key: &str, said: &str, label: Option<&str>) -> El {
    let t = theme();
    let ink = t.ink_3;
    pressable(key, said)
        .gap(t.sp_1)
        .min_h(26.) // app.css .blk-add
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_motion(controls::tap(t), controls::tap(t))
        .hover_group()
        .child(
            super::icons::bubble()
                .color(ink)
                .group_color(t.ink)
                .a11y_hidden(),
        )
        .children(label.map(|label| words(label, t.t_label, ink).group_color(t.ink)))
}

/// app.css `.anc-h`: one end of an open comment's highlight, a slim edge with a knob, `height`
/// tall with its edge at the middle.
pub fn grip(key: &str, end: bool, height: f32, wash: String, draggable: impl Fn(El) -> El) -> El {
    let t = theme();
    let said = if end {
        "Drag to change where the comment ends"
    } else {
        "Drag to change where the comment starts"
    };
    let dot = el()
        .size(KNOB, KNOB)
        .radius(t.r_sm)
        .fill(t.mark_line)
        .group_fill(t.ink_2)
        .group_scale(1.35)
        .hover_motion(controls::tap(t), controls::tap(t));
    let dot = if end {
        dot.pin(Some(2.), None, None, Some(-5.))
    } else {
        dot.pin(Some(2.), Some(-5.), None, None)
    };
    draggable(pressable(key, said))
        .help("Drag to change what this comment covers")
        .size(GRIP, height)
        .hover_group_shared(wash)
        // A group of its own, so that hovering the block does not light the grip.
        .child(
            el().pin(Some(0.), Some(0.), Some(0.), Some(0.))
                .hover_group()
                .child(
                    el().pin(Some(4.), Some(0.), None, Some(0.))
                        .w(2.)
                        .radius(t.r_sm)
                        .fill(t.mark_line)
                        .group_fill(t.ink_2),
                )
                .child(draggable(dot)),
        )
}

/// How wide a [`grip`] is; its edge is at its middle.
pub const GRIP: f32 = 10.;
/// app.css `.anc-h`: its knob, a circle: a radius over half the size is cut to half.
const KNOB: f32 = 6.;

/// app.css `.cm-receipt` as `.mg-receipt`: beside the top of the text once a comment is resolved.
pub fn receipt(top: f32, undo: El) -> El {
    let t = theme();
    col()
        .instant_changes()
        .key("comment-receipt")
        .pin(None, Some(top), Some(0.), None)
        .w(WIDTH)
        .mt(t.sp_1)
        .child(
            words(
                "Resolved. The thread stays in Conversations.",
                t.t_meta,
                t.ink_3,
            )
            .wrap(),
        )
        .child(undo.self_start())
}

/// The `Undo` of a receipt.
pub fn undo() -> El {
    let t = theme();
    let label = "Undo";
    pressable("comment-undo", label).justify_start().child(
        words(label, t.t_meta, t.ink_2).text_decoration(TextDecoration::underline(0..label.len())),
    )
}

/// An element of no size that the layout finds, at the top left of what holds it.
pub fn marker(name: &str) -> El {
    el().pin(Some(0.), Some(0.), None, None).child(
        words("\u{200b}", theme().t_meta, tokens::placeholder())
            .align(Align::Start)
            .text_highlight(rune::TextHighlight::caret(0, rune::Color::TRANSPARENT).key(name))
            .a11y_hidden(),
    )
}

/// app.css `.chg`: a proposed change, edge to edge in the card. `off` is one that was dismissed.
pub fn change(off: bool, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let change = col().mx(-t.sp_3).children(parts);
    if off {
        change.opacity(tokens::DISMISSED_OPACITY)
    } else {
        change
    }
}

/// app.css `.chg-h`: the heading, and what takes the change away again.
pub fn change_head(remove: Option<El>) -> El {
    let t = theme();
    row()
        .items_center()
        .justify_between()
        .px(t.sp_3)
        .pb(t.sp_1)
        .child(words("Proposed change", t.t_meta, t.ink_3))
        .children(remove)
}

/// app.css `.chg-h button`.
pub fn change_remove() -> El {
    let t = theme();
    let label = "Remove";
    pressable("comment-change-remove", label)
        .child(words(label, t.t_meta, t.ink_2).text_decoration(underline(label)))
}

fn underline(label: &str) -> TextDecoration {
    TextDecoration::underline(0..label.len())
}

/// app.css `.chg-l`: the sign in its column, then what is on the line.
fn change_line(sign: &str, sign_ink: rune::Color, fill: Option<rune::Color>, said: El) -> El {
    let t = theme();
    let mut strong = t.t_body;
    strong.weight = tokens::CHANGE_SIGN_WEIGHT;
    let line = row()
        .items_start()
        .px(t.sp_3)
        .py(tokens::CHANGE_LINE_PADDING)
        .child(
            col()
                .w(tokens::CHANGE_SIGN_WIDTH)
                .child(words(sign, strong, sign_ink)),
        )
        .child(said.grow(1.).shrink().min_w(0.));
    match fill {
        Some(fill) => line.fill(fill),
        None => line,
    }
}

fn line_words(said: &str, ink: rune::Color) -> El {
    words(said, theme().t_body, ink).wrap().select_text()
}

/// A line of the old text that goes.
pub fn line_out(said: &str) -> El {
    let t = theme();
    change_line(
        "−",
        t.diff_out_ink,
        Some(t.diff_out),
        line_words(said, t.ink_2),
    )
}

/// A line that stays.
pub fn line_same(said: &str) -> El {
    let t = theme();
    change_line("", t.ink_3, None, line_words(said, t.ink_3))
}

/// A line that comes.
pub fn line_in(said: &str) -> El {
    let t = theme();
    change_line("+", t.diff_in_ink, Some(t.diff_in), line_words(said, t.ink))
}

/// app.css `.chg-in`: the new text, typed straight into the line that comes. The line has an edge
/// while it is typed in.
pub fn line_typed(edit: &TextEdit, bind: impl FnOnce(El) -> El) -> El {
    let t = theme();
    let input = rune::text_input(edit, t.t_body)
        .highlight()
        .key("comment-change")
        .label("Text as it should become")
        .color(t.ink)
        .w_full()
        .no_focus_ring()
        .return_inserts_newline(true)
        .animate_edit_layout();
    let input = marked(input, edit, t.t_body, false);
    let typed = col().child(bind(input));
    let line = change_line("+", t.diff_in_ink, Some(t.diff_in), typed);
    if edit.focused {
        line.box_shadow(t.inset_typed())
    } else {
        line
    }
}

/// app.css `.chg-f`: what can be done with a proposed change, or what was.
pub fn change_foot(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_2)
        .px(t.sp_3)
        .pt(t.sp_2)
        .children(parts)
}

/// Who settled a change.
pub fn change_said(said: &str) -> El {
    let t = theme();
    words(said, t.t_meta, t.ink_2).wrap()
}

/// app.css `.fld-link`: underlined under the pointer.
pub fn link(key: &str, label: &str) -> El {
    let t = theme();
    let said = |ink| words(label, t.t_label, ink);
    underlined_on_hover(key, label, said(t.ink_2), said(t.ink))
}
