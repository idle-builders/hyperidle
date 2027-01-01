//! Two people in one document: a stand-in server that keeps one text, as `type_document` does,
//! and editors that write into it by turns.

use super::*;
use crate::live::{Event, Live as Connection, Order};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Doc {
    title: String,
    body: String,
    status: String,
    version: u64,
    /// What each write key was answered, as the server keeps it.
    answered: HashMap<String, String>,
    /// How many answers still get lost on their way back, after the write was made.
    lose: usize,
    /// Every write asked for, with its key.
    asked: Vec<(Value, String)>,
}

type Shared = Arc<Mutex<Doc>>;

fn shared(body: &str) -> Shared {
    Arc::new(Mutex::new(Doc {
        title: "Pricing".into(),
        body: body.into(),
        status: "active".into(),
        version: 1,
        ..Doc::default()
    }))
}

fn page(doc: &Doc) -> String {
    with(&[
        ("title", &doc.title),
        ("body", &doc.body),
        ("status", &doc.status),
    ])
    .replace(r#""version":1"#, &format!(r#""version":{}"#, doc.version))
}

fn write(doc: &mut Doc, action: &str, input: &Value) -> String {
    let of = |key: &str, was: &str| word(input, key).unwrap_or(was).to_owned();
    let (title, body) = (of("title", &doc.title), of("body", &doc.body));
    let status = of("status", &doc.status);
    let same = title == doc.title && body == doc.body && status == doc.status;
    if !(same && action == "type_document") && version(input) != Some(doc.version) {
        let theirs: Value = crate::reader::object([
            ("id", "d1".into()),
            ("version", doc.version.into()),
            ("title", doc.title.as_str().into()),
            ("body", doc.body.as_str().into()),
        ]);
        // Only a refused `type_document` tells the text.
        let theirs = match action {
            "type_document" => format!(r#","document":{theirs}"#),
            _ => String::new(),
        };
        return format!(
            r#"={{"ok":false,"problems":[{{"code":"stale","message":"Stale."{theirs}}}]}}"#
        );
    }
    if !same {
        (doc.title, doc.body, doc.status) = (title, body, status);
        doc.version += 1;
    }
    format!(r#"{{"document":{{"id":"d1","version":{}}}}}"#, doc.version)
}

/// A window with the shared document opened to be written.
fn join(doc: &Shared) -> Live {
    let mut live = app(&page(&doc.lock().unwrap()));
    let held = doc.clone();
    live.serve(Box::new(move |action, input, key| {
        let mut doc = held.lock().unwrap();
        match action {
            "open_document" => Some(page(&doc)),
            "type_document" | "edit_document" => {
                let (input, key) = (body(input), key.unwrap_or_default().to_owned());
                doc.asked.push((input.clone(), key.clone()));
                if let Some(said) = doc.answered.get(&key) {
                    return Some(said.clone());
                }
                let said = write(&mut doc, action, &input);
                doc.answered.insert(key, said.clone());
                if doc.lose > 0 {
                    doc.lose -= 1;
                    return Some("@502 Bad Gateway\nlost".into());
                }
                Some(said)
            }
            _ => None,
        }
    }));
    go(&mut live, "/knowledge/d1");
    until(&mut live, |live| {
        has(live, "document-done") || has(live, "document-edit")
    });
    loaded(&mut live);
    if has(&live, "document-edit") {
        live.click("document-edit");
        live.poll();
    }
    live
}

/// Someone else, writing straight into the server.
fn colleague(doc: &Shared, change: impl FnOnce(&str) -> String) {
    let mut doc = doc.lock().unwrap();
    doc.body = change(&doc.body);
    doc.version += 1;
}

/// The window sends what it has to, hears of others' typing and reads it.
fn turn(live: &mut Live) {
    for _ in 0..3 {
        pass(live, 0.4);
        live.settle();
    }
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(live);
    pass(live, 0.4);
    live.settle();
    loaded(live);
}

fn to_end(live: &mut Live) {
    live.focus("document-text");
    live.rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    live.rt.frame(0.);
}

fn asked(doc: &Shared) -> usize {
    doc.lock().unwrap().asked.len()
}

fn held(doc: &Shared) -> String {
    doc.lock().unwrap().body.clone()
}

const TWO: &str = "First line.\n\nSecond line.";

#[test]
fn two_editors_typing_by_turns_end_up_with_one_text_and_then_are_quiet() {
    let doc = shared(TWO);
    let (mut a, mut b) = (join(&doc), join(&doc));
    type_in(&mut a, "document-text", "Ada. ");
    turn(&mut a);
    turn(&mut b);
    assert_eq!(text(&b), "Ada. First line.\n\nSecond line.");
    to_end(&mut b);
    type_on(&mut b, " Bob.");
    turn(&mut b);
    turn(&mut a);
    let all = "Ada. First line.\n\nSecond line. Bob.";
    assert_eq!(
        (text(&a), text(&b), held(&doc)),
        (all.into(), all.into(), all.into())
    );
    let quiet = asked(&doc);
    for _ in 0..3 {
        turn(&mut a);
        turn(&mut b);
    }
    assert_eq!(asked(&doc), quiet);
}

#[test]
fn two_spellings_of_one_text_are_not_sent_back_and_forth() {
    let doc = shared("a");
    let (mut a, mut b) = (join(&doc), join(&doc));
    to_end(&mut a);
    type_on(&mut a, " ");
    for _ in 0..3 {
        turn(&mut a);
        turn(&mut b);
    }
    assert_eq!(asked(&doc), 1, "{:?}", doc.lock().unwrap().asked);
    // The two hold it differently, and neither minds.
    assert_eq!((text(&a), text(&b)), ("a ".into(), "a".into()));
}

#[test]
fn a_write_refused_for_a_colleagues_text_takes_it_in_and_is_sent_again() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    type_in(&mut live, "document-text", "Mine. ");
    colleague(&doc, |body| format!("{body}\n\nTheirs."));
    turn(&mut live);
    let all = "Mine. First line.\n\nSecond line.\n\nTheirs.";
    assert_eq!((text(&live), held(&doc)), (all.into(), all.into()));
    assert!(
        !live.shows(STALE) && !live.shows("Stale."),
        "{:?}",
        live.shown()
    );
    // Typing goes on where it was.
    type_on(&mut live, "More. ");
    assert!(text(&live).starts_with("Mine. More. First line."));
}

#[test]
fn a_write_whose_answer_was_lost_is_not_merged_with_itself_and_is_asked_again_with_its_key() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    doc.lock().unwrap().lose = 1;
    type_in(&mut live, "document-text", "Once. ");
    pass(&mut live, 0.);
    live.work();
    live.poll_after(0.);
    assert!(held(&doc).starts_with("Once. First"));
    type_on(&mut live, "Twice. ");
    // The read holds what was sent, before the write is known to be made.
    colleague(&doc, |body| format!("{body}\n\nTheirs."));
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(&mut live);
    assert_eq!(text(&live), "Once. Twice. First line.\n\nSecond line.");
    for _ in 0..4 {
        turn(&mut live);
    }
    let all = "Once. Twice. First line.\n\nSecond line.\n\nTheirs.";
    assert_eq!((text(&live), held(&doc)), (all.into(), all.into()));
    let asked = &doc.lock().unwrap().asked;
    assert_eq!(asked[0], asked[1], "the same write, key and all");
}

#[test]
fn nothing_is_taken_in_while_an_input_method_composes() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    live.focus("document-text");
    let compose = |live: &mut Live, event: rune::Ime| {
        live.rt.update(move |s, tx| {
            assert!(crate::field::ime(s, &event, tx));
        });
        live.rt.frame(0.);
    };
    compose(
        &mut live,
        rune::Ime::Preedit("ni".into(), Some((2, 2)), Vec::new()),
    );
    colleague(&doc, |body| format!("{body}\n\nTheirs."));
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(&mut live);
    assert_eq!(text(&live), TWO);
    compose(&mut live, rune::Ime::Commit("你".into()));
    for _ in 0..2 {
        turn(&mut live);
    }
    let all = "你First line.\n\nSecond line.\n\nTheirs.";
    assert_eq!(text(&live), all);
    assert_eq!(held(&doc), all);
}

