//! Thread.tsx's banners: who is working or waiting, and Stop.

use super::*;
use crate::reader::banners::{run_banner, waiting_text};

const NO_RUNNER: &str = "Waiting for claude to respond — No runner is connected. Open the HyperIdle app to let it reply.";

fn at(time: &str) -> String {
    format!("2026-10-20T{time}:00.000Z")
}

/// A message row for the pure rules, sent at 10:00; `extra` is more fields of the row.
fn message(sender: &str, kind: &str, payload: &str, extra: &str) -> Value {
    let mut fields =
        format!(r#""id":"m","senderId":"{sender}","type":"{kind}","payload":{payload}{extra}"#);
    if !extra.contains("createdAt") {
        fields += &format!(r#","createdAt":"{}""#, at("10:00"));
    }
    json(&format!("{{{fields}}}")).unwrap()
}

fn named(id: &str) -> String {
    match id {
        "me" => "You",
        "pat" => "Pat",
        _ => "Claude",
    }
    .into()
}

fn banner(rows: &[Value]) -> String {
    run_banner("agent", rows, &named, "me", Some(&at("09:45")))
}

fn review(payload: &str, extra: &str) -> Value {
    message("agent", "review", payload, extra)
}

// --- thread-timeline.test.ts "the banner of a run in the thread" ---------------------------------

#[test]
fn a_run_with_no_ask_is_working() {
    assert_eq!(banner(&[]), "Claude is working on this");
}

#[test]
fn an_open_review_for_anyone_or_for_you_waits_for_your_review() {
    for payload in ["{}", r#"{"reviewer":"me"}"#] {
        assert_eq!(
            banner(&[review(payload, "")]),
            "Claude is waiting for your review"
        );
    }
}

#[test]
fn an_open_review_for_someone_else_names_them() {
    assert_eq!(
        banner(&[review(r#"{"reviewer":"pat"}"#, "")]),
        "Claude is waiting for Pat's review"
    );
}

#[test]
fn an_open_question_waits_for_an_answer() {
    let rows = [message("agent", "questionnaire", "{}", "")];
    assert_eq!(banner(&rows), "Claude is waiting for an answer");
}

#[test]
fn an_answered_review_is_over() {
    let rows = [review("{}", r#","resolvedAt":"2026-10-20T10:05:00.000Z""#)];
    assert_eq!(banner(&rows), "Claude is working on this");
}

#[test]
fn only_the_latest_ask_counts() {
    let answered = review(
        "{}",
        r#","createdAt":"2026-10-20T10:03:00.000Z","resolvedAt":"2026-10-20T10:05:00.000Z""#,
    );
    assert_eq!(
        banner(&[review("{}", ""), answered]),
        "Claude is working on this"
    );
}

#[test]
fn an_ask_from_before_the_run_does_not_count() {
    let rows = [review("{}", r#","createdAt":"2026-10-20T09:30:00.000Z""#)];
    assert_eq!(banner(&rows), "Claude is working on this");
    // Nor does any while the run says no start.
    let now = [review("{}", "")];
    assert_eq!(
        run_banner("agent", &now, &named, "me", None),
        "Claude is working on this"
    );
    // One asked at the very start does.
    assert_eq!(
        run_banner("agent", &now, &named, "me", Some(&at("10:00"))),
        "Claude is waiting for your review"
    );
}

#[test]
fn a_removed_review_does_not_count() {
    let rows = [review("{}", r#","redactedAt":"2026-10-20T10:05:00.000Z""#)];
    assert_eq!(banner(&rows), "Claude is working on this");
}

#[test]
fn someone_elses_review_does_not_count() {
    assert_eq!(
        banner(&[message("pat", "review", "{}", "")]),
        "Claude is working on this"
    );
}

#[test]
fn a_later_message_that_is_no_ask_leaves_the_ask_open() {
    let said = message(
        "agent",
        "plain",
        "{}",
        r#","createdAt":"2026-10-20T10:03:00.000Z""#,
    );
    let asked = message("agent", "questionnaire", "{}", "");
    assert_eq!(banner(&[asked, said]), "Claude is waiting for an answer");
}

// --- pending-mention.test.ts ---------------------------------------------------------------------

fn people() -> HashMap<&'static str, marks::Sender<'static>> {
    let person = |name, human, run| marks::Sender {
        name,
        human,
        run,
        ..Default::default()
    };
    HashMap::from([
        ("human-1", person("Alice", true, false)),
        ("human-2", person("Bob", true, false)),
        ("run-uuid-1", person("Claude for Alice", false, true)),
        ("agent-aria", person("Aria", false, false)),
    ])
}

fn mention(sender: &str, id: &str, name: &str) -> Value {
    message(
        sender,
        "plain",
        &format!(
            r#"{{"text":"@{name} hi","refs":[{{"kind":"mention","identityId":"{id}","displayName":"{name}"}}]}}"#
        ),
        "",
    )
}

fn earlier() -> Value {
    message(
        "human-2",
        "plain",
        r#"{"text":"earlier message","refs":[]}"#,
        "",
    )
}

fn waiting(rows: &[Value], offline: bool, queued: Option<&str>) -> Option<String> {
    let cut = |_: &str| offline;
    waiting_text(rows, &people(), &cut, queued.map(str::to_owned))
}

#[test]
fn a_mentioned_run_with_no_runner_says_why_before_anything_else() {
    let rows = [earlier(), mention("human-1", "run-uuid-1", "claude")];
    assert_eq!(waiting(&rows, true, None).as_deref(), Some(NO_RUNNER));
    assert_eq!(
        waiting(&rows, true, Some("Claude for Alice")).as_deref(),
        Some(NO_RUNNER)
    );
}

#[test]
fn a_mentioned_run_with_a_runner_gives_no_why_and_the_queue_comes_first() {
    let rows = [earlier(), mention("human-1", "run-uuid-1", "claude")];
    assert_eq!(
        waiting(&rows, false, None).as_deref(),
        Some("Waiting for claude to respond")
    );
    assert_eq!(
        waiting(&rows, false, Some("Claude for Alice")).as_deref(),
        Some("Claude for Alice is waiting to work on this")
    );
}

#[test]
fn a_named_agent_that_is_no_run_is_waited_for_with_no_why() {
    let rows = [earlier(), mention("human-1", "agent-aria", "Aria")];
    assert_eq!(
        waiting(&rows, true, None).as_deref(),
        Some("Waiting for Aria to respond")
    );
}

#[test]
fn nobody_is_waited_for_with_no_messages_or_after_an_agent_or_the_system() {
    assert_eq!(waiting(&[], true, None), None);
    for sender in ["run-uuid-1", SYSTEM.0, "stranger"] {
        assert_eq!(
            waiting(&[mention(sender, "agent-aria", "Aria")], true, None),
            None,
            "{sender}"
        );
    }
}

#[test]
fn nobody_is_waited_for_after_mentioning_only_people_or_nobody() {
    for rows in [
        [mention("human-1", "human-2", "Bob")],
        [mention("human-1", "stranger", "Nobody")],
        [message("human-1", "plain", r#"{"text":"hello"}"#, "")],
        [message(
            "human-1",
            "review",
            r#"{"refs":[{"kind":"mention","identityId":"agent-aria","displayName":"Aria"}]}"#,
            "",
        )],
    ] {
        assert_eq!(waiting(&rows, true, None), None, "{rows:?}");
    }
    // Only the newest message is asked about.
    let rows = [mention("human-1", "agent-aria", "Aria"), earlier()];
    assert_eq!(waiting(&rows, true, None), None);
}

#[test]
fn only_a_mention_asks_for_an_answer() {
    let mut rows = [mention("human-1", "agent-aria", "Aria")];
    let linked = rows[0]
        .to_string()
        .replace(r#""kind":"mention""#, r#""kind":"document""#);
    rows[0] = json(&linked).unwrap();
    assert_eq!(waiting(&rows, true, None), None);
}

// --- On the screen -------------------------------------------------------------------------------

const WHO: &str = r#"[
    {"id":"u","name":"Finn Ash","kind":"human"},
    {"id":"maya","name":"Maya Chen","kind":"human"},
    {"id":"builder","name":"Builder","kind":"agent"},
    {"id":"r","name":"Claude for Finn","kind":"agent","run":true,"runnerConnected":false}
]"#;

fn session(state: &str, agent: &str) -> String {
    let started = if state == "running" {
        format!(r#""{}""#, at("09:00"))
    } else {
        "null".into()
    };
    format!(r#"{{"id":"s-{state}","agentId":"{agent}","state":"{state}","startedAt":{started}}}"#)
}

fn list(rows: &[String]) -> String {
    format!("[{}]", rows.join(","))
}

/// The conversation `t` with these sessions and messages.
fn shown(sessions: &[String], rows: &[String]) -> Live {
    let mut live = Live::new();
    live.answer("search_users", WHO);
    live.answer("search_sessions", &list(sessions));
    live.answer("open_thread", &thread(rows));
    live.rt.update(|s, tx| {
        s.moment = parse_iso_ms(NOW);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    wait(&mut live, "the conversation", |live| {
        live.rt.find("pin-thread").is_some()
            && live
                .rt
                .state
                .sidebar
                .as_ref()
                .is_some_and(|s| s.data.users().count() > 0)
    });
    // The sessions too, which answer in their own time.
    if !sessions.is_empty() {
        wait(&mut live, "the sessions", |live| {
            !rows_of(&live.rt.state.reader.sessions).is_empty()
        });
    }
    live
}

/// The server's news under `topic`, and then what the screen must come to say.
fn news(live: &mut Live, topic: &str, what: &str, done: impl Fn(&Live) -> bool) {
    live.rt.update(|s, _| s.changed(topic));
    wait(live, what, done);
}

fn stops(live: &Live) -> Vec<String> {
    live.sent()
        .into_iter()
        .filter(|s| s.starts_with("stop_session "))
        .collect()
}

#[test]
fn a_running_agent_is_named_above_the_messages_with_stop() {
    let live = shown(
        &[session("running", "builder")],
        &[row("m1", "maya", "08:12", "Please")],
    );
    assert!(
        live.shows("Builder is working on this"),
        "{:?}",
        live.shown()
    );
    let y = |key: &str| keyed(&live, key).unwrap().rect[1];
    assert!(y("detail-head") < y("session-banner"));
    assert!(y("session-banner") < y("messages"));
    assert_eq!(label_of(&live, "stop-session").as_deref(), Some("Stop"));
    assert!(live.rt.find("session-waiting").is_none());
}

#[test]
fn no_banner_stands_when_nothing_runs_waits_or_is_asked_of_an_agent() {
    let live = shown(
        &[session("ended", "builder")],
        &[row("m1", "maya", "08:12", "Done")],
    );
    assert!(live.rt.find("session-banner").is_none());
    assert!(live.rt.find("session-waiting").is_none());
}

#[test]
fn stop_is_sent_once_and_the_list_is_read_again() {
    let mut live = shown(&[session("running", "builder")], &[]);
    live.answer("stop_session", "null");
    live.answer("search_sessions", "[]");
    live.asked();
    live.click("stop-session");
    wait(&mut live, "the banner gone", |live| {
        live.rt.find("session-banner").is_none()
    });
    assert_eq!(stops(&live), [r#"stop_session {"id":"s-running"}"#]);
    // Only the sessions, as the old page reloads only its own list.
    let asked = live.asked();
    assert!(!asked.contains(&"open_thread".into()), "{asked:?}");
}

#[test]
fn a_refused_stop_says_why_above_the_composer_and_keeps_the_banner() {
    for (answer, said) in [
        (
            r#"={"ok":false,"problems":[{"message":"Only the agent's owner or a team member may stop it."}]}"#,
            "Only the agent's owner or a team member may stop it.",
        ),
        (
            r#"={"ok":false,"problems":[]}"#,
            "Could not stop the session.",
        ),
    ] {
        let mut live = shown(&[session("running", "builder")], &[]);
        live.answer("stop_session", answer);
        live.asked();
        live.click("stop-session");
        wait(&mut live, said, |live| live.shows(said));
        assert!(live.rt.find("thread-problem").is_some());
        assert!(live.shows("Builder is working on this"));
        let asked = live.asked();
        assert!(!asked.contains(&"search_sessions".into()), "{asked:?}");
    }
}

#[test]
fn a_stop_with_no_readable_answer_says_and_does_nothing() {
    let mut live = shown(&[session("running", "builder")], &[]);
    live.answer("stop_session", "@502 Bad Gateway\n<html>");
    live.asked();
    live.click("stop-session");
    wait(&mut live, "the answer taken", |live| {
        live.sent().iter().any(|s| s.starts_with("stop_session"))
            && live.rt.state.reader.writes.is_empty()
    });
    assert!(live.rt.find("thread-problem").is_none());
    assert!(live.shows("Builder is working on this"));
    let asked = live.asked();
    assert!(!asked.contains(&"search_sessions".into()), "{asked:?}");
}

#[test]
fn a_second_press_on_stop_sends_it_again_as_the_old_button_does() {
    let mut live = shown(&[session("running", "builder")], &[]);
    live.answer("stop_session", "null");
    live.click("stop-session");
    live.click("stop-session");
    wait(&mut live, "both answered", |live| {
        live.rt.state.reader.writes.is_empty()
    });
    assert_eq!(stops(&live).len(), 2);
}

#[test]
fn a_refusal_that_arrives_after_leaving_is_not_told_to_the_next_visit() {
    let mut live = shown(&[session("running", "builder")], &[]);
    live.refuse("stop_session", "Not yours");
    live.click("stop-session");
    live.rt.update(|s, _| s.read_conversation("t".into()));
    wait(&mut live, "answered", |live| {
        live.rt.state.reader.writes.is_empty() && live.rt.find("session-banner").is_some()
    });
    assert!(!live.shows("Not yours"), "{:?}", live.shown());
}

#[test]
fn signing_out_drops_a_stop_on_its_way() {
    let mut live = shown(&[session("running", "builder")], &[]);
    live.answer("stop_session", "null");
    live.click("stop-session");
    live.rt.update(|s, _| s.suspend_reader());
    assert!(live.rt.state.reader.writes.is_empty());
}

#[test]
fn the_banner_changes_by_itself_as_a_run_starts_asks_and_ends() {
    let mut live = shown(&[session("queued", "builder")], &[]);
    assert!(
        live.shows("Builder is waiting to work on this"),
        "{:?}",
        live.shown()
    );
    assert!(live.rt.find("stop-session").is_none());
    assert!(live.rt.state.topics().contains("thread:t"));

    live.answer("search_sessions", &list(&[session("running", "builder")]));
    news(&mut live, "thread:t", "working", |live| {
        live.shows("Builder is working on this")
    });
    assert!(!live.shows("Builder is waiting to work on this"));

    let ask = |resolved: &str| {
        format!(
            r#"{{"id":"q","threadId":"t","senderId":"builder","type":"questionnaire","createdAt":"{}","resolvedAt":{resolved},"deletedAt":null,"redactedAt":null,"payload":{{"title":"Which?","question":"?","options":[]}}}}"#,
            at("09:30")
        )
    };
    live.answer("open_thread", &thread(&[ask("null")]));
    news(&mut live, "thread:t", "asking", |live| {
        live.shows("Builder is waiting for an answer")
    });
    live.answer(
        "open_thread",
        &thread(&[ask(r#""2026-10-20T09:40:00.000Z""#)]),
    );
    news(&mut live, "thread:t", "answered", |live| {
        live.shows("Builder is working on this")
    });
    live.answer("search_sessions", "[]");
    news(&mut live, "thread:t", "ended", |live| {
        live.rt.find("session-banner").is_none()
    });
}

#[test]
fn the_missing_runner_is_said_until_one_connects() {
    let ask = r#"{"id":"m1","threadId":"t","senderId":"u","type":"plain","createdAt":"2026-10-20T09:00:00.000Z","deletedAt":null,"payload":{"text":"@claude hi","refs":[{"kind":"mention","identityId":"r","displayName":"claude","sourceText":"@claude"}]}}"#;
    let mut live = shown(&[], &[ask.into()]);
    wait(&mut live, "no runner", |live| live.shows(NO_RUNNER));
    assert!(live.rt.find("stop-session").is_none());
    assert!(live.rt.state.topics().contains("users"));
    live.answer(
        "search_users",
        &WHO.replace(r#""runnerConnected":false"#, r#""runnerConnected":true"#),
    );
    news(&mut live, "users", "connected", |live| {
        live.shows("Waiting for claude to respond")
    });
    assert!(!live.shows(NO_RUNNER));
}

#[test]
fn a_run_that_says_nothing_of_a_runner_is_not_called_disconnected() {
    let ask = r#"{"id":"m1","threadId":"t","senderId":"u","type":"plain","createdAt":"2026-10-20T09:00:00.000Z","deletedAt":null,"payload":{"text":"@claude hi","refs":[{"kind":"mention","identityId":"r","displayName":"claude"}]}}"#;
    let mut live = Live::new();
    live.answer(
        "search_users",
        &WHO.replace(r#","runnerConnected":false"#, ""),
    );
    live.answer("open_thread", &thread(&[ask.into()]));
    live.rt.update(|s, tx| {
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    wait(&mut live, "the wait", |live| {
        live.shows("Waiting for claude to respond")
    });
}

#[test]
fn a_running_agent_leaves_no_room_for_a_waiting_line() {
    let live = shown(
        &[session("queued", "maya"), session("running", "builder")],
        &[],
    );
    assert!(live.shows("Builder is working on this"));
    assert!(live.rt.find("session-waiting").is_none());
}

#[test]
fn your_own_run_is_you_and_an_unknown_agent_is_someone() {
    for (agent, said) in [
        ("u", "You is working on this"),
        ("gone", "Someone is working on this"),
        ("maya", "Maya is working on this"),
    ] {
        let live = shown(&[session("running", agent)], &[]);
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
}

#[test]
fn reviewer_null_empty_unknown_run_and_system_match_old_rules() {
    let mut ppl = people();
    ppl.insert(
        SYSTEM.0,
        marks::Sender {
            name: SYSTEM.1,
            ..Default::default()
        },
    );
    let who = |id: &str| first_name(&ppl, "human-1", id);
    let check = |payload, expected| {
        let rows = [review(payload, "")];
        assert_eq!(
            run_banner("agent", &rows, &who, "human-1", Some(&at("09:45"))),
            expected,
            "{payload}"
        );
    };
    check(
        r#"{"reviewer":null}"#,
        "Someone is waiting for Someone's review",
    );
    check(
        r#"{"reviewer":""}"#,
        "Someone is waiting for Someone's review",
    );
    check(
        r#"{"reviewer":"ghost"}"#,
        "Someone is waiting for Someone's review",
    );
    check(
        r#"{"reviewer":"run-uuid-1"}"#,
        "Someone is waiting for Claude for Alice's review",
    );
    check(
        r#"{"reviewer":"system:propagation"}"#,
        "Someone is waiting for HyperIdle's review",
    );
    // Omitting reviewer still asks for your review, even when payload is redacted without redactedAt.
    check(r#"{"redacted":true}"#, "Someone is waiting for your review");
}

#[test]
fn dates_compare_by_instant() {
    for (started, asked, waiting) in [
        (
            "2026-10-20T09:45:00.000Z",
            "2026-10-20T11:45:00.000+02:00",
            true,
        ),
        (
            "2026-10-20T09:45:00.000Z",
            "2026-10-20T11:44:59.999+02:00",
            false,
        ),
        ("2026-10-20T09:45:00.05Z", "2026-10-20T09:45:00.1Z", true),
        (
            "2026-10-20T09:45:00.123000Z",
            "2026-10-20T09:45:00.123456Z",
            true,
        ),
        ("not-a-date", "2026-10-20T10:00:00.000Z", false),
        ("2026-10-20T09:45:00.000Z", "not-a-date", false),
    ] {
        let rows = [review("{}", &format!(r#","createdAt":"{asked}""#))];
        let got = run_banner("agent", &rows, &named, "me", Some(started));
        let want = if waiting {
            "Claude is waiting for your review"
        } else {
            "Claude is working on this"
        };
        assert_eq!(got, want, "started={started} asked={asked}");
    }
}

#[test]
fn waiting_skips_humans_unknowns_non_mentions_and_empty_queued_names() {
    let mixed = message(
        "human-1",
        "plain",
        r#"{"text":"@Bob @ghost @claude","refs":[
            {"kind":"document","identityId":"run-uuid-1","displayName":"doc"},
            {"kind":"mention","identityId":"human-2","displayName":"Bob"},
            {"kind":"mention","identityId":"ghost","displayName":"Ghost"},
            {"kind":"mention","identityId":"run-uuid-1","displayName":"claude"}
        ]}"#,
        "",
    );
    assert_eq!(waiting(&[mixed], true, None).as_deref(), Some(NO_RUNNER));

    // First mentioned agent wins even when a later mentioned run is disconnected.
    let two_agents = message(
        "human-1",
        "plain",
        r#"{"text":"@Aria @claude","refs":[
            {"kind":"mention","identityId":"agent-aria","displayName":"Aria"},
            {"kind":"mention","identityId":"run-uuid-1","displayName":"claude"}
        ]}"#,
        "",
    );
    assert_eq!(
        waiting(&[two_agents], true, Some("Builder")).as_deref(),
        Some("Builder is waiting to work on this")
    );

    // Empty queued name is falsy in JS, so it falls through to a pending mention or nothing.
    assert_eq!(waiting(&[], false, Some("")), None);
    let ask_aria = [mention("human-1", "agent-aria", "Aria")];
    assert_eq!(
        waiting(&ask_aria, false, Some("")).as_deref(),
        Some("Waiting for Aria to respond")
    );

    // Retired humans and runs still trigger the waiting rules.
    let mut ppl = people();
    ppl.insert(
        "ret-human",
        marks::Sender {
            name: "Sam Old",
            human: true,
            status: Some("retired"),
            ..Default::default()
        },
    );
    ppl.insert(
        "ret-run",
        marks::Sender {
            name: "Claude for Sam",
            human: false,
            run: true,
            status: Some("retired"),
            ..Default::default()
        },
    );
    let rows = [mention("ret-human", "ret-run", "claude")];
    assert_eq!(
        waiting_text(&rows, &ppl, &|_| true, None).as_deref(),
        Some(NO_RUNNER)
    );
}

#[test]
fn first_running_or_first_queued_session_wins_when_several_exist() {
    let live = shown(
        &[
            session("queued", "maya"),
            session("running", "r"),
            session("running", "builder"),
        ],
        &[],
    );
    assert!(
        live.shows("Claude for Finn is working on this"),
        "{:?}",
        live.shown()
    );
    assert!(!live.shows("Builder is working on this"));

    let queued = shown(
        &[
            session("ended", "builder"),
            session("queued", "r"),
            session("queued", "maya"),
        ],
        &[],
    );
    assert!(
        queued.shows("Claude for Finn is waiting to work on this"),
        "{:?}",
        queued.shown()
    );
    assert!(!queued.shows("Maya is waiting to work on this"));
}

#[test]
fn deleted_messages_are_skipped_while_redacted_and_huddle_rows_stay_in_order() {
    let ask = format!(
        r#"{{"id":"m1","threadId":"t","senderId":"u","type":"plain","createdAt":"{}","deletedAt":null,"redactedAt":null,"payload":{{"text":"@claude hi","refs":[{{"kind":"mention","identityId":"r","displayName":"claude"}}]}}}}"#,
        at("09:00")
    );
    let deleted = format!(
        r#"{{"id":"m2","threadId":"t","senderId":"builder","type":"plain","createdAt":"{}","deletedAt":"{}","redactedAt":null,"payload":{{"text":"deleted reply"}}}}"#,
        at("09:01"),
        at("09:02")
    );
    // Deleted newest message is excluded, so the earlier human @claude mention is newest.
    let live = shown(&[], &[ask.clone(), deleted]);
    assert!(live.shows(NO_RUNNER), "{:?}", live.shown());

    // A redacted message stays newest, hiding the earlier mention.
    let removed = format!(
        r#"{{"id":"m3","threadId":"t","senderId":"builder","type":"plain","createdAt":"{}","deletedAt":null,"redactedAt":"{}","payload":{{"redacted":true}}}}"#,
        at("09:03"),
        at("09:04")
    );
    let live = shown(&[], &[ask.clone(), removed]);
    assert!(live.rt.find("session-waiting").is_none());

    // A huddle message stays newest too, hiding the earlier mention.
    let huddle = format!(
        r#"{{"id":"h1","threadId":"t","senderId":"u","type":"huddle","createdAt":"{}","deletedAt":null,"redactedAt":null,"payload":{{"startedAt":"{}","endedAt":null,"people":[]}}}}"#,
        at("09:05"),
        at("09:05")
    );
    let live = shown(&[], &[ask, huddle]);
    assert!(live.rt.find("session-waiting").is_none());
}

#[test]
fn banner_task_card_sidebar_and_mention_picker_agree_on_a_run() {
    let mut live = Live::new();
    live.answer("search_users", WHO);
    live.answer(
        "search_threads",
        r#"[{"id":"t","computedTitle":"Run check","lastActiveAt":"2026-10-20T09:10:00.000Z","lastSenderId":"r","lastMessagePreview":"Working","mentionsYou":false,"need":"review","pinned":false,"position":0,"resolvedAt":null}]"#,
    );
    live.answer(
        "search_tasks",
        r#"[{"id":"tk1","parentTaskId":null,"teamId":"team","ownerAgentId":null,"title":"Fix trial copy","state":"in_progress","need":null,"paused":null,"threadId":"t","createdAt":"2026-10-20T09:05:00.000Z","updatedAt":"2026-10-20T09:05:00.000Z","archivedAt":null,"position":0}]"#,
    );
    live.answer(
        "search_sessions",
        r#"[{"id":"s1","agentId":"r","taskId":"tk1","threadId":"t","state":"running","startedAt":"2026-10-20T09:00:00.000Z"}]"#,
    );
    let review_msg = format!(
        r#"{{"id":"rev1","threadId":"t","senderId":"r","type":"review","createdAt":"{}","resolvedAt":null,"deletedAt":null,"redactedAt":null,"payload":{{"title":"Trial copy","reasoning":["Clearer"],"parts":[]}}}}"#,
        at("09:10")
    );
    live.answer("open_thread", &thread(&[review_msg]));
    live.rt.update(|s, tx| {
        s.moment = parse_iso_ms(NOW);
        s.sync_sidebar();
        s.go(Route::conversation("t"), tx);
    });
    wait(&mut live, "all loaded", |live| {
        live.shows("Claude for Finn is waiting for your review")
            && live.shows("Claude for Finn owns this")
            && live.rt.find("row-t").is_some()
    });
    // Sidebar row uses the run's full name ("Claude for Finn"), matching banner and task card.
    assert!(
        live.rt
            .accessibility_tree()
            .nodes
            .iter()
            .any(|(_, n)| n.author_id() == Some("row-t")
                && n.label().is_some_and(|l| l.contains("Claude for Finn"))),
        "sidebar row did not name the run"
    );
    // Message box picker excludes the run row and offers @claude instead.
    live.click("message-draft");
    live.rt.key(KeyEvent {
        key: Key::Text("@".into()),
        mods: Mods::default(),
    });
    live.poll();
    assert!(live.rt.find("mention-program:claude").is_some());
    assert!(live.rt.find("mention-r").is_none());
}

#[test]
fn problem_clears_only_on_send_and_stays_after_pin_archive_and_stop() {
    let q = format!(
        r#"{{"id":"q1","threadId":"t","senderId":"builder","type":"questionnaire","createdAt":"{}","resolvedAt":null,"deletedAt":null,"redactedAt":null,"payload":{{"title":"Pick","question":"Which?","options":["Yes"]}}}}"#,
        at("09:10")
    );
    let mut live = shown(&[session("running", "builder")], &[q]);
    live.refuse("stop_session", "Cannot stop yet");
    live.click("stop-session");
    wait(&mut live, "refusal shown", |live| {
        live.shows("Cannot stop yet")
    });

    // Successful Stop does not clear an existing problem line.
    live.answer("stop_session", "null");
    live.click("stop-session");
    wait(&mut live, "stop answered", |live| {
        live.rt.state.reader.writes.is_empty()
    });
    assert!(live.shows("Cannot stop yet"));

    // Successful Pin (After::Adjusted) does not clear the problem line either.
    live.answer("adjust_thread", "null");
    live.click("pin-thread");
    wait(&mut live, "pin answered", |live| {
        live.rt.state.reader.writes.is_empty()
    });
    assert!(live.shows("Cannot stop yet"));

    // Successful question answer (After::Sent) clears the problem line.
    live.answer("send_message", "null");
    live.click("opt-q1-0");
    wait(&mut live, "problem cleared", |live| {
        live.rt.find("thread-problem").is_none()
    });
}

#[test]
fn stop_is_a_focusable_button_between_header_and_composer_in_accessibility_and_tab_order() {
    let mut live = shown(
        &[session("running", "builder")],
        &[row("m1", "maya", "08:12", "Hi")],
    );
    let tree = live.rt.accessibility_tree();
    let stop = &tree
        .nodes
        .iter()
        .find(|(_, n)| n.author_id() == Some("stop-session"))
        .expect("stop button in a11y tree")
        .1;
    assert_eq!(stop.role(), rune::a11y::Role::Button);
    assert_eq!(stop.label(), Some("Stop"));
    assert!(!stop.is_disabled());

    // Shift+Tab from the composer reaches Stop right after the message list (caret browsing).
    live.click("message-draft");
    let mut reached = false;
    for _ in 0..4 {
        live.rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        live.poll();
        if live
            .rt
            .elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some("stop-session") && e.focused)
        {
            reached = true;
            break;
        }
    }
    assert!(reached, "Shift+Tab from composer should reach Stop");

    // Waiting banner has no button and exposes its text to assistive tech.
    let waiting_live = shown(&[session("queued", "builder")], &[]);
    let wtree = waiting_live.rt.accessibility_tree();
    assert!(
        !wtree
            .nodes
            .iter()
            .any(|(_, n)| n.author_id() == Some("stop-session"))
    );
    assert!(wtree.nodes.iter().any(|(_, n)| {
        n.label() == Some("Builder is waiting to work on this")
            || n.value() == Some("Builder is waiting to work on this")
    }));
}

#[test]
fn thread_update_reloads_users_so_a_new_run_row_shows_no_runner_and_banner_uses_right_ink() {
    let mut live = shown(&[], &[]);
    assert!(live.rt.find("session-waiting").is_none());
    let ask = r#"{"id":"m1","threadId":"t","senderId":"u","type":"plain","createdAt":"2026-10-20T09:00:00.000Z","deletedAt":null,"payload":{"text":"@claude hi","refs":[{"kind":"mention","identityId":"r-new","displayName":"claude","sourceText":"@claude"}]}}"#;
    let with_new_run = WHO.replace(r#""id":"r""#, r#""id":"r-new""#);
    live.answer("search_users", &with_new_run);
    live.answer("open_thread", &thread(&[ask.into()]));
    // Only thread:t fires (not "users"), yet search_users reloads as in Thread.tsx.
    news(&mut live, "thread:t", "new run no runner", |live| {
        live.shows(NO_RUNNER)
    });

    // Running banner and its Stop button use ink_2; waiting banner uses ink_3.
    let t = theme();
    let wait_color = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some(NO_RUNNER))
        .and_then(|e| e.text_color);
    assert_eq!(wait_color, Some(t.ink_3));

    let running = shown(&[session("running", "builder")], &[]);
    let run_color = running
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Builder is working on this"))
        .and_then(|e| e.text_color);
    let stop_color = running
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("Stop"))
        .and_then(|e| e.text_color);
    assert_eq!(run_color, Some(t.ink_2));
    assert_eq!(stop_color, Some(t.ink_2));
}
