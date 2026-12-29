//! `data/steps.json` holds documents, keys pressed in them and what the old editor then saved,
//! made by pressing the keys in the old editor itself. The rest tests what the old editor's
//! Markdown cannot show: undo, copy and paste, and highlights.

use hyperidle_editor::{Active, Chord, Clip, Editor, Format, Hold, Kind, Pos};
use serde_json::{Value, json};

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

/// The place one word or, with `line`, the whole line away, where ⌥⌫ and ⌘⌫ cut to.
fn cut_to(editor: &Editor, forward: bool, line: bool) -> Pos {
    let head = editor.selection().head;
    let text = editor.blocks()[head.block].text();
    if !line {
        return editor.step(head, forward, true);
    }
    let start = text[..head.offset].rfind('\n').map_or(0, |n| n + 1);
    // At a line's start only the break before it goes.
    let start = if start == head.offset {
        start.saturating_sub(1)
    } else {
        start
    };
    Pos::new(head.block, start)
}

/// ⌥⌫, ⌥⌦ and ⌘⌫, as the field does them.
fn cut(editor: &mut Editor, forward: bool, line: bool) {
    let sel = editor.selection();
    let to = cut_to(editor, forward, line);
    if sel.is_empty() && to.block == sel.head.block && to.offset != sel.head.offset {
        editor.kill(to);
    } else {
        let chord = if line { Chord::Command } else { Chord::Other };
        if forward {
            editor.delete_with(chord)
        } else {
            editor.backspace_with(chord)
        }
    }
}

/// An arrow key, without the window: Up and Down go to the block beside, at the same letter.
fn arrow(editor: &mut Editor, key: &str, extend: bool) {
    let forward = matches!(key, "ArrowRight" | "ArrowDown");
    let vertical = matches!(key, "ArrowUp" | "ArrowDown");
    let sel = editor.selection();
    // A picked piece and the gap know no extending.
    let extend = extend && sel.hold == Hold::Text;
    let left = !extend
        && if vertical {
            editor.leave(forward, true)
        } else {
            editor.arrow(forward)
        };
    if left {
        return;
    }
    let below = editor.blocks()[sel.head.block].table().and_then(|_| {
        let cells: Vec<usize> = (0..editor.blocks().len())
            .filter(|&i| editor.blocks()[i].table() == editor.blocks()[sel.head.block].table())
            .collect();
        let row = |i: usize| {
            let path = &editor.blocks()[i].path;
            path.iter()
                .find(|f| matches!(f, hyperidle_editor::Frame::Row(_)))
                .map(|f| f.id())
        };
        let width = cells.iter().filter(|&&i| row(i) == row(cells[0])).count();
        let at = cells.iter().position(|&i| i == sel.head.block)?;
        let at = if forward {
            Some(at + width)
        } else {
            at.checked_sub(width)
        };
        let outside = if forward {
            cells[cells.len() - 1] + 1
        } else {
            cells[0].saturating_sub(1)
        };
        Some(at.and_then(|at| cells.get(at).copied()).unwrap_or(outside))
    });
    let to = if let Some(cell) = below.filter(|_| vertical) {
        Pos::new(cell, sel.head.offset.min(editor.blocks()[cell].len()))
    } else if vertical {
        let next = if forward {
            sel.head.block + 1
        } else {
            sel.head.block.saturating_sub(1)
        };
        let next = next.min(editor.blocks().len() - 1);
        let offset = sel.head.offset.min(editor.blocks()[next].len());
        Pos::new(next, offset)
    } else if !extend && !sel.is_empty() {
        if forward { sel.end() } else { sel.start() }
    } else {
        editor.step(sel.head, forward, false)
    };
    let anchor = if extend { sel.anchor } else { to };
    editor.select(anchor, to);
}

