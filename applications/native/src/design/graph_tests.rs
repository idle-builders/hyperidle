//! Arrows follow their chips in the same frame across layout changes, folding, picking, window
//! resizes and vertical/horizontal scrolling, rest without repainting, and never draw over the
//! header or side box.
use super::*;
use crate::design::{Look, apply, page};
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime, text};
use std::cell::Cell;
use std::rc::Rc;

struct S {
    title_a: String,
    folded: bool,
    picked: bool,
    views: Rc<Cell<usize>>,
}

fn chip_box(key: &str, label: &str) -> El {
    col()
        .key(key)
        .w_full()
        .padding(8.)
        .child(text(label.to_owned()).wrap())
}

fn view(s: &S, cx: &mut Cx<S>) -> El {
    s.views.set(s.views.get() + 1);
    apply(Look::Light, false, false);
    let mut first = vec![];
    if !s.folded {
        first.push(Branch {
            key: "part-top".into(),
            chip: chip_box("top", "Above"),
            kids: vec![],
        });
    }
    first.push(Branch {
        key: "part-a".into(),
        chip: chip_box("a", &s.title_a),
        kids: if s.picked {
            vec![Branch {
                key: "part-c".into(),
                chip: chip_box("c", "Child in second column"),
                kids: vec![Branch {
                    key: "part-d".into(),
                    chip: chip_box("d", "Grandchild in third column"),
                    kids: vec![],
                }],
            }]
        } else {
            vec![]
        },
    });
    first.push(Branch {
        key: "part-b".into(),
        chip: chip_box("b", "Lower chip"),
        kids: vec![],
    });
    let mut arrows = vec![Arrow {
        from: "a".into(),
        to: "b".into(),
        way: Way::Down,
        open: true,
    }];
    if s.picked {
        arrows.push(Arrow {
            from: "a".into(),
            to: "c".into(),
            way: Way::Right,
            open: true,
        });
    }
    let (map, wide) = graph(s.picked, first, arrows);
    let body = page::column([
        el().key("title-row").w_full().h(30.),
        map,
        el().w_full().h(600.),
    ]);
    let head = page::detail_head([el().key("head-chip").size(40., 20.)]);
    let side = page::tbox("About this task", [el().key("side-body").w_full().h(200.)]);
    col().w_full().h_full().child(page::detail_watching(
        cx,
        Some(head),
        [page::page(body, side)],
        wide,
        Default::default(),
    ))
}

fn open_arrow_instances(rt: &Runtime<S>) -> Vec<[f32; 4]> {
    let ink = crate::design::Theme::light().ink_3;
    let ink = if rt.srgb_blend() {
        ink.premul_srgb(1.0)
    } else {
        ink.premul(1.0)
    };
    rt.instances()
        .iter()
        .filter(|i| i.fill.iter().zip(ink).all(|(a, b)| (a - b).abs() < 0.02))
        .map(|i| i.rect)
        .collect()
}

fn rect_of(rt: &Runtime<S>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect(key)
        .rect
}

/// Checks the vertical arrow `a -> b` spans from `a.bottom + 2` to `b.top - 4` in physical px.
fn check_down_arrow(rt: &Runtime<S>, scale: f32) {
    let a = rect_of(rt, "a");
    let b = rect_of(rt, "b");
    let rects = open_arrow_instances(rt);
    assert!(!rects.is_empty(), "expected open arrow instances");
    let (mut top, mut bottom) = (f32::MAX, f32::MIN);
    for r in &rects {
        // Restrict to x near `a.left + 23` so horizontal arrows don't affect the y span.
        let cx = r[0] + r[2] * 0.5;
        if (cx - (a[0] + 23.) * scale).abs() < 20. {
            top = top.min(r[1]);
            bottom = bottom.max(r[1] + r[3]);
        }
    }
    let upper = (a[1] + a[3] + 2.) * scale;
    let lower = (b[1] - 4.) * scale;
    assert!(
        (top - upper).abs() < 6.,
        "arrow top {top} != expected {upper} (a={a:?} b={b:?})"
    );
    assert!(
        (bottom - lower).abs() < 6.,
        "arrow bottom {bottom} != expected {lower} (a={a:?} b={b:?})"
    );
}

