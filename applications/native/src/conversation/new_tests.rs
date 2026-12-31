//! Thread.tsx `NewConversation` and its first start, as a person uses them: thread.spec.ts,
//! start.spec.ts and thread-timeline.test.ts `titleFrom`.

use super::title_from;
use crate::{draft::Record, navigation::refresh_tests::Live, route::Route};
use rune::{Key, KeyEvent, Mods};
use std::{fs, path::PathBuf, time::Instant};

const PEOPLE: &str = r#"[
    {"id":"a1","name":"Builder","kind":"ai","ownerUserId":"u","status":"active"},
    {"id":"u","name":"Finn Olsen","kind":"human","status":"active","teams":[{"id":"design","name":"Design"}]},
    {"id":"maya","name":"Maya Chen","kind":"human","status":"active"}
]"#;
const OLD: &str = r#"{"thread":{"id":"t","computedTitle":"Rollout"},"messages":[]}"#;
const MADE: &str = r#"{"thread":{"id":"new"}}"#;
const SENT: &str = r#"{"thread":{"id":"new","deletedAt":null},"message":{"id":"m","threadId":"new","senderId":"u","clientKey":"$key","type":"plain","redactedAt":null,"deletedAt":null,"payload":{"text":"$text"}}}"#;
const NOTE: &str = "Say what it is about and @mention who should be in it, people and agents alike. \
    Its first line becomes its title; you can change it later.";
const UNCONFIRMED: &str = "Could not confirm creation. Try again. It won’t be created twice.";

struct Desk {
    live: Live,
    profile: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.profile);
    }
}

impl Desk {
    /// The app on an old conversation.
    fn open(people: Option<&str>) -> Self {
        let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
        fs::create_dir(&profile).unwrap();
        let mut live = Live::new();
        live.rt.state.profile = profile.clone();
        if let Some(people) = people {
            live.answer("search_users", people);
        }
        live.answer("open_thread", OLD);
        live.rt.update(|s, tx| {
            s.sync_sidebar();
            s.go(Route::conversation("t"), tx);
        });
        let loaded = people.is_some();
        let mut desk = Self { live, profile };
        desk.until("the conversation", |live| {
            live.rt.find("message-draft").is_some()
                && (!loaded
                    || live
                        .rt
                        .state
                        .sidebar
                        .as_ref()
                        .is_some_and(|s| s.data.people().is_some()))
        });
        desk
    }

    fn new_page(address: &str) -> Self {
        let mut desk = Self::open(Some(PEOPLE));
        desk.go(address);
        desk
    }

    fn go(&mut self, address: &str) {
        let address = address.to_owned();
        self.live.rt.update(move |s, tx| s.follow(&address, tx));
        self.until("the box", |live| live.rt.find("message-draft").is_some());
    }

