//! The sidebar's parts: what is pressed, what the keyboard reaches, what is announced, and what
//! shows only when pointed at.

use super::{self as nav, Act, Dragging, TreePart};
use crate::design::{Look, apply, controls, surfaces};
use crate::sidebar_lists::{Doc, Item, Mark};
use rune::a11y::{AriaCurrent, Role, Toggled};
use rune::{Cursor, Cx, El, Env, Key, KeyEvent, Mods, Runtime, Tx};

const WINDOW: (f32, f32) = (720., 1200.);

#[derive(Default)]
struct S {
    pressed: Vec<&'static str>,
}

fn does(part: El, name: &'static str) -> El {
    part.on_press(move |s: &mut S, _: &mut Tx| s.pressed.push(name))
}

fn doc(id: &str, title: &str, space: bool, children: Vec<Doc>) -> Doc {
    Doc {
        id: id.into(),
        title: title.into(),
        team: "design".into(),
        icon: None,
        note: None,
        children,
        space,
    }
}

fn view(_: &S, cx: &mut Cx<S>) -> El {
    let t = apply(Look::Light, false, false);
    controls::defaults(cx, t);
    let (_, h) = cx.window_size();
    let running = Item {
        title: "Release notes".into(),
        state: "Running".into(),
        mark: Some(Mark::Run),
        who: "Ada".into(),
        age: "4m".into(),
        ..Item::default()
    };
    let stuck = Item {
        title: "Bill".into(),
        state: "Stuck".into(),
        mark: Some(Mark::Input),
        who: String::new(),
        age: "2m".into(),
        yours: true,
        ..Item::default()
    };
    let plain = Item {
        title: "Launch".into(),
        state: "You:".into(),
        mark: None,
        who: "Looks good".into(),
        age: "Mon".into(),
        ..Item::default()
    };
    let space = doc(
        "sp",
        "Design",
        true,
        vec![doc("plan", "Plan names", false, vec![])],
    );
    let empty_space = doc("empty", "Product", true, vec![]);
    let current_doc = doc("curr", "Handbook", false, vec![]);
    let bind = |part: TreePart, el: El| {
        does(
            el,
            match part {
                TreePart::Fold => "fold",
                TreePart::Icon => "icon",
                TreePart::Title => "title",
                TreePart::Add => "add",
            },
        )
    };
    nav::nav([
        nav::nav_top(
            false,
            does(nav::find_btn("find"), "find"),
            does(nav::bell("bell", 3, true), "bell"),
        ),
        nav::spines([does(nav::spine("work", "Work", 2, true), "work")]),
        nav::nav_sep().key("sep"),
        nav::nav_bar([
            does(nav::nav_add("new", false), "new"),
            nav::nav_mode(
                "View",
                [
                    does(nav::nav_mode_btn("inbox", "Inbox", true), "inbox"),
                    does(nav::nav_mode_btn("mine", "My order", false), "mine"),
                ],
            )
            .key("mode"),
        ]),
        nav::nav_bar([nav::team_pick(
            does(nav::team_btn("team", "Design", true), "team"),
            Some(does(nav::team_link("team-link", true), "team-link")),
            None,
        )]),
        nav::nav_subsep().key("subsep"),
        nav::nrow_wrap(
            does(nav::nrow("row", &running, true, false), "row"),
            Some(does(nav::nrow_act("act", Act::Archive), "act")),
            Dragging::No,
        ),
        nav::nrow_wrap(
            does(nav::nrow("stuck", &stuck, false, false), "stuck"),
            None,
            Dragging::Can,
        ),
        nav::nrow_wrap(
            does(nav::nrow("over", &plain, false, false), "over"),
            None,
            Dragging::Over,
        ),
        nav::nav_fold_wrap(
            does(nav::nav_fold("fold", "Archived", 4, false), "old"),
            [does(nav::nav_more("more", 2), "more")],
        ),
        nav::tree_wrap([
            nav::tree_row(&space, space.children.len(), true, false, bind),
            nav::tree_kids([
                nav::tree_row(
                    &space.children[0],
                    space.children[0].children.len(),
                    false,
                    false,
                    bind,
                ),
                nav::tree_row(&current_doc, current_doc.children.len(), false, true, bind),
            ]),
            nav::tree_row(&empty_space, empty_space.children.len(), false, false, bind),
        ])
        .key("tree-wrap"),
        surfaces::icon_pick([
            does(nav::icon_choice("ic-none", "", false), "ic-none"),
            does(nav::icon_choice("ic-box", "📦", true), "ic-box"),
        ]),
        surfaces::notes([
            nav::notes_head(
                does(nav::notes_act("mark-all", "Mark all read"), "mark-all"),
                does(nav::notes_x("notes-x"), "notes-x"),
            ),
            does(
                nav::note("note-1", "", "2m", "New reply · Ada", true),
                "note-1",
            ),
            does(nav::note("note-2", "Title", "", "Done", false), "note-2"),
            nav::notes_foot(does(
                nav::notes_act("change", "Change what you are told about"),
                "change",
            )),
        ]),
        does(nav::nav_you("you", "AL", 3, false), "you"),
        does(nav::nav_you("you-bare", "", 0, true), "you-bare"),
    ])
    .size(t.w_queue, h)
}

