//! A colleague's changes taken into the open editor: chosen cases, then two random edits of random
//! documents. `TAKE_IN_ROUNDS` and `TAKE_IN_SEED` run the random ones longer and elsewhere.

use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::rc::Rc;

use hyperidle_editor::{Clip, Editor, Format, Frame, Hold, Kind, ListKind, Pos};

/// The block that holds `word`, and where it starts there.
fn find(editor: &Editor, word: &str) -> Pos {
    let found = editor
        .blocks()
        .iter()
        .enumerate()
        .find_map(|(i, b)| b.text().find(word).map(|at| Pos::new(i, at)));
    found.unwrap_or_else(|| panic!("no {word:?} in {:?}", editor.save()))
}

fn put(editor: &mut Editor, after: &str, text: &str) {
    let mut at = find(editor, after);
    at.offset += after.len();
    editor.select(at, at);
    editor.type_text(text);
}

/// The text from the base's `before` characters to the caret.
fn before_caret(editor: &Editor) -> String {
    let head = editor.selection().head;
    editor.blocks()[head.block].text()[..head.offset].to_owned()
}

#[test]
fn their_changes_come_in_beside_mine() {
    for (base, mine, theirs, result) in [
        // Different blocks, also side by side.
        (
            "one\n\ntwo",
            ("one", " mine"),
            "one\n\ntwo theirs",
            "one mine\n\ntwo theirs",
        ),
        // The same block: mine.
        (
            "one two",
            ("one", " mine"),
            "one two theirs",
            "one mine two",
        ),
        // Both lists are added to, and stay one list each.
        ("- a\n- b", ("a", "x"), "- a\n- b\n- c", "- ax\n- b\n- c"),
        ("1. a\n2. b", ("b", "x"), "3. a\n4. b", "3. a\n4. bx"),
        // A list they split stays split.
        (
            "- a\n- b\n- c",
            ("c", "x"),
            "- a\n\nmid\n\n- b\n- c",
            "- a\n\nmid\n\n- b\n- cx",
        ),
        // A list they joined is one again.
        ("- a\n\nmid\n\n- b", ("b", "x"), "- a\n- b", "- a\n- bx"),
        // A tick and another item's words.
        (
            "- [ ] a\n- [ ] b",
            ("b", "x"),
            "- [x] a\n- [ ] b",
            "- [x] a\n- [ ] bx",
        ),
        // Nesting on their side, words on mine.
        (
            "- a\n- b\n\nend",
            ("end", "x"),
            "- a\n  - b\n\nend",
            "- a\n  - b\n\nendx",
        ),
        // One side nests, the other ticks.
        (
            "- [ ] a\n\n  - [ ] b\n\nend",
            ("end", "x"),
            "- [ ] a\n\n  - [x] b\n\nend",
            "- [ ] a\n\n  - [x] b\n\nendx",
        ),
        // Code, a rule and a link.
        (
            "```\nlet a\n```\n\n---\n\n[here](http://a.b)",
            ("let a", " = 1"),
            "```\nlet a\n```\n\n---\n\n[there](http://a.b)",
            "```\nlet a = 1\n```\n\n---\n\n[there](http://a.b)",
        ),
        // Rows, columns and cells.
        (
            "| a | b |\n| --- | --- |\n| c | d |",
            ("c", "x"),
            "| a | b |\n| --- | --- |\n| c | d |\n| e | f |",
            "| a | b |\n| --- | --- |\n| cx | d |\n| e | f |\n",
        ),
        (
            "| a | b |\n| --- | --- |\n| c | d |",
            ("c", "x"),
            "| a | b |\n| --- | --- |\n| c | dy |",
            "| a | b |\n| --- | --- |\n| cx | dy |\n",
        ),
        // Written by a program in another spelling, which is no change of mine.
        (
            "* a\n* b\n\nend",
            ("end", "x"),
            "* a\n* bee\n\nend",
            "- a\n- bee\n\nendx",
        ),
        // The whole text replaced under my typing: what I wrote in stays.
        ("one\n\ntwo", ("two", " mine"), "# new", "# new\n\ntwo mine"),
        // Words at the end of an empty document, both.
        ("", ("", "mine"), "theirs", "theirs\n\nmine"),
    ] {
        let mut editor = Editor::load(base);
        put(&mut editor, mine.0, mine.1);
        editor.take_in(base, theirs);
        assert_eq!(editor.save(), settled(result), "{base:?} {theirs:?}");
    }
}

