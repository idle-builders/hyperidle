//! `data/paste.json` holds documents, what was on the clipboard and what the old editor then
//! saved (and what it put on the clipboard when copying), made by the old editor itself.

use hyperidle_editor::{Clip, Editor, Kind, Pos};
use serde_json::Value;

fn texts(editor: &Editor) -> Vec<usize> {
    (0..editor.blocks().len())
        .filter(|&i| editor.blocks()[i].kind != Kind::Rule)
        .collect()
}

/// The old editor counts UTF-16 units.
fn pos(editor: &Editor, at: &Value) -> Pos {
    let i = texts(editor)[at[0].as_u64().unwrap() as usize];
    let text = editor.blocks()[i].text();
    let mut units = at[1].as_u64().unwrap() as usize;
    let offset = text.char_indices().find(|(_, c)| {
        let done = units == 0;
        units = units.saturating_sub(c.len_utf16());
        done
    });
    Pos::new(i, offset.map_or(text.len(), |c| c.0))
}

fn spot(editor: &Editor, p: Pos) -> (i64, i64) {
    match texts(editor).iter().position(|&i| i == p.block) {
        Some(n) => {
            let text = editor.blocks()[p.block].text();
            (n as i64, text[..p.offset].encode_utf16().count() as i64)
        }
        None => (-1, 0),
    }
}

/// What a case ends with, and how it is not as the old editor.
fn run(case: &Value) -> Option<String> {
    let mut editor = Editor::load(case["in"].as_str().unwrap());
    if case["all"] == true {
        editor.select_all();
    } else if case["at"].is_array() {
        let from = pos(&editor, &case["at"]);
        let to = if case["to"].is_array() {
            pos(&editor, &case["to"])
        } else {
            from
        };
        editor.select(from, to);
    }
    if case["copy"].is_string() {
        let copied = if case["copy"] == "cut" {
            editor.cut()
        } else {
            editor.copy()
        };
        let (text, html) = copied.unwrap_or_default();
        if text != case["text"].as_str().unwrap() || html != case["html"].as_str().unwrap() {
            return Some(format!("copy {text:?} {html}"));
        }
        if case["copy"] == "cut" {
            if editor.save() != case["out"].as_str().unwrap() {
                return Some(format!("cut left {:?}", editor.save()));
            }
        }
        return None;
    }
    let before = editor.save();
    editor.paste_clip(Clip {
        html: case["html"].as_str(),
        text: case["text"].as_str().unwrap_or(""),
        vscode: case["vscode"].as_str(),
        plain: case["plain"] == true,
    });
    let out = editor.save();
    if out != case["out"].as_str().unwrap() {
        return Some(format!("saved {out:?}"));
    }
    let sel = editor.selection();
    let (a, b) = (spot(&editor, sel.start()), spot(&editor, sel.end()));
    let old: Vec<i64> = case["sel"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    // The old editor's selection of table cells is not one of text.
    if old[0] >= 0 && [a.0, a.1, b.0, b.1] != old[..] {
        return Some(format!("caret {:?}", [a.0, a.1, b.0, b.1]));
    }
    editor.undo();
    (case["undone"] == true && editor.save() != before).then(|| format!("undo {:?}", editor.save()))
}

#[test]
fn pasting_and_copying_end_as_in_the_old_editor() {
    let path = std::env::var("PASTE_CASES").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/paste.json").to_owned()
    });
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(!cases.is_empty());
    let failed: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str().unwrap_or("");
            assert!(c["error"].is_null(), "{name} failed to record");
            let why = run(c)?;
            Some(format!(
                "{name} in {:?} at {} {} <- {}{}\n  old {} {}\n  new {why}",
                c["in"].as_str().unwrap(),
                c["at"],
                c["to"],
                if c["copy"].is_string() { "copy" } else { "" },
                c["html"].as_str().or(c["text"].as_str()).unwrap_or(""),
                c["out"],
                c["sel"],
            ))
        })
        .collect();
    let shown = std::env::var("PASTE_SHOW")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20);
    assert!(
        failed.is_empty(),
        "{} of {} differ:\n{}",
        failed.len(),
        cases.len(),
        failed
            .iter()
            .take(shown)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Broken and endless HTML ends somewhere: no panic, no stack overflow.
#[test]
fn broken_and_deep_html_is_survived() {
    let deep =
        ["<div>", "<ul><li>", "<blockquote>", "<b><i>"].map(|open| open.repeat(10_000) + "x");
    let broken = [
        "<",
        "</",
        "<!",
        "<a href='",
        "&#99999999999;",
        "&#x0;",
        "\0<p>\0</p>",
        "<p>\u{1}\u{feff}\u{202e}שלום</p>",
        "<table><li></table></ul></p>",
        "<pre></pre><ul></ul><table></table>",
        "<td>x</td>",
        "<svg><p>x</svg>",
        "é<é a=é>é",
    ];
    let docs = ["", "abc", "- a", "| a |\n| --- |\n| b |", "```\nx\n```"];
    let paste = |doc: &str, html: &str| {
        let mut editor = Editor::load(doc);
        editor.paste_clip(Clip {
            html: Some(html),
            text: html,
            ..Clip::default()
        });
        editor.save();
    };
    for html in broken {
        docs.iter().for_each(|doc| paste(doc, html));
    }
    deep.iter().for_each(|html| paste("abc", html));
}

#[test]
fn empty_tables_can_replace_a_quote_or_land_inside_a_cell() {
    for doc in ["> abc", "| abc | def |\n| --- | --- |\n| ghi | jkl |"] {
        let mut editor = Editor::load(doc);
        editor.select_all();
        editor.paste_clip(Clip {
            html: Some("</b><table><b></b></table>"),
            ..Clip::default()
        });
        editor.copy();
        let mut editor = Editor::load(doc);
        editor.paste_clip(Clip {
            html: Some("<blockquote><table>"),
            ..Clip::default()
        });
        editor.select_all();
        editor.cut();
    }
}

#[test]
fn paste_and_undo_keep_the_comment_on_its_words() {
    let mut editor = Editor::load("comment here");
    editor.mark(Pos::new(0, 8), Pos::new(0, 12));
    editor.paste_clip(Clip {
        html: Some("<p>one</p><p><b>two</b></p>"),
        ..Clip::default()
    });
    for step in 0..3 {
        let (from, to) = editor.marked()[0];
        assert_eq!(from.block, to.block);
        assert_eq!(
            &editor.blocks()[from.block].text()[from.offset..to.offset],
            "here"
        );
        if step == 0 {
            editor.undo();
        } else {
            editor.redo();
        }
    }
}
