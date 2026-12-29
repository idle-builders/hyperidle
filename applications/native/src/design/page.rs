//! What a page is made of (app.css `.detail`, `.tk-page`, `.tbox`, `.who`, `.pair`): the frame
//! with its fixed header, the titles and breadcrumbs, the two columns with the info box, and the
//! rows. A button here is returned without its `.on_press`, but for [`att`]'s two.

use super::controls::{Css, pressable, underline_words};
use super::{Theme, icons, theme};
use rune::{
    Align, Current, Cursor, Cx, DragAutoScroll, El, GridTrack, ScrollSpec, Span, SpanStyle,
    TextDecoration, Tx, col, el, rich, row, text,
};
use std::{cell::Cell, rc::Rc};

/// The key of the part of a page that scrolls. Its width is what the old container query read.
pub const SCROLL: &str = "detail-scroll";
/// The key of a document's page inside it.
pub const DOC: &str = "doc-page";
/// app.css `@container (max-width: 760px)`: one column.
const STACK_AT: f32 = 760.;
/// app.css `@container (max-width: 480px)`: the workflow rows collapse.
pub const NARROW_AT: f32 = 480.;
/// app.css `.tk-main > *`.
pub const MEASURE: f32 = 720.;
/// app.css `.wf-page`.
const WF_WIDTH: f32 = 760.;

/// Whether the part of the page that scrolls is `limit` wide or narrower inside its padding,
/// as a container query: the window's width does not matter, an app open beside the page narrows
/// the pane. [`page`] needs no measuring; the workflow rows ask with [`NARROW_AT`].
pub fn pane_at_most<S>(cx: &Cx<S>, limit: f32) -> bool {
    let pad = 2. * theme().sp_6; // app.css .detail-scroll
    cx.layout_size(SCROLL)
        .is_some_and(|[width, _]| width - pad <= limit)
}

/// app.css `.detail`: the header stays, the rest scrolls under it.
pub fn detail(head: Option<El>, body: impl IntoIterator<Item = El>) -> El {
    framed(head, body, None, |scroll| scroll)
}

/// The page follows the same caret as the comment textarea. Give the last line's leading
/// room beyond the window edge, keeping the same amount of content to scroll through.
pub fn document_detail(page: El) -> El {
    use super::controls::CARET_LEADING;
    framed(None, [page], None, |scroll| {
        scroll.mb(-CARET_LEADING).pb(theme().sp_6 + CARET_LEADING)
    })
}

/// [`detail`] that keeps `height` at what the part that scrolls stands at, and moves sideways
/// too when something in it reaches `reach` from its left edge, past its room, as the old
/// `.detail-scroll` does.
pub fn detail_watching<S>(
    cx: &Cx<S>,
    head: Option<El>,
    body: impl IntoIterator<Item = El>,
    reach: f32,
    height: Rc<Cell<f32>>,
) -> El {
    // @lore: `scroll_xy` lays its content out unwrapped unless the content has a width of its own.
    // Rune settles layout reads in the same commit, before painting.
    let room = cx
        .layout_size(SCROLL)
        .filter(|_| reach > 0.)
        .map(|[width, _]| (width - 2. * theme().sp_6, reach)); // app.css .detail-scroll
    framed(head, body, room, |scroll| {
        scroll.on_layout_any(move |[_, _, _, h], tx: &mut Tx| {
            height.set(h);
            tx.live_only();
        })
    })
}

fn framed(
    head: Option<El>,
    body: impl IntoIterator<Item = El>,
    room: Option<(f32, f32)>,
    watch: impl FnOnce(El) -> El,
) -> El {
    let t = theme();
    let scroll = scrolls_by_keys(SCROLL)
        .w_full()
        .grow(1.)
        .min_h(0.)
        .padding(t.sp_6)
        .gap(t.sp_5)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // A drag held past an edge scrolls on, as a text selection does on a web page.
        .scroll_drag_auto_scroll(DragAutoScroll::default().on_pointer_drag(true));
    let scroll = match room {
        Some((width, reach)) => scroll
            .scroll_xy()
            // Rune locks a gesture to one axis. The browser applies both deltas.
            .on_wheel_any(|wheel, tx| {
                if wheel.dx == 0. || wheel.dy == 0. {
                    return false;
                }
                tx.scroll_by_f64(
                    SCROLL,
                    Some(-f64::from(wheel.dx)),
                    Some(-f64::from(wheel.dy)),
                );
                tx.live_only();
                true
            })
            .child(
                col()
                    .key("detail-content")
                    .w(width)
                    .gap(t.sp_5)
                    .children(body),
            )
            // @lore: Rune scrolls as far as the viewport's own children reach, not theirs.
            .child(
                el().key("detail-reach")
                    .absolute(0., 0.)
                    .size(reach, 0.)
                    .a11y_hidden(),
            ),
        None => scroll.children(body),
    };
    col()
        .key("detail")
        .w_full()
        .h_full()
        .min_h(0.)
        .children(head)
        .child(watch(scroll))
}

