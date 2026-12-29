//! Start.tsx and __e2e__/start.spec.ts: every state of the first-start and joining pages.
use crate::{
    State,
    api::{BAD_START, STARTED},
    app::{Command, Session},
    local::{Connection, Endpoint},
    onboarding::{self, Welcome},
    workspaces::{mark_unstarted, unstarted},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const NAMES: &str = "Your name and your company's, please.";
const NO_AGENT: &str =
    "No agent program is ready. After you start, install Claude Code and sign in to it.";

fn app(state: State) -> Runtime<State> {
    let mut rt = Runtime::new(state, crate::view, (900., 800.), Env::new(false, 2.));
    rt.frame(1. / 60.);
    rt
}

fn unbound() -> Session {
    Session {
        user: String::new(),
        link: Connection {
            workspace: "550e8400-e29b-41d4-a716-446655440000".into(),
            boot: "550e8400-e29b-41d4-a716-446655440000".into(),
            endpoint: Endpoint::Local(1),
            key: "k".into(),
        },
    }
}

/// The first-start page of a fresh workspace, and what it asks the workspace to do.
fn first_start(profile: &Path) -> (Runtime<State>, mpsc::Receiver<Command>) {
    let mut state = crate::initial(profile.to_owned());
    let (commands, sent) = mpsc::channel();
    state.status = Ok(unbound());
    state.commands = Some(commands);
    (app(state), sent)
}

/// Every word on screen.
fn words(rt: &Runtime<State>) -> String {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("missing {key}: {}", words(rt)))
        .rect;
    rt.pointer_down(x + w / 2., y + h / 2.);
    rt.pointer_up(x + w / 2., y + h / 2.);
    rt.frame(1. / 60.);
}

fn has(rt: &Runtime<State>, key: &str) -> bool {
    rt.find(key).is_some()
}

fn type_in(rt: &mut Runtime<State>, key: &str, text: &str) {
    click(rt, key);
    rt.paste(text);
    rt.frame(1. / 60.);
}

/// Waits for a sign-in's answer.
fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(&rt.state) {
        assert!(Instant::now() < end, "{}", words(rt));
        rt.update(|s, tx| {
            onboarding::poll_join(s, tx);
        });
        rt.frame(1. / 60.);
        thread::sleep(Duration::from_millis(5));
    }
}

fn says(rt: &mut Runtime<State>, sentence: &str) {
    until(rt, |_| true);
    let end = Instant::now() + Duration::from_secs(20);
    while !words(rt).contains(sentence) {
        assert!(Instant::now() < end, "{}", words(rt));
        rt.update(|s, tx| {
            onboarding::poll_join(s, tx);
        });
        rt.frame(1. / 60.);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_first_start_page_has_the_old_words_and_nothing_focused() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (mut rt, _sent) = first_start(&home.path().join("Local"));
    assert!(rt.accessibility_tree().nodes.iter().any(|(_, n)| {
        n.role() == rune::a11y::Role::Heading
            && n.level() == Some(0) // AccessKit counts heading levels from zero.
            && n.label().or_else(|| n.value()) == Some("HyperIdle")
    }));
    let page = words(&rt);
    for said in [
        "HyperIdle",
        "Your name",
        "Name your company",
        "Folders, GitHub and teammates can come later, when you need them.",
        "Start talking",
        "Join a shared workspace instead",
        NO_AGENT,
    ] {
        assert!(page.contains(said), "{said}: {page}");
    }
    // Only the owner's extra: nowhere to go back to on a Mac with one workspace.
    assert!(!has(&rt, "workspaces"));
    assert!(rt.state.name.text.is_empty() && !rt.state.name.focused);
    assert!(!rt.state.company.focused);
    rt.state.first.others = true;
    rt.update(|_, _| {});
    rt.frame(1. / 60.);
    assert!(has(&rt, "workspaces"));
    let (x, y) = rt.find("join").unwrap();
    rt.pointer_move(x, y);
    rt.frame(1. / 60.);
    assert_eq!(rt.state.first.hovered, Some("join"));
    rt.pointer_move(1., 1.);
    rt.frame(1. / 60.);
    assert_eq!(rt.state.first.hovered, None);
}

#[test]
fn return_in_a_field_starts_nothing_and_missing_names_are_refused() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (mut rt, sent) = first_start(&home.path().join("Local"));
    type_in(&mut rt, "name", "Ada Lovelace");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1. / 60.);
    type_in(&mut rt, "company", "   ");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1. / 60.);
    assert!(sent.try_recv().is_err());
    assert!(!words(&rt).contains(NAMES));
    click(&mut rt, "start");
    assert!(words(&rt).contains(NAMES));
    assert!(sent.try_recv().is_err() && !rt.state.pending);
}

