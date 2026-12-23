use crate::{
    State,
    app::Session,
    field,
    navigation::{self, Destination, Pending, Request},
    reader::{button, object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "People unavailable. Try again.";

#[derive(Debug, PartialEq)]
pub struct Person {
    id: String,
    name: String,
    agent: bool,
}

pub struct Search(pub String);

impl Request for Search {
    type Output = Vec<Person>;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let query = self.0.trim();
        let body = if query.is_empty() {
            object([])
        } else {
            object([("name", query.into())])
        };
        let data = post(client, &session.link, "/api/actions/search_users", body)
            .map_err(|_| UNAVAILABLE)?;
        let rows = data.as_array().ok_or("Unexpected people response.")?;
        let mut seen = HashSet::new();
        let mut people = Vec::new();
        for row in rows {
            let Some(id) = string(row, "id").filter(|id| !id.trim().is_empty()) else {
                continue;
            };
            let Some(name) = string(row, "name")
                .map(str::trim)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let agent = match string(row, "kind") {
                Some("human") => false,
                Some("ai") => true,
                _ => continue,
            };
            if string(row, "role") == Some("system")
                || string(row, "status") == Some("retired")
                || row.get("run").and_then(Value::as_bool) == Some(true)
                || !seen.insert(id)
            {
                continue;
            }
            people.push(Person {
                id: id.to_owned(),
                name: name.to_owned(),
                agent,
            });
        }
        Ok(people)
    }
}

#[derive(Default)]
pub struct Panel {
    pub(crate) query: TextEdit,
    pending: Option<Pending<Vec<Person>>>,
    rows: Vec<Person>,
    notice: Option<&'static str>,
}

impl State {
    pub fn search_people(&mut self) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        if self.navigation.people.query.preedit().is_some() {
            return;
        }
        self.navigation.people.pending = None;
        self.navigation.people.rows.clear();
        self.navigation.people.notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            self.navigation.people.pending = navigation::dispatch(
                commands,
                session,
                Search(self.navigation.people.query.text.clone()),
            );
        }
        if self.navigation.people.pending.is_none() {
            self.navigation.people.notice = Some(UNAVAILABLE);
        }
    }

    pub fn poll_people(&mut self) -> bool {
        if self.navigation.destination != Destination::People {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return true;
        }
        let Some(result) = Pending::poll(&mut self.navigation.people.pending, UNAVAILABLE) else {
            return false;
        };
        match result {
            Ok(rows) => {
                self.navigation.people.rows = rows;
                self.navigation.people.notice = None;
            }
            Err(message) => self.navigation.people.notice = Some(message),
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.people;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let mut rows = col().gap(7.).w_full();
    for person in &panel.rows {
        rows = rows.child(
            text(format!(
                "{} · {}",
                person.name,
                if person.agent { "Agent" } else { "Person" }
            ))
            .key(format!("person-{}", person.id))
            .color(ink)
            .wrap(),
        );
    }
    let mut page = base
        .on_key_preview(|s: &mut State, event, tx| {
            if matches!(event.key, Key::Escape)
                && event.mods == Mods::default()
                && s.navigation.people.query.preedit().is_none()
            {
                s.close_screen(tx);
                true
            } else {
                false
            }
        })
        .child(button("people-back", "Back").on_press(State::close_screen))
        .child(text("People").font(TextStyle::new(19., 650.)).color(ink))
        .child(
            row()
                .gap(8.)
                .child(
                    field(&panel.query, "people-query", "Search people")
                        .on_edit(|s: &mut State| &mut s.navigation.people.query)
                        .on_submit(|s: &mut State, _: &mut Tx| s.search_people()),
                )
                .child(
                    button("people-search", "Search").on_press(|s: &mut State| s.search_people()),
                ),
        );
    if let Some(message) = panel.notice {
        page = page.child(text(message).color(muted).wrap());
        if panel.pending.is_none() {
            page = page
                .child(button("people-retry", "Retry").on_press(|s: &mut State| s.search_people()));
        }
    } else if panel.pending.is_some() {
        page = page.child(text("Loading people…").color(muted));
    } else if panel.rows.is_empty() {
        page = page.child(text("No people found").color(muted));
    }
    page.child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(rows),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Command, IDENTITY_CHANGED, Status, run},
        draft::{Record, new_key},
        local::Connection,
    };
    use rune::{Env, Ime, KeyEvent, Runtime};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        os::unix::{fs::DirBuilderExt, net::UnixListener},
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, Sender},
        },
        thread,
        time::Duration,
    };

    fn session(workspace: &str, user: &str, port: u16) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: "b".into(),
                port,
                key: "secret".into(),
            },
            user: user.into(),
        }
    }

    fn state_with(
        profile: PathBuf,
        status: Status,
        commands: Sender<Command>,
        reader: crate::reader::Reader,
    ) -> State {
        State {
            navigation: Default::default(),
            messages: Default::default(),
            profile,
            status,
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: Some(commands),
            reader,
            find: Default::default(),
            conversation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            delivery: None,
            updates: None,
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    #[test]
    fn directory_uses_authenticated_action_kind_contract_and_rejects_changed_identity() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.starts_with("POST /api/actions/search_users "));
            assert!(request.to_lowercase().contains("x-api-key: secret"));
            assert!(request.ends_with(r#"{"name":"Ada"}"#), "{request}");
            let body = r#"{"ok":true,"data":[
                {"id":"ada","name":" Ada ","kind":"human","role":"member","status":"active","run":false},
                {"id":"ada","name":"Ada Dup","kind":"human","role":"member","status":"active"},
                {"id":"mira","name":"Mira","kind":"ai","role":"member","status":"active","run":false},
                {"id":"idle-bot","name":"Idle Bot","kind":"ai","role":"member","status":"inactive"},
                {"id":"run-1","name":"Claude Run","kind":"ai","role":"member","status":"active","run":true},
                {"id":"ret-1","name":"Retired","kind":"ai","role":"member","status":"retired"},
                {"id":"sys-1","name":"System","kind":"ai","role":"system","status":"active"},
                {"id":"unk-1","name":"Unknown Kind","kind":"other","role":"member","status":"active"},
                {"id":"blank","name":"   ","kind":"human","role":"member","status":"active"}
            ]}"#;
            write_http(&mut stream, "200 OK", body);

            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.ends_with("{}"), "{request}");
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":{}}"#);

            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "401 Unauthorized", "");
        });

        let (commands, jobs) = mpsc::channel();
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let result = navigation::dispatch(&commands, &session, Search(" Ada ".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        assert_eq!(
            result.recv().unwrap().unwrap(),
            vec![
                Person {
                    id: "ada".into(),
                    name: "Ada".into(),
                    agent: false,
                },
                Person {
                    id: "mira".into(),
                    name: "Mira".into(),
                    agent: true,
                },
                Person {
                    id: "idle-bot".into(),
                    name: "Idle Bot".into(),
                    agent: true,
                },
            ]
        );

        // Blank query sends {} and rejects non-array payload.
        let result = navigation::dispatch(&commands, &session, Search("   ".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        assert_eq!(result.recv().unwrap(), Err("Unexpected people response."));

        // 401 surfaces unavailable error.
        let result = navigation::dispatch(&commands, &session, Search("Ada".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        assert_eq!(result.recv().unwrap(), Err(UNAVAILABLE));
        server.join().unwrap();

        // Unbound session is refused before dispatch.
        let unbound = session_with_user(&session, "");
        assert!(navigation::dispatch(&commands, &unbound, Search("Ada".into())).is_none());

        // Pre-check failure skips execution.
        let result = navigation::dispatch(&commands, &session, Search("Ada".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| false);
        assert_eq!(
            result.recv().unwrap(),
            Err("Workspace unavailable. Try again.")
        );

        // Post-check failure discards results when identity changes mid-flight.
        struct Change;
        impl Request for Change {
            type Output = ();
            fn run(self, _: &Client, _: &Session) -> navigation::Result<()> {
                Ok(())
            }
        }
        let count = AtomicUsize::new(0);
        let result = navigation::dispatch(&commands, &session, Change).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| {
            count.fetch_add(1, Ordering::SeqCst) == 0
        });
        assert_eq!(result.recv().unwrap(), Err("Workspace changed. Try again."));

        // Dropped Pending cancels queued job before verified() or run() executes.
        let ran = Arc::new(AtomicUsize::new(0));
        struct Track(Arc<AtomicUsize>);
        impl Request for Track {
            type Output = ();
            fn run(self, _: &Client, _: &Session) -> navigation::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        let pending = navigation::dispatch(&commands, &session, Track(ran.clone())).unwrap();
        drop(pending);
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        let verified_calls = AtomicUsize::new(0);
        job(&client, &session, &|| {
            verified_calls.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert_eq!(verified_calls.load(Ordering::SeqCst), 0);
        assert_eq!(ran.load(Ordering::SeqCst), 0);
    }

    fn session_with_user(base: &Session, user: &str) -> Session {
        Session {
            link: base.link.clone(),
            user: user.into(),
        }
    }

    #[test]
    fn worker_executes_screen_job_wakes_and_blocks_after_identity_change() {
        const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
        let profile = PathBuf::from(format!("/tmp/hi-ppl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        fs::write(profile.join("workspace-id"), ID).unwrap();
        fs::write(profile.join("key"), "worker-key").unwrap();
        let _host = UnixListener::bind(profile.join("host.sock")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        fs::write(
            profile.join("connection.json"),
            format!(r#"{{"workspaceId":"{ID}","bootId":"{ID}","protocol":1,"port":{port}}}"#),
        )
        .unwrap();

        let user = Arc::new(Mutex::new("u-ada".to_owned()));
        let search_hits = Arc::new(AtomicUsize::new(0));
        let (u_srv, hits_srv) = (user.clone(), search_hits.clone());
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let req = read_http_request(&mut stream);
                if req.starts_with("GET /api/health/auth") {
                    let body =
                        format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap());
                    write_http(&mut stream, "200 OK", &body);
                } else if req.starts_with("POST /api/actions/search_users") {
                    assert!(req.to_lowercase().contains("x-api-key: worker-key"));
                    hits_srv.fetch_add(1, Ordering::SeqCst);
                    write_http(
                        &mut stream,
                        "200 OK",
                        r#"{"ok":true,"data":[{"id":"u-ada","name":"Ada","kind":"human","status":"active"},{"id":"u-mira","name":"Mira","kind":"ai","status":"active"}]}"#,
                    );
                }
            }
        });

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (upd_tx, upd_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::channel();
        let worker = {
            let p = profile.clone();
            thread::spawn(move || {
                run(p, cmd_rx, upd_tx, move || {
                    let _ = wake_tx.send(());
                })
            })
        };

        let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s1 = status.expect("connected session");
        while wake_rx.try_recv().is_ok() {}
        let pending = navigation::dispatch(&cmd_tx, &s1, Search(String::new())).unwrap();
        let rows = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].agent && rows[1].agent);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);

        // Once the server identity changes, Screen refuses to hit search_users and worker reports IDENTITY_CHANGED.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &s1, Search("Ada".into())).unwrap();
        assert!(
            pending
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);
        loop {
            let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if status.is_err() {
                assert_eq!(status.err(), Some(IDENTITY_CHANGED));
                break;
            }
        }

        drop(cmd_tx);
        drop(upd_rx);
        worker.join().unwrap();
        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn navigation_focus_ime_retry_stale_reply_and_background_polling() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        // Open People from Home (Recent conversations).
        rt.update(|state, tx| state.open_people(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("people-query"));

        // Verify search input and Search button fit inside viewport.
        let elements = rt.elements();
        let rect = |key| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let input_rect = rect("people-query");
        let btn_rect = rect("people-search");
        assert!(
            input_rect[2] >= 200. && btn_rect[2] >= 40. && btn_rect[0] + btn_rect[2] <= 720.,
            "people search row layout broken: input={input_rect:?} btn={btn_rect:?}"
        );

        let Command::Screen(_, initial_job) = jobs.try_recv().unwrap() else {
            panic!()
        };

        // While People is active, main::poll does NOT dispatch background reader queries.
        rt.update(|state, tx| {
            crate::poll(state, 1. / 60., tx);
        });
        assert!(jobs.try_recv().is_err());

        // Typing and pressing Enter submits a new search and discards the old receiver.
        rt.paste("Ada");
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.people.query.text, "Ada");
        let Command::Screen(_, search_job) = jobs.try_recv().unwrap() else {
            panic!()
        };

        // Late initial job cannot reach the screen or even execute.
        initial_job(&Client::new(), &s1, &|| false);
        rt.update(|state, tx| assert!(!state.poll_screen(tx)));

        // A failure renders Retry; retrying dispatches a fresh request and recovers on success.
        search_job(&Client::new(), &s1, &|| false);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("people-retry"))
        );
        rt.update(|state, _| state.search_people());
        let Command::Screen(_, retry_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","status":"active"},{"id":"mira","name":"Mira","kind":"ai","status":"active"}]}"#,
            );
        });
        let s1_http = session("ws-1", "u-ada", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        retry_job(&client, &s1_http, &|| true);
        server.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.notice.is_none());
        assert_eq!(rt.state.navigation.people.rows.len(), 2);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("people-retry"))
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("person-ada"))
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("person-mira"))
        );

        // Active IME preedit blocks Escape and blocks Search submission.
        rt.update(|_, tx| tx.focus("people-query", false));
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("あ".into(), Some((0, 3)), Vec::new()));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.query.preedit().is_some());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::People);
        rt.update(|state, _| state.search_people());
        assert!(jobs.try_recv().is_err());

        // Ending IME preedit lets Escape close People and restore focus to home-people.
        rt.ime(Ime::Commit("あ".into()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.pending.is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("home-people"));
    }

    #[test]
    fn identity_reset_and_draft_preservation() {
        let profile = std::env::temp_dir().join(format!("hi-people-draft-{}", new_key().unwrap()));
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-ada", 1);
        let s2 = session("ws-1", "u-other", 1);
        let scope = s1.scope("thread");
        let saved = Record {
            text: "Saved earlier".into(),
            key: None,
        };
        scope.save(&profile, &saved).unwrap();

        let (commands, jobs) = mpsc::channel();
        let mut state = state_with(
            profile.clone(),
            Ok(s1.clone()),
            commands,
            crate::reader::Reader::test_thread(),
        );
        state.open_composer("thread");

        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        // Edit composer in-memory without manually saving first.
        rt.update(|_, tx| {
            tx.focus("message-draft", false);
        });
        rt.frame(1. / 60.);
        rt.paste(" + unsaved");
        rt.frame(1. / 60.);
        let expected_draft = rt.state.composer.draft_text().to_owned();
        assert!(expected_draft.contains("Saved earlier"));
        assert!(expected_draft.contains("unsaved"));

        // Open People, then Escape back: reader thread, in-memory draft, and on-disk draft stay intact.
        rt.update(|state, tx| state.open_people(tx));
        rt.frame(1. / 60.);
        let _ = jobs.try_recv().unwrap();
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.reader.is_thread("thread"));
        assert_eq!(rt.state.composer.draft_text(), expected_draft);
        assert_eq!(
            scope.load(&profile).unwrap(),
            Some(Record {
                text: expected_draft.clone(),
                key: None,
            })
        );

        // Identity change resets People via poll_screen even without direct suspend_screens call.
        rt.update(|state, tx| state.open_people(tx));
        let Command::Screen(_, old_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.state.status = Ok(s2.clone());
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.pending.is_none());
        old_job(&Client::new(), &s1, &|| true);
        assert!(rt.state.navigation.people.rows.is_empty());

        // main::poll status transition to IDENTITY_CHANGED suspends People and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|state, tx| state.open_people(tx));
        rt.paste("Ada");
        upd_tx.send((Err(IDENTITY_CHANGED), None, false)).unwrap();
        rt.update(|state, tx| {
            assert!(crate::poll(state, 1. / 60., tx));
        });
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.query.text.is_empty());
        assert!(rt.state.navigation.people.pending.is_none());

        let _ = fs::remove_dir_all(profile);
    }
}