#[test]
fn leaving_with_unsent_typing_merges_it_into_what_a_colleague_wrote() {
    // With nothing of mine on its way, and with a write out that gets refused.
    for in_flight in [false, true] {
        let doc = shared(TWO);
        let mut live = join(&doc);
        type_in(&mut live, "document-text", "Mine. ");
        if in_flight {
            pass(&mut live, 0.);
            type_on(&mut live, "Also. ");
        }
        colleague(&doc, |body| format!("{body}\n\nTheirs."));
        go(&mut live, "/work/t1");
        live.settle();
        let mine = if in_flight { "Mine. Also. " } else { "Mine. " };
        assert_eq!(
            held(&doc),
            format!("{mine}First line.\n\nSecond line.\n\nTheirs."),
            "{in_flight}"
        );
    }
}

#[test]
fn done_and_publish_wait_for_the_typing_and_go_on_past_a_colleagues() {
    let doc = shared(TWO);
    doc.lock().unwrap().status = "proposed".into();
    let mut live = join(&doc);
    type_in(&mut live, "document-text", "Mine. ");
    turn(&mut live);
    colleague(&doc, |body| format!("{body}\n\nTheirs."));
    live.click("document-publish");
    for _ in 0..3 {
        turn(&mut live);
    }
    assert_eq!(doc.lock().unwrap().status, "active");
    assert!(has(&live, "document-edit"), "{:?}", live.shown());
    assert!(live.shows("Theirs.") && !live.shows(STALE));
}

