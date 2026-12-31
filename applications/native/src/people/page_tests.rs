//! A person's and an agent's page through the real screen, against a server a test changes.
use crate::{navigation::refresh_tests::Live, route::Route, work::tests::until};
use rune::a11y::Toggled;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Instant,
};

const MOMENT: &str = "2030-01-07T10:00:00Z";
const USERS: &str = r#"[{"id":"u","name":"Maya Lin","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"bo","name":"Sam Ode","kind":"human","status":"active","teams":[{"id":"t","name":"Product"}]},
{"id":"bot","name":"builder","kind":"ai","status":"active","ownerUserId":"u","teams":[{"id":"t","name":"Product"}]}]"#;
const AGENT: &str = r#"{"user":{"id":"bot","name":"builder","kind":"ai","what":"Writes the code","status":"active","ownerUserId":"u","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[{"id":"doc-af","slot":"agent_file"}]}"#;
const PERSON: &str = r#"{"user":{"id":"bo","name":"Sam Ode","kind":"human","status":"active","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]},"documentIds":[{"id":"doc-about","slot":"agent_file"}]}"#;
const TASKS: &str = r#"[
{"id":"a","title":"Ship the importer","ownerAgentId":"bot","startedBy":"bo","state":"in_progress","threadId":"th-a","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T09:00:00Z"},
{"id":"d","title":"Fix the footer","ownerAgentId":"bot","startedBy":"u","state":"done","completedAt":"2030-01-07T08:00:00Z","threadId":"th-d","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T08:00:00Z"}]"#;
const THREADS: &str = r#"[{"id":"th-1","computedTitle":"Which price?","need":"input","initiatorId":"bo","lastActiveAt":"2030-01-07T09:00:00Z","hostKind":"user","members":["u","bo"],"participantIds":["u","bo"]}]"#;
const DOCS: &str = r#"[{"id":"doc-af","title":"Identity","body":"Build things","updatedAt":"2030-01-06T10:00:00Z","updatedBy":"u"},{"id":"doc-about","title":"About","body":"Likes mornings","updatedAt":"2030-01-06T10:00:00Z","updatedBy":"bo"}]"#;
const PLUGINS: &str = r#"[{"id":"p1","name":"idle-skills","state":"installed","contributions":[{"kind":"agent","entityId":"bot"}]}]"#;
const WORKFLOWS: &str = r#"[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"bot"},"schedule":"0 9 * * *"}]},
{"id":"w2","name":"Sleeping","paused":true,"steps":[{"id":"s2","who":{"type":"agent","agentId":"bot"},"schedule":"0 9 * * *"}]}]"#;

fn app(user: &str) -> Live {
    let live = Live::new();
    live.answer("open_user", user);
    live.answer("search_users", USERS);
    live.answer("search_tasks", TASKS);
    live.answer("search_threads", "[]");
    live.answer("search_sessions", "[]");
    live.answer("search_plugins", PLUGINS);
    live.answer("search_documents", DOCS);
    live.answer("search_workflows", WORKFLOWS);
    live
}

fn go(live: &mut Live, address: &str) {
    let route = Route::parse(address);
    live.rt.update(move |s, tx| {
        s.moment = crate::reader::parse_iso_ms(MOMENT);
        s.go(route, tx);
    });
    live.poll();
}

fn says(live: &mut Live, words: &[&str]) {
    until(live, |live| words.iter().all(|w| live.shows(w)));
}

fn address(live: &Live) -> String {
    let history = &live.rt.state.navigation.places.history;
    history.current().to_string()
}

/// Presses `key` once it is there: a page's reads come one by one.
fn press(live: &mut Live, key: &str) {
    until(live, |live| has(live, key));
    live.click(key);
}

fn there(live: &mut Live, wanted: &str) {
    until(live, |live| address(live) == wanted);
}

fn has(live: &Live, key: &str) -> bool {
    live.rt.find(key).is_some()
}

fn back(live: &mut Live) {
    live.rt.update(|s, tx| {
        s.back(tx);
    });
    live.poll();
}

#[test]
fn an_agents_page_says_what_it_does_now_and_how_it_is_set_up() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "Agent",
            "Writes the code",
            "builder",
            "On now",
            "Ship the importer",
            "1 more, done today",
            "Agent · works for you",
            "Team Product",
            "Came with the plugin Idle skills",
            "Starts working when",
            "it starts “Daily”",
            "Who builder is and how it works · you edited it 1 day ago",
            "Instructions, skills and memory",
        ],
    );
    assert!(!live.shows("Fix the footer"), "done today starts folded");
    assert!(
        !live.shows("it starts “Sleeping”"),
        "paused rows are left out"
    );

    assert!(!has(&live, "person-write"), "it has its instructions");
    press(&mut live, "person-done");
    says(&mut live, &["Fix the footer"]);
    press(&mut live, "person-done");
    until(&mut live, |live| !live.shows("Fix the footer"));

    // A row opens its task, and Back returns.
    press(&mut live, "job-a");
    there(&mut live, "/work/a");
    back(&mut live);
    says(&mut live, &["On now"]);
    assert_eq!(address(&live), "/people/bot");

    for (key, to) in [
        ("crumb-owner", "/people/u"),
        ("about-0", "/knowledge/doc-af"),
    ] {
        press(&mut live, key);
        there(&mut live, to);
        back(&mut live);
        says(&mut live, &["On now"]);
    }
    for (key, start) in [("crumb-team", "/teams/"), ("person-plugin", "/plugins/p1")] {
        press(&mut live, key);
        until(&mut live, |live| address(live).starts_with(start));
        go(&mut live, "/people/bot");
        says(&mut live, &["On now"]);
    }
}

#[test]
fn an_agent_with_nothing_and_no_instructions_says_so_and_has_them_written() {
    let mut live = app(&AGENT.replace(r#"[{"id":"doc-af","slot":"agent_file"}]"#, "[]"));
    live.answer("search_tasks", "[]");
    live.answer("search_documents", "[]");
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "New. It has no instructions yet.",
            "builder has no instructions yet. They are a document: who it is and how it should work.",
            "Nothing yet. Hand it a task, or mention @builder in a thread.",
            "Write its instructions",
        ],
    );
    assert!(!has(&live, "person-done"));

    live.refuse("edit_user", "Not yours to write");
    press(&mut live, "person-write");
    says(&mut live, &["Not yours to write"]);
    live.answer("edit_user", r#"{"user":{"id":"bot"},"documentIds":[]}"#);
    press(&mut live, "person-write");
    says(&mut live, &["Its document was not made."]);
    live.answer(
        "edit_user",
        r#"{"user":{"id":"bot"},"documentIds":[{"id":"doc-new","slot":"agent_file"}]}"#,
    );
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/doc-new?edit");
    let asked = live.sent();
    assert!(
        asked
            .iter()
            .any(|r| r == r#"edit_user {"id":"bot","identity":""}"#),
        "{asked:?}"
    );
}

#[test]
fn open_conversation_takes_the_one_you_two_have_or_makes_it() {
    let mut live = app(PERSON);
    live.answer("search_threads", THREADS);
    go(&mut live, "/people/bo");
    says(&mut live, &["Open conversation", "You last talked 1h"]);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    assert!(!live.sent().iter().any(|r| r.starts_with("adjust_thread ")));

    let mut live = app(PERSON);
    live.refuse("adjust_thread", "No room left");
    go(&mut live, "/people/bo");
    says(&mut live, &["Open conversation"]);
    press(&mut live, "person-talk");
    says(&mut live, &["No room left"]);
    live.answer("adjust_thread", r#"{"thread":{"id":"th-new"}}"#);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-new");
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"adjust_thread {"members":["u","bo"]}"#)
    );
}

#[test]
fn a_persons_page_says_what_waits_for_them_and_what_they_started() {
    let mut live = app(PERSON);
    live.answer("search_threads", THREADS);
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &[
            "Person",
            "Sam Ode",
            "Waiting for Sam",
            "Which price?",
            "Started by Sam",
            "Ship the importer",
            "Team Product",
            "About",
            "About Sam",
        ],
    );
    assert!(!has(&live, "person-edit"), "not yours to edit");
    settled(&mut live);
    live.rt.update(|s, _| s.changed("conversations"));
    settled(&mut live);
    let mut reads = requests(&live, "search_threads");
    reads.sort();
    let member = r#"search_threads {"member":"bo"}"#;
    assert_eq!(
        reads,
        [member, member, "search_threads {}", "search_threads {}"]
    );
    press(&mut live, "job-th-1");
    there(&mut live, "/conversations/th-1");
    back(&mut live);
    says(&mut live, &["Waiting for Sam"]);
    press(&mut live, "about-0");
    there(&mut live, "/knowledge/doc-about");

    let mut live = app(PERSON);
    live.answer("search_tasks", "[]");
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &[
            "Nothing waits here.",
            "Nothing under way that they started.",
        ],
    );
}