#[test]
fn start_talking_sends_the_trimmed_names_once_and_shows_what_was_refused() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (mut rt, sent) = first_start(&home.path().join("Local"));
    type_in(&mut rt, "name", " \u{feff} Ada Lovelace ");
    type_in(&mut rt, "company", " Product ");
    click(&mut rt, "start");
    let Ok(Command::Bind((_, name, company))) = sent.try_recv() else {
        panic!("nothing was sent");
    };
    assert_eq!(
        (name.as_str(), company.as_str()),
        ("Ada Lovelace", "Product")
    );
    assert!(rt.state.pending);
    click(&mut rt, "start");
    assert!(sent.try_recv().is_err());
    for refused in [BAD_START, STARTED] {
        let (tell, updates) = mpsc::channel();
        rt.state.updates = Some(updates);
        rt.state.pending = true;
        tell.send((Ok(unbound()), Some(refused), true, None))
            .unwrap();
        rt.update(|s, tx| {
            crate::poll(s, 0., tx);
        });
        rt.frame(1. / 60.);
        assert!(words(&rt).contains(refused), "{}", words(&rt));
        assert!(!rt.state.pending);
    }
}

#[test]
fn the_join_page_goes_and_comes_back_keeping_the_names() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (mut rt, sent) = first_start(&home.path().join("Local"));
    type_in(&mut rt, "name", "Ada");
    click(&mut rt, "join");
    let page = words(&rt);
    for said in [
        "Join a company that already runs on a server.",
        "Server address",
        "Your browser opens to sign in. Whoever runs the server lets you in there.",
        "Sign in and join",
        "Start a new team on this computer instead",
    ] {
        assert!(page.contains(said), "{said}: {page}");
    }
    assert!(!has(&rt, "join-company") && !has(&rt, "cancel"));
    assert!(!rt.state.join.address.focused);
    type_in(&mut rt, "address", "team.example.com");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1. / 60.);
    assert!(rt.state.join.signing.is_none());
    click(&mut rt, "new-team");
    assert!(words(&rt).contains("Start talking"));
    assert_eq!(rt.state.name.text, "Ada");
    click(&mut rt, "join");
    assert!(rt.state.join.address.text.is_empty());
    assert!(sent.try_recv().is_err());
}

#[test]
fn the_address_is_completed_as_the_old_app_did() {
    for (typed, url) in [
        ("team.example.com", "https://team.example.com"),
        ("  team.example.com/ ", "https://team.example.com"),
        (
            "https://team.example.com/hi/",
            "https://team.example.com/hi",
        ),
        ("localhost:3001", "https://localhost:3001"),
        ("http://127.0.0.1:3001", "http://127.0.0.1:3001"),
        (" Team.Example.com/// ", "https://Team.Example.com//"),
        (
            "http://team.example.com:3000/a b",
            "http://team.example.com:3000/a b",
        ),
        ("HTTPS://Example.com", "https://HTTPS://Example.com"),
        ("ftp://x", "https://ftp://x"),
    ] {
        assert_eq!(onboarding::server_url(typed).unwrap(), url, "{typed}");
    }
    for typed in ["team example.com", "a b", "https://a b"] {
        assert!(onboarding::server_url(typed).is_err(), "{typed}");
    }
}

