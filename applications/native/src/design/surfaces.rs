//! What floats over a page: the frosted glass, the menu, the dialogs, the picker list, the frames
//! whose contents the screens fill, the hint banner and the did-not-load bar. Each opens and
//! closes as its old one did; they differ, and none of them is modal.

use super::controls::{self, Css};
use super::{Theme, theme};
use crate::spelling::marked;
use rune::{
    BackdropBlur, Current, Cursor, Drag, El, Key, KeyEvent, Phase, ScrollSpec, Shadow, TextEdit,
    Tx, col, el, row, text,
};
use std::f32::consts::PI;

/// app.css `.reject textarea`: its four rows.
pub const REASON_HEIGHT: f32 = 114.;

/// app.css `.pal, .dlg, …`: the glass over `surface`, lit along its top edge. Call it before
/// adding children.
pub(super) fn glass(surface: El, radius: f32, shadows: &[Shadow]) -> El {
    let t = theme();
    let lit = radius - t.line_w;
    let tall = 2. * radius;
    let light = el()
        .absolute(0., 0.)
        .w_full()
        .h(tall)
        .corners([lit, lit, 0., 0.])
        .linear_gradient(PI, [(0., t.glass_hi), (2. / tall, t.glass_hi.alpha(0.))]); // app.css .pal
    let surface = shadows
        .iter()
        .fold(surface, |s, &shadow| s.box_shadow(shadow));
    let surface = surface
        .radius(radius)
        .fill(t.glass)
        .border(t.line_w, t.glass_edge)
        .border_layout()
        .child(light);
    match t.glass_blur {
        Some((sigma, saturate)) => {
            surface.backdrop_blur(BackdropBlur::new(sigma).saturate(saturate))
        }
        None => surface,
    }
}

/// What `overflow: hidden` cuts to inside a surface's border.
fn clipped(radius: f32, children: impl IntoIterator<Item = El>) -> El {
    col()
        .min_h(0.)
        .shrink()
        .clip_rounded(radius - theme().line_w)
        .children(children)
}

/// A rule along one side, `[top, right, bottom, left]`.
pub(super) fn ruled(part: El, sides: [f32; 4]) -> El {
    part.border_sides(sides, theme().line).border_layout()
}

fn words(words: &str, font: rune::TextStyle, color: rune::Color) -> El {
    text(words.to_owned())
        .font(font)
        .color(color)
        .wrap()
        .shrink()
}

/// app.css `.team-menu`: under what holds it, `width` wide from its left edge, or else 12 in
/// from both. Only the button that opened it or a row closes it.
pub fn menu(label: &str, width: Option<f32>, rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let place = col()
        .key("menu")
        .role("menu")
        .label(label.to_owned())
        .top_frac(1.)
        .mt(2.) // app.css .team-menu
        .left_frac(0.)
        .raise();
    let place = match width {
        Some(width) => place.w(width),
        None => place.right_frac(0.).mx(t.sp_3),
    };
    glass(place, t.r, &t.sh_3).child(clipped(t.r, rows))
}

/// app.css `.team-row`: a check for the current one, its name and a count.
pub fn menu_row(key: impl Into<String>, current: bool, name: &str, count: &str) -> El {
    let t = theme();
    let check = el()
        .w(16.) // app.css .team-row
        .children(current.then(|| text("✓").font(t.t_label).color(t.ink_2)));
    let entry = row()
        .key(key.into())
        .role("menuitem")
        .focusable(true)
        .press_on_return()
        .items_center()
        .gap(t.sp_2)
        .px(t.sp_3)
        .py(t.sp_2)
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .hover_fill(t.sunk)
        .child(check.a11y_hidden())
        .child(words(name, t.t_strong, t.ink).grow(1.))
        .child(text(count.to_owned()).font(t.t_meta).color(t.ink_3));
    if current {
        entry.current(Current::True)
    } else {
        entry
    }
}

/// app.css `.dlg-quiet`: the action a dialog keeps out of the way.
pub fn quiet(key: impl Into<String>, label: &str) -> El {
    controls::underlined(key, label, theme().diff_out_ink)
}

