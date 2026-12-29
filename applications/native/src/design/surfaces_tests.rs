//! What floats over a page: how each opens, closes and takes keys, as in the old app.

use super::controls::{self, Css, Kind, Size};
use super::marks::{self, Node};
use super::surfaces::{self, Dialog, PickerKey};
use super::{Look, apply, theme};
use rune::a11y::{AriaCurrent, Live, Role};
use rune::{
    Cursor, Cx, El, Env, Key, KeyEvent, Mods, Runtime, ScrollSpec, TextEdit, Tx, WheelEvent, col,
    el, row, text,
};
use std::collections::HashMap;

const WINDOW: (f32, f32) = (900., 700.);

#[derive(Default)]
struct S {
    menu: bool,
    dialog: bool,
    palette: bool,
    reason: TextEdit,
    height: f32,
    field: TextEdit,
    chosen: usize,
    picked: Vec<usize>,
    closed: usize,
    done: usize,
    cancelled: usize,
    sent: usize,
    behind: usize,
    tried: bool,
    retried: usize,
    tab_picks: bool,
}

fn key(k: Key) -> KeyEvent {
    KeyEvent {
        key: k,
        mods: Mods::default(),
    }
}

fn run(state: S, view: fn(&S, &mut Cx<S>) -> El) -> Runtime<S> {
    let mut rt = Runtime::new(state, view, WINDOW, Env::new(false, 2.));
    frames(&mut rt);
    rt
}

fn frames(rt: &mut Runtime<S>) {
    for i in 0..4 {
        rt.frame(rt.t + 0.3 * f64::from(i + 1));
    }
}

fn found(rt: &Runtime<S>, path: &str) -> Option<rune::ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|e| e.path.ends_with(path) && !e.exiting)
}

fn rect(rt: &Runtime<S>, path: &str) -> [f32; 4] {
    found(rt, path).unwrap_or_else(|| panic!("no {path}")).rect
}

fn press_at(rt: &mut Runtime<S>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(rt);
}

fn press(rt: &mut Runtime<S>, path: &str) {
    let [x, y, w, h] = rect(rt, path);
    press_at(rt, x + w / 2., y + h / 2.);
}

fn hit(rt: &mut Runtime<S>, k: Key) {
    rt.key(key(k));
    frames(rt);
}

fn focused(rt: &Runtime<S>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .map(|e| e.path)
}

fn texts(rt: &Runtime<S>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.text).collect()
}

fn base(cx: &mut Cx<S>) -> El {
    let t = apply(Look::Light, false, false);
    controls::defaults(cx, t);
    let (w, h) = cx.window_size();
    col().size(w, h)
}

fn menu_view(s: &S, cx: &mut Cx<S>) -> El {
    let rows = ["All teams", "Design"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            surfaces::menu_row(format!("row-{i}"), i == s.chosen, name, "4 tasks").on_press(
                move |s: &mut S, _: &mut Tx| {
                    s.chosen = i;
                    s.menu = false;
                },
            )
        });
    let anchor = col()
        .w(280.)
        .child(
            controls::btn(Kind::Plain, Size::Small, "toggle", "All teams")
                .on_press(|s: &mut S, _: &mut Tx| s.menu = !s.menu),
        )
        .children(
            s.menu
                .then(|| surfaces::menu("Work of one team", None, rows)),
        );
    base(cx).child(anchor).child(
        controls::btn(Kind::Plain, Size::Small, "behind", "Behind")
            .absolute(600., 600.)
            .on_press(|s: &mut S, _: &mut Tx| s.behind += 1),
    )
}

#[test]
fn a_menu_closes_only_by_its_button_or_a_row() {
    let mut rt = run(S::default(), menu_view);
    press(&mut rt, "toggle");
    let menu = found(&rt, "menu").expect("the menu is open");
    assert_eq!(
        (menu.role, menu.label.as_deref()),
        ("menu", Some("Work of one team"))
    );
    let row = found(&rt, "row-0").unwrap();
    assert_eq!(row.role, "menuitem");
    assert_eq!(found(&rt, "row-1").unwrap().role, "menuitem");
    // As wide as what it hangs under, less the old 12 at each side, 2 under it.
    let toggle = rect(&rt, "toggle");
    assert_eq!(menu.rect[0], 12.);
    assert_eq!(menu.rect[2], 280. - 24.);
    assert_eq!(menu.rect[1], toggle[1] + toggle[3] + 2.);

    // No Escape, no click outside, no arrows.
    hit(&mut rt, Key::Escape);
    press_at(&mut rt, 800., 100.);
    assert!(rt.state.menu);
    hit(&mut rt, Key::Down);
    hit(&mut rt, Key::Down);
    assert!(
        focused(&rt).is_none_or(|p| !p.contains("row-")),
        "{:?}",
        focused(&rt)
    );

    // Tab reaches rows, and only the current one shows a check mark.
    assert_eq!(texts(&rt).iter().filter(|w| *w == "✓").count(), 1);
    let mut seen = Vec::new();
    for _ in 0..4 {
        hit(&mut rt, Key::Tab);
        seen.extend(focused(&rt));
    }
    assert!(seen.iter().any(|p| p.ends_with("row-0")), "{seen:?}");
    assert!(seen.iter().any(|p| p.ends_with("row-1")), "{seen:?}");

    press(&mut rt, "row-1");
    assert!(!rt.state.menu && rt.state.chosen == 1);
}

