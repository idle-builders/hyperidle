//! The gallery's sidebar parts, keyed `v-…` for the pictures. `tools/parity/gallery/gallery.js`
//! draws the same.

use super::gallery::Gallery;
use super::nav::{self, Act, Dragging};
use super::{Theme, surfaces, theme};
use crate::sidebar_lists::{Doc, Item, Mark};
use rune::{El, Tx, col, el};

fn none(_: &mut Gallery, _: &mut Tx) {}

fn side(t: Theme, key: &str, parts: impl IntoIterator<Item = El>) -> El {
    col()
        .key(key.to_owned())
        .w(t.w_queue - t.line_w)
        .fill(t.sunk)
        .children(parts)
}

fn item(title: &str, state: &str, mark: Option<Mark>, who: &str, age: &str) -> Item {
    Item {
        title: title.to_owned(),
        state: state.to_owned(),
        mark,
        who: who.to_owned(),
        age: age.to_owned(),
        ..Item::default()
    }
}

fn yours(item: Item) -> Item {
    Item {
        yours: true,
        ..item
    }
}

/// An [`nrow`](nav::nrow) with its button, in the box the pictures cut.
struct Shown {
    key: String,
    item: Item,
    current: bool,
    muted: bool,
    act: Option<Act>,
    dragging: Dragging,
}

impl Shown {
    fn new(key: &str, item: Item) -> Self {
        Shown {
            key: key.to_owned(),
            item,
            current: false,
            muted: false,
            act: None,
            dragging: Dragging::No,
        }
    }

    fn el(self, t: Theme) -> El {
        side(t, &self.key.clone(), [self.wrap()])
    }

    fn wrap(self) -> El {
        let row = nav::nrow(
            format!("{}-row", self.key),
            &self.item,
            self.current,
            self.muted,
        )
        .on_press(none);
        let act = self
            .act
            .map(|act| nav::nrow_act(format!("{}-act", self.key), act).on_press(none));
        nav::nrow_wrap(row, act, self.dragging)
    }
}

fn sample_rows() -> Vec<Shown> {
    let done = || {
        item(
            "Choose the colours",
            "Done",
            Some(Mark::Done),
            "Ada",
            "3 Sept",
        )
    };
    let reply = || {
        let mut item = item(
            "Onboarding copy",
            "New reply",
            None,
            "Claude for Ada",
            "12m",
        );
        item.fresh = true;
        item
    };
    let plain = || item("Release notes", "You:", None, "Looks good to me", "Mon");
    let long = item(
        "A title that is far too long to fit beside its age in the sidebar at this width",
        "Claude for Ada:",
        None,
        "and a preview of the last message that is long as well and is cut",
        "yesterday",
    );
    let act = |mut shown: Shown, act| {
        shown.act = Some(act);
        shown
    };
    vec![
        Shown::new(
            "v-r-input",
            yours(item(
                "Which plan should the bill use?",
                "Needs input",
                Some(Mark::Input),
                "Claude for Ada asks",
                "2m",
            )),
        ),
        Shown::new(
            "v-r-review",
            yours(item(
                "First bill page",
                "Needs review",
                Some(Mark::Review),
                "Finn",
                "8h",
            )),
        ),
        Shown::new(
            "v-r-mention",
            yours(item(
                "Plan names",
                "Mentioned you",
                Some(Mark::Mention),
                "Ada",
                "now",
            )),
        ),
        Shown::new(
            "v-r-queued",
            item(
                "Write the launch note",
                "Queued",
                Some(Mark::Queued),
                "Ada",
                "1h",
            ),
        ),
        Shown::new(
            "v-r-run",
            item(
                "Draft the pricing page",
                "3 of 5 done",
                Some(Mark::Run),
                "Claude for Ada",
                "4m",
            ),
        ),
        Shown::new("v-r-done", done()),
        Shown::new(
            "v-r-stopped",
            item(
                "Old landing page",
                "Stopped",
                Some(Mark::Stopped),
                "",
                "2 Jan",
            ),
        ),
        Shown::new("v-r-new", reply()),
        Shown::new("v-r-plain", plain()),
        Shown::new("v-r-long", long),
        Shown::new("v-r-bare", item("Nothing said yet", "", None, "", "now")),
        {
            let mut shown = Shown::new("v-r-current", plain());
            shown.current = true;
            shown
        },
        {
            let mut shown = Shown::new("v-r-muted", done());
            shown.muted = true;
            shown
        },
        {
            let mut shown = Shown::new("v-r-muted-new", reply());
            shown.muted = true;
            shown
        },
        act(Shown::new("v-r-archive", plain()), Act::Archive),
        act(Shown::new("v-r-seen", reply()), Act::Seen),
        {
            let mut shown = Shown::new("v-r-current-act", plain());
            shown.current = true;
            act(shown, Act::Archive)
        },
        {
            let mut shown = Shown::new("v-r-drag", plain());
            shown.dragging = Dragging::Can;
            shown
        },
        {
            let mut shown = Shown::new("v-r-over", plain());
            shown.dragging = Dragging::Over;
            shown
        },
        {
            let mut shown = Shown::new("v-r-over-current", plain());
            shown.dragging = Dragging::Over;
            shown.current = true;
            shown
        },
    ]
}

