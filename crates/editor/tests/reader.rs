//! Markdown the old editor was given, and what it saved; and Markdown written to tire a reader.

use hyperidle_editor::Editor;

#[rustfmt::skip]
const OLD: &[(&str, &str)] = &[
    ("[x](漢[x](\n\n[x]: /here", "[x](/here)("),
    ("This will ~~~not~~~ strike, this ~~one~~ does.", "This will \\~~~not~~\\~ strike, this ~~one~~ does."),
    ("a ~~\"b\" \\~~~} c", "a ~~\"b\" \\~~~} c"),
    ("foo&#10;&#10;bar", "foo bar"),
    ("lorem ipsum\nA | B\n---|---\nfoo | bar\n", "lorem ipsum\n\n| A | B |\n| --- | --- |\n| foo | bar |\n"),
    ("[Foo bar]:\n<my url>\n'title'\n\n[Foo bar]\n", "[Foo bar](my%20url \"title\")"),
    ("- [foo]: test\nbar\n\n> [bar]: test\n[baz]: rstr\n[bar]\n", "- \n\nbar\n\n> \n\n[bar](test)"),
    ("[linkme-3]: a\n   - a\n\n[linkme-4]: a\n    - b\n", "- a\n\n```\n- b\n```"),
    ("-\n\n-\n\n\n-\n", "- \n- \n\n\n- "),
    ("[пример.рф](http://пример.рф) <http://xn--e1afmkfd.xn--p1ai/%D0%B0> <http://%#h>", "[пример.рф](http://xn--e1afmkfd.xn--p1ai) [http://пример.рф/а](http://xn--e1afmkfd.xn--p1ai/%D0%B0) [http://%#h](http://%25#h)"),
    ("a\u{0}b &#150; &copyx; [c](/&copyx;&ampersand;)", "a�b � &copyx; [c](/%C2%A9x;&ersand;)"),
    ("x\\\n&#9;y `a\u{2028} ` <a@b.co>", "x\\\ny `a\u{2028} `[a@b.co](mailto:a@b.co)"),
    ("[x] ``` y `", "\\[x\\] \\`\\`\\` y \\`"),
    ("- # a\n- b\n- > c\n- d\n", "- \n\n# a\n\n- b\n- \n\n> c\n\n- d"),
];

#[test]
fn reads_markdown_as_the_old_editor_did() {
    for (markdown, saved) in OLD {
        assert_eq!(Editor::load(markdown).save(), *saved, "{markdown:?}");
    }
}

/// Deep containers and long runs of openers, on a thread with a small stack. A reader that
/// recursed per level would crash here, and one that scanned per opener would not finish.
#[test]
fn hostile_text_is_read_in_one_pass() {
    let units = [
        "> ",
        "- ",
        "[",
        "![",
        "[a](",
        "*a",
        "_",
        "~~a",
        "`",
        "<",
        "- # a\n",
        "- [ ] a\n",
    ];
    let thread = std::thread::Builder::new().stack_size(2 << 20);
    let read = move || {
        for unit in units {
            let markdown = unit.repeat(200_000 / unit.len()) + "end";
            assert!(Editor::load(&markdown).save().len() >= 3, "{unit:?}");
        }
    };
    thread.spawn(read).unwrap().join().unwrap();
}

#[test]
fn reference_limit_counts_characters() {
    let label = "👩".repeat(999);
    let markdown = format!("[x][{label}]\n\n[{label}]: /url");
    assert_eq!(Editor::load(&markdown).save(), "[x](/url)");
}

#[test]
fn a_short_text_cannot_repeat_a_long_address_without_end() {
    let words = format!("{}\n\n[x]: /{}", "[x] ".repeat(10_000), "a".repeat(20_000));
    let saved = Editor::load(&words).save();
    assert!(saved.starts_with("[x](/aaa"));
    assert!(saved.len() < 5 << 20, "{}", saved.len());
}