#[test]
fn a_column_of_mine_and_their_words_both_stay() {
    let base = "| a | b |\n| --- | --- |\n| c | d |\n";
    let result = "| a | b | n |\n| --- | --- | --- |\n| c | dy | m |\n";
    for column_first in [true, false] {
        let (mut column, mut words) = (Editor::load(base), Editor::load(base));
        // Cells pasted at the last column make the table wider.
        let at = find(&column, "b");
        column.select(at, at);
        column.paste_clip(Clip {
            html: Some("<table><tr><th>b</th><th>n</th></tr><tr><td>d</td><td>m</td></tr></table>"),
            ..Clip::default()
        });
        put(&mut words, "d", "y");
        let (first, second) = if column_first {
            (&mut column, &mut words)
        } else {
            (&mut words, &mut column)
        };
        let sent = first.save();
        second.take_in(base, &sent);
        let merged = second.save();
        first.take_in(&sent, &merged);
        assert_eq!([first.save(), second.save()], [result, result]);
    }
}

#[test]
fn what_markdown_cannot_say_stays_until_they_change_the_block() {
    let mut editor = Editor::load("one\n\ntwo");
    put(&mut editor, "one", " ");
    editor.select(Pos::new(1, 3), Pos::new(1, 3));
    editor.enter();
    let kept: Vec<String> = editor.blocks().iter().map(|b| b.text()).collect();
    assert_eq!(kept, ["one ", "two", ""]);

    assert!(editor.take_in("one\n\ntwo", "one\n\ntwo\n\nthree"));
    let texts: Vec<String> = editor.blocks().iter().map(|b| b.text()).collect();
    assert_eq!(texts, ["one ", "two", "three", ""]);

    // My block that only differs by such a space is theirs when they write in it.
    assert!(editor.take_in("one\n\ntwo\n\nthree", "one more\n\ntwo\n\nthree"));
    assert_eq!(editor.blocks()[0].text(), "one more");
}

#[test]
fn only_what_differs_is_replaced() {
    let base = "one\n\ntwo\n\nthree";
    let mut editor = Editor::load(base);
    let before = editor.blocks().to_vec();
    editor.take_in(base, "one\n\ntwo more\n\nthree");
    let kept: Vec<bool> = (0..3)
        .map(|i| Rc::ptr_eq(&before[i], &editor.blocks()[i]))
        .collect();
    assert_eq!(kept, [true, false, true]);
}

#[test]
fn nothing_new_changes_nothing() {
    let mut editor = Editor::load("one");
    put(&mut editor, "one", " mine");
    assert!(!editor.take_in("one", "one"));
    // They wrote what I wrote.
    assert!(!editor.take_in("one", "one mine"));
    assert_eq!(editor.save(), "one mine");
}

#[test]
fn the_caret_stays_on_its_letters() {
    for (theirs, before) in [
        // A block above.
        ("new\n\nhello world", "hello wor"),
        // Their words before and after it in the same block.
        ("oh hello world", "oh hello wor"),
        ("hello world, all", "hello wor"),
    ] {
        let mut editor = Editor::load("hello world");
        editor.select(Pos::new(0, 9), Pos::new(0, 9));
        editor.take_in("hello world", theirs);
        assert_eq!(before_caret(&editor), before, "{theirs:?}");
    }
    // Two colleagues typed above and below my line of code.
    let base = "```\nfirst\nmiddle\nlast\n```";
    let mut editor = Editor::load(base);
    put(&mut editor, "middle", "β");
    editor.take_in(base, "```\nfirstα\nmiddle\nlast😀\n```");
    editor.type_text("!");
    assert_eq!(editor.save(), "```\nfirstα\nmiddleβ!\nlast😀\n```");
    // Their whole block goes: the caret stays beside where it was.
    let mut editor = Editor::load("a\n\nbb\n\nc");
    editor.select(Pos::new(1, 0), Pos::new(1, 2));
    editor.take_in("a\n\nbb\n\nc", "a\n\nc");
    assert!(editor.selection().is_empty());
    assert_eq!(before_caret(&editor), "a");
    // A letter of several bytes is not cut.
    let mut editor = Editor::load("né");
    editor.select(Pos::new(0, 3), Pos::new(0, 3));
    editor.take_in("né", "nè");
    assert_eq!(before_caret(&editor), "nè");
}