fn run() -> Runtime<S> {
    let mut rt = Runtime::new(S::default(), view, WINDOW, Env::new(false, 2.));
    frames(&mut rt);
    rt
}

fn frames(rt: &mut Runtime<S>) {
    for i in 0..4 {
        rt.frame(rt.t + 0.3 * f64::from(i + 1));
    }
}

fn found(rt: &Runtime<S>, key: &str) -> rune::ElementInfo {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn hit(rt: &mut Runtime<S>, k: Key) {
    rt.key(KeyEvent {
        key: k,
        mods: Mods::default(),
    });
    frames(rt);
}

fn point_at(rt: &mut Runtime<S>, key: &str) {
    let [x, y, w, h] = found(rt, key).rect;
    rt.pointer_move(x + w / 4., y + h / 2.);
    frames(rt);
}

fn click_center(rt: &mut Runtime<S>, key: &str) {
    let [x, y, w, h] = found(rt, key).rect;
    let (cx, cy) = (x + w / 2., y + h / 2.);
    rt.pointer_move(cx, cy);
    frames(rt);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    frames(rt);
}

fn focused(rt: &Runtime<S>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

fn tab_to(rt: &mut Runtime<S>, key: &str) {
    for _ in 0..50 {
        hit(rt, Key::Tab);
        if focused(rt).as_deref() == Some(key) {
            return;
        }
    }
    panic!("Tab never reaches {key}");
}

#[test]
fn tab_goes_down_the_column_and_return_presses() {
    let mut rt = run();
    let order = [
        ("find", "find"),
        ("bell", "bell"),
        ("work", "work"),
        ("new", "new"),
        ("inbox", "inbox"),
        ("mine", "mine"),
        ("team", "team"),
        ("team-link", "team-link"),
        ("row", "row"),
        ("act", "act"),
        ("stuck", "stuck"),
        ("over", "over"),
        ("fold", "old"),
        ("more", "more"),
        ("tree-sp-fold", "fold"),
        ("tree-sp-title", "title"),
        ("tree-sp-add", "add"),
        ("tree-plan-icon", "icon"),
        ("tree-plan-title", "title"),
        ("tree-plan-add", "add"),
        ("tree-curr-icon", "icon"),
        ("tree-curr-title", "title"),
        ("tree-curr-add", "add"),
        ("tree-empty-fold", "fold"),
        ("tree-empty-title", "title"),
        ("tree-empty-add", "add"),
        ("ic-none", "ic-none"),
        ("ic-box", "ic-box"),
        ("mark-all", "mark-all"),
        ("notes-x", "notes-x"),
        ("note-1", "note-1"),
        ("note-2", "note-2"),
        ("change", "change"),
        ("you", "you"),
        ("you-bare", "you-bare"),
    ];
    for (key, does) in order {
        hit(&mut rt, Key::Tab);
        assert_eq!(focused(&rt).as_deref(), Some(key));
        hit(&mut rt, Key::Enter);
        assert_eq!(rt.state.pressed.last(), Some(&does), "{key}");
    }
    assert_eq!(rt.state.pressed.len(), order.len());
}

#[test]
fn each_part_says_what_it_is() {
    let rt = run();
    let tree = rt.accessibility_tree();
    let node = |id: &str| {
        &tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some(id))
            .unwrap_or_else(|| panic!("no {id}"))
            .1
    };
    assert_eq!(
        (node("nav").role(), node("nav").label()),
        (Role::Navigation, Some("Sidebar"))
    );
    assert_eq!(node("sep").role(), Role::Splitter);
    assert_eq!(node("subsep").role(), Role::Splitter);
    assert_eq!(
        (node("mode").role(), node("mode").label()),
        (Role::Group, Some("View"))
    );
    assert_eq!(
        (node("tree-wrap").role(), node("tree-wrap").label()),
        (Role::Region, Some("All documents"))
    );
    for (id, label) in [
        ("find", "Find or ask… ⌘K"),
        ("bell", "Notifications, 3 new"),
        ("work", "Work 2"),
        ("team", "Design"),
        ("team-link", "The team ›"),
        ("row", "Release notes 4m Running Ada"),
        ("stuck", "Bill 2m Stuck"),
        ("over", "Launch Mon You: Looks good"),
        ("act", "Archive"),
        ("fold", "Archived 4"),
        ("more", "Show more (2 left)"),
        ("tree-sp-fold", "Fold"),
        ("tree-sp-add", "New document in Design"),
        ("tree-plan-icon", "Change icon"),
        ("tree-empty-fold", "Unfold"),
        ("tree-empty-add", "New document in Product"),
        ("ic-box", "📦"),
        ("mark-all", "Mark all read"),
        ("notes-x", "Close"),
        ("note-1", "2m New reply · Ada"),
        ("note-2", "Title Done"),
        ("you", "AL You 3 waiting for you"),
        ("you-bare", "You 0 waiting for you"),
    ] {
        assert_eq!(node(id).label(), Some(label), "{id}");
    }
    assert_eq!(node("ic-none").label(), None);

    // Leaf buttons with marks, glyphs, or empty pieces must not leak stray child labels.
    for id in [
        "row", "stuck", "over", "notes-x", "note-1", "note-2", "ic-none",
    ] {
        assert!(
            node(id).children().is_empty(),
            "{id} leaked a11y children: {:?}",
            node(id).children()
        );
    }

    assert_eq!(node("bell").is_expanded(), Some(true));
    assert_eq!(node("team").is_expanded(), Some(true));
    assert_eq!(node("fold").is_expanded(), Some(false));
    assert_eq!(node("tree-sp-fold").is_expanded(), Some(true));
    assert_eq!(node("tree-empty-fold").is_expanded(), Some(false));
    assert_eq!(node("inbox").toggled(), Some(Toggled::True));
    assert_eq!(node("mine").toggled(), Some(Toggled::False));
    assert_eq!(node("ic-none").toggled(), Some(Toggled::False));
    assert_eq!(node("ic-box").toggled(), Some(Toggled::True));
    assert_eq!(node("work").aria_current(), Some(AriaCurrent::True));
    assert_eq!(node("team-link").aria_current(), Some(AriaCurrent::True));
    assert_eq!(node("row").aria_current(), Some(AriaCurrent::True));
    assert_eq!(node("tree-curr").aria_current(), Some(AriaCurrent::True));
    assert_eq!(node("tree-plan").aria_current(), None);
    assert_eq!(node("new").aria_current(), None);
    assert_eq!(node("you").aria_current(), None);
    assert_eq!(node("you-bare").aria_current(), Some(AriaCurrent::True));

    // A closed empty space shows count "0", matching Sidebar.tsx.
    let empty_row = found(&rt, "tree-empty").rect;
    let has_zero = rt.elements().into_iter().any(|e| {
        e.text.as_deref() == Some("0")
            && e.rect[1] >= empty_row[1]
            && e.rect[1] < empty_row[1] + empty_row[3]
    });
    assert!(has_zero, "closed empty space must show count 0");

    // Tooltips match title= in Sidebar.tsx, including a row mark's state over the full mark box.
    assert_eq!(found(&rt, "act").help.as_deref(), Some("Archive"));
    assert_eq!(
        found(&rt, "tree-plan-add").help.as_deref(),
        Some("New document in Plan names")
    );
    assert_eq!(
        found(&rt, "you").help.as_deref(),
        Some("Your page: what waits for you, and your settings")
    );
    let stuck_helps: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| e.path.contains("/stuck/") && e.help.is_some())
        .collect();
    assert!(
        stuck_helps
            .iter()
            .any(|e| e.help.as_deref() == Some("Stuck") && (e.rect[3] - 19.2).abs() < 0.01),
        "row mark box carries item.state tooltip: {stuck_helps:?}"
    );
    assert!(
        stuck_helps
            .iter()
            .all(|e| e.help.as_deref() == Some("Stuck")),
        "NeedIcon default must not shadow item.state: {stuck_helps:?}"
    );
}