/// A [`quiet`] that can be off. The old `.dlg-quiet` has no `:disabled` rule, so it looks and
/// hovers the same and only does nothing: add `on_press`, then wrap it with [`quiet_state`].
pub fn quiet_words(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    controls::underline_words(key, label, t.t_meta, t.ink_3, t.diff_out_ink)
}

pub fn quiet_state(around: &str, button: El, off: bool) -> El {
    row()
        .key(around.to_owned())
        .hover_group_pointer()
        .hover_motion_within(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .child(button.disabled(off).cursor(Cursor::Pointer))
}

/// app.css `.dlg-part`: a second half of a dialog, under a line of its own.
pub fn dialog_part(title: &str, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let mut head = t.t_strong;
    head.weight = 600.; // app.css .dlg-part-h
    ruled(col(), [t.line_w, 0., 0., 0.])
        .gap(t.sp_4)
        .pt(t.sp_4)
        .child(words(title, head, t.ink))
        .children(parts)
}

/// app.css `.reach-row`: one thing connected, a word about it under its name, and at the right
/// what can be done with it.
pub fn reach_row(first: bool, name: &str, how: &str, side: El) -> El {
    let t = theme();
    let line = if first { 0. } else { t.line_w };
    // The browser's grid keeps a second line's room free under a name on its own, which lifts it.
    let lift = if how.is_empty() { t.sp_2 } else { 0. };
    let how = (!how.is_empty()).then(|| words(how, t.t_meta, t.ink_3));
    ruled(row(), [line, 0., 0., 0.])
        .items_center()
        .min_h(44.) // app.css .reach-row
        .py(t.sp_1)
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .pb(lift)
                .child(words(name, t.t_strong, t.ink))
                .children(how),
        )
        .child(row().ml(t.sp_3).child(side))
}

/// The list a field offers while it is typed in: what a browser shows for an input with a
/// datalist. It fits above or below the field and takes no focus.
pub fn suggestions(anchor: &str, rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let list = col()
        .key("suggestions")
        .role("listbox")
        .label("Suggestions")
        .anchored_fit(
            anchor.to_owned(),
            rune::Side::Bottom,
            rune::Align::Start,
            2.,
        )
        .anchored_in("dialog")
        .w_full()
        .max_h(8. * (t.t_body.line_height + 2. * t.sp_2))
        .raise()
        .radius(t.r)
        .border(t.line_w, t.line)
        .fill(t.surface);
    let list = t.sh_3.iter().fold(list, |list, &s| list.box_shadow(s));
    list.child(clipped(t.r, rows).scroll(ScrollSpec {
        stick_bottom: false,
    }))
}

/// The mark a browser puts at the end of a field with a list, while it is pointed at or typed in.
pub fn listed(field: El, typing: bool) -> El {
    let t = theme();
    let mark = row()
        .top_frac(0.)
        .right_frac(0.)
        .h(34.) // app.css .in
        .pt(t.sp_1)
        .pr(t.sp_4)
        .items_center()
        .group_opacity(if typing { 1. } else { 0. }, 1.)
        .child(words("▼", t.t_body, t.ink));
    col().w_full().hover_group().child(field).child(mark)
}

/// One of [`suggestions`].
pub fn suggestion(key: impl Into<String>, said: &str, chosen: bool) -> El {
    let t = theme();
    let entry = row()
        .key(key.into())
        .role("option")
        .a11y_selected(chosen)
        .preserve_focus_on_press(true)
        .px(t.sp_3)
        .py(t.sp_2)
        .hover_fill(t.sunk)
        .child(words(said, t.t_body, t.ink));
    if chosen { entry.fill(t.sunk) } else { entry }
}

/// What a [`dialog`] says and holds.
pub struct Dialog<'a> {
    pub title: &'a str,
    pub sub: &'a str,
    /// The accent button's word.
    pub done: &'a str,
    /// Left of the buttons: a [`quiet`] action, or a word on what comes next.
    pub aside: Option<El>,
    /// What went wrong with the last try.
    pub problem: Option<&'a str>,
    pub body: Vec<El>,
}