fn dialog_view(s: &S, cx: &mut Cx<S>) -> El {
    let root = base(cx)
        .child(
            controls::btn(Kind::Plain, Size::Small, "open", "Open")
                .on_press(|s: &mut S, _: &mut Tx| s.dialog = true),
        )
        .child(
            controls::btn(Kind::Plain, Size::Small, "behind", "Behind")
                .absolute(10., 650.)
                .on_press(|s: &mut S, _: &mut Tx| s.behind += 1),
        );
    if !s.dialog {
        return root;
    }
    let dialog = Dialog {
        title: "Add a plugin",
        sub: "From a folder or a repository.",
        done: "Add",
        aside: Some(surfaces::quiet("remove", "Remove it")),
        problem: Some("The folder is empty."),
        body: std::iter::once(
            controls::input(&s.field, "where", "Where").on_edit(|s: &mut S| &mut s.field),
        )
        .chain((0..s.chosen).map(|i| el().h(40.).key(format!("line-{i}"))))
        .collect(),
    };
    root.child(surfaces::dialog(
        dialog,
        |s: &mut S, _: &mut Tx| {
            s.dialog = false;
            s.closed += 1;
        },
        |s: &mut S, _: &mut Tx| s.done += 1,
    ))
}

#[test]
fn a_dialog_opens_without_taking_focus_and_closes_by_scrim_escape_or_cancel() {
    let mut rt = run(S::default(), dialog_view);
    press(&mut rt, "open");
    // The button pressed keeps the focus it had; nothing in the dialog takes it.
    assert!(
        focused(&rt).is_none_or(|p| p.ends_with("open")),
        "{:?}",
        focused(&rt)
    );
    let dialog = found(&rt, "dialog").unwrap();
    assert_eq!(
        (dialog.role, dialog.label.as_deref()),
        ("dialog", Some("Add a plugin"))
    );
    assert!((dialog.rect[2] - 580.).abs() < 0.5);
    assert!((dialog.rect[1] - 0.08 * WINDOW.1).abs() < 0.5);
    assert!((dialog.rect[0] - (WINDOW.0 - 580.) / 2.).abs() < 0.5);
    let words = texts(&rt);
    for word in [
        "Add a plugin",
        "From a folder or a repository.",
        "The folder is empty.",
        "Remove it",
        "Cancel",
        "Add",
    ] {
        assert!(words.iter().any(|w| w == word), "{word} in {words:?}");
    }

    // A press on the dialog itself does not close it.
    press_at(&mut rt, dialog.rect[0] + 300., dialog.rect[1] + 20.);
    assert!(rt.state.dialog);
    press(&mut rt, "where");
    assert!(focused(&rt).unwrap().ends_with("where"));
    hit(&mut rt, Key::Text("notes".into()));
    assert_eq!(rt.state.field.text, "notes");
    press(&mut rt, "dialog-done");
    assert_eq!((rt.state.done, rt.state.dialog), (1, true));
    // The scrim covers the page (including top/side margins), so what is behind cannot be pressed.
    press(&mut rt, "behind");
    assert_eq!((rt.state.behind, rt.state.closed), (0, 1));
    press(&mut rt, "open");
    press_at(&mut rt, WINDOW.0 / 2., 5.); // inside top 8vh spacer
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 2));
    press(&mut rt, "open");
    press_at(&mut rt, 5., WINDOW.1 / 2.); // inside left 28pt margin
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 3));
    press(&mut rt, "open");
    press_at(&mut rt, WINDOW.0 / 2., WINDOW.1 - 10.); // below the dialog, inside inner wrapper
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 4));

    // Escape closes whether focus is outside or inside an input in the dialog.
    press(&mut rt, "open");
    hit(&mut rt, Key::Escape);
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 5));
    press(&mut rt, "open");
    press(&mut rt, "where");
    assert!(focused(&rt).unwrap().ends_with("where"));
    hit(&mut rt, Key::Escape);
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 6));

    press(&mut rt, "open");
    press(&mut rt, "dialog-cancel");
    assert_eq!((rt.state.dialog, rt.state.closed), (false, 7));
}

#[test]
fn a_dialog_does_not_trap_the_keyboard_and_scrolls_when_tall() {
    let mut rt = run(
        S {
            dialog: true,
            chosen: 20,
            ..S::default()
        },
        dialog_view,
    );
    let dialog = rect(&rt, "dialog");
    // Never taller than the window less its own margins.
    assert!(
        dialog[3] <= WINDOW.1 - 0.08 * WINDOW.1 - 28. + 0.5,
        "{dialog:?}"
    );
    let before = rect(&rt, "line-0")[1];
    rt.wheel(dialog[0] + 100., dialog[1] + 100., -200.);
    frames(&mut rt);
    assert!(rect(&rt, "line-0")[1] < before);

    let mut seen = Vec::new();
    for _ in 0..8 {
        hit(&mut rt, Key::Tab);
        seen.extend(focused(&rt));
    }
    assert!(seen.iter().any(|p| p.ends_with("behind")), "{seen:?}");
    // Scrim is tabIndex=-1 (never focused by Tab).
    assert!(!seen.iter().any(|p| p.ends_with("scrim")), "{seen:?}");
}

