//! The old app's controls, one function each. A caller adds `.on_press` (or `.on_edit`) itself,
//! and dims a control that can't be used with [`Css::off`], not with `El::disabled`.
//!
//! A `select` opens the Mac’s own menu and calls back only on a change.

use super::{Theme, theme};
use crate::spelling::marked;
use rune::{
    Align, Cursor, Curve, Cx, Easing, El, ScrollSpec, SelectionStyle, Shape, Spring,
    TextDecoration, TextEdit, TextStyle, col, el, row, text, text_input,
};

/// What `body` and the global rules of app.css set for every control. The root view calls it.
pub fn defaults<S>(cx: &mut Cx<S>, t: Theme) {
    cx.foreground(t.ink);
    cx.focus_ring(2., 2., t.accent); // app.css :focus-visible
    cx.press_cursor(Cursor::Pointer);
}

/// What the old css says about any element.
pub trait Css {
    /// Call last, after binding the press. Unusable and dimmed, app.css `.btn:disabled`.
    fn off(self, off: bool) -> El;
    /// A field's highlight, app.css `::selection`.
    fn highlight(self) -> El;
    /// Text a person can select, highlighted the same way.
    fn select_text(self) -> El;
}

impl Css for El {
    fn highlight(self) -> El {
        let t = theme();
        self.selection_style(SelectionStyle::new(t.accent_soft).ink(t.ink))
    }

    fn select_text(self) -> El {
        self.selectable(true).highlight()
    }

    fn off(mut self, off: bool) -> El {
        // Rune skips disabled controls on hover. Give the edge to the same parent in
        // both states so a resting pointer keeps it and the two fades never compound.
        let edge = self
            .vis
            .cold_mut()
            .hover_border
            .take()
            .expect("button edge");
        let around = format!("{}-around", self.key_ref().expect("button key"));
        let button = self.disabled(off).group_border(edge);
        let t = theme();
        row()
            .key(around)
            .hover_group_pointer()
            .hover_motion(tap(t), tap(t))
            .child(if off {
                button.opacity(0.45).cursor(Cursor::NotAllowed)
            } else {
                button
            })
    }
}

/// Chromium on Mac selects a word on right click. Rune has placed the caret or
/// kept the selection under the pointer by the time it asks for the menu.
pub trait FieldBinding {
    fn bind_field<S: 'static>(
        self,
        edit: impl Fn(&mut S) -> Option<&mut TextEdit> + Copy + 'static,
    ) -> El;
}

impl FieldBinding for El {
    fn bind_field<S: 'static>(
        self,
        edit: impl Fn(&mut S) -> Option<&mut TextEdit> + Copy + 'static,
    ) -> El {
        self.on_edit_opt(edit).field_menu(
            move |s: &mut S, context, _| {
                if let Some(at) = context.hit_offset()
                    && context.selection().0 == context.selection().1
                    && let Some(field) = edit(s)
                {
                    let word = crate::field::word_at(&field.text, at);
                    if !word.is_empty() {
                        field.set_selection(word.start, word.end);
                    }
                }
                rune::PopupMenu::new()
            },
            |_, _, _, _| {},
        )
    }
}

/// The pointer and keyboard frame every pressable control shares.
pub(crate) fn pressable(key: impl Into<String>, label: &str) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .items_center()
        .justify_center()
}

fn words(label: &str, style: TextStyle, color: rune::Color) -> El {
    text(label.to_owned())
        .font(style)
        .color(color)
        .align(Align::Center)
        .wrap()
        .shrink()
}

pub(super) fn tap(t: Theme) -> Curve {
    let [a, b, c, d] = t.ease;
    Curve::tween(t.dur_tap, Easing::cubic(a, b, c, d))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Accent,
    Huddle,
    Leave,
}

/// Where the button sits, which sets its height.
#[derive(Clone, Copy, PartialEq)]
pub enum Size {
    Normal,
    /// app.css `.tbox-acts`, `.fld-acts` and `.hint-acts`.
    Small,
    /// app.css `.composer-row`.
    Composer,
    /// app.css `.in-row`.
    Row,
    /// app.css `.chg-f`.
    Change,
}