#[test]
fn an_unsent_title_wins_and_else_theirs_shows() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    {
        let mut doc = doc.lock().unwrap();
        doc.title = "Theirs".into();
        doc.version += 1;
    }
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(&mut live);
    assert!(live.shows("Theirs"), "{:?}", live.shown());
    type_in(&mut live, "document-title", " mine ");
    {
        let mut doc = doc.lock().unwrap();
        doc.title = "Other".into();
        doc.version += 1;
    }
    for _ in 0..3 {
        turn(&mut live);
    }
    assert_eq!(doc.lock().unwrap().title, "Theirs mine");
    // The space typed last stays in the field.
    assert!(live.shows("Theirs mine "), "{:?}", live.shown());
}

#[test]
fn the_carets_line_stays_when_a_colleague_writes_above_it() {
    let long: String = (0..120).map(|n| format!("Paragraph {n}\n\n")).collect();
    let doc = shared(&long);
    let mut live = join(&doc);
    to_end(&mut live);
    settle_frames(&mut live);
    let caret = |live: &mut Live| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("caret"))
            .expect("caret")
            .rect[1]
    };
    let before = caret(&mut live);
    colleague(&doc, |body| {
        format!("Above.\n\nAnd above.\n\nMore.\n\n{body}")
    });
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(&mut live);
    settle_frames(&mut live);
    assert!(text(&live).starts_with("Above."));
    let after = caret(&mut live);
    assert!((after - before).abs() < 2., "{before} {after}");
}

#[test]
fn a_title_already_on_the_server_does_not_claim_its_unseen_body() {
    for leave in [false, true] {
        let doc = shared(TWO);
        let mut live = join(&doc);
        colleague(&doc, |body| format!("{body}\n\nTheirs."));
        type_in(&mut live, "document-title", " ");
        pass(&mut live, 0.);
        live.work();
        type_in(&mut live, "document-text", "Mine. ");
        if leave {
            go(&mut live, "/work/t1");
        }
        for _ in 0..3 {
            pass(&mut live, 0.5);
            live.settle();
        }
        assert_eq!(held(&doc), format!("Mine. {TWO}\n\nTheirs."), "{leave}");
    }
}

#[test]
fn a_document_changed_to_html_or_deleted_keeps_unsent_markdown_available_to_copy() {
    for answer in [
        with(&[("format", "html"), ("body", "<p>App</p>")])
            .replace(r#""version":1"#, r#""version":2"#),
        "!Document not found".into(),
    ] {
        let mut live = editing();
        live.refuse("type_document", "Cannot save.");
        type_in(&mut live, "document-text", "Mine. ");
        pass(&mut live, 0.);
        live.settle();
        live.answer("open_document", &answer);
        live.rt.update(|s, _| s.changed("document:d1"));
        loaded(&mut live);
        assert!(has(&live, "document-text"), "{:?}", live.shown());
        assert_eq!(text(&live), "Mine. Trials run 14 days.");
        live.click("document-done");
        live.settle();
        assert!(!live.sent().iter().any(|s| s.starts_with("edit_document ")));
    }
}

#[test]
fn a_refused_write_goes_again_at_once_on_the_newer_text() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    colleague(&doc, |body| format!("{body}\n\nTheirs."));
    type_in(&mut live, "document-text", "Mine. ");
    pass(&mut live, 0.);
    live.work();
    live.poll_after(0.);
    live.work();
    live.poll_after(0.);
    live.settle();
    assert_eq!(asked(&doc), 2);
    assert_eq!(held(&doc), format!("Mine. {TWO}\n\nTheirs."));
}