#[test]
fn wheel_over_scrim_does_not_scroll_page_behind_dialog_or_palette() {
    // Check both sibling scroller and ancestor scroller (as People.tsx mounts Dialog inside .detail-scroll).
    for (palette, nested) in [(false, false), (false, true), (true, false), (true, true)] {
        fn view(s: &S, cx: &mut Cx<S>) -> El {
            let page = col()
                .key("behind-scroll")
                .w_full()
                .h_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(el().key("sentinel").h(2000.));
            let overlay = if s.palette {
                surfaces::palette([el().h(80.)], |s: &mut S, _: &mut Tx| s.closed += 1)
            } else {
                surfaces::dialog(
                    Dialog {
                        title: "T",
                        sub: "S",
                        done: "Ok",
                        aside: None,
                        problem: None,
                        body: vec![el().h(80.)],
                    },
                    |s: &mut S, _: &mut Tx| s.closed += 1,
                    |_: &mut S, _: &mut Tx| {},
                )
            };
            if s.tab_picks {
                base(cx).child(page.child(overlay))
            } else {
                base(cx).child(page).child(overlay)
            }
        }
        let mut rt = run(
            S {
                palette,
                tab_picks: nested,
                ..S::default()
            },
            view,
        );
        let y0 = rect(&rt, "sentinel")[1];
        for (x, y) in [(10., 650.), (450., 650.), (450., 5.)] {
            rt.wheel_event(WheelEvent::new(0., -300.).at(x, y));
            frames(&mut rt);
            assert_eq!(
                rect(&rt, "sentinel")[1],
                y0,
                "palette={palette} nested={nested} at=({x},{y})"
            );
        }
    }
}

fn reject_view(s: &S, cx: &mut Cx<S>) -> El {
    let root = base(cx).child(
        col()
            .w(600.)
            .h(60.)
            .key("header")
            .children(s.dialog.then(|| {
                surfaces::reject(
                    &s.reason,
                    "Ada",
                    s.height,
                    |f| f.on_edit(|s: &mut S| &mut s.reason),
                    |s: &mut S, height, _: &mut Tx| s.height = height,
                    |s: &mut S, _: &mut Tx| {
                        s.dialog = false;
                        s.cancelled += 1;
                    },
                    |s: &mut S, _: &mut Tx| s.sent += 1,
                )
            })),
    );
    root
}

#[test]
fn a_reject_dialog_sends_only_with_a_reason_and_leaves_by_cancel_alone() {
    let mut rt = run(
        S {
            dialog: true,
            height: surfaces::REASON_HEIGHT,
            ..S::default()
        },
        reject_view,
    );
    assert_eq!(focused(&rt), None);
    let panel = found(&rt, "reject").unwrap();
    assert_eq!(
        (panel.role, panel.label.as_deref()),
        ("dialog", Some("Reject this review"))
    );
    assert_eq!(panel.rect[2], 380.);
    // Under the header, 28 in from its right.
    assert_eq!(panel.rect[0], 600. - 28. - 380.);
    assert_eq!(panel.rect[1], 60. + 8.);
    assert_eq!(rect(&rt, "reject-reason-box")[3], surfaces::REASON_HEIGHT);
    assert!(
        texts(&rt)
            .iter()
            .any(|w| w == "Goes back to Ada and the session that raised this review.")
    );

    press(&mut rt, "reject-send");
    hit(&mut rt, Key::Escape);
    press_at(&mut rt, 800., 600.);
    assert_eq!((rt.state.sent, rt.state.dialog), (0, true));

    press(&mut rt, "reject-reason");
    hit(&mut rt, Key::Text("too short".into()));
    hit(&mut rt, Key::Enter);
    hit(&mut rt, Key::Text("again".into()));
    assert_eq!(rt.state.reason.text, "too short\nagain");
    // A long reason scrolls inside; the box keeps its height.
    for _ in 0..8 {
        hit(&mut rt, Key::Enter);
    }
    assert_eq!(rect(&rt, "reject-reason-box")[3], surfaces::REASON_HEIGHT);
    press(&mut rt, "reject-send");
    assert_eq!(rt.state.sent, 1);
    press(&mut rt, "reject-cancel");
    assert_eq!((rt.state.cancelled, rt.state.dialog), (1, false));
}