#[test]
fn undo_and_redo_leave_their_changes() {
    let mut editor = Editor::load("one\n\ntwo");
    editor.set_time(1.0);
    put(&mut editor, "one", " first");
    editor.set_time(10.0);
    put(&mut editor, "two", " second");
    editor.take_in("one\n\ntwo", "zero\n\none\n\ntwo");
    editor.undo();
    assert_eq!(editor.save(), "zero\n\none first\n\ntwo");
    editor.undo();
    assert_eq!(editor.save(), "zero\n\none\n\ntwo");
    editor.redo();
    editor.redo();
    assert_eq!(editor.save(), "zero\n\none first\n\ntwo second");
}

#[test]
fn typing_in_another_cell_keeps_my_undo() {
    let base = "| a | b |\n| --- | --- |\n| c | d |\n";
    let theirs = base.replace(" d ", " dy ");
    let mut editor = Editor::load(base);
    put(&mut editor, "a", "x");
    editor.take_in(base, &theirs);
    editor.undo();
    assert_eq!(editor.save(), theirs);
    editor.redo();
    assert_eq!(editor.save(), theirs.replace(" a ", " ax "));
}

#[test]
fn a_step_in_a_block_they_changed_is_dropped_with_those_beyond_it() {
    let mut editor = Editor::load("one\n\ntwo\n\nthree");
    for (time, word) in [(1.0, "one"), (10.0, "two"), (20.0, "three")] {
        editor.set_time(time);
        put(&mut editor, word, " mine");
    }
    // The server has my text, and they write in my second block.
    let base = editor.save();
    editor.take_in(&base, "one mine\n\ntwo mine theirs\n\nthree mine");
    assert_eq!(editor.depths(), (1, 0));
    editor.undo();
    editor.undo();
    assert_eq!(editor.save(), "one mine\n\ntwo mine theirs\n\nthree");
}

#[test]
fn typing_does_not_join_across_their_change() {
    let mut editor = Editor::load("one\n\ntwo");
    editor.set_time(1.0);
    put(&mut editor, "one", "a");
    editor.take_in("one\n\ntwo", "one\n\ntwo theirs");
    editor.type_text("b");
    assert_eq!(editor.depths(), (2, 0));
}

#[test]
fn their_words_become_no_link_by_my_typing() {
    let mut editor = Editor::load("one");
    editor.take_in("one", "one\n\nsee example.com now");
    put(&mut editor, "one", " two");
    assert_eq!(editor.save(), "one two\n\nsee example.com now");
}

// ---- Random documents and edits ----

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn of<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

/// Every piece of text a document begins with has a word of its own, so that it can be followed.
fn word(random: &mut Random, count: &mut usize) -> String {
    *count += 1;
    let tail = random.of(&[
        "",
        " né 😀",
        " two words",
        " **bold**",
        " [link](http://a.b)",
    ]);
    format!("k{count}k{tail}")
}

fn document(random: &mut Random) -> String {
    let mut count = 0;
    let mut parts = Vec::new();
    for _ in 0..random.below(6) {
        let w = |random: &mut Random, count: &mut usize| word(random, count);
        let part = match random.below(10) {
            0 => format!("# {}", w(random, &mut count)),
            1 => format!(
                "```\n{}\n  {}\n```",
                w(random, &mut count),
                w(random, &mut count)
            ),
            2 => "---".to_owned(),
            3 => format!(
                "> {}\n>\n> {}",
                w(random, &mut count),
                w(random, &mut count)
            ),
            4..=6 => {
                let marker = random.of(&["- ", "1. ", "- [ ] ", "- [x] ", "3. "]);
                let mut lines = Vec::new();
                for i in 0..1 + random.below(4) {
                    let indent = if i > 0 && random.below(4) == 0 {
                        "   "
                    } else {
                        ""
                    };
                    lines.push(format!("{indent}{marker}{}", w(random, &mut count)));
                }
                lines.join("\n")
            }
            7 => {
                let columns = 1 + random.below(3);
                let mut lines = Vec::new();
                for r in 0..1 + random.below(3) {
                    let cells: Vec<String> = (0..columns).map(|_| w(random, &mut count)).collect();
                    lines.push(format!("| {} |", cells.join(" | ")));
                    if r == 0 {
                        lines.push(format!("| {} |", vec!["---"; columns].join(" | ")));
                    }
                }
                lines.join("\n")
            }
            8 => format!("![{}](http://a.b/c.png)", w(random, &mut count)),
            _ => w(random, &mut count),
        };
        parts.push(part);
    }
    parts.join("\n\n")
}