/// Checks the horizontal arrow `a -> c` spans from `a.right + 3` to `c.left - 7` in physical px.
fn check_right_arrow(rt: &Runtime<S>, scale: f32) {
    let a = rect_of(rt, "a");
    let c = rect_of(rt, "c");
    let rects = open_arrow_instances(rt);
    let (mut left, mut right) = (f32::MAX, f32::MIN);
    let expected_left = (a[0] + a[2] + 3.) * scale;
    let expected_right = (c[0] - 7.) * scale;
    for r in &rects {
        if r[0] >= expected_left - 10. && r[0] + r[2] <= expected_right + 16. {
            left = left.min(r[0]);
            right = right.max(r[0] + r[2]);
        }
    }
    assert!(
        (left - expected_left).abs() < 8.,
        "right arrow left {left} != {expected_left} (a={a:?} c={c:?})"
    );
    assert!(
        (right - expected_right).abs() < 8.,
        "right arrow right {right} != {expected_right} (a={a:?} c={c:?})"
    );
}

#[test]
fn arrows_follow_layout_fold_pick_resize_and_both_scrolls_without_lag_or_overflow() {
    let views = Rc::new(Cell::new(0));
    let state = S {
        title_a: "Short title".into(),
        folded: false,
        picked: false,
        views: Rc::clone(&views),
    };
    let mut rt = Runtime::new(state, view, (1100., 500.), Env::new(false, 2.));
    rt.frame(1.);
    check_down_arrow(&rt, 2.);

    rt.frame(1.5);
    // Rests: no extra frame and no view rebuild.
    let views_at_rest = views.get();
    assert!(!rt.frame(2.), "nothing changes, so nothing paints on");
    assert_eq!(views.get(), views_at_rest);

    // Title grows taller (wraps across multiple lines): arrow moves in the same frame.
    let before_h = rect_of(&rt, "a")[3];
    rt.update(|s, _| {
        s.title_a = "A much longer title that wraps over several lines inside the narrow chip box so its height increases".into();
    });
    rt.frame(3.);
    assert!(rect_of(&rt, "a")[3] > before_h + 10., "title did not grow");
    check_down_arrow(&rt, 2.);

    // Folding removes the chip above `a`: arrow moves up in the same frame.
    let a_y_before = rect_of(&rt, "a")[1];
    rt.update(|s, _| s.folded = true);
    rt.frame(4.);
    assert!(rect_of(&rt, "a")[1] < a_y_before - 10.);
    check_down_arrow(&rt, 2.);

    // Unfolding puts it back: arrow moves down in the same frame.
    rt.update(|s, _| s.folded = false);
    rt.frame(5.);
    check_down_arrow(&rt, 2.);

    // Picking opens columns 2 and 3 (narrower chips + right arrow): both arrows land in frame.
    rt.update(|s, _| s.picked = true);
    rt.frame(6.);
    check_down_arrow(&rt, 2.);
    check_right_arrow(&rt, 2.);

    // Vertical scroll: view does NOT rebuild during pure scroll, arrow moves with chips,
    // and no arrow draws over `detail-head`.
    let head = rect_of(&rt, "detail-head");
    let views_before_scroll = views.get();
    let a_y_pre = rect_of(&rt, "a")[1];
    rt.wheel(200., 250., -60.);
    rt.frame(7.);
    assert!(
        rect_of(&rt, "a")[1] < a_y_pre - 10.,
        "vertical wheel did not scroll"
    );
    assert_eq!(
        views.get(),
        views_before_scroll,
        "pure scroll must not rerun view"
    );
    check_down_arrow(&rt, 2.);
    for r in open_arrow_instances(&rt) {
        assert!(
            r[1] >= (head[1] + head[3]) * 2. - 1.,
            "arrow painted over detail-head: {r:?} head={head:?}"
        );
    }

    // Commit while vertically scrolled: arrows must stay on chips (no double-subtracted scroll).
    rt.update(|s, _| s.title_a = "Medium title while scrolled".into());
    rt.frame(8.);
    check_down_arrow(&rt, 2.);
    check_right_arrow(&rt, 2.);

    // Resize window narrow so the 3-column graph overflows its column.
    rt.set_viewport((560., 500.), 2.);
    rt.frame(9.);
    assert_eq!(rect_of(&rt, "title-row")[2], 560. - 2. * theme().sp_6);
    rt.frame(9.5);
    check_down_arrow(&rt, 2.);
    check_right_arrow(&rt, 2.);

    // app.css `.detail-scroll`: the whole pane moves sideways, the header stays.
    let pane = rect_of(&rt, "detail-scroll");
    let a_x_pre = rect_of(&rt, "a")[0];
    let title_pre = rect_of(&rt, "title-row")[0];
    let head_pre = rect_of(&rt, "head-chip")[0];
    let views_before_hscroll = views.get();
    rt.wheel_xy(pane[0] + 40., pane[1] + 40., -40., 0.);
    rt.frame(9.8);
    assert_eq!(
        views.get(),
        views_before_hscroll,
        "pure horizontal scroll must not rerun view"
    );
    let y = rect_of(&rt, "a")[1];
    rt.wheel_xy(pane[0] + 40., pane[1] + 40., -80., -20.);
    rt.frame(10.);
    assert!(rect_of(&rt, "a")[1] < y);
    let x = rect_of(&rt, "a")[0];
    rt.wheel(200., 250., 20.);
    rt.frame(10.1);
    assert_eq!(rect_of(&rt, "a")[1], y);
    assert_eq!(rect_of(&rt, "a")[0], x);
    assert!(
        rect_of(&rt, "a")[0] < a_x_pre - 10.,
        "horizontal wheel did not scroll the pane"
    );
    assert_eq!(
        rect_of(&rt, "title-row")[0] - title_pre,
        rect_of(&rt, "a")[0] - a_x_pre
    );
    assert_eq!(rect_of(&rt, "head-chip")[0], head_pre);

    check_right_arrow(&rt, 2.);

    // As the old pane: after a press in it, the arrow keys move it 40 at a time.
    rt.pointer_down(pane[0] + 8., pane[1] + 8.);
    rt.pointer_up(pane[0] + 8., pane[1] + 8.);
    rt.frame(10.2);
    let x = rect_of(&rt, "a")[0];
    let right = KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    };
    rt.key(right.clone());
    rt.key_up(right);
    for n in 0..60 {
        rt.frame(10.3 + f64::from(n) / 60.);
    }
    assert!((x - rect_of(&rt, "a")[0] - 40.).abs() < 1., "arrow key");

    let cmd = KeyEvent {
        key: Key::Up,
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    };
    rt.key(cmd.clone());
    rt.key_up(cmd);
    for n in 0..60 {
        rt.frame(11.4 + f64::from(n) / 60.);
    }
    assert_eq!(rt.scroll_offset_f64("detail-scroll").unwrap().1, 0.);
    rt.update(|s, _| s.title_a = "Changed while scrolled sideways".into());
    rt.frame(12.5);
    check_right_arrow(&rt, 2.);

    // Resize back to 2-column mode where `tbox` sits to the right of the graph:
    // `tbox`'s opaque background must paint AFTER (on top of) every open arrow instance.
    rt.set_viewport((900., 500.), 2.);
    rt.frame(13.);
    let tbox = rect_of(&rt, "tbox");
    assert!(tbox[0] > 400., "expected 2-column layout, tbox={tbox:?}");
    let ink = crate::design::Theme::light().ink_3;
    let ink = if rt.srgb_blend() {
        ink.premul_srgb(1.0)
    } else {
        ink.premul(1.0)
    };
    let surface = crate::design::Theme::light().surface;
    let surface = if rt.srgb_blend() {
        surface.premul_srgb(1.0)
    } else {
        surface.premul(1.0)
    };
    let tbox_fill_idx = rt
        .instances()
        .iter()
        .position(|i| {
            i.fill
                .iter()
                .zip(surface)
                .all(|(a, b)| (a - b).abs() < 0.02)
                && (i.rect[0] - tbox[0] * 2.).abs() < 4.
                && (i.rect[2] - tbox[2] * 2.).abs() < 4.
        })
        .expect("tbox fill instance");
    let max_arrow_idx = rt
        .instances()
        .iter()
        .enumerate()
        .filter(|(_, i)| i.fill.iter().zip(ink).all(|(a, b)| (a - b).abs() < 0.02))
        .map(|(idx, _)| idx)
        .max()
        .expect("arrow instances");
    assert!(
        max_arrow_idx < tbox_fill_idx,
        "arrow painted above tbox: max_arrow_idx={max_arrow_idx} tbox_fill_idx={tbox_fill_idx}"
    );
}
