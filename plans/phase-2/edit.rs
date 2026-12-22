fn cmd_z(rt: &mut Runtime<State>, shift: bool) {
    let k = || KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            shift,
            ..Default::default()
        },
    };
    rt.key(k());
    rt.key_up(k());
    rt.frame(1. / 60.);
    rt.frame(1. / 60.);
}
#[test]
fn phase2_composition() {
    let mut rt = reader();
    let (x, y) = rt.find("draft").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let orig = "🌿 Old: trial\n東京 New: trial!";
    rt.paste(orig);
    settle(&mut rt);
    let start = orig.rfind("trial").unwrap();
    rt.state.draft.set_selection(start, start + 5);
    rt.invalidate();
    settle(&mut rt);
    rt.ime(rune::Ime::Preedit("に".into(), Some((0, 3)), vec![]));
    append(&mut rt, "new");
    assert!(rt.state.draft.is_composing());
    rt.ime(rune::Ime::Commit("日本".into()));
    settle(&mut rt);
    let next = "🌿 Old: trial\n東京 New: 日本!";
    assert_eq!(rt.state.draft.text, next);
    cmd_z(&mut rt, false);
    assert_eq!(rt.state.draft.text, orig);
    eprintln!(
        "after undo selected={:?} anchor={} focus={} original={}",
        rt.state.draft.selected(),
        rt.state.draft.anchor,
        rt.state.draft.focus,
        start
    );
    assert_eq!(rt.state.draft.selected(), "trial");
    assert_eq!(rt.state.draft.anchor, start);
    cmd_z(&mut rt, true);
    assert_eq!(rt.state.draft.text, next);
}
#[test]
fn phase2_repeated_pin() {
    let a = "A: trial\n";
    let b = "B: trial\n";
    let c = "C: trial\n";
    let orig = format!("{a}{b}{c}");
    let mut e = TextEdit::new(&orig);
    let start = orig.find("B: ").unwrap() + 3;
    e.set_selection(start, start + 5);
    e.set_mark(rune::Mark::Bold);
    e.set_caret(0);
    e.insert("D: trial\n");
    assert_eq!(&e.text[start..start + 5], "trial");
    assert_eq!(&e.text[start - 3..start], "A: ");
    let verify = |e: &mut TextEdit| {
        let k = e.text.find("B: ").unwrap() + 3;
        e.set_selection(k, k + 5);
        assert!(e.has_mark(&rune::Mark::Bold));
        e.set_selection(start, start + 5);
        if k != start {
            assert!(!e.has_mark(&rune::Mark::Bold));
        }
    };
    verify(&mut e);
    e.undo();
    assert_eq!(e.text, orig);
    verify(&mut e);
    e.redo();
    verify(&mut e);
}
#[test]
fn phase2_long() {
    let mut rt = reader();
    let (x, y) = rt.find("draft").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let line = "Trial ends 1 September. 首回 🌿 $20 on 2 September.\n";
    for n in [40, 1000] {
        let doc = line.repeat(n);
        rt.state.draft.replace_text(&doc);
        rt.state.draft.set_caret(doc.len() / 2);
        rt.invalidate();
        rt.frame(1. / 60.);
        rt.frame(1. / 60.);
        let mut sample = vec![];
        for _ in 0..15 {
            let now = std::time::Instant::now();
            rt.key(KeyEvent {
                key: Key::Text("a".into()),
                mods: Default::default(),
            });
            rt.frame(1. / 60.);
            rt.frame(1. / 60.);
            sample.push(now.elapsed());
        }
        sample.sort();
        eprintln!(
            "lines={n} bytes={} median={:?} max={:?}",
            doc.len(),
            sample[7],
            sample[14]
        );
        assert_eq!(
            rt.state.draft.text,
            format!(
                "{}{}{}",
                line.repeat(n / 2),
                "a".repeat(15),
                line.repeat(n / 2)
            )
        );
    }
}
#[test]
fn phase2_quoted_pin() {
    fn target(doc: &str) -> Option<usize> {
        let mut candidates = doc.match_indices("B: trial\n");
        let start = candidates.next()?.0 + 3;
        candidates.next().is_none().then_some(start)
    }
    let mut e = TextEdit::new("A: trial\nB: trial\nC: trial\n");
    let old = target(&e.text).unwrap();
    let mut move_it = |e: &mut TextEdit| {
        let from = e.text.find("B: trial\n").unwrap();
        e.set_selection(from, from + 9);
        let part = e.selected().to_string();
        e.insert("");
        e.set_caret(0);
        e.insert(&part);
    };
    e.undo_group(&mut move_it);
    assert_eq!(&e.text[old..old + 5], "trial");
    assert_eq!(target(&e.text), Some(3));
    e.undo();
    assert_eq!(target(&e.text), Some(old));
    e.redo();
    assert_eq!(target(&e.text), Some(3));
    e.set_caret(0);
    e.insert("B: trial\n");
    assert_eq!(target(&e.text), None);
}
#[test]
fn phase2_page() {
    let doc = (0..600)
        .map(|i| format!("## Section {i}\n\n- **Trial** 🌿 東京 {i} ends next Wednesday.\n\n"))
        .collect::<String>();
    let mut rt = Runtime::new(
        State::new(Ok(decode(&fixture(), "t").unwrap())),
        |s: &State, _: &mut Cx<State>| {
            rune::auto_grow(
                text_input(&s.draft, TextStyle::new(15., 400.))
                    .key("doc")
                    .on_edit(|s: &mut State| &mut s.draft)
                    .w_full(),
                30,
                30,
            )
            .key("page")
        },
        (960., 800.),
        Env::new(false, 2.),
    );
    settle(&mut rt);
    let (x, y) = rt.find("doc").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    rt.paste(&doc);
    settle(&mut rt);
    let end = rt.scroll_offset_f64("page").unwrap().1;
    let a = doc.find("## Section 300\n").unwrap();
    let b = doc.find("## Section 303\n").unwrap();
    rt.state.draft.set_selection(a, b);
    rt.invalidate();
    settle(&mut rt);
    let mid = rt.scroll_offset_f64("page").unwrap().1;
    eprintln!("bytes {} scroll end {end} mid {mid}", doc.len());
    assert_eq!(rt.state.draft.selected(), &doc[a..b]);
    let [_, y, _, h] = rt.input_caret("doc").unwrap();
    let center = rt.find("page").unwrap().1;
    eprintln!("focus y={y} center={center} height={h}");
    rt.update(|_, tx| tx.scroll_to_y("page", mid as f32 + y + h / 2. - center));
    settle(&mut rt);
    let actual = rt.input_caret("doc").unwrap()[1];
    eprintln!("new y={actual}");
    assert!((actual + h / 2. - center).abs() < 2.);
    assert_eq!(rt.state.draft.selected(), &doc[a..b]);
    rt.paste("## Replacement\n");
    settle(&mut rt);
    let after = rt.scroll_offset_f64("page").unwrap().1;
    eprintln!("after paste {after}");
    assert!(after > 0. && after < end);
    assert_eq!(
        rt.state.draft.text,
        format!("{}## Replacement\n{}", &doc[..a], &doc[b..])
    );
    cmd_z(&mut rt, false);
    assert_eq!(rt.state.draft.text, doc);
    assert_eq!(rt.state.draft.selected(), &doc[a..b]);
}
#[test]
fn phase2_cross() {
    let mut rt = reader();
    let points: Vec<_> = (0..35)
        .filter_map(|i| rt.find(&format!("body-{i}")))
        .filter(|(_, y)| *y > 78. && *y < 315.)
        .collect();
    let (x, y) = points[0];
    let (u, v) = points[1];
    rt.pointer_down(x, y);
    rt.pointer_move(u, v);
    rt.pointer_up(u, v);
    settle(&mut rt);
    let text = rt.selected_text().unwrap();
    eprintln!("cross {text:?}");
    assert!(text.contains("window.") && text.contains("Message"));
    append(&mut rt, "incoming");
    assert_eq!(rt.selected_text(), Some(text));
}
#[test]
fn phase2_rich_move() {
    let mut e = TextEdit::new("A: trial\nB: trial\nC: trial\n").rich();
    e.set_selection(12, 17);
    e.set_mark(rune::Mark::Bold);
    e.set_selection(9, 18);
    assert!(e.drag_selection_to(0, false));
    for (i, expected) in ["BAC", "ABC", "BAC"].iter().enumerate() {
        if i == 1 {
            e.undo();
        } else if i == 2 {
            e.redo();
        }
        assert_eq!(
            e.text,
            expected
                .chars()
                .map(|c| format!("{c}: trial\n"))
                .collect::<String>()
        );
        for (row, label) in expected.chars().enumerate() {
            let at = row * 9 + 3;
            e.set_selection(at, at + 5);
            assert_eq!(e.has_mark(&rune::Mark::Bold), label == 'B');
        }
    }
}
