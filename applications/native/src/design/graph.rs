//! app.css `.mp`: the parts of a task as columns of chips, the lines that hang them from their
//! parent and the dashed arrows of what waits for what.
use super::theme;
use rune::{Align, El, LineCap, LineJoin, Path, Shape, Side, StrokeStyle, col, el, row};
use std::collections::BTreeSet;

/// A chip and, when they show, the chips of its parts. A chip is keyed, for the arrows to find.
pub struct Branch {
    /// What it stands for among its neighbours, so parts keep their own as others come and go.
    pub key: String,
    pub chip: El,
    pub kids: Vec<Branch>,
}

/// Which way an arrow leaves and arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Straight down: the same column with nothing between.
    Down,
    /// A curve to a chip in another column.
    Right,
    /// A curve back to a column further left.
    Left,
    /// A curve out to the right, round what stands between.
    Out,
}

pub struct Arrow {
    pub from: String,
    pub to: String,
    pub way: Way,
    /// The wait is still on.
    pub open: bool,
}

/// The arrow's path between two chips, each `[left, top, right, bottom]`, and which way its end
/// points.
pub fn arrow_path(way: Way, from: [f32; 4], to: [f32; 4]) -> (String, [f32; 2]) {
    let [fl, ft, fr, fb] = from;
    let [tl, tt, tr, _] = to;
    let (y, end_y) = (ft + 20., tt + 20.);
    match way {
        Way::Down => {
            let d = format!("M{} {}V{}", fl + 23., fb + 2., tt - 4.);
            (d, [0., if tt - 4. < fb + 2. { -1. } else { 1. }])
        }
        Way::Right => (
            format!(
                "M{} {y}C{} {y} {} {end_y} {} {end_y}",
                fr + 3.,
                fr + 40.,
                tl - 40.,
                tl - 7.
            ),
            [1., 0.],
        ),
        Way::Left => (
            format!(
                "M{} {y}C{} {y} {} {end_y} {} {end_y}",
                fl - 3.,
                fl - 40.,
                tr + 40.,
                tr + 7.
            ),
            [-1., 0.],
        ),
        Way::Out => {
            let out = fr.max(tr) + 22.;
            let d = format!(
                "M{} {y}C{out} {y} {out} {end_y} {} {end_y}",
                fr + 3.,
                tr + 7.
            );
            (d, [-1., 0.])
        }
    }
}

const RING: f32 = 4.; // app.css :focus-visible reaches this far out
const STUB: f32 = 18.; // app.css .st-kid::before
const TOP: f32 = 19.; // app.css .st-kid::before
const BETWEEN: f32 = 14.; // app.css .st-kids
const TO_PARTS: f32 = 36.; // app.css .st-kids

/// `deep` is three columns, which need narrower chips to fit beside the box.
pub fn graph(deep: bool, first: Vec<Branch>, arrows: Vec<Arrow>) -> El {
    let t = theme();
    let widths: [f32; 2] = if deep {
        [196., 216.] // app.css .mp--deep
    } else {
        [240., 320.] // app.css .st-kids--first, .st-kids
    };
    // What the arrows are measured from: two points at the corners of each chip they touch,
    // and one at the corner of the graph, because the points move as it scrolls.
    let ends: BTreeSet<&str> = arrows
        .iter()
        .flat_map(|a| [a.from.as_str(), a.to.as_str()])
        .collect();
    let corner = |target: &str, key: String, side, align| {
        el().key(key)
            .size(0., 0.)
            .a11y_hidden()
            .anchored(target.to_owned(), side, align, 0.)
            .anchored_flip(false)
            .anchored_flip_align(false)
            .anchored_shift(false)
            .anchored_margin(0.)
    };
    let origin =
        (!arrows.is_empty()).then(|| corner("mp", "mp|origin".into(), Side::Top, Align::Start));
    let corners: Vec<El> = origin
        .into_iter()
        .chain(ends.into_iter().flat_map(|chip| {
            [
                corner(chip, format!("{chip}|from"), Side::Top, Align::Start),
                corner(chip, format!("{chip}|to"), Side::Bottom, Align::End),
            ]
        }))
        .collect();
    let lines = arrows.into_iter().map(|a| {
        let keys = [
            "mp|origin".to_owned(),
            format!("{}|from", a.from),
            format!("{}|to", a.from),
            format!("{}|from", a.to),
            format!("{}|to", a.to),
        ];
        let color = if a.open { t.ink_3 } else { t.line_strong };
        let way = a.way;
        el().key(format!("wait:{}>{}", a.from, a.to))
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .a11y_hidden()
            .shape_between(keys, move |found, shape| match found {
                Some([o, a, b, c, d]) => {
                    let from = [a[0] - o[0], a[1] - o[1], b[0] - o[0], b[1] - o[1]];
                    let to = [c[0] - o[0], c[1] - o[1], d[0] - o[0], d[1] - o[1]];
                    draw(shape, arrow_path(way, from, to), color)
                }
                None => shape,
            })
    });
    let mp = col()
        .key("mp")
        .w_full()
        .padding(RING) // app.css :focus-visible
        // app.css .mp, and the room its scrolling part leaves after it.
        .pr(t.sp_6 * 2. + RING) // app.css :focus-visible
        .children(lines)
        .child(
            col()
                .key("parts")
                .items_start()
                .gap(BETWEEN) // app.css .st-kids
                .children(first.into_iter().map(|b| branch(b, widths, 0))),
        )
        .children(corners);
    // A graph wider than its column moves sideways, as the old page's scrolling part does, and is
    // cut off where that part ends. The room around it, taken back outside, keeps a chip's focus
    // ring whole.
    col()
        .key("mp-scroll")
        .scroll_x()
        .ml(-RING) // app.css :focus-visible
        .mr(-RING - t.sp_6) // app.css :focus-visible
        .my(-RING) // app.css :focus-visible
        .child(mp)
}

