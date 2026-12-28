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
