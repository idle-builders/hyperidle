//! The old `Graph`, `Parts` and `Node` of Shift.tsx, run under Node on made-up trees, and what
//! they drew: `graph_fixture.json`. The rects are made up; the arrow paths are what the old
//! effect made of them.
use super::super::task_page::{owner_name, running_task_ids};
use super::*;
use crate::{design::graph::arrow_path, design::marks::Sender, local::json};
use rune::Path;

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn number(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

/// What the old DOM shows of one chip, from what the new code decides.
fn said_of(
    chip: &Chip,
) -> (
    String,
    bool,
    bool,
    bool,
    String,
    Vec<(Icon, usize)>,
    Option<usize>,
) {
    let mark = match &chip.mark {
        Mark::Need(Icon::Input) => "need:input".into(),
        Mark::Need(Icon::Review) => "need:review".into(),
        Mark::Running(who) => format!("av:{who}"),
        Mark::Done => "✓".into(),
        Mark::Stopped => "■".into(),
        Mark::Half => "◐".into(),
        Mark::Open => "○".into(),
    };
    (
        mark,
        chip.head,
        chip.done,
        chip.path,
        chip.words.clone(),
        chip.inside.clone(),
        chip.hidden,
    )
}

#[test]
fn the_graph_is_the_old_graph() {
    let cases = json(include_str!("graph_fixture.json")).unwrap();
    let people: super::super::task_page::People = [
        ("run", "Claude for Finn", true),
        ("man", "Alex Johnson", false),
        ("bot", "Builder", false),
    ]
    .into_iter()
    .map(|(id, name, run)| {
        let person = Sender {
            name,
            run,
            ..Sender::default()
        };
        (id, person)
    })
    .collect();
    for (number_of, case) in cases.as_array().unwrap().iter().enumerate() {
        let root = &case["root"];
        let tree = Tree::new(root, list(root, "children"));
        let sel = tree.get(&text(&case["sel"])).unwrap();
        let unfolded: HashSet<String> = list(case, "unfolded").iter().map(text).collect();
        let running = running_task_ids(&tree, list(case, "sessions"), |a| {
            people.get(a).is_some_and(|p| p.run)
        });
        let documents: Vec<Value> = list(case, "docs")
            .iter()
            .map(|d| json(&format!(r#"{{"parentId":"{}"}}"#, text(d))).unwrap())
            .collect();
        let asks: Vec<(String, Value)> = list(case, "reviews")
            .iter()
            .map(|r| (text(r), json(r#"{"type":"review"}"#).unwrap()))
            .collect();
        let owner = |t: &Value| owner_name(t, &people, &[]);
        let said = Said {
            running: &running,
            owner: &owner,
            documents: &documents,
            asks: &asks,
        };
        let focus = Focus::new(&tree, sel);
        assert_eq!(
            (id(focus.from), focus.columns),
            (&*text(&case["from"]), number(&case["columns"])),
            "case {number_of}"
        );
        let slots = slots(&tree, focus.from, &focus, &unfolded);
        let drawn = drawn(&slots);
        let index = Index::new(&tree, &drawn, &said);
        let mut old = list(case, "chips").iter();
        let mut walk: Vec<(&Slot, usize)> = slots.iter().rev().map(|s| (s, 0)).collect();
        while let Some((slot, column)) = walk.pop() {
            let want = old.next().unwrap();
            assert_eq!(column, number(&want["column"]), "case {number_of}");
            match slot {
                Slot::Folded { count, .. } => {
                    assert_eq!(text(&want["id"]), "more", "case {number_of}");
                    assert_eq!(
                        text(&want["name"]),
                        format!("{count} earlier, done"),
                        "case {number_of}"
                    );
                }
                Slot::Part(task, below) => {
                    let at = format!("case {number_of}, {}", id(task));
                    assert_eq!(text(&want["id"]), id(task), "{at}");
                    let pressed = want.get("pressed").and_then(Value::as_bool) == Some(true);
                    assert_eq!(focus.picked(task), pressed, "{at}");
                    let flag = |f| want.get(f).and_then(Value::as_bool) == Some(true);
                    let inside: Vec<_> = list(want, "inside")
                        .iter()
                        .map(|p| {
                            let p = p.as_array().unwrap();
                            let icon = if text(&p[0]) == "input" {
                                Icon::Input
                            } else {
                                Icon::Review
                            };
                            (icon, number(&p[1]))
                        })
                        .collect();
                    let got = said_of(&index.chip(&tree, task, &focus, &said));
                    let expected = (
                        text(&want["mark"]),
                        flag("head"),
                        flag("done"),
                        flag("path"),
                        text(&want["words"]),
                        inside,
                        want.get("hidden").map(number),
                    );
                    assert_eq!(got, expected, "{at}");
                    let waits: Vec<String> = list(want, "away").iter().map(text).collect();
                    assert_eq!(index.away(&tree, task), waits, "{at}");
                    walk.extend(below.iter().rev().map(|s| (s, column + 1)));
                }
            }
        }
        assert!(old.next().is_none(), "case {number_of}");
        let rect = |id: &str| -> [f32; 4] {
            let r = list(&case["rects"], id);
            std::array::from_fn(|i| number(&r[i]) as f32)
        };
        let ours: Vec<(Path, bool)> = index
            .arrows(&tree, &drawn)
            .into_iter()
            .map(|(from, to, way, open)| (arrow_path(way, rect(from), rect(to)).0, open))
            .collect();
        let theirs: Vec<(Path, bool)> = list(case, "arrows")
            .iter()
            .map(|a| {
                let a = a.as_array().unwrap();
                (Path::from_svg(&text(&a[0])), a[1].as_bool() == Some(true))
            })
            .collect();
        assert_eq!(ours, theirs, "case {number_of}");
    }
}
