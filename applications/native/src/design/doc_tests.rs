//! What the old read-only editor makes of Markdown (markdown-it with HTML off, then TipTap).

use super::*;

fn say(words: &str) -> Run {
    Run {
        words: words.into(),
        ..Run::default()
    }
}

fn para(words: &str) -> Block {
    Block::Paragraph(vec![say(words)])
}

/// Every run of `block`'s line joined.
fn words(block: &Block) -> String {
    match block {
        Block::Paragraph(runs) | Block::Heading(_, runs) => {
            runs.iter().map(|r| r.words.as_str()).collect()
        }
        _ => panic!("not a line: {block:?}"),
    }
}

#[test]
fn an_empty_text_is_one_empty_line() {
    assert_eq!(parse(""), [Block::Paragraph(Vec::new())]);
    assert_eq!(parse("   \n\n  "), [Block::Paragraph(Vec::new())]);
}

#[test]
fn an_empty_line_follows_a_last_block_that_is_no_paragraph() {
    assert_eq!(parse("# Head").last(), Some(&Block::Paragraph(Vec::new())));
    assert_eq!(parse("- a").len(), 2);
    assert_eq!(parse("a"), [para("a")]);
}

#[test]
fn html_is_shown_as_the_text_it_is() {
    assert_eq!(words(&parse("a <b>bold</b> c")[0]), "a <b>bold</b> c");
    assert_eq!(words(&parse("<div>\n**x**\n</div>")[0]), "<div> x </div>");
    assert_eq!(
        parse("<div>\n\n**x**\n\n</div>"),
        [
            para("<div>"),
            Block::Paragraph(vec![Run {
                bold: true,
                ..say("x")
            }]),
            para("</div>"),
        ]
    );
    assert_eq!(
        words(&parse("<script>alert(1)</script>")[0]),
        "<script>alert(1)</script>"
    );
    assert_eq!(
        parse("`<a>`")[0],
        Block::Paragraph(vec![Run {
            code: true,
            ..say("<a>")
        }])
    );
    assert_eq!(
        parse("```\n<a> ~x~ <https://a.com>\n```")[0],
        Block::Code("<a> ~x~ <https://a.com>".into())
    );
    assert_eq!(
        parse("~~~\ncode ~a~ ~~b~~\n~~~")[0],
        Block::Code("code ~a~ ~~b~~".into())
    );
}

#[test]
fn autolinks_and_angle_destinations_match_markdown_it() {
    let Block::Paragraph(runs) = &parse("<https://example.com/a?b=1&c=2> <a@b.c> <a@b> <x:y>")[0]
    else {
        panic!()
    };
    assert_eq!(runs[0].words, "https://example.com/a?b=1&c=2");
    assert_eq!(
        runs[0].href.as_deref(),
        Some("https://example.com/a?b=1&c=2")
    );
    assert_eq!(runs[2].words, "a@b.c");
    assert_eq!(runs[2].href.as_deref(), Some("mailto:a@b.c"));
    assert_eq!(runs[4].words, "a@b");
    assert_eq!(runs[4].href.as_deref(), Some("mailto:a@b"));
    assert_eq!(runs[5].words, " <x:y>");
    assert!(runs[5].href.is_none());

    // Bare addresses stay plain text (tiptap-markdown linkify is false).
    let Block::Paragraph(bare) = &parse("see https://example.com/bare and a@b.c")[0] else {
        panic!()
    };
    assert!(bare.iter().all(|r| r.href.is_none()));

    // Angle-bracketed destinations with spaces (inline and reference) percent-encode spaces.
    for md in [
        "[x](<https://example.com/a b>)",
        "[x]( <https://example.com/a b> )",
        "[x][1]\n\n[1]: <https://example.com/a b>",
    ] {
        let Block::Paragraph(r) = &parse(md)[0] else {
            panic!("{md}")
        };
        assert_eq!(r[0].words, "x", "{md}");
        assert_eq!(
            r[0].href.as_deref(),
            Some("https://example.com/a%20b"),
            "{md}"
        );
    }

    // Link titles containing `<` still produce the link.
    let Block::Paragraph(titled) = &parse(r#"[x](https://a.com "<b>")"#)[0] else {
        panic!()
    };
    assert_eq!(titled[0].href.as_deref(), Some("https://a.com"));
}

