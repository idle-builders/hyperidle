//! What the sidebar is drawn from (Sidebar.tsx, app.css `.nav`, `.spine`, `.nrow`, `.tree-row`,
//! `.note`, `.nav-you`): one function each. A button here is returned without its `.on_press`;
//! where one part holds several buttons, `bind` adds each. The team menu is `surfaces::menu`, the
//! bell's frame `surfaces::notes` and the icon picker `surfaces::icon_pick`.

use super::content::collapse_space;
use super::controls::{self, pressable, tap};
use super::marks::{self, AvatarSize, Face, Need, NeedBox};
use super::{Theme, icons, surfaces, theme};
use crate::sidebar_lists::{Doc, Item, Mark};
use rune::{
    Align, Anim, Color, Current, Cursor, El, Family, ScrollSpec, Shadow, TextStyle, col, el, row,
    text,
};
use std::f32::consts::FRAC_PI_2;

/// app.css `.nav`: the whole column, on the page's sunken colour with a rule to its right.
pub fn nav(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    surfaces::ruled(col(), [0., t.line_w, 0., 0.])
        .key("nav")
        .role("navigation")
        .label("Sidebar")
        .min_h(0.)
        .fill(t.sunk)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .children(parts)
}

/// app.css `.nav-top` with `.nav-find`: find or ask, the bell beside it. In the desktop window it
/// clears the window buttons and moves the window.
pub fn nav_top(desktop: bool, find: El, bell: El) -> El {
    let t = theme();
    let top = col()
        .pt(t.sp_4)
        .pb(t.sp_3)
        .px(t.sp_4)
        .child(row().items_center().gap(t.sp_2).child(find).child(bell));
    if desktop {
        top.pt(36.).window_drag() // app.css [data-shell="desktop"] .nav-top
    } else {
        top
    }
}

