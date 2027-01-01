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