#[test]
fn a_rows_action_shows_for_the_pointer_or_for_its_own_focus_and_clicks_alone() {
    for (row, act, expected) in [
        ("row", "act", "act"),
        ("tree-plan-title", "tree-plan-add", "add"),
    ] {
        let mut rt = run();
        let shows = |rt: &Runtime<S>| found(rt, act).opacity;
        assert_eq!(shows(&rt), 0., "{act} at rest");
        point_at(&mut rt, row);
        assert_eq!(shows(&rt), 1., "{act} under the pointer");
        rt.pointer_move(WINDOW.0 - 1., WINDOW.1 - 1.);
        frames(&mut rt);
        tab_to(&mut rt, row);
        assert_eq!(shows(&rt), 0., "{act} while {row} has the keyboard");
        hit(&mut rt, Key::Tab);
        assert_eq!(focused(&rt).as_deref(), Some(act));
        assert_eq!(shows(&rt), 1., "{act} with the keyboard itself");

        // Clicking the action presses only the action, never the row beneath it.
        rt.state.pressed.clear();
        click_center(&mut rt, act);
        assert_eq!(rt.state.pressed, [expected], "{act} click");
    }

    // Current tree row shows its "+" at rest without hover or focus.
    let rt = run();
    assert_eq!(found(&rt, "tree-curr-add").opacity, 1.);
}