/// app.css `.find-btn` with its ⌘K.
pub fn find_btn(key: impl Into<String>) -> El {
    let t = theme();
    pressable(key, "Find or ask… ⌘K")
        .justify_between()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .min_h(34.) // app.css .find-btn
        .px(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .hover_border(t.line_strong)
        .hover_group_pointer()
        .child(
            text("Find or ask…")
                .font(t.t_body)
                .color(t.ink_3)
                .group_color(t.ink_2),
        )
        .child(controls::kbd("⌘K").self_center())
}

/// app.css `.bell`, `open` while its list shows, with `.bell-n` when something is unread.
pub fn bell(key: impl Into<String>, unread: usize, open: bool) -> El {
    let t = theme();
    let button = pressable(key, &format!("Notifications, {unread} new"))
        .expanded(open)
        .size(30., 30.) // app.css .bell
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .child(icons::bell().a11y_hidden());
    let button = if open { button.fill(t.surface) } else { button };
    if unread == 0 {
        return button;
    }
    let mut font = t.t_label;
    font.size = 10.; // app.css .bell-n
    font.weight = 700.; // app.css .bell-n
    font.line_height = 13.5; // app.css .bell-n, the label's 1.35
    button.child(
        row()
            .top_frac(0.)
            .right_frac(0.)
            .mt(t.line_w) // app.css .bell-n
            .min_w(15.) // app.css .bell-n
            .h(15.) // app.css .bell-n
            .items_center()
            .justify_center()
            .px(3.) // app.css .bell-n
            .radius(8.) // app.css .bell-n
            .fill(t.surface)
            .border(t.line_w, t.accent_edge)
            .a11y_hidden()
            .child(text(unread.to_string()).font(font).color(t.accent)),
    )
}

/// app.css `.spines`: the three [`spine`]s.
pub fn spines(rows: impl IntoIterator<Item = El>) -> El {
    col()
        .gap(2.) // app.css .spines
        .px(theme().sp_3)
        .children(rows)
}

/// app.css `.spine`, with how many rows in it are yours.
pub fn spine(key: impl Into<String>, name: &str, count: usize, current: bool) -> El {
    let t = theme();
    let label = if count > 0 {
        format!("{name} {count}")
    } else {
        name.to_owned()
    };
    let spine = pressable(key, &label)
        .justify_between()
        .gap(t.sp_2)
        .min_h(34.) // app.css .spine
        .px(t.sp_3)
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .child(
            text(collapse_space(name))
                .font(t.t_strong)
                .color(if current { t.ink } else { t.ink_2 }),
        );
    let spine = if count > 0 {
        spine.child(flag(t, count))
    } else {
        spine
    };
    if current {
        shadowed(spine.current(Current::True).fill(t.surface), &t.sh_1)
    } else {
        spine
    }
}

/// app.css `.spine-count--flag`.
fn flag(t: Theme, count: usize) -> El {
    let mut font = t.t_meta;
    font.weight = 600.; // app.css .spine-count--flag
    row()
        .px(t.sp_2)
        .radius(t.r_sm)
        .fill(t.need_wash)
        .border(t.line_w, t.need_edge)
        .child(text(count.to_string()).font(font).color(t.need))
}

fn shadowed(part: El, shadows: &[Shadow]) -> El {
    shadows
        .iter()
        .fold(part, |part, &shadow| part.box_shadow(shadow))
}

fn joined(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// app.css `.nav-sep`.
pub fn nav_sep() -> El {
    let t = theme();
    el().role("separator")
        .h(t.line_w)
        .mt(t.sp_3)
        .mx(t.sp_4)
        .fill(t.line)
}

/// app.css `.nav-list`: the chosen list, which scrolls.
pub fn nav_list(rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    col()
        .key("nav-list")
        .grow(1.)
        .shrink()
        .min_h(0.)
        .pb(t.sp_5)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
}

/// app.css `.nav-bar`: [`nav_add`] or [`team_pick`] on the left, [`nav_mode`] on the right.
pub fn nav_bar(parts: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(t.sp_2)
        .px(t.sp_3)
        .pb(t.sp_1)
        .children(parts)
}

/// app.css `.nav-bar--end`: the view switch alone, at the right.
pub fn nav_bar_end(mode: El) -> El {
    nav_bar([mode]).justify_end()
}

/// app.css `.nav-bar .nav-add`; `current` while the new conversation shows.
pub fn nav_add(key: impl Into<String>, current: bool) -> El {
    let t = theme();
    let button = pressable(key, "New conversation")
        .justify_start()
        .gap(t.sp_2)
        .mt(t.sp_3)
        .mx(t.sp_3)
        .mb(t.sp_1)
        .py(t.sp_1)
        .pl(t.sp_1)
        .pr(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .hover_group_pointer();
    let mut plus = t.t_label;
    plus.size = 16.; // app.css .nav-add span
    plus.line_height = 16.; // app.css .nav-add span
    let button = button
        .child(
            text("+")
                .font(plus)
                .color(t.ink_3)
                .align(Align::Center)
                .w(16.) // app.css .nav-add span
                .a11y_hidden(),
        )
        .child(
            text("New conversation")
                .font(t.t_label)
                .color(t.ink_2)
                .group_color(t.ink),
        );
    if current {
        button.current(Current::True)
    } else {
        button
    }
}

/// app.css `.nav-mode`: the view switch; its children are [`nav_mode_btn`]s.
pub fn nav_mode(label: &str, buttons: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    row()
        .role("group")
        .label(label.to_owned())
        .padding(t.line_w)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .children(buttons)
}

/// app.css `.nav-mode-btn`. The old app's pressed fill names a token that does not exist, so a
/// pressed button has none.
pub fn nav_mode_btn(key: impl Into<String>, label: &str, on: bool) -> El {
    let t = theme();
    let mut font = t.t_meta;
    let (ink, hover) = if on {
        font.weight = 500.; // app.css .nav-mode-btn[aria-pressed="true"]
        (t.ink, t.ink)
    } else {
        (t.ink_3, t.ink_2)
    };
    pressable(key, label)
        .checked(on)
        .py(2.) // app.css .nav-mode-btn
        .px(7.) // app.css .nav-mode-btn
        .radius(t.r_sm - 1.) // app.css .nav-mode-btn
        .hover_group_pointer()
        .child(
            text(label.to_owned())
                .font(font)
                .color(ink)
                .group_color(hover),
        )
}

/// app.css `.nav-bar--work .team-pick`: [`team_btn`], [`team_link`] for a chosen team, and the
/// menu (`surfaces::menu("Work of one team", None, rows)`) while open.
pub fn team_pick(button: El, link: Option<El>, menu: Option<El>) -> El {
    row()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .items_center()
        .justify_between()
        .gap(theme().sp_2)
        .child(button)
        .children(link)
        .children(menu)
}

/// app.css `.team-btn`: the team Work is narrowed to.
pub fn team_btn(key: impl Into<String>, name: &str, open: bool) -> El {
    let t = theme();
    let button = pressable(key, name)
        .expanded(open)
        .shrink()
        .min_w(0.)
        .gap(t.sp_1)
        .min_h(28.) // app.css .team-btn
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .child(
            text(collapse_space(name))
                .font(t.t_strong)
                .color(t.ink)
                .align(Align::Center)
                .wrap()
                .shrink(),
        )
        .child(icons::chevron().a11y_hidden());
    if open { button.fill(t.surface) } else { button }
}

/// app.css `.team-link`: to the chosen team's page.
pub fn team_link(key: impl Into<String>, current: bool) -> El {
    let t = theme();
    let link = pressable(key, "The team ›")
        .py(2.) // app.css .team-link
        .px(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .hover_group_pointer()
        .child(
            text("The team ›")
                .font(t.t_meta)
                .color(if current { t.ink } else { t.ink_2 })
                .group_color(t.ink),
        );
    if current {
        link.current(Current::True).fill(t.surface)
    } else {
        link
    }
}

/// app.css `.nav-new`: what waits while you write.
pub fn nav_new(count: usize) -> El {
    let t = theme();
    col()
        .mt(t.sp_3)
        .mx(t.sp_4)
        .py(t.sp_2)
        .px(t.sp_3)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .child(
            text(format!("{count} new since you started · it waits here"))
                .font(t.t_meta)
                .color(t.ink_2)
                .wrap(),
        )
}

/// app.css `.nav-empty`: what an empty list says.
pub fn nav_empty(words: &str) -> El {
    col().padding(theme().sp_4).child(marks::meta(words))
}

/// app.css `.nav-subhead`.
pub fn nav_subhead(words: &str) -> El {
    let t = theme();
    col()
        .pt(t.sp_1)
        .pb(2.) // app.css .nav-subhead
        .px(t.sp_4)
        .child(text(collapse_space(words)).font(t.t_meta).color(t.ink_3))
}

/// app.css `.nav-subsep`.
pub fn nav_subsep() -> El {
    let t = theme();
    el().role("separator")
        .h(t.line_w)
        .my(t.sp_2)
        .mx(t.sp_4)
        .fill(t.line)
}

/// The first line of a row: its title and how long ago, app.css `.nrow-top`.
fn top_line(title: &str, strong: bool, ink: Color, age: &str) -> El {
    let t = theme();
    let mut font = t.t_body;
    if strong {
        font = t.t_strong;
        font.weight = 600.; // app.css .nrow-title--strong
    }
    row()
        .w_full()
        .items_baseline()
        .gap(t.sp_2)
        .child(
            text(collapse_space(title))
                .font(font)
                .color(ink)
                .grow(1.)
                .shrink()
                .flex_basis(0.)
                .min_w(0.)
                .truncate(),
        )
        .child(text(age.to_owned()).font(t.t_meta).color(t.ink_3))
}

/// app.css `.nrow-mark`: the status as a mark, its words on hover.
fn row_mark(mark: Mark, words: &str) -> El {
    let t = theme();
    let glyph =
        |mark: &str, color: Color, font: TextStyle| text(mark.to_owned()).font(font).color(color);
    let art = match mark {
        Mark::Input => marks::need(Need::Input, NeedBox::Row).help(words),
        Mark::Review => marks::need(Need::Review, NeedBox::Row).help(words),
        Mark::Mention => {
            let mut font = t.t_label;
            font.weight = 700.; // app.css .nrow-mark--mention
            glyph("@", t.need, font)
        }
        Mark::Queued => glyph("○", t.ink_3, t.t_label),
        Mark::Run => glyph("◐", t.ink_3, t.t_label),
        Mark::Done => glyph("✓", t.ink_3, t.t_label),
        Mark::Stopped => glyph("■", t.ink_3, t.t_label),
    };
    row()
        .w_full()
        .h(19.2) // app.css .nrow-mark, 1.6em of the label's size
        .items_center()
        .justify_center()
        .help(words)
        .child(art)
}

/// app.css `.nrow`: one row of a list. `muted` is an archived one.
pub fn nrow(key: impl Into<String>, item: &Item, current: bool, muted: bool) -> El {
    let t = theme();
    let strong = item.yours || item.fresh;
    let title_ink = match () {
        _ if muted => t.ink_3,
        _ if strong => t.ink,
        _ => t.ink_2,
    };
    // A mark stands for the state, whose words are then only its own.
    let state = item.mark.is_none().then(|| {
        let mut font = t.t_meta;
        let mut ink = t.ink_3;
        if item.fresh {
            font.weight = 600.; // app.css .nrow-state--fresh
            if !muted {
                ink = t.accent;
            }
        }
        text(collapse_space(&item.state)).font(font).color(ink)
    });
    let who = text(collapse_space(&item.who))
        .font(t.t_meta)
        .color(t.ink_3)
        .shrink()
        .min_w(0.)
        .truncate();
    let empty = item.who.is_empty() && (item.mark.is_some() || item.state.is_empty());
    let sub = row()
        .w_full()
        .items_baseline()
        .gap(t.sp_2)
        .mt(2.) // app.css .nrow-sub
        .clip_rounded(0.)
        .children(state)
        .child(who);
    let sub = if empty { sub.h(0.) } else { sub };
    let label = joined(&[&item.title, &item.age, &item.state, &item.who]);
    let mark = col()
        .w(16.) // app.css .nrow
        .a11y_hidden()
        .children(item.mark.map(|mark| row_mark(mark, &item.state)));
    let button = pressable(key, &label)
        .items_start()
        .justify_start()
        .w_full()
        .gap(t.sp_2)
        .py(t.sp_2)
        .px(t.sp_4)
        .border_sides(
            [0., 0., 0., 2.], // app.css .nrow
            if current {
                t.accent
            } else {
                t.accent.alpha(0.)
            },
        )
        .border_layout()
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .hover_fill(t.surface)
        .child(mark)
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .a11y_hidden()
                .child(top_line(&item.title, strong, title_ink, &item.age))
                .child(sub),
        );
    if current {
        button.current(Current::True).fill(t.surface)
    } else {
        button
    }
}

/// What can be done to a row without opening it.
#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Archive,
    Seen,
}

/// app.css `.nrow-act`: shows while the row is pointed at, or while it has the keyboard itself.
pub fn nrow_act(key: impl Into<String>, act: Act) -> El {
    let t = theme();
    let label = match act {
        Act::Archive => "Archive",
        Act::Seen => "Mark seen",
    };
    let art = match act {
        Act::Archive => icons::archive().group_color(t.ink),
        Act::Seen => text("✓").font(t.t_label).color(t.ink_3).group_color(t.ink),
    };
    let button = pressable(key, label)
        .help(label)
        .size(24., 24.) // app.css .nrow-act
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .fill(t.surface)
        .hover_border(t.line_strong)
        .hover_group_pointer()
        .child(art.a11y_hidden());
    // Its own box, so the hover of the row shows it and its own hover colours what is in it.
    button
        .top_frac(0.5)
        .right_frac(0.)
        .mt(-12.) // app.css .nrow-act, its translateY
        .mr(t.sp_3)
        .group_opacity(0., 1.)
}

/// Where a row stands in a drag of My order.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Dragging {
    #[default]
    No,
    /// It can be dragged.
    Can,
    /// What is dragged would drop before it.
    Over,
}

/// app.css `.nrow-wrap`: an [`nrow`] and its [`nrow_act`].
pub fn nrow_wrap(nrow: El, act: Option<El>, dragging: Dragging) -> El {
    let t = theme();
    let nrow = if dragging == Dragging::Can {
        nrow.cursor(Cursor::Grab)
    } else {
        nrow
    };
    let line = (dragging == Dragging::Over).then(|| {
        el().pin(Some(0.), Some(0.), Some(0.), None)
            .h(2.) // app.css .nrow-wrap--over
            .fill(t.accent)
            .inert()
            .a11y_hidden()
    });
    col()
        .hover_group_pointer()
        .child(nrow)
        .children(act)
        .children(line)
}

fn chevron_mark(open: bool) -> El {
    let t = theme();
    let mut font = t.t_body;
    font.size = 16.; // app.css .chev
    font.weight = 600.; // app.css .chev
    font.line_height = 16.; // app.css .chev
    let mark = text("›").font(font).a11y_hidden().rotate_motion(tap(t));
    if open { mark.rotate(FRAC_PI_2) } else { mark }
}

/// app.css `.nav-fold`: Archived or Library, with how many it holds.
pub fn nav_fold(key: impl Into<String>, words: &str, count: usize, open: bool) -> El {
    let t = theme();
    pressable(key, &format!("{words} {count}"))
        .expanded(open)
        .w_full()
        .justify_start()
        .gap(t.sp_2)
        .py(6.) // app.css .nav-fold
        .px(t.sp_4)
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .hover_fill(t.surface)
        .hover_group_pointer()
        .child(chevron_mark(open).color(t.ink_3).group_color(t.ink_2))
        .child(
            text(collapse_space(words))
                .font(t.t_meta)
                .color(t.ink_3)
                .group_color(t.ink_2),
        )
        .child(row().grow(1.))
        .child(text(count.to_string()).font(t.t_meta).color(t.ink_3))
}

/// app.css `.nav-fold-wrap`: a [`nav_fold`] under a rule, and what it unfolds.
pub fn nav_fold_wrap(fold: El, body: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    surfaces::ruled(col(), [t.line_w, 0., 0., 0.])
        .mt(t.sp_2)
        .pt(t.sp_1)
        .child(fold)
        .children(body)
}

/// app.css `.nav-more`.
pub fn nav_more(key: impl Into<String>, left: usize) -> El {
    let t = theme();
    let words = format!("Show more ({left} left)");
    pressable(key, &words)
        .w_full()
        .justify_start()
        .py(6.) // app.css .nav-more
        .px(t.sp_4)
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .hover_fill(t.surface)
        .hover_group_pointer()
        .child(
            text(words)
                .font(t.t_meta)
                .color(t.ink_3)
                .group_color(t.ink_2),
        )
}

/// app.css `.tree-wrap`: all documents, under a rule.
pub fn tree_wrap(rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    surfaces::ruled(col(), [t.line_w, 0., 0., 0.])
        .role("region")
        .label("All documents")
        .mt(t.sp_3)
        .pt(t.sp_3)
        .child(col().pl(t.sp_3).pr(t.sp_2).children(rows))
}

/// app.css `.tree-kids`: what is inside a tree row, indented beside a line.
pub fn tree_kids(rows: impl IntoIterator<Item = El>) -> El {
    let t = theme();
    surfaces::ruled(col(), [0., 0., 0., t.line_w])
        .ml(t.sp_2)
        .pl(10.) // app.css .tree-kids
        .children(rows)
}

/// app.css `.tree`: the room beside one line of the tree.
pub fn tree_line(part: El) -> El {
    let t = theme();
    col().pl(t.sp_3).pr(t.sp_2).child(part)
}

/// The buttons of a [`tree_row`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TreePart {
    /// Folds or unfolds what is inside.
    Fold,
    /// Opens the icon picker.
    Icon,
    /// Opens the document; a space folds.
    Title,
    /// A new document inside.
    Add,
}

