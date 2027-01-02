//! The merge of two edits tells by itself what is in a code block; it must say the same as our
//! own reader.

use hyperidle_domain::merge;
use hyperidle_editor::{Editor, Kind};

#[test]
fn the_merge_knows_code_blocks_as_the_reader_does() {
    let parts = [
        "```",
        "~~~",
        "````",
        "~~~~",
        "``",
        "```rs",
        "``` x `y`",
        "  ```",
        "   ```",
        "    ```",
        "    ~~~",
        "> ```",
        "> ~~~",
        ">   ```",
        "- ```",
        "* ~~~",
        "- - ```",
        "> - ```",
        "1. ```",
        "1234567890. ```",
        "x",
        "> x",
        "- x",
        "10. x",
        "  x",
        "> ",
        "",
    ];
    let mut state: u64 = 88_172_645_463_325_252;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let table = ["", "| H | I |", "| --- | --- |", "| A | B |"];
    let (mut in_code, mut in_table) = (0, 0);
    for _ in 0..100_000 {
        let mut lines: Vec<&str> = (0..=next(5)).map(|_| parts[next(parts.len())]).collect();
        lines.extend(table);
        lines.extend([&[][..], &["", "x"], &["```"], &["~~~"]][next(4)]);
        let base = lines.join("\n");
        let editor = Editor::load(&base);
        // Only what the editor itself would write.
        if editor.save().trim_end() != base.trim_end() {
            continue;
        }
        let row = |text: &str| text == "A" || text.contains("| A |");
        let Some(block) = editor.blocks().iter().find(|b| row(&b.text())) else {
            continue;
        };
        let code = matches!(block.kind, Kind::Code(_));
        *if code { &mut in_code } else { &mut in_table } += 1;
        let (mine, theirs) = (
            base.replace("| A |", "| X |"),
            base.replace("| B |", "| Y |"),
        );
        let merged = merge::lines(&base, &mine, &theirs);
        assert_eq!(merged.contains("| X | Y |"), !code, "{base}");
    }
    assert!(in_code > 1000 && in_table > 1000, "{in_code} {in_table}");
}

/// Rows get a `|` at both ends and as many cells as their header; that must change nothing of
/// what the editor reads.
#[test]
fn rows_made_whole_say_the_same() {
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % n as u64) as usize
    };
    let parts = [
        "A|B",
        "a | b",
        "|a|b|",
        "|a|",
        "a|b|",
        "|a|b",
        "a|b|c",
        "---|---",
        "-|-",
        "|-|-|",
        ":-|-:",
        "|-|",
        "--- | ---",
        "- | -",
        "word",
        "",
        "- a|b",
        "1. a|b",
        "  a|b",
        "    a|b",
        "> a|b",
        "> -|-",
        "> |a|b|",
        "# a|b",
        "a\\|b|c",
        "a\\\\|b",
        "|a|b\\|",
        "`a|b`",
        "```",
        "~~~",
        "  -|-",
        "- A|B",
        "  ---|---",
        "**a|b**|c",
        "|",
        "||",
        "a|",
        "|a",
        "---",
        "<b>a</b>|b",
        "> - A|B",
        ">   -|-",
        ">   a|b",
    ];
    let mut wrong = Vec::new();
    for _ in 0..50_000 {
        let lines: Vec<&str> = (0..2 + next(5)).map(|_| parts[next(parts.len())]).collect();
        let base = format!("{}\n\nend", lines.join("\n"));
        let (mine, theirs) = (format!("{base} x"), format!("start\n\n{base}"));
        let both = format!("start\n\n{base} x");
        let merged = merge::lines(&base, &mine, &theirs);
        if Editor::load(&merged).save() != Editor::load(&both).save() {
            wrong.push((base, merged));
        }
    }
    wrong.sort_by_key(|w| w.0.len());
    assert!(wrong.is_empty(), "{} {:#?}", wrong.len(), wrong[0]);
}