#[test]
fn closing_the_window_waits_until_the_last_words_are_sent() {
    let doc = shared(TWO);
    let mut live = join(&doc);
    type_in(&mut live, "document-text", "Mine. ");
    let (commands, jobs) = std::sync::mpsc::channel();
    live.rt.state.commands = Some(commands);
    std::thread::spawn(move || {
        let client = crate::transport::client();
        for command in jobs {
            if let crate::Command::Screen(session, job) = command {
                job(&client, &session, &|| true);
            }
        }
    });
    live.rt.update(|s, _| s.close_knowledge());
    assert_eq!(held(&doc), format!("Mine. {TWO}"));
}

#[test]
fn leaving_does_not_publish_if_every_attempt_to_save_was_stale() {
    let mut live = draft();
    live.serve(Box::new(|action, input, _| {
        if action != "type_document" {
            return None;
        }
        let mut doc = Doc {
            title: "Pricing".into(),
            body: "Trials run 14 days.".into(),
            version: version(&body(input)).unwrap() + 1,
            ..Doc::default()
        };
        Some(write(&mut doc, action, &body(input)))
    }));
    type_in(&mut live, "document-text", "Mine. ");
    live.click("document-publish");
    go(&mut live, "/work/t1");
    live.settle();
    assert!(!live.sent().iter().any(|s| s.starts_with("edit_document ")));
}

/// What the test's live connection was told, and how it speaks to the window.
struct Line {
    told: tokio::sync::mpsc::UnboundedReceiver<Order>,
    says: Sender<(u64, Event)>,
}

/// A written window with Maya and a live connection of the test's.
fn with_cursors(doc: &Shared) -> (Live, Line) {
    let mut live = join(doc);
    live.answer(
        "search_users",
        r#"[{"id":"maya","name":"Maya Chen","kind":"human"},{"id":"u","name":"Mia Lane","kind":"human"}]"#,
    );
    live.rt.update(|s, _| s.changed("users"));
    loaded(&mut live);
    let (connection, told, says) = Connection::stand_in();
    live.rt.state.live = Some(connection);
    after(&mut live, 0.);
    (live, Line { told, says })
}

/// Lets `seconds` pass and everything that follows from them be drawn.
fn after(live: &mut Live, seconds: f64) {
    pass(live, seconds);
    for _ in 0..4 {
        pass(live, 0.);
    }
}

impl Line {
    fn cursor(&self, live: &mut Live, user: &str, at: Option<(u64, usize)>) {
        let (document, user) = ("d1".into(), user.into());
        let event = Event::Cursor { document, user, at };
        // The first who the connection was told of.
        self.says.send((1, event)).unwrap();
        after(live, 0.);
    }

    /// The cursor frames sent since the last look.
    fn sent(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.told.try_recv().ok())
            .filter_map(|order| match order {
                Order::Send(frame) => Some(body(&frame)),
                _ => None,
            })
            .collect()
    }

    fn places(&mut self) -> Vec<Option<u64>> {
        let sent = self.sent();
        sent.iter().map(|f| f.get("at")?.as_u64()).collect()
    }
}

/// Where the bar of `user` is drawn: left and top.
fn bar(live: &Live, user: &str) -> Option<(f32, f32)> {
    let key = format!("mate-{user}");
    let elements = live.rt.elements();
    let found = elements
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(&key));
    found.map(|e| (e.rect[0], e.rect[1]))
}

