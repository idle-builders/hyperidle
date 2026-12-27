//! What is left of today's interim forms: Runner and folders of an agent, until the Folders box
//! (10.5).

#[path = "device.rs"]
mod device;
pub(crate) mod dialogs;
pub(crate) mod page;
pub(crate) mod team;
pub(crate) mod words;

use crate::design::controls::button;
use crate::{State, navigation::Destination};
use rune::{El, Key, Mods, ScrollSpec, Tx, col};

#[derive(Default)]
pub struct Panel {
    device: device::Panel,
    /// The agent Runner and folders is about.
    selected: Option<String>,
}

impl Panel {
    #[cfg(test)]
    pub(crate) fn select(&mut self, id: String, agent: bool) {
        self.device.reset();
        self.selected = agent.then_some(id);
    }
}

impl State {
    /// Opens the folders of `agent` over its page.
    pub(crate) fn open_forms(&mut self, agent: Option<String>, tx: &mut Tx) {
        if self.open_destination(Destination::Forms, "people-back", tx) {
            self.navigation.people.selected = agent;
        }
    }

    pub(crate) fn poll_forms(&mut self) -> bool {
        if self.navigation.destination != Destination::Forms {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return true;
        }
        let panel = &mut self.navigation.people;
        panel.device.poll(panel.selected.as_deref())
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.people;
    let folders = panel.selected.as_ref().map(|_| device::view(&panel.device));
    base.on_key_preview(|s: &mut State, event, tx| {
        let out = matches!(event.key, Key::Escape) && event.mods == Mods::default();
        if out {
            s.close_screen(tx);
        }
        out
    })
    .child(button("people-back", "Back").on_press(State::close_screen))
    .child(
        col()
            .grow(1.)
            .w_full()
            .scroll(ScrollSpec::default())
            .children(folders),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, IDENTITY_CHANGED, Session, Status, run},
        draft::{Record, new_key},
        local::Connection,
        navigation::{self, Request},
        reader::{object, post},
    };
    use rune::{Env, KeyEvent, Runtime};
    use rune_http::Client;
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

    /// A screen's read, which says how many users there are.
    struct Users;

    impl Request for Users {
        type Output = usize;
        fn run(self, client: &Client, session: &Session) -> navigation::Result<usize> {
            let data = post(
                client,
                &session.link,
                "/api/actions/search_users",
                object([]),
            )
            .map_err(|_| "Unavailable.")?;
            data.as_array().map(<[_]>::len).ok_or("Unexpected.")
        }
    }

    pub(crate) fn session(workspace: &str, user: &str, port: u16) -> Session {
        Session {
            link: Connection {
                workspace: workspace.into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(port),
                key: "secret".into(),
            },
            user: user.into(),
        }
    }

    pub(super) fn state_with(
        profile: PathBuf,
        status: Status,
        commands: Sender<Command>,
        reader: crate::reader::Reader,
    ) -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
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
            you: Default::default(),
            composer: Default::default(),
            deliveries: Vec::new(),
            updates: None,
            live: None,
            sidebar: None,
            wake: None,
            huddle: Default::default(),
            pane: None,
            moment: None,
        }
    }

    pub(crate) fn read_http_request(stream: &mut std::net::TcpStream) -> String {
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

    #[test]
    fn request_reader_waits_for_split_headers_and_body() {
        for parts in [
            &["GET /api/health/auth HTTP/1.1\r\nHo", "st: x\r\n\r", "\n"][..],
            &[
                "POST /api/start HTTP/1.1\r\ncontent-le",
                "ngth: 4\r\n\r\n",
                "{\"",
                "\"}",
            ][..],
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.set_nodelay(true).unwrap();
            let (mut server, _) = listener.accept().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || tx.send(read_http_request(&mut server)));
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    assert_eq!(
                        rx.recv_timeout(std::time::Duration::from_millis(50)),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout),
                        "returned before part {i}"
                    );
                }
                client.write_all(part.as_bytes()).unwrap();
            }
            // The client stays open, so completion cannot come from end of stream.
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap(),
                parts.concat()
            );
            reader.join().unwrap().unwrap();
        }
    }

    pub(crate) fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    #[test]
    fn a_screens_request_is_refused_skipped_or_dropped_with_the_identity() {
        let session = session("w", "ada", 1);
        let (commands, jobs) = mpsc::channel();
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));

        // Unbound session is refused before dispatch.
        let unbound = session_with_user(&session, "");
        assert!(navigation::dispatch(&commands, &unbound, Users).is_none());

        // Pre-check failure skips execution.
        let result = navigation::dispatch(&commands, &session, Users).unwrap();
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
                        r#"{"ok":true,"data":[{"id":"u-ada","name":"Ada","kind":"human","teams":[{"id":"t","name":"Product"}]}]}"#,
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

        let (status, ..) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s1 = status.expect("connected session");
        while wake_rx.try_recv().is_ok() {}
        let pending = navigation::dispatch(&cmd_tx, &s1, Users).unwrap();
        let rows = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(rows, 1);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);

        // Once the server identity changes, Screen refuses to hit search_users and worker reports IDENTITY_CHANGED.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &s1, Users).unwrap();
        assert!(
            pending
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);
        loop {
            let (status, ..) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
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
        state.record(crate::route::Route::conversation("thread"));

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
        rt.update(|state, tx| state.open_forms(None, tx));
        rt.frame(1. / 60.);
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

        // Identity change resets the forms via poll_screen even without direct suspend_screens call.
        rt.update(|state, tx| state.open_forms(Some("ada".into()), tx));
        assert!(jobs.try_recv().is_err());
        rt.state.status = Ok(s2.clone());
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);

        // main::poll status transition to IDENTITY_CHANGED suspends People and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|state, tx| state.open_forms(Some("ada".into()), tx));
        upd_tx
            .send((Err(IDENTITY_CHANGED), None, false, None))
            .unwrap();
        rt.update(|state, tx| {
            assert!(crate::poll(state, 1. / 60., tx));
        });
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.selected.is_none());

        let _ = fs::remove_dir_all(profile);
    }
}