/// As on a web page, a press on what takes none leaves the arrow keys with what scrolls.
pub fn scrolls_by_keys(key: impl Into<String>) -> El {
    let key = key.into();
    col()
        .key(key.clone())
        .focusable(true)
        .tab_index(-1)
        .no_focus_ring()
        .on_key_any(move |event, tx| {
            let mods = event.mods;
            if mods.ctrl || mods.alt || mods.shift || tx.text_focused() {
                return false;
            }
            if !mods.cmd {
                // Rune handles arrows on the viewport itself. A focused button passes them up.
                if tx.focused() == Some(&key) {
                    return false;
                }
                let (dx, dy) = match event.key {
                    rune::Key::Up => (None, Some(-40.)),
                    rune::Key::Down => (None, Some(40.)),
                    rune::Key::Left => (Some(-40.), None),
                    rune::Key::Right => (Some(40.), None),
                    _ => return false,
                };
                tx.scroll_by_f64(&key, dx, dy);
                tx.live_only();
                return true;
            }
            if tx.focused() != Some(&key) {
                return false;
            }
            match event.key {
                rune::Key::Up => tx.scroll_to_y(&key, 0.),
                rune::Key::Down => tx.scroll_to_bottom(&key),
                _ => return false,
            }
            true
        })
}

/// app.css `.detail-head`: a kind's chip, a title and what goes beside it.
pub fn detail_head(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .key("detail-head")
        .w_full()
        .items_center()
        .gap(t.sp_3)
        .px(t.sp_6)
        .py(t.sp_4)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .children(parts)
        // The last item's edge, including what spills past the frame.
        .child(el().key("head-end").w(0.).ml(-t.sp_3))
}

/// app.css `.detail-head h2`.
pub fn head_title(words: &str) -> El {
    let t = theme();
    text(words.to_owned())
        .font(t.t_title)
        .color(t.ink)
        .role("heading")
        .level(2)
        .truncate()
        .shrink()
        .select_text()
}

/// app.css `.detail-head > .meta`: what is left of the line.
pub fn head_meta(words: &str) -> El {
    let t = theme();
    text(words.to_owned())
        .font(t.t_meta)
        .color(t.ink_3)
        .truncate()
        .grow(1.)
        .shrink()
        .flex_basis(0.)
        .select_text()
}

/// app.css `.doc-state`.
pub fn doc_state(words: &str) -> El {
    let t = theme();
    text(words.to_owned())
        .font(t.t_meta)
        .color(t.ink_3)
        .select_text()
}

/// app.css `.doc-mode`: that the page is being written.
pub fn doc_mode(words: &str) -> El {
    let t = theme();
    el().self_center()
        .px(t.sp_2)
        .py(3.) // app.css .doc-mode
        .radius(t.r_sm)
        .fill(t.sunk)
        .child(text(words.to_owned()).font(t.t_label).color(t.ink_2))
}

/// app.css `.page-title`.
pub fn page_title(words: &str) -> El {
    let t = theme();
    heading_text(words, title_style(), t)
        .level(1)
        .mb(t.sp_3)
        .max_w(MEASURE)
}

/// app.css `.page-title.who-title`: an avatar, then the name.
pub fn who_title(mark: El, name: &str) -> El {
    let t = theme();
    row()
        .items_center()
        .gap(t.sp_3)
        .mb(t.sp_3)
        .max_w(MEASURE)
        .child(mark)
        .child(
            heading_text(name, title_style(), t)
                .level(1)
                .min_w(0.)
                .shrink(),
        )
}

pub fn title_style() -> rune::TextStyle {
    let mut font = theme().t_title;
    font.size = 32.; // app.css .page-title
    font.weight = 700.; // app.css .page-title
    font.line_height = 38.4; // app.css .page-title
    font
}

fn heading_text(words: &str, font: rune::TextStyle, t: Theme) -> El {
    text(words.to_owned())
        .font(font)
        .color(t.ink)
        .role("heading")
        .wrap()
        .select_text()
}

/// app.css `.stand`: where it stands, under the title, after the mark of what it needs.
pub fn stand(mark: Option<El>, words: &str) -> El {
    let t = theme();
    let mut font = t.t_lead;
    font.weight = 500.; // app.css .stand
    row()
        .items_center()
        .gap(t.sp_3)
        .max_w(MEASURE)
        .children(mark)
        .child(
            text(words.to_owned())
                .font(font)
                .color(t.ink)
                .wrap()
                .min_w(0.)
                .shrink()
                .select_text(),
        )
}

/// app.css `.wf-made`: what made a task, ending in a [`wf_link`].
pub fn wf_made(lead: &str, link: El) -> El {
    let t = theme();
    let space = rune::text::measure(" ", &[], t.t_lead, None).0;
    row()
        .flex_wrap()
        .items_baseline()
        .gaps(0., space)
        .max_w(MEASURE)
        .child(words(lead.trim_end(), t.t_lead, t.ink_2))
        .child(link)
}

/// app.css `.wf-link`.
pub fn wf_link(key: impl Into<String>, name: &str) -> El {
    let t = theme();
    let mut font = t.t_lead;
    font.weight = 550.; // app.css .wf-link
    hover_underline(key, name, font, t.ink)
}

