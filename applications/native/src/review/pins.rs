//! ReviewPart.tsx `PartBody` and Judge.tsx's pins: the badges where people and the sender point,
//! the thread beside an open one, and the list of them all.

use super::rounds::{Pin, PinState, flags_before, pins_of, rounds_of};
use super::{NOT_SENT, Names, Open, decision_approved, id, payload, sender, words};
use crate::design::controls::FieldBinding;
use crate::design::controls::{self, Css, pressable};
use crate::design::marks::{self, pin_face};
use crate::design::{surfaces, theme};
use crate::navigation::{Pending, dispatch};
use crate::reader::{self, object, string};
use crate::{State, draft, timeline};
use rune::{Cursor, Cx, El, Family, Key, SelectionChange, TextEdit, Tx, col, el, row, text};
use serde_json::Value;

const PIN: f32 = 22.;
const POP: f32 = 300.;
const DRAFT: &str = "draft";

/// The pin whose thread is open.
#[derive(Clone, PartialEq)]
pub(crate) enum Opened {
    Draft,
    Pin(String),
}

/// A new pin not sent yet.
struct Draft {
    part: String,
    /// None for a comment on a whole page.
    spot: Option<Value>,
    label: String,
}

/// What is being pointed at and said.
#[derive(Default)]
pub(crate) struct Pointing {
    pub(super) open: Option<Opened>,
    draft: Option<Draft>,
    /// The reply box's words.
    say: TextEdit,
    /// Which part's box shows and whose it is: its words last as long as this does.
    say_of: Option<(String, Opened)>,
    say_no: u64,
    /// The box's words are on their way.
    saying: bool,
    /// The box has just come up and takes the keyboard.
    focus: bool,
    /// Replies on their way: the box they came from and the pin they make.
    sends: Vec<(u64, String, Option<Pending<Option<String>>>)>,
    /// The part being dragged over and the drag, `[x, y, x2, y2]` in fractions.
    drag: Option<(String, [f64; 4])>,
    /// A press is selecting words.
    selecting: bool,
}

impl Pointing {
    pub(super) fn drag_of(&self, part: &str) -> Option<[f64; 4]> {
        self.drag
            .as_ref()
            .filter(|(of, _)| of == part)
            .map(|(_, drag)| *drag)
    }

    /// The inputs are gone from the page, with what was typed in them. The open pin stays.
    pub(super) fn unmount(&mut self) {
        self.say_of = None;
        self.say = TextEdit::default();
        self.drag = None;
        self.selecting = false;
    }

    /// Nothing is pointed at and no thread is open.
    pub(super) fn close(&mut self) {
        self.open = None;
        self.draft = None;
    }

    /// The draft's spot, when the draft is on `part`.
    pub(super) fn draft_spot(&self, part: &str) -> Option<&Value> {
        self.draft
            .as_ref()
            .filter(|d| d.part == part)
            .and_then(|d| d.spot.as_ref())
    }
}

fn spot<'a>(pin: &Pin<'a>) -> Option<&'a Value> {
    pin.from.get("spot")
}

fn parts(round: &Value) -> &[Value] {
    super::list(payload(round), "parts")
}