#[test]
fn the_reason_box_resizes_wraps_scrolls_and_selects() {
    let mut rt = run(
        S {
            dialog: true,
            height: surfaces::REASON_HEIGHT,
            ..S::default()
        },
        reject_view,
    );
    // Hovering the resize grip shows the vertical resize cursor.
    let [x, y, w, h] = rect(&rt, "reject-grip");
    rt.pointer_move(x + w / 2., y + h / 2.);
    frames(&mut rt);
    assert_eq!(rt.cursor(), Cursor::ResizeRow);

    // Multi-step drag up clamps at 2 * (sp_2 + line_w) = 18; drag down grows past the window.
    let drag_by = |rt: &mut Runtime<S>, dy: f32| {
        let [gx, gy, gw, gh] = rect(rt, "reject-grip");
        let (cx, cy) = (gx + gw / 2., gy + gh / 2.);
        rt.pointer_down(cx, cy);
        rt.pointer_move(cx, cy + dy / 2.);
        frames(rt);
        rt.pointer_move(cx, cy + dy);
        rt.pointer_up(cx, cy + dy);
        frames(rt);
    };
    drag_by(&mut rt, -300.);
    assert_eq!(rect(&rt, "reject-reason-box")[3], 18.);
    drag_by(&mut rt, 800.);
    assert_eq!(rect(&rt, "reject-reason-box")[3], 818.);

    // Reset to initial height, type long wrapping text, scroll and select.
    rt.state.height = surfaces::REASON_HEIGHT;
    frames(&mut rt);
    press(&mut rt, "reject-reason");
    let long =
        "This sentence is long enough to wrap onto many lines inside the reject reason box. "
            .repeat(6);
    hit(&mut rt, Key::Text(long));
    let box_rect = rect(&rt, "reject-reason-box");
    assert_eq!(box_rect[3], surfaces::REASON_HEIGHT);
    assert!(rect(&rt, "reject-reason")[3] > surfaces::REASON_HEIGHT);
    rt.wheel(box_rect[0] + 40., box_rect[1] + 40., -200.);
    frames(&mut rt);
    assert!(found(&rt, "reject-reason").unwrap().scrolled[1] > 0.);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    frames(&mut rt);
    assert!(rt.state.reason.has_any_selection());
}

const PEOPLE: [&str; 3] = ["Ada", "Claude", "Finn"];

fn picker_view(s: &S, cx: &mut Cx<S>) -> El {
    let rows = PEOPLE.iter().enumerate().map(|(i, name)| {
        surfaces::picker_row(
            format!("who-{i}"),
            i == s.chosen,
            el().size(26., 26.),
            name,
            "writes things",
            "2 tasks",
        )
        .on_press(move |s: &mut S, _: &mut Tx| s.picked.push(i))
    });
    let picker = s
        .menu
        .then(|| surfaces::picker("Mention", rows, Some(("mention", "close")), false));
    let field = col().child(
        controls::input(&s.field, "field", "Say something")
            .on_edit(|s: &mut S| &mut s.field)
            .on_submit(|s: &mut S, _: &mut Tx| s.sent += 1),
    );
    let (chosen, tab_picks) = (s.chosen, s.tab_picks);
    let count = if s.menu { PEOPLE.len() } else { 0 };
    let field = field.on_key_preview(move |s: &mut S, ev: &KeyEvent, _: &mut Tx| {
        let asked = surfaces::picker_key(&ev.key, chosen, count, tab_picks);
        match asked {
            Some(PickerKey::Choose(i)) => s.chosen = i,
            Some(PickerKey::Pick(i)) => s.picked.push(i),
            Some(PickerKey::Close) => s.menu = false,
            None => return false,
        }
        true
    });
    base(cx)
        .child(col().w(500.).children(picker).child(field))
        .child(controls::btn(Kind::Plain, Size::Small, "behind", "Behind").absolute(600., 600.))
}

fn picking(tab_picks: bool) -> Runtime<S> {
    let mut rt = run(
        S {
            menu: true,
            tab_picks,
            ..S::default()
        },
        picker_view,
    );
    press(&mut rt, "field");
    rt
}

#[test]
fn a_picker_is_worked_from_the_field_that_keeps_focus() {
    let mut rt = picking(true);
    let list = found(&rt, "picker").unwrap();
    assert_eq!(
        (list.role, list.label.as_deref()),
        ("listbox", Some("Mention"))
    );
    assert_eq!(found(&rt, "who-0").unwrap().role, "option");
    let words = texts(&rt);
    for word in [
        "Mention",
        "agents and people, same list",
        "Ada",
        "writes things",
        "2 tasks",
        "↑↓",
        " choose",
        "↵",
        " mention",
        "esc",
        " close",
    ] {
        assert!(words.iter().any(|w| w == word), "{word} in {words:?}");
    }

    // Up from the first is the last, down from the last is the first.
    hit(&mut rt, Key::Up);
    assert_eq!(rt.state.chosen, 2);
    hit(&mut rt, Key::Down);
    assert_eq!(rt.state.chosen, 0);
    hit(&mut rt, Key::Down);
    hit(&mut rt, Key::Enter);
    hit(&mut rt, Key::Tab);
    assert_eq!(
        (rt.state.picked.as_slice(), rt.state.sent),
        (&[1, 1][..], 0)
    );
    assert!(focused(&rt).unwrap().ends_with("field"));

    // A press picks and the field keeps the keyboard.
    press(&mut rt, "who-2");
    assert_eq!(rt.state.picked, [1, 1, 2]);
    assert!(
        focused(&rt).unwrap().ends_with("field"),
        "{:?}",
        focused(&rt)
    );

    hit(&mut rt, Key::Escape);
    assert!(!rt.state.menu);
    hit(&mut rt, Key::Enter);
    assert_eq!(rt.state.sent, 1);
}

#[test]
fn a_comments_picker_leaves_tab_alone() {
    let mut rt = picking(false);
    hit(&mut rt, Key::Tab);
    assert_eq!(rt.state.picked, [0usize; 0]);
    assert!(focused(&rt).is_none_or(|p| !p.ends_with("field")));
}

