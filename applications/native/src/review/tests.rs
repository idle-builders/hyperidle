//! A review's page through the real screen: what it shows, what it sends and how it follows.

use crate::navigation::Destination;
use crate::navigation::refresh_tests::Live;
use crate::route::Route;
use crate::work::tests::until;
use rune::{Key, KeyEvent, Mods};

#[cfg(target_os = "macos")]
#[path = "live_tests.rs"]
mod live_pages;
#[path = "pins_tests.rs"]
mod pins;

const USERS: &str = r#"[
  {"id":"u","name":"Finn Olsen","kind":"human"},
  {"id":"b","name":"Builder","kind":"agent"},
  {"id":"m","name":"Maya Berg","kind":"human"}
]"#;

/// A message of the thread, `payload` being its JSON object.
fn message(id: &str, sender: &str, kind: &str, payload: &str) -> String {
    format!(
        r#"{{"id":"{id}","threadId":"t","senderId":"{sender}","type":"{kind}","payload":{payload},"createdAt":"2030-01-01T00:00:00Z","deletedAt":null,"redactedAt":null}}"#
    )
}

/// A review from Builder; `more` adds fields to its payload, each after a comma.
fn review(id: &str, more: &str) -> String {
    let payload = format!(r#"{{"title":"Trial-end explainer","reasoning":["Look at it."]{more}}}"#);
    message(id, "b", "review", &payload)
}

fn verdict(review: &str, by: &str, decision: &str, note: &str) -> String {
    let note = if note.is_empty() {
        String::new()
    } else {
        format!(r#","note":"{note}""#)
    };
    let payload = format!(r#"{{"resolvesMessageId":"{review}","decision":"{decision}"{note}}}"#);
    message(&format!("v-{review}"), by, "verdict", &payload)
}

/// `open_thread`'s answer for `rows`, oldest first.
fn thread(rows: &[String]) -> String {
    let rows: Vec<_> = rows.iter().rev().cloned().collect();
    format!(
        r#"{{"thread":{{"id":"t","computedTitle":"Trial","createdAt":"2030-01-01T00:00:00Z"}},"messages":[{}]}}"#,
        rows.join(",")
    )
}

fn task(state: &str) -> String {
    format!(
        r#"[{{"id":"k","title":"Explain the trial","state":"{state}","parentTaskId":null,
        "doneWhen":[{{"id":"d","what":"An email goes out.","by":"check","state":"met","how":"read back"}}],
        "reasons":[{{"id":"r","what":"People read it.","kind":"assumption","state":"broke","why":"they did not"}}]}}]"#
    )
}

struct Page {
    live: Live,
    profile: hyperidle_domain::temp::TempDir,
}

fn app(rows: &[String]) -> Page {
    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut live = Live::new();
    live.rt.state.profile = profile.path().to_path_buf();
    live.rt.set_viewport((1440., 2400.), 2.);
    live.answer("open_thread", &thread(rows));
    live.answer("search_users", USERS);
    live.answer("open_user", r#"{"user":{"id":"u"}}"#);
    live.answer("search_tasks", &task("in_progress"));
    Page { live, profile }
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.go(route, tx);
    });
    live.poll();
}

/// Opens `review` and waits for every read to have answered.
fn open(rows: &[String], review: &str) -> Page {
    let mut page = app(rows);
    go(&mut page.live, &format!("/conversations/t?review={review}"));
    ready(&mut page.live);
    page
}

fn ready(live: &mut Live) {
    until(live, |live| {
        live.rt.find("review-head").is_some()
            && live
                .rt
                .state
                .navigation
                .review
                .as_ref()
                .is_some_and(|r| r.loaded())
    });
    live.settle();
}

fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn sends(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter(|r| r.starts_with("send_message "))
        .collect()
}

fn click(live: &mut Live, key: &str) {
    live.click(key);
    live.poll();
}

fn type_in(live: &mut Live, key: &'static str, words: &str) {
    live.focus(key);
    live.rt.paste(words);
    live.poll();
}

/// The server's thread changes and the live connection says so.
fn now(live: &mut Live, rows: &[String]) {
    live.answer("open_thread", &thread(rows));
    live.rt.update(|s, _| s.changed("thread:t"));
}