/// A name that is underlined under the pointer.
fn hover_underline(
    key: impl Into<String>,
    name: &str,
    font: rune::TextStyle,
    ink: rune::Color,
) -> El {
    let t = theme();
    let instant = rune::Anim::INSTANT;
    let underline = TextDecoration::underline(0..name.len()).offset(3.); // app.css .wf-link:hover
    pressable(key, name)
        .justify_start()
        .max_w_full()
        .min_w(0.)
        .radius(t.r_sm)
        .hover_group_pointer()
        .child(
            words(name, font, ink)
                .group_opacity(1., 0.)
                .group_motion(instant, instant),
        )
        .child(
            words(name, font, ink)
                .text_decoration(underline)
                .a11y_hidden()
                .absolute(0., 0.)
                .w_full()
                .group_opacity(0., 1.)
                .group_motion(instant, instant),
        )
}

/// app.css `.wf-page`: a workflow's column.
pub fn wf_page(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key("wf-page")
        .role("article")
        .w_full()
        .max_w(WF_WIDTH)
        .self_center()
        .pt(t.sp_5)
        .pb(t.sp_9)
        .gap(t.sp_3)
        .children(parts)
}

/// The team's name in `.wf-crumb`, which leads there.
pub fn wf_crumb(key: impl Into<String>, name: &str) -> El {
    let t = theme();
    hover_underline(key, name, t.t_meta, t.ink_3)
}

/// app.css `.wf-crumb`: a [`wf_crumb`] and what follows it.
pub fn wf_crumb_line(crumb: El, after: &str) -> El {
    let t = theme();
    let space = rune::text::measure(" ", &[], t.t_meta, None).0;
    row()
        .flex_wrap()
        .items_baseline()
        .gaps(0., space)
        .child(crumb)
        .child(words(after, t.t_meta, t.ink_3))
}

/// app.css `.wf-h` and `.wf-list h3`: the small capitals over the rows.
pub fn wf_h(said: &str) -> El {
    let t = theme();
    let mut font = t.t_label;
    font.tracking = font.size * 0.04; // app.css .wf-h
    text(said.to_uppercase())
        .font(font)
        .color(t.ink_3)
        .role("heading")
        .level(3)
        .mt(t.sp_5)
}

/// app.css `.wf-steps` and `.wf-rows`: the line over the first row.
pub fn wf_rows(rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .w_full()
        .border_sides([t.line_w, 0., 0., 0.], t.line)
        .border_layout()
        .children(rows)
}

/// The frame of `.wf-step` and `.wf-row`: a pressable row with the line under it.
fn wf_line(key: impl Into<String>, said: &str, parts: El) -> El {
    let t = theme();
    pressable(key, said)
        .w_full()
        .px(t.sp_1)
        .py(t.sp_4)
        .border_sides([0., 0., t.line_w, 0.], t.line)
        .border_layout()
        .hover_fill(t.sunk)
        .child(parts.grow(1.).shrink().min_w(0.))
}

/// app.css `.wf-end`: the quiet words at the end of a row.
fn wf_end(said: El, narrow: bool) -> El {
    if narrow {
        said.w_full()
    } else {
        said.align(Align::End).max_w_frac(0.38) // app.css .wf-step
    }
}

/// app.css `.wf-row`: a workflow on its team's page.
pub fn wf_row(key: impl Into<String>, name: &str, steps: &str, end: &str) -> El {
    let t = theme();
    let said = [name, steps, end].join(" ");
    let parts = row()
        .items_baseline()
        .gap(t.sp_3)
        .child(
            text(name.to_owned())
                .font(t.t_strong)
                .color(t.ink)
                .wrap_anywhere()
                .w(190.) // app.css .wf-row
                .max_w_frac(0.38), // app.css .wf-row
        )
        .child(
            text(steps.to_owned())
                .font(t.t_body)
                .color(t.ink_2)
                .truncate()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .flex_basis(0.),
        )
        .child(wf_end(words(end, t.t_meta, t.ink_3).wrap_anywhere(), false));
    wf_line(key, &said, parts)
}

/// What a step's row says.
pub struct WfStep<'a> {
    pub on: &'a str,
    pub n: &'a str,
    pub who: &'a str,
    pub what: &'a str,
    /// Where it loops back to; often nothing.
    pub end: &'a str,
    /// Run from this page.
    pub started: bool,
}