/// False when the key moved the focus out of the editor, so what is typed next is lost.
fn press(editor: &mut Editor, key: &str) -> bool {
    match key {
        "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" => arrow(editor, key, false),
        "Shift+ArrowLeft" => arrow(editor, "ArrowLeft", true),
        "Shift+ArrowRight" => arrow(editor, "ArrowRight", true),
        "Shift+ArrowUp" => arrow(editor, "ArrowUp", true),
        "Shift+ArrowDown" => arrow(editor, "ArrowDown", true),
        "Escape" => {}
        "Meta+Enter" => editor.line_break(),
        "Meta+a" => editor.select_all(),
        "Meta+b" => editor.format(Format::Bold),
        "Meta+Shift+b" => editor.quote_key(),
        "Meta+Shift+8" => editor.format(Format::List),
        "Meta+Alt+2" => editor.format(Format::Heading(2)),
        "Control+h" => editor.backspace_with(Chord::Other),
        "Control+d" => editor.delete_with(Chord::Other),
        "Control+t" => editor.transpose(),
        "Control+y" => editor.yank(),
        "Control+k" | "Control+w" | "Control+u" => {}
        "Alt+Backspace" | "Control+Alt+Backspace" => cut(editor, false, false),
        "Alt+Delete" => cut(editor, true, false),
        "Meta+Backspace" => cut(editor, false, true),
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

fn apply(
    editor: &mut Editor,
    step: &Value,
    clock: &mut f64,
    clip: &mut Option<(String, String)>,
) -> bool {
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
        // A click, or a ⌘ click.
        "press" => {
            let kind = step[1].as_str().unwrap();
            let n = step[2].as_u64().unwrap() as usize;
            let Some(i) = piece(editor, kind, n) else {
                return true;
            };
            let meta = step.get(4).is_some_and(|m| m == "Meta");
            match step[3].as_str().unwrap() {
                // A plain click in words puts the caret where it landed.
                "on" if kind == "rule" || meta => editor.pick(i),
                "on" | "before" => return false,
                // Above the first piece is outside the document.
                "above" if i == 0 => return false,
                // Where the caret goes otherwise, and near a quote, depends on the drawing.
                beside => {
                    let quoted = editor.blocks()[i]
                        .path
                        .iter()
                        .any(|f| matches!(f, hyperidle_editor::Frame::Quote(_)));
                    return !quoted && editor.press_beside(i, beside == "below");
                }
            }
        }
        "clip" => {
            let copied = if step[1] == "cut" {
                editor.cut()
            } else {
                editor.copy()
            };
            *clip = copied;
        }
        other => panic!("step {other}"),
    }
    true
}

/// The block a press names: the `n`th rule, the first block of the `n`th table or quote, or the
/// `n`th line.
fn piece(editor: &Editor, kind: &str, n: usize) -> Option<usize> {
    let blocks = editor.blocks();
    let mut seen = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let id = match kind {
            "rule" => (block.kind == Kind::Rule).then_some(i as u32),
            "p" => (block.kind != Kind::Rule).then_some(i as u32),
            "table" => block.table(),
            _ => block
                .path
                .iter()
                .find(|f| matches!(f, hyperidle_editor::Frame::Quote(_)))
                .map(|f| f.id()),
        };
        if let Some(id) = id
            && seen.last().is_none_or(|&(_, last)| last != id)
        {
            seen.push((i, id));
        }
    }
    seen.get(n).map(|s| s.0)
}

/// The selection as the recorder writes it, with blocks of text and rules counted together.
fn selected(editor: &Editor) -> Value {
    let sel = editor.selection();
    let i = sel.head.block;
    let block = &editor.blocks()[i];
    match sel.hold {
        Hold::Gap { depth, after } => json!(["gap", i + usize::from(after), depth]),
        Hold::Node(depth) => {
            let name = match block.path.get(depth) {
                Some(hyperidle_editor::Frame::Quote(_)) => "blockquote",
                Some(hyperidle_editor::Frame::Item { .. }) => "listItem",
                Some(other) => panic!("picked {other:?}"),
                None => match block.kind {
                    Kind::Rule => "horizontalRule",
                    Kind::Heading(_) => "heading",
                    Kind::Code(_) => "codeBlock",
                    Kind::Paragraph => "paragraph",
                },
            };
            json!(["node", name, i])
        }
        Hold::Cells => json!(["cells"]),
        Hold::Text => {
            let at = |p: Pos| {
                let text = editor.blocks()[p.block].text();
                json!([p.block, text[..p.offset].chars().count()])
            };
            json!(["text", at(sel.anchor), at(sel.head)])
        }
    }
}