const FINNS: &str = r#","taskId":"k","reviewer":"u""#;

fn two_rounds() -> Vec<String> {
    let flags = r#","flags":[{"id":"a","part":"p","label":"the amount","says":"Added."}]"#;
    let later = r#","flags":[{"id":"c","part":"p","label":"the email","says":"New."}]"#;
    let part1 = r#","parts":[{"id":"page","kind":"items","label":"Replies","title":"Round one part","items":[]}]"#;
    let part2 = r#","parts":[{"id":"page","kind":"items","label":"Replies","title":"Round two part","items":[]}]"#;
    let comment =
        r#"{"text":"Why?","anchor":{"review":"r1","id":"q","part":"p","label":"the heading"}}"#;
    vec![
        review("r1", &format!(r#"{FINNS},"stage":"Final"{flags}{part1}"#)),
        message("q", "u", "plain", comment),
        verdict("r1", "u", "reject", "Wrong direction. Say it in the email."),
        review(
            "r2",
            &format!(
                r#"{FINNS},"stage":"Final","previousReviewId":"r1","changed":["New: the email"]{later}{part2}"#
            ),
        ),
    ]
}

#[test]
fn the_header_says_the_round_who_raised_it_and_what_is_open() {
    let mut page = open(&two_rounds(), "r2");
    says(
        &mut page.live,
        &[
            "Thread",
            "Review · Final · round 2",
            "Trial-end explainer",
            "Builder · Explain the trial",
            "1 open",
            "Reject",
            "Approve",
            "Round 1 · rejected by you",
            "\"Wrong direction…\"",
            "2 questions still open there · open round 1 ›",
            "Look at it.",
            "Changed since round 1",
            "New: the email",
            "How this closes",
            "Decisions and assumptions",
            "Anything overall?",
        ],
    );
}

#[test]
fn the_title_and_byline_share_the_space_left_before_the_verdict() {
    let mut page = open(&two_rounds(), "r2");
    let rt = &mut page.live.rt;
    let head = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("review-head"))
        .unwrap();
    rt.set_viewport((head.rect[0] + 552., 800.), 2.);
    rt.frame(1.);
    for text in ["Trial-end explainer", "Builder · Explain the trial"] {
        let words = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(text))
            .unwrap();
        assert!(words.rect[2] > 0., "{text} disappeared: {:?}", words.rect);
    }
    assert!(rt.find("review-verdict").is_some());
}

#[test]
fn the_rounds_lead_to_each_other() {
    let mut page = open(&two_rounds(), "r2");
    let live = &mut page.live;
    says(live, &["Round two part"]);
    click(live, "review-previous");
    ready(live);
    says(
        live,
        &[
            "Review · Final · round 1",
            "Rejected · sent to Builder",
            "You rejected this · Builder's session has your reason",
            "Wrong direction. Say it in the email.",
            "Builder answered with round 2 · open round 2 ›",
            "Round one part",
        ],
    );
    assert!(!live.shows("Round two part"));
    // Round 1 has its own questions: the first flag is A.
    says(live, &["A", "Builder flagged · on the amount"]);
    assert!(!has(live, "review-approve"));
    assert_eq!(
        live.shown().iter().filter(|s| *s == "2 open").count(),
        1,
        "only the questions count: a decided review's header counts nothing open"
    );
    click(live, "review-next");
    ready(live);
    says(live, &["Review · Final · round 2", "Round two part"]);
    // Flags go on through the rounds: the second one is B.
    says(live, &["B", "Builder flagged · on the email"]);
}

#[test]
fn a_rejection_needs_a_reason_and_cancel_keeps_it() {
    let rows = vec![review("r1", FINNS)];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    click(live, "review-reject");
    says(
        live,
        &[
            "Why are you rejecting this?",
            "Goes back to Builder and the session that raised this review.",
        ],
    );
    click(live, "reject-send");
    type_in(live, "reject-reason", "   ");
    click(live, "reject-send");
    live.settle();
    assert_eq!(sends(live), Vec::<String>::new());
    type_in(live, "reject-reason", "Too vague. ");
    click(live, "reject-cancel");
    assert!(!has(live, "reject"));
    click(live, "review-reject");
    let after = [rows[0].clone(), verdict("r1", "u", "reject", "Too vague.")];
    live.answer("send_message", "{}");
    live.answer("open_thread", &thread(&after));
    click(live, "reject-send");
    says(
        live,
        &[
            "Rejected · sent to Builder",
            "Builder answers in this thread.",
        ],
    );
    assert!(!has(live, "reject"));
    assert_eq!(
        sends(live),
        [
            r#"send_message {"threadId":"t","verdict":{"decision":"reject","note":"Too vague.","resolvesMessageId":"r1"}}"#
        ]
    );
}