/// app.css `.tree-row`: a team's space or a document, with how many rows are inside it. `open`
/// says whether they show. `bind` adds what each button does.
pub fn tree_row(
    doc: &Doc,
    kids: usize,
    open: bool,
    current: bool,
    bind: impl Fn(TreePart, El) -> El,
) -> El {
    let t = theme();
    let id = &doc.id;
    // In the old app a team space always carries a `children` array (even `[]`), so it always gets
    // a fold button and shows `0` when folded.
    let parent = doc.space || kids > 0;
    let fold = if parent {
        bind(TreePart::Fold, tree_fold(format!("tree-{id}-fold"), open))
    } else {
        el().size(18., 22.) // app.css .tree-fold
    };
    let icon = if doc.space {
        tree_icon_box(row(), icons::team())
    } else {
        let art = match &doc.icon {
            Some(icon) => emoji(icon),
            None => icons::document(),
        };
        let button = pressable(format!("tree-{id}-icon"), "Change icon");
        bind(TreePart::Icon, tree_icon_box(button, art))
    };
    let mut name = t.t_body;
    let strong = doc.space || current;
    if strong {
        name.weight = 600.; // app.css .tree-row--space .tree-name
    }
    let title = pressable(format!("tree-{id}-title"), &doc.title)
        .justify_start()
        .grow(1.)
        .shrink()
        .flex_basis(0.)
        .min_w(0.)
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .child(
            text(collapse_space(&doc.title))
                .font(name)
                .color(if strong { t.ink } else { t.ink_2 })
                .truncate()
                .shrink()
                .min_w(0.),
        );
    let notes = doc
        .note
        .into_iter()
        .chain(doc.space.then_some("space"))
        .map(tree_note);
    let count = (parent && !open).then(|| text(kids.to_string()).font(t.t_meta).color(t.ink_3));
    let line = row()
        .key(format!("tree-{id}"))
        .items_center()
        .gap(t.sp_1)
        .min_h(30.) // app.css .tree-row
        .pr(t.sp_2)
        .radius(t.r_sm)
        .hover_fill(t.surface)
        .hover_group_pointer()
        .child(fold)
        .child(icon)
        .child(bind(TreePart::Title, title))
        .children(notes)
        .children(count)
        .child(bind(
            TreePart::Add,
            tree_add(format!("tree-{id}-add"), &doc.title, current),
        ));
    if current {
        shadowed(line.current(Current::True).fill(t.surface), &t.sh_1)
    } else {
        line
    }
}