pub fn button(key: impl Into<String>, label: &str) -> El {
    btn(Kind::Plain, Size::Normal, key, label)
}

/// The plain button where app.css gives `.btn` the words' colour around it: `.msg-body` and
/// `.session-banner`.
pub fn button_in_words(key: impl Into<String>, label: &str) -> El {
    let (button, font, _) = btn_box(Kind::Plain, Size::Normal, key, label);
    button.child(words(label, font, theme().ink_2))
}

pub fn accent(key: impl Into<String>, label: &str) -> El {
    btn(Kind::Accent, Size::Normal, key, label)
}

pub fn btn(kind: Kind, size: Size, key: impl Into<String>, label: &str) -> El {
    let (button, font, ink) = btn_box(kind, size, key, label);
    button.child(words(label, font, ink))
}

/// The `.btn` without what is written in it, and how to write it.
fn btn_box(
    kind: Kind,
    size: Size,
    key: impl Into<String>,
    label: &str,
) -> (El, TextStyle, rune::Color) {
    let t = theme();
    let (fill, ink, border, hover) = match kind {
        Kind::Plain => (t.surface, t.ink, t.line_strong, t.ink_3),
        Kind::Accent | Kind::Huddle => (t.accent_soft, t.accent, t.accent_edge, t.accent),
        Kind::Leave => (t.surface, t.ink_2, t.line_strong, t.ink_3),
    };
    let (height, pad, font) = match size {
        Size::Normal => (36., t.sp_4, t.t_strong), // app.css .btn
        Size::Small => (30., t.sp_3, t.t_label),   // app.css .tbox-acts .btn
        Size::Composer => (32., t.sp_4, t.t_strong), // app.css .composer-row .btn
        Size::Row => (34., t.sp_4, t.t_strong),    // app.css .in-row .btn
        Size::Change => (28., t.sp_3, t.t_label),  // app.css .chg-f .btn
    };
    let mut button = pressable(key, label)
        .gap(t.sp_2)
        .min_h(height)
        .px(pad)
        .radius(t.r_sm)
        .border(t.line_w, border)
        .border_layout()
        .fill(fill)
        .hover_border(hover)
        .hover_motion(tap(t), tap(t));
    if kind == Kind::Accent {
        button = button.box_shadow(t.inset_hi());
    }
    let button = t
        .sh_1
        .iter()
        .fold(button, |button, &s| button.box_shadow(s));
    (button, font, ink)
}

/// app.css `.huddle-fold-btn`: a huddle's line in the messages, which opens what was said.
pub fn fold(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    pressable(key, label)
        .self_start()
        .gap(t.sp_2)
        .px(t.sp_3)
        .py(t.sp_2)
        .radius(t.r_sm)
        .hover_group_pointer()
        .hover_fill(t.sunk)
        .child(
            text(label.to_owned())
                .font(t.t_meta)
                .color(t.ink_3)
                .group_color(t.ink_2)
                .wrap(),
        )
}

/// app.css `.composer-record`: a dot says the microphone is on.
pub fn record(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let (button, font, ink) = btn_box(Kind::Plain, Size::Composer, key, label);
    let button = if on {
        button.child(el().size(8., 8.).radius(4.).fill(t.live)) // app.css .composer-record
    } else {
        button
    };
    button.checked(on).child(words(label, font, ink))
}

/// app.css `.tool`.
pub fn tool(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let (fill, ink, edge) = if on {
        (t.accent_soft, t.accent, t.accent_edge)
    } else {
        (t.surface, t.ink_2, t.line)
    };
    tool_face(key, label, fill, edge)
        .checked(on)
        .child(words(label, t.t_label, ink))
}

/// app.css `.tool`: a tool that is pressed and keeps no state.
pub fn tool_button(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    tool_face(key, label, t.surface, t.line).child(words(label, t.t_label, t.ink_2))
}