/// app.css `.wf-step`: when a step starts, over its number, who, prompt and loop words. `narrow`
/// puts the prompt and the loop words under who.
pub fn wf_step(key: impl Into<String>, step: WfStep<'_>, narrow: bool) -> El {
    let t = theme();
    let looped = !step.end.is_empty();
    let end = match (looped, step.started) {
        (true, true) => format!("↺{} · Started", step.end),
        (true, false) => format!("↺{}", step.end),
        (false, true) => "Started".to_owned(),
        (false, false) => String::new(),
    };
    let said = [step.on, step.n, step.who, step.what, &end]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let number = if narrow { 24. } else { 28. }; // app.css .wf-step
    let n = words(step.n, t.t_data, t.ink_3).w(number);
    let who = words(step.who, t.t_strong, t.ink).wrap_anywhere();
    let what = words(step.what, t.t_body, t.ink).wrap_anywhere();
    let back = (!end.is_empty()).then(|| {
        let said = rich(end.clone(), vec![]);
        let said = if looped {
            said.span_style(SpanStyle::new(0, "↺".len()).letter_spacing(6.)) // app.css .wf-loop
        } else {
            said
        };
        wf_end(said.font(t.t_meta).color(t.ink_3).wrap_anywhere(), narrow)
    });
    let body = if narrow {
        let under = col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(t.sp_3)
            .child(who)
            .child(what)
            .children(back);
        row().items_baseline().gap(t.sp_3).child(n).child(under)
    } else {
        let end = back.unwrap_or_else(el);
        row()
            .items_baseline()
            .gap(t.sp_3)
            .child(n)
            .child(who.w(112.).max_w_frac(0.23)) // app.css .wf-step
            .child(what.grow(1.).shrink().min_w(0.).flex_basis(0.))
            .child(end)
    };
    let parts = col()
        .gap(t.sp_3)
        .child(
            words(step.on, t.t_meta, t.ink_3)
                .wrap_anywhere()
                .ml(number + t.sp_3),
        )
        .child(body);
    wf_line(key, &said, parts)
}

/// app.css `.wf-name` in the page's title: the name, which opens its field.
pub fn wf_name<S: 'static>(
    key: impl Into<String>,
    name: &str,
    off: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let button = pressable(key, name)
        .justify_start()
        .max_w_full()
        .min_w(0.)
        .radius(t.r_sm)
        .disabled(off)
        .on_press(press)
        .child(
            text(name.to_owned())
                .font(title_style())
                .color(t.ink)
                .wrap_anywhere()
                .min_w(0.)
                .shrink(),
        );
    row()
        .role("heading")
        .level(1)
        .label(name.to_owned())
        .mb(t.sp_3)
        .child(button)
}

/// app.css `.wf-form--name`: the field and its buttons on a card.
pub fn wf_name_form(input: El, buttons: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let card = col()
        .key("wf-name-form")
        .w_full()
        .gap(t.sp_3)
        .padding(t.sp_4)
        .radius(t.r)
        .fill(t.surface)
        .child(input)
        .child(
            row()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(t.sp_3)
                .children(buttons),
        );
    t.sh_1
        .iter()
        .fold(card, |card, &shadow| card.box_shadow(shadow))
}

/// app.css `.wf-add`: an underlined action under the rows.
pub fn wf_add(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    underline_words(key, label, t.t_label, t.ink_2, t.diff_out_ink)
}

/// app.css `.wf-problem`.
pub fn wf_problem(said: &str) -> El {
    let t = theme();
    words(said, t.t_meta, t.diff_out_ink)
}

/// app.css `.tk-main h3`: a section's name and a few words about it.
pub fn section_head(title: &str, tally: &str) -> El {
    let t = theme();
    // Both are words of the old h3.
    let said = format!("{title} {tally}").trim_end().to_owned();
    let tally = (!tally.is_empty()).then(|| {
        let words = text(tally.to_owned()).font(t.t_meta).color(t.ink_3);
        super::marks::flex_words(words, tally, t.t_meta)
    });
    heading_row(title, said, tally)
}

/// A [`section_head`] with something to press beside the name.
pub fn section_head_with(title: &str, said: &str, beside: El) -> El {
    heading_row(title, said.to_owned(), Some(beside))
}

/// `said` is the heading's name: the old h3 holds what stands beside the title too.
fn heading_row(title: &str, said: String, beside: Option<El>) -> El {
    let t = theme();
    let mut font = t.t_title;
    font.size = 17.; // app.css .tk-main h3
    font.line_height = 22.95; // app.css .tk-main h3
    row()
        .items_baseline()
        .gap(t.sp_3)
        .mt(t.sp_5)
        .max_w(MEASURE)
        .role("heading")
        .level(3)
        .label(said)
        .child(super::marks::flex_words(
            text(title.to_owned()).font(font).color(t.ink),
            title,
            font,
        ))
        .children(beside)
}

/// app.css `.tk-none`: what is said where a section has nothing.
pub fn section_none(said: &str) -> El {
    let t = theme();
    words(said, t.t_body, t.ink_3).max_w(MEASURE)
}

/// app.css `.task-list`, its discs as Chrome draws them.
pub fn task_list(lines: &[&str]) -> El {
    let t = theme();
    col()
        .role("list")
        .gap(t.sp_1)
        .max_w(MEASURE)
        .children(lines.iter().map(|line| {
            let disc = el()
                .absolute(t.sp_5 - 15., t.t_lead.line_height / 2. - 2.5) // as Chrome draws its disc
                .size(5., 5.)
                .radius(t.r_sm) // more than half its size, so a disc
                .fill(t.ink)
                .a11y_hidden();
            el().role("listitem")
                .pl(t.sp_5) // app.css .task-list
                .child(disc)
                .child(words(line, t.t_lead, t.ink).w_full())
        }))
}