fn top(t: Theme, key: &str, desktop: bool, unread: usize, open: bool) -> El {
    side(
        t,
        key,
        [nav::nav_top(
            desktop,
            nav::find_btn(format!("{key}-find")).on_press(none),
            nav::bell(format!("{key}-bell"), unread, open).on_press(none),
        )],
    )
}

fn spine_list(prefix: &str) -> El {
    nav::spines([
        nav::spine(format!("{prefix}-a"), "Conversations", 2, true).on_press(none),
        nav::spine(format!("{prefix}-b"), "Work", 0, false).on_press(none),
        nav::spine(format!("{prefix}-c"), "Knowledge", 12, false).on_press(none),
    ])
}

fn mode(prefix: &str, label: &str, words: [&str; 2]) -> El {
    nav::nav_mode(
        label,
        [
            nav::nav_mode_btn(format!("{prefix}-mode-a"), words[0], true).on_press(none),
            nav::nav_mode_btn(format!("{prefix}-mode-b"), words[1], false).on_press(none),
        ],
    )
}

fn conversations_bar(prefix: &str, current: bool) -> El {
    nav::nav_bar([
        nav::nav_add(format!("{prefix}-add"), current).on_press(none),
        mode(prefix, "Conversations view", ["Inbox", "My order"]),
    ])
}

fn work_bar(prefix: &str, team: &str, open: bool, link: Option<bool>, menu: Option<El>) -> El {
    nav::nav_bar([
        nav::team_pick(
            nav::team_btn(format!("{prefix}-team"), team, open).on_press(none),
            link.map(|current| nav::team_link(format!("{prefix}-link"), current).on_press(none)),
            menu,
        ),
        mode(prefix, "Work view", ["Inbox", "My order"]),
    ])
}

fn team_menu() -> El {
    let rows = [
        ("All teams", "12 tasks", true),
        ("Design", "1 task", false),
        ("Product", "4 tasks", false),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, count, current))| {
        surfaces::menu_row(format!("v-menu-{i}"), current, name, count).on_press(none)
    });
    surfaces::menu("Work of one team", None, rows)
}

fn doc(id: &str, title: &str) -> Doc {
    Doc {
        id: id.to_owned(),
        title: title.to_owned(),
        team: "design".to_owned(),
        ..Doc::default()
    }
}

fn tree_parts() -> Vec<El> {
    let row = |doc: &Doc, open, current| {
        nav::tree_row(doc, doc.children.len(), open, current, |_, button| {
            button.on_press(none)
        })
    };
    let mut space = doc("sp", "Design");
    space.space = true;
    space.children = vec![doc("a", "x")];
    let mut plans = doc("plans", "Plan names");
    plans.icon = Some("📦".to_owned());
    let mut draft = doc("draft", "Pricing calculator");
    draft.note = Some("app · draft");
    let mut folded = doc("folded", "Handbook");
    folded.children = vec![doc("h1", "x"), doc("h2", "y")];
    let mut open = doc("open", "Launch");
    open.note = Some("draft");
    open.children = vec![doc("note", "Launch note")];
    let long = doc(
        "long",
        "A document with a very long title that has to be cut",
    );
    let mut closed = doc("sp2", "Product");
    closed.space = true;
    vec![
        row(&space, true, false),
        nav::tree_kids([
            row(&plans, false, true),
            row(&draft, false, false),
            row(&folded, false, false),
            row(&open, true, false),
            nav::tree_kids([row(&doc("note", "Launch note"), false, false)]),
            row(&long, false, false),
        ]),
        row(&closed, false, false),
    ]
}

fn icon_picker() -> El {
    let choices = [
        "", "📦", "💷", "⏳", "📊", "✨", "🛠️", "🚀", "🧭", "💬", "📌", "🧪", "📣", "🔒", "🎯",
        "📚",
    ];
    surfaces::icon_pick(choices.iter().enumerate().map(|(i, icon)| {
        nav::icon_choice(format!("v-icon-{i}"), icon, *icon == "📦").on_press(none)
    }))
}

fn bell_notes(empty: bool) -> El {
    let suffix = if empty { "-empty" } else { "" };
    let head = nav::notes_head(
        nav::notes_act(format!("v-mark-all{suffix}"), "Mark all read").on_press(none),
        nav::notes_x(format!("v-notes-x{suffix}")).on_press(none),
    );
    let foot = nav::notes_foot(
        nav::notes_act(
            format!("v-change{suffix}"),
            "Change what you are told about",
        )
        .on_press(none),
    );
    if empty {
        return surfaces::notes([
            head,
            nav::nav_empty("Nothing yet. What happens in what you follow shows up here."),
            foot,
        ]);
    }
    surfaces::notes([
        head,
        nav::note(
            "v-note-new",
            "Draft the pricing page",
            "2m",
            "New reply · Claude for Ada",
            true,
        )
        .on_press(none),
        nav::note(
            "v-note-old",
            "A title that is far too long to fit beside its age in the notifications list",
            "yesterday",
            "Task done · Ada",
            false,
        )
        .on_press(none),
        foot,
    ])
}