/// [`tool_button`] with a small picture before its words.
pub fn tool_with(key: impl Into<String>, lead: El, label: &str) -> El {
    let t = theme();
    tool_face(key, label, t.surface, t.line)
        .gap(t.sp_1)
        .child(lead)
        .child(words(label, t.t_label, t.ink_2))
}

fn tool_face(key: impl Into<String>, label: &str, fill: rune::Color, edge: rune::Color) -> El {
    let t = theme();
    pressable(key, label)
        .min_h(26.) // app.css .tool
        .px(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
}

/// The tray of a segmented control; its children are [`seg_button`]s.
pub fn seg(name: &str) -> El {
    let t = theme();
    row()
        .role("group")
        .label(name.to_owned())
        .self_start()
        .padding(2.) // app.css .seg
        .radius(t.r_sm)
        .fill(t.sunk)
}

pub fn seg_button(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let mut font = t.t_label;
    let mut button = pressable(key, label)
        .checked(on)
        .min_h(28.) // app.css .seg button
        .px(t.sp_3)
        .radius(t.r_sm - 1.); // app.css .seg button
    if on {
        font.weight = 600.; // app.css .seg button[aria-pressed="true"]
        button = t
            .sh_1
            .iter()
            .fold(button.fill(t.surface), |button, &s| button.box_shadow(s));
    }
    let ink = if on { t.ink } else { t.ink_3 };
    button.child(text(label.to_owned()).font(font).color(ink))
}

/// The line of choice chips; its children are [`chip`]s.
pub fn chips() -> El {
    row().flex_wrap().gap(theme().sp_1)
}

pub fn chip(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let chip = chip_as(key, label, on).checked(on);
    if on { chip.fill(t.sunk) } else { chip }
}

/// A chip that does something once, instead of being on or off.
pub fn chip_button(key: impl Into<String>, label: &str) -> El {
    chip_as(key, label, false)
}

fn chip_as(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let (edge, ink) = if on {
        (t.ink_2, t.ink)
    } else {
        (t.line, t.ink_2)
    };
    pressable(key, label)
        .min_h(28.) // app.css .chips button
        .px(t.sp_2)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .child(words(label, t.t_label, ink))
}

/// app.css `.wf-or`: a button that is only words, which take `hover` under the pointer.
pub fn words_button(
    key: impl Into<String>,
    label: &str,
    ink: rune::Color,
    hover: rune::Color,
) -> El {
    let t = theme();
    pressable(key, label)
        .radius(t.r_sm)
        .hover_group_pointer()
        .child(
            words(label, t.t_label, ink)
                .group_color(hover)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
        )
}

/// app.css `.fact-switch`. With no words, give it a `.label`.
pub fn fact_switch(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let knob = el()
        .absolute(2., 2.) // app.css .fact-knob::after
        .size(11., 11.) // app.css .fact-knob::after
        .radius(5.5) // app.css .fact-knob::after
        .fill(t.surface)
        .offset(if on { 11. } else { 0. }, 0.) // app.css .fact-switch[aria-checked="true"]
        .offset_motion(tap(t));
    let track = el()
        .size(26., 15.) // app.css .fact-knob
        .radius(8.) // app.css .fact-knob
        .fill(if on { t.ink_2 } else { t.line_strong })
        .motion(Spring::new(t.dur_tap, 0.))
        .child(knob);
    let switch = row()
        .key(key.into())
        .role("switch")
        .label(label.to_owned())
        .checked(on)
        .focusable(true)
        .press_on_return()
        .self_start()
        .items_center()
        .gap(t.sp_2)
        .radius(t.r_sm)
        .child(track);
    if label.is_empty() {
        switch
    } else {
        switch.child(text(label.to_owned()).font(t.t_meta).color(t.ink_2).wrap())
    }
}

fn field_colors(focused: bool, t: Theme) -> (rune::Color, rune::Color) {
    if focused {
        (t.ink_3, t.surface)
    } else {
        (t.line_strong, t.canvas)
    }
}

fn field_text(edit: &TextEdit, key: &str, label: &str, t: Theme) -> El {
    text_input(edit, t.t_body)
        .highlight()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(label, super::tokens::placeholder())
        .color(t.ink)
        .w_full()
        .no_focus_ring()
}

/// app.css `.pop-reply input`: one line in the small type, to reply beside a pin.
pub fn reply(edit: &TextEdit, key: &str, label: &str, hint: &str) -> El {
    let t = theme();
    let field = text_input(edit, t.t_meta)
        .highlight()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(hint, super::tokens::placeholder())
        .color(t.ink)
        .single_line()
        .align_y(Align::Center)
        .grow(1.)
        .min_w(0.)
        .min_h(30.) // app.css .pop-reply input
        .px(t.sp_2)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.canvas)
        // app.css :focus-visible, which a field shows however it got the keyboard.
        .focus_ring(2. * t.line_w, 2. * t.line_w, t.accent)
        .focus_ring_always();
    marked(field, edit, t.t_meta, true)
}

