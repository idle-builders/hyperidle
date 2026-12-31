//! The checker is a plain function here, so no test depends on this Mac's dictionaries.

use super::*;
use std::cell::RefCell;

thread_local! {
    static ASKED: RefCell<Vec<(String, Answer)>> = const { RefCell::new(Vec::new()) };
}

/// Keeps what is asked; a test answers when it likes.
fn later(text: &str, answer: Answer) {
    ASKED.with_borrow_mut(|a| a.push((text.to_owned(), answer)));
}

fn asked() -> Vec<String> {
    ASKED.with_borrow(|a| a.iter().map(|(text, _)| text.clone()).collect())
}

/// The checker answers everything it was asked: each `sentnce` and `mistke` is wrong.
fn answer(s: &mut Spelling) {
    for (text, answer) in ASKED.with_borrow_mut(std::mem::take) {
        let mut found: Vec<Range<usize>> = ["sentnce", "mistke"]
            .iter()
            .flat_map(|w| text.match_indices(w).map(|(i, w)| i..i + w.len()))
            .collect();
        found.sort_by_key(|r| r.start);
        answer(found);
    }
    s.take(0.);
}

fn focused() -> Spelling {
    ASKED.with_borrow_mut(Vec::clear);
    let mut s = Spelling::new(later);
    s.focused(0.);
    s
}

/// The words marked under `text`.
fn marked<'a>(s: &mut Spelling, text: &'a str, now: f64) -> Vec<&'a str> {
    s.take(now);
    let found = s.block(0, text);
    found
        .iter()
        .flat_map(|marks| marks.iter())
        .map(|r| &text[r.clone()])
        .collect()
}

fn edit(s: &mut Spelling, old: &str, new: &[&str], typed: Option<&str>, now: f64) {
    let new: Vec<String> = new.iter().map(|t| t.to_string()).collect();
    s.changed(
        0,
        &[old.to_owned()],
        &new,
        typed.map(|word| new.iter().position(|t| t == word).unwrap()),
        now,
    );
}

#[test]
fn a_text_is_asked_about_once_and_marked_when_the_answer_is_in() {
    let mut s = focused();
    assert!(marked(&mut s, "a sentnce", 0.).is_empty());
    assert!(marked(&mut s, "a sentnce", 0.).is_empty());
    assert!(marked(&mut s, "   ", 0.).is_empty());
    assert_eq!(asked(), ["a sentnce"]);
    assert!(!s.arrived());
    answer(&mut s);
    assert_eq!(marked(&mut s, "a sentnce", 0.), ["sentnce"]);
}

#[test]
fn nothing_is_checked_before_the_text_first_has_the_focus() {
    let mut s = focused();
    s.reset();
    assert!(marked(&mut s, "a sentnce", 0.).is_empty());
    assert!(asked().is_empty());
    s.focused(0.);
    marked(&mut s, "a sentnce", 0.);
    assert_eq!(asked(), ["a sentnce"]);
}

#[test]
fn an_answer_for_a_text_that_changed_is_not_drawn_on_the_new_one() {
    let mut s = focused();
    marked(&mut s, "a sentnce", 0.);
    edit(&mut s, "a sentnce", &["xx a sentnce"], None, 0.);
    let late = ASKED.with_borrow_mut(std::mem::take);
    for (_, answer) in late {
        answer(vec![2..9]);
    }
    s.take(0.);
    assert!(marked(&mut s, "xx a sentnce", 0.).is_empty());
    answer(&mut s);
    assert_eq!(marked(&mut s, "xx a sentnce", 0.), ["sentnce"]);
}

#[test]
fn the_word_being_typed_waits_for_a_space_or_a_second() {
    let mut s = focused();
    marked(&mut s, "a mistke ", 0.);
    answer(&mut s);
    marked(&mut s, "a mistke ", 0.);
    edit(
        &mut s,
        "a mistke ",
        &["a mistke sentnce"],
        Some("a mistke sentnce"),
        10.,
    );
    // The word before stays marked, and the text is not yet asked about.
    assert_eq!(marked(&mut s, "a mistke sentnce", 10.5), ["mistke"]);
    assert!(asked().is_empty());
    marked(&mut s, "a mistke sentnce", 10. + SETTLE);
    answer(&mut s);
    assert_eq!(
        marked(&mut s, "a mistke sentnce", 11.1),
        ["mistke", "sentnce"]
    );
    // A space ends it at once.
    edit(
        &mut s,
        "a mistke sentnce",
        &["a mistke sentnce "],
        None,
        12.,
    );
    assert_eq!(
        marked(&mut s, "a mistke sentnce ", 12.),
        ["mistke", "sentnce"]
    );
    assert_eq!(asked(), ["a mistke sentnce "]);
}