#[test]
fn link_schemes_follow_markdown_it_and_tiptap() {
    // Rejected by markdown-it: stay as literal Markdown syntax.
    for md in [
        "[js](javascript:alert(1))",
        "[JS](JAVASCRIPT:alert(1))",
        "[data](data:text/html,hi)",
        "[file](file:///etc/passwd)",
        "[vb](vbscript:1)",
        "[ws]( javascript:alert(1))",
        "<javascript:alert(1)>",
        "<file:///etc/passwd>",
    ] {
        let Block::Paragraph(runs) = &parse(md)[0] else {
            panic!("{md}")
        };
        assert_eq!(
            runs.iter().map(|r| r.words.as_str()).collect::<String>(),
            md,
            "{md}"
        );
        assert!(runs.iter().all(|r| r.href.is_none()), "{md}");
    }
    // Formatting inside a rejected inline link still formats.
    let Block::Paragraph(bold_js) = &parse("[**js**](javascript:alert(1))")[0] else {
        panic!()
    };
    assert_eq!(
        words(&parse("[**js**](javascript:alert(1))")[0]),
        "[js](javascript:alert(1))"
    );
    assert!(bold_js.iter().any(|r| r.bold && r.words == "js"));
    // Rejected reference definition stays as a paragraph.
    let ref_js = parse("[js][1]\n\n[1]: javascript:alert(1)");
    assert_eq!(words(&ref_js[0]), "[js][1]");
    assert_eq!(words(&ref_js[1]), "[1]: javascript:alert(1)");

    // Accepted by markdown-it, rejected by TipTap Link.isAllowedUri: text only, no href.
    for (md, plain) in [
        ("[data_img](data:image/png;base64,AA)", "data_img"),
        ("[custom](custom:foo)", "custom"),
        ("[empty]()", "empty"),
    ] {
        let Block::Paragraph(runs) = &parse(md)[0] else {
            panic!("{md}")
        };
        assert_eq!(words(&parse(md)[0]), plain, "{md}");
        assert!(runs.iter().all(|r| r.href.is_none()), "{md}");
    }

    // Allowed by both: kept with href.
    for (md, href) in [
        ("[m](mailto:a@b.c)", "mailto:a@b.c"),
        ("[t](tel:+123)", "tel:+123"),
        ("[r](foo/bar)", "foo/bar"),
        ("[a](/think/abc)", "/think/abc"),
        ("[h](#x)", "#x"),
        (
            "[u](https://example.com/~user)",
            "https://example.com/~user",
        ),
    ] {
        let Block::Paragraph(runs) = &parse(md)[0] else {
            panic!("{md}")
        };
        assert_eq!(runs[0].href.as_deref(), Some(href), "{md}");
    }
}

#[test]
fn only_two_tildes_strike() {
    assert_eq!(words(&parse("~one~")[0]), "~one~");
    let struck = parse("~~two~~");
    assert_eq!(
        struck,
        [Block::Paragraph(vec![Run {
            strike: true,
            ..say("two")
        }])]
    );
}

#[test]
fn escapes_entities_and_breaks_including_windows_line_ends() {
    assert_eq!(
        words(&parse(r"\*a\* \<b\> \\<b> \~a\~ \[a\](https://x.com)")[0]),
        r"*a* <b> \<b> ~a~ [a](https://x.com)"
    );
    assert_eq!(
        words(&parse("&amp; &lt; &copy; &#60; &#x3c; &mdash;")[0]),
        "& < © < < —"
    );
    assert_eq!(words(&parse("a\nb")[0]), "a b");
    assert_eq!(words(&parse("a  \nb")[0]), "a\nb");
    assert_eq!(words(&parse("a\\\nb")[0]), "a\nb");
    let win = parse("line1\r\nline2\r\n\r\nback\\\r\nnext");
    assert_eq!(words(&win[0]), "line1 line2");
    assert_eq!(words(&win[1]), "back\nnext");
}

#[test]
fn emphasis_and_links_are_marked_on_their_words() {
    let Block::Paragraph(runs) = &parse("**b** *i* [l](https://x.test)")[0] else {
        panic!()
    };
    assert!(runs[0].bold);
    assert!(runs[2].italic);
    assert_eq!(runs[4].href.as_deref(), Some("https://x.test"));
}

#[test]
fn a_picture_shows_nothing() {
    assert_eq!(words(&parse("a ![alt](x.png)b")[0]), "a b");
    assert_eq!(
        words(&parse("[![alt](x.png) text](https://a.com)")[0]),
        " text"
    );
}