impl Open {
    pub(super) fn pins(&self) -> Vec<Pin<'_>> {
        let rounds = rounds_of(&self.messages, &self.review);
        let Some(round) = rounds.last() else {
            return Vec::new();
        };
        let approved = timeline::resolving(&self.messages)
            .get(id(round))
            .is_some_and(|v| string(v, "type") == Some("verdict") && decision_approved(v));
        pins_of(
            round,
            &self.messages,
            flags_before(&rounds, rounds.len() - 1),
            approved,
        )
    }

    /// Where the open thread shows: nowhere until its pin is among those read.
    fn box_of(&self) -> Option<(String, Opened)> {
        let opened = self.point.open.clone()?;
        let part = match &opened {
            Opened::Draft => self.point.draft.as_ref()?.part.clone(),
            Opened::Pin(key) => self.pins().iter().find(|p| p.id == key)?.part.to_owned(),
        };
        let shown = parts(self.round()?)
            .iter()
            .any(|p| string(p, "id") == Some(&part));
        shown.then_some((part, opened))
    }

    /// Keeps the reply box while it stays where it is, and starts another when it does not.
    pub(super) fn keep_box(&mut self) {
        #[cfg(target_os = "macos")]
        self.watch_pins();
        let now = self.box_of();
        if now == self.point.say_of {
            return;
        }
        let point = &mut self.point;
        point.focus = now.is_some();
        point.say_of = now;
        point.say = TextEdit::default();
        point.say_no += 1;
        point.saying = false;
    }

    /// Has each running page tell where the elements stand that pins are on.
    #[cfg(target_os = "macos")]
    fn watch_pins(&mut self) {
        if self.shown.pages.is_empty() {
            return;
        }
        let pins = self.pins();
        let spots: Vec<(String, String)> = pins
            .iter()
            .filter_map(|p| Some((p.part, spot(p)?)))
            .chain(
                self.point
                    .draft
                    .iter()
                    .filter_map(|d| Some((d.part.as_str(), d.spot.as_ref()?))),
            )
            .filter(|(_, spot)| string(spot, "kind") == Some("element"))
            .filter_map(|(part, spot)| {
                Some((part.to_owned(), string(spot, "selector")?.to_owned()))
            })
            .collect();
        for running in self.shown.pages.values_mut() {
            let of = spots.iter().filter(|(part, _)| *part == running.part);
            running.watch(of.map(|(_, selector)| selector.clone()).collect());
        }
    }

    fn open_thread_of(&mut self, opened: Option<Opened>) {
        self.point.open = opened;
        self.keep_box();
    }

    /// Takes in the answers to replies.
    pub(super) fn poll_replies(&mut self) -> bool {
        let mut changed = false;
        let mut sends = std::mem::take(&mut self.point.sends);
        for (box_no, anchor, pending) in &mut sends {
            let answer = Pending::poll(pending, "");
            // No answer: the old page says nothing and the box stays unable to send.
            let Some(Ok(refused)) = answer else {
                changed |= answer.is_some();
                continue;
            };
            changed = true;
            let sent = refused.is_none();
            self.problem = refused;
            if sent {
                self.view.reload();
                self.point.draft = None;
            }
            if *box_no == self.point.say_no {
                self.point.saying = false;
                if sent {
                    self.point.say = TextEdit::default();
                }
            }
            if sent {
                self.open_thread_of(Some(Opened::Pin(anchor.clone())));
            }
        }
        sends.retain(|(.., pending)| pending.is_some());
        self.point.sends.extend(sends);
        changed
    }
}

/// The anchor a reply carries: the pin's own, or the new one's.
fn anchor_of(from: &Value, review: &str) -> Value {
    let Value::Object(fields) = from else {
        return Value::Null;
    };
    let mut anchor = fields.clone();
    anchor.remove("says");
    anchor.insert("review".into(), review.into());
    Value::Object(anchor)
}

impl State {
    fn open_review(&mut self) -> Option<&mut Open> {
        self.navigation.review.as_deref_mut()
    }

    /// Something in part `part` was pointed at.
    pub(super) fn point_at(&mut self, part: &str, spot: Option<Value>, label: String) {
        if let Some(open) = self.open_review() {
            open.point.draft = Some(Draft {
                part: part.to_owned(),
                spot,
                label,
            });
            open.open_thread_of(Some(Opened::Draft));
        }
    }

    /// Judge.tsx `openPinAt`.
    fn open_pin(&mut self, pin: &str, tx: &mut Tx) {
        if let Some(open) = self.open_review() {
            open.point.draft = None;
            open.open_thread_of(Some(Opened::Pin(pin.to_owned())));
            tx.scroll_center(format!("pin-{pin}"));
        }
    }

    fn close_pin(&mut self) {
        if let Some(open) = self.open_review() {
            open.point.draft = None;
            open.open_thread_of(None);
        }
    }