#[test]
fn typing_in_a_marked_word_takes_its_mark_away() {
    let mut s = focused();
    marked(&mut s, "sentnce mistke", 0.);
    answer(&mut s);
    marked(&mut s, "sentnce mistke", 0.);
    edit(
        &mut s,
        "sentnce mistke",
        &["senxtnce mistke"],
        Some("senxtnce mistke"),
        1.,
    );
    assert_eq!(marked(&mut s, "senxtnce mistke", 1.), ["mistke"]);
}

#[test]
fn marks_move_with_the_words_that_stayed() {
    for (old, new, kept) in [
        (
            "a sentnce",
            &["very a sentnce"][..],
            &[&["sentnce"][..]][..],
        ),
        ("a sentnce", &["a sentnce, then"], &[&["sentnce"]]),
        ("a sentnce", &["a sentncex"], &[&[]]),
        ("a sentnce", &["a xsentnce"], &[&[]]),
        ("a sentnce", &["a sentn"], &[&[]]),
        // A new line in the middle: each half keeps its own.
        (
            "sentnce and mistke",
            &["sentnce and", " mistke"],
            &[&["sentnce"], &["mistke"]],
        ),
        ("👍 sentnce", &["👍👍 sentnce"], &[&["sentnce"]]),
        ("é sentnce", &["ê sentnce"], &[&["sentnce"]]),
    ] {
        let mut s = focused();
        marked(&mut s, old, 0.);
        answer(&mut s);
        marked(&mut s, old, 0.);
        edit(&mut s, old, new, None, 0.);
        let found: Vec<Vec<&str>> = new.iter().map(|t| marked(&mut s, t, 0.)).collect();
        assert_eq!(found, kept, "{old:?} to {new:?}");
    }
}

#[test]
fn places_in_utf_16_become_places_in_the_text() {
    let text = "👍 é sentnce";
    let found = bytes(
        text,
        [(0, 2), (3, 1), (5, 7), (1, 3), (5, 70), (usize::MAX, 2)].into_iter(),
    );
    let words: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
    assert_eq!(words, ["👍", "é", "sentnce"]);
    // ASCII has its own way through: empty places and ones past the end drop there too.
    let found = bytes(
        "teh end",
        [(0, 3), (3, 0), (4, 3), (5, 3), (usize::MAX, 2)].into_iter(),
    );
    assert_eq!(found, [0..3, 4..7]);
}

#[test]
fn a_huge_text_and_an_answer_after_the_page_closed_are_no_trouble() {
    let mut s = focused();
    let huge = "👍 sentnce ".repeat(100_000);
    marked(&mut s, &huge, 0.);
    answer(&mut s);
    assert_eq!(marked(&mut s, &huge, 0.).len(), 100_000);
    edit(
        &mut s,
        &huge,
        &[&format!("{huge}x")],
        Some(&format!("{huge}x")),
        0.,
    );
    assert_eq!(marked(&mut s, &format!("{huge}x"), 0.).len(), 100_000);
    marked(&mut s, "a mistke", 0.);
    drop(s);
    for (_, answer) in ASKED.with_borrow_mut(std::mem::take) {
        answer(Vec::from([0..1]));
    }
}

#[test]
fn a_late_answer_only_belongs_to_its_document() {
    let mut s = focused();
    marked(&mut s, "sentnce", 0.);
    let (_, late) = ASKED.with_borrow_mut(|a| a.pop().unwrap());
    edit(&mut s, "sentnce", &["word"], None, 0.);
    edit(&mut s, "word", &["sentnce"], None, 0.);
    late(vec![0..7]);
    assert!(s.arrived());
    s.take(0.);
    assert_eq!(marked(&mut s, "sentnce", 0.), ["sentnce"]);
    marked(&mut s, "mistke", 0.);
    s.reset();
    s.focused(0.);
    answer(&mut s);
    assert!(marked(&mut s, "mistke", 0.).is_empty());
}

