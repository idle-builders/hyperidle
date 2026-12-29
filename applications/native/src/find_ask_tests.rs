//! The Ask side of the box, as Find.test.tsx, find-hits.test.ts and find.spec.ts have it.
use super::find_overlay::{at_work, has, open, plain, press, typed};
use super::*;
use crate::find::ask::askable;
use rune::{Key, Mods};
use serde_json::Value;

const SAVED: &str = "Saved as a thread in Conversations";
const MADE: &str = r#"{"thread":{"id":"th-new"}}"#;
const SENT: &str = r#"{}"#;

fn thread(messages: &str) -> String {
    format!(r#"{{"thread":{{"id":"th-new","computedTitle":"How long?"}},"messages":[{messages}]}}"#)
}

fn said(id: &str, sender: &str, text: &str, refs: &str) -> String {
    format!(
        r#"{{"id":"{id}","senderId":"{sender}","type":"plain","deletedAt":null,"payload":{{"text":"{text}","refs":[{refs}]}}}}"#
    )
}

/// The box turned to Ask, with a server that saves the question.
fn asking() -> Live {
    let mut live = at_work();
    open(&mut live);
    plain(&mut live, Key::Tab);
    live.answer("adjust_thread", MADE);
    live.answer("send_message", SENT);
    live.answer("open_thread", &thread(""));
    live
}

fn says(live: &mut Live, words: &str) {
    let until = Instant::now() + Duration::from_secs(10);
    while !live.shows(words) {
        assert!(Instant::now() < until, "never: {words}: {:?}", live.shown());
        live.poll();
        live.work();
        thread::sleep(Duration::from_millis(3));
    }
}

fn ask(live: &mut Live, words: &str) {
    typed(live, words);
    plain(live, Key::Enter);
}

/// The bodies sent to `action`, oldest first.
fn bodies(live: &Live, action: &str) -> Vec<Value> {
    let sent = live.sent();
    sent.iter()
        .filter_map(|line| line.strip_prefix(action)?.strip_prefix(' '))
        .filter_map(crate::local::json)
        .collect()
}

fn field(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").into()
}

fn value(live: &Live, key: &str) -> String {
    let tree = live.rt.accessibility_tree();
    tree.nodes
        .iter()
        .find(|(_, node)| node.author_id() == Some(key))
        .and_then(|(_, node)| node.value())
        .unwrap_or_default()
        .to_owned()
}

fn disabled(live: &Live, key: &str) -> bool {
    let tree = live.rt.accessibility_tree();
    let found = tree
        .nodes
        .iter()
        .find(|(_, node)| node.author_id() == Some(key));
    found.expect(key).1.is_disabled()
}

fn modified(live: &mut Live, cmd: bool, ctrl: bool) {
    press(
        live,
        Key::Enter,
        Mods {
            cmd,
            ctrl,
            ..Mods::default()
        },
    );
}

fn offered(users: &str) -> Vec<String> {
    let users = crate::local::json(users).unwrap();
    askable(users.as_array().unwrap().iter(), "me")
        .into_iter()
        .map(|a| format!("{}={}", a.id(), a.name()))
        .collect()
}

#[test]
fn programs_are_offered_on_a_fresh_install_and_while_a_run_is_live() {
    let founder = r#"{"id":"me","name":"Founder","kind":"human"}"#;
    let run = r#"{"id":"claude-run-1","name":"Claude for Founder","kind":"ai","run":true}"#;
    for users in [format!("[{founder}]"), format!("[{founder},{run}]")] {
        assert_eq!(
            offered(&users),
            ["program:claude=@claude", "program:codex=@codex"]
        );
    }
}

#[test]
fn your_oldest_named_agent_comes_first_and_retired_agents_are_left_out() {
    let agent = |id: &str, owner: &str, created: &str, status: &str| {
        format!(
            r#"{{"id":"{id}","name":"{id}","kind":"ai","ownerUserId":"{owner}","createdAt":"{created}","status":"{status}"}}"#
        )
    };
    let users = format!(
        "[{},{},{},{}]",
        agent("b2", "me", "2026-06-01", "active"),
        agent("b1", "me", "2026-01-01", "active"),
        agent("shared", "other", "2025-01-01", "active"),
        agent("retired", "", "2024-01-01", "retired"),
    );
    let ids: Vec<String> = offered(&users);
    assert_eq!(
        ids,
        [
            "b1=b1",
            "b2=b2",
            "shared=shared",
            "program:claude=@claude",
            "program:codex=@codex"
        ]
    );
}

#[test]
fn tab_and_the_switch_keep_the_words_and_the_ask_side_says_what_return_does() {
    let mut live = at_work();
    open(&mut live);
    typed(&mut live, "  why");
    plain(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("find-query"));
    assert_eq!(value(&live, "find-query"), "  why");
    assert_eq!(label(&live, "find-query"), "Ask");
    assert_eq!(value(&live, "find-who"), "Builder");
    assert!(live.shows(
        "↵ asks Builder. The question is saved as a thread in Conversations, and the answer \
         shows here as it is written."
    ));
    for said in ["ask", "back to find"] {
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
    for gone in [SAVED, "follow up", "open thread", "ask instead"] {
        assert!(!live.shows(gone), "{gone}: {:?}", live.shown());
    }
    typed(&mut live, "?");
    plain(&mut live, Key::Tab);
    assert_eq!(label(&live, "find-query"), "Find");
    assert_eq!(label(&live, "ask-from-find"), "Ask Builder about “why?”");
    live.click("find-mode-ask");
    assert_eq!(label(&live, "find-query"), "Ask");
    assert_eq!(live.focused().as_deref(), Some("find-mode-ask"));
    live.click("find-mode-find");
    assert_eq!(value(&live, "find-query"), "  why?");
    live.click("ask-from-find");
    assert_eq!(live.focused(), None);
    assert_eq!(value(&live, "find-query"), "  why?");

    live.focus("find-query");
    plain(&mut live, Key::Escape);
    assert!(!live.rt.state.find.active);
    open(&mut live);
    assert_eq!(value(&live, "find-query"), "");
    assert_eq!(label(&live, "find-query"), "Find");
}

#[test]
fn nobody_to_ask_is_said_and_return_does_nothing() {
    let mut live = at_work();
    live.answer(
        "search_users",
        r#"[{"id":"u","name":"Claude"},{"id":"v","name":"Codex"}]"#,
    );
    live.rt
        .update(|s, _| s.sidebar.as_mut().unwrap().data.reload_users());
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.users().count() == 2
    });
    open(&mut live);
    plain(&mut live, Key::Tab);
    assert!(live.shows("No agent to ask."));
    assert!(!has(&live, "find-who"));
    ask(&mut live, "anyone?");
    live.settle();
    assert!(bodies(&live, "adjust_thread").is_empty());
    assert_eq!(value(&live, "find-query"), "anyone?");
}