/// app.css `.dlg` on its scrim, over the whole of what holds it.
/// The scrim, Escape and Cancel close it. It takes no focus and does not keep the keyboard in.
/// The old form also sends on Return in a field: give each field `done` as its `on_submit`.
pub fn dialog<S: 'static>(
    d: Dialog,
    close: impl Fn(&mut S, &mut Tx) + Clone + 'static,
    done: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let head = col()
        .gap(t.sp_1)
        .pt(t.sp_5)
        .px(t.sp_6)
        .child(words(d.title, t.t_title, t.ink).role("heading").level(3))
        .child(words(d.sub, t.t_body, t.ink_3));
    let body = col().gap(t.sp_4).py(t.sp_5).px(t.sp_6).children(d.body);
    let problem = d.problem.map(|problem| {
        col()
            .key("dialog-problem")
            .pt(t.sp_2)
            .px(t.sp_6)
            .child(words(problem, t.t_meta, t.ink_2))
    });
    let foot = ruled(row(), [t.line_w, 0., 0., 0.])
        .items_center()
        .gap(t.sp_2)
        .py(t.sp_3)
        .px(t.sp_6)
        .child(row().grow(1.).shrink().children(d.aside))
        .child(controls::button("dialog-cancel", "Cancel").on_press(close.clone()))
        .child(controls::accent("dialog-done", d.done).on_press(done));
    let content = col()
        .min_h(0.)
        .shrink()
        .clip_rounded(t.r_lg - t.line_w)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(head)
        .child(body)
        .children(problem)
        .child(foot);
    let panel = col()
        .key("dialog")
        .role("dialog")
        .label(d.title.to_owned())
        .w_full()
        .max_w(580.) // app.css .dlg
        .max_h_full()
        .min_h(0.)
        .shrink()
        .on_escape(close.clone())
        .on_background_press(|_: &mut S, _: &mut Tx| {});
    over("dialog-back")
        .px(t.sp_6)
        .child(scrim().role("button").label("Close").on_press(close))
        .child(el().h_frac(0.08)) // app.css .dlg-back
        .child(
            col()
                .w_full()
                .grow(1.)
                .min_h(0.)
                .pb(t.sp_6)
                .items_center()
                .child(glass(panel, t.r_lg, &t.sh_3).child(content)),
        )
}

/// A layer over the whole of what holds it, with what it shows centred at the top.
fn over(key: &str) -> El {
    col()
        .key(key.to_owned())
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .items_center()
        .raise()
}

fn scrim() -> El {
    el().key("scrim")
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .fill(theme().scrim)
        .cursor(Cursor::Default)
        .on_wheel_any(|_, _| true)
}

/// app.css `.reject`: the dialog that asks why, under the right end of what holds it. Nothing
/// takes focus, and only Cancel closes it. `height` is the reason box's, at first
/// [`REASON_HEIGHT`]; `resize` hears what a drag on its corner makes it.
pub fn reject<S: 'static>(
    reason: &TextEdit,
    sender: &str,
    height: f32,
    bind: impl FnOnce(El) -> El,
    resize: impl Fn(&mut S, f32, &mut Tx) + 'static,
    cancel: impl Fn(&mut S, &mut Tx) + 'static,
    send: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let ask = "Why are you rejecting this?";
    let mut heading = t.t_strong;
    heading.weight = 600.; // app.css .reject-h
    let field = bind(
        marked(rune::text_input(reason, t.t_body), reason, t.t_body, false)
            .highlight()
            .key("reject-reason")
            .label(ask)
            .placeholder(
                "What is wrong, and what should happen instead…",
                super::tokens::placeholder(),
            )
            .color(t.ink)
            .w_full()
            .no_focus_ring()
            .return_inserts_newline(true)
            .min_h(height - 2. * t.line_w)
            .px(t.sp_3)
            .py(t.sp_2),
    );
    let scroll = col()
        .key("reject-reason-box")
        .h(height)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.canvas)
        .focus_within_ring(2., 2., t.accent) // app.css :focus-visible
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(field);
    let panel = col()
        .key("reject")
        .role("dialog")
        .label("Reject this review")
        .w(380.) // app.css .reject
        .top_frac(1.)
        .right_frac(0.)
        .mt(t.sp_2)
        .mr(t.sp_6)
        .gap(t.sp_2)
        .padding(t.sp_4)
        .raise();
    glass(panel, t.r, &t.sh_2)
        .child(words(ask, heading, t.ink))
        .child(resizable(
            scroll,
            "reject-grip",
            height,
            2. * (t.sp_2 + t.line_w),
            resize,
        ))
        .child(words(
            &format!("Goes back to {sender} and the session that raised this review."),
            t.t_meta,
            t.ink_3,
        ))
        .child(
            row()
                .justify_end()
                .gap(t.sp_2)
                .mt(t.sp_1)
                .child(controls::button("reject-cancel", "Cancel").on_press(cancel))
                .child(
                    controls::accent("reject-send", "Reject and send")
                        .on_press(send)
                        .off(
                            reason
                                .text
                                .trim_matches(super::content::js_space)
                                .is_empty(),
                        ),
                ),
        )
}