    /// Judge.tsx `Say` and `reply`.
    fn say(&mut self) {
        let (Ok(session), Some(commands), Some(open)) =
            (&self.status, &self.commands, &mut self.navigation.review)
        else {
            return;
        };
        let text = open
            .point
            .say
            .text
            .trim_matches(crate::design::content::js_space);
        if text.is_empty() || open.point.saying {
            return;
        }
        let review = open.review.as_str();
        let anchor = match &open.point.say_of {
            Some((_, Opened::Pin(key))) => open
                .pins()
                .iter()
                .find(|p| p.id == key)
                .map(|p| anchor_of(p.from, review)),
            Some((_, Opened::Draft)) => open.point.draft.as_ref().and_then(|d| {
                let mut anchor = vec![
                    ("id".into(), draft::new_key().ok()?.into()),
                    ("part".into(), d.part.as_str().into()),
                    ("label".into(), d.label.as_str().into()),
                    ("review".into(), review.into()),
                ];
                anchor.extend(d.spot.clone().map(|spot| ("spot".into(), spot)));
                Some(Value::Object(anchor.into_iter().collect()))
            }),
            None => None,
        };
        let Some(anchor) = anchor else {
            return;
        };
        let pin = string(&anchor, "id").unwrap_or_default().to_owned();
        let body = object([
            ("threadId", open.thread.as_str().into()),
            ("text", text.into()),
            ("anchor", anchor),
        ]);
        let write = reader::Write::message(body, NOT_SENT);
        if let Some(pending) = dispatch(commands, session, write) {
            open.point.saying = true;
            open.point
                .sends
                .push((open.point.say_no, pin, Some(pending)));
        }
    }

    /// ReviewPart.tsx `Image`: a press starts a box, letting go over the image points at it.
    pub(super) fn image_drag(&mut self, part: &str, drag: &rune::Drag) {
        let Some(open) = self.open_review() else {
            return;
        };
        let inside = drag.x >= 0. && drag.y >= 0. && drag.x <= drag.w && drag.y <= drag.h;
        match drag.phase {
            rune::Phase::Down => {
                let [x, y] = fraction(drag.x, drag.y, drag.w, drag.h);
                open.point.drag = Some((part.to_owned(), [x, y, x, y]));
            }
            rune::Phase::Move if inside => self.image_over(part, drag.x, drag.y, drag.w, drag.h),
            // Let go outside, or called off: the box stays as it was.
            rune::Phase::Up if inside && !drag.cancelled() => {
                if let Some(area) = open.point.drag_of(part) {
                    open.point.drag = None;
                    let spot = super::spots::region(area);
                    self.point_at(part, Some(spot), "a region of the image".into());
                }
            }
            _ => {}
        }
    }

    /// The pointer moved over an image with a box started.
    pub(super) fn image_over(&mut self, part: &str, x: f32, y: f32, w: f32, h: f32) {
        if let Some(open) = self.open_review()
            && let Some((of, area)) = &mut open.point.drag
            && of == part
        {
            [area[2], area[3]] = fraction(x, y, w, h);
        }
    }

    /// A quick drag can finish between frames. Rune then reports only the final selection.
    pub(super) fn selecting_words(&mut self, selecting: bool) {
        if let Some(open) = self.open_review() {
            open.point.selecting = selecting;
        }
    }

    /// ReviewPart.tsx `Text`: letting go of a selection points at the words.
    pub(super) fn selected(
        &mut self,
        index: usize,
        mail: &str,
        change: &SelectionChange,
        tx: &mut Tx,
    ) {
        let Some(open) = self.open_review() else {
            return;
        };
        if change.dragging() {
            open.point.selecting = !change.cleared();
            return;
        }
        // The old page hears the letting go only over the words and who they are for.
        if !std::mem::take(&mut open.point.selecting) || !tx.is_hovered(mail) {
            return;
        }
        let Some(selection) = change.selection() else {
            return;
        };
        let Some((part, spot)) = open.round().and_then(|round| {
            let part = parts(round).get(index)?;
            let spot = open.shown.selection_spot(index, selection)?;
            Some((string(part, "id")?.to_owned(), spot))
        }) else {
            return;
        };
        let label = super::spots::quote(selection.text());
        tx.clear_text_selection();
        self.point_at(&part, Some(spot), label);
    }
}

fn fraction(x: f32, y: f32, w: f32, h: f32) -> [f64; 2] {
    let of = |at: f32, whole: f32| (f64::from(at) / f64::from(whole.max(1.))).clamp(0., 1.);
    [of(x, w), of(y, h)]
}