#[test]
fn your_own_page_speaks_to_you_and_keeps_what_you_could_do() {
    let me = PERSON
        .replace(
            r#""id":"bo","name":"Sam Ode""#,
            r#""id":"u","name":"Maya Lin""#,
        )
        .replace(r#"[{"id":"doc-about","slot":"agent_file"}]"#, "[]");
    let mut live = app(&me);
    live.answer("search_tasks", "[]");
    go(&mut live, "/people/me");
    says(
        &mut live,
        &[
            "You",
            "Waiting for you",
            "Started by you",
            "Nothing under way that you started.",
            "Person · you",
            "Write what agents should know about you",
        ],
    );
    assert!(!has(&live, "person-talk"));
    assert!(live.sent().iter().any(|r| r == "open_user {}"));
}

#[test]
fn a_page_that_does_not_load_says_so_and_a_failed_reread_keeps_what_is_shown() {
    let mut live = app(PERSON);
    live.fail("open_user");
    go(&mut live, "/people/bo");
    says(
        &mut live,
        &["Person", "This page did not load.", "Try again"],
    );
    live.answer("open_user", PERSON);
    press(&mut live, "failed-retry");
    says(&mut live, &["Waiting for Sam"]);

    // A change the server tells of is read again.
    live.answer("search_threads", THREADS);
    live.rt.update(|s, _| s.changed("conversations"));
    says(&mut live, &["Which price?"]);

    live.fail("open_user");
    live.fail("search_threads");
    live.asked();
    live.rt.update(|s, _| {
        s.changed("users");
        s.changed("conversations");
    });
    until(&mut live, |live| {
        live.sent()
            .iter()
            .rev()
            .take(8)
            .any(|r| r.starts_with("search_threads "))
    });
    says(&mut live, &["Waiting for Sam", "Which price?"]);
    assert!(!live.shows("This page did not load."));
}

#[test]
fn a_read_the_server_never_answers_does_not_hold_the_page_back() {
    let mut live = app(PERSON);
    live.answer("search_tasks", "@500 Error\nnot an answer");
    go(&mut live, "/people/bo");
    settled(&mut live);
    says(
        &mut live,
        &["Sam Ode", "Nothing under way that they started."],
    );
}

#[test]
fn a_run_only_says_where_runs_are_seen() {
    let mut live = app(r#"{"user":{"id":"r","name":"Claude for Maya","kind":"ai","run":true}}"#);
    go(&mut live, "/people/r");
    says(&mut live, &["Runs appear on tasks and in conversations."]);
    assert!(!live.sent().iter().any(|r| r.starts_with("search_tasks ")));
}

const BOOT: &str = "12345678-1234-1234-1234-123456789abc";

/// This computer's runner behind the host's socket. What it says can be changed; a question it has
/// nothing for gets no answer.
struct Runner {
    profile: PathBuf,
    says: Arc<Mutex<HashMap<&'static str, String>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Runner {
    fn start(live: &mut Live, says: &[(&'static str, &str)]) -> Self {
        let profile =
            PathBuf::from("/tmp").join(format!("hi-{}", crate::draft::new_key().unwrap()));
        let profile = PathBuf::from(&profile.to_str().unwrap()[..24]);
        std::fs::create_dir(&profile).unwrap();
        let listener = UnixListener::bind(profile.join("host.sock")).unwrap();
        live.rt.update(|s, _| {
            s.profile = profile.clone();
            s.status.as_mut().unwrap().link.boot = BOOT.into();
        });
        let runner = Self {
            profile,
            says: Default::default(),
            asked: Default::default(),
        };
        for (kind, said) in says {
            runner.says(kind, said);
        }
        let (says, asked) = (runner.says.clone(), runner.asked.clone());
        thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(&socket).read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let Some(request) = line.strip_prefix(&format!("call{BOOT}")) else {
                    continue;
                };
                let request = crate::local::json(request).unwrap();
                let said = |field| request.get(field).and_then(serde_json::Value::as_str);
                let kind = said("type").unwrap();
                let mut words = vec![kind, said("agentId").unwrap()];
                words.extend(said("path").or(said("name")));
                asked.lock().unwrap().push(words.join(" "));
                if let Some(reply) = says.lock().unwrap().get(kind) {
                    let id = said("reqId").unwrap();
                    let reply = reply.replacen('{', &format!(r#"{{"reqId":"{id}","#), 1);
                    socket.write_all(reply.as_bytes()).unwrap();
                }
            }
        });
        runner
    }

    fn says(&self, kind: &'static str, said: &str) {
        self.says.lock().unwrap().insert(kind, said.into());
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn times(&self, kind: &str) -> usize {
        let start = format!("{kind} ");
        self.asked()
            .iter()
            .filter(|a| a.starts_with(&start))
            .count()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = std::os::unix::net::UnixStream::connect(self.profile.join("host.sock"));
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

const HERE: &str = r#"{"type":"state","held":true,"movedAway":false}"#;
const ELSEWHERE: &str = r#"{"type":"state","held":false,"movedAway":false}"#;
const MOVED: &str = r#"{"type":"state","held":false,"movedAway":true}"#;
const NONE: &str = r#"{"type":"folders","data":[]}"#;
const TWO: &str = r#"{"type":"folders","data":[{"name":"app","path":"/a","isGit":true,"isMissing":false},{"name":"gone","path":"/g","isGit":false,"isMissing":true}]}"#;
const DONE: &str = r#"{"type":"folders","data":{"ok":true}}"#;

/// Opens `address` with a runner that says this.
fn open(user: &str, address: &str, says: &[(&'static str, &str)]) -> (Live, Runner) {
    let mut live = app(user);
    let runner = Runner::start(&mut live, says);
    go(&mut live, address);
    (live, runner)
}

#[test]
fn an_agent_held_elsewhere_can_be_moved_here() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[("state", ELSEWHERE), ("folder_list", NONE)],
    );
    until(&mut live, |l| has(l, "person-move"));
    assert!(live.shows("Move here"));
    assert!(!live.shows("builder now lives on another computer."));

    // A move that does not leave it held says so and keeps the button.
    runner.says("take", ELSEWHERE);
    press(&mut live, "person-move");
    says(&mut live, &["Could not move builder here. Try again."]);
    assert!(has(&live, "person-move"));

    runner.says("take", HERE);
    press(&mut live, "person-move");
    until(&mut live, |l| !has(l, "person-move"));
    assert!(!live.shows("Could not move builder here. Try again."));
    assert_eq!(runner.times("take"), 2);
}

#[test]
fn where_it_runs_is_asked_again_when_the_window_is_come_back_to() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[("state", HERE), ("folder_list", NONE)],
    );
    says(&mut live, &["No folders linked yet."]);
    until(&mut live, |_| runner.times("state") == 1);
    assert!(!has(&live, "person-move"));

    runner.says("state", MOVED);
    live.rt.window_focus(false);
    live.rt.window_focus(true);
    live.poll();
    says(
        &mut live,
        &["Move here", "builder now lives on another computer."],
    );
    assert_eq!(runner.times("state"), 2);
    assert_eq!(runner.times("folder_list"), 1);

    runner.says("state", HERE);
    live.rt.update(|s, _| s.visibility(true));
    until(&mut live, |l| !has(l, "person-move"));
    runner.says("state", MOVED);
    live.rt.update(|s, _| s.visibility(true));
    says(&mut live, &["Move here"]);

    // A runner that stops answering takes the button away.
    runner.says.lock().unwrap().remove("state");
    live.rt.window_focus(false);
    live.rt.window_focus(true);
    live.poll();
    until(&mut live, |l| !has(l, "person-move"));
}

#[test]
fn another_persons_agent_shows_its_folders_and_nothing_to_press() {
    let theirs = AGENT.replace(r#""ownerUserId":"u""#, r#""ownerUserId":"bo""#);
    let (mut live, _runner) = open(
        &theirs,
        "/people/bot",
        &[("state", ELSEWHERE), ("folder_list", TWO)],
    );
    says(&mut live, &["app", "gone"]);
    assert!(!has(&live, "person-move"));
    assert!(!live.shows("Remove"));
    assert!(!live.shows("Add a folder"));
    // As the old page, nothing says a folder is missing or a repository.
    assert!(
        !live
            .shown()
            .iter()
            .any(|w| w.contains("git") || w.contains("issing"))
    );
}

#[test]
fn a_folder_is_linked_from_the_macs_question_and_unlinked() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[("state", HERE), ("folder_list", NONE)],
    );
    says(&mut live, &["No folders linked yet.", "Add a folder"]);
    press(&mut live, "folder-add");
    let (kind, options) = live.rt.file_dialog().expect("the folder question");
    assert_eq!(kind, rune::FileDialogKind::Folder);
    assert_eq!(options.title, "Add a folder to this agent's space");
    assert_eq!(options.confirm_label.as_deref(), Some("Add Folder"));
    live.rt.resolve_file_dialog(None).unwrap();
    assert_eq!(runner.times("folder_add"), 0);

    runner.says(
        "folder_add",
        r#"{"type":"folders","data":{"ok":false,"code":"CONFLICT"}}"#,
    );
    press(&mut live, "folder-add");
    live.rt
        .resolve_file_dialog(Some("/work/Ä 漢字 🪴".into()))
        .unwrap();
    says(&mut live, &["CONFLICT"]);
    assert!(
        runner
            .asked()
            .contains(&"folder_add bot /work/Ä 漢字 🪴".to_owned())
    );

    runner.says("folder_add", DONE);
    runner.says("folder_list", TWO);
    press(&mut live, "folder-add");
    live.rt
        .resolve_file_dialog(Some("/work/app".into()))
        .unwrap();
    says(&mut live, &["app", "gone"]);
    assert!(!live.shows("CONFLICT"));
    assert!(!live.shows("No folders linked yet."));

    runner.says("folder_remove", DONE);
    runner.says("folder_list", NONE);
    press(&mut live, "folder-remove-gone");
    says(&mut live, &["No folders linked yet."]);
    assert!(
        runner
            .asked()
            .contains(&"folder_remove bot gone".to_owned())
    );
}

#[test]
fn a_folder_question_that_fails_says_why() {
    let (mut live, runner) = open(AGENT, "/people/bot", &[("folder_list", NONE)]);
    press(&mut live, "folder-add");
    // Rune refuses a question it cannot show: the same answer as a Mac without the window.
    assert!(live.rt.refuse_offscreen_dialogs());
    let error = "offscreen input cannot open native file dialogs";
    says(&mut live, &["Folders", error]);
    press(&mut live, "folder-add");
    live.rt.resolve_file_dialog(None).unwrap();
    live.poll();
    assert!(live.shows(error));
    assert_eq!(runner.times("folder_add"), 0);

    runner.says("folder_add", DONE);
    runner.says("folder_list", TWO);
    press(&mut live, "folder-add");
    live.rt
        .resolve_file_dialog(Some("/work/app".into()))
        .unwrap();
    says(&mut live, &["app", "gone"]);
    assert!(!live.shows(error));
}

#[test]
fn a_link_nothing_answers_says_so() {
    let (mut live, _runner) = open(AGENT, "/people/bot", &[("folder_list", NONE)]);
    press(&mut live, "folder-add");
    live.rt
        .resolve_file_dialog(Some("/work/app".into()))
        .unwrap();
    says(&mut live, &["Could not link folder."]);
}

#[test]
fn a_folder_picked_after_leaving_is_still_linked_and_shows_nowhere_else() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[("folder_list", NONE), ("folder_add", DONE)],
    );
    press(&mut live, "folder-add");
    live.answer("open_user", PERSON);
    go(&mut live, "/people/bo");
    live.rt
        .resolve_file_dialog(Some("/work/app".into()))
        .unwrap();
    until(&mut live, |_| runner.times("folder_add") == 1);
    says(&mut live, &["Sam Ode"]);
    assert!(!live.shows("Folders"));
}

#[test]
fn a_runs_page_says_where_runs_are_seen_and_links_its_folders() {
    let run =
        r#"{"user":{"id":"r","name":"Claude for Maya","kind":"ai","run":true,"ownerUserId":"u"}}"#;
    let (mut live, runner) = open(
        run,
        "/people/r",
        &[("folder_list", TWO), ("folder_remove", DONE)],
    );
    says(
        &mut live,
        &[
            "Runs appear on tasks and in conversations.",
            "Folders",
            "app",
            "Add a folder",
        ],
    );
    assert!(!live.sent().iter().any(|r| r.starts_with("search_tasks ")));
    assert_eq!(runner.times("state"), 0);
    runner.says("folder_list", NONE);
    press(&mut live, "folder-remove-app");
    says(&mut live, &["No folders linked yet."]);
}

#[test]
fn someone_elses_run_has_nothing_to_press() {
    let run =
        r#"{"user":{"id":"r","name":"Claude for Sam","kind":"ai","run":true,"ownerUserId":"bo"}}"#;
    let (mut live, _runner) = open(run, "/people/r", &[("folder_list", TWO)]);
    says(&mut live, &["app", "gone"]);
    assert!(!live.shows("Add a folder"));
    assert!(!live.shows("Remove"));
}

fn settled(live: &mut Live) {
    until(live, |l| {
        let open = l.rt.state.navigation.person.open.as_ref().unwrap();
        let Some(r) = &open.reads else {
            return false;
        };
        [
            &open.view, &r.tasks, &r.users, &r.mine, &r.files, &r.plugins,
        ]
        .into_iter()
        .chain(
            [&r.theirs, &r.sessions, &r.documents, &r.workflows]
                .into_iter()
                .flatten(),
        )
        .all(|load| !load.pending())
    });
}

/// 1,000 tasks and 200 conversations: worked out once, not for every frame.
#[test]
fn a_large_page_is_worked_out_only_when_something_changes() {
    let tasks: Vec<String> = (0..1000)
        .map(|i| format!(r#"{{"id":"t{i}","title":"Task number {i}","ownerAgentId":"bot","state":"in_progress","threadId":"th{i}","createdAt":"2030-01-06T10:00:00Z","updatedAt":"2030-01-07T09:00:00Z"}}"#))
        .collect();
    let threads: Vec<String> = (0..200)
        .map(|i| format!(r#"{{"id":"th{i}","computedTitle":"Thread {i}","need":"input","initiatorId":"bot","lastActiveAt":"2030-01-07T09:00:00Z","members":["u","bot"],"participantIds":["u","bot"]}}"#))
        .collect();
    let mut live = app(AGENT);
    live.answer("search_tasks", &format!("[{}]", tasks.join(",")));
    live.answer("search_threads", &format!("[{}]", threads.join(",")));
    let people = (0..300)
        .map(|i| format!(r#"{{"id":"u{i}","name":"User {i}"}}"#))
        .collect::<Vec<_>>();
    live.answer("search_users", &format!("[{}]", people.join(",")));
    let start = Instant::now();
    go(&mut live, "/people/bot");
    says(&mut live, &["1000", "Came with the plugin Idle skills"]);
    settled(&mut live);
    let opened = start.elapsed();

    let model = |live: &Live| {
        let open = live.rt.state.navigation.person.open.as_ref().unwrap();
        open.model.as_ref().unwrap().1.clone()
    };
    let before = model(&live);
    let start = Instant::now();
    for _ in 0..100 {
        live.poll();
    }
    let frame = start.elapsed() / 100;
    assert!(std::rc::Rc::ptr_eq(&before, &model(&live)));
    let start = Instant::now();
    live.rt.update(|s, _| {
        s.moment = s.moment.map(|at| at + super::TICK);
    });
    live.poll();
    let minute = start.elapsed();
    assert!(!std::rc::Rc::ptr_eq(&before, &model(&live)));
    println!(
        "1000 tasks, 200 threads, 300 users: open {opened:?}, frame {frame:?}, new tick {minute:?}"
    );
}

#[test]
fn choosing_dark_in_the_app_recolours_the_page() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(&mut live, &["Came with the plugin Idle skills"]);
    settled(&mut live);
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    live.rt.update(|s, _| s.look = crate::design::Look::Dark);
    live.poll();
}

#[test]
fn the_first_user_answer_shows_the_page_before_any_list_answers() {
    let mut live = app(AGENT);
    live.answer("search_documents", "[]");
    live.rt.update(|s, tx| {
        s.go(Route::person("bot"), tx);
    });
    // Looked at as the answer arrives, whatever else is still on its way.
    crate::work::tests::until_held(&mut live, |l| {
        if l.rt
            .state
            .navigation
            .person
            .open
            .as_ref()
            .unwrap()
            .user()
            .is_none()
        {
            return false;
        }
        assert!(l.shows("Writes the code"));
        assert!(!has(l, "person-write"));
        true
    });
    says(&mut live, &["Write its instructions", "Ship the importer"]);
}

/// What a person's page and an agent's page ask the server for.
#[test]
fn each_kind_of_page_reads_only_what_it_shows() {
    for (user, address, wanted) in [
        (
            PERSON,
            "/people/bo",
            &[
                "open_user",
                "search_documents",
                "search_plugins",
                "search_tasks",
                "search_threads",
                "search_threads",
                "search_users",
            ][..],
        ),
        (
            AGENT,
            "/people/bot",
            &[
                "open_user",
                "search_documents",
                "search_documents",
                "search_plugins",
                "search_sessions",
                "search_tasks",
                "search_threads",
                "search_users",
                "search_workflows",
            ][..],
        ),
    ] {
        let mut live = app(user);
        go(&mut live, address);
        settled(&mut live);
        let mut asked = live.asked();
        asked.sort();
        assert_eq!(asked, wanted, "{address}");
    }
}

#[test]
fn the_workflows_add_only_this_agents_prompt_documents() {
    let mut live = app(AGENT);
    live.answer(
        "search_workflows",
        &WORKFLOWS
            .replace(r#""s1""#, r#""s1","documentId":"prompt""#)
            .replace(
                r#""s2","who":{"type":"agent","agentId":"bot""#,
                r#""s2","documentId":"foreign","who":{"type":"agent","agentId":"someone""#,
            ),
    );
    go(&mut live, "/people/bot");
    says(&mut live, &["it starts “Daily”"]);
    until(&mut live, |l| {
        l.sent()
            .iter()
            .any(|r| r == r#"search_documents {"ids":["doc-af","prompt"]}"#)
    });
}

#[test]
fn live_work_and_the_clock_change_the_lists_without_leaving_the_page() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &["Ship the importer", "1 more, done today", "Idle"],
    );
    live.answer(
        "search_sessions",
        r#"[{"agentId":"bot","taskId":"a","startedAt":"2030-01-07T09:59:00Z"}]"#,
    );
    live.rt.update(|s, _| s.changed("sessions:running"));
    says(
        &mut live,
        &["Working", "Working on “Ship the importer”, 1 min in."],
    );
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + 60_000));
    says(&mut live, &["Working on “Ship the importer”, 2 min in."]);
    live.answer("search_sessions", "[]");
    live.answer("search_tasks", &TASKS.replacen("bot", "someone", 1));
    live.rt.update(|s, _| {
        s.changed("sessions:running");
        s.changed("tasks");
    });
    says(
        &mut live,
        &[
            "Idle",
            "Nothing yet. Hand it a task, or mention @builder in a thread.",
        ],
    );
    press(&mut live, "person-done");
    says(&mut live, &["Fix the footer"]);
    live.rt
        .update(|s, _| s.moment = s.moment.map(|at| at + 86_400_000));
    until(&mut live, |l| !has(l, "person-done"));
    assert!(!live.shows("Fix the footer"));
}

#[test]
fn a_new_person_resets_the_page_a_rename_keeps_it() {
    let mut live = app(AGENT);
    live.refuse("adjust_thread", "Busy");
    go(&mut live, "/people/bot");
    press(&mut live, "person-done");
    press(&mut live, "person-talk");
    says(&mut live, &["Busy", "Fix the footer"]);
    live.answer("open_user", &AGENT.replace("builder", "Writer"));
    live.rt.update(|s, _| s.changed("users"));
    says(&mut live, &["Writer", "Busy", "Fix the footer"]);
    go(&mut live, "/people/bot");
    assert!(live.shows("Fix the footer"));
    live.answer("open_user", PERSON);
    live.before_answers(|live| {
        go(live, "/people/bo");
        assert!(!live.shows("Writer") && !has(live, "person-talk"));
    });
    says(&mut live, &["Sam Ode"]);
    assert!(!live.shows("Busy"));
    live.answer("open_user", AGENT);
    live.before_answers(|live| {
        back(live);
        assert!(!live.shows("Sam Ode") && !has(live, "person-talk"));
    });
    says(&mut live, &["1 more, done today"]);
    assert!(!live.shows("Fix the footer"));
    assert!(!live.shows("Busy"));
    live.answer("open_user", PERSON);
    live.rt.update(|s, tx| {
        s.forward(tx);
    });
    says(&mut live, &["Sam Ode"]);
}

#[test]
fn an_empty_document_opens_for_writing_without_making_another() {
    let mut live = app(AGENT);
    live.answer("search_documents", &DOCS.replace("Build things", "  "));
    go(&mut live, "/people/bot");
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/doc-af?edit");
    assert!(!live.sent().iter().any(|r| r.starts_with("edit_user ")));
    let mut live = app(&PERSON
        .replace(r#""id":"bo""#, r#""id":"u""#)
        .replace(r#"[{"id":"doc-about","slot":"agent_file"}]"#, "[]"));
    live.answer(
        "edit_user",
        r#"{"documentIds":[{"id":"new","slot":"agent_file"}]}"#,
    );
    go(&mut live, "/people/me");
    press(&mut live, "person-write");
    there(&mut live, "/knowledge/new?edit");
    assert!(
        live.sent()
            .iter()
            .any(|r| r == r#"edit_user {"id":"u","identity":""}"#)
    );
}

#[test]
fn your_page_opened_by_your_name_and_as_you_are_two_pages() {
    let mine = PERSON.replace(r#""id":"bo""#, r#""id":"u""#);
    let mut live = app(&mine);
    go(&mut live, "/people/u");
    says(&mut live, &["Sam Ode"]);
    // The old page starts over for the other address, and so reads again.
    live.answer("open_user", &mine.replace("Sam Ode", "Sam Oder"));
    live.before_answers(|live| {
        go(live, "/people/me");
        assert!(!live.shows("Sam Ode"));
    });
    says(&mut live, &["Sam Oder"]);
    live.before_answers(|live| {
        back(live);
        assert!(!live.shows("Sam Oder"));
    });
    says(&mut live, &["Sam Oder"]);
}

#[test]
fn a_document_refused_without_words_says_it_did_not_work() {
    let mut live = app(&PERSON
        .replace(r#""id":"bo""#, r#""id":"u""#)
        .replace(r#"[{"id":"doc-about","slot":"agent_file"}]"#, "[]"));
    live.answer("edit_user", r#"={"ok":false,"problems":[]}"#);
    go(&mut live, "/people/me");
    press(&mut live, "person-write");
    says(&mut live, &["That did not work."]);
}

#[test]
fn the_edit_dialog_leads_to_the_instructions_and_back_leads_to_the_page() {
    let written = DOCS.to_owned();
    let empty = DOCS.replace("Build things", " ");
    for (docs, to) in [
        (&written, "/knowledge/doc-af"),
        (&empty, "/knowledge/doc-af?edit"),
    ] {
        let mut live = app(AGENT);
        live.answer("search_documents", docs);
        go(&mut live, "/people/bot");
        says(&mut live, &["Instructions, skills and memory"]);
        settled(&mut live);
        press(&mut live, "person-edit");
        press(&mut live, "dlg-file");
        there(&mut live, to);
        assert!(live.rt.state.navigation.dialog.is_none());
        back(&mut live);
        there(&mut live, "/people/bot");
        assert!(live.rt.state.navigation.dialog.is_none());
    }

    // Someone else's agent has no Edit.
    let mut live = app(&AGENT.replace(r#""ownerUserId":"u""#, r#""ownerUserId":"bo""#));
    go(&mut live, "/people/bot");
    says(&mut live, &["Open conversation"]);
    assert!(!has(&live, "person-edit"));
}

#[test]
fn the_page_says_where_you_are_and_tabs_through_the_work_before_the_box() {
    use rune::{Key, KeyEvent, Mods, a11y::Role};
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    says(
        &mut live,
        &[
            "Ship the importer",
            "Came with the plugin Idle skills",
            "You\u{a0}›",
        ],
    );
    let tree = live.rt.accessibility_tree();
    for (role, name) in [
        (Role::Navigation, "Where you are"),
        (Role::Complementary, "How builder is set up"),
        (Role::Heading, "builder"),
        (Role::Button, "Open conversation"),
    ] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == role && n.label().or_else(|| n.value()) == Some(name)),
            "{role:?} {name}"
        );
    }
    assert!(
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ListItem)
            .count()
            >= 4
    );
    let hit = |live: &mut Live, key| {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        live.rt.key(event.clone());
        live.rt.key_up(event);
        live.poll();
    };
    let mut keys = Vec::new();
    for _ in 0..50 {
        hit(&mut live, Key::Tab);
        if let Some(key) = live.focused() {
            keys.push(key.clone());
            if key == "person-done" {
                break;
            }
        }
    }
    assert!(
        keys.ends_with(&[
            "crumb-team".into(),
            "crumb-owner".into(),
            "job-a".into(),
            "person-done".into()
        ]),
        "{keys:?}"
    );
    hit(&mut live, Key::Text(" ".into()));
    says(&mut live, &["Fix the footer"]);
    hit(&mut live, Key::Tab);
    assert_eq!(live.focused().as_deref(), Some("job-d"));
    hit(&mut live, Key::Enter);
    there(&mut live, "/work/d");
}

#[test]
fn a_second_press_also_sends_and_a_lost_answer_leaves_the_page_alone() {
    for (user, action, key) in [
        (PERSON.to_owned(), "adjust_thread", "person-talk"),
        (
            AGENT.replace(r#"[{"id":"doc-af","slot":"agent_file"}]"#, "[]"),
            "edit_user",
            "person-write",
        ),
    ] {
        let mut live = app(&user);
        live.answer(action, "@500 Error\nnot an answer");
        let here = if action == "edit_user" {
            "/people/bot"
        } else {
            "/people/bo"
        };
        go(&mut live, here);
        press(&mut live, key);
        live.click(key);
        live.settle();
        assert_eq!(
            live.sent().iter().filter(|r| r.starts_with(action)).count(),
            2
        );
        assert_eq!(address(&live), here);
        assert!(!has(&live, "person-problem"));
    }
}

#[test]
fn a_new_conversation_is_the_one_on_return_even_with_other_hosts() {
    let mut live = app(PERSON);
    live.answer("adjust_thread", r#"{"thread":{"id":"th-1"}}"#);
    go(&mut live, "/people/bo");
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    let entry = THREADS.trim_matches(['[', ']']);
    let other = entry.replace("th-1", "ignored");
    live.answer(
        "search_threads",
        &format!(
            "[{},{},{}]",
            other
                .replace("\"user\"", "\"team\"")
                .replace("ignored", "team-thread"),
            entry.replace("\"user\"", "\"agent\""),
            other
        ),
    );
    back(&mut live);
    says(&mut live, &["You last talked 1h"]);
    press(&mut live, "person-talk");
    there(&mut live, "/conversations/th-1");
    assert_eq!(
        live.sent()
            .iter()
            .filter(|r| r.starts_with("adjust_thread "))
            .count(),
        1
    );
}

#[test]
fn your_page_survives_find_but_not_a_workspace_change() {
    let me = PERSON.replace(r#""id":"bo""#, r#""id":"u""#);
    let mut live = app(&me);
    go(&mut live, "/people/me");
    says(&mut live, &["About you"]);
    live.asked();
    live.rt.update(|s, tx| {
        s.show_find(tx);
        s.close_find(tx);
    });
    go(&mut live, "/people/me");
    assert!(live.shows("About you"));
    assert!(!live.asked().contains(&"open_user".to_owned()));
    live.rt
        .update(|s, _| s.status.as_mut().unwrap().link.workspace = "elsewhere".into());
    live.poll();
    assert!(!live.shows("About you"));
}

#[test]
fn a_late_success_still_opens_the_conversation_but_a_refusal_belongs_to_its_page() {
    for accepted in [true, false] {
        let mut live = app(PERSON);
        if accepted {
            live.answer("adjust_thread", r#"{"thread":{"id":"made"}}"#);
        } else {
            live.refuse("adjust_thread", "No room left");
        }
        go(&mut live, "/people/bo");
        press(&mut live, "person-talk");
        live.answer("open_user", AGENT);
        go(&mut live, "/people/bot");
        live.settle();
        if accepted {
            assert_eq!(address(&live), "/conversations/made");
        } else {
            says(&mut live, &["Writes the code"]);
            assert!(!live.shows("No room left"));
        }
    }
}

#[test]
fn only_the_reads_listening_to_a_change_run_again() {
    let mut live = app(AGENT);
    go(&mut live, "/people/bot");
    settled(&mut live);
    for (topic, expected) in [
        ("users", &["open_user", "search_users"][..]),
        ("user:u", &["open_user"]),
        ("tasks", &["search_tasks", "search_users"]),
        ("conversations", &["search_threads"]),
        ("documents", &["search_documents", "search_documents"]),
        ("sessions:running", &["search_sessions"]),
        ("user:bo", &[]),
    ] {
        live.asked();
        live.rt.update(|s, _| s.changed(topic));
        settled(&mut live);
        let mut asked = live.asked();
        asked.sort();
        assert_eq!(asked, expected, "{topic}");
    }
}

#[test]
fn the_same_address_keeps_scroll_and_another_person_starts_at_the_top() {
    let mut live = app(AGENT);
    let tasks = (0..30)
        .map(|n| {
            format!(r#"{{"id":"task{n}","title":"Item {n}","state":"open","ownerAgentId":"bot"}}"#)
        })
        .collect::<Vec<_>>();
    live.answer("search_tasks", &format!("[{}]", tasks.join(",")));
    go(&mut live, "/people/bot");
    settled(&mut live);
    let y = |l: &Live| l.rt.find("crumb-team").unwrap().1;
    let top = y(&live);
    live.rt
        .update(|_, tx| tx.scroll_to_instant(crate::design::page::SCROLL, 0., 40.));
    until(&mut live, |l| y(l) < top);
    go(&mut live, "/people/bot");
    assert!(y(&live) < top);
    live.answer("open_user", &AGENT.replace("bot", "bot2"));
    live.answer(
        "search_tasks",
        &format!("[{}]", tasks.join(",").replace("bot", "bot2")),
    );
    go(&mut live, "/people/bot2");
    settled(&mut live);
    assert_eq!(y(&live), top);
}

#[test]
fn each_focus_and_remove_reaches_the_runner_even_before_a_reply() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[
            ("state", ELSEWHERE),
            ("folder_list", TWO),
            ("folder_remove", DONE),
        ],
    );
    says(&mut live, &["Move here", "gone"]);
    runner.says("state", HERE);
    runner.says("folder_list", NONE);
    live.rt.update(|s, _| {
        for _ in 0..10 {
            s.look_at_runner();
            s.remove_folder("gone".into());
        }
    });
    until(&mut live, |l| {
        runner.times("state") >= 11
            && runner.times("folder_list") >= 11
            && !has(l, "person-move")
            && l.shows("No folders linked yet.")
    });
    assert_eq!(runner.times("folder_remove"), 10);
    assert_eq!(runner.times("state"), 11);
}

#[test]
fn a_run_follows_ownership_changes_and_back_opens_its_own_folders() {
    let run =
        r#"{"user":{"id":"r","name":"Claude for Maya","kind":"ai","run":true,"ownerUserId":"u"}}"#;
    let (mut live, runner) = open(run, "/people/r", &[("folder_list", TWO)]);
    says(&mut live, &["app", "Remove"]);
    live.answer("open_user", &run.replace(r#""u""#, r#""bo""#));
    live.rt.update(|s, _| s.changed("users"));
    until(&mut live, |l| l.shows("app") && !l.shows("Remove"));
    live.answer("open_user", AGENT);
    runner.says("folder_list", NONE);
    go(&mut live, "/people/bot");
    says(&mut live, &["Writes the code", "No folders linked yet."]);
    live.answer("open_user", run);
    runner.says("folder_list", TWO);
    back(&mut live);
    says(
        &mut live,
        &[
            "Runs appear on tasks and in conversations.",
            "gone",
            "Remove",
        ],
    );
}

#[test]
fn the_folder_question_does_not_follow_a_change_of_account_or_workspace() {
    for account in [false, true] {
        let (mut live, runner) = open(AGENT, "/people/bot", &[("folder_list", TWO)]);
        press(&mut live, "folder-add");
        live.rt.update(move |s, _| {
            let session = s.status.as_mut().unwrap();
            if account {
                session.user = "bo".into();
            } else {
                session.link.workspace = "elsewhere".into();
            }
        });
        live.rt
            .resolve_file_dialog(Some("/work/app".into()))
            .unwrap();
        live.poll();
        assert_eq!(runner.times("folder_add"), 0);
    }
}

#[test]
fn team_agent_has_a_remove_for_each_name_even_on_a_long_list() {
    let agent = AGENT.replace(r#""ownerUserId":"u""#, r#""ownerUserId":null"#);
    let mut names = vec!["App".to_owned(), "app".to_owned(), "長".repeat(70)];
    names.extend((3..50).map(|i| format!("folder-{i}")));
    let rows = names
        .iter()
        .map(|n| format!(r#"{{"name":"{n}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let folders = format!(r#"{{"type":"folders","data":[{rows}]}}"#);
    let (mut live, _runner) = open(
        &agent,
        "/people/bot",
        &[("state", ELSEWHERE), ("folder_list", &folders)],
    );
    says(&mut live, &["Move here", "Add a folder", "folder-49"]);
    for name in names {
        assert!(has(&live, &format!("folder-remove-{name}")));
    }
}

#[test]
fn returning_to_the_agent_does_not_reuse_a_previous_visits_folders() {
    let (mut live, runner) = open(
        AGENT,
        "/people/bot",
        &[("state", HERE), ("folder_list", TWO)],
    );
    says(&mut live, &["gone"]);
    press(&mut live, "folder-add");
    live.answer(
        "open_user",
        &AGENT.replace("bot", "bot2").replace("builder", "Other"),
    );
    runner.says("folder_list", NONE);
    go(&mut live, "/people/bot2");
    says(&mut live, &["Other", "No folders linked yet."]);
    runner.says(
        "folder_add",
        r#"{"type":"folders","data":{"ok":false,"code":"AGENT_NOT_FOUND"}}"#,
    );
    live.rt
        .resolve_file_dialog(Some("/work/app".into()))
        .unwrap();
    until(&mut live, |_| {
        runner
            .asked()
            .contains(&"folder_add bot /work/app".to_owned())
    });
    live.answer("open_user", AGENT);
    back(&mut live);
    says(&mut live, &["builder", "No folders linked yet."]);
    until(&mut live, |_| runner.times("folder_list") == 3);
    assert!(!live.shows("AGENT_NOT_FOUND"));
    live.rt
        .update(|s, tx| crate::power(s, rune::PowerEvent::WillSleep, tx));
    live.rt
        .update(|s, tx| crate::power(s, rune::PowerEvent::DidWake { user: true }, tx));
    runner.says("state", MOVED);
    live.rt.update(|s, _| s.visibility(true));
    says(&mut live, &["builder now lives on another computer."]);
    press(&mut live, "folder-add");
    drop(live);
    assert_eq!(runner.times("folder_add"), 1);
}

const FOLLOWS: &str = r#""follows":[
{"id":"f-doc","event":"document.changed","objectId":"d1","paused":false},
{"id":"f-thread","event":"thread.message","objectId":"th","paused":false},
{"id":"f-made","event":"task.created","objectId":null,"paused":true},
{"id":"f-mention","event":"mention.of_me","objectId":null,"paused":false}]"#;

/// Your own page, with what you are told about.
fn mine(follows: &str) -> String {
    let user = r#""user":{"id":"u","name":"Maya Lin","kind":"human","status":"active","createdAt":"2029-12-01T10:00:00Z","teams":[{"id":"t","name":"Product"}]}"#;
    format!(r#"{{{user},"documentIds":[],{follows}}}"#)
}

fn checked(live: &mut Live, key: &str) -> Option<Toggled> {
    let tree = live.rt.accessibility_tree();
    let found = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).1.toggled()
}

fn top(live: &Live, words: &str) -> f32 {
    let mut found = live.rt.elements().into_iter();
    let found = found.find(|e| !e.exiting && e.text.as_deref() == Some(words));
    found.unwrap_or_else(|| panic!("no {words}")).rect[1]
}

fn requests(live: &Live, action: &str) -> Vec<String> {
    let start = format!("{action} ");
    let sent = live.sent().into_iter();
    sent.filter(|r| r.starts_with(&start)).collect()
}

#[test]
fn your_box_holds_its_parts_in_the_old_order() {
    let mut live = app(&mine(FOLLOWS));
    go(&mut live, "/people/me");
    let version = format!("Version {}", crate::version());
    says(
        &mut live,
        &[
            "Notifications",
            "tell me when",
            "Someone mentions me",
            "A task is created",
            "Change what you are told about",
            "You follow 1 document and 1 conversation. You follow a task or a document from its own page.",
            "About",
            "This app",
            "Lives on this computer",
            "only the people on it see this work",
            &version,
            "Report a problem",
            "Opens GitHub with your version and OS",
            "Looks",
            "Like this computer",
        ],
    );
    let order = ["Notifications", "About", "This app", "Looks"];
    let tops: Vec<f32> = order.iter().map(|w| top(&live, w)).collect();
    assert!(tops.is_sorted(), "{order:?} {tops:?}");
    // The four every person has come first.
    assert!(top(&live, "Someone mentions me") < top(&live, "A task is created"));

    let mut live = app(&mine(r#""follows":[]"#));
    go(&mut live, "/people/me");
    says(
        &mut live,
        &[
            "You follow a task or a document from its own page.",
            "Change what you are told about",
        ],
    );
}

#[test]
fn a_switch_sends_the_change_and_shows_what_the_server_then_says() {
    let mut live = app(&mine(FOLLOWS));
    go(&mut live, "/people/me");
    says(&mut live, &["Someone mentions me"]);
    assert_eq!(checked(&mut live, "told-f-mention"), Some(Toggled::True));
    assert_eq!(checked(&mut live, "told-f-made"), Some(Toggled::False));

    // Until the server answers the switch stays; a refusal says nothing and reads again.
    live.refuse("edit_user", "Not yours");
    live.before_answers(|live| {
        press(live, "told-f-mention");
        assert_eq!(checked(live, "told-f-mention"), Some(Toggled::True));
    });
    until(&mut live, |live| requests(live, "open_user").len() == 2);
    settled(&mut live);
    assert_eq!(checked(&mut live, "told-f-mention"), Some(Toggled::True));
    assert!(!live.shows("Not yours"));
    assert_eq!(
        requests(&live, "edit_user"),
        [r#"edit_user {"follows":{"change":[{"id":"f-mention","paused":true}]},"id":"u"}"#]
    );

    // An accepted change is what the next read says.
    live.answer("edit_user", r#"{"user":{"id":"u"}}"#);
    live.answer(
        "open_user",
        &mine(&FOLLOWS.replace(r#""paused":true"#, r#""paused":false"#)),
    );
    press(&mut live, "told-f-made");
    until(&mut live, |live| requests(live, "open_user").len() == 3);
    settled(&mut live);
    assert_eq!(checked(&mut live, "told-f-made"), Some(Toggled::True));
    assert_eq!(
        requests(&live, "edit_user")[1],
        r#"edit_user {"follows":{"change":[{"id":"f-made","paused":false}]},"id":"u"}"#
    );

    // No answer at all: nothing changes and nothing is read again.
    live.answer("edit_user", "@500 Error\nnot an answer");
    press(&mut live, "told-f-made");
    until(&mut live, |live| {
        requests(live, "edit_user").len() == 3
            && live.rt.state.navigation.places.person_writes.is_empty()
    });
    assert_eq!(requests(&live, "open_user").len(), 3);
    assert_eq!(checked(&mut live, "told-f-made"), Some(Toggled::True));

    press(&mut live, "told-change");
    says(&mut live, &["What you are told about"]);
    assert_eq!(checked(&mut live, "dlg-switch-f-made"), Some(Toggled::True));
}

#[test]
fn report_a_problem_opens_the_old_address() {
    let mut live = app(&mine(FOLLOWS));
    go(&mut live, "/people/me");
    press(&mut live, "report-problem");
    assert_eq!(
        live.rt.take_url_requests(),
        [crate::people::words::report_problem_url(
            crate::version(),
            "darwin"
        )]
    );
}

#[test]
fn pressing_a_look_repaints_at_once_and_is_kept_for_this_workspace() {
    use crate::design::{Look, theme};
    let support = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut live = app(&mine(FOLLOWS));
    live.rt.state.profile = support.path().join("Local");
    std::fs::create_dir(&live.rt.state.profile).unwrap();
    live.rt
        .verify_memos(rune::memo::MemoVerifyMode::Strict { every: 1 });
    go(&mut live, "/people/me");
    says(&mut live, &["Like this computer"]);
    let light = theme().canvas;
    assert_eq!(
        checked(&mut live, "look-Like this computer"),
        Some(Toggled::True)
    );
    for (look, key, other) in [
        (Look::Dark, "look-Dark", "look-Light"),
        (Look::Light, "look-Light", "look-Dark"),
        (Look::System, "look-Like this computer", "look-Dark"),
        (Look::Dark, "look-Dark", "look-Light"),
    ] {
        press(&mut live, key);
        assert_eq!(theme().canvas != light, look == Look::Dark, "{key}");
        assert_eq!(checked(&mut live, key), Some(Toggled::True), "{key}");
        assert_eq!(checked(&mut live, other), Some(Toggled::False), "{key}");
        assert_eq!(Look::load(&live.rt.state.profile), look, "{key}");
    }
    assert_eq!(
        crate::initial(live.rt.state.profile.clone()).look,
        Look::Dark
    );
    assert_eq!(
        crate::initial(support.path().join("Shared")).look,
        Look::System
    );

    // A window already open keeps its own choice if another writes a new one.
    Look::Light.save(&live.rt.state.profile);
    live.poll();
    assert_eq!(checked(&mut live, "look-Dark"), Some(Toggled::True));
    assert_eq!(
        crate::initial(live.rt.state.profile.clone()).look,
        Look::Light
    );

    let file = live.rt.state.profile.join("look");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(file).unwrap();
    press(&mut live, "look-Light");
    assert_eq!(checked(&mut live, "look-Light"), Some(Toggled::True));
    assert_eq!(
        crate::initial(live.rt.state.profile.clone()).look,
        Look::System
    );
}

#[test]
fn what_waits_for_you_leads_to_the_thread_it_is_answered_in() {
    let mut live = app(&mine(FOLLOWS));
    let question = &THREADS[1..THREADS.len() - 1];
    let review = question
        .replace("th-1", "th-2")
        .replace(r#""need":"input""#, r#""need":"review""#);
    live.answer("search_threads", &format!("[{question},{review}]"));
    for thread in ["th-1", "th-2"] {
        go(&mut live, "/people/me");
        press(&mut live, &format!("job-{thread}"));
        there(&mut live, &format!("/conversations/{thread}"));
    }
}

#[test]
fn the_splash_follows_the_computer_even_with_a_saved_look() {
    use crate::design::{Look, Theme, theme};
    let profile = hyperidle_domain::temp::TempDir::new().unwrap();
    for (look, dark, expected) in [
        (Look::Dark, false, Theme::light()),
        (Look::Light, true, Theme::dark()),
    ] {
        let mut state = crate::initial(profile.path().to_owned());
        state.look = look;
        let mut rt = rune::Runtime::new(state, crate::view, (720., 580.), rune::Env::new(dark, 2.));
        rt.frame(0.);
        assert_eq!(theme().canvas, expected.canvas);
    }
}

#[test]
fn quick_switch_presses_use_the_displayed_values_even_when_leaving() {
    let mut live = app(&mine(FOLLOWS));
    go(&mut live, "/people/me");
    says(&mut live, &["Someone mentions me"]);
    settled(&mut live);
    live.answer("edit_user", "{}");
    for key in ["told-f-mention", "told-f-mention", "told-f-made"] {
        live.click(key);
    }
    assert_eq!(checked(&mut live, "told-f-mention"), Some(Toggled::True));
    assert_eq!(checked(&mut live, "told-f-made"), Some(Toggled::False));
    live.answer("open_user", PERSON);
    go(&mut live, "/people/bo");
    until(&mut live, |l| {
        requests(l, "edit_user").len() == 3 && l.rt.state.navigation.places.person_writes.is_empty()
    });
    let sent = requests(&live, "edit_user");
    assert_eq!(sent[0], sent[1]);
    assert!(sent[0].contains(r#""id":"f-mention","paused":true"#));
    assert!(sent[2].contains(r#""id":"f-made","paused":false"#));
    says(&mut live, &["Sam Ode"]);
    assert!(!has(&live, "told-f-mention"));
}

#[test]
fn switching_off_mentions_keeps_existing_notifications_in_the_bell() {
    let inbox = r#""inbox":[{"id":"n","readAt":null,"change":{"object":"user","objectId":"bo","kind":"changed","actor":"bo","at":"2030-01-07T09:00:00Z","after":{}}}]"#;
    let user = mine(&format!("{FOLLOWS},{inbox}"));
    let mut live = app(&user);
    live.rt.update(|s, _| s.sync_sidebar());
    go(&mut live, "/people/me");
    says(&mut live, &["Someone mentions me"]);
    until(&mut live, |l| {
        !l.rt.state.sidebar.as_ref().unwrap().data.loading()
    });
    live.answer("edit_user", "{}");
    live.answer(
        "open_user",
        &user.replace(r#""paused":false"#, r#""paused":true"#),
    );
    press(&mut live, "told-f-mention");
    until(&mut live, |l| {
        l.rt.state.navigation.places.person_writes.is_empty()
    });
    settled(&mut live);
    assert_eq!(checked(&mut live, "told-f-mention"), Some(Toggled::False));
    press(&mut live, "bell");
    until(&mut live, |l| has(l, "note-n"));
    press(&mut live, "notes-settings");
    says(&mut live, &["What you are told about"]);
    assert_eq!(
        checked(&mut live, "dlg-switch-f-mention"),
        Some(Toggled::False)
    );
}

#[test]
fn your_own_page_alone_offers_the_other_workspaces() {
    use std::os::unix::fs::PermissionsExt;
    let root = hyperidle_domain::temp::TempDir::new().unwrap();
    let dir = root.path().join("Local");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        dir.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    std::fs::write(dir.join("key"), "demo").unwrap();
    let mut live = app(&mine(FOLLOWS));
    live.rt.state.navigation.finder = Some((
        root.path().to_owned(),
        crate::local::WindowLock::acquire(&dir).unwrap(),
    ));
    go(&mut live, "/people/me");
    says(&mut live, &["Workspaces"]);
    let top = |live: &Live| live.rt.find("look-Dark").unwrap().1;
    let with = top(&live);
    let mut finder = None;
    live.rt.update(|s, _| finder = s.navigation.finder.take());
    live.rt.frame(1.);
    assert!(live.rt.find("workspaces").is_none());
    assert_eq!(top(&live), with, "the button moves nothing");
    live.rt.update(|s, _| s.navigation.finder = finder);
    live.rt.frame(1.);
    let tab_to_switcher = |live: &mut Live| {
        for _ in 0..50 {
            let tab = rune::KeyEvent {
                key: rune::Key::Tab,
                mods: Default::default(),
            };
            live.rt.key(tab.clone());
            live.rt.key_up(tab);
            live.poll();
            if live.focused().as_deref() == Some("workspaces") {
                return;
            }
        }
        panic!("Workspaces is outside the tab order");
    };
    tab_to_switcher(&mut live);
    go(&mut live, "/people/bo");
    live.rt.frame(1.);
    assert!(live.rt.find("workspaces").is_none());
    back(&mut live);
    says(&mut live, &["Workspaces"]);
    tab_to_switcher(&mut live);
    // Its slot has no height: a press near its edge still counts.
    let (x, y) = live.rt.find("workspaces").unwrap();
    live.rt.pointer_down(x, y + 14.);
    live.rt.pointer_up(x, y + 14.);
    until(&mut live, |live| live.rt.state.navigation.welcome.is_some());
    assert_eq!(live.focused().as_deref(), Some("create"));
}
