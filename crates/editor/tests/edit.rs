//! `data/steps.json` holds documents, keys pressed in them and what the old editor then saved,
//! made by pressing the keys in the old editor itself. The rest tests what the old editor's
//! Markdown cannot show: undo, copy and paste, and highlights.

use hyperidle_editor::{Active, Clip, Editor, Format, Kind, Pos};
use serde_json::Value;

/// Step lists known not to end as in the old editor, with why.
const DIFFERENT: &[(&str, &str)] = &[
    (
        "undo twice",
        "old goes on to undo the loading of the document, leaving it empty",
    ),
    (
        "bar: quote in cells",
        "old selects the cells themselves and quotes inside one, which loses the table's Markdown",
    ),
];

/// The `n`th block that holds text, as the step lists count them.
fn block(editor: &Editor, n: usize) -> usize {
    let text = |i: &usize| editor.blocks()[*i].kind != Kind::Rule;
    (0..editor.blocks().len())
        .filter(text)
        .nth(n)
        .expect("no such block")
}

/// The list counts characters; the editor counts bytes.
fn pos(editor: &Editor, n: &Value, chars: &Value) -> Pos {
    let i = block(editor, n.as_u64().unwrap() as usize);
    let text = editor.blocks()[i].text();
    let offset = text
        .char_indices()
        .nth(chars.as_u64().unwrap() as usize)
        .map_or(text.len(), |c| c.0);
    Pos::new(i, offset)
}

/// False when the key moved the focus out of the editor, so what is typed next is lost.
fn press(editor: &mut Editor, key: &str) -> bool {
    match key {
        "Enter" => editor.enter(),
        "Shift+Enter" => editor.line_break(),
        "Backspace" => editor.backspace(),
        "Delete" => editor.delete(),
        "Tab" => return editor.tab(false),
        "Shift+Tab" => return editor.tab(true),
        "Meta+z" => editor.undo(),
        "Meta+Shift+z" => editor.redo(),
        other => panic!("key {other}"),
    }
    true
}

fn format(name: &str) -> Format {
    match name {
        "heading" => Format::Heading(2),
        "paragraph" => Format::Paragraph,
        "strike" => Format::Strike,
        "inline code" => Format::InlineCode,
        "numbered" => Format::Numbered,
        "list" => Format::List,
        "checklist" => Format::Checklist,
        "table" => Format::Table,
        "quote" => Format::Quote,
        "code" => Format::Code,
        "bold" => Format::Bold,
        "italic" => Format::Italic,
        other => panic!("format {other}"),
    }
}

fn pressed_name(active: Active) -> &'static str {
    match active {
        Active::Table => "table",
        Active::Checklist => "checklist",
        Active::List => "list",
        Active::Quote => "quote",
        Active::Code => "code",
        Active::Heading => "heading",
        Active::Bold => "bold",
        Active::Italic => "italic",
        Active::Link => "link",
    }
}

fn apply(editor: &mut Editor, step: &Value, clock: &mut f64) -> bool {
    match step[0].as_str().unwrap() {
        "at" => {
            let at = pos(editor, &step[1], &step[2]);
            editor.select(at, at);
        }
        "sel" => editor.select(
            pos(editor, &step[1], &step[2]),
            pos(editor, &step[3], &step[4]),
        ),
        "type" => {
            for c in step[1].as_str().unwrap().chars() {
                editor.type_text(&c.to_string());
            }
        }
        "key" => return press(editor, step[1].as_str().unwrap()),
        "format" => match step[1].as_str().unwrap() {
            "mention" => editor.mention(),
            name => editor.format(format(name)),
        },
        "check" => editor.check(step[1].as_u64().unwrap() as usize),
        "select_all" => editor.select_all(),
        "paste" => editor.paste(step[1].as_str().unwrap()),
        // The link box trims what is typed and closes on nothing.
        "link" => editor.set_link(step[1].as_str().unwrap().trim()),
        "line" => editor.append_line(),
        "wait" => *clock += step[1].as_f64().unwrap() / 1000.,
        // A row of the `/` menu, or with an `@` a name in the picker.
        "pick" => {
            let name = step[1].as_str().unwrap();
            match name.strip_prefix('@') {
                Some(name) => {
                    let head = editor.selection().head;
                    let text = editor.blocks()[head.block].text();
                    editor.take_mention(text[..head.offset].rfind('@').unwrap(), name);
                }
                None => editor.take_block(format(name)),
            }
        }
        other => panic!("step {other}"),
    }
    true
}