/// app.css `.in`: one line of text.
pub fn input(edit: &TextEdit, key: &str, label: &str) -> El {
    marked(unspelled(edit, key, label), edit, theme().t_body, true)
}

/// An [`input`] whose words the browser does not check, as `type="time"`.
pub fn unspelled(edit: &TextEdit, key: &str, label: &str) -> El {
    let t = theme();
    let (edge, fill) = field_colors(edit.focused, t);
    field_text(edit, key, label, t)
        .single_line()
        .align_y(Align::Center)
        .min_h(34.) // app.css .in
        .px(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
}

/// The colour of a hint in an empty field.
pub fn hint_ink() -> rune::Color {
    super::tokens::placeholder()
}

/// A field with nothing written in it while it is empty.
pub fn unhinted(field: El) -> El {
    field.placeholder("", super::tokens::placeholder())
}

/// A complete 24-hour time, with or without the colon.
pub fn clock(typed: &str) -> Option<String> {
    let (hour, minute) = match typed.split_once(':') {
        Some(parts) => parts,
        None if typed.is_ascii() && matches!(typed.len(), 3 | 4) => typed.split_at(typed.len() - 2),
        None => return None,
    };
    if !(1..=2).contains(&hour.len())
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let h = hour.parse::<u8>().ok()?;
    let m = minute.parse::<u8>().ok()?;
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

/// app.css `.in--time`.
pub fn time<S: 'static>(edit: &TextEdit, key: &str, field: El) -> El {
    let width = theme().t_body.size * 4.75; // app.css .in--time
    // Rune selects on keyboard focus. Give the first click the same behaviour.
    let first = (!edit.focused).then(|| {
        let key = key.to_owned();
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .cursor(Cursor::Text)
            .a11y_hidden()
            .tab_index(-1)
            .on_press(move |_: &mut S, tx: &mut rune::Tx| tx.focus(key.clone(), false))
    });
    col()
        .w(width)
        .min_w(width)
        .child(field.select_all_on_focus(true))
        .children(first)
}

/// Chromium scrolls a textarea until the font's box of the caret shows, which ends this far above
/// its line's end; Rune shows the whole line. The box's scrolled area reaches that much further
/// down, over the empty leading, so both cut the first line at the same height.
pub(super) const CARET_LEADING: f32 = 3.; // app.css --t-body: half of its line height less the font's own

pub(super) fn textarea_scroll(key: &str, field: El, min: f32, max: f32) -> El {
    col()
        .key(format!("{key}-scroll"))
        .w_full()
        .max_h(max + CARET_LEADING)
        .mb(-CARET_LEADING) // app.css --t-body
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            field
                .min_h(min + CARET_LEADING)
                .pb(theme().sp_2 + CARET_LEADING), // app.css --t-body
        )
}