fn palette_view(s: &S, cx: &mut Cx<S>) -> El {
    let root = base(cx).child(
        controls::btn(Kind::Plain, Size::Small, "behind", "Behind")
            .absolute(10., 650.)
            .on_press(|s: &mut S, _: &mut Tx| s.behind += 1),
    );
    if !s.palette {
        return root;
    }
    let words = text("Contents").font(theme().t_body);
    root.child(surfaces::palette(
        [row().child(words)],
        |s: &mut S, _: &mut Tx| {
            s.palette = false;
            s.closed += 1;
        },
    ))
}

#[test]
fn the_palette_closes_by_its_backdrop_and_leaves_keys_to_what_is_in_it() {
    let mut rt = run(
        S {
            palette: true,
            ..S::default()
        },
        palette_view,
    );
    let pal = found(&rt, "palette").unwrap();
    assert_eq!(
        (pal.role, pal.label.as_deref()),
        ("dialog", Some("Find or ask"))
    );
    assert!((pal.rect[2] - 820.).abs() < 0.5);
    assert!((pal.rect[1] - 0.12 * WINDOW.1).abs() < 0.5);
    press_at(&mut rt, pal.rect[0] + 200., pal.rect[1] + 10.);
    hit(&mut rt, Key::Escape);
    assert!(rt.state.palette);
    press(&mut rt, "behind");
    assert_eq!((rt.state.behind, rt.state.closed), (0, 1));
}

fn failed_view(s: &S, cx: &mut Cx<S>) -> El {
    let why = if s.chosen > 0 {
        "The task is gone."
    } else {
        crate::load::NO_REASON
    };
    base(cx).child(surfaces::failed(
        "failed",
        "This task",
        why,
        s.tried,
        |s: &mut S, _: &mut Tx| {
            s.tried = true;
            s.retried += 1;
        },
    ))
}

#[test]
fn a_failed_load_says_why_and_that_it_tried_again() {
    for (chosen, why) in [(0, "The server did not answer."), (1, "The task is gone.")] {
        let mut rt = run(
            S {
                chosen,
                ..S::default()
            },
            failed_view,
        );
        assert_eq!(found(&rt, "failed").unwrap().role, "alert");
        let words = texts(&rt);
        assert!(
            words.iter().any(|w| w == "This task did not load."),
            "{words:?}"
        );
        assert!(words.iter().any(|w| w == why), "{words:?}");
        press(&mut rt, "failed-retry");
        assert_eq!(rt.state.retried, 1);
        let again = format!("Tried again just now. {why}");
        assert!(texts(&rt).contains(&again), "{:?}", texts(&rt));
    }
}

#[test]
fn the_frames_have_the_old_size_and_place() {
    fn view(_: &S, cx: &mut Cx<S>) -> El {
        base(cx)
            .child(
                col()
                    .key("side")
                    .size(260., 600.)
                    .child(surfaces::notes([el().h(100.)])),
            )
            .child(
                col()
                    .key("page")
                    .absolute(0., 0.)
                    .size(600., 600.)
                    .child(surfaces::pop(30., 40., [el().h(50.)]))
                    .child(surfaces::icon_pick([el().size(26., 26.)]))
                    .child(surfaces::doc_link_box(el().h(16.))),
            )
    }
    let rt = run(S::default(), view);
    let notes = found(&rt, "notes").unwrap();
    assert_eq!(
        (notes.role, notes.label.as_deref()),
        ("dialog", Some("Notifications"))
    );
    assert_eq!(notes.rect[..3], [260. - 16., 46., 360.]);
    assert_eq!(rect(&rt, "pop")[..3], [30., 40., 300.]);
    let pick = found(&rt, "icon-pick").unwrap();
    assert_eq!(
        (pick.role, pick.label.as_deref()),
        ("dialog", Some("Pick an icon"))
    );
    assert_eq!(pick.rect[..3], [20., 4., 8. * 26. + 7. * 2. + 2. * 8. + 2.]);
    let link = rect(&rt, "doc-link-box");
    assert_eq!([link[0], link[2]], [300. - 160. + 8., 320.]);
    assert!((link[1] + link[3] - (600. - 72.)).abs() < 0.5, "{link:?}");
}

#[test]
fn glass_is_solid_when_the_person_asks_for_less_transparency() {
    fn view(_: &S, cx: &mut Cx<S>) -> El {
        let t = apply(Look::Light, false, cx.system_reduced_transparency());
        let inner = surfaces::picker(
            "Mention",
            [surfaces::picker_row(
                "who-0",
                true,
                el().size(26., 26.),
                "Finn",
                "Design",
                "free",
            )],
            None,
            false,
        );
        col()
            .size(900., 700.)
            .fill(t.canvas)
            .child(surfaces::dialog(
                Dialog {
                    title: "Glass in glass",
                    sub: "Nested frosted surfaces.",
                    done: "Ok",
                    aside: None,
                    problem: None,
                    body: vec![inner],
                },
                |_: &mut S, _: &mut Tx| {},
                |_: &mut S, _: &mut Tx| {},
            ))
    }
    let mut rt = run(S::default(), view);
    for key in ["dialog", "picker"] {
        let e = found(&rt, key).unwrap();
        assert!(e.backdrop_blur > 0. && e.fill.a < 1., "{key}");
    }
    rt.set_system_reduced_transparency(true);
    frames(&mut rt);
    for key in ["dialog", "picker"] {
        let e = found(&rt, key).unwrap();
        assert!(e.backdrop_blur == 0. && e.fill.a == 1., "{key}");
    }
}