#[test]
fn a_long_document_does_not_keep_asking_about_unanswered_words() {
    let mut s = focused();
    for _ in 0..2 {
        for i in 0..5000 {
            marked(&mut s, &format!("line {i}"), 0.);
        }
    }
    assert_eq!(asked().len(), 5000);
}

#[test]
fn only_the_copy_being_typed_waits_and_earlier_marks_stay_until_the_reply() {
    let mut s = focused();
    s.block(1, "mistke sentnce");
    s.block(0, "mistke ");
    answer(&mut s);
    edit(
        &mut s,
        "mistke ",
        &["mistke sentnce"],
        Some("mistke sentnce"),
        1.,
    );
    assert_eq!(s.block(1, "mistke sentnce").unwrap().len(), 2);
    assert_eq!(s.block(0, "mistke sentnce").unwrap().len(), 1);
    edit(
        &mut s,
        "mistke sentnce",
        &["mistke sentncex"],
        Some("mistke sentncex"),
        1.,
    );
    assert_eq!(marked(&mut s, "mistke sentncex", 2.), ["mistke"]);
}

thread_local! {
    /// What [`Spelling::default`] asks: nothing, unless a test gives it [`later`].
    pub(super) static CHECK: std::cell::Cell<Check> = const { std::cell::Cell::new(never) };
}

/// The words a field of the old app would show marked, drawn at `now`.
fn drawn(field: &mut Plain, edit: &TextEdit, one_line: bool, now: f64) -> Vec<String> {
    answer(&mut field.spelling);
    let marks = field.draw(edit, one_line, now);
    marks
        .iter()
        .flat_map(|marks| marks.iter())
        .map(|r| edit.text[r.clone()].to_owned())
        .collect()
}

/// Draws until the checker has answered.
fn shown(field: &mut Plain, edit: &TextEdit, one_line: bool, now: f64) -> Vec<String> {
    drawn(field, edit, one_line, now);
    drawn(field, edit, one_line, now)
}

fn typed(edit: &mut TextEdit, text: &str) {
    edit.insert(text);
}

#[test]
fn a_field_is_marked_from_its_focus_and_one_line_only_while_it_has_it() {
    ASKED.with_borrow_mut(Vec::clear);
    for one_line in [true, false] {
        let mut edit = TextEdit::new("a sentnce ");
        let mut field = Plain::new(&edit, Spelling::new(later));
        assert!(shown(&mut field, &edit, one_line, 0.).is_empty());
        edit.focused = true;
        assert_eq!(shown(&mut field, &edit, one_line, 0.), ["sentnce"]);
        edit.focused = false;
        let left = shown(&mut field, &edit, one_line, 0.);
        assert_eq!(left.is_empty(), one_line, "{left:?}");
        edit.focused = true;
        assert_eq!(shown(&mut field, &edit, one_line, 0.), ["sentnce"]);
    }
}

#[test]
fn a_typed_word_waits_for_a_space_or_a_second_and_an_unchanged_text_asks_nothing() {
    ASKED.with_borrow_mut(Vec::clear);
    let mut edit = TextEdit::default();
    edit.focused = true;
    let mut field = Plain::new(&edit, Spelling::new(later));
    drawn(&mut field, &edit, false, 0.);
    typed(&mut edit, "mistke");
    assert!(shown(&mut field, &edit, false, 1.).is_empty());
    assert!(asked().is_empty(), "nothing is asked while it is typed");
    assert_eq!(shown(&mut field, &edit, false, 2.), ["mistke"]);
    typed(&mut edit, " sentnce");
    assert_eq!(shown(&mut field, &edit, false, 2.1), ["mistke"]);
    typed(&mut edit, " ");
    assert_eq!(shown(&mut field, &edit, false, 2.2), ["mistke", "sentnce"]);
    drawn(&mut field, &edit, false, 9.);
    assert!(asked().is_empty());
    // Sent: the box is empty.
    edit.clear();
    assert!(shown(&mut field, &edit, false, 9.1).is_empty());
}

#[test]
fn text_put_in_unfocused_waits_for_the_focus() {
    ASKED.with_borrow_mut(Vec::clear);
    let mut edit = TextEdit::default();
    edit.focused = true;
    let mut field = Plain::new(&edit, Spelling::new(later));
    drawn(&mut field, &edit, false, 0.);
    edit.focused = false;
    edit.text = "a sentnce ".into();
    assert!(shown(&mut field, &edit, false, 5.).is_empty());
    edit.focused = true;
    assert_eq!(shown(&mut field, &edit, false, 5.), ["sentnce"]);
}