/// app.css `.tk-part-title`.
pub fn part_title(said: &str) -> El {
    let t = theme();
    let mut font = t.t_title;
    font.size = 24.; // app.css .tk-part-title
    font.weight = 600.; // app.css .tk-part-title
    font.line_height = 30.; // app.css .tk-part-title
    heading_text(said, font, t).level(2).max_w(MEASURE)
}

/// app.css `.tk-part`: what shows of the picked task; a part of it, `below`, under its own line.
pub fn part(key: &str, below: bool, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let part = col()
        .key(format!("tk-part-{key}"))
        .w_full()
        .min_w(0.)
        .gap(t.sp_3)
        .children(parts);
    if below {
        part.mt(t.sp_5)
            .pt(t.sp_4)
            .border_sides([t.line_w, 0., 0., 0.], t.line)
            .border_layout()
    } else {
        part
    }
}

/// app.css `.crumbs`: the way back ([`crumb`]s), then where you are.
pub fn crumbs(label: &str, back: impl IntoIterator<Item = El>, here: &str) -> El {
    let t = theme();
    let mut font = t.t_meta;
    font.weight = 600.; // app.css .crumbs span
    row()
        .key("crumbs")
        .role("navigation")
        .label(label.to_owned())
        .flex_wrap()
        .items_baseline()
        .gaps(t.sp_1, t.sp_2)
        .max_w(MEASURE)
        .children(back)
        .child(
            text(here.to_owned())
                .font(font)
                .color(t.ink)
                .wrap()
                .current(Current::True),
        )
}

pub fn crumb(key: impl Into<String>, name: &str) -> El {
    let t = theme();
    // The mark is part of the words, to follow the last line of a name that wraps, with its
    // leading space widened to the exact `--sp-2` gap of `.crumbs button::after`.
    let said = format!("{name}\u{a0}›");
    let mark_at = said.len() - '›'.len_utf8();
    let space_w = rune::text::measure("\u{a0}", &[], t.t_meta, None).0;
    let mark = Span::new(mark_at, said.len()).color(t.ink_3);
    let gap = SpanStyle::new(name.len(), mark_at).letter_spacing(t.sp_2 - space_w);
    let underline = TextDecoration::underline(0..name.len()).offset(3.); // app.css .crumbs button
    pressable(key, &format!("{name} ›"))
        .radius(t.r_sm)
        .max_w_full()
        .min_w(0.)
        .hover_group_pointer()
        .child(
            rich(said, vec![mark])
                .font(t.t_meta)
                .color(t.ink_2)
                .wrap()
                .align(Align::Center) // a browser's button centres its words
                .min_w(0.)
                .shrink()
                .span_style(gap)
                .text_decoration(underline)
                .a11y_exclude(name.len()..mark_at + '›'.len_utf8())
                .group_color(t.ink)
                .group_motion(rune::Anim::INSTANT, rune::Anim::INSTANT),
        )
}

/// app.css `.tk-main`: what is in it is no wider than reads well. Append a graph or a part,
/// which may be, with `.child`.
pub fn column(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key("tk-main")
        .w_full()
        .min_w(0.)
        .gap(t.sp_3)
        .children(parts)
}

/// app.css `.tk-page`: the column and the info box beside it, which stays in view as the column
/// scrolls; under it when the page is [`STACK_AT`] wide or narrower.
pub fn page(main: El, side: El) -> El {
    let t = theme();
    let side_width = 272.; // app.css .tk-page
    // The line breaks exactly when the old container query turned to one column. Beside the
    // column the box's share of the free space is nothing; alone on its line it takes it all.
    let fits = STACK_AT + 0.01 - side_width - t.sp_6;
    row()
        .key("tk-page")
        .role("article")
        .flex_wrap()
        .items_start()
        .w_full()
        .max_w(1120.) // app.css .tk-page
        .self_center()
        .gap(t.sp_6)
        .pt(t.sp_5)
        .pb(t.sp_9)
        .child(main.grow(1e6).shrink().min_w(0.).flex_basis(fits))
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .flex_basis(side_width)
                // As `top: 0`, which counts from inside the scrolling part's padding.
                .sticky_top(t.sp_6)
                .child(side),
        )
}

/// app.css `.page`: a document's column, with room at its right for the comments.
pub fn doc_page(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    // CSS auto margins stop at zero. Center the unpadded width so a window
    // narrower than the page padding still starts the text at the same left edge.
    let page = col()
        .w_full()
        .pt(t.sp_5)
        .pr(272. + t.sp_6) // app.css .page
        .pb(t.sp_9)
        .pl(t.sp_7)
        .gap(t.sp_2)
        .children(parts);
    col()
        .key(DOC)
        .w_full()
        .max_w(1040.)
        .self_center()
        .child(page)
}