#[test]
fn another_ones_cursor_shows_with_their_name_moves_with_the_text_and_goes() {
    let doc = shared(TWO);
    let (mut live, line) = with_cursors(&doc);
    let second = TWO.find("Second").unwrap();
    // Neither mine, also from another window, nor one of a person we do not know.
    line.cursor(&mut live, "u", Some((1, 0)));
    line.cursor(&mut live, "stranger", Some((1, 0)));
    assert_eq!((bar(&live, "u"), bar(&live, "stranger")), (None, None));
    line.cursor(&mut live, "maya", Some((1, second)));
    let at = bar(&live, "maya").expect("a bar");
    assert!(live.shows("Maya Chen"), "{:?}", live.shown());
    line.cursor(&mut live, "maya", Some((1, second + 6)));
    assert!(bar(&live, "maya").unwrap().0 > at.0);

    // The name goes after a moment, and a sign of life does not bring it back.
    after(&mut live, 2.1);
    line.cursor(&mut live, "maya", Some((1, second + 6)));
    assert!(!live.shows("Maya Chen") && bar(&live, "maya").is_some());

    // A place in a newer text waits for it, and the cursor moves with what is taken in.
    let before = bar(&live, "maya").unwrap();
    line.cursor(&mut live, "maya", Some((2, 0)));
    assert_eq!(bar(&live, "maya"), Some(before));
    colleague(&doc, |body| format!("Above.\n\n{body}"));
    live.rt.update(|s, _| s.changed("typing:d1"));
    loaded(&mut live);
    after(&mut live, 0.);
    let moved = bar(&live, "maya").unwrap();
    assert!(
        moved.0 < before.0 && moved.1 < before.1,
        "{before:?} {moved:?}"
    );
    assert!(live.shows("Maya Chen"));

    // Gone when they say so, after silence, and when the line is lost.
    line.cursor(&mut live, "maya", None);
    assert_eq!(bar(&live, "maya"), None);
    line.cursor(&mut live, "maya", Some((2, 0)));
    after(&mut live, 24.);
    assert!(bar(&live, "maya").is_some());
    after(&mut live, 1.1);
    assert_eq!(bar(&live, "maya"), None);
    line.cursor(&mut live, "maya", Some((2, 0)));
    line.says.send((1, Event::Dropped)).unwrap();
    after(&mut live, 0.);
    assert_eq!(bar(&live, "maya"), None);
    // And on Done.
    line.cursor(&mut live, "maya", Some((2, 0)));
    live.click("document-done");
    after(&mut live, 0.);
    live.settle();
    assert_eq!(bar(&live, "maya"), None);
}

#[test]
fn my_cursor_is_told_while_the_text_has_the_keyboard_and_not_too_often() {
    let doc = shared(TWO);
    let (mut live, mut line) = with_cursors(&doc);
    assert_eq!(
        line.sent(),
        Vec::<Value>::new(),
        "nothing without the keyboard"
    );
    live.focus("document-text");
    pass(&mut live, 0.);
    let first = line.sent();
    let expected = crate::reader::object([
        ("type", "cursor".into()),
        ("document", "d1".into()),
        ("version", 1.into()),
        ("at", 0.into()),
    ]);
    assert_eq!(first, [expected]);

    // Moves within 0.3 s wait, and then the last place goes out.
    let right = |live: &mut Live| {
        live.rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        pass(live, 0.);
    };
    right(&mut live);
    right(&mut live);
    assert_eq!(line.places(), []);
    pass(&mut live, 0.31);
    pass(&mut live, 0.);
    assert_eq!(line.places(), [Some(2)]);

    // Unmoved, it is said again every 10 s.
    pass(&mut live, 9.);
    pass(&mut live, 0.);
    assert_eq!(line.places(), []);
    pass(&mut live, 1.1);
    pass(&mut live, 0.);
    assert_eq!(line.places(), [Some(2)]);

    // Someone new is told at once where mine is; someone known is not.
    pass(&mut live, 0.31);
    line.cursor(&mut live, "maya", Some((1, 0)));
    assert_eq!(line.places(), [Some(2)]);
    pass(&mut live, 0.31);
    line.cursor(&mut live, "maya", Some((1, 1)));
    assert_eq!(line.places(), []);

    // The window, the text and the page each take it back.
    live.rt.window_focus(false);
    pass(&mut live, 0.);
    assert_eq!(line.places(), [None]);
    live.rt.window_focus(true);
    pass(&mut live, 0.);
    assert_eq!(line.places(), [Some(2)]);
    live.focus("document-title");
    pass(&mut live, 0.);
    assert_eq!(line.places(), [None]);
    live.focus("document-text");
    pass(&mut live, 0.);
    line.sent();
    go(&mut live, "/work/t1");
    assert_eq!(line.places(), [None]);
}

#[test]
fn moving_between_identical_lines_shows_the_name_again() {
    let doc = shared("Same.\n\nSame.");
    let (mut live, line) = with_cursors(&doc);
    line.cursor(&mut live, "maya", Some((1, 0)));
    after(&mut live, 2.1);
    assert!(!live.shows("Maya Chen"));
    line.cursor(&mut live, "maya", Some((1, 7)));
    assert!(live.shows("Maya Chen"));
}