#[test]
fn every_focusable_control_activates_on_space_and_return() {
    fn view(_: &S, cx: &mut Cx<S>) -> El {
        let inc = |i: usize| move |s: &mut S, _: &mut Tx| s.picked.push(i);
        base(cx)
            .child(controls::button("k-btn", "Btn").on_press(inc(0)))
            .child(controls::fact_switch("k-sw", "Switch", false).on_press(inc(1)))
            .child(controls::select(
                "k-sel",
                "Often",
                "day",
                &[("d", "day"), ("w", "week")],
                |s: &mut S, _, _| s.picked.push(2),
            ))
            .child(
                marks::node(
                    "k-node",
                    Node {
                        title: "Task",
                        words: "Open",
                        ..Node::default()
                    },
                )
                .on_press(inc(3)),
            )
            .child(surfaces::menu_row("k-menu", false, "Design", "4 tasks").on_press(inc(4)))
            .child(
                surfaces::picker_row("k-pick", false, el().size(26., 26.), "Ada", "Dev", "free")
                    .on_press(inc(5)),
            )
            .child(surfaces::quiet("k-quiet", "Remove").on_press(inc(6)))
            .child(surfaces::hint_skip("k-skip", "Not now").on_press(inc(7)))
            .child(surfaces::failed(
                "failed",
                "This task",
                crate::load::NO_REASON,
                false,
                inc(8),
            ))
            .child(controls::button("k-off", "Off").on_press(inc(99)).off(true))
    }
    let mut rt = run(S::default(), view);
    let keys = [
        "k-btn",
        "k-sw",
        "k-sel",
        "k-node",
        "k-menu",
        "k-pick",
        "k-quiet",
        "k-skip",
        "failed-retry",
    ];
    for (i, k) in keys.iter().enumerate() {
        rt.update(|_, tx| tx.focus(*k, true));
        frames(&mut rt);
        for key in [Key::Enter, Key::Text(" ".into())] {
            hit(&mut rt, key);
            if *k == "k-sel" {
                rt.resolve_popup(Some("w")).unwrap();
            }
        }
        assert_eq!(
            rt.state.picked.iter().filter(|&&x| x == i).count(),
            2,
            "{k} should fire on Return and Space: {:?}",
            rt.state.picked
        );
    }
    rt.update(|_, tx| tx.focus("k-off", true));
    frames(&mut rt);
    hit(&mut rt, Key::Enter);
    hit(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.picked.contains(&99));
}