/// The page's text with the margin's cards standing in the flow beside it: the page is as tall
/// as they are in the same frame, so a box that grows can be scrolled to at once. They start at
/// the page's top and may reach into what is under the page.
pub fn doc_beside(
    parts: impl IntoIterator<Item = El>,
    grips: Vec<El>,
    cards: El,
    (over, under_card): (Vec<El>, bool),
    after: Option<El>,
) -> El {
    let t = theme();
    let main = col()
        .key("document-text-column")
        .gap(t.sp_2)
        .children(parts);
    let cards = el()
        .self_start()
        .mt(-t.sp_5)
        .mb(-(t.sp_9 + t.sp_6))
        .child(cards);
    // Places on the page, as the page's own children have them.
    let page = |children: Vec<El>| {
        el().pin(
            Some(-t.sp_7),
            Some(-t.sp_5),
            Some(-(272. + t.sp_6)), // app.css .page
            None,
        )
        .children(children)
        .grid_place(0, 1, 0, 1)
    };
    // Tab walks the grips after the text and the cards before what stands under it.
    // Cards longer than the text only make the second row taller.
    el().key("document-beside")
        .w_full()
        // Even without room for text, the caret needs a position for its menu and
        // the line below needs a nonempty box for Tab to reach it.
        .grid_columns(&[GridTrack::new(1., 1.), GridTrack::fixed(0.)])
        .grid_rows(&[GridTrack::auto(), GridTrack::fr(1.)])
        .child(main.grid_place(0, 1, 0, 1))
        .child(page(grips).paint_order(1))
        .child(cards.grid_place(1, 1, 0, 2))
        .child(page(over).paint_order(if under_card { -1 } else { 0 }))
        .children(after.map(|line| line.mt(t.sp_2).self_start().grid_place(0, 1, 1, 1)))
}

/// app.css `.tbox`: the info box. `label` says aloud what it is about.
pub fn tbox(label: &str, parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    let frame = col()
        .key("tbox")
        .role("complementary")
        .label(label.to_owned())
        .w_full()
        .gap(t.sp_2)
        .padding(t.sp_4)
        .radius(t.r)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .children(parts);
    t.sh_1
        .iter()
        .fold(frame, |frame, &shadow| frame.box_shadow(shadow))
}

fn words(words: &str, font: rune::TextStyle, color: rune::Color) -> El {
    text(words.to_owned()).font(font).color(color).wrap()
}

/// app.css `.tbox-head`.
pub fn tbox_head(name: &str, state: &str) -> El {
    let t = theme();
    let mut strong = t.t_strong;
    strong.weight = 600.; // app.css .tbox-name
    col()
        .gap(2.) // app.css .tbox-head
        .child(words(name, strong, t.ink))
        .child(words(state, t.t_meta, t.ink_3))
}

/// app.css `.tbox-acts`: buttons of [`controls::Size::Small`].
pub fn tbox_acts(buttons: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row().flex_wrap().gap(t.sp_2).mt(t.sp_1).children(buttons)
}

/// app.css `.tbox-facts`: its children are [`fact`]s.
pub fn tbox_facts(facts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .role("list")
        .gap(3.) // app.css .tbox-facts
        .mt(t.sp_1)
        .children(facts)
}

pub fn fact(said: &str) -> El {
    let t = theme();
    words(said, t.t_meta, t.ink_2)
        .role("listitem")
        .select_text()
}

/// app.css `.tbox-wrap`: a path or an address, which has no spaces to break at.
pub fn fact_path(said: &str) -> El {
    fact(said).wrap_anywhere()
}

/// A fact that ends in a [`tbox_link`].
pub fn fact_with(lead: &str, link: El) -> El {
    let t = theme();
    let space = rune::text::measure(" ", &[], t.t_meta, None).0;
    row()
        .role("listitem")
        .flex_wrap()
        .items_baseline()
        .gaps(0., space)
        .child(words(lead, t.t_meta, t.ink_2))
        .child(link)
}

/// app.css `.tbox-link`.
pub fn tbox_link(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    let underline = TextDecoration::underline(0..label.len()).offset(2.); // app.css .tbox-link
    pressable(key, label)
        .justify_start()
        .max_w_full()
        .min_w(0.)
        .radius(t.r_sm)
        .child(
            words(label, t.t_meta, t.ink_2)
                .min_w(0.)
                .shrink()
                .text_decoration(underline),
        )
}

/// app.css `.att-ic`: a document's or an app's icon, at the start of its [`att`].
pub fn att_icon(kind: icons::Thing) -> El {
    icons::thing(kind)
        .mt(3.) // app.css .att-ic
        .mx(4.) // app.css .att-ic
}