fn tree_fold(key: String, open: bool) -> El {
    let t = theme();
    pressable(key, if open { "Fold" } else { "Unfold" })
        .expanded(open)
        .size(18., 22.) // app.css .tree-fold
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_group_pointer()
        .child(chevron_mark(open).color(t.ink_3).group_color(t.ink))
}

fn tree_icon_box(holder: El, art: El) -> El {
    let t = theme();
    holder
        .size(22., 22.) // app.css .tree-icon
        .items_center()
        .justify_center()
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .child(art.a11y_hidden())
}

/// app.css `.emoji`.
pub fn emoji(mark: &str) -> El {
    let t = theme();
    let mut font = t.t_body;
    font.size = 14.; // app.css .emoji
    font.line_height = 14.; // app.css .emoji
    text(mark.to_owned()).font(font).color(t.ink)
}

/// app.css `.tree-note`: what a document or space is.
fn tree_note(words: &str) -> El {
    let t = theme();
    row()
        .px(t.sp_1)
        .radius(t.r_sm)
        .border(t.line_w, t.line)
        .border_layout()
        .child(text(collapse_space(words)).font(t.t_label).color(t.ink_3))
}

/// app.css `.tree-add`: shows while the row is pointed at or current, or while it has the
/// keyboard itself.
fn tree_add(key: String, title: &str, current: bool) -> El {
    let t = theme();
    let label = format!("New document in {title}");
    let mut plus = t.t_body;
    plus.size = 16.; // app.css .tree-add
    plus.weight = 500.; // app.css .tree-add
    plus.line_height = 16.; // app.css .tree-add
    let button = pressable(key, &label)
        .help(label.clone())
        .size(20., 20.) // app.css .tree-add
        .radius(t.r_sm)
        .hover_fill(t.sunk)
        .hover_group_pointer()
        .child(
            text("+")
                .font(plus)
                .color(t.ink_3)
                .group_color(t.ink)
                .a11y_hidden(),
        );
    if current {
        button
    } else {
        button.group_opacity(0., 1.)
    }
}