#[test]
fn sizes_follow_narrow_short_windows_and_long_unspaced_text() {
    fn view(s: &S, cx: &mut Cx<S>) -> El {
        let long = "SupercalifragilisticexpialidociousWithoutAnySpacesWhatsoever".repeat(2);
        let root = base(cx);
        if s.palette {
            let rows = (0..30).map(|i| el().h(40.).key(format!("p-{i}")));
            root.child(surfaces::palette(
                [col()
                    .min_h(0.)
                    .shrink()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .children(rows)],
                |_: &mut S, _: &mut Tx| {},
            ))
        } else if s.dialog {
            root.child(surfaces::dialog(
                Dialog {
                    title: &long,
                    sub: &long,
                    done: "Add",
                    aside: Some(surfaces::quiet("q", "Remove this plugin")),
                    problem: None,
                    body: (0..20).map(|i| el().h(40.).key(format!("d-{i}"))).collect(),
                },
                |_: &mut S, _: &mut Tx| {},
                |_: &mut S, _: &mut Tx| {},
            ))
        } else {
            let menu_rows = (0..25).map(|i| {
                surfaces::menu_row(format!("m-{i}"), i == 0, &long, "12 tasks")
                    .on_press(|_: &mut S, _: &mut Tx| {})
            });
            let pick_rows = (0..25).map(|i| {
                surfaces::picker_row(
                    format!("pk-{i}"),
                    i == 0,
                    el().size(26., 26.),
                    &long,
                    &long,
                    "11 tasks",
                )
                .on_press(|_: &mut S, _: &mut Tx| {})
            });
            root.child(
                col()
                    .w(280.)
                    .h(30.)
                    .child(surfaces::menu("Teams", None, menu_rows)),
            )
            .child(
                col()
                    .w(320.)
                    .absolute(300., 0.)
                    .child(surfaces::picker("Mention", pick_rows, None, true)),
            )
            .child(col().w(360.).absolute(0., 500.).child(surfaces::hint(
                &long,
                [
                    controls::btn(Kind::Accent, Size::Small, "h-ok", "Set it up"),
                    surfaces::hint_skip("h-no", "Not now"),
                ],
            )))
        }
    }

    // Dialog follows viewport resizes (narrow 400..900 and short 220).
    let mut rt = run(
        S {
            dialog: true,
            ..S::default()
        },
        view,
    );
    for (w, h) in [(400., 700.), (600., 700.), (900., 700.), (500., 220.)] {
        rt.set_viewport((w, h), 2.);
        frames(&mut rt);
        let d = rect(&rt, "dialog");
        assert!(
            (d[2] - (w - 56.).min(580.)).abs() < 0.5,
            "w={w} h={h} d={d:?}"
        );
        assert!((d[1] - h * 0.08).abs() < 0.5, "w={w} h={h} d={d:?}");
        assert!(d[3] <= h - h * 0.08 - 28. + 0.5, "w={w} h={h} d={d:?}");
    }

    // Palette follows viewport resizes (narrow 400..900 and short 220).
    let mut rt = run(
        S {
            palette: true,
            ..S::default()
        },
        view,
    );
    for (w, h) in [(400., 700.), (600., 700.), (900., 700.), (500., 220.)] {
        rt.set_viewport((w, h), 2.);
        frames(&mut rt);
        let p = rect(&rt, "palette");
        assert!(
            (p[2] - (w - 48.).min(820.)).abs() < 0.5,
            "w={w} h={h} p={p:?}"
        );
        assert!((p[1] - h * 0.12).abs() < 0.5, "w={w} h={h} p={p:?}");
        assert!(p[3] <= h * 0.72 + 0.5, "w={w} h={h} p={p:?}");
    }

    // Long unspaced names and many rows keep menu, picker and hint within bounds (and counts intact).
    let rt = run(S::default(), view);
    let m = rect(&rt, "menu");
    assert!((m[2] - 256.).abs() < 0.5, "{m:?}");
    let m0 = rect(&rt, "m-0");
    assert!(m0[0] + m0[2] <= m[0] + m[2] + 0.5, "m={m:?} m0={m0:?}");
    let m_count = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("12 tasks"))
        .unwrap()
        .rect;
    assert!(
        m_count[0] + m_count[2] <= m[0] + m[2] + 0.5 && m_count[3] < 20.,
        "m={m:?} count={m_count:?}"
    );
    let pk = rect(&rt, "picker");
    assert!(pk[2] <= 320.5, "{pk:?}");
    let pk_load = rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("11 tasks"))
        .unwrap()
        .rect;
    assert!(
        pk_load[0] + pk_load[2] <= pk[0] + pk[2] + 0.5 && pk_load[3] < 20.,
        "pk={pk:?} load={pk_load:?}"
    );
    let h_box = rect(&rt, "hint");
    let h_no = rect(&rt, "h-no");
    assert!(h_box[2] <= 360.5, "{h_box:?}");
    assert!(
        h_no[0] + h_no[2] <= h_box[0] + h_box[2] + 0.5,
        "hint={h_box:?} skip={h_no:?}"
    );
}