#[test]
fn join_says_what_is_missing_and_refuses_what_is_no_address() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (mut rt, _sent) = first_start(&home.path().join("Local"));
    click(&mut rt, "join");
    click(&mut rt, "sign-in");
    assert!(words(&rt).contains("Give the server's address."));
    type_in(&mut rt, "address", "team example.com");
    click(&mut rt, "sign-in");
    assert!(words(&rt).contains("That is not a server address."));
    assert!(!has(&rt, "cancel"));
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

/// A server that answers every request the same way.
fn server(status: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for mut stream in crate::work::tests::requests(listener) {
            crate::people::tests::read_http_request(&mut stream);
            respond(&mut stream, status, "{}");
        }
    });
    address
}

#[test]
fn what_a_server_answers_is_said_on_the_join_page() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    for (address, sentence) in [
        (
            server("404 Not Found"),
            "This server has no sign-in, so nobody can join it.".to_owned(),
        ),
        (
            server("502 Bad Gateway"),
            "The server's sign-in service did not answer.".to_owned(),
        ),
        (dead.clone(), format!("{dead} did not answer.")),
    ] {
        let (mut rt, _sent) = first_start(&home.path().join("Local"));
        click(&mut rt, "join");
        type_in(&mut rt, "address", &address);
        click(&mut rt, "sign-in");
        says(&mut rt, &sentence);
        // The button is the old one again, and the address is still there.
        assert!(words(&rt).contains("Sign in and join"));
        assert!(!has(&rt, "cancel"));
        assert_eq!(rt.state.join.address.text, address);
    }
}

#[test]
fn signing_in_shows_on_the_button_and_can_be_cancelled() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (mut rt, _sent) = first_start(&home.path().join("Local"));
    click(&mut rt, "join");
    type_in(&mut rt, "address", &address);
    click(&mut rt, "sign-in");
    assert!(words(&rt).contains("Signing in…"));
    click(&mut rt, "sign-in");
    click(&mut rt, "cancel");
    until(&mut rt, |s| s.join.signing.is_none());
    assert!(words(&rt).contains("Sign in and join"));
    assert!(!has(&rt, "cancel"));
    assert!(rt.state.join.problem.is_none());
    click(&mut rt, "sign-in");
    assert!(has(&rt, "cancel"));
    click(&mut rt, "cancel");
    until(&mut rt, |s| s.join.signing.is_none());
    drop(listener);
}