/// app.css `.wait` and its head, `marker#wait-end`.
fn draw(shape: Shape, (d, [dx, dy]): (String, [f32; 2]), color: rune::Color) -> Shape {
    let round = StrokeStyle::new()
        .with_cap(LineCap::Round)
        .with_join(LineJoin::Round);
    let dashed = round.clone().with_dash_array([2., 5.]);
    let path = Path::from_svg(&d);
    let Some(&[x, y]) = path.subpaths.last().and_then(|s| s.points.last()) else {
        return shape;
    };
    // The marker is 7 strokes wide, its drawing 8 units: the head is M1 1 L6 4 L1 7.
    let unit = 7. * 1.5 / 8.;
    let back = |side: f32| {
        let (along, across) = (-5. * unit, side * 3. * unit);
        [x + dx * along - dy * across, y + dy * along + dx * across]
    };
    shape
        .stroke_path_styled(&path, 1.5, &dashed, color)
        .stroke_styled(
            vec![back(-1.), [x, y], back(1.)],
            false,
            1.4 * unit,
            round,
            color,
        )
}

/// A chip, level with the first of its parts, which stand to its right.
fn branch(b: Branch, widths: [f32; 2], column: usize) -> El {
    let t = theme();
    let width = widths[column.min(1)];
    let mut out = row()
        // Never the chip's own key, which the arrows look for.
        .key(format!("of-{}", b.key))
        .items_start()
        .child(col().key("chip").w(width).child(b.chip));
    if !b.kids.is_empty() {
        let line = |x, y, w, h| {
            el().absolute(x, y)
                .size(w, h)
                .fill(t.line_strong)
                .a11y_hidden()
        };
        let count = b.kids.len();
        let kids = b.kids.into_iter().enumerate().map(|(n, kid)| {
            let across = line(-STUB, TOP, STUB, t.line_w);
            let upright = (count > 1).then(|| {
                let top = if n == 0 { TOP } else { -BETWEEN };
                let last = n + 1 == count;
                let upright = el()
                    .pin(Some(-STUB), Some(top), None, (!last).then_some(0.))
                    .w(t.line_w)
                    .fill(t.line_strong)
                    .a11y_hidden();
                if last {
                    upright.h(TOP + BETWEEN) // app.css .st-kid:last-child::after
                } else {
                    upright
                }
            });
            el().key(format!("under-{}", kid.key))
                .child(across)
                .children(upright)
                .child(branch(kid, widths, column + 1))
        });
        out = out.child(
            col()
                .key("kids")
                .items_start()
                .gap(BETWEEN) // app.css .st-kids
                .ml(TO_PARTS) // app.css .st-kids
                .child(line(-TO_PARTS, TOP, STUB, t.line_w).key("from-parent"))
                .children(kids),
        );
    }
    out
}

#[cfg(test)]
#[path = "graph_tests.rs"]
mod tests;