/// app.css `.fld-in`: grows with its text up to 220 pt, then scrolls. `one` starts one line tall.
pub fn growing(
    edit: &TextEdit,
    key: &str,
    label: &str,
    one: bool,
    bind: impl FnOnce(El) -> El,
) -> El {
    let t = theme();
    let min_h = if one { 36. } else { 64. }; // app.css .fld-in
    let (edge, fill) = field_colors(edit.focused, t);
    let field = bind(
        marked(field_text(edit, key, label, t), edit, t.t_body, false)
            .return_inserts_newline(true)
            .px(t.sp_3)
            .pt(t.sp_2)
            .animate_edit_layout(),
    );
    let border = 2. * t.line_w;
    let scroll = textarea_scroll(key, field, min_h - border, 220. - border); // app.css .fld-in
    col()
        .key(format!("{key}-box"))
        .w_full()
        .min_h(min_h)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
        .child(scroll)
}

/// app.css `.wf-prompt`: the text of a `textarea.in`, `height` tall with its border. It goes in
/// an [`area_box`].
pub fn area(edit: &TextEdit, key: &str, label: &str, hint: &str, height: f32) -> El {
    let t = theme();
    marked(field_text(edit, key, label, t), edit, t.t_body, false)
        .placeholder(hint, super::tokens::placeholder())
        .return_inserts_newline(true)
        .min_h(height - 2. * t.line_w)
        .px(t.sp_3)
        .py(t.sp_2)
}

/// The box of an [`area`]: what does not fit in it scrolls.
pub fn area_box(edit: &TextEdit, key: &str, height: f32, field: El) -> El {
    let t = theme();
    let (edge, fill) = field_colors(edit.focused, t);
    col()
        .key(format!("{key}-box"))
        .w_full()
        .h(height)
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
        .child(fixed_textarea(key, field, height))
}

pub(super) fn fixed_textarea(key: &str, field: El, height: f32) -> El {
    let inner = height - 2. * theme().line_w;
    textarea_scroll(key, field, inner, inner)
}

/// A controlled select. React shows the first option if the saved id isn't listed.
pub fn select<S: 'static>(
    key: impl Into<std::rc::Rc<str>>,
    label: &str,
    current: &str,
    options: &[(&str, &str)],
    change: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
) -> El {
    picker(key, label, current, options, false, change)
}

/// Return on a closed select submits its form.
pub fn form_select<S: 'static>(
    key: impl Into<std::rc::Rc<str>>,
    label: &str,
    current: &str,
    options: &[(&str, &str)],
    wide: bool,
    submit: fn(&mut S, &mut rune::Tx),
    change: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
) -> El {
    picker(key, label, current, options, wide, change).on_key_preview(
        move |s: &mut S, event, tx| {
            let enter = event.key == rune::Key::Enter && event.mods == rune::Mods::default();
            if enter {
                submit(s, tx);
            }
            enter
        },
    )
}

fn picker<S: 'static>(
    key: impl Into<std::rc::Rc<str>>,
    label: &str,
    current: &str,
    options: &[(&str, &str)],
    wide: bool,
    change: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
) -> El {
    use rune::{Key, PopupMenu, Tx};
    use std::rc::Rc;
    let key: Rc<str> = key.into();
    let selected = options
        .iter()
        .position(|(id, _)| *id == current)
        .unwrap_or(0);
    let value = options.get(selected).map_or("", |(_, name)| *name);
    let names = options.iter().map(|(_, name)| *name);
    let button = select_box(&key, label, value, names, wide).expanded(false);
    if options.is_empty() {
        return button;
    }
    let items: Rc<[_]> = options
        .iter()
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect();
    let change = Rc::new(change);
    let open = {
        let items = items.clone();
        let change = change.clone();
        move |_: &mut S, tx: &mut Tx| {
            let current = items[selected].0.clone();
            let menu = PopupMenu::picker(items.iter().cloned(), &current);
            let change = change.clone();
            // .in:focus also paints the darker edge after a pointer press.
            tx.focus(&*key, true);
            tx.popup_menu(menu, &*key, move |s: &mut S, picked, tx| {
                if let Some(id) = picked
                    && id != current
                {
                    change(s, id, tx);
                }
            });
        }
    };
    button
        .on_press(open.clone())
        .on_key(move |s: &mut S, event, tx| {
            if event.mods.cmd || event.mods.ctrl {
                return false;
            }
            match &event.key {
                Key::Up | Key::Down | Key::Left | Key::Right => open(s, tx),
                Key::Text(letter) if !letter.trim().is_empty() => {
                    let prefix = letter.to_lowercase();
                    let mut others = items[selected + 1..].iter().chain(&items[..selected]);
                    if let Some((id, _)) = others
                        .find(|(_, title)| title.trim_start().to_lowercase().starts_with(&prefix))
                    {
                        change(s, id, tx);
                    }
                }
                _ => return false,
            }
            true
        })
}