pub(super) fn mail_key(slot: &str) -> String {
    format!("review-mail-{slot}")
}

/// The name the layout finds the last letter of a pin's words by.
pub(super) fn range_key(slot: &str, pin: &str) -> String {
    format!("range-{slot}-{pin}")
}

pub(super) fn body_key(slot: &str) -> String {
    format!("art-body-{slot}")
}

/// Where a pin goes on a part's body, from its top and left: just after the words it points at,
/// or in the corner of a box. Nowhere while what it points at is not there.
#[derive(Clone, Copy)]
struct At {
    top: f32,
    left: f32,
}

/// One part's body geometry, used to place its pins.
struct Body<'a, 'n> {
    layer: &'a Layer<'a, 'n>,
    index: usize,
    slot: &'a str,
    part: &'a Value,
    rect: [f32; 4],
}

impl Body<'_, '_> {
    fn locate(&self, pin: &str, spot: &Value) -> Option<At> {
        let [x, y, width, _] = self.rect;
        let cx = self.layer.cx;
        let of = |field| string(spot, field);
        match of("kind")? {
            "line" => {
                let removed = spot.get("removed").and_then(Value::as_bool) == Some(true);
                let line = self.layer.open.shown.line(
                    self.index,
                    of("file")?,
                    spot.get("line"),
                    removed,
                )?;
                let words = cx.layout(&format!("code-{}-{}-words", self.slot, line.row));
                // A line not in view: its words are not laid out, and only its height counts.
                let right = match words {
                    Some([wx, _, ww, _]) if ww > 0. => wx + ww - x,
                    Some(_) => cx
                        .layout(&format!("code-{}-{}-text", self.slot, line.row))
                        .map_or(width, |[tx, _, tw, _]| tx + tw - x),
                    None => width,
                };
                // A line in view says where it is drawn: the sum of the rows above can be off.
                let top = cx
                    .layout(&format!("code-{}-{}", self.slot, line.row))
                    .map_or(line.top, |[_, ry, _, _]| ry - y);
                Some(At {
                    top: top + (line.height - PIN) / 2.,
                    left: right + 4. + 12.,
                })
            }
            "region" => {
                let [ix, iy, iw, ih] = cx
                    .layout(&format!("review-image-{}", self.slot))
                    .or_else(|| cx.layout(&format!("review-shot-{}-alt", self.slot)))?;
                let number = |field| spot.get(field).and_then(Value::as_f64).map(|v| v as f32);
                let (sx, sy, sw) = (number("x")?, number("y")?, number("w")?);
                Some(At {
                    top: iy - y + sy * ih - PIN / 2.,
                    left: ix - x + (sx + sw) * iw - PIN / 2.,
                })
            }
            kind @ ("figure" | "item") => {
                let (list, name, wanted) = if kind == "figure" {
                    ("figures", "label", of("label")?)
                } else {
                    ("items", "id", of("item")?)
                };
                let n = super::list(self.part, list)
                    .iter()
                    .position(|e| string(e, name) == Some(wanted))?;
                let [bx, by, bw, _] = cx.layout(&format!("{kind}-{}-{n}", self.slot))?;
                Some(At {
                    top: by - y + 6.,
                    left: bx + bw - x - PIN - 8.,
                })
            }
            #[cfg(target_os = "macos")]
            "element" => {
                let running = self.layer.open.shown.pages.get(self.slot)?;
                let [ex, ey, ew, _] = running.place(of("selector")?)?;
                let [px, py, _, _] = cx.layout(&super::live::page_key(self.slot))?;
                Some(At {
                    top: py - y + ey - 8.,
                    left: px - x + ex + ew + 4.,
                })
            }
            "range" => {
                let [rx, ry, rw, _] = cx.layout(&range_key(self.slot, pin))?;
                Some(At {
                    top: ry - y - 8.,
                    left: rx + rw - x + 4.,
                })
            }
            _ => None,
        }
    }