/// Somewhere in the text, between two letters.
fn place(editor: &Editor, random: &mut Random) -> Pos {
    let block = random.below(editor.blocks().len());
    let text = editor.blocks()[block].text();
    let places: Vec<usize> = text
        .char_indices()
        .map(|c| c.0)
        .chain([text.len()])
        .collect();
    let offset = match random.below(3) {
        0 => 0,
        1 => text.len(),
        _ => places[random.below(places.len())],
    };
    Pos::new(block, offset)
}

/// Adds a column to the table the caret is in, as pasting two cells at the end of its header
/// does. The editor has no way to take a column out.
fn add_column(editor: &mut Editor, block: usize, word: &str) -> bool {
    let Some(table) = editor.blocks()[block].table() else {
        return false;
    };
    let blocks = editor.blocks().iter().enumerate();
    let mut within = blocks.filter(|(_, b)| b.table() == Some(table)).peekable();
    let row = |b: &hyperidle_editor::Block| {
        let at = b.path.iter().position(|f| f.id() == table);
        at.map(|at| b.path[at + 1].id())
    };
    let header = within.peek().and_then(|(_, b)| row(b));
    let Some((last, cell)) = within.take_while(|(_, b)| row(b) == header).last() else {
        return false;
    };
    let text = cell.text().replace('&', "&amp;").replace('<', "&lt;");
    let html = format!("<table><tr><th>{text}</th><th>{word}</th></tr></table>");
    editor.select(Pos::new(last, 0), Pos::new(last, 0));
    editor.paste_clip(Clip {
        html: Some(&html),
        ..Clip::default()
    });
    true
}

/// A few things a person does; the words typed are `side` and a number.
fn edit(editor: &mut Editor, random: &mut Random, side: char, time: &mut f64) -> Vec<String> {
    let mut typed = Vec::new();
    for n in 0..1 + random.below(5) {
        *time += if random.below(3) == 0 { 0.1 } else { 1.0 };
        editor.set_time(*time);
        let at = place(editor, random);
        let to = if random.below(6) == 0 {
            place(editor, random)
        } else {
            at
        };
        editor.select(at, to);
        match random.below(13) {
            0..=3 => {
                let word = format!("{side}{n}{side}");
                editor.type_text(&word);
                typed.push(word);
            }
            4 => editor.enter(),
            5 => editor.backspace(),
            6 => editor.delete(),
            7 => {
                let format = [
                    Format::Heading(2),
                    Format::Paragraph,
                    Format::List,
                    Format::Numbered,
                    Format::Checklist,
                    Format::Quote,
                    Format::Code,
                    Format::Table,
                    Format::Bold,
                ];
                editor.format(format[random.below(format.len())]);
            }
            8 => {
                editor.tab(random.below(3) == 0);
            }
            9 => editor.check(random.below(4)),
            11 => {
                let word = format!("{side}{n}c{side}");
                if add_column(editor, at.block, &word) {
                    typed.push(word);
                }
            }
            10 => {
                let text = random.of(&["- x\n- y", "| p |\n| --- |\n| q |", "plain", "a\n\nb"]);
                editor.paste(text);
            }
            _ => {
                if random.below(4) == 0 {
                    editor.select_all();
                }
                editor.backspace();
            }
        }
    }
    typed
}

fn hold(editor: &mut Editor, random: &mut Random) {
    let (one, two) = (place(editor, random), place(editor, random));
    match random.below(6) {
        0 => editor.pick(one.block),
        1 => {
            editor.pick(one.block);
            editor.arrow(random.below(2) == 0);
        }
        2 => {
            editor.pick_cells(one.block, two.block);
        }
        3 => editor.select_all(),
        4 => editor.select(one, two),
        _ => editor.select(one, one),
    }
}

