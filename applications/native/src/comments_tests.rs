//! The old app's cases for reading comments and finding their text again (doc-page.test.ts).

use super::*;
use crate::local::json;

const BODY: &str = "Trials run 14 days.\n\n- Most cancellations happen on day 13.";
const LINE: &str = "Most cancellations happen on day 13.";

fn message(id: &str, pin: &str, words: &str, minute: u8, more: &str) -> Value {
    let start = utf16(&BODY[..BODY.find(words).unwrap()]);
    let anchor = format!(
        r#"{{"id":"{pin}","part":"doc","label":{},"spot":{{"kind":"range","start":{start},"end":{}}}}}"#,
        Value::from(words),
        start + utf16(words),
    );
    json(&format!(
        r#"{{"id":"{id}","type":"plain","senderId":"finn","createdAt":"2026-09-01T10:{minute:02}:00Z"{more},"payload":{{"text":"{pin}","anchor":{anchor}}}}}"#
    ))
    .unwrap()
}

fn found_in(body: &str, comment: Comment) -> Option<Range<usize>> {
    locate(body, &[comment]).remove(0)
}

fn one(words: &str) -> Comment {
    comments_of(&[message("m1", "c1", words, 1, "")], "doc").remove(0)
}

#[test]
fn a_comment_is_the_messages_of_one_pin_and_the_newest_pin_says_what_it_covers() {
    let mut elsewhere = message("m7", "c4", LINE, 8, "");
    let raw = elsewhere
        .to_string()
        .replace(r#""part":"doc""#, r#""part":"other""#);
    elsewhere = json(&raw).unwrap();
    let review = json(
        r#"{"id":"m2","type":"plain","createdAt":"2026-09-01T10:02:00Z","payload":{"text":"x","anchor":{"id":"r","part":"doc","label":"x","review":"r1"}}}"#,
    )
    .unwrap();
    let said = json(
        r#"{"id":"m5","type":"plain","createdAt":"2026-09-01T10:05:00Z","payload":{"text":"on nothing"}}"#,
    )
    .unwrap();
    let messages = [
        message("m4", "c1", "day 13", 4, ""),
        message("m1", "c1", LINE, 1, ""),
        review,
        message("m3", "c2", "Trials run 14 days.", 3, ""),
        said,
        message(
            "m6",
            "c3",
            LINE,
            6,
            r#","deletedAt":"2026-09-01T10:07:00Z""#,
        ),
        elsewhere,
    ];
    let comments = comments_of(&messages, "doc");
    let shape: Vec<_> = comments
        .iter()
        .map(|c| {
            let ids: Vec<_> = c.messages.iter().map(|m| m.id.as_str()).collect();
            (c.id.as_str(), ids, c.label.as_str())
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("c1", vec!["m1", "m4"], "day 13"),
            ("c2", vec!["m3"], "Trials run 14 days.")
        ]
    );
    let done = message(
        "m1",
        "c1",
        LINE,
        1,
        r#","resolvedAt":"2026-09-01T10:02:00Z""#,
    );
    assert!(comments_of(&[done], "doc")[0].resolved);
}

#[test]
fn a_comments_text_is_found_where_it_is_now() {
    let found = |body: &str| found_in(body, one(LINE)).map(|r| body[r].to_owned());
    assert_eq!(found(BODY), Some(LINE.into()));
    assert_eq!(
        found(&format!("A new first line. 😀\n\n{BODY}")),
        Some(LINE.into())
    );
    assert_eq!(found("Something else entirely."), None);

    let to = "Most cancellations happen on day 13, and 1 in 5 decide on days 11–14.";
    let applied = json(&format!(
        r#"{{"id":"m2","type":"plain","createdAt":"2026-09-01T10:02:00Z","payload":{{"text":"c1","anchor":{{"id":"c1","part":"doc","label":"{LINE}","spot":{{"kind":"range","start":23,"end":59}}}},"change":{{"from":"{LINE}","to":"{to}","settled":{{"state":"applied","by":"x"}}}}}}}}"#
    ))
    .unwrap();
    let comment = comments_of(&[applied], "doc").remove(0);
    let body = BODY.replace(LINE, to);
    assert_eq!(found_in(&body, comment).map(|r| &body[r]), Some(to));
}

/// "Intro **bold** end\n\n- item": the editor holds the words without the marks.
#[test]
fn a_place_in_the_markdown_is_a_place_in_the_editor() {
    let md = "Intro **bold** end\n\n- item";
    let blocks = hyperidle_editor::Editor::load(md).blocks().to_vec();
    let segments = Segments::of(&blocks, md);
    let range = |from: &str, to: usize| {
        let start = md.find(from).unwrap();
        segments.range(&(start..to))
    };
    let end = md.len();
    // A character inside a word.
    assert_eq!(range("old", end), Some((Pos::new(0, 7), Pos::new(1, 4))));
    // The start of a mark's syntax snaps forward, the end of it back, a list's marker forward.
    let bold_end = md.find("** end").unwrap() + 1;
    assert_eq!(
        range("**bold", bold_end),
        Some((Pos::new(0, 6), Pos::new(0, 10)))
    );
    assert_eq!(range("- item", end), Some((Pos::new(1, 0), Pos::new(1, 4))));
    assert_eq!(range("Intro", 0), None);
}

#[test]
fn a_task_sits_in_the_comment_that_last_named_its_owner_else_the_last_one_spoken_in() {
    let mention = |id: &str, pin: &str, minute, who: &str| {
        let message = message(id, pin, LINE, minute, "");
        if who.is_empty() {
            return message;
        }
        let refs = format!(
            r#""refs":[{{"kind":"mention","identityId":"{who}","sourceText":"@{who}"}}],"anchor""#
        );
        json(&message.to_string().replace(r#""anchor""#, &refs)).unwrap()
    };
    let comments = comments_of(
        &[
            mention("m1", "c1", 1, "builder"),
            mention("m2", "c2", 2, ""),
            mention("m3", "c3", 5, "builder"),
        ],
        "doc",
    );
    let task = |id: &str, owner: &str, minute: u8| Task {
        id: id.into(),
        title: id.into(),
        owner: owner.into(),
        state: "proposed".into(),
        created: format!("2026-09-01T10:{minute:02}:00Z"),
    };
    let tasks = [
        task("t1", "builder", 3),
        task("t2", "growth", 4),
        task("t3", "builder", 6),
    ];
    let mut placed: Vec<_> = tasks_in(&comments, &tasks)
        .into_iter()
        .map(|(c, t)| (c, t.iter().map(|t| t.id.clone()).collect::<Vec<_>>()))
        .collect();
    placed.sort();
    let want = [("c1", "t1"), ("c2", "t2"), ("c3", "t3")];
    assert_eq!(
        placed,
        want.map(|(c, t)| (c.to_owned(), vec![t.to_owned()]))
    );
}

#[test]
fn of_two_copies_the_nearer_to_the_pin_is_covered() {
    let far = "x".repeat(900);
    let body = format!("same{far}same é same");
    let at = |start| find_pin(&body, "same", (start, start + 4)).map(|r| r.start);
    assert_eq!(at(1), Some(0));
    assert_eq!(at(500), Some(904));
    assert_eq!(at(400), Some(0));
    assert_eq!(at(9000), Some(body.rfind("same").unwrap()));
    assert_eq!(find_pin(&body, "none", (0, 4)), None);
}

#[test]
fn nearest_counts_utf16_and_a_spot_inside_an_emoji_does_not_shift_later_pins() {
    let mut first = one("Trials");
    first.label = "🦀".into();
    first.spot = (1, 3);
    let mut second = one("days");
    second.label = "a".into();
    second.spot = (5, 6);
    assert_eq!(
        locate("🦀 🦀aa", &[first, second]),
        [Some(0..4), Some(9..10)]
    );
    assert_eq!(find_pin("a 🦀  a", "a", (3, 4)), Some(0..1));
}

/// doc-page.test.ts "between the stored text and the editor's positions", `toMd`.
#[test]
fn a_place_in_the_document_reads_back_as_the_same_place_in_the_text() {
    let md = "Intro **bold** end\n\n- item";
    let blocks = hyperidle_editor::Editor::load(md).blocks().to_vec();
    let segments = Segments::of(&blocks, md);
    let at = |word| md.find(word).unwrap();
    // Inside a word, and the end of the text.
    assert_eq!(
        segments.text(Pos::new(0, 8), Pos::new(1, 4)),
        Some(at("ld**")..md.len())
    );
    // A place between runs is in the run that ends there, as the old editor's is.
    assert_eq!(
        segments.text(Pos::new(0, 6), Pos::new(0, 10)),
        Some(6..at("**bold") + 6)
    );
    assert_eq!(segments.text(Pos::new(0, 8), Pos::new(0, 8)), None);
}

/// Think.tsx `blockRange`: a rule or an empty line holds no words to comment on.
#[test]
fn a_block_with_no_words_gives_no_stretch() {
    let md = "One\n\n---\n\nTwo";
    let blocks = hyperidle_editor::Editor::load(md).blocks().to_vec();
    let segments = Segments::of(&blocks, md);
    assert_eq!(segments.text(Pos::new(1, 0), Pos::new(1, 0)), None);
    assert_eq!(segments.text(Pos::new(2, 0), Pos::new(2, 3)), Some(10..13));
}

#[test]
fn a_spot_and_its_bytes_count_the_same_words() {
    let text = "a 😀 é end";
    let range = 2..text.len() - 4;
    assert_eq!(spot_units(text, &range), (2, 6));
    assert_eq!(spot_bytes(text, (2, 6)), range);
}

/// The change a message pinned to `words` of [`BODY`] proposes.
fn proposed(words: &str, from: &str, to: &str) -> Change {
    let raw = message("m1", "c1", words, 1, "").to_string().replace(
        r#""text":"c1""#,
        &format!(
            r#""text":"c1","change":{{"from":{},"to":{}}}"#,
            Value::from(from),
            Value::from(to)
        ),
    );
    let mut comment = comments_of(&[json(&raw).unwrap()], "doc").remove(0);
    comment.messages.remove(0).change.unwrap()
}

// doc-page.test.ts `applying a proposed change`.
#[test]
fn a_change_is_applied_where_its_text_is_now_and_refused_when_it_changed() {
    let change = proposed(LINE, LINE, "Day 13.");
    let done = Some("Trials run 14 days.\n\n- Day 13.".to_owned());
    assert_eq!(change.applied_to(BODY), done);
    assert_eq!(
        change.applied_to(&format!("A new first line. 😀\n\n{BODY}")),
        done.map(|done| format!("A new first line. 😀\n\n{done}"))
    );
    assert_eq!(change.applied_to("Something else entirely."), None);
    assert_eq!(
        proposed(LINE, "Most people stay.", "x").applied_to(BODY),
        None
    );
    // Nothing for `to` takes the text out.
    let gone = proposed(LINE, LINE, "").applied_to(BODY).unwrap();
    assert_eq!(gone, "Trials run 14 days.\n\n- ");
}

#[test]
fn the_lines_of_a_change_are_the_gone_ones_then_the_new_ones() {
    let lines = |from, to| {
        proposed(LINE, from, to)
            .lines()
            .iter()
            .map(|(kind, line)| (*kind, line.to_string()))
            .collect::<Vec<_>>()
    };
    let said = |kind, line: &str| (kind, line.to_owned());
    assert_eq!(
        lines("a\nb\n\nc", "a\n\nB\nc"),
        [
            said(Line::Out, "b"),
            said(Line::Out, ""),
            said(Line::Same, "a"),
            said(Line::In, "B"),
            said(Line::Same, "c"),
        ]
    );
    assert_eq!(lines("a", ""), [said(Line::Out, "a")]);
}