fn notes_box(t: Theme, key: &str, height: f32, empty: bool) -> El {
    col()
        .key(key.to_owned())
        .size(640., height)
        .fill(t.canvas)
        .child(col().size(240., height).child(bell_notes(empty)))
}

fn folds(t: Theme) -> [El; 2] {
    let closed = side(
        t,
        "v-fold-closed",
        [nav::nav_fold_wrap(
            nav::nav_fold("v-fold", "Archived", 23, false).on_press(none),
            [],
        )],
    );
    let muted = |key| {
        let mut shown = Shown::new(
            key,
            item(
                "Choose the colours",
                "Done",
                Some(Mark::Done),
                "Ada",
                "3 Sept",
            ),
        );
        shown.muted = true;
        shown.wrap()
    };
    let open = side(
        t,
        "v-fold-open",
        [nav::nav_fold_wrap(
            nav::nav_fold("v-fold-o", "Library", 7, true).on_press(none),
            [muted("v-f1"), nav::nav_more("v-more", 3).on_press(none)],
        )],
    );
    [closed, open]
}

/// The whole column, with as much in its list as overflows it.
fn column() -> El {
    let rows = sample_rows().into_iter().take(12).map(|mut shown| {
        shown.key = shown.key.replace("v-r-", "vn-");
        shown.wrap()
    });
    let list = nav::nav_list(std::iter::once(conversations_bar("v-nav", false)).chain(rows));
    col().key("v-nav").size(theme().w_queue, 700.).child(
        nav::nav([
            nav::nav_top(
                true,
                nav::find_btn("v-nav-find").on_press(none),
                nav::bell("v-nav-bell", 3, false).on_press(none),
            ),
            spine_list("v-nav-spine"),
            nav::nav_sep(),
            list,
            nav::nav_you("v-nav-you", "AL", 3, false).on_press(none),
        ])
        .h_full(),
    )
}

pub(super) fn states() -> El {
    let t = theme();
    let mut parts = vec![
        column(),
        top(t, "v-top", false, 3, false),
        top(t, "v-top-desktop", true, 12, true),
        top(t, "v-top-quiet", false, 0, false),
        side(t, "v-spines", [spine_list("v-spine")]),
        side(t, "v-sep", [nav::nav_sep(), el().h(t.sp_1)]),
        side(t, "v-bar", [conversations_bar("v-bar", false)]),
        side(t, "v-bar-new", [conversations_bar("v-barn", true)]),
        side(
            t,
            "v-bar-work",
            [work_bar("v-bw", "Design", false, Some(false), None)],
        ),
        side(
            t,
            "v-bar-all",
            [work_bar("v-ba", "All teams", true, None, None)],
        ),
        side(
            t,
            "v-bar-on",
            [work_bar("v-bo", "Product", false, Some(true), None)],
        ),
        side(
            t,
            "v-bar-end",
            [nav::nav_bar_end(mode(
                "v-be",
                "Knowledge view",
                ["Inbox", "Tree"],
            ))],
        ),
        side(
            t,
            "v-menu",
            [
                work_bar("v-mo", "All teams", true, None, Some(team_menu())),
                el().h(150.),
            ],
        ),
        side(t, "v-new", [nav::nav_new(3), el().h(t.sp_1)]),
        side(
            t,
            "v-empty",
            [nav::nav_empty(
                "No tasks here yet. Hand something to an agent in a conversation and it shows up here.",
            )],
        ),
        side(
            t,
            "v-subhead",
            [
                nav::nav_subhead("Pinned"),
                nav::nav_subsep(),
                nav::nav_subhead("Pinned"),
            ],
        ),
    ];
    parts.extend(sample_rows().into_iter().map(|shown| shown.el(t)));
    parts.extend(folds(t));
    parts.extend([
        side(t, "v-tree", [nav::tree_wrap(tree_parts())]),
        side(t, "v-icons", [icon_picker(), el().h(t.sp_1)]),
        notes_box(t, "v-notes", 340., false),
        notes_box(t, "v-notes-empty", 230., true),
        side(
            t,
            "v-you",
            [nav::nav_you("v-you-btn", "AL", 3, false).on_press(none)],
        ),
        side(
            t,
            "v-you-on",
            [nav::nav_you("v-you-on-btn", "AL", 0, true).on_press(none)],
        ),
    ]);
    col().gap(t.sp_4).items_start().children(parts)
}