/// app.css `.icon-pick button`: one choice in `surfaces::icon_pick`; "" is the page outline.
pub fn icon_choice(key: impl Into<String>, icon: &str, picked: bool) -> El {
    let t = theme();
    let art = if icon.is_empty() {
        icons::document().a11y_hidden()
    } else {
        emoji(icon)
    };
    let button = pressable(key, icon)
        .checked(picked)
        .size(26., 26.) // app.css .icon-pick button
        .radius(t.r_sm)
        .child(art);
    if picked {
        button.fill(t.accent_soft)
    } else {
        button.hover_fill(t.sunk)
    }
}

/// app.css `.notes-h`: the head of the bell's list, inside `surfaces::notes`.
pub fn notes_head(mark_read: El, close: El) -> El {
    let t = theme();
    let mut font = t.t_strong;
    font.weight = 600.; // app.css .notes-h
    surfaces::ruled(row(), [0., 0., t.line_w, 0.])
        .items_center()
        .gap(t.sp_3)
        .py(t.sp_3)
        .px(t.sp_4)
        .child(text("Notifications").font(font).color(t.ink))
        .child(row().grow(1.).justify_end().child(mark_read))
        .child(close)
}

/// app.css `.notes-act`.
pub fn notes_act(key: impl Into<String>, label: &str) -> El {
    let t = theme();
    pressable(key, label)
        .shrink()
        .min_w(0.)
        .radius(t.r_sm)
        .child(
            text(label.to_owned())
                .font(t.t_meta)
                .color(t.accent)
                .align(Align::Center)
                .wrap()
                .shrink()
                .min_w(0.),
        )
}