#[test]
fn lists_nest_number_from_start_and_hoist_non_paragraph_first_blocks() {
    let blocks = parse("3. one\n4. two\n   - in");
    let Block::List { kind, items } = &blocks[0] else {
        panic!()
    };
    assert_eq!(*kind, ListKind::Ordered(3));
    assert_eq!(items[0].blocks, [para("one")]);
    assert!(matches!(
        items[1].blocks[1],
        Block::List {
            kind: ListKind::Bullet,
            ..
        }
    ));

    // Loose list item with two paragraphs keeps both paragraphs inside the item.
    let loose = parse("- a\n\n  b\n- c");
    let Block::List { items, .. } = &loose[0] else {
        panic!()
    };
    assert_eq!(items[0].blocks, [para("a"), para("b")]);

    // A list item starting with a non-paragraph hoists that block out, leaving an empty item.
    let hoisted = parse("- > quote\n- # head");
    assert!(matches!(
        hoisted[0],
        Block::List {
            kind: ListKind::Bullet,
            ..
        }
    ));
    assert_eq!(hoisted[1], Block::Quote(vec![para("quote")]));
    assert!(matches!(hoisted[3], Block::Heading(1, _)));
}

#[test]
fn checklists_split_mixed_ordered_and_nested_items_like_tiptap() {
    // Mixed task then plain splits into TaskList + BulletList (plain gets a bullet, not a box).
    let after = parse("- [ ] open\n- [x] done\n- plain");
    assert!(matches!(
        &after[0],
        Block::List {
            kind: ListKind::Task,
            items
        } if items.len() == 2 && items[0].done == Some(false) && items[1].done == Some(true)
    ));
    assert!(matches!(
        &after[1],
        Block::List {
            kind: ListKind::Bullet,
            items
        } if items.len() == 1 && items[0].done.is_none() && items[0].blocks == [para("plain")]
    ));

    // Plain before task prepends an empty TaskList, then BulletList, then TaskList.
    let before = parse("- plain\n- [ ] open");
    assert!(matches!(
        before[0],
        Block::List {
            kind: ListKind::Task,
            ..
        }
    ));
    assert!(matches!(
        before[1],
        Block::List {
            kind: ListKind::Bullet,
            ..
        }
    ));
    assert!(matches!(
        before[2],
        Block::List {
            kind: ListKind::Task,
            ..
        }
    ));

    // Ordered list with task prepends empty OrderedList, then TaskList, then BulletList.
    let ordered = parse("3. [ ] a\n4. plain");
    assert!(matches!(
        ordered[0],
        Block::List {
            kind: ListKind::Ordered(3),
            ..
        }
    ));
    assert!(matches!(
        ordered[1],
        Block::List {
            kind: ListKind::Task,
            ..
        }
    ));
    assert!(matches!(
        ordered[2],
        Block::List {
            kind: ListKind::Bullet,
            ..
        }
    ));

    // Empty `- [ ] ` and `- [ ]no space` stay plain bullet items.
    let no_task = parse("- [ ]no space\n- [ ]   ");
    assert!(matches!(
        &no_task[0],
        Block::List {
            kind: ListKind::Bullet,
            items
        } if items.len() == 2
    ));

    // Formatted task item (`- [ ] **bold**`) keeps formatting and strips `[ ] `.
    let formatted = parse("- [ ] **bold**");
    let Block::List {
        kind: ListKind::Task,
        items,
    } = &formatted[0]
    else {
        panic!("{formatted:?}")
    };
    assert_eq!(items[0].done, Some(false));
    assert_eq!(
        items[0].blocks[0],
        Block::Paragraph(vec![Run {
            bold: true,
            ..say("bold")
        }])
    );

    // Nested mixed checklist inside task item splits child list cleanly too.
    let nested = parse("- [ ] parent\n  - [x] child\n  - plain");
    let Block::List {
        kind: ListKind::Task,
        items,
    } = &nested[0]
    else {
        panic!()
    };
    assert!(matches!(
        items[0].blocks[1],
        Block::List {
            kind: ListKind::Task,
            ..
        }
    ));
    assert!(matches!(
        items[0].blocks[2],
        Block::List {
            kind: ListKind::Bullet,
            ..
        }
    ));
}

#[test]
fn a_table_keeps_its_header_row_alignment_pipes_and_uneven_rows() {
    let Block::Table(rows) = &parse("| a \\| b | c |\n|:-:|--:|\n| 1 | 2 | 3 |\n| 4 |")[0] else {
        panic!()
    };
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0][0].runs[0].words, "a | b");
    assert_eq!(rows[0][0].align, Align::Center);
    assert_eq!(rows[1][1].align, Align::End);
    assert_eq!(rows[2].len(), 2);
}

#[test]
fn quotes_rules_setext_headings_and_indented_code_stand_as_blocks() {
    let blocks = parse("> q\n\n---\n\n    code\n\nTitle\n===\n\nSub\n---");
    assert_eq!(blocks[0], Block::Quote(vec![para("q")]));
    assert_eq!(blocks[1], Block::Rule);
    assert_eq!(blocks[2], Block::Code("code".into()));
    assert!(matches!(blocks[3], Block::Heading(1, _)));
    assert!(matches!(blocks[4], Block::Heading(2, _)));
}