#[test]
fn the_shared_fields_of_the_app_are_checked_but_not_an_apps_page() {
    use crate::design::{compose, controls, margin, surfaces};
    use rune::{El, Env, Key, KeyEvent, Runtime, col};

    struct Fields([TextEdit; 8]);
    const KEYS: [&str; 8] = [
        "in",
        "reply",
        "grow",
        "area",
        "say",
        "link",
        "comment-change",
        "reject-reason",
    ];
    fn view(s: &Fields, _: &mut rune::Cx<Fields>) -> El {
        let [a, b, c, d, e, f, g, h] = &s.0;
        col()
            .w(400.)
            .h(1200.)
            .child(controls::input(a, KEYS[0], "In").on_edit(|s: &mut Fields| &mut s.0[0]))
            .child(controls::reply(b, KEYS[1], "Reply", "").on_edit(|s: &mut Fields| &mut s.0[1]))
            .child(controls::growing(c, KEYS[2], "Grow", true, |f| {
                f.on_edit(|s: &mut Fields| &mut s.0[2])
            }))
            .child(
                controls::area(d, KEYS[3], "Area", "", 80.).on_edit(|s: &mut Fields| &mut s.0[3]),
            )
            .child(
                compose::message_field(e, KEYS[4], "Say", "").on_edit(|s: &mut Fields| &mut s.0[4]),
            )
            .child(compose::link_field(f, KEYS[5]).on_edit(|s: &mut Fields| &mut s.0[5]))
            .child(margin::line_typed(g, |f| {
                f.on_edit(|s: &mut Fields| &mut s.0[6])
            }))
            .child(surfaces::reject(
                h,
                "Ada",
                120.,
                |f| f.on_edit(|s: &mut Fields| &mut s.0[7]),
                |_: &mut Fields, _, _| {},
                |_, _| {},
                |_, _| {},
            ))
    }

    ASKED.with_borrow_mut(Vec::clear);
    CHECK.set(later);
    let edits = std::array::from_fn(|i| TextEdit::new(KEYS[i]));
    let mut rt = Runtime::new(Fields(edits), view, (400., 1200.), Env::new(false, 2.));
    rt.frame(0.);
    assert!(asked().is_empty(), "nothing before the focus");
    // The keyboard goes through every field, and the buttons between.
    for _ in 0..24 {
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Default::default(),
        });
        rt.frame(0.);
    }
    let asked = asked();
    let missed: Vec<_> = KEYS
        .iter()
        .filter(|k| !asked.iter().any(|a| a == *k))
        .collect();
    assert!(missed.is_empty(), "{missed:?} {asked:?}");
    CHECK.set(never);
}

#[cfg(target_os = "macos")]
#[test]
fn a_late_answer_wakes_the_welcome_screen_once() {
    CHECK.set(later);
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut state = crate::initial(home.path().to_owned());
    state.navigation.welcome = Some(crate::onboarding::Welcome::new(home.path()));
    let mut rt = rune::Runtime::new(state, crate::view, (800., 600.), rune::Env::new(false, 2.));
    let mut edit = TextEdit::new("mistke");
    edit.focused = true;
    let _ = crate::design::controls::input(&edit, "address", "Workspace address");
    ASKED.with_borrow_mut(|a| a.pop().unwrap().1(vec![0..6]));
    rt.update(|s, tx| {
        assert!(crate::poll(s, 0., tx));
        assert!(!crate::poll(s, 0., tx));
    });
}

#[test]
fn two_fields_with_one_key_keep_separate_answers_and_retire_when_closed() {
    CHECK.set(later);
    let mut first = TextEdit::new("mistke");
    let mut second = TextEdit::new("sentnce");
    first.focused = true;
    second.focused = true;
    for edit in [&first, &second, &first] {
        let _ = crate::design::controls::input(edit, "name", "Name");
    }
    assert_eq!(asked(), ["mistke", "sentnce"]);
    begin_frame();
    let _ = crate::design::controls::input(&second, "name", "Name");
    begin_frame();
    for edit in [&second, &first] {
        let _ = crate::design::controls::input(edit, "name", "Name");
    }
    assert_eq!(asked(), ["mistke", "sentnce", "mistke"]);
}