/// app.css `.notes-x`.
pub fn notes_x(key: impl Into<String>) -> El {
    let t = theme();
    // The browser draws this cross from Zapf Dingbats.
    let font = t.t_meta.family(Family::Named("Zapf Dingbats"));
    pressable(key, "Close")
        .radius(t.r_sm)
        .child(text("✕").font(font).color(t.ink_3).a11y_hidden())
}

/// app.css `.note`: one notification, `what` happened to `title`.
pub fn note(key: impl Into<String>, title: &str, age: &str, what: &str, unread: bool) -> El {
    let t = theme();
    let mut font = t.t_meta;
    let ink = if unread {
        font.weight = 600.; // app.css .note-what--new
        t.accent
    } else {
        t.ink_3
    };
    let label = joined(&[title, age, what]);
    let button = surfaces::ruled(pressable(key, &label), [0., 0., t.line_w, 0.])
        .justify_start()
        .w_full()
        .py(t.sp_3)
        .px(t.sp_4)
        .focus_ring_radius(t.r_sm + 4.) // app.css :focus-visible, its offset and width outside the corner
        .hover_fill(t.sunk);
    button.child(
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .a11y_hidden()
            .child(top_line(
                title,
                unread,
                if unread { t.ink } else { t.ink_2 },
                age,
            ))
            .child(
                text(collapse_space(what))
                    .font(font)
                    .color(ink)
                    .mt(2.) // app.css .note-what
                    .wrap(),
            ),
    )
}