/// app.css `select.in`, as wide as its longest option.
fn select_box<'a>(
    key: &str,
    label: &str,
    value: &str,
    options: impl Iterator<Item = &'a str>,
    wide: bool,
) -> El {
    let t = theme();
    let longest = options
        .map(|option| rune::text::measure(option, &[], t.t_body, None).0)
        .fold(0., f32::max);
    let width = longest + 35.; // the browser's select around app.css select.in
    let chevron = vec![[0., 0.], [3.5, 3.5], [7., 0.]]; // the browser's select arrow
    let arrow = el()
        .right_frac(0.)
        .top_frac(0.)
        // Chrome sets it nearer the edge of a stretched select.
        .mr(if wide { 2.5 } else { 4.5 }) // the arrow of app.css select.in
        .mt(14.5) // the arrow of app.css select.in
        .size(7., 3.5) // the browser's select arrow
        .shape(Shape::new().stroke(chevron, 2., t.ink)); // the browser's select arrow
    let button = pressable(key, label)
        .role("combobox")
        .a11y_value(value.to_owned())
        .self_start()
        .justify_start()
        .w(width)
        .min_h(34.) // app.css .in
        .px(12.) // the browser's select around app.css select.in
        .radius(t.r_sm)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .fill(t.canvas)
        .no_focus_ring()
        .focus_border(t.ink_3)
        .focus_fill(t.surface)
        // A name too long for a narrow box is cut before the arrow.
        .child(
            row()
                .shrink()
                .min_w(0.)
                .mr(7.) // app.css select.in: where Chrome cuts a long name
                .clip_x()
                .child(text(value.to_owned()).font(t.t_body).color(t.ink)),
        )
        .child(arrow);
    if wide { button.w_full() } else { button }
}

/// app.css `.in-row`: a field and what goes with it on one line.
pub fn in_row() -> El {
    row().w_full().items_center().gap(theme().sp_2)
}

/// app.css `.field`: what it is on the left, the controls and their help on the right.
pub fn field(label: &str, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .w_full()
        .items_baseline()
        .gap(t.sp_4)
        .child(
            text(label.to_owned())
                .font(t.t_label)
                .color(t.ink_2)
                .w(104.) // app.css .field
                .wrap(),
        )
        .child(
            col()
                .grow(1.)
                .shrink()
                .items_start()
                .gap(t.sp_2)
                .children(parts),
        )
}

/// app.css `.field-h`: a word of help under a control.
pub fn field_hint(said: &str) -> El {
    let t = theme();
    text(said.to_owned()).font(t.t_meta).color(t.ink_3).wrap()
}

/// app.css `.field-fixed`: what a field says that cannot be changed.
pub fn field_fixed(said: &str) -> El {
    let t = theme();
    text(said.to_owned()).font(t.t_body).color(t.ink_2).wrap()
}

/// app.css `.field-sub`: the name of a part of a field; `first` when nothing stands above it.
pub fn field_sub(said: &str, first: bool) -> El {
    let t = theme();
    let sub = text(said.to_owned()).font(t.t_label).color(t.ink_3);
    if first { sub } else { sub.mt(t.sp_2) }
}