    /// Where pins go that point at nothing found: the corner of the page or of the part.
    fn home(&self) -> At {
        let [x, y, width, _] = self.rect;
        #[cfg(target_os = "macos")]
        if self.layer.open.shown.pages.contains_key(self.slot)
            && let Some([px, py, pw, _]) = self.layer.cx.layout(&super::live::page_key(self.slot))
        {
            return At {
                top: py - y + 6.,
                left: px - x + pw - PIN - 8.,
            };
        }
        At {
            top: 8.,
            left: width - PIN - 8.,
        }
    }
}

fn kind(pin: &Pin) -> marks::Pin {
    match pin.state {
        PinState::Open if pin.flag => marks::Pin::Agent,
        PinState::Open => marks::Pin::Mine,
        _ => marks::Pin::Done,
    }
}

/// What a part's body carries over what it shows: its pins and the open one's thread.
pub(super) struct Layer<'a, 'n> {
    pub(super) cx: &'a Cx<State>,
    pub(super) open: &'a Open,
    pub(super) pins: &'a [Pin<'a>],
    pub(super) names: &'a Names<'n>,
}

impl Layer<'_, '_> {
    pub(super) fn view(&self, index: usize, slot: &str, part: &Value) -> Vec<El> {
        let point = &self.open.point;
        if self.pins.is_empty() && point.draft.is_none() && point.drag.is_none() {
            return Vec::new();
        }
        let t = theme();
        let part_id = string(part, "id").unwrap_or_default();
        let mine: Vec<_> = self.pins.iter().filter(|p| p.part == part_id).collect();
        let draft = point.draft.as_ref().filter(|d| d.part == part_id);
        let drag = point.drag_of(part_id);
        if mine.is_empty() && draft.is_none() && drag.is_none() {
            return Vec::new();
        }
        let cx = self.cx;
        let Some(rect) = cx.layout(&body_key(slot)) else {
            return Vec::new();
        };
        let [x, y, width, _] = rect;
        let mut layer = Vec::new();
        if let Some(area) = drag
            && let Some([bx, by, bw, bh]) = cx.layout(&format!("review-shot-{slot}"))
        {
            let [left, top, w, h] = super::spots::dragged(area).map(|v| v as f32);
            layer.push(
                el().key("pin-region")
                    .absolute(bx - x + left * bw, by - y + top * bh)
                    .size(w * bw, h * bh)
                    .radius(t.r_sm)
                    .border(2. * t.line_w, t.accent) // app.css .region
                    .border_dash(6., 3.) // app.css .region, as the browser dashes it
                    .inert(),
            );
        }

        let body = Body {
            layer: self,
            index,
            slot,
            part,
            rect,
        };
        let home = body.home();
        let mut stacked = 0.;
        let mut put = |key: &str, spot: Option<&Value>| {
            let found = spot.and_then(|spot| body.locate(key, spot));
            let at = found.unwrap_or_else(|| {
                let top = home.top + PIN * 1.2 * stacked;
                stacked += 1.;
                At {
                    top,
                    left: home.left,
                }
            });
            At {
                top: at.top,
                left: at.left.max(4.).min(width - PIN - 4.),
            }
        };
        let mut open_at = None;
        for pin in &mine {
            let at = put(pin.id, spot(pin));
            let opened = matches!(&point.open, Some(Opened::Pin(key)) if key == pin.id);
            if opened {
                open_at = Some((at, Some(*pin)));
            }
            let pin_id = pin.id.to_owned();
            let label = format!("Pin {} on {}", pin.mark, pin.label);
            layer.push(
                marks::pin_button(format!("pin-{}", pin.id), &label, kind(pin), &pin.mark)
                    .expanded(opened)
                    .absolute(at.left, at.top)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let shown = s.navigation.review.as_ref().is_some_and(|open| {
                            matches!(&open.point.open, Some(Opened::Pin(key)) if *key == pin_id)
                        });
                        if shown {
                            if let Some(open) = s.open_review() {
                                open.open_thread_of(None);
                            }
                        } else {
                            s.open_pin(&pin_id, tx);
                        }
                    }),
            );
        }
        if let Some(draft) = draft {
            let at = put(DRAFT, draft.spot.as_ref());
            if point.open == Some(Opened::Draft) {
                open_at = Some((at, None));
            }
            layer.push(
                pin_face(marks::Pin::Mine, "+")
                    .key("pin-draft")
                    .box_shadow(t.sh_1[0])
                    .absolute(at.left, at.top),
            );
        }
        if let Some((at, pin)) = open_at {
            let label = pin.map(|p| p.label).or(draft.map(|d| d.label.as_str()));
            let left = at.left.min(width - POP - 4.).max(4.);
            let pop = self.pop(left, at.top + PIN + 8., label.unwrap_or_default(), pin);
            // A page's own web view is under what Rune draws, so its words would show sharp
            // through the glass, where the old box blurred them away.
            layer.push(if string(part, "kind") == Some("preview") {
                pop.fill(t.surface)
            } else {
                pop
            });
        }
        layer
    }

    fn pop(&self, left: f32, top: f32, label: &str, pin: Option<&Pin>) -> El {
        let t = theme();
        let point = &self.open.point;
        let close = pressable("pop-close", "Close")
            .radius(t.r_sm)
            // The browser draws this cross from Zapf Dingbats.
            .child(
                text("✕")
                    .font(t.t_label.family(Family::Named("Zapf Dingbats")))
                    .color(t.ink_3)
                    .a11y_hidden(),
            )
            .on_press(|s: &mut State| s.close_pin());
        let head = row()
            .w_full()
            .items_center()
            .gap(t.sp_2)
            .px(t.sp_3)
            .py(t.sp_2)
            .border_sides([0., 0., t.line_w, 0.], t.line)
            .border_layout()
            .child(
                row()
                    .grow(1.)
                    .min_w(0.)
                    .child(words(format!("on {label}"), t.t_label, t.ink_3).min_w(0.)),
            )
            .child(close);
        let thread = pin.map(|pin| {
            let mut who = crate::design::Theme::semibold(t.t_label); // app.css .pop-msg .pop-who
            who.line_height = t.t_body.line_height; // a span in a line of body text
            let said = std::iter::once((pin.asker, pin.says)).chain(
                pin.replies
                    .iter()
                    .map(|m| (sender(m), string(payload(m), "text").unwrap_or_default())),
            );
            col()
                .w_full()
                .padding(t.sp_3)
                .gap(t.sp_3)
                .children(said.map(|(by, said)| {
                    col()
                        .w_full()
                        .child(words(self.names.first(by), who, t.ink))
                        .child(words(collapsed(said), t.t_body, t.ink_2).mt(t.sp_1 / 2.)) // app.css .pop-msg p
                }))
        });
        let reply = pin.is_some();
        let (name, hint) = if reply {
            ("Reply", "Reply…")
        } else {
            ("Comment", "Ask or say something about this…")
        };
        let trimmed = point
            .say
            .text
            .trim_matches(crate::design::content::js_space);
        let field = controls::reply(&point.say, "pin-say", name, hint)
            .bind_field(|s: &mut State| s.open_review().map(|open| &mut open.point.say))
            .on_submit(|s: &mut State, _| s.say())
            // Before the field, which would only give up the keyboard.
            // Rune intercepts Escape/Enter while an input method is composing.
            .on_key_preview(|s: &mut State, event, _| {
                if event.key == Key::Escape {
                    s.close_pin();
                    true
                } else {
                    false
                }
            })
            .on_layout_tx(|s: &mut State, _, tx: &mut Tx| {
                if s.open_review()
                    .is_some_and(|open| std::mem::take(&mut open.point.focus))
                {
                    tx.focus("pin-say", true);
                }
            });
        let send = controls::button("pin-send", "Send").on_press(|s: &mut State| s.say());
        let send = send.off(trimmed.is_empty() || point.saying);
        let box_row = row()
            .key(format!("pin-box-{}", point.say_no))
            .w_full()
            .gap(t.sp_2)
            .px(t.sp_3)
            .py(t.sp_2)
            .border_sides([t.line_w, 0., 0., 0.], t.line)
            .border_layout()
            .child(field)
            .child(send);
        surfaces::pop(left, top, [head].into_iter().chain(thread).chain([box_row]))
            .cursor(Cursor::Default)
            .on_background_press(|_: &mut State| {})
    }
}

