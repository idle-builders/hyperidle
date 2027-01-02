//! The merge of two edits tells by itself what is in a code block; it must say the same as our
//! own reader.

use hyperidle_editor::{Editor, Kind, merge};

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

/// Two people change two cells of one row, in whatever form and place it is written: the editor
/// must read both changes, and nothing else changed.
#[test]
fn two_cells_of_a_row_both_stay() {
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % n as u64) as usize
    };
    let parts = [
        "a|b",
        "|a|b|",
        "|a|",
        "a|b|c",
        "---|---",
        "|-|-|",
        ":-|-:",
        "|-|",
        "word",
        "",
        "",
        "- a|b",
        "1. x",
        "  a|b",
        "    a|b",
        "> a|b",
        "> -|-",
        "# x",
        "a\\|b|c",
        "a|C:\\",
        "|a|b\\|",
        "```",
        "~~~",
        "  -|-",
        "  ---|---",
        "|",
        "||",
        "- | a | b |",
        "> - | a | b |",
        ">   -|-",
        "---",
    ];
    let rows = [
        "A|B",
        "|A|B|",
        "| A | B |",
        "|A|B",
        "A|B|",
        "A|B|c",
        "A|B|C:\\",
        "x\\|y|A|B",
        "#1|A|B",
        "A||B",
        "**A**|`B`",
        "A",
        "-|A|B",
    ];
    let befores = [
        "", "", "", "  ", "> ", "> - ", "- ", ">   ", "1. ", "   ", "    ",
    ];
    let (mut seen, mut wrong) = (0, Vec::new());
    for _ in 0..50_000 {
        let mut lines: Vec<String> = (0..next(5))
            .map(|_| parts[next(parts.len())].into())
            .collect();
        let before = befores[next(befores.len())];
        let (head, under) = [("h|i", "-|-"), ("|h|i|", "|-|-|"), ("h|i|j", "-|:-|-")][next(3)];
        // Behind a list's mark its other lines stand in by as much.
        let inner = before.replace("- ", "  ").replace("1. ", "   ");
        lines.extend([format!("{before}{head}"), format!("{inner}{under}")]);
        for _ in 0..next(3) {
            lines.push(format!("{inner}{}", ["a|b", "|a|b|", "x"][next(3)]));
        }
        lines.push(format!("{inner}{}", rows[next(rows.len())]));
        lines.extend((0..next(3)).map(|_| parts[next(parts.len())].to_owned()));
        let base = lines.join("\n");
        let editor = Editor::load(&base);
        let cell = |word: &str| editor.blocks().iter().any(|b| b.text() == word);
        if !cell("A") || !cell("B") {
            continue;
        }
        seen += 1;
        let (one, other) = (base.replace('A', "X"), base.replace('B', "Y"));
        let both = Editor::load(&one.replace('B', "Y")).save();
        for (mine, theirs) in [(&one, &other), (&other, &one)] {
            let merged = merge::lines(&base, mine, theirs);
            if Editor::load(&merged).save() != both {
                wrong.push((base.clone(), merged));
            }
        }
    }
    wrong.sort_by_key(|w| w.0.len());
    assert!(seen > 10_000, "{seen}");
    assert!(
        wrong.is_empty(),
        "{} of {seen} {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(12)]
    );
}

/// One changes a word and the text's shape, the other a word in another line: no new word may
/// go. An old one may come back only where lines became a table by chance.
#[test]
fn a_new_word_never_goes() {
    let mut random = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % n as u64) as usize
    };
    let words = [
        "apple", "bread", "chair", "dance", "eagle", "flute", "grape", "house", "igloo", "jelly",
        "knife", "lemon", "mango", "night", "ocean", "piano", "queen", "river", "sugar", "tiger",
        "uncle", "voice",
    ];
    let shapes = [
        "W",
        "W",
        "W W W",
        "- W",
        "  - W",
        "1. W",
        "> W",
        "# W",
        "",
        "",
        "",
        "```",
        "    W",
        "W|W",
        "|W|W|",
        "| W | W |",
        "-|-",
        "|---|---|",
        "- [ ] W",
        "  W",
        "W | W | W",
    ];
    let (mut seen, mut back, mut wrong) = (0, 0, Vec::new());
    for _ in 0..50_000 {
        let mut left = words.to_vec();
        let mut lines: Vec<String> = Vec::new();
        for _ in 0..3 + next(6) {
            let mut line = shapes[next(shapes.len())].to_owned();
            while line.contains('W') && !left.is_empty() {
                let word = left.swap_remove(next(left.len()));
                line = line.replacen('W', word, 1);
            }
            lines.push(line);
        }
        let worded: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].contains(|c: char| c.is_ascii_alphabetic()))
            .collect();
        if worded.len() < 2 {
            continue;
        }
        let (i, j) = (worded[next(worded.len())], worded[next(worded.len())]);
        if i == j {
            continue;
        }
        let word = |line: &str| {
            let mut all = line.split(|c: char| !c.is_ascii_alphabetic());
            all.find(|w| !w.is_empty()).unwrap_or("").to_owned()
        };
        let (old_one, old_other) = (word(&lines[i]), word(&lines[j]));
        let mut one = lines.clone();
        one[i] = one[i].replacen(&old_one, "Xaver", 1);
        let blanks: Vec<usize> = (0..one.len()).filter(|&k| one[k].is_empty()).collect();
        match next(6) {
            0 if !blanks.is_empty() => {
                one.remove(blanks[next(blanks.len())]);
            }
            1 => one.insert(next(one.len() + 1), String::new()),
            2 => one.iter_mut().for_each(|l| l.push('\r')),
            3 => {
                let at = next(one.len());
                // In code that would be a change of the other's line.
                if at != j {
                    one[at] = format!("  {}", one[at]);
                }
            }
            4 => one.insert(next(one.len() + 1), "added".to_owned()),
            _ => {}
        }
        let mut other = lines.clone();
        other[j] = other[j].replacen(&old_other, "Yvonne", 1);
        let [base, one, other] = [lines, one, other].map(|l| l.join("\n"));
        seen += 1;
        for (mine, theirs) in [(&one, &other), (&other, &one)] {
            let merged = merge::lines(&base, mine, theirs);
            let good = merged.contains("Xaver") && merged.contains("Yvonne");
            let old = merged.contains(&old_one) || merged.contains(&old_other);
            let twice = ["Xaver", "Yvonne"]
                .iter()
                .any(|w| merged.matches(w).count() > 1);
            back += usize::from(good && (old || twice));
            if !good {
                wrong.push((base.clone(), mine.clone(), theirs.clone(), merged));
            }
        }
    }
    wrong.sort_by_key(|w| w.0.len());
    assert!(
        wrong.is_empty(),
        "{} of {seen} {:#?}",
        wrong.len(),
        wrong[0]
    );
    assert!(back * 10_000 < seen, "{back} of {seen}");
}