#[test]
fn return_saves_the_question_as_a_thread_with_the_agent_and_sends_it() {
    let mut live = asking();
    let long = format!("How long? {}", "é".repeat(130));
    ask(&mut live, &format!("  {long}  "));
    // A second Return while it is on its way does nothing.
    plain(&mut live, Key::Enter);
    says(&mut live, SAVED);
    let made = bodies(&live, "adjust_thread");
    assert_eq!(made.len(), 1);
    let title: String = long.chars().take(120).collect();
    assert_eq!(field(&made[0], "title"), title);
    assert_eq!(made[0].get("members").unwrap().to_string(), r#"["b1"]"#);
    let sent = bodies(&live, "send_message");
    assert_eq!(sent.len(), 1);
    assert_eq!(field(&sent[0], "threadId"), "th-new");
    assert_eq!(field(&sent[0], "text"), long);
    assert_eq!(value(&live, "find-query"), "");
    assert!(disabled(&live, "find-who"));
    for said in ["follow up", "open thread", "back to find"] {
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }

    // A follow-up goes to the same thread.
    ask(&mut live, "and then?");
    wait(&mut live, |_| true);
    live.settle();
    assert_eq!(bodies(&live, "adjust_thread").len(), 1);
    let sent = bodies(&live, "send_message");
    assert_eq!(field(&sent[1], "threadId"), "th-new");
    assert_eq!(field(&sent[1], "text"), "and then?");
    assert_ne!(field(&sent[0], "clientKey"), field(&sent[1], "clientKey"));
}

#[test]
fn a_program_is_named_before_the_first_question_only_and_joins_no_one() {
    let mut live = at_work();
    live.answer("search_users", r#"[{"id":"u","name":"Finn Olsen"}]"#);
    live.rt
        .update(|s, _| s.sidebar.as_mut().unwrap().data.reload_users());
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.users().count() == 1
    });
    open(&mut live);
    plain(&mut live, Key::Tab);
    live.answer("adjust_thread", MADE);
    live.answer("send_message", SENT);
    live.answer(
        "open_thread",
        &thread(&said("q", "u", r"@claude\n\nProgram?", "")),
    );
    ask(&mut live, "Program?");
    says(&mut live, "@claude Program?");
    assert!(live.shows("@C"));
    assert!(live.shows("@claude is answering"));
    let made = bodies(&live, "adjust_thread");
    assert_eq!(made[0].get("members"), None);
    let sent = bodies(&live, "send_message");
    assert_eq!(field(&sent[0], "text"), "@claude\n\nProgram?");
    ask(&mut live, "more");
    live.settle();
    assert_eq!(field(&bodies(&live, "send_message")[1], "text"), "more");
}