/// What is wrong with the shape of the blocks, if anything.
fn broken(editor: &Editor) -> Option<String> {
    let blocks = editor.blocks();
    let mut closed = HashSet::new();
    let mut frames: HashMap<u32, (Frame, Vec<Frame>)> = HashMap::new();
    let mut open: Vec<Frame> = Vec::new();
    for (i, block) in blocks.iter().enumerate() {
        let shared = open
            .iter()
            .zip(&block.path)
            .take_while(|(a, b)| a.id() == b.id())
            .count();
        closed.extend(open[shared..].iter().map(Frame::id));
        for (d, frame) in block.path.iter().enumerate() {
            if d >= shared && closed.contains(&frame.id()) {
                return Some(format!("container of block {i} comes back"));
            }
            let seen = frames
                .entry(frame.id())
                .or_insert_with(|| (*frame, block.path[..d].to_vec()));
            if seen.0 != *frame || seen.1 != block.path[..d] {
                return Some(format!("container of block {i} says two things"));
            }
            let next = block.path.get(d + 1);
            let fits = match frame {
                Frame::List { .. } => matches!(next, Some(Frame::Item { .. })),
                Frame::Table(_) => matches!(next, Some(Frame::Row(_))),
                Frame::Row(_) => matches!(next, Some(Frame::Cell { .. })),
                _ => true,
            };
            let begins = d >= shared && matches!(frame, Frame::Item { .. });
            if !fits || begins && (next.is_some() || block.kind != Kind::Paragraph) {
                return Some(format!("block {i} stands wrong in its containers"));
            }
        }
        open.clone_from(&block.path);
    }
    let mut widths: HashMap<u32, HashMap<u32, HashSet<u32>>> = HashMap::new();
    for block in blocks {
        for (d, frame) in block.path.iter().enumerate() {
            if let Frame::Table(table) = frame {
                let row = block.path[d + 1].id();
                let cell = block.path[d + 2].id();
                let rows = widths.entry(*table).or_default();
                rows.entry(row).or_default().insert(cell);
            }
        }
    }
    for rows in widths.values() {
        let wide: HashSet<usize> = rows.values().map(HashSet::len).collect();
        if wide.len() > 1 {
            return Some("a table with rows of different lengths".to_owned());
        }
    }
    let sel = editor.selection();
    for p in [sel.anchor, sel.head] {
        if p.block >= blocks.len() || !blocks[p.block].text().is_char_boundary(p.offset) {
            return Some(format!("the selection is at {p:?}"));
        }
    }
    if sel.hold == Hold::Cells && blocks[sel.head.block].table().is_none() {
        return Some("cells are selected outside a table".to_owned());
    }
    None
}

/// The block that holds `word`, without its container ids.
fn holding(editor: &Editor, word: &str) -> Option<String> {
    let block = editor.blocks().iter().find(|b| b.text().contains(word))?;
    let path: Vec<_> = block
        .path
        .iter()
        .map(|f| {
            (
                discriminant(f),
                matches!(f, Frame::Item { checked: true, .. }),
            )
        })
        .collect();
    Some(format!("{:?} {:?} {path:?}", block.kind, block.runs))
}

fn says(editor: &Editor, word: &str) -> bool {
    editor.blocks().iter().any(|b| b.text().contains(word))
}

/// The words of the base that stand whole in `editor`.
fn base_words(editor: &Editor) -> Vec<String> {
    (1..40)
        .map(|n| format!("k{n}k"))
        .filter(|w| says(editor, w))
        .collect()
}

fn settled(markdown: &str) -> String {
    Editor::load(markdown).save()
}