/// app.css `.att`: something attached, with its kind as an icon, its name and why it matters.
/// `on` names the part it hangs on and goes there.
pub fn att<S: 'static>(
    key: &str,
    icon: El,
    title: &str,
    why: &str,
    on: Option<(&str, impl Fn(&mut S, &mut Tx) + 'static)>,
    quiet: bool,
    open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = theme();
    let ink = if quiet { t.ink_2 } else { t.ink };
    let mut font = t.t_body;
    font.line_height = font.size * 1.35; // app.css .att-title
    let title = hover_underlined(title, font, ink, t.line_strong, t.ink_3);
    let why = match on {
        None => words(why, t.t_meta, t.ink_3),
        // A button in running text: it moves to the next line whole and wraps inside it. The
        // words before it are one item each, so that they wrap as text does.
        Some((part, go)) => {
            let said = format!("{why} · on");
            let space = rune::text::measure(" ", &[], t.t_meta, None).0;
            let underline = TextDecoration::underline(0..part.len()).offset(2.); // app.css .att-why
            let button = pressable(format!("att-on-{key}"), part)
                .justify_start()
                .max_w_full()
                .min_w(0.)
                .shrink()
                .radius(t.r_sm)
                .child(
                    words(part, t.t_meta, t.ink_2)
                        .min_w(0.)
                        .shrink()
                        .text_decoration(underline),
                )
                .on_press(go);
            row()
                .key(format!("att-why-{key}"))
                .role("group")
                .label(said.clone())
                .flex_wrap()
                .items_baseline()
                .gaps(0., space)
                .children(
                    said.split(' ')
                        .filter(|word| !word.is_empty())
                        .map(|word| words(word, t.t_meta, t.ink_3).max_w_full().a11y_hidden()),
                )
                .child(button)
        }
    };
    row()
        .key(format!("att-{key}"))
        .items_start()
        .gap(t.sp_2)
        .child(
            row()
                .w(22.) // app.css .att
                .child(icon),
        )
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .child(
                    pressable(format!("att-open-{key}"), &title.0)
                        .self_start()
                        .justify_start()
                        .max_w_full()
                        .radius(t.r_sm)
                        .hover_group_pointer()
                        .child(title.1)
                        .on_press(open),
                )
                .child(why.mt(1.)), // app.css .att-why
        )
}

/// Underlined words whose underline alone changes under the pointer: two of the words, one for
/// each. Answers with what they are called.
fn hover_underlined(
    said: &str,
    font: rune::TextStyle,
    ink: rune::Color,
    line: rune::Color,
    hover: rune::Color,
) -> (String, El) {
    let of = |color| {
        words(said, font, ink).text_decoration(
            TextDecoration::underline(0..said.len())
                .offset(3.) // app.css .att-title, .pair--go .pair-what
                .color(color),
        )
    };
    let instant = rune::Anim::INSTANT;
    let both = col()
        .min_w(0.)
        .shrink()
        .child(
            of(line)
                .group_opacity(1., 0.)
                .group_motion(instant, instant),
        )
        .child(
            of(hover)
                .a11y_hidden()
                .absolute(0., 0.)
                .w_full()
                .group_opacity(0., 1.)
                .group_motion(instant, instant),
        );
    (said.to_owned(), both)
}

/// app.css `.tbox-sec`: a part of the box under its own line.
pub fn tbox_sec(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .gap(t.sp_2)
        .mt(t.sp_2)
        .pt(t.sp_3)
        .border_sides([t.line_w, 0., 0., 0.], t.line)
        .border_layout()
        .children(parts)
}

/// app.css `.tbox h4`; `sub` may be empty.
pub fn tbox_title(title: &str, sub: &str) -> El {
    let t = theme();
    let mut font = t.t_label;
    font.weight = 600.; // app.css .tbox h4
    let head = row()
        .items_baseline()
        .gap(t.sp_2)
        .child(words(title, font, t.ink).role("heading").level(4).shrink());
    if sub.is_empty() {
        head
    } else {
        head.child(words(sub, t.t_meta, t.ink_3).shrink())
    }
}

/// app.css `.tbox-none`: what is said where there is nothing to list.
pub fn none(said: &str) -> El {
    let t = theme();
    words(said, t.t_meta, t.ink_3)
}