/// app.css `.events-row`: what something happens to, and the chips of how.
pub fn events_row(about: &str, how: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .items_center()
        .child(
            text(about.to_owned())
                .font(t.t_body)
                .color(t.ink_2)
                .w(t.t_body.size * 7.5) // app.css .events-row
                .wrap(),
        )
        .child(chips().shrink().children(how))
}

/// app.css `.in-x`: takes a row of a dialog away.
pub fn in_x(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    pressable(key, label)
        .size(24., 24.) // app.css .in-x
        .radius(t.r_sm)
        .hover_group_pointer()
        .hover_fill(t.sunk)
        .items_center()
        .justify_center()
        .child(
            super::icons::remove_time()
                .group_color(t.ink)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
        )
}

/// app.css `.tbox-more`: a button that reads as an underlined link.
pub fn link(key: impl Into<String>, label: &str) -> El {
    underlined(key, label, theme().ink)
}

/// A [`link`] that takes `hover` under the pointer.
pub(super) fn underlined(key: impl Into<String>, label: &str, hover: rune::Color) -> El {
    let t = theme();
    underlined_as(key, label, t.t_meta, t.ink_3, hover)
}

/// An [`underlined`] written in `font` and `ink`.
pub(super) fn underlined_as(
    key: impl Into<String>,
    label: &str,
    font: TextStyle,
    ink: rune::Color,
    hover: rune::Color,
) -> El {
    underline_words(key, label, font, ink, hover)
        .hover_group_pointer()
        .hover_motion_within(rune::Anim::INSTANT, rune::Anim::INSTANT)
}

/// An [`underlined_as`] with no hover group of its own: its words answer to the one around it.
pub(super) fn underline_words(
    key: impl Into<String>,
    label: &str,
    font: TextStyle,
    ink: rune::Color,
    hover: rune::Color,
) -> El {
    let t = theme();
    let underline = TextDecoration::underline(0..label.len()).offset(3.); // app.css .tbox-more
    pressable(key, label)
        .self_start()
        .justify_start()
        .max_w_full()
        .radius(t.r_sm)
        .child(
            text(label.to_owned())
                .font(font)
                .color(ink)
                .wrap()
                .min_w(0.)
                .shrink()
                .text_decoration(underline)
                .group_color(hover),
        )
}

/// app.css `kbd`: a keyboard key.
pub fn kbd(name: &str) -> El {
    let t = theme();
    el().self_start()
        .px(5.) // app.css kbd
        .radius(4.) // app.css kbd
        .border_sides([t.line_w, t.line_w, 2., t.line_w], t.line) // app.css kbd
        .border_layout()
        .fill(t.surface)
        .child(
            text(name.to_owned())
                .font(t.t_label)
                .line_height_mode(rune::LineHeightMode::TopAligned)
                .color(t.ink_3),
        )
}

/// app.css `code`, inline.
pub fn code(words: &str) -> El {
    let t = theme();
    el().self_start()
        .px(t.sp_1)
        .radius(t.r_sm)
        .fill(t.sunk)
        .child(
            text(words.to_owned())
                .font(t.t_data)
                .color(t.ink)
                .select_text(),
        )
}

/// app.css `.for-btn`: who a document is for, which opens the list.
pub fn for_pick(key: impl Into<String>, label: &str, open: bool) -> El {
    let t = theme();
    let ink = if open { t.ink } else { t.ink_2 };
    let arrow = super::icons::chevron().color(ink);
    let text_el = words(label, t.t_meta, ink);
    let (text_el, arrow) = if open {
        (text_el, arrow)
    } else {
        (
            text_el
                .group_color(t.ink)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
            arrow
                .group_color(t.ink)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
        )
    };
    let button = pressable(key, label)
        .expanded(open)
        .gap(t.sp_1)
        .min_h(26.) // app.css .for-btn
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_group_pointer()
        .hover_fill(t.sunk)
        .child(text_el)
        .child(arrow);
    if open { button.fill(t.sunk) } else { button }
}