fn lines(markdown: &str) -> Vec<&str> {
    markdown
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Markdown has no sure word for an empty item in a task list or a loose one, or with more under
/// it, nor for two lists side by side: these read back as something else.
fn unsayable(editor: &Editor) -> bool {
    let blocks = editor.blocks();
    let loose = |f: &Frame| {
        matches!(
            f,
            Frame::List {
                kind: ListKind::Task,
                ..
            } | Frame::List { tight: false, .. }
        )
    };
    let empty = blocks.iter().enumerate().any(|(i, x)| {
        let item = x.path.last().filter(|f| matches!(f, Frame::Item { .. }));
        item.is_some_and(|item| {
            x.is_empty()
                && (x.path.iter().any(loose)
                    || blocks
                        .get(i + 1)
                        .is_some_and(|next| next.path.contains(item)))
        })
    });
    // An empty line that stands in nothing is not in the Markdown, and parts nothing.
    let said: Vec<_> = blocks
        .iter()
        .filter(|b| !b.is_empty() || !b.path.is_empty())
        .collect();
    empty
        || said.windows(2).any(|pair| {
            let mut both = pair[0].path.iter().zip(&pair[1].path);
            both.find(|(x, y)| x.id() != y.id())
                .is_some_and(|(x, y)| matches!((x, y), (Frame::List { .. }, Frame::List { .. })))
        })
}

/// A table cell's table, cell, place in its row and text.
type Cell = (u32, u32, usize, String);

fn places(editor: &Editor) -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    let (mut row, mut column) = (0, 0);
    for block in editor.blocks() {
        let table = block.path.iter().position(|f| matches!(f, Frame::Table(_)));
        let Some(at) = table else { continue };
        let [table, next, cell] = [0, 1, 2].map(|d| block.path[at + d].id());
        if next != row {
            (row, column) = (next, 0);
        } else if out.last().is_some_and(|last| last.1 != cell) {
            column += 1;
        }
        out.push((table, cell, column, block.text()));
    }
    out
}

/// Whether `word`, typed on one side, stands in a column the other side really took out: none
/// of the cells the base had in it is left there, or its table changed width and no cell holds
/// this column's name as it was, so that the text does not say it still stands. A column the
/// typist put in while taking one out reads as that one written over, and goes with it.
fn column_went(base: &Editor, typist: &Editor, other: &Editor, word: &str) -> bool {
    let (base, typist, other) = (places(base), places(typist), places(other));
    let Some(typed) = typist.iter().find(|c| c.3.contains(word)) else {
        return false;
    };
    // A table glued together from two, on either side, is no table of the base: the merge
    // cannot pair it, and can cut its cells.
    let glued = |side: &[Cell]| {
        let mut from: HashMap<u32, u32> = HashMap::new();
        side.iter().any(|c| {
            let was = base.iter().find(|b| b.1 == c.1);
            was.is_some_and(|was| *from.entry(c.0).or_insert(was.0) != was.0)
        })
    };
    if glued(&typist) || glued(&other) {
        return true;
    }
    // A cell the base did not have stands in the column its header says.
    let header = || typist.iter().find(|c| c.0 == typed.0 && c.2 == typed.2);
    let was = base
        .iter()
        .find(|c| c.1 == typed.1)
        .or_else(|| header().and_then(|h| base.iter().find(|c| c.1 == h.1)));
    let table = was.map_or(typed.0, |was| was.0);
    let of =
        |cells: &[Cell]| -> Vec<Cell> { cells.iter().filter(|c| c.0 == table).cloned().collect() };
    let (base, typist) = (of(&base), of(&typist));
    // The other side's table is the one holding cells of it, whatever it is called now.
    let holds: HashSet<u32> = other
        .iter()
        .filter(|c| base.iter().any(|b| b.1 == c.1))
        .map(|c| c.0)
        .collect();
    // A table none of whose cells is left went with all its columns. The rows I changed in it
    // stay as lines without their header, where a table before them can cut their cells.
    if holds.is_empty() {
        return true;
    }
    let other: Vec<Cell> = other.into_iter().filter(|c| holds.contains(&c.0)).collect();
    let width = |cells: &[Cell]| cells.iter().map(|c| c.2).max();
    let column = |n: usize| base.iter().filter(move |c| c.2 == n);
    let left = |side: &[Cell], n: usize| column(n).any(|b| side.iter().any(|c| c.1 == b.1));
    let narrower = width(&other) < width(&base);
    let reshaped = width(&other) != width(&base);
    match was {
        Some(was) => {
            let name = column(was.2).next().map_or("", |c| c.3.as_str());
            let unnamed = |side: &[Cell]| !side.iter().any(|c| c.3 == name);
            // The same holds for the typist's own table, where it lost a column.
            !left(&other, was.2)
                || reshaped && unnamed(&other)
                || width(&typist) < width(&base) && unnamed(&typist)
        }
        // The typist's own loss shows at the name: its cell below may be left, emptied.
        None => {
            narrower
                && base
                    .iter()
                    .filter(|c| !typist.iter().any(|t| t.1 == c.1))
                    .count()
                    > 0
        }
    }
}