/// A text box with the browser's corner to drag it taller or shorter, never under `min`.
pub fn resizable<S: 'static>(
    boxed: El,
    grip: &str,
    height: f32,
    min: f32,
    resize: impl Fn(&mut S, f32, &mut Tx) + 'static,
) -> El {
    let t = theme();
    // Two slanted lines.
    let grip = el()
        .key(grip.to_owned())
        .a11y_hidden()
        .size(12., 12.) // app.css .reject textarea
        .right_frac(0.)
        .bottom_frac(0.)
        .mr(t.line_w)
        .mb(t.line_w)
        .cursor(Cursor::ResizeRow)
        .shape(grip_lines(t))
        .on_drag(move |s: &mut S, drag: &mut Drag, tx: &mut Tx| {
            if drag.phase == Phase::Down {
                drag.data = height;
            }
            resize(s, (drag.data + drag.dy).max(min), tx);
        });
    col().w_full().child(boxed).child(grip)
}

fn grip_lines(t: Theme) -> rune::Shape {
    rune::Shape::new()
        .stroke(vec![[3.5, 9.5], [10., 3.]], t.line_w, t.ink_2) // app.css .reject textarea
        .stroke(vec![[7.5, 9.5], [10., 7.]], t.line_w, t.ink_2) // app.css .reject textarea
}

/// app.css `.picker`: agents and people, or other rows, to pick from while a field keeps the
/// keyboard (see [`picker_keys`]). `keys` names what Return and Escape do, for one that says so.
pub fn picker(
    head: &str,
    rows: impl IntoIterator<Item = El>,
    keys: Option<(&str, &str)>,
    inline: bool,
) -> El {
    framed_picker(
        head,
        Some("agents and people, same list"),
        rows,
        keys,
        inline,
    )
}

/// The picker of the `/` menu: the blocks to add.
pub fn block_picker(rows: impl IntoIterator<Item = El>) -> El {
    framed_picker("Add a block", None, rows, None, false)
}

fn framed_picker(
    head: &str,
    aside: Option<&str>,
    rows: impl IntoIterator<Item = El>,
    keys: Option<(&str, &str)>,
    inline: bool,
) -> El {
    let t = theme();
    let label = |said: &str| text(said.to_owned()).font(t.t_label).color(t.ink_3);
    let top = ruled(row(), [0., 0., t.line_w, 0.])
        .justify_between()
        .gap(t.sp_2)
        .px(t.sp_3)
        .py(t.sp_2)
        .child(label(head))
        .children(aside.map(label));
    let foot = keys.map(|(enter, escape)| {
        ruled(row(), [t.line_w, 0., 0., 0.])
            .gap(t.sp_3)
            .px(t.sp_3)
            .py(t.sp_2)
            .children(
                [("↑↓", "choose"), ("↵", enter), ("esc", escape)].map(|(key, does)| {
                    row()
                        .h(t.t_meta.line_height)
                        .items_start()
                        .child(controls::kbd(key).mt(-1.)) // app.css .picker-foot, its line
                        .child(text(format!(" {does}")).font(t.t_meta).color(t.ink_3))
                }),
            )
    });
    let list = col().key("picker").role("listbox").label(head.to_owned());
    let list = if inline {
        list.max_w(420.).mt(t.sp_1) // app.css .picker--inline
    } else {
        list.mb(t.sp_2)
    };
    let all = std::iter::once(top).chain(rows).chain(foot);
    glass(list, t.r, &t.sh_2).child(clipped(t.r, all))
}