/// app.css `.notes-f`.
pub fn notes_foot(act: El) -> El {
    let t = theme();
    surfaces::ruled(row(), [t.line_w, 0., 0., 0.])
        .items_center()
        .justify_between()
        .py(t.sp_2)
        .px(t.sp_4)
        .child(
            marks::meta("You get these for what you follow.")
                .shrink()
                .min_w(0.),
        )
        .child(act)
}

/// app.css `.nav-you`: your own page, at the bottom of the sidebar.
pub fn nav_you(key: impl Into<String>, initials: &str, waiting: usize, current: bool) -> El {
    let t = theme();
    let sub = format!("{waiting} waiting for you");
    let mut name = t.t_strong;
    name.weight = 600.; // app.css .nav-you-name
    let button = pressable(key, &joined(&[initials, "You", &sub]))
        .help("Your page: what waits for you, and your settings")
        .justify_start()
        .gap(t.sp_2)
        .my(t.sp_2)
        .mx(t.sp_2)
        .padding(t.sp_2)
        .radius(t.r)
        .hover_fill(t.surface)
        .child(marks::avatar(Face::Person, initials, AvatarSize::Message).a11y_hidden())
        .child(text("You").font(name).color(t.ink))
        .child(row().grow(1.))
        .child(text(sub).font(t.t_meta).color(t.ink_3));
    if current {
        shadowed(button.current(Current::True).fill(t.surface), &t.sh_1)
    } else {
        button
    }
}

#[cfg(test)]
#[path = "nav_tests.rs"]
mod tests;