#[test]
fn the_answer_shows_as_it_is_written_with_its_sources() {
    let mut live = asking();
    live.answer("open_thread", &thread(&said("q", "u", "How long?", "")));
    ask(&mut live, "How long?");
    says(&mut live, "Builder is answering");
    assert!(live.shows("BU"));
    assert!(!live.shows("Sources"));
    // The thread is one the live connection listens to.
    assert!(live.rt.state.topics().contains("thread:th-new"));

    let refs = r#"{"kind":"document","id":"d1"},{"kind":"task","id":"w1"},{"kind":"document","id":"d1"},{"kind":"mention","identityId":"u"}"#;
    let messages = format!(
        "{},{}",
        said("a", "b1", "Fourteen days.", refs),
        said("q", "u", "How long?", r#"{"kind":"document","id":"mine"}"#)
    );
    live.answer("open_thread", &thread(&messages));
    live.answer("search_documents", r#"[{"id":"d1","title":"Trials"}]"#);
    live.answer("search_tasks", r#"[{"id":"w1","title":"Trial task"}]"#);
    live.rt.update(|s, _| s.changed("thread:th-new"));
    says(&mut live, "Fourteen days.");
    says(&mut live, "Trials");
    says(&mut live, "Trial task");
    for said in ["How long?", "Sources", "Document", "Task"] {
        assert!(live.shows(said), "{said}: {:?}", live.shown());
    }
    assert!(!live.shows("Builder is answering"));
    let asked = bodies(&live, "search_documents");
    assert_eq!(asked[asked.len() - 1].to_string(), r#"{"ids":["d1"]}"#);
    assert!(!has(&live, "ask-source-mine"));

    // Flipping to Find and back keeps the thread; its answer is read again.
    plain(&mut live, Key::Tab);
    assert!(!live.shows("Fourteen days."));
    assert!(!live.rt.state.topics().contains("thread:th-new"));
    plain(&mut live, Key::Tab);
    says(&mut live, "Fourteen days.");

    live.click("ask-source-w1");
    assert!(!live.rt.state.find.active);
    assert_eq!(address(&live), "/work/w1");
    assert_eq!(live.focused(), None);
}

#[test]
fn a_link_in_an_answer_goes_there_and_the_box_stays() {
    let mut live = asking();
    let link = r"See [it](/knowledge/d9)";
    live.answer("open_thread", &thread(&said("a", "b1", link, "")));
    ask(&mut live, "Where?");
    says(&mut live, "See it");
    let line = live
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref() == Some("See it"))
        .unwrap();
    let [x, y, w, h] = line.rect;
    // The link is the last word of the line.
    let at = (x + rune::text::measure("See it", &[], crate::design::theme().t_lead, None).0 - 4.)
        .min(x + w - 2.);
    live.rt.pointer_down(at, y + h / 2.);
    live.rt.pointer_up(at, y + h / 2.);
    live.rt.frame(1.);
    assert_eq!(address(&live), "/knowledge/d9");
    assert!(live.rt.state.find.active);
}

#[test]
fn a_refusal_is_said_in_the_servers_words_and_a_failed_first_send_takes_the_thread_back() {
    for (action, answer, words, deleted) in [
        ("adjust_thread", "!No room.", "No room.", false),
        (
            "adjust_thread",
            r#"@200 OK
{"ok":false,"problems":[]}"#,
            "The question did not start.",
            false,
        ),
        ("send_message", "!Too long.", "Too long.", true),
        (
            "send_message",
            r#"@200 OK
{"ok":false,"problems":[]}"#,
            "It did not send.",
            true,
        ),
    ] {
        let mut live = asking();
        live.answer(action, answer);
        ask(&mut live, "Why?");
        says(&mut live, words);
        assert_eq!(value(&live, "find-query"), "Why?", "{words}");
        assert!(!live.shows(SAVED));
        let calls = bodies(&live, "adjust_thread");
        let taken = calls
            .iter()
            .any(|b| b.get("deleted").and_then(Value::as_bool) == Some(true));
        assert_eq!(taken, deleted, "{words}");
        // The line stays when the box turns, and goes when a question is sent.
        plain(&mut live, Key::Tab);
        plain(&mut live, Key::Tab);
        assert!(live.shows(words));
        live.answer("adjust_thread", MADE);
        live.answer("send_message", SENT);
        plain(&mut live, Key::Enter);
        says(&mut live, SAVED);
        assert!(!live.shows(words));
    }
}

#[test]
fn a_question_whose_answer_was_lost_is_repeated_under_the_same_keys() {
    let mut live = asking();
    live.answer("send_message", "@200 OK\nnot an answer");
    ask(&mut live, "Twice?");
    live.settle();
    wait(&mut live, |_| true);
    assert_eq!(value(&live, "find-query"), "Twice?");
    live.answer("send_message", SENT);
    plain(&mut live, Key::Enter);
    says(&mut live, SAVED);
    let keys = live.keys();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
    let sent = bodies(&live, "send_message");
    assert_eq!(field(&sent[0], "clientKey"), field(&sent[1], "clientKey"));
}

#[test]
fn command_or_control_return_opens_the_thread_once_there_is_one() {
    for (cmd, ctrl) in [(true, false), (false, true)] {
        let mut live = asking();
        typed(&mut live, "Open?");
        modified(&mut live, cmd, ctrl);
        live.settle();
        assert!(live.rt.state.find.active);
        assert!(bodies(&live, "adjust_thread").is_empty());
        plain(&mut live, Key::Enter);
        says(&mut live, SAVED);
        modified(&mut live, cmd, ctrl);
        assert!(!live.rt.state.find.active);
        assert_eq!(address(&live), "/conversations/th-new");
        says(&mut live, "How long?");
        assert_eq!(live.focused(), None);
    }
}

#[test]
fn a_box_closed_with_a_question_on_its_way_still_sends_it_and_the_next_box_is_new() {
    let mut live = asking();
    live.answer("send_message", "!No.");
    ask(&mut live, "Gone?");
    plain(&mut live, Key::Escape);
    live.settle();
    assert_eq!(bodies(&live, "send_message").len(), 1);
    let calls = bodies(&live, "adjust_thread");
    assert_eq!(calls.len(), 2, "the thread is taken back");
    open(&mut live);
    plain(&mut live, Key::Tab);
    assert!(!live.shows("No."));
    assert_eq!(value(&live, "find-query"), "");
}

#[test]
fn a_growing_answer_stays_where_you_read_it_and_the_box_turned_starts_at_the_top() {
    let mut live = asking();
    let long = "line\\n".repeat(80);
    live.answer("open_thread", &thread(&said("a", "b1", &long, "")));
    ask(&mut live, "Long?");
    says(&mut live, "line");
    let top = |live: &Live| {
        let all = live.rt.elements();
        all.iter()
            .find(|e| e.key.as_deref() == Some("ask-said-a"))
            .map(|e| e.rect[1])
            .unwrap()
    };
    let start = top(&live);
    let (x, y) = live.rt.find("find-ask").unwrap();
    live.rt.wheel(x, y, -200.);
    live.rt.frame(1.);
    let read = top(&live);
    assert!(read < start, "{read} {start}");
    let longer = format!("{long}the end");
    live.answer("open_thread", &thread(&said("a", "b1", &longer, "")));
    live.rt.update(|s, _| s.changed("thread:th-new"));
    says(&mut live, "the end");
    assert_eq!(top(&live), read, "it does not follow the end");
    plain(&mut live, Key::Tab);
    plain(&mut live, Key::Tab);
    says(&mut live, "the end");
    assert_eq!(top(&live), start);
}

#[test]
fn tab_and_escape_are_the_fields_keys_alone() {
    let mut live = asking();
    live.focus("find-who");
    plain(&mut live, Key::Escape);
    assert!(live.rt.state.find.active);
    plain(&mut live, Key::Tab);
    assert!(live.rt.state.find.asking);
}

#[test]
fn an_edited_answer_drops_old_sources_and_reads_their_titles_again_if_they_return() {
    let mut live = asking();
    let source = r#"{"kind":"document","id":"page"}"#;
    let original = thread(&said("a", "b1", "Here", source));
    live.answer("open_thread", &original);
    live.answer(
        "search_documents",
        r#"[{"id":"page","title":"First title"}]"#,
    );
    ask(&mut live, "Where?");
    says(&mut live, "First title");

    let hidden = said("deleted", "b1", "Gone", source).replace("null", "1");
    let redacted =
        said("hidden", "b1", "Private", source).replace("\"text\"", "\"redacted\":true,\"text\"");
    let status = said("event", "b1", "Working", source).replace("plain", "status");
    let edit = said("a", "b1", "Changed", "");
    live.answer(
        "open_thread",
        &thread(&format!("{hidden},{redacted},{status},{edit}")),
    );
    live.rt.update(|s, _| s.changed("thread:th-new"));
    says(&mut live, "Changed");
    for absent in ["Gone", "Private", "Working", "Sources", "First title"] {
        assert!(!live.shows(absent), "{absent}");
    }
    live.answer("open_thread", &original);
    live.answer("search_documents", "[]");
    live.rt.update(|s, _| s.asked_reread());
    says(&mut live, "Sources");
    assert!(has(&live, "ask-source-page"));
    assert!(!live.shows("First title"));
}

#[test]
fn a_question_in_flight_belongs_to_the_original_agent_and_box() {
    let mut live = asking();
    ask(&mut live, "**First** @name");
    typed(&mut live, " second");
    plain(&mut live, Key::Enter);
    live.focus("find-who");
    typed(&mut live, "@");
    assert_eq!(value(&live, "find-who"), "@claude");
    live.focus("find-query");
    plain(&mut live, Key::Tab);
    live.settle();
    plain(&mut live, Key::Tab);
    says(&mut live, SAVED);
    assert_eq!(value(&live, "find-query"), "");
    assert_eq!(value(&live, "find-who"), "Builder");
    let sent = bodies(&live, "send_message");
    assert_eq!(sent.len(), 1);
    assert_eq!(field(&sent[0], "text"), "**First** @name");
}

#[test]
fn changing_the_words_or_target_after_a_lost_reply_starts_a_new_question() {
    for change_agent in [false, true] {
        let mut live = asking();
        live.answer("send_message", "@200 OK\nnot an answer");
        let title = format!("{}🙂", "a".repeat(118));
        ask(&mut live, &format!("{title}?"));
        live.settle();
        live.answer("send_message", SENT);
        if change_agent {
            live.click("find-who");
            live.rt.resolve_popup(Some("program:codex")).unwrap();
            live.focus("find-query");
        } else {
            typed(&mut live, "!");
        }
        plain(&mut live, Key::Enter);
        says(&mut live, SAVED);
        let made = bodies(&live, "adjust_thread");
        assert_eq!(field(&made[1], "title"), title);
        let keys = live.keys();
        assert_ne!(keys[0], keys[1]);
        let sent = bodies(&live, "send_message");
        assert_ne!(field(&sent[0], "clientKey"), field(&sent[1], "clientKey"));
        if change_agent {
            assert!(made[1].get("members").is_none());
            assert_eq!(field(&sent[1], "text"), format!("@codex\n\n{title}?"));
        } else {
            assert_eq!(field(&sent[1], "text"), format!("{title}?!"));
        }
    }
}

#[test]
fn an_ask_reply_after_sign_out_cannot_fill_a_new_box() {
    let mut live = asking();
    ask(&mut live, "First account");
    live.rt.update(|s, _| s.suspend_reader());
    open(&mut live);
    plain(&mut live, Key::Tab);
    typed(&mut live, "New box");
    live.settle();
    assert_eq!(value(&live, "find-query"), "New box");
    assert!(!live.shows(SAVED));
    assert!(!live.rt.state.topics().contains("thread:th-new"));
}

#[test]
fn a_chosen_program_yields_to_a_person_of_the_same_name_while_open() {
    let mut live = asking();
    live.click("find-who");
    live.rt.resolve_popup(Some("program:codex")).unwrap();
    says(
        &mut live,
        "↵ asks @codex. The question is saved as a thread in Conversations, and the answer shows here as it is written.",
    );
    live.answer("search_users",r#"[{"id":"other","name":"Codex","kind":"human"},{"id":"new","kind":"ai","name":"Writer"}]"#);
    live.rt.update(|s, _| s.changed("users"));
    wait(&mut live, |s| {
        s.find.users_ready() && s.sidebar.as_ref().unwrap().data.users().count() == 2
    });
    assert_eq!(value(&live, "find-who"), "Writer");
    live.answer(
        "search_users",
        r#"[{"id":"new","kind":"ai","name":"Writer","status":"retired"}]"#,
    );
    live.rt.update(|s, _| s.changed("users"));
    wait(&mut live, |s| {
        s.find.users_ready() && s.sidebar.as_ref().unwrap().data.users().count() == 1
    });
    assert_eq!(value(&live, "find-who"), "@codex");
}

#[test]
fn a_large_answer_starts_at_the_top_and_its_words_can_be_selected() {
    let mut live = asking();
    let long = format!("Read this sentence.\\n{}\\nLast.", "a word ".repeat(7315));
    live.answer("open_thread", &thread(&said("a", "b1", &long, "")));
    ask(&mut live, "Long?");
    says(&mut live, "Read this sentence.");
    let line = |live: &Live| {
        live.rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("ask-said-a-0"))
            .unwrap()
            .rect
    };
    let first = line(&live);
    for key in [Key::PageDown, Key::Down] {
        plain(&mut live, key);
        assert_eq!(line(&live), first);
    }
    let [x, y, _, h] = first;
    live.rt.pointer_down(x + 2., y + h / 2.);
    live.rt.pointer_move(x + 55., y + h / 2.);
    live.rt.pointer_up(x + 55., y + h / 2.);
    live.rt.frame(0.1);
    assert!(live.rt.selected_text().is_some_and(|s| s.contains("Read")));
}

#[test]
fn closing_after_a_lost_reply_clears_the_box_but_keeps_the_retry_keys() {
    let mut live = asking();
    live.answer("send_message", "@200 OK\nnot an answer");
    ask(&mut live, "Lost?");
    live.settle();
    plain(&mut live, Key::Escape);
    open(&mut live);
    plain(&mut live, Key::Tab);
    assert_eq!(value(&live, "find-query"), "");
    live.answer("send_message", SENT);
    ask(&mut live, "Lost?");
    says(&mut live, SAVED);
    let keys = live.keys();
    assert!(keys[0] == keys[1]);
    let sent = bodies(&live, "send_message");
    assert!(field(&sent[0], "clientKey") == field(&sent[1], "clientKey"));
}

#[test]
fn ask_waits_for_its_own_list_even_with_the_sidebar_loaded() {
    let mut live = at_work();
    live.before_answers(|live| {
        super::find_overlay::open_before_answers(live);
        plain(live, Key::Tab);
        assert!(live.shows("No agent to ask."));
    });
    says(
        &mut live,
        "↵ asks Builder. The question is saved as a thread in Conversations, and the answer shows here as it is written.",
    );
}