/// app.css `.picker-row`: `mark` is the avatar, `load` how busy they are. A press leaves the
/// field its focus.
pub fn picker_row(
    key: impl Into<String>,
    selected: bool,
    mark: El,
    name: &str,
    what: &str,
    load: &str,
) -> El {
    let t = theme();
    option_row(key, selected)
        .child(mark)
        .child(
            col()
                .grow(1.)
                .shrink()
                .child(words(name, picker_name(), t.ink))
                .child(words(what, t.t_meta, t.ink_3)),
        )
        .child(text(load.to_owned()).font(t.t_meta).color(t.ink_3))
}

/// app.css `.picker-row--block`: a block of the `/` menu, its icon and its name.
pub fn block_row(key: impl Into<String>, selected: bool, icon: El, name: &str) -> El {
    option_row(key, selected)
        .child(icon)
        .child(words(name, theme().t_strong, theme().ink_2))
}

/// app.css `.picker-name`, inside body text.
fn picker_name() -> rune::TextStyle {
    let t = theme();
    let mut strong = t.t_strong;
    strong.line_height = t.t_body.line_height;
    strong
}

fn option_row(key: impl Into<String>, selected: bool) -> El {
    let t = theme();
    let entry = row()
        .key(key.into())
        .role("option")
        .a11y_selected(selected)
        .focusable(true)
        .press_on_return()
        .preserve_focus_on_press(true)
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_3)
        .py(t.sp_2)
        .focus_ring_radius(t.r_sm + 4.); // app.css :focus-visible, its offset and width outside the corner
    if selected {
        entry.fill(t.accent_soft)
    } else {
        entry
    }
}

/// What a key in the field asks of its open picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickerKey {
    Choose(usize),
    Pick(usize),
    Close,
}

/// What a key asks of an open picker of `count` rows with `chosen` among them: arrows go
/// round, Return picks, Escape closes, and Tab picks where `tab_picks` (not in a comment).
pub fn picker_key(key: &Key, chosen: usize, count: usize, tab_picks: bool) -> Option<PickerKey> {
    if count == 0 {
        return None;
    }
    let chosen = chosen.min(count - 1);
    Some(match key {
        Key::Down => PickerKey::Choose((chosen + 1) % count),
        Key::Up => PickerKey::Choose((chosen + count - 1) % count),
        Key::Enter => PickerKey::Pick(chosen),
        Key::Tab if tab_picks => PickerKey::Pick(chosen),
        Key::Escape => PickerKey::Close,
        _ => return None,
    })
}

/// [`picker_key`] for a field that does nothing else with its keys.
pub fn picker_keys<S: 'static>(
    field: El,
    chosen: usize,
    count: usize,
    tab_picks: bool,
    on: impl Fn(&mut S, PickerKey, &mut Tx) + 'static,
) -> El {
    field.on_key_preview(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
        let Some(asked) = picker_key(&ev.key, chosen, count, tab_picks) else {
            return false;
        };
        on(s, asked, tx);
        true
    })
}

/// app.css `.pal-back` and `.pal`: the frame of Find or ask over what holds it.
/// A press beside it closes it; its keys are those of what is in it.
pub fn palette<S: 'static>(
    children: impl IntoIterator<Item = El>,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let panel = col()
        .key("palette")
        .role("dialog")
        .label("Find or ask")
        .w_full()
        .max_w(820.) // app.css .pal
        .max_h_frac(0.72) // app.css .pal
        .min_h(0.)
        .shrink()
        .on_background_press(|_: &mut S, _: &mut Tx| {});
    over("palette-back")
        .instant_changes() // the old box takes its new height at once
        .px(24.) // app.css .pal
        .child(scrim().on_background_press(close))
        .child(el().h_frac(0.12)) // app.css .pal-back
        .child(glass(panel, t.r_lg, &t.sh_3).child(clipped(t.r_lg, children)))
}

/// app.css `.notes`: the frame of the notifications, beside the sidebar that holds it. Its
/// contents close it; Escape and a press elsewhere do not.
pub fn notes(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let panel = col()
        .key("notes")
        .role("dialog")
        .label("Notifications")
        .w(360.) // app.css .notes
        .absolute_frac(1., 0.)
        .ml(-t.sp_4)
        .mt(46.) // app.css .notes
        .raise();
    glass(panel, t.r, &t.sh_3).child(clipped(t.r, children))
}