/// How a run of the box's "Runs" stands, app.css `.tbox-session__*`.
pub enum Run<'a> {
    Notes(&'a str),
    Failure(&'a str),
    /// It ended and left no words.
    Empty(&'a str),
}

/// app.css `.tbox-session`: who ran, what came of it, and when.
pub fn tbox_session(agent: &str, run: Run, when: Option<&str>) -> El {
    let t = theme();
    let said = match run {
        Run::Notes(said) => words(said, t.t_meta, t.ink_2).wrap_anywhere(),
        Run::Failure(said) => words(said, t.t_meta, t.diff_out_ink).wrap_anywhere(),
        Run::Empty(said) => rich(said.to_owned(), vec![Span::new(0, said.len()).italic()])
            .font(t.t_meta)
            .color(t.ink_3)
            .wrap_anywhere(),
    };
    col()
        .gap(t.sp_1)
        .child(words(agent, t.t_label, t.ink_2))
        .child(said)
        .children(when.map(|when| words(when, t.t_meta, t.ink_3)))
}

/// app.css `.who`: someone, what they do and what they are doing. `large` is a person heading
/// their agents, `.crew > .who`.
pub fn who(
    key: impl Into<String>,
    mark: El,
    name: &str,
    what: Option<&str>,
    now: &str,
    large: bool,
    off: bool,
) -> El {
    let t = theme();
    let mut strong = name_style(t);
    if large {
        strong.size = 16.; // app.css .crew > .who .who-name
        strong.line_height = 23.2; // app.css .crew > .who .who-name
    }
    let label = [name, what.unwrap_or(""), now]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let row = pressable(key, &label)
        .justify_start()
        .w_full()
        .gap(t.sp_3)
        .padding(t.sp_2)
        .radius(t.r)
        .child(mark)
        .child(
            col()
                .w(240.) // app.css .who
                .min_w(0.)
                .shrink()
                .child(words(name, strong, t.ink))
                .children(what.map(|what| words(what, t.t_meta, t.ink_3))),
        )
        .child(
            words(now, t.t_meta, t.ink_2)
                .min_w(0.)
                .grow(1.)
                .shrink()
                .flex_basis(0.),
        );
    if off {
        row.disabled(true).cursor(Cursor::Default) // app.css .who:disabled
    } else {
        row.hover_fill(t.sunk)
    }
}

fn name_style(t: Theme) -> rune::TextStyle {
    let mut strong = t.t_strong;
    strong.weight = 600.; // app.css .who-name
    strong
}

/// app.css `.who--plain`: a row that is not a user, a skill or a service.
pub fn who_plain(name: &str, now: &str) -> El {
    let t = theme();
    row()
        .w_full()
        .items_baseline()
        .gap(t.sp_3)
        .px(t.sp_2)
        .py(t.sp_1)
        .child(
            words(name, name_style(t), t.ink)
                .w(352.) // app.css .who--plain
                .min_w(0.)
                .shrink(),
        )
        .child(
            words(now, t.t_meta, t.ink_2)
                .min_w(0.)
                .grow(1.)
                .shrink()
                .flex_basis(0.),
        )
}

/// app.css `.adds`: rows that start where the text does, their hover wider than it.
pub fn adds(rows: impl IntoIterator<Item = El>) -> El {
    col().mx(-theme().sp_2).children(rows)
}

fn pair_what(what: &str, color: rune::Color) -> El {
    let mut font = theme().t_body;
    font.line_height = 20.25; // app.css .pair-what
    words(what, font, color)
}

/// app.css `.pair`: a fact and a few words about it. `there` is false for `.pair--off`.
pub fn pair(what: &str, why: Option<&str>, there: bool) -> El {
    let t = theme();
    let ink = if there { t.ink } else { t.ink_3 };
    col()
        .child(pair_what(what, ink))
        .children(why.map(|why| words(why, t.t_meta, t.ink_3)))
}

/// app.css `.folder-row`: a linked folder's name, and beside it what may be done with it.
pub fn folder_row(name: &str, action: Option<El>) -> El {
    let t = theme();
    row()
        .justify_between()
        .items_baseline()
        .gap(t.sp_2)
        .w_full()
        .child(pair_what(name, t.ink).min_w(0.).shrink())
        .children(action)
}

/// app.css `.pair--go`: a fact that opens a page of its own.
pub fn pair_go(key: impl Into<String>, what: &str, why: Option<&str>) -> El {
    let t = theme();
    let label = match why {
        Some(why) => format!("{what} {why}"),
        None => what.to_owned(),
    };
    let mut font = t.t_body;
    font.line_height = 20.25; // app.css .pair-what
    let (_, words_of_it) = hover_underlined(what, font, t.ink, t.line_strong, t.ink_3);
    pressable(key, &label)
        .justify_start()
        .radius(t.r_sm)
        .hover_group_pointer()
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .child(words_of_it)
                .children(why.map(|why| words(why, t.t_meta, t.ink_3))),
        )
}

/// app.css `.cm-receipt`: what was just done, and its [`receipt_button`] to undo it.
pub fn receipt(said: &str, undo: El) -> El {
    let t = theme();
    let space = rune::text::measure(" ", &[], t.t_meta, None).0;
    row()
        .flex_wrap()
        .items_baseline()
        .gaps(0., space)
        .mt(t.sp_1)
        .child(words(said, t.t_meta, t.ink_3))
        .child(undo)
}

pub fn receipt_button(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    pressable(key, label).justify_start().radius(t.r_sm).child(
        words(label, t.t_meta, t.ink_2).text_decoration(TextDecoration::underline(0..label.len())),
    )
}

/// app.css `.doc-link`: a field's way to a document.
pub fn doc_link(key: impl Into<String>, said: &str) -> El {
    let t = theme();
    let (label, words_of_it) = hover_underlined(said, t.t_body, t.ink, t.line_strong, t.ink_3);
    pressable(key, &label)
        .self_start()
        .justify_start()
        .radius(t.r_sm)
        .hover_group_pointer()
        .child(words_of_it)
}

/// app.css `.blk-empty`: the line under a document's text while it is written.
pub fn append_line() -> El {
    let t = theme();
    let words = "Type / for a block, @ to ask someone";
    pressable("document-line", words)
        .preserve_focus_on_press(true)
        .justify_start()
        .w_full()
        .py(2.) // app.css .blk-empty
        .cursor(Cursor::Pointer)
        .child(text(words).font(t.t_lead).color(t.ink_3).wrap().shrink())
}
