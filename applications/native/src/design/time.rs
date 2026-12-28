//! The hour and minute parts of Workflows.tsx's input type=time.
use super::{controls, theme};
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Shape, Side, Tx, col, el, row, text};

pub struct Time {
    parts: [Option<u8>; 2],
    active: usize,
    first: Option<u8>,
    focused: bool,
    before_picker: Option<[Option<u8>; 2]>,
}

const LIMIT: [u8; 2] = [24, 60];

impl Time {
    pub fn new(hour: u8) -> Self {
        Self {
            parts: [Some(hour), Some(0)],
            active: 0,
            first: None,
            focused: false,
            before_picker: None,
        }
    }

    pub fn value(&self) -> Option<String> {
        Some(format!("{:02}:{:02}", self.parts[0]?, self.parts[1]?))
    }

    fn key(&mut self, event: &KeyEvent) -> bool {
        if event.mods.cmd || event.mods.ctrl {
            return false;
        }
        let part = self.active;
        let limit = LIMIT[part];
        let value = &mut self.parts[part];
        let first = self.first.take();
        match &event.key {
            Key::Left if part == 1 => self.active = 0,
            Key::Right if part == 0 => self.active = 1,
            Key::Tab if event.mods.shift == (part == 1) => self.active = 1 - part,
            Key::Up => *value = Some(value.map_or(0, |v| (v + 1) % limit)),
            Key::Down if event.mods.alt => self.before_picker = Some(self.parts),
            Key::Down => *value = Some((value.unwrap_or(0) + limit - 1) % limit),
            Key::Backspace | Key::Delete => *value = None,
            Key::Text(s) if s.len() == 1 && s.as_bytes()[0].is_ascii_digit() => {
                let digit = s.as_bytes()[0] - b'0';
                *value = Some((first.unwrap_or(0) * 10 + digit).min(limit - 1));
                if first.is_none() && (part == 1 || digit * 10 < limit) {
                    self.first = Some(digit);
                } else {
                    self.active = 1;
                }
            }
            Key::Text(s) if s == ":" => self.active = 1,
            _ => return false,
        }
        true
    }
}

type Get<S> = fn(&mut S) -> Option<&mut Time>;

pub fn field<S: 'static>(
    time: &Time,
    key: &'static str,
    label: &str,
    get: Get<S>,
    submit: fn(&mut S, &mut Tx),
) -> El {
    let t = theme();
    let width = t.t_body.size * 4.75; // app.css .in--time
    let (edge, fill) = controls::field_colors(time.focused, t);
    // At this width Chromium clips the digits beside the clock, scrolling the selected part into view.
    let part = if time.focused { time.active } else { 0 };
    let digits = |index: usize| {
        let words = time.parts[index].map_or_else(|| "--".into(), |v| format!("{v:02}"));
        let mut digits = text(words.clone())
            .font(t.t_body)
            .color(t.ink)
            .role("spinbutton")
            .focusable(false)
            .label(["Hours", "Minutes"][index])
            .a11y_value(words);
        if time.focused {
            digits = digits.fill(t.accent_soft);
        }
        digits
    };
    let ink = super::tokens::time_indicator();
    let clock = el()
        .key(format!("{key}-clock"))
        .size(18., 16.)
        .mr(3.) // Chromium clock indicator in app.css .in--time
        .label("Show time picker")
        .role("button")
        .focusable(true)
        .press_on_return()
        .child(
            el().size(12., 12.)
                .absolute(3., 2.)
                .radius(t.r_sm)
                .border(t.line_w, ink)
                .shape(Shape::new().stroke(vec![[6., 2.], [6., 6.], [9., 8.]], t.line_w, ink)),
        )
        .on_press(move |s: &mut S, tx: &mut Tx| {
            tx.focus(key, false);
            if let Some(time) = get(s) {
                time.before_picker = Some(time.parts);
            }
        });
    row()
        .key(key)
        .label(label.to_owned())
        .role("group")
        .a11y_value(time.value().unwrap_or_default())
        .focusable(true)
        .no_focus_ring()
        .w(width)
        .min_w(width)
        .min_h(34.) // app.css .in
        .px(t.sp_3)
        .items_center()
        .justify_between()
        .radius(t.r_sm)
        .border(t.line_w, edge)
        .border_layout()
        .fill(fill)
        .child(
            row()
                .clip_x()
                .w(t.t_body.size)
                .child(digits(part))
                .child(digits(1 - part).absolute(t.t_body.size, 0.)),
        )
        .child(clock)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            tx.focus(key, false);
            if let Some(time) = get(s) {
                time.active = 0;
                time.first = None;
            }
        })
        .on_focus_change(move |s: &mut S, focused, _| {
            if let Some(time) = get(s) {
                time.focused = focused;
                time.first = None;
                if !focused {
                    time.active = 0;
                }
            }
        })
        .on_key_preview(move |s: &mut S, event, tx| {
            let Some(time) = get(s) else { return false };
            let Some(before) = time.before_picker else {
                return false;
            };
            let part = time.active;
            let limit = LIMIT[part];
            match event.key {
                Key::Enter | Key::Escape => {
                    if event.key == Key::Escape {
                        time.parts = before;
                    }
                    time.before_picker = None;
                    tx.focus(key, false);
                }
                Key::Tab => time.active = 1 - part,
                Key::Text(_) | Key::Backspace | Key::Delete => return true,
                Key::Left => time.active = 0,
                Key::Right => time.active = 1,
                Key::Up | Key::Down => {
                    // Down advances through a list. In the closed field Up advances.
                    let step = if event.key == Key::Down { 1 } else { limit - 1 };
                    time.parts[part] = Some((time.parts[part].unwrap_or(0) + step) % limit);
                }
                _ => return false,
            }
            true
        })
        .on_focus_within_change(move |s: &mut S, within, _| {
            if !within && let Some(time) = get(s) {
                time.before_picker = None;
            }
        })
        .on_key(move |s: &mut S, event, tx| {
            // Keys on the clock bubble through the field before Rune activates the button.
            if !get(s).is_some_and(|time| time.focused) {
                return false;
            }
            if event.key == Key::Enter {
                submit(s, tx);
                true
            } else {
                get(s).is_some_and(|time| time.key(event))
            }
        })
        .children(time.before_picker.map(|_| picker(time, key, get)))
}

fn picker<S: 'static>(time: &Time, key: &'static str, get: Get<S>) -> El {
    let t = theme();
    let column = |part: usize| {
        let current = time.parts[part];
        let limit = LIMIT[part];
        col()
            .h(t.sp_8 * 3.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children((0..limit).map(move |offset| {
                let n = (offset + current.unwrap_or(0)) % limit;
                let name = format!("{n:02}");
                controls::pressable(format!("{key}-{part}-{n}"), &name)
                    .px(t.sp_3)
                    .py(t.sp_1)
                    .fill(if current == Some(n) {
                        t.accent
                    } else {
                        t.canvas
                    })
                    .hover_fill(t.hit)
                    .child(text(name).font(t.t_body).color(if current == Some(n) {
                        t.canvas
                    } else {
                        t.ink
                    }))
                    .on_press(move |s: &mut S| {
                        if let Some(time) = get(s) {
                            time.parts[part] = Some(n);
                            time.active = part;
                            time.first = None;
                        }
                    })
            }))
    };
    row()
        .key(format!("{key}-picker"))
        .anchored(key, Side::Bottom, Align::Start, 0.)
        .raise()
        .fill(t.canvas)
        .border(t.line_w, t.line_strong)
        .border_layout()
        .child(column(0))
        .child(column(1))
}