/// A paragraph as the old page reads it: every run of spaces and line breaks is one space.
fn collapsed(words: &str) -> String {
    words
        .split([' ', '\t', '\n', '\r', '\u{c}'])
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// app.css `.qa`: every question, every answer, findable without hunting.
pub(super) fn questions(round: &str, rev: u64, pins: &[Pin], names: &Names) -> Option<El> {
    if pins.is_empty() {
        return None;
    }
    let t = theme();
    let look = t.accent.r.to_bits();
    Some(rune::memo(
        "review-questions",
        (round, rev, names.you, look),
        || {
            let count = |state| pins.iter().filter(|p| p.state == state).count();
            let title = crate::design::Theme::semibold(t.t_strong); // app.css .qa-title
            let counts = [
                (count(PinState::Open), "open"),
                (count(PinState::Answered), "answered"),
            ];
            let counts = counts
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .chain([(pins.len(), "total")])
                .map(|(n, what)| text(format!("{n} {what}")).font(t.t_meta).color(t.ink_3));
            let head = row()
                .key("qa-head")
                .w_full()
                .items_center()
                .gap(t.sp_2)
                .px(t.sp_4)
                .py(t.sp_3)
                .border_sides([0., 0., t.line_w, 0.], t.line)
                .border_layout()
                .fill(t.canvas)
                .child(text("Questions on this review").font(title).color(t.ink))
                .child(row().grow(1.))
                .child(row().gap(t.sp_3).children(counts));
            let rows = pins.iter().enumerate().map(|(index, pin)| {
                let who = if pin.flag {
                    format!("{} flagged", names.first(pin.asker))
                } else if pin.asker == names.you {
                    "You asked".into()
                } else {
                    format!("{} asked", names.first(pin.asker))
                };
                let place = collapsed(&format!("{who} · on {}", pin.label));
                let says = collapsed(pin.says);
                let answer = pin
                    .replies
                    .iter()
                    .rev()
                    .find(|m| sender(m) != pin.asker)
                    .map(|m| collapsed(string(payload(m), "text").unwrap_or_default()))
                    .filter(|a| !a.is_empty());
                let (state, color) = match pin.state {
                    PinState::Open => ("Open", t.wait),
                    PinState::Answered => ("Answered", t.live),
                    PinState::Settled => ("Settled", t.ink_3),
                };
                let label = [
                    Some(pin.mark.as_str()),
                    Some(&place),
                    Some(&says),
                    answer.as_deref(),
                    Some(state),
                ]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
                let line =
                    |words: String, font, color| rune::text(words).font(font).color(color).wrap();
                let mut about = col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .child(line(place, t.t_meta, t.ink_3))
                    .child(line(says, t.t_strong, t.ink).mt(t.sp_1 / 2.)); // app.css .qa-q
                if let Some(answer) = answer {
                    about = about.child(
                        col()
                            .mt(t.sp_2)
                            .pl(t.sp_3)
                            .border_sides([0., 0., 0., 2. * t.line_w], t.line) // app.css .qa-a
                            .border_layout()
                            .child(line(answer, t.t_body, t.ink_2)),
                    );
                }
                let pin_id = pin.id.to_owned();
                let last = index + 1 == pins.len();
                pressable(format!("qa-{}", pin.id), &label)
                    .w_full()
                    .items_start()
                    .justify_start()
                    .gap(t.sp_3)
                    .px(t.sp_4)
                    .py(t.sp_3)
                    .border_sides([0., 0., if last { 0. } else { t.line_w }, 0.], t.line)
                    .border_layout()
                    .hover_fill(t.sunk)
                    .child(row().w(26.).child(pin_face(kind(pin), &pin.mark))) // app.css .qa-row
                    .child(about)
                    .child(text(state).font(t.t_label).color(color).nowrap())
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_pin(&pin_id, tx))
            });
            col()
                .role("region")
                .label("Questions on this review")
                .w_full()
                .radius(t.r)
                .border(t.line_w, t.line)
                .border_layout()
                .fill(t.surface)
                .clip_rounded(t.r)
                .child(head)
                .children(rows)
        },
    ))
}