#[test]
fn editing_saves_what_the_old_editor_saves() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("data/steps.json")).unwrap();
    assert!(cases.len() >= 15);
    let mut wrong = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let mut editor = Editor::load(case["in"].as_str().unwrap());
        let mut clock = 0.;
        for step in case["steps"].as_array().unwrap() {
            editor.set_time(clock);
            if !apply(&mut editor, step, &mut clock) {
                break;
            }
        }
        let got = editor.save();
        let same = got == case["out"].as_str().unwrap();
        // Which format bar button shows pressed, where the case says.
        if let Some(pressed) = case.get("pressed") {
            let here = editor.active().map(pressed_name);
            if here != pressed.as_str() {
                wrong.push(format!(
                    "{name}: {} pressed old {pressed} here {here:?}",
                    case["steps"]
                ));
            }
        }
        if same == DIFFERENT.iter().any(|d| d.0 == name) {
            wrong.push(format!(
                "{name}: {:?} {}\n  old  {}\n  here {got:?}",
                case["in"].as_str().unwrap(),
                case["steps"],
                case["out"]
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

#[test]
fn undo_and_redo_cross_blocks() {
    let mut editor = Editor::load("# Head\n\n- one\n- two");
    let before = editor.save();
    editor.select(Pos::new(0, 2), Pos::new(2, 1));
    editor.type_text("X");
    let after = editor.save();
    assert_eq!(after, "# HeXwo");
    editor.undo();
    assert_eq!(editor.save(), before);
    editor.redo();
    assert_eq!(editor.save(), after);
}

#[test]
fn changes_half_a_second_apart_are_undone_one_by_one() {
    let mut editor = Editor::load("a");
    editor.select(Pos::new(0, 1), Pos::new(0, 1));
    editor.type_text("b");
    editor.set_time(1.0);
    editor.type_text("c");
    editor.undo();
    assert_eq!(editor.save(), "ab");
}

#[test]
fn copy_and_paste_keep_blocks_and_styles() {
    let mut editor = Editor::load("## Head\n\n- **one**\n- two\n\nend");
    editor.select(Pos::new(0, 0), Pos::new(2, 3));
    let (text, html) = editor.copy().unwrap();
    assert_eq!(text, "Head\n\n\n\n\n\none\n\n\n\ntwo");
    let mut other = Editor::load("");
    other.paste_clip(Clip {
        html: Some(&html),
        text: &text,
        ..Clip::default()
    });
    assert_eq!(other.save(), "## Head\n\n- **one**\n- two");
}

#[test]
fn pasted_lines_become_paragraphs_and_marks_typed_in_them_count() {
    let mut editor = Editor::load("ab");
    editor.select(Pos::new(0, 1), Pos::new(0, 1));
    editor.paste("1\r\n\r\n**2**");
    assert_eq!(editor.save(), "a1\n\n**2**b");
}

#[test]
fn a_highlight_stays_on_its_words() {
    let mut editor = Editor::load("say hello world\n\nnext");
    editor.mark(Pos::new(0, 4), Pos::new(0, 9));
    let words = |e: &Editor| {
        let (from, to) = e.marked()[0];
        e.blocks()[from.block].text()[from.offset..to.offset].to_owned()
    };
    editor.select(Pos::new(0, 0), Pos::new(0, 0));
    editor.type_text("I ");
    editor.enter();
    assert_eq!(words(&editor), "hello");
    editor.select(Pos::new(1, 6), Pos::new(1, 6));
    editor.type_text("--");
    assert_eq!(words(&editor), "he--llo");
    editor.select(Pos::new(0, 1), Pos::new(1, 0));
    editor.backspace();
    assert_eq!(words(&editor), "he--llo");
    editor.undo();
    assert_eq!(words(&editor), "he--llo");
}

#[test]
fn one_backspace_takes_a_whole_emoji() {
    let mut editor = Editor::load("a👩‍👩‍👧");
    let end = Pos::new(0, editor.blocks()[0].len());
    editor.select(end, end);
    editor.backspace();
    assert_eq!(editor.save(), "a");
}

#[test]
fn undo_gives_back_typed_shortcut_trigger_and_separates_actions() {
    // Each input-rule shortcut undoes back to its typed trigger, then to empty.
    for (typed, enter, after, after_undo1) in [
        ("# ", false, "# ", "\\# "),
        ("- ", false, "- ", "\\- "),
        ("[ ] ", false, "- [ ] ", "\\[ \\] "),
        ("**hi**", false, "**hi**", "\\*\\*hi\\*\\*"),
        ("---", false, "---", "\\---"),
        ("```js", true, "```js\n```", "\\`\\`\\`js"),
    ] {
        let mut e = Editor::load("");
        for c in typed.chars() {
            e.type_text(&c.to_string());
        }
        if enter {
            e.enter();
        }
        assert_eq!(e.save(), after, "shortcut {typed:?}");
        e.undo();
        assert_eq!(e.save(), after_undo1, "undo1 {typed:?}");
        e.undo();
        assert_eq!(e.save(), "", "undo2 {typed:?}");
    }

    // Separate actions (format, check, link, paste, tab, add_row) are one undo step each,
    // and no-op actions do not push phantom undo steps.
    let mut e = Editor::load("- [ ] one\n\n| A | B |\n|---|---|\n| c | d |");
    e.check(0);
    e.select(Pos::new(0, 0), Pos::new(0, 3));
    e.format(Format::Bold);
    e.set_link("https://a.com");
    e.select(Pos::new(4, 0), Pos::new(4, 1));
    assert!(e.tab(false)); // adds row
    let with_row = e.save();
    assert!(with_row.contains("|  |  |"));
    e.undo();
    assert!(!e.save().contains("|  |  |"));
    e.undo();
    assert!(!e.save().contains("https://a.com"));
    e.undo();
    assert!(!e.save().contains("**one**"));
    e.undo();
    assert!(e.save().starts_with("- [ ] one"));
    // Another undo stops at the loaded state rather than emptying the document.
    let initial = e.save();
    e.undo();
    assert_eq!(e.save(), initial);
}

#[test]
fn fuzz_found_edge_cases_never_panic() {
    // Out-of-bounds / non-char-boundary step clamps cleanly.
    let e = Editor::load("é");
    assert_eq!(e.step(Pos::new(99, 1), true, false), Pos::new(0, 2));
    assert_eq!(e.step(Pos::new(0, 1), false, true), Pos::new(0, 0));

    // Multibyte whitespace before URL does not slice mid-char.
    let mut e = Editor::load("");
    e.type_text("a\u{a0}http://x.com");
    e.type_text(" ");
    assert!(e.save().contains("<http://x.com>"));

    // Whole-table selection replaced by typing.
    let mut e = Editor::load("| A | B |\n|---|---|\n| c | d |");
    e.select(Pos::new(0, 0), Pos::new(3, 1));
    e.type_text("z");
    assert!(e.save().contains("|  | z |"));

    // Wrapping blocks across different depths (table cell + paragraph) then lifting.
    let mut e = Editor::load("| A |\n|---|\n| b |\n\nc");
    e.select(Pos::new(1, 0), Pos::new(2, 1));
    e.format(Format::List);
    e.select(Pos::new(2, 0), Pos::new(2, 0));
    let _ = e.tab(true);
    let _ = e.save();
}

#[test]
fn every_format_button_is_one_undo_step_and_noops_push_none() {
    let buttons: &[fn(&mut Editor)] = &[
        |e| e.format(Format::Heading(2)),
        |e| e.format(Format::List),
        |e| e.format(Format::Checklist),
        |e| e.format(Format::Table),
        |e| e.format(Format::Quote),
        |e| e.format(Format::Code),
        |e| e.format(Format::Bold),
        |e| e.format(Format::Italic),
        |e| e.mention(),
        |e| e.set_link("https://a.com"),
        |e| e.append_line(),
    ];
    for doc in ["hello world", "- a\n- b", "> q\n\nafter", "```\nab\n```"] {
        for (i, act) in buttons.iter().enumerate() {
            let mut e = Editor::load(doc);
            e.select(Pos::new(0, 0), Pos::new(0, 0));
            e.type_text("Z");
            e.set_time(2.0);
            let after_prior = e.save();
            e.select_all();
            let before_blocks = e.blocks().to_vec();
            act(&mut e);
            let after = e.save();
            if e.blocks() != before_blocks {
                e.undo();
                assert_eq!(e.save(), after_prior, "undo button {i} on {doc:?}");
                e.redo();
                assert_eq!(e.save(), after, "redo button {i} on {doc:?}");
            } else {
                // No-op must not push a phantom undo step: one undo reverts the prior "Z".
                e.undo();
                assert_eq!(
                    e.save(),
                    Editor::load(doc).save(),
                    "noop button {i} on {doc:?}"
                );
            }
        }
    }
}

#[test]
fn the_whole_text_replaced_is_one_step_to_undo_with_the_caret_at_the_end() {
    let mut editor = Editor::load("one\n\ntwo");
    editor.select(Pos::new(0, 3), Pos::new(0, 3));
    editor.type_text("!");
    editor.replace_all("new\n\ntext");
    assert_eq!(editor.save(), "new\n\ntext");
    assert_eq!(editor.selection().head, Pos::new(1, 4));
    editor.undo();
    assert_eq!(editor.save(), "one!\n\ntwo");
    editor.redo();
    assert_eq!(editor.save(), "new\n\ntext");
}