/// app.css `.pop`: the frame of the comments on a pin, at `left, top` in what holds it.
pub fn pop(left: f32, top: f32, children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let panel = col()
        .key("pop")
        .w(300.) // app.css .pop
        .absolute(left, top)
        .raise();
    glass(panel, t.r, &t.sh_2).children(children)
}

/// app.css `.icon-pick`: eight to a line, under its row in the tree.
pub fn icon_pick(children: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let panel = row()
        .key("icon-pick")
        .role("dialog")
        .label("Pick an icon")
        .flex_wrap()
        .gap(2.) // app.css .icon-pick
        .padding(t.sp_2)
        .w(240.) // app.css .icon-pick: eight of 26, their gaps, padding and border
        .self_start()
        .mt(t.sp_1)
        .mb(t.sp_2)
        .ml(20.); // app.css .icon-pick
    glass(panel, t.r, &t.sh_2).children(children)
}

/// app.css `.doc-link-box`: the frame of the box for a link's address, low in the middle of what
/// holds it. Its field takes no ring of its own; the frame shows it.
pub fn doc_link_box(field: El) -> El {
    let t = theme();
    let panel = col()
        .key("doc-link-box")
        .w(320.) // app.css .doc-link-box
        .left_frac(0.5)
        .bottom_frac(0.)
        .ml(t.sp_2 - 160.) // app.css .lnk-url, then .doc-link-box's translateX(-50%)
        .mb(t.sp_5 + 52.) // app.css .doc-link-box
        .px(t.sp_2)
        .py(2.) // app.css .lnk-url
        .focus_within_ring(2., 2., t.accent) // app.css :focus-visible
        .raise();
    glass(panel, t.r_sm, &t.sh_2).child(field)
}

/// app.css `.hint` as a page shows it: a dashed line of advice and what to do about it.
pub fn hint(advice: &str, actions: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .key("hint")
        .w_full()
        .max_w(720.) // app.css .tk-main > *
        .items_center()
        .justify_between()
        .gap(t.sp_4)
        .px(t.sp_4)
        .py(t.sp_3)
        .radius(t.r)
        .border(t.line_w, t.line_strong)
        .border_dash(3., 3.) // app.css .hint, as the browser dashes it
        .border_layout()
        .child(words(advice, t.t_meta, t.ink_2))
        .child(row().items_center().gap(t.sp_2).children(actions))
}

/// app.css `.hint-skip`.
pub fn hint_skip(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    controls::pressable(key, label)
        .px(t.sp_2)
        .radius(t.r_sm)
        .child(text(label.to_owned()).font(t.t_meta).color(t.ink_3))
}

/// app.css `.session-banner`: a line under a conversation's header. Without an `action` it is
/// the quieter `--waiting` one.
pub fn banner(said: &str, action: Option<El>) -> El {
    let t = theme();
    let ink = if action.is_some() { t.ink_2 } else { t.ink_3 };
    row()
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_6)
        .py(t.sp_3)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .fill(t.sunk)
        .child(words(said, t.t_body, ink).grow(1.).min_w(0.))
        .children(action)
}

/// app.css `.huddle-strip`: the line under a conversation's header while you are in its call.
pub fn call_strip(said: &str, actions: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_6)
        .py(t.sp_3)
        .border_sides([0., 0., t.line_w, 0.], t.accent_edge)
        .border_layout()
        .fill(t.accent_soft)
        .child(words(said, t.t_strong, t.accent).grow(1.).min_w(0.))
        .children(actions)
}

/// Failed.tsx: `what` did not load, why, and a way to try again. `tried` once it has been.
pub fn failed<S: 'static>(
    key: &str,
    what: &str,
    why: &str,
    tried: bool,
    retry: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let reason = if tried {
        format!("Tried again just now. {why}")
    } else {
        why.to_owned()
    };
    row()
        .key(key.to_owned())
        .role("alert")
        .items_start()
        .gap(t.sp_3)
        .child(
            col()
                .shrink()
                .child(words(&format!("{what} did not load."), t.t_body, t.ink_2))
                .child(words(&reason, t.t_meta, t.ink_3)),
        )
        .child(controls::link(format!("{key}-retry"), "Try again").on_press(retry))
}