/// A sign-in that already happened, against a server that answers `POST /api/join` with `joins`.
fn signed_in(joins: Vec<(&'static str, &'static str)>) -> (String, hyperidle_connect::Login) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let base = address.clone();
    thread::spawn(move || {
        let mut joins = joins.into_iter();
        for mut stream in crate::work::tests::requests(listener) {
            let request = crate::people::tests::read_http_request(&mut stream);
            if request.starts_with("GET /api/join") {
                respond(
                    &mut stream,
                    "200 OK",
                    &format!(
                        r#"{{"clientId":"c","authorizationEndpoint":"{base}/auth","tokenEndpoint":"{base}/token"}}"#
                    ),
                );
            } else if request.starts_with("GET /api/health/auth") {
                respond(&mut stream, "200 OK", r#"{"status":"ok","userId":"ada"}"#);
            } else if request.starts_with("POST /api/actions/open_user") {
                respond(
                    &mut stream,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","teams":[{"id":"global","isGlobal":true}]}}}"#,
                );
            } else if request.starts_with("GET /api/health") {
                respond(&mut stream, "200 OK", r#"{"status":"ok"}"#);
            } else if request.starts_with("POST /token") {
                respond(&mut stream, "200 OK", r#"{"id_token":"signed"}"#);
            } else if request.starts_with("POST /api/join") {
                let (status, body) = joins.next().unwrap();
                respond(&mut stream, status, body);
            }
        }
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // A free callback port: the app's own one may be taken, by it or by another test run.
    let login = runtime.block_on(hyperidle_connect::Login::start_at(&address, 0, |url| {
        let asked = |name| {
            let found = url.query_pairs().find(|(k, _)| k == name);
            found.unwrap().1.into_owned()
        };
        let (state, redirect) = (asked("state"), asked("redirect_uri"));
        thread::spawn(move || {
            let listens_on = redirect
                .trim_start_matches("http://")
                .trim_end_matches("/callback");
            let mut callback = TcpStream::connect(listens_on).unwrap();
            write!(
                callback,
                "GET /callback?code=c&state={state} HTTP/1.1\r\nHost: l\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let _ = callback.read_to_end(&mut Vec::new());
        });
        Ok(())
    }));
    (address, login.ok().unwrap())
}

#[test]
fn a_successful_sign_in_keeps_the_key_for_the_matching_person_and_team() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (address, login) = signed_in(vec![("200 OK", r#"{"key":"test-key"}"#)]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let account = runtime.block_on(login.join(Some("Studio"))).unwrap();
    let mut saved = None;
    let path = onboarding::save_shared_with(home.path(), account, |_, identity, key| {
        saved = Some((identity.clone(), key.to_owned()));
        Ok(())
    })
    .unwrap();
    assert_eq!(path, home.path().join("Shared"));
    let (who, key) = saved.unwrap();
    assert_eq!(who.address, address);
    assert_eq!(
        (who.person.as_str(), who.team.as_str(), key.as_str()),
        ("ada", "global", "test-key")
    );
}

#[test]
fn a_new_server_asks_for_the_company_on_the_same_sign_in() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let (address, login) = signed_in(vec![
        (
            "409 Conflict",
            r#"{"error":"This server is new: name your company.","details":{"needsTeam":true}}"#,
        ),
        ("403 Forbidden", r#"{"error":"You are not let in."}"#),
        ("401 Unauthorized", r#"{"error":"Sign in again."}"#),
    ]);
    let (mut rt, _sent) = first_start(&home.path().join("Local"));
    click(&mut rt, "join");
    type_in(&mut rt, "address", &address);
    rt.state.join.kept = Some((address.clone(), login));
    click(&mut rt, "sign-in");
    says(&mut rt, "This server is new: name your company.");
    assert!(has(&rt, "join-company"));
    assert!(words(&rt).contains("Name your company"));
    click(&mut rt, "sign-in");
    assert!(words(&rt).contains("Name your company, please."));
    type_in(&mut rt, "join-company", "Acme");
    click(&mut rt, "sign-in");
    says(&mut rt, "You are not let in.");
    // The sign-in is kept for the next press, until the server no longer takes it.
    assert!(rt.state.join.kept.is_some());
    click(&mut rt, "sign-in");
    says(&mut rt, "Sign in again.");
    assert!(rt.state.join.kept.is_none());
}

#[test]
fn a_mac_without_a_workspace_goes_to_the_first_start_page() {
    // A home for each launch: the first goes on in the background after its window is gone.
    let (home, used) = (
        hyperidle_domain::temp::TempDir::new().unwrap(),
        hyperidle_domain::temp::TempDir::new().unwrap(),
    );
    let launch = |root: &Path| {
        let mut state = crate::initial(root.to_path_buf());
        state.navigation.welcome = Some(Welcome::new(root));
        crate::setup(&mut state, std::sync::Arc::new(|| {}));
        app(state)
    };
    // No program beside the test starts anything: the splash is all there is.
    let rt = launch(&home.path().join("support"));
    assert!(words(&rt).contains(crate::design::splash::STARTING));
    drop(rt);
    // A workspace somebody left before starting it is used again, and is not in the list.
    let root = used.path().join("support");
    let local = root.join("Local");
    fs::create_dir_all(&local).unwrap();
    fs::write(
        local.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    fs::write(local.join("key"), "demo").unwrap();
    mark_unstarted(&local).unwrap();
    assert!(words(&launch(&root)).contains(crate::design::splash::STARTING));
}

#[test]
fn the_list_holds_only_workspaces_somebody_is_in() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = home.path().join("support");
    for (name, id) in [("Local", "0"), ("Local2", "1")] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("workspace-id"),
            format!("550e8400-e29b-41d4-a716-44665544000{id}"),
        )
        .unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
    }
    mark_unstarted(&root.join("Local2")).unwrap();
    let mut state = crate::initial(root.clone());
    state.navigation.welcome = Some(Welcome::new(&root));
    let mut rt = app(state);
    let page = words(&rt);
    for said in [
        "Open a workspace",
        "Local · On this Mac",
        "Keep this Mac awake while agents work",
        "Create a workspace",
        "Start a new workspace on this Mac.",
        "Join a shared workspace",
        "Use your team’s server address to sign in.",
    ] {
        assert!(page.contains(said), "{said}: {page}");
    }
    assert!(!page.contains("Local2") && !has(&rt, "workspace-1"));
    // Joining from the list is the same page, and going back is the list.
    click(&mut rt, "join");
    assert!(words(&rt).contains("Join a company that already runs on a server."));
    click(&mut rt, "new-team");
    assert!(has(&rt, "create") && has(&rt, "workspace-0"));
    // Somebody arriving takes the mark away.
    crate::workspaces::started(&root.join("Local2")).unwrap();
    assert!(!unstarted(&root.join("Local2")));
}

#[test]
fn joining_from_the_first_page_leaves_it_and_opens_the_shared_workspace() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = home.path().join("support");
    let shared = root.join("Shared");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("joined.json"), "{}").unwrap();
    let (mut rt, _sent) = first_start(&root.join("Local"));
    click(&mut rt, "join");
    let tell = rt.state.join.pending();
    rt.update(|_, _| {});
    rt.frame(1. / 60.);
    tell.send(onboarding::Answer {
        result: Ok(shared),
        needs_company: false,
        kept: None,
    })
    .unwrap();
    click(&mut rt, "cancel");
    assert!(
        rt.state.join.signing.is_some(),
        "a completed join still opens"
    );
    until(&mut rt, |s| s.navigation.welcome.is_some());
    // The list's folder is the one the first page's workspace lay in.
    assert_eq!(rt.state.profile, root);
    assert!(!rt.state.join.shown && rt.state.commands.is_none());
    assert!(words(&rt).contains(crate::design::splash::CONNECTING));
}

#[test]
fn nothing_starts_at_login_for_a_workspace_nobody_is_in() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let local = home.path().join("Local");
    fs::create_dir_all(&local).unwrap();
    fs::write(
        local.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    fs::write(local.join("key"), "demo").unwrap();
    mark_unstarted(&local).unwrap();
    // With the mark gone this would need the program that is not there, and fail.
    assert!(onboarding::start_all(home.path()).is_ok());
}

#[test]
fn a_low_window_can_scroll_from_the_first_workspace_to_join() {
    let home = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = home.path();
    for i in 0..20 {
        let dir = root.join(format!("Local{i:02}"));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("workspace-id"),
            format!("550e8400-e29b-41d4-a716-4466554400{i:02}"),
        )
        .unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
        crate::workspaces::remember_name(&dir, &"a".repeat(80));
    }
    let mut state = crate::initial(root.to_owned());
    state.navigation.welcome = Some(Welcome::new(root));
    let mut rt = Runtime::new(state, crate::view, (420., 280.), Env::new(false, 2.));
    rt.frame(1. / 60.);
    let visible = |rt: &Runtime<State>, key: &str| {
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect;
        assert!(
            x >= 0. && x + w <= 420. && y >= 0. && y + h <= 280.,
            "{key}: {x} {y} {w} {h}"
        );
    };
    visible(&rt, "workspace-0");
    rt.wheel(200., 140., -100_000.);
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    visible(&rt, "join");
}