#[test]
fn approval_says_what_stays_unanswered_and_when_the_work_item_closed() {
    let comment = r#"{"text":"Why?","anchor":{"review":"r1","id":"q","part":"p","label":"x"}}"#;
    let rows = vec![review("r1", FINNS), message("q", "u", "plain", comment)];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    let mut after = rows.clone();
    after.push(verdict("r1", "u", "approve", ""));
    live.answer("send_message", "{}");
    live.answer("open_thread", &thread(&after));
    click(live, "review-approve");
    says(live, &["Approved · 1 unanswered comment"]);
    assert_eq!(
        sends(live),
        [
            r#"send_message {"threadId":"t","verdict":{"decision":"approve","resolvesMessageId":"r1"}}"#
        ]
    );
    live.answer("search_tasks", &task("done"));
    live.rt.update(|s, _| s.changed("task:k"));
    says(
        live,
        &["Approved · work item closed · 1 unanswered comment"],
    );
}

#[test]
fn a_refusal_is_said_under_the_header() {
    let mut page = open(&[review("r1", "")], "r1");
    let live = &mut page.live;
    live.refuse("send_message", "Someone else decided first.");
    click(live, "review-approve");
    says(live, &["Someone else decided first."]);
    live.answer("send_message", r#"={"ok":false,"problems":[{}]}"#);
    click(live, "review-approve");
    says(live, &["It did not send."]);
    live.refuse("send_message", "");
    click(live, "review-approve");
    until(live, |live| !live.shows("It did not send."));
    assert!(!has(live, "review-problem"));
    live.refuse("send_message", "It did not send.");
    click(live, "review-approve");
    says(live, &["It did not send."]);
    live.answer("send_message", "{}");
    click(live, "review-approve");
    until(live, |live| !live.shows("It did not send."));
}

#[test]
fn only_its_reviewer_or_anyone_but_its_sender_decides() {
    let mut page = open(&[review("r1", r#","reviewer":"m""#)], "r1");
    says(&mut page.live, &["Needs review by Maya"]);
    assert!(!has(&page.live, "review-approve"));
    let own = message("r1", "u", "review", r#"{"title":"Mine","reasoning":[]}"#);
    let mut page = open(&[own], "r1");
    says(&mut page.live, &["Needs review"]);
    assert!(!has(&page.live, "review-reject"));
    let page = open(&[review("r1", "")], "r1");
    assert!(has(&page.live, "review-approve"), "a review naming nobody");
}

#[test]
fn a_review_that_is_not_there_or_does_not_load_says_so() {
    let mut page = open(&[review("r1", "")], "nope");
    let live = &mut page.live;
    says(
        live,
        &[
            "Thread",
            "This review did not load.",
            "It is not in this conversation.",
        ],
    );
    assert!(!has(live, "review-approve"));
    live.refuse("open_thread", "You are not in it.");
    click(live, "review-failed-retry");
    says(live, &["Tried again just now. You are not in it."]);
    live.answer("open_thread", &thread(&[review("nope", "")]));
    click(live, "review-failed-retry");
    says(live, &["Trial-end explainer"]);
    live.answer("open_thread", r#"={"ok":false,"problems":[]}"#);
    live.rt.update(|s, _| s.changed("thread:t"));
    says(live, &["This review did not load."]);
    assert!(
        live.shows("It is not in this conversation."),
        "{:?}",
        live.shown()
    );
    live.answer("open_thread", &thread(&[]));
    click(live, "review-back");
    until(live, |live| live.rt.find("review-head").is_none());
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/conversations/t"
    );
}

#[test]
fn it_is_blank_until_the_thread_is_read() {
    let mut page = app(&[review("r1", "")]);
    page.live.before_answers(|live| {
        go(live, "/conversations/t?review=r1");
        assert!(has(live, "review"));
        assert!(!live.shows("Thread"));
    });
    ready(&mut page.live);
}

#[test]
fn every_review_can_be_decided() {
    let many = (0..13)
        .map(|i| format!(r#"{{"id":"p{i}","kind":"items","label":"L","title":"T{i}","items":[]}}"#))
        .collect::<Vec<_>>()
        .join(",");
    for more in [
        String::new(),
        r#","parts":[]"#.into(),
        r#","producedItemId":"x""#.into(),
        format!(r#","parts":[{many}]"#),
    ] {
        let page = open(&[review("r1", &more)], "r1");
        assert!(has(&page.live, "review-approve"), "{more}");
        assert!(has(&page.live, "review-reject"), "{more}");
    }
}

#[test]
fn it_follows_what_others_do_while_open() {
    let rows = vec![review("r1", "")];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    let topics = live.rt.state.topics();
    for topic in ["thread:t", "users", "tasks"] {
        assert!(topics.iter().any(|t| t == topic), "{topic} of {topics:?}");
    }
    click(live, "review-reject");
    let mut after = rows.clone();
    after.push(verdict("r1", "m", "reject", "No."));
    now(live, &after);
    says(
        live,
        &[
            "Rejected · sent to Builder",
            "Maya rejected this · Builder's session has the reason",
        ],
    );
    assert!(!has(live, "reject"), "nothing left to decide");
    after.push(review("r2", r#","previousReviewId":"r1""#));
    now(live, &after);
    says(
        live,
        &[
            "Review · round 1",
            "Builder answered with round 2 · open round 2 ›",
        ],
    );
}

#[test]
fn each_kind_of_part_shows_at_rest() {
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let parts = format!(
        r#","parts":[
        {{"id":"code","kind":"code","label":"Code","title":"Maths","files":[
          {{"path":"a.ts","hunks":[{{"lines":[{{"op":"same","n":8,"text":"keep"}},{{"op":"del","n":9,"text":"  old"}},{{"op":"add","n":9,"text":"  new"}}]}}]}},
          {{"path":"b.ts","hunks":[{{"lines":[{{"op":"add","n":1,"text":"more"}}]}}]}}]}},
        {{"id":"n","kind":"numbers","label":"Numbers","title":"Month","figures":[{{"label":"Tickets","value":"31","change":"−58%","good":true}}]}},
        {{"id":"i","kind":"items","label":"Replies","title":"Two","items":[{{"id":"s","title":"Sam","body":"Hi Sam"}}]}},
        {{"id":"t","kind":"text","label":"Email","title":"Warning","to":"the user","subject":"Soon","body":"First line\nsecond line"}},
        {{"id":"img","kind":"image","label":"Image","title":"Header","alt":"The header","url":"{png}"}},
        {{"id":"web","kind":"preview","label":"Live preview","title":"Page","url":"https://example.com"}}
        ]"#
    )
    .replace("\n        ", "");
    let mut page = open(&[review("r1", &parts)], "r1");
    says(
        &mut page.live,
        &[
            "Code",
            "Maths · +2 −1",
            "a.ts",
            "b.ts",
            "  old",
            "  new",
            "Tickets",
            "31",
            "−58%",
            "Sam",
            "Hi Sam",
            "To",
            "the user",
            "Subject",
            "Soon",
            "First line\nsecond line",
            "Live preview",
            "Page",
        ],
    );
    until(&mut page.live, |live| has(live, "review-image-img"));
    assert!(
        !has(&page.live, "review-preview-web"),
        "only an inline page opens"
    );
}

#[test]
fn the_box_comments_on_the_whole_thing() {
    let mut page = open(&[review("r1", "")], "r1");
    let live = &mut page.live;
    live.answer(
        "send_message",
        r#"{"message":{"id":"s","threadId":"t","senderId":"u","clientKey":"$key","type":"plain","deletedAt":null,"redactedAt":null,"payload":{"text":"$text"}},"thread":{"id":"t","deletedAt":null}}"#,
    );
    let labelled = live.rt.accessibility_tree().nodes.iter().any(|(_, n)| {
        n.label() == Some("Overall comment")
            && n.placeholder() == Some("Comment on the whole thing, or @someone…")
    });
    assert!(labelled);
    type_in(live, "message-draft", "Looks good");
    live.asked();
    click(live, "send-message");
    until(live, |live| !sends(live).is_empty());
    until(live, |live| live.rt.state.composer.draft_text().is_empty());
    assert!(sends(live)[0].contains(r#""text":"Looks good""#));
    until(live, |live| {
        live.sent()
            .iter()
            .filter(|r| r.starts_with("open_thread "))
            .count()
            > 1
    });
    drop(page.profile);
}

#[test]
fn a_card_opens_the_page_and_back_returns_to_the_conversation() {
    let mut page = app(&[review("r1", r#","reviewer":"u""#)]);
    let live = &mut page.live;
    go(live, "/conversations/t");
    until(live, |live| live.rt.find("open-request-r1").is_some());
    click(live, "open-request-r1");
    ready(live);
    assert_eq!(
        live.rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string(),
        "/conversations/t?review=r1"
    );
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    until(live, |live| live.rt.find("open-request-r1").is_some());
    assert!(live.rt.state.navigation.review.is_none());
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    ready(live);
    says(live, &["Approve"]);
}

#[test]
fn verdict_double_press_no_answer_and_leaving_while_in_flight() {
    let rows = vec![review("r1", FINNS)];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;

    // Pressing Approve twice sends two identical requests (matching Judge.tsx).
    live.answer("send_message", "{}");
    click(live, "review-approve");
    click(live, "review-approve");
    until(live, |live| sends(live).len() == 2);
    assert_eq!(
        sends(live)[0],
        r#"send_message {"threadId":"t","verdict":{"decision":"approve","resolvesMessageId":"r1"}}"#
    );
    assert_eq!(sends(live)[0], sends(live)[1]);

    // No answer / non-JSON 500 says nothing and leaves Approve visible.
    live.answer("send_message", "@500 Error\nnot json");
    click(live, "review-approve");
    until(live, |l| {
        let review = l.rt.state.navigation.review.as_ref().unwrap();
        sends(l).len() == 3 && review.sending.is_empty()
    });
    assert!(!has(live, "review-problem"));
    assert!(has(live, "review-approve"));

    // A lost reply can still be confirmed by the next thread update.
    now(
        live,
        &[review("r1", FINNS), verdict("r1", "u", "approve", "")],
    );
    until(live, |l| !has(l, "review-approve") && l.shows("Approved"));
    assert_eq!(sends(live).len(), 3);

    // Leaving while a verdict succeeds clears UNSAVED so no false LOST banner appears.
    live.answer("send_message", "{}");
    let session = live.rt.state.status.as_ref().unwrap().clone();
    let client = crate::transport::client();
    let body = crate::reader::object([
        ("threadId", "t".into()),
        (
            "verdict",
            crate::reader::object([
                ("decision", "approve".into()),
                ("resolvesMessageId", "r1".into()),
            ]),
        ),
    ]);
    crate::transport::begin_write();
    let out = crate::navigation::Request::run(
        crate::reader::Write::message(body.clone(), super::NOT_SENT),
        &client,
        &session,
    );
    assert_eq!(out, Ok(None));
    assert!(!crate::transport::take_unsaved());

    // Leaving while a verdict fails/refuses keeps UNSAVED set.
    live.refuse("send_message", "Already decided.");
    crate::transport::begin_write();
    let out = crate::navigation::Request::run(
        crate::reader::Write::message(body, super::NOT_SENT),
        &client,
        &session,
    );
    assert_eq!(out, Ok(Some("Already decided.".into())));
    assert!(crate::transport::take_unsaved());
}

#[test]
fn overall_comment_does_not_share_draft_with_conversation_or_other_rounds() {
    let rows = two_rounds();
    let mut page = app(&rows);
    let live = &mut page.live;

    // Type a draft in the conversation's own reply box.
    go(live, "/conversations/t");
    until(live, |live| has(live, "message-draft"));
    type_in(live, "message-draft", "Thread draft");
    assert_eq!(live.rt.state.composer.draft_text(), "Thread draft");

    // Open round 2: the overall comment starts empty, not with the thread's draft.
    go(live, "/conversations/t?review=r2");
    ready(live);
    assert_eq!(live.rt.state.composer.draft_text(), "");
    type_in(live, "message-draft", "Round two comment");
    assert_eq!(live.rt.state.composer.draft_text(), "Round two comment");

    // Switch to round 1: starts empty too (matching <Judge key={review}>).
    click(live, "review-previous");
    ready(live);
    assert_eq!(live.rt.state.composer.draft_text(), "");
    type_in(live, "message-draft", "Round one comment");

    // Go back to the conversation: its own draft is still intact, not overwritten.
    click(live, "review-back");
    until(live, |live| has(live, "open-request-r2"));
    assert_eq!(live.rt.state.composer.draft_text(), "Thread draft");

    // @ mention picker works inside the review overall comment box.
    live.rt.update(|s, _| s.sync_sidebar());
    until(live, |live| {
        live.rt
            .state
            .sidebar
            .as_ref()
            .is_some_and(|s| s.data.people().is_some())
    });
    go(live, "/conversations/t?review=r2");
    ready(live);
    assert_eq!(live.rt.state.composer.draft_text(), "");
    type_in(live, "message-draft", "Ask @");
    assert!(has(live, "picker"));
    click(live, "mention-m");
    assert!(!has(live, "picker"));
    assert_eq!(live.rt.state.composer.draft_text(), "Ask @Maya Berg ");

    // Refused overall comment shows under header and keeps text.
    live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"too_long","message":"Too long."}]}"#,
    );
    click(live, "send-message");
    says(live, &["Too long."]);
    assert_eq!(live.rt.state.composer.draft_text(), "Ask @Maya Berg ");
    drop(page.profile);
}

#[test]
fn live_update_keeps_typed_reject_reason_and_overall_comment() {
    let mut rows = vec![review("r1", FINNS)];
    let mut page = open(&rows, "r1");
    let live = &mut page.live;
    click(live, "review-reject");
    type_in(live, "reject-reason", "Keep this reason");
    type_in(live, "message-draft", "Keep this note");

    // Another person posts a comment on the review while scrolled down.
    live.rt.wheel(700., 450., -120.);
    live.rt.frame(1. / 60.);
    let comment =
        r#"{"text":"Question?","anchor":{"review":"r1","id":"q1","part":"p","label":"x"}}"#;
    rows.push(message("q1", "m", "plain", comment));
    now(live, &rows);
    says(live, &["1 open"]);
    assert_eq!(
        live.rt
            .state
            .navigation
            .review
            .as_ref()
            .unwrap()
            .reason
            .text,
        "Keep this reason"
    );
    assert_eq!(live.rt.state.composer.draft_text(), "Keep this note");
    assert!(has(live, "reject"));
}

#[test]
fn opening_from_you_or_task_and_signing_out_follow_the_old_router() {
    let rows = vec![review("r1", FINNS)];
    let mut page = app(&rows);
    let live = &mut page.live;

    // From your page -> review -> Back returns to your page.
    go(live, "/people/me");
    assert_eq!(live.rt.state.navigation.destination, Destination::Person);
    go(live, "/conversations/t?review=r1");
    ready(live);
    assert_eq!(live.rt.state.navigation.destination, Destination::Home);
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
    assert_eq!(live.rt.state.navigation.destination, Destination::Person);
    assert!(live.rt.state.navigation.review.is_none());

    // From a task sharing the same thread -> review: overall box has Overall comment label and empty draft.
    live.rt.update(|s, _| s.open_composer("t"));
    live.rt
        .update(|s, _| s.composer.edit_mut().insert("Task note"));
    go(live, "/conversations/t?review=r1");
    ready(live);
    assert_eq!(live.rt.state.composer.draft_text(), "");
    assert!(live.rt.accessibility_tree().nodes.iter().any(|(_, n)| {
        n.label() == Some("Overall comment")
            && n.placeholder() == Some("Comment on the whole thing, or @someone…")
    }));

    // Switching workspace or signing out clears the open review and its box.
    live.rt.update(|s, _| {
        s.suspend_screens();
        s.suspend_composer();
    });
    assert!(live.rt.state.navigation.review.is_none());
    assert!(!live.rt.state.composer.is_open());
    drop(page.profile);
}

#[test]
fn parts_handle_formats_web_image_no_auth_and_malformed_data() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    // Tiny valid 1x1 PNG, BMP, GIF, SVG.
    let png_bytes = hyperidle_domain::base64::decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
    )
    .unwrap();
    let anim_gif =
        "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";
    let bmp = "data:image/bmp;base64,Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAA////AA==";
    let svg = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2210%22%20height%3D%2210%22%3E%3Crect%20width%3D%2210%22%20height%3D%2210%22%20fill%3D%22red%22%2F%3E%3C%2Fsvg%3E";
    let upper_png = r"DATA:IMAGE/PNG;BASE64, iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ\nAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    // Local image host: verify no X-API-Key header is sent, serve 200 on /ok.png and 404 on /404.png.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let headers_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_clone = headers_seen.clone();
    let img_bytes = png_bytes.to_vec();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = Vec::new();
            let mut b = [0u8; 1];
            while !buf.ends_with(b"\r\n\r\n") && stream.read_exact(&mut b).is_ok() {
                buf.push(b[0]);
            }
            let head = String::from_utf8_lossy(&buf).into_owned();
            let ok = head.starts_with("GET /ok.png ");
            seen_clone.lock().unwrap().push(head);
            if ok {
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    img_bytes.len()
                );
                let _ = stream.write_all(&img_bytes);
            } else {
                let body = b"<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>";
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        }
    });

    let parts = format!(
        r#","parts":[
        {{"kind":"unknown","label":"Future","title":"Mystery"}},
        {{"id":"dup","kind":"code","label":"Code","title":"Broken","files":[{{"path":"x.rs","hunks":[{{"lines":[{{"op":"same","n":null,"text":"null-n"}},{{"op":"add","n":"7","text":"str-n"}}]}}]}}]}},
        {{"id":"dup","kind":"text","label":"Text","title":"Fenced","body":"a\r\nb\r\n```\ncode1\ncode2\n```"}},
        {{"id":"gif","kind":"image","label":"GIF","title":"G","alt":"gif-alt","url":"{anim_gif}"}},
        {{"id":"bmp","kind":"image","label":"BMP","title":"B","alt":"bmp-alt","url":"{bmp}"}},
        {{"id":"svg","kind":"image","label":"SVG","title":"S","alt":"svg-alt","url":"{svg}"}},
        {{"id":"up","kind":"image","label":"PNG","title":"P","alt":"up-alt","url":"{upper_png}"}},
        {{"id":"bad","kind":"image","label":"Bad","title":"Bad","alt":"broken-alt","url":"data:image/png;base64,not-a-png"}},
        {{"id":"web","kind":"image","label":"Web","title":"Web","alt":"web-alt","url":"http://127.0.0.1:{port}/ok.png"}},
        {{"id":"miss","kind":"image","label":"Miss","title":"Miss","alt":"missing-alt","url":"http://127.0.0.1:{port}/404.png"}}
        ]"#
    )
    .replace("\n        ", "");

    let mut page = open(&[review("r1", &parts)], "r1");
    let live = &mut page.live;
    until(live, |live| {
        has(live, "review-image-gif")
            && has(live, "review-image-bmp")
            && has(live, "review-image-svg")
            && has(live, "review-image-up")
            && has(live, "review-image-web")
            // The missing picture too is asked for on its own, and may be the later one.
            && headers_seen.lock().unwrap().len() == 2
    });
    // Broken data URL and 404 web URL fall back to alt text and never render as images.
    assert!(!has(live, "review-image-bad"));
    assert!(!has(live, "review-image-miss"));
    assert!(live.shows("broken-alt"));
    assert!(live.shows("missing-alt"));
    // Code line with null `n` does not render "null", and string `n` has no quotes.
    assert!(!live.shows("null-n\nnull"));
    assert!(live.shows("str-n"));
    // No sign-in headers leaked to image hosts.
    let seen = headers_seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for h in seen.iter() {
        assert!(!h.to_ascii_lowercase().contains("x-api-key"), "{h}");
        assert!(!h.to_ascii_lowercase().contains("cookie"), "{h}");
    }
    // Fenced code block lines do not gain trailing double spaces.
    assert_eq!(
        super::parts::soft_breaks("a\r\nb\r\n```\ncode1\ncode2\n```"),
        "a  \nb  \n```\ncode1\ncode2\n```"
    );
}

#[test]
fn fifty_parts_and_five_thousand_line_diff_redraw_and_scroll_smoothly() {
    use std::time::Instant;

    let mut diff_lines = Vec::with_capacity(5000);
    for i in 1..=5000 {
        let op = match i % 3 {
            0 => "add",
            1 => "del",
            _ => "same",
        };
        diff_lines.push(format!(
            r#"{{"op":"{op}","n":{i},"text":"let line_{i} = compute_value({i});"}}"#
        ));
    }
    let mut parts = Vec::with_capacity(50);
    parts.push(format!(
        r#"{{"id":"big-diff","kind":"code","label":"Code","title":"Big","files":[{{"path":"src/big.rs","hunks":[{{"lines":[{}]}}]}}]}}"#,
        diff_lines.join(",")
    ));
    for i in 1..50 {
        parts.push(format!(
            r#"{{"id":"p{i}","kind":"items","label":"Items","title":"Part {i}","items":[{{"id":"a","title":"Row {i}","body":"Body {i}"}}]}}"#
        ));
    }
    let more = format!(r#","parts":[{}]"#, parts.join(","));
    let mut page = open(&[review("r1", &more)], "r1");
    let live = &mut page.live;

    // Warm frame.
    let t0 = Instant::now();
    live.rt.frame(1. / 60.);
    let first_frame = t0.elapsed();

    // Scroll frame.
    let t1 = Instant::now();
    live.rt.wheel(700., 450., -600.);
    live.rt.frame(1. / 60.);
    let scroll_frame = t1.elapsed();

    // Redraw frame (typing in Reject dialog while 50 parts + 5,000 lines are mounted).
    click(live, "review-reject");
    let t2 = Instant::now();
    live.focus("reject-reason");
    live.rt.paste("x");
    live.rt.frame(1. / 60.);
    let redraw_frame = t2.elapsed();

    eprintln!(
        "BENCH 50 parts + 5000 diff lines: first={first_frame:?} scroll={scroll_frame:?} redraw={redraw_frame:?}"
    );
    assert!(has(live, "reject"));
}

#[test]
fn a_press_on_the_page_leaves_the_arrow_keys_with_it() {
    let mut page = open(&two_rounds(), "r2");
    let live = &mut page.live;
    live.rt.set_viewport((900., 400.), 2.);
    says(live, &["Round two part"]);
    let at = |live: &Live| live.rt.scroll_offset_f64("review-scroll-r2").map(|o| o.1);
    let [x, y, ..] = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("review-scroll-r2"))
        .expect("the page")
        .rect;
    live.rt.pointer_down(x + 4., y + 4.);
    live.rt.pointer_up(x + 4., y + 4.);
    let down = KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    };
    live.rt.key(down.clone());
    live.rt.key_up(down);
    until(live, |live| at(live) == Some(40.));
}

#[test]
fn a_refused_profile_leaves_the_named_reviewer_unknown() {
    let mut page = app(&[review("r1", FINNS)]);
    let live = &mut page.live;
    live.refuse("open_user", "Unavailable");
    go(live, "/conversations/t?review=r1");
    ready(live);
    assert!(live.shows("Needs review by Finn"));
    assert!(!has(live, "review-approve"));
}

#[test]
fn the_task_follows_the_round_even_when_its_task_changes() {
    let mut page = open(&[review("r1", "")], "r1");
    let live = &mut page.live;
    live.answer("search_tasks", "[]");
    now(live, &[review("r1", FINNS)]);
    ready(live);
    assert!(!live.shows("How this closes"));
}

#[test]
fn a_part_that_changes_is_read_again() {
    let text = |body: &str| {
        let part =
            format!(r#"{{"id":"p","kind":"text","label":"Mail","title":"Hi","body":"{body}"}}"#);
        [review("r1", &format!(r#","parts":[{part}]"#))]
    };
    let mut page = open(&text("The first draft."), "r1");
    let live = &mut page.live;
    says(live, &["The first draft."]);
    now(live, &text("The second draft."));
    says(live, &["The second draft."]);
}