#[test]
fn editing_saves_what_the_old_editor_saves() {
    // STEP_CASES=<file> runs another recording.
    let file = std::env::var("STEP_CASES").ok();
    let recorded = match &file {
        Some(file) => std::fs::read_to_string(file).unwrap(),
        None => include_str!("data/steps.json").to_owned(),
    };
    let cases: Vec<Value> = serde_json::from_str(&recorded).unwrap();
    assert!(cases.len() >= 15);
    let mut wrong = Vec::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        // The Mac's caret keys are the window's, which runs these (`field_tests.rs`).
        // Picked cells are made with the mouse and the window's arrows, so they are too.
        if name.starts_with("text: keys ") || name.starts_with("cells: ") {
            continue;
        }
        let mut editor = Editor::load(if file.is_some() { "zz" } else { "" });
        // Another recording starts each case with this word killed, as the recorder does.
        if file.is_some() {
            let end = Pos::new(0, 2);
            editor.select(end, end);
            cut(&mut editor, false, false);
        }
        editor.open(case["in"].as_str().unwrap());
        let mut clock = 0.;
        let mut clip = None;
        let steps = case["steps"].as_array().unwrap();
        let lines = editor
            .blocks()
            .iter()
            .filter(|b| b.kind != Kind::Rule)
            .count() as u64;
        if steps[0][0] == "at" && steps[0][1].as_u64().unwrap() >= lines {
            eprintln!("GONE {name}");
            continue;
        }
        // A drag depends on where the words are drawn: the field's tests make them.
        if steps.iter().any(|s| s[0] == "drag") {
            continue;
        }
        let mut drawn = false;
        // ↑ or ↓ moved by the letters here: only the block can be compared.
        let mut moved = false;
        for step in steps {
            editor.set_time(clock);
            let vertical = step[0] == "key" && step[1].as_str().unwrap().ends_with("Up")
                || step[1].as_str().is_some_and(|k| k.ends_with("ArrowDown"));
            moved |= vertical && editor.selection().hold == Hold::Text;
            if !apply(&mut editor, step, &mut clock, &mut clip) {
                drawn = step[0] == "press";
                break;
            }
        }
        if drawn {
            eprintln!("DRAWN {name}");
            continue;
        }
        let got = editor.save();
        let mut same = got == case["out"].as_str().unwrap();
        // Where the selection is, where the case says. A table picked whole is its cells.
        if let Some(sel) = case.get("sel")
            && !["all", "cells"].contains(&sel[0].as_str().unwrap())
        {
            let mut here = selected(&editor);
            if moved && here[0] == "text" && sel[0] == "text" {
                here[1][1] = sel[1][1].clone();
                here[2][1] = sel[2][1].clone();
            }
            if here != *sel {
                same = false;
                wrong.push(format!(
                    "{name}: {} selection old {sel} here {here}",
                    case["steps"]
                ));
            }
        }
        if let Some(copied) = case.get("copied") {
            let (text, html) = clip.clone().unwrap_or_default();
            if json!([text, html]) != *copied {
                wrong.push(format!(
                    "{name}: copied old {copied} here [{text:?},{html:?}]"
                ));
            }
        }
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

#[test]
fn delete_keeps_the_next_block_when_it_can_move_into_a_quote_or_out_of_a_list() {
    for (before, word, after) in [
        ("> a\n\n> b", false, "> a\n>\n> b"),
        ("> a\n\n- b", true, "> a\n>\n> - b"),
        ("a\n\n- b", false, "a\n\nb"),
        ("- a\n- b", true, "- a\n\n  b"),
        ("- a\n- b", false, "- ab"),
        ("- a\n\n1. b", true, "- a\n- b"),
    ] {
        let mut e = Editor::load(before);
        let at = Pos::new(0, 1);
        e.select(at, at);
        e.delete_with(if word { Chord::Other } else { Chord::Plain });
        assert_eq!(e.save(), after);
        assert_eq!(e.selection().head, at);
        e.undo();
        assert_eq!(e.save(), Editor::load(before).save());
    }
}

#[test]
fn a_cut_at_a_wrapped_line_never_splits_the_letter_before_it() {
    let mut e = Editor::load("a😀b");
    let at = Pos::new(0, 5);
    e.select(at, at);
    e.kill(Pos::new(0, 4));
    assert_eq!(e.save(), "ab");
    e.yank();
    assert_eq!(e.save(), "a😀b");
}

#[test]
fn pasting_html_over_a_rule_and_at_a_gap() {
    for (gap, html, expected) in [
        (false, "<p><strong>Bold</strong></p>", "**Bold**\n\nab"),
        (
            true,
            "<p><strong>Bold</strong></p>",
            "**Bold**\n\n---\n\nab",
        ),
        (false, "<img src='data:image/png;base64,'>", "ab"),
        (true, "<img src='data:image/png;base64,'>", "---\n\nab"),
    ] {
        let mut e = Editor::load("---\n\nab");
        e.pick(0);
        if gap {
            e.arrow(false);
        }
        e.paste_clip(Clip {
            html: Some(html),
            ..Default::default()
        });
        assert_eq!(e.save(), expected);
        if gap && html.starts_with("<img") {
            assert!(matches!(e.selection().hold, Hold::Gap { .. }));
        }
    }
}

#[test]
fn yank_replaces_a_rule_inside_its_quote_or_list_item() {
    for (before, after) in [
        ("> ---\n\n## h", "> zz\n\n## h"),
        ("- a\n\n  ---\n\n- b", "- a\n\n  zz\n\n- b"),
    ] {
        let mut e = Editor::load("zz");
        let at = Pos::new(0, 2);
        e.select(at, at);
        e.kill(Pos::new(0, 0));
        e.open(before);
        e.pick(
            e.blocks()
                .iter()
                .position(|b| b.kind == Kind::Rule)
                .unwrap(),
        );
        e.yank();
        assert_eq!(e.save(), after);
    }
}