#[test]
fn dragging_sets_grab_cursor_only_when_draggable_and_not_over() {
    let mut rt = run();
    for (key, expected) in [
        ("stuck", Cursor::Grab),
        ("over", Cursor::Pointer),
        ("row", Cursor::Pointer),
    ] {
        point_at(&mut rt, key);
        assert_eq!(rt.cursor(), expected, "{key}");
    }
}

#[test]
fn rows_notifications_and_cards_collapse_spaces_but_keep_nonbreaking_spaces() {
    let mut rt = Runtime::new(
        S::default(),
        |_, cx| {
            controls::defaults(cx, apply(Look::Light, false, false));
            let dirty = |name: &str| format!("  {name}\n\r\t   one\u{a0}two  ");
            let row = Item {
                title: dirty("Title"),
                who: dirty("Preview"),
                state: dirty("Sender"),
                ..Item::default()
            };
            let doc = doc("d", &dirty("Tree"), false, vec![]);
            rune::col()
                .w(260.)
                .child(nav::nrow("row", &row, false, false))
                .child(nav::note(
                    "bell",
                    &dirty("Notice"),
                    "1m",
                    &dirty("Detail"),
                    false,
                ))
                .child(nav::tree_row(&doc, 0, false, false, |_, el| el))
                .child(crate::design::content::card_question(&dirty("Question")))
                .child(crate::design::content::made_card(
                    "made",
                    &dirty("Made"),
                    false,
                    "body",
                ))
        },
        WINDOW,
        Env::new(false, 2.),
    );
    frames(&mut rt);
    let texts: Vec<_> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    for name in [
        "Title", "Preview", "Sender", "Tree", "Notice", "Detail", "Question", "Made",
    ] {
        assert!(
            texts.contains(&format!("{name} one\u{a0}two")),
            "{name}: {texts:?}"
        );
    }
}