    fn until(&mut self, what: &str, done: impl Fn(&Live) -> bool) {
        let asked = Instant::now();
        loop {
            self.live.work();
            self.live.poll();
            if done(&self.live) {
                break;
            }
            assert!(asked.elapsed().as_secs() < 10, "never: {what}");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        self.live.poll();
    }

    fn type_in(&mut self, words: &str) {
        self.live.rt.paste(words);
        self.live.poll();
    }

    fn hit(&mut self, key: Key) {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        self.live.rt.key(event.clone());
        self.live.rt.key_up(event);
        self.live.poll();
    }

    /// Return, then everything it set off.
    fn send(&mut self) {
        self.hit(Key::Enter);
        self.live.settle();
    }

    /// The writes so far, as `action body`.
    fn writes(&self) -> Vec<String> {
        self.live
            .sent()
            .into_iter()
            .filter(|r| r.starts_with("adjust_thread ") || r.starts_with("send_message "))
            .collect()
    }

    fn words(&self) -> String {
        self.live.rt.state.composer.text().to_owned()
    }

    fn address(&self) -> String {
        self.live
            .rt
            .state
            .navigation
            .places
            .history
            .current()
            .to_string()
    }

    fn has(&self, key: &str) -> bool {
        self.live
            .rt
            .elements()
            .into_iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    fn saved(&self, thread: &str) -> Option<Record> {
        let scope = self.live.rt.state.status.as_ref().unwrap().scope(thread);
        scope.load(&self.profile).unwrap()
    }
}

#[test]
fn a_new_conversation_starts_with_the_picker_and_its_first_message_makes_it_a_thread() {
    let mut d = Desk::open(Some(PEOPLE));
    d.live.click("new-conversation");
    d.live.poll();
    assert_eq!(d.address(), "/conversations/new");
    for words in [
        "Thread",
        "New conversation",
        "not sent yet",
        NOTE,
        "Bring in",
        " bring in",
        " close",
    ] {
        assert!(d.live.shows(words), "{words}: {:?}", d.live.shown());
    }
    assert!(d.has("picker"));
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    d.type_in("Can we answer refund questions from the help centre? @Ma");
    d.hit(Key::Enter);
    assert!(d.writes().is_empty(), "the first Return picks the name");

    const TITLE: &str = "Can we answer refund questions from the help centre?";
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.live.answer(
        "open_thread",
        &format!(r#"{{"thread":{{"id":"new","computedTitle":"{TITLE}"}},"messages":[]}}"#),
    );
    d.live.answer(
        "search_threads",
        &format!(
            r#"[{{"id":"new","computedTitle":"{TITLE}","lastActiveAt":"2026-01-01T00:00:00Z"}}]"#
        ),
    );
    d.send();
    d.until("the thread", |live| {
        live.shows(TITLE) && live.rt.find("row-new").is_some()
    });
    assert_eq!(d.address(), "/conversations/new");
    let writes = d.writes();
    assert_eq!(
        writes[0],
        format!(r#"adjust_thread {{"members":["maya"],"title":"{TITLE}"}}"#)
    );
    assert!(
        writes[1].starts_with("send_message {\"clientKey\":")
            && writes[1].ends_with(&format!(
                r#""text":"{TITLE} @Maya Chen","threadId":"new"}}"#
            )),
        "{writes:?}"
    );
    assert_eq!(writes.len(), 2);
    assert_eq!(d.saved("new"), None);
    assert!(d.live.rt.state.reader.is_thread("new"));
    // Leaving NewConversation unmounts its focused box; the new thread opens unfocused.
    assert_ne!(d.live.focused().as_deref(), Some("message-draft"));
    // Back does not lead to the empty page again.
    d.live.rt.update(|s, tx| {
        s.back(tx);
    });
    assert_eq!(d.address(), "/conversations/t");
}

#[test]
fn nobody_mentioned_starts_nothing() {
    let mut d = Desk::new_page("/conversations/new");
    d.type_in("Hello all");
    d.send();
    assert!(d.live.shows("@mention who should be in it."));
    assert_eq!(d.words(), "Hello all");
    assert!(d.writes().is_empty());
}

#[test]
fn a_program_alone_is_enough_and_is_no_member() {
    for program in ["claude", "codex"] {
        let mut d = Desk::new_page("/conversations/new");
        d.live.answer("adjust_thread", MADE);
        d.live.answer("send_message", SENT);
        d.type_in(&format!("@{program} look at the numbers"));
        d.send();
        assert_eq!(
            d.writes()[0],
            r#"adjust_thread {"title":"look at the numbers"}"#
        );
    }
}

#[test]
fn a_teams_page_starts_it_in_that_team() {
    let mut d = Desk::new_page("/conversations/new?team=design");
    for words in [
        "in Design · not sent yet",
        "Everyone in Design can read it. Say what it is about; @mention who should answer, \
         people and agents alike. Its first line becomes its title; you can change it later.",
    ] {
        assert!(d.live.shows(words), "{words}: {:?}", d.live.shown());
    }
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    // Close the picker: nobody has to be mentioned.
    d.hit(Key::Escape);
    d.type_in("Hello");
    d.send();
    assert_eq!(
        d.writes()[0],
        r#"adjust_thread {"host":{"id":"design","kind":"team"},"title":"Hello"}"#
    );
}

#[test]
fn an_unknown_team_and_a_team_not_yet_read_say_so() {
    let mut d = Desk::new_page("/conversations/new?team=gone");
    assert!(d.live.shows("not sent yet"));
    d.hit(Key::Escape);
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.shows("This team could not be found."));
    assert!(d.writes().is_empty());

    let mut d = Desk::open(None);
    d.go("/conversations/new?team=design");
    d.type_in("Hello");
    d.send();
    assert!(d.live.shows("The team isn't available yet."));
    assert_eq!(d.words(), "Hello");
    assert!(d.writes().is_empty());
}

#[test]
fn a_refused_create_says_why_and_keeps_the_text() {
    let mut d = Desk::new_page("/conversations/new");
    d.live.refuse("adjust_thread", "No room.");
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.shows("No room."), "{:?}", d.live.shown());
    assert_eq!(d.words(), "@Builder hi");
    assert_eq!(d.writes().len(), 1);
    assert_eq!(d.address(), "/conversations/new");
    // A refusal is settled: the next try is a new one.
    d.send();
    let keys = d.live.keys();
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn a_refused_first_message_deletes_the_conversation_and_keeps_the_text() {
    let mut d = Desk::new_page("/conversations/new");
    d.live.answer("adjust_thread", MADE);
    d.live.answer(
        "send_message",
        r#"={"ok":false,"problems":[{"code":"x","message":"Too loud."}]}"#,
    );
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.shows("Too loud."), "{:?}", d.live.shown());
    assert_eq!(d.words(), "@Builder hi");
    assert_eq!(d.address(), "/conversations/new");
    let writes = d.writes();
    assert_eq!(writes[2], r#"adjust_thread {"deleted":true,"id":"new"}"#);
    assert_eq!(writes.len(), 3);
    assert_eq!(d.saved("new"), None);
}

#[test]
fn a_lost_create_answer_is_asked_again_under_the_same_key() {
    let mut d = Desk::new_page("/conversations/new");
    d.live.fail("adjust_thread");
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.shows(UNCONFIRMED), "{:?}", d.live.shown());
    assert_eq!(d.words(), "@Builder hi");
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.send();
    let writes = d.writes();
    assert_eq!(writes[0], writes[1]);
    assert_eq!(writes.len(), 3, "{writes:?}");
    let keys = d.live.keys();
    assert_eq!(keys[0], keys[1]);
    assert_eq!(d.address(), "/conversations/new");
}

#[test]
fn changed_words_after_a_lost_answer_leave_one_conversation() {
    let mut d = Desk::new_page("/conversations/new");
    d.live.fail("adjust_thread");
    d.type_in("@Builder hi");
    d.send();
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.type_in(" there");
    d.send();
    let writes = d.writes();
    assert_eq!(writes[1], writes[0], "the first one is asked for again");
    assert_eq!(writes[2], r#"adjust_thread {"deleted":true,"id":"new"}"#);
    assert!(writes[3].contains(r#""title":"hi there""#), "{writes:?}");
    assert!(writes[4].starts_with("send_message "), "{writes:?}");
    let keys = d.live.keys();
    assert_eq!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[3]);
}

#[test]
fn a_lost_send_answer_leaves_the_message_in_its_conversation() {
    let mut d = Desk::new_page("/conversations/new");
    d.live.answer("adjust_thread", MADE);
    d.live.fail("send_message");
    d.live.answer(
        "open_thread",
        r#"{"thread":{"id":"new","computedTitle":"hi"},"messages":[]}"#,
    );
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.rt.state.reader.is_thread("new"));
    d.until("the saved copy", |live| {
        live.rt.find("retry-message").is_some()
    });
    assert!(d.live.shows("@Builder hi"), "{:?}", d.live.shown());
    assert_eq!(d.saved("new").unwrap().text, "@Builder hi");
    assert!(!d.writes().iter().any(|w| w.contains("deleted")));
}

#[test]
fn leaving_throws_away_what_was_typed() {
    let mut d = Desk::new_page("/conversations/new");
    d.hit(Key::Escape);
    d.type_in("Half a thought");
    d.go("/conversations/t");
    assert_eq!(d.words(), "");
    d.go("/conversations/new");
    assert_eq!(d.words(), "");
    assert!(d.has("picker"));
    assert!(!d.profile.join("thread-drafts").exists());
}

/// Start.tsx: the workspace answers that a first start made a conversation.
fn first_start(d: &mut Desk, thread: &str) {
    let status = d.live.rt.state.status.clone();
    let (tell, updates) = std::sync::mpsc::channel();
    tell.send((status, None, true, Some(thread.to_owned())))
        .unwrap();
    d.live.rt.state.updates = Some(updates);
    d.live.poll();
}

const STARTED: &str =
    r#"{"thread":{"id":"start","computedTitle":"Getting started"},"messages":[]}"#;

#[test]
fn a_first_start_lands_in_its_conversation_with_an_agent_offered() {
    let mut d = Desk::open(Some(PEOPLE));
    // Hold open_thread unanswered until we verify the box is not shown before it loads.
    let hold = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let live_ep = d
        .live
        .rt
        .state
        .status
        .as_ref()
        .unwrap()
        .link
        .endpoint
        .clone();
    d.live.rt.state.status.as_mut().unwrap().link.endpoint =
        crate::local::Endpoint::Local(hold.local_addr().unwrap().port());
    d.live.answer("open_thread", STARTED);
    first_start(&mut d, "start");
    assert_eq!(d.address(), "/conversations/start?first=1");
    assert!(!d.has("message-draft"), "not before it has loaded");
    d.live.rt.state.status.as_mut().unwrap().link.endpoint = live_ep;
    drop(hold);
    d.until("the box", |live| live.rt.find("message-draft").is_some());
    assert!(d.live.shows("Getting started"));
    assert_eq!(d.words(), "@claude ");
    assert_eq!(d.live.rt.state.composer.edit_range(), (8, 8));
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    assert_eq!(d.saved("start"), None);
    assert!(d.live.rt.state.topics().contains("thread:start"));
    d.live.answer("open_thread", r#"{"thread":{"id":"start","computedTitle":"Getting started"},"messages":[{"id":"m","threadId":"start","senderId":"u","type":"plain","createdAt":"2026-01-01T00:00:00Z","payload":{"text":"Written from elsewhere."}}]}"#);
    d.live.rt.update(|s, _| s.changed("thread:start"));
    d.until("the first live message", |live| {
        live.shows("Written from elsewhere.")
    });
    // Not kept: an ordinary visit later finds the box empty.
    d.go("/conversations/t");
    d.go("/conversations/start");
    assert_eq!(d.words(), "");
}

#[test]
fn a_first_start_offers_nothing_over_a_draft_or_a_message() {
    let mut d = Desk::open(Some(PEOPLE));
    d.live.answer("open_thread", STARTED);
    let scope = d.live.rt.state.status.as_ref().unwrap().scope("start");
    let draft = Record {
        text: "my words".into(),
        key: None,
    };
    scope
        .save(&d.profile, &draft.text, draft.key.as_deref())
        .unwrap();
    first_start(&mut d, "start");
    d.until("the box", |live| live.rt.find("message-draft").is_some());
    assert_eq!(d.words(), "my words");
    assert_ne!(d.live.focused().as_deref(), Some("message-draft"));

    let mut d = Desk::open(Some(PEOPLE));
    d.live.answer(
        "open_thread",
        r#"{"thread":{"id":"start","computedTitle":"Getting started"},"messages":[{"id":"m","threadId":"start","senderId":"u","type":"plain","createdAt":"2026-01-01T00:00:00Z","payload":{"text":"hi"}}]}"#,
    );
    first_start(&mut d, "start");
    d.until("the message", |live| live.shows("hi"));
    assert_eq!(d.words(), "");
    assert_ne!(d.live.focused().as_deref(), Some("message-draft"));
}

#[test]
fn a_title_is_the_first_sentence_without_the_names() {
    let a61 = "a".repeat(61);
    let a62 = "a".repeat(62);
    let a63 = "a".repeat(63);
    let x63 = "x".repeat(63);
    let x64 = "x".repeat(64);
    let x65 = "x".repeat(65);
    let x80 = "x".repeat(80);
    let e32 = "🎉".repeat(32);
    let e33 = "🎉".repeat(33);
    let e30_5 = format!("{} {}", "🎉".repeat(30), "🎉".repeat(5));
    let a62_e = format!("{a62}🎉");
    let a63_e = format!("{a63}🎉");
    let a61_sp_e = format!("{a61} 🎉!");
    let a62_sp_e = format!("{a62} 🎉");
    let x64_y = format!("{x64} y");
    let x63_y = format!("{x63} y");
    let x64_ell = format!("{x64}…");
    let x63_ell = format!("{x63}…");
    let a61_ell = format!("{a61}…");
    let a62_ell = format!("{a62}…");
    let a63_ell = format!("{a63}…");
    let e32_ell = format!("{e32}…");
    let e30_ell = format!("{}…", "🎉".repeat(30));

    // Verified against old layers/core-ui/src/thread-timeline.ts `titleFrom` under Node 24.
    // The single case where JS slices mid-surrogate (`a63 + "🎉"`) cannot exist in valid UTF-8,
    // so Rust stops cleanly before the emoji (`a63 + "…"`).
    for (text, names, title) in [
        (
            "Can we answer refund questions from the help centre? @Maya Chen",
            &["Maya Chen"][..],
            "Can we answer refund questions from the help centre?",
        ),
        (
            "@Builder can you take a look\nmore below",
            &["Builder"][..],
            "can you take a look",
        ),
        (
            "@Maya Chen @Builder",
            &["Maya Chen", "Builder"][..],
            "With Maya Chen, Builder",
        ),
        (
            "@Builder next for Streak, as one task with parts: a week view. Work on a branch.",
            &["Builder"][..],
            "next for Streak, as one task with parts: a week view.",
        ),
        (
            "@Builder please add export and import of all the data so I can move it to another browser later",
            &["Builder"][..],
            "please add export and import of all the data so I can move it…",
        ),
        // Names inside names & equal names
        (
            "@Maya @Maya Chen check this",
            &["Maya", "Maya Chen"][..],
            "Chen check this",
        ),
        (
            "@Maya Chen @Maya check this",
            &["Maya Chen", "Maya"][..],
            "check this",
        ),
        (
            "@Al @Alex @Alexander",
            &["Al", "Alex", "Alexander"][..],
            "ex exander",
        ),
        (
            "@Alexander @Alex @Al",
            &["Alexander", "Alex", "Al"][..],
            "With Alexander, Alex, Al",
        ),
        ("@Alex @Alex hi", &["Alex", "Alex"][..], "hi"),
        ("@Alex @Alex", &["Alex", "Alex"][..], "With Alex, Alex"),
        // Dots in names
        (
            "@Dr. Maya please review this. And more.",
            &["Dr. Maya"][..],
            "please review this.",
        ),
        (
            "@J.R.R. Tolkien",
            &["J.R.R. Tolkien"][..],
            "With J.R.R. Tolkien",
        ),
        ("Hello @Dr. Maya.", &["Dr. Maya"][..], "Hello ."),
        // Abbreviations & punctuation
        ("e.g. this is a test", &[][..], "e.g."),
        ("Use e.g. foo and bar", &[][..], "Use e.g."),
        (
            "Check v1.2.3 release notes",
            &[][..],
            "Check v1.2.3 release notes",
        ),
        ("Check v1.2.3. Then deploy.", &[][..], "Check v1.2.3."),
        ("?!", &[][..], "?!"),
        ("!?", &[][..], "!?"),
        ("What?! Really?", &[][..], "What?!"),
        ("Wait... really?", &[][..], "Wait..."),
        ("Wait… really?", &[][..], "Wait… really?"),
        ("One… two. Three.", &[][..], "One… two."),
        (".", &[][..], "."),
        ("?", &[][..], "?"),
        ("!", &[][..], "!"),
        ("..", &[][..], ".."),
        (
            ". leading dot then text",
            &[][..],
            ". leading dot then text",
        ),
        (".. leading dots then text", &[][..], ".."),
        ("a", &[][..], "a"),
        ("a.", &[][..], "a."),
        ("a. b", &[][..], "a."),
        ("a?b!c", &[][..], "a?b!c"),
        ("a? b! c", &[][..], "a?"),
        // Emoji & UTF-16 64-unit limit
        (a62_e.as_str(), &[][..], a62_e.as_str()),
        (a63_e.as_str(), &[][..], a63_ell.as_str()),
        (a61_sp_e.as_str(), &[][..], a61_ell.as_str()),
        (a62_sp_e.as_str(), &[][..], a62_ell.as_str()),
        (e32.as_str(), &[][..], e32.as_str()),
        (e33.as_str(), &[][..], e32_ell.as_str()),
        (e30_5.as_str(), &[][..], e30_ell.as_str()),
        // No blank in 64 chars
        (x64.as_str(), &[][..], x64.as_str()),
        (x65.as_str(), &[][..], x64_ell.as_str()),
        (x80.as_str(), &[][..], x64_ell.as_str()),
        (x64_y.as_str(), &[][..], x64_ell.as_str()),
        (x63_y.as_str(), &[][..], x63_ell.as_str()),
        // Tabs, empty first line, CRLF, Unicode spaces
        (
            "\t@Builder\t\thello\tworld\t",
            &["Builder"][..],
            "hello world",
        ),
        ("\nsecond line @Builder", &["Builder"][..], "With Builder"),
        ("\r\nsecond line @Builder", &["Builder"][..], "With Builder"),
        ("@Builder hello\r\nsecond line", &["Builder"][..], "hello"),
        ("   \t  \r\nsecond line", &["Builder"][..], "With Builder"),
        (
            "\u{a0}@Builder\u{a0}hello\u{2003}world",
            &["Builder"][..],
            "hello world",
        ),
        ("hello\u{2028}world. next", &[][..], "hello world."),
        (
            &format!("{}👩‍💻", "x".repeat(62)),
            &[][..],
            &format!("{}…", "x".repeat(62)),
        ),
        // Only names, empty, program aliases, casing, punctuation after mention
        ("@Builder", &["Builder"][..], "With Builder"),
        ("   @Builder   ", &["Builder"][..], "With Builder"),
        ("", &[][..], "With "),
        ("   ", &["Builder"][..], "With Builder"),
        (
            "@claude/design check the layout",
            &["claude/design"][..],
            "check the layout",
        ),
        (
            "@claude/design",
            &["claude/design"][..],
            "With claude/design",
        ),
        ("@builder check this", &["builder"][..], "check this"),
        ("@BUILDER check this", &["BUILDER"][..], "check this"),
        ("@Builder. check this", &["Builder"][..], ". check this"),
        ("@Builder, check this", &["Builder"][..], ", check this"),
    ] {
        assert_eq!(title_from(text, names), title, "{text:?}");
    }
}

#[test]
fn http_errors_at_create_and_send_use_api_ts_words_and_keep_text_and_focus() {
    // 1. Create refusals (400/401/403/404/409/422, 200 ok:false): api.ts words, new key on retry.
    for (raw, expected) in [
        (
            "@400 Bad Request\n{\"error\":\"Validation failed\",\"code\":\"VALIDATION_ERROR\"}",
            "Validation failed",
        ),
        (
            "@401 Unauthorized\n{\"error\":\"Missing or invalid API key\",\"code\":\"UNAUTHORIZED\"}",
            "Missing or invalid API key",
        ),
        (
            "@403 Forbidden\n{\"ok\":false,\"problems\":[{\"code\":\"no_person\",\"message\":\"Sign in first.\"}]}",
            "Sign in first.",
        ),
        (
            "@404 Not Found\n{\"error\":\"Not found\",\"code\":\"NOT_FOUND\"}",
            "Not found",
        ),
        ("@404 Not Found\n{}", "Not Found"),
        ("@409 Conflict\n{\"error\":\"Conflict\"}", "Conflict"),
        (
            "@422 Unprocessable Content\n{\"ok\":false,\"problems\":[{\"code\":\"x\"}]}",
            "It did not start.",
        ),
        (
            "@200 OK\n{\"ok\":false,\"problems\":[{\"code\":\"x\",\"message\":\"Not allowed.\"}]}",
            "Not allowed.",
        ),
    ] {
        let mut d = Desk::new_page("/conversations/new");
        d.live.answer("adjust_thread", raw);
        d.type_in("@Builder hi");
        d.send();
        assert!(
            d.live.shows(expected),
            "raw={raw:?} shown={:?}",
            d.live.shown()
        );
        assert_eq!(d.words(), "@Builder hi");
        assert_eq!(d.address(), "/conversations/new");
        assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
        // Refusal clears attempt so retry uses a fresh write key.
        d.send();
        let keys = d.live.keys();
        assert_ne!(keys[0], keys[1], "raw={raw:?}");
    }

    // 2. 500 with server JSON shows api.ts words AND keeps the write key so retry cannot duplicate.
    let mut d = Desk::new_page("/conversations/new");
    d.live.answer(
        "adjust_thread",
        "@500 Internal Server Error\n{\"error\":\"Internal server error\",\"code\":\"INTERNAL_ERROR\"}",
    );
    d.type_in("@Builder hi");
    d.send();
    assert!(
        d.live.shows("Internal server error"),
        "{:?}",
        d.live.shown()
    );
    assert_eq!(d.words(), "@Builder hi");
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.send();
    let keys = d.live.keys();
    assert_eq!(keys[0], keys[1], "500 reuses write key");
    assert!(d.live.rt.state.reader.is_thread("new"));

    // 3. Refused send (401/403/404/409/400): deletes the empty conversation, keeps text & focus.
    for (raw, expected) in [
        (
            "@401 Unauthorized\n{\"error\":\"Missing or invalid API key\",\"code\":\"UNAUTHORIZED\"}",
            "Missing or invalid API key",
        ),
        (
            "@403 Forbidden\n{\"ok\":false,\"problems\":[{\"code\":\"no_person\",\"message\":\"Sign in first.\"}]}",
            "Sign in first.",
        ),
        (
            "@404 Not Found\n{\"error\":\"Not found\",\"code\":\"NOT_FOUND\"}",
            "Not found",
        ),
        ("@409 Conflict\n{\"error\":\"Conflict\"}", "Conflict"),
        (
            "@400 Bad Request\n{\"error\":\"Invalid JSON\",\"code\":\"INVALID_JSON\"}",
            "Invalid JSON",
        ),
    ] {
        let mut d = Desk::new_page("/conversations/new");
        d.live.answer("adjust_thread", MADE);
        d.live.answer("send_message", raw);
        d.type_in("@Builder hi");
        d.send();
        assert!(
            d.live.shows(expected),
            "raw={raw:?} shown={:?}",
            d.live.shown()
        );
        assert_eq!(d.words(), "@Builder hi");
        assert_eq!(d.address(), "/conversations/new");
        assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
        let writes = d.writes();
        assert_eq!(writes[2], r#"adjust_thread {"deleted":true,"id":"new"}"#);
        assert_eq!(d.saved("new"), None);
    }
}

#[test]
fn dead_connection_at_create_reuses_key_and_dead_connection_at_send_keeps_draft() {
    // 1. Dead connection at create (server drops socket without reply).
    let (port, server) = crate::transport::serve(vec![
        None,
        None,
        None,
        Some((200, r#"{"ok":true,"data":{"thread":{"id":"new"}}}"#)),
        Some((
            200,
            r#"{"ok":true,"data":{"thread":{"id":"new","deletedAt":null},"message":{"id":"m","threadId":"new","senderId":"u","clientKey":"x","type":"plain","redactedAt":null,"deletedAt":null,"payload":{"text":"@Builder hi"}}}}"#,
        )),
    ]);
    let mut d = Desk::new_page("/conversations/new");
    d.live.rt.state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
    d.type_in("@Builder hi");
    d.send();
    assert!(d.live.shows(UNCONFIRMED), "{:?}", d.live.shown());
    assert_eq!(d.words(), "@Builder hi");
    assert_eq!(d.address(), "/conversations/new");
    // Retry hits the live reply under the exact same write key; send_message gets wrong clientKey -> opens thread with saved copy.
    d.send();
    let seen = server.join().unwrap();
    let key0 = crate::transport::header(&seen[0], "X-HyperIdle-Write");
    let key3 = crate::transport::header(&seen[3], "X-HyperIdle-Write");
    assert!(
        key0.is_some() && key0 == key3,
        "dead create reuses write key"
    );
    assert!(d.live.rt.state.reader.is_thread("new"));
    assert_eq!(d.saved("new").unwrap().text, "@Builder hi");

    // 2. Dead connection at send (create succeeds, send drops socket).
    let (port, server) = crate::transport::serve(vec![
        Some((200, r#"{"ok":true,"data":{"thread":{"id":"new"}}}"#)),
        None,
    ]);
    let mut d = Desk::new_page("/conversations/new");
    d.live.rt.state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
    d.type_in("@Builder hi");
    d.send();
    server.join().unwrap();
    assert!(d.live.rt.state.reader.is_thread("new"));
    assert_eq!(d.saved("new").unwrap().text, "@Builder hi");
}

#[test]
fn box_behaviour_picking_twice_double_return_format_reopen_and_team_change() {
    let mut d = Desk::new_page("/conversations/new");
    // Picker opens with everyone; first Return picks Builder (does not send).
    assert!(d.has("picker"));
    d.hit(Key::Enter);
    assert_eq!(d.words(), "@Builder ");
    assert!(!d.has("picker"));
    assert!(d.writes().is_empty());

    // Pick a second person via @ + Return.
    d.type_in("@Ma");
    assert!(d.has("picker"));
    d.hit(Key::Enter);
    assert_eq!(d.words(), "@Builder @Maya Chen ");
    assert!(!d.has("picker"));

    // Format button works and keeps focus on the box.
    d.live.click("format-bold");
    d.live.poll();
    assert_eq!(d.words(), "@Builder @Maya Chen ****");
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));

    // Clicking "+ New conversation" a second time while already on the page keeps typed text.
    d.live.click("new-conversation");
    d.live.poll();
    assert_eq!(d.words(), "@Builder @Maya Chen ****");

    // Changing ?team= while open keeps typed text and updates header/note.
    d.go("/conversations/new?team=design");
    assert_eq!(d.words(), "@Builder @Maya Chen ****");
    assert!(d.live.shows("in Design · not sent yet"));
    d.go("/conversations/new");
    assert_eq!(d.words(), "@Builder @Maya Chen ****");
    assert!(d.live.shows("not sent yet"));

    // Double Return while start is in flight sends only once.
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.live.focus("message-draft");
    d.hit(Key::Enter);
    assert!(
        d.live
            .rt
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("send-message") && el.disabled)
    );
    d.hit(Key::Enter);
    d.live.settle();
    assert_eq!(d.writes().len(), 2, "double Return sends once");
}

#[test]
fn session_change_and_reopened_new_page_ignore_stale_start() {
    // 1. Leaving while a start is in flight and opening a fresh /conversations/new ignores old refusal.
    let mut d = Desk::new_page("/conversations/new");
    d.live.refuse("adjust_thread", "Old refusal.");
    d.type_in("@Builder hi");
    d.hit(Key::Enter); // queued, not yet run
    d.go("/conversations/t");
    d.go("/conversations/new");
    d.live.settle();
    assert!(!d.live.shows("Old refusal."), "{:?}", d.live.shown());
    assert_eq!(d.words(), "");

    // 2. Switching to another person wipes composer and drops in-flight start.
    let mut d = Desk::new_page("/conversations/new");
    d.live.answer("adjust_thread", MADE);
    d.live.answer("send_message", SENT);
    d.type_in("@Builder hi");
    d.hit(Key::Enter);
    let mut other = d.live.rt.state.status.clone().unwrap();
    other.user = "other-person".into();
    let (tell, updates) = std::sync::mpsc::channel();
    tell.send((Ok(other), None, false, None)).unwrap();
    d.live.rt.state.updates = Some(updates);
    d.live.poll();
    d.live.settle();
    assert_eq!(d.words(), "");
    assert!(!d.live.rt.state.reader.is_thread("new"));
}

#[test]
fn first_start_back_forward_reoffers_and_normal_empty_thread_does_not() {
    // Normal empty conversation (no ?first=1) starts empty and unfocused.
    let mut d = Desk::open(Some(PEOPLE));
    d.live.answer("open_thread", STARTED);
    d.go("/conversations/start");
    d.until("loaded", |live| live.shows("Getting started"));
    assert_eq!(d.words(), "");
    assert_ne!(d.live.focused().as_deref(), Some("message-draft"));

    // First start (?first=1) offers "@claude " focused, saves nothing, and Back re-offers it.
    let mut d = Desk::open(Some(PEOPLE));
    d.live.answer("open_thread", STARTED);
    first_start(&mut d, "start");
    d.until("the box", |live| live.rt.find("message-draft").is_some());
    assert_eq!(d.words(), "@claude ");
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    assert_eq!(d.saved("start"), None);

    d.live.answer("open_thread", OLD);
    d.go("/conversations/t");
    d.until("old", |live| live.shows("Rollout"));
    assert_eq!(d.saved("start"), None);

    d.live.answer("open_thread", STARTED);
    d.live.rt.update(|s, tx| {
        s.back(tx);
    });
    d.until("back to first start", |live| {
        live.rt.find("message-draft").is_some()
    });
    assert_eq!(d.address(), "/conversations/start?first=1");
    assert_eq!(d.words(), "@claude ");
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    assert_eq!(d.saved("start"), None);
}

#[cfg(target_os = "macos")]
#[test]
fn record_works_on_new_conversation_without_saving_a_draft() {
    use std::os::unix::fs::PermissionsExt;
    let mut d = Desk::new_page("/conversations/new");
    let script = d.profile.join("speech.sh");
    fs::write(
        &script,
        "#!/bin/sh\necho '{\"kind\":\"partial\",\"text\":\"Hello\"}'\ncat >/dev/null\necho '{\"kind\":\"final\",\"text\":\"@Builder hello\"}'\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    d.live.rt.state.reader.wake = Some(std::sync::Arc::new(|| {}));
    d.live.rt.state.composer.set_test_helper(script);
    d.live.poll();
    assert!(d.has("dictate"));
    d.live.click("dictate");
    d.until("partial heard", |live| {
        live.rt.state.composer.text() == "Hello"
    });
    assert!(
        d.live
            .rt
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("send-message") && el.disabled)
    );
    d.live.click("dictate"); // Stop
    d.until("final heard", |live| !live.rt.state.composer.recording());
    assert_eq!(d.words(), "@Builder hello");
    assert_eq!(d.live.focused().as_deref(), Some("message-draft"));
    assert!(!d.profile.join("thread-drafts").exists());
}