#[test]
fn screen_reader_sees_roles_selected_current_hidden_marks_and_alert_updates() {
    fn view(s: &S, cx: &mut Cx<S>) -> El {
        let menu = surfaces::menu(
            "Work of one team",
            None,
            [
                surfaces::menu_row("mr-0", true, "All teams", "4 tasks"),
                surfaces::menu_row("mr-1", false, "Design", "2 tasks"),
            ],
        );
        let picker = surfaces::picker(
            "Mention",
            [
                surfaces::picker_row("pr-0", false, el().size(26., 26.), "Ada", "Dev", "free"),
                surfaces::picker_row(
                    "pr-1",
                    true,
                    el().size(26., 26.),
                    "Finn",
                    "Design",
                    "2 tasks",
                ),
            ],
            None,
            false,
        );
        let reject = surfaces::reject(
            &s.reason,
            "Ada",
            surfaces::REASON_HEIGHT,
            |f| f.on_edit(|s: &mut S| &mut s.reason),
            |_: &mut S, _, _: &mut Tx| {},
            |_: &mut S, _: &mut Tx| {},
            |_: &mut S, _: &mut Tx| {},
        );
        let failed = surfaces::failed(
            "failed",
            "This task",
            crate::load::NO_REASON,
            s.tried,
            |s: &mut S, _: &mut Tx| {
                s.tried = true;
            },
        );
        let root = base(cx)
            .child(col().w(280.).child(menu))
            .child(col().w(360.).child(picker))
            .child(col().w(420.).child(reject))
            .child(failed);
        if s.dialog {
            root.child(surfaces::dialog(
                Dialog {
                    title: "Add a plugin",
                    sub: "Sub",
                    done: "Add",
                    aside: None,
                    problem: None,
                    body: vec![],
                },
                |_: &mut S, _: &mut Tx| {},
                |_: &mut S, _: &mut Tx| {},
            ))
        } else if s.palette {
            root.child(surfaces::palette([el().h(40.)], |_: &mut S, _: &mut Tx| {}))
        } else {
            root
        }
    }

    // 1. Menu, picker, reject, and alert re-announcement on retry.
    let mut rt = run(S::default(), view);
    let tree = rt.accessibility_tree();
    let by_id: HashMap<_, _> = tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let by_key = |k: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(k))
            .map(|(id, n)| (*id, n))
    };
    let spoken = |root_id| {
        let mut out = Vec::new();
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            let n = by_id[&id];
            if id != root_id {
                if let Some(v) = n.value() {
                    out.push(v.to_owned());
                } else if let Some(l) = n.label() {
                    out.push(l.to_owned());
                }
            }
            for &c in n.children().iter().rev() {
                stack.push(c);
            }
        }
        out
    };

    let (mr0_id, mr0) = by_key("mr-0").unwrap();
    let (_, mr1) = by_key("mr-1").unwrap();
    assert_eq!(mr0.role(), Role::MenuItem);
    assert_eq!(mr0.aria_current(), Some(AriaCurrent::True));
    assert_eq!(mr1.aria_current(), None);
    let mr0_words = spoken(mr0_id);
    assert!(!mr0_words.iter().any(|w| w.contains('✓')), "{mr0_words:?}");
    assert!(mr0_words.iter().any(|w| w == "All teams"), "{mr0_words:?}");

    // `checked` on role="option" emits AccessKit `selected` (aria-selected), not `toggled`.
    let (_, pr0) = by_key("pr-0").unwrap();
    let (_, pr1) = by_key("pr-1").unwrap();
    assert_eq!(pr0.role(), Role::ListBoxOption);
    assert_eq!((pr0.is_selected(), pr0.toggled()), (Some(false), None));
    assert_eq!((pr1.is_selected(), pr1.toggled()), (Some(true), None));

    // Reject resize grip is hidden from assistive technology.
    assert!(by_key("reject-grip").is_none());

    // Alert has Live::Assertive and updates its spoken text inside the alert on Try again.
    let (alert_id, alert) = by_key("failed").unwrap();
    assert_eq!(
        (alert.role(), alert.live()),
        (Role::Alert, Some(Live::Assertive))
    );
    assert!(
        spoken(alert_id)
            .iter()
            .any(|w| w == "The server did not answer.")
    );
    press(&mut rt, "failed-retry");
    let after = rt.accessibility_tree();
    let after_by_id: HashMap<_, _> = after.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let (after_alert_id, after_alert) = after
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("failed"))
        .unwrap();
    assert_eq!(
        (after_alert.role(), after_alert.live()),
        (Role::Alert, Some(Live::Assertive))
    );
    let mut after_words = Vec::new();
    let mut stack = vec![*after_alert_id];
    while let Some(id) = stack.pop() {
        let n = after_by_id[&id];
        if id != *after_alert_id
            && let Some(w) = n.value().or_else(|| n.label())
        {
            after_words.push(w.to_owned());
        }
        for &c in n.children().iter().rev() {
            stack.push(c);
        }
    }
    assert!(
        after_words
            .iter()
            .any(|w| w == "Tried again just now. The server did not answer."),
        "{after_words:?}"
    );

    // 2. Dialog: heading role on title, Close button on scrim (not focusable).
    let rt = run(
        S {
            dialog: true,
            ..S::default()
        },
        view,
    );
    let tree = rt.accessibility_tree();
    let find = |k: &str| {
        &tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(k))
            .unwrap()
            .1
    };
    let scrim = find("scrim");
    assert_eq!((scrim.role(), scrim.label()), (Role::Button, Some("Close")));
    assert!(!scrim.supports_action(rune::a11y::Action::Focus));
    assert!(tree.nodes.iter().any(|(_, n)| n.role() == Role::Heading
        && n.value() == Some("Add a plugin")
        || (n.role() == Role::Heading && n.label() == Some("Add a plugin"))));

    // 3. Palette: scrim is a backdrop, not an unlabeled button.
    let rt = run(
        S {
            palette: true,
            ..S::default()
        },
        view,
    );
    let tree = rt.accessibility_tree();
    if let Some((_, scrim)) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("scrim"))
    {
        assert_ne!(scrim.role(), Role::Button);
    }
}

#[test]
fn a_button_under_the_pointer_keeps_its_edge_and_name_when_disabled() {
    fn view(s: &S, _: &mut Cx<S>) -> El {
        apply(Look::Light, false, false);
        row()
            .items_center()
            .child(
                controls::accent("send", "Send")
                    .help("Submit")
                    .on_press(|s: &mut S| s.sent += 1)
                    .off(!s.tried),
            )
            .child(controls::button("next", "Next").on_press(|_: &mut S| {}))
    }
    let mut rt = run(S::default(), view);
    let area = rect(&rt, "send");
    let [x, y, w, h] = area;
    rt.pointer_move(x + w / 2., y + h / 2.);
    for enabled in [false, true, false] {
        rt.update(move |s, _| s.tried = enabled);
        frames(&mut rt);
        assert_eq!(rect(&rt, "send"), area);
        let tree = rt.accessibility_tree();
        let button = &tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("send"))
            .unwrap()
            .1;
        assert_eq!(button.label(), Some("Send"));
        assert_eq!(button.is_disabled(), !enabled);
        let edge = theme().accent.premul_srgb(1.);
        assert!(
            rt.instances.iter().any(|i| i
                .border
                .iter()
                .zip(edge)
                .all(|(a, b)| (a - b).abs() < 0.01)),
            "missing hover edge, enabled = {enabled}"
        );
        let before = rt.state.sent;
        press_at(&mut rt, x + 1., y + h / 2.);
        assert_eq!(rt.state.sent, before + usize::from(enabled));
    }
    hit(&mut rt, Key::Tab);
    assert!(focused(&rt).unwrap().ends_with("next"));
}
