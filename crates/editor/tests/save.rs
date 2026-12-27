//! `data/docs.json` holds documents and what the old editor saved after loading each: `out`
//! from `in`, and `again` from `out`. Made by running the old editor's own TipTap.

use hyperidle_editor::Editor;
use serde_json::Value;

/// Where loading and saving is known not to give the old bytes, with why.
const DIFFERENT: &[(&str, &str)] = &[
    // markdown-it ends a list at an empty item followed by a blank line; pulldown-cmark goes on.
    ("escapes_more", "the second load joins two lists"),
];

fn save(markdown: &str) -> String {
    Editor::load(markdown).save()
}

#[test]
fn load_then_save_matches_the_old_editor() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("data/docs.json")).unwrap();
    assert!(cases.len() >= 30);
    let mut wrong = Vec::new();
    for case in &cases {
        let text = |key: &str| case[key].as_str().unwrap();
        let name = text("name");
        let got = (save(text("in")), save(text("out")));
        let same = got.0 == text("out") && got.1 == text("again");
        if same == DIFFERENT.iter().any(|d| d.0 == name) {
            wrong.push(format!(
                "{name}\n  old  {:?}\n  here {:?}\n  old again {:?}\n  here again {:?}",
                text("out"),
                got.0,
                text("again"),
                got.1
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