/// False when the words of the round could not be compared.
fn round(seed: u64) -> Result<bool, String> {
    let mut random = Random(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
    let base = Editor::load(&document(&mut random)).save();
    let (mut a, mut b) = (Editor::load(&base), Editor::load(&base));
    let mut time = 0.0;
    let typed_a = edit(&mut a, &mut random, 'a', &mut time);
    // The same edits of mine once more, with no merge: undo alone can already leave odd blocks.
    let (mut again, mut alone, mut later) = (Random(random.0), Editor::load(&base), time);
    let typed_b = edit(&mut b, &mut random, 'b', &mut time);
    edit(&mut alone, &mut again, 'b', &mut later);
    let mut alone_breaks = false;
    while alone.depths().0 > 0 {
        alone.undo();
        alone_breaks |= broken(&alone).is_some();
    }
    let sent = a.save();
    let mine = b.save();
    let shown = |what: &str| {
        Err(format!(
            "{what}\nseed {seed}\nbase   {base:?}\ntheirs {sent:?}\nmine   {mine:?}"
        ))
    };
    // What the editor's own keys left odd is not the merge's doing.
    if broken(&a).or_else(|| broken(&b)).is_some() {
        return Ok(false);
    }
    // Nor is text that saves as something else than it reads back (a table with two lines in a
    // cell, a heading with a break): the words of such a round are not compared.
    let reads_back = |s: &str| !s.contains("[table]") && lines(&settled(s)) == lines(s);
    let mut exact = reads_back(&sent) && reads_back(&mine);
    let words_b: Vec<String> = typed_b.into_iter().filter(|w| says(&b, w)).collect();
    let words_a: Vec<String> = typed_a.into_iter().filter(|w| says(&a, w)).collect();
    // Of their words, those they only typed into a block I left as it was, where they took no text
    // out. An edit of theirs that takes in more than one block may meet one of mine.
    let base_doc = Editor::load(&base);
    // Blocks joined into one can read as another line of the base, which I may have changed.
    let kept_all =
        base_words(&a) == base_words(&base_doc) && a.blocks().len() >= base_doc.blocks().len();
    let cells = |e: &Editor| -> Vec<String> {
        e.blocks()
            .iter()
            .filter(|x| x.table().is_some())
            .map(|x| x.text())
            .collect()
    };
    // A line is what is merged: one I changed in any way, its list marker too, is mine.
    let unnumbered = |text: &str| -> Vec<String> {
        let line = |l: &str| {
            let item = l.trim_start_matches([' ', '>']);
            let rest = item.trim_start_matches(|c: char| c.is_ascii_digit());
            let lead = &l[..l.len() - item.len()];
            format!("{lead}{}", rest.trim_end())
        };
        text.lines().map(line).collect()
    };
    let (were, are) = (unnumbered(&base), unnumbered(&mine));
    let mine_left = |k: &str| {
        let line = were.iter().find(|l| l.contains(k));
        line.is_some_and(|line| are.contains(line))
    };
    let only_typed = |word: &str| {
        let theirs = a.blocks().iter().find(|x| x.text().contains(word));
        let mut text = theirs.map(|x| x.text()).unwrap_or_default();
        for typed in &words_a {
            text = text.replace(typed.as_str(), "");
        }
        let in_table = a
            .blocks()
            .iter()
            .any(|x| x.table().is_some() && x.text().contains(word));
        let table_as_was = !in_table || cells(&b) == cells(&base_doc);
        kept_all
            && table_as_was
            && base_words(&a).iter().any(|k| {
                let was = base_doc
                    .blocks()
                    .iter()
                    .find(|x| x.text().contains(k.as_str()));
                was.is_some_and(|was| was.text() == text)
                    && mine_left(k)
                    && holding(&b, k) == holding(&base_doc, k)
            })
    };
    let sure_a: Vec<String> = words_a.iter().filter(|w| only_typed(w)).cloned().collect();
    // A line of code can come to stand outside its block when the other side changes code, and
    // then reads as Markdown again: a link's address or a table there holds less than was typed.
    let code = |e: &Editor| -> Vec<(String, usize)> {
        e.blocks()
            .iter()
            .filter(|x| x.is_code())
            .map(|x| (x.text(), x.path.len()))
            .collect()
    };
    let uncoded: Vec<String> = words_b
        .iter()
        .filter(|w| {
            code(&a) != code(&base_doc) && code(&b).iter().any(|x| x.0.contains(w.as_str()))
        })
        .cloned()
        .collect();
    let before = Editor::load(&base);
    let gone: Vec<&String> = sure_a
        .iter()
        .filter(|w| column_went(&before, &a, &b, w))
        .chain(words_b.iter().filter(|w| column_went(&before, &b, &a, w)))
        .collect();
    // What I have in hand when their change arrives: words, a block, a gap, cells or all of it.
    hold(&mut b, &mut random);
    b.take_in(&base, &sent);
    if let Some(why) = broken(&b) {
        return shown(&format!("broken: {why}\nmerged {:?}", b.save()));
    }
    exact &= !unsayable(&b);
    let merged = b.save();
    let once = settled(&merged);
    // A code block that begins or ends with an empty line does not read back the same.
    let code_ends_empty = once.contains("```\n\n") || once.contains("\n\n```\n");
    exact &= !code_ends_empty || settled(&once) == once;
    if exact {
        if settled(&once) != once {
            return shown(&format!("not stable\nmerged {merged:?}\nthen   {once:?}"));
        }
        let theirs = sure_a.iter().filter(|w| !gone.contains(w));
        let ours = words_b.iter().filter(|w| !gone.contains(w));
        for word in ours.chain(theirs).filter(|w| !uncoded.contains(*w)) {
            // In an address it is in the text, though not to be seen; in what they made code,
            // bold stars stand in it.
            if !says(&b, word) && !merged.replace("**", "").contains(word.as_str()) {
                return shown(&format!("{word} is lost\nmerged {merged:?}"));
            }
        }
    }

    a.take_in(&sent, &merged);
    if let Some(why) = broken(&a) {
        return shown(&format!(
            "broken for them: {why}\nmerged {merged:?}\ntheirs {:?}",
            a.save()
        ));
    }
    if exact && settled(&a.save()) != once {
        return shown(&format!(
            "the two differ\nmerged {merged:?}\nthere  {:?}",
            a.save()
        ));
    }

    // My keys go on working on what I hold. Not on words selected across blocks: taking those
    // out is the editor's own, and can leave an item that starts with a list with no merge at all.
    // With nothing taken in, a key that breaks is the editor's own too: Delete in an empty
    // table can leave rows of different lengths.
    let sel = b.selection();
    if sent != base && (sel.hold != Hold::Text || sel.anchor.block == sel.head.block) {
        match random.below(4) {
            0 => b.type_text("z"),
            1 => b.backspace(),
            2 => b.enter(),
            _ => b.delete(),
        }
        if let Some(why) = broken(&b) {
            return shown(&format!("broken by a key: {why}\nmerged {merged:?}"));
        }
        b.undo();
        if broken(&b).is_some() {
            return Ok(exact);
        }
    }
    // With nothing taken in there is no history of ours to try.
    if sent == base || alone_breaks {
        return Ok(exact);
    }
    let stay: Vec<&String> = sure_a.iter().filter(|w| says(&b, w)).collect();
    while b.depths().0 > 0 {
        b.undo();
        if let Some(why) = broken(&b) {
            return shown(&format!(
                "broken by undo: {why}\nmerged {merged:?}\nnow {:?}",
                b.save()
            ));
        }
    }
    if let Some(word) = stay.iter().find(|w| exact && !says(&b, w)) {
        return shown(&format!(
            "undo took {word}\nmerged {merged:?}\nundone {:?}",
            b.save()
        ));
    }
    while b.depths().1 > 0 {
        b.redo();
        if let Some(why) = broken(&b) {
            return shown(&format!(
                "broken by redo: {why}\nmerged {merged:?}\nnow {:?}",
                b.save()
            ));
        }
    }
    Ok(exact)
}

#[test]
fn two_random_edits_always_merge() {
    let number =
        |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().expect("a number"));
    let (seed, rounds) = (number("TAKE_IN_SEED", 1), number("TAKE_IN_ROUNDS", 5_000));
    let mut compared = 0;
    for seed in seed..seed + rounds {
        match round(seed) {
            Ok(words) => compared += u64::from(words),
            Err(failed) => panic!("{failed}"),
        }
    }
    println!("{compared} of {rounds} rounds had their words compared");
    assert!(
        compared * 3 > rounds * 2,
        "only {compared} of {rounds} rounds had their words compared"
    );
}
