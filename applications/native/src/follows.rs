//! What you are told about: your follows, to pause, resume and add. The footer of the bell's
//! list leads here, at `/people/me?open=start`, until your page shows these itself.

use crate::design::controls::{Css, button};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const ERROR: &str = "Follow preferences unavailable. Refresh to check current state.";

const EVENTS: &[(&str, &str)] = &[
    ("task.created", "A task is created"),
    ("task.changed", "A task changes"),
    ("thread.created", "A conversation starts"),
    ("thread.message", "A message is posted"),
    ("thread.changed", "A conversation changes"),
    ("document.created", "A document is created"),
    ("document.changed", "A document changes"),
    ("user.created", "Someone joins"),
    ("user.changed", "A profile changes"),
    ("review.raised_for_me", "Someone asks for my review"),
    ("mention.of_me", "Someone mentions me"),
    (
        "started.done_or_stuck",
        "Work I started finishes or gets stuck",
    ),
    ("followed.changed", "Something I follow changes"),
];
fn event_label(event: &str) -> &str {
    EVENTS
        .iter()
        .find_map(|(key, label)| (*key == event).then_some(*label))
        .unwrap_or(event)
}
impl Follows {
    fn general(&self, event: &str) -> Option<&Follow> {
        self.follows
            .iter()
            .find(|f| f.object_id.is_none() && f.event.as_deref() == Some(event))
    }
}

fn non_empty<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    string(value, field)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn optional_non_empty(value: &Value, field: &str) -> navigation::Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Err(ERROR)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(_) => Err(ERROR),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Follow {
    id: String,
    event: Option<String>,
    object_id: Option<String>,
    paused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Follows {
    follows: Vec<Follow>,
}

impl Follows {
    fn parse(data: &Value, expected_user: &str) -> navigation::Result<Self> {
        if data.get("user").and_then(|u| string(u, "id")) != Some(expected_user) {
            return Err(ERROR);
        }
        let follow_rows = data.get("follows").and_then(Value::as_array).ok_or(ERROR)?;

        let mut seen_follows = HashSet::new();
        let mut follows = Vec::with_capacity(follow_rows.len());
        for row in follow_rows {
            let id = non_empty(row, "id").ok_or(ERROR)?;
            if !seen_follows.insert(id) {
                return Err(ERROR);
            }
            let paused = row.get("paused").and_then(Value::as_bool).ok_or(ERROR)?;
            let event = optional_non_empty(row, "event")?;
            let object_id = optional_non_empty(row, "objectId")?;
            follows.push(Follow {
                id: id.to_owned(),
                event,
                object_id,
                paused,
            });
        }

        Ok(Self { follows })
    }
}

#[derive(Default)]
pub struct Panel {
    again: navigation::Again<Follows>,
    pending: Option<Pending<Follows>>,
    data: Option<Follows>,
    notice: Option<&'static str>,
    restore_focus: Option<String>,
}

struct Load;

impl Request for Load {
    type Output = Follows;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Follows> {
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", session.user.clone().into())]),
        )
        .map_err(|_| ERROR)?;
        Follows::parse(&data, &session.user)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mutation {
    AddFollow(&'static str),
    SetFollowPaused { id: String, paused: bool },
}

struct Update(Mutation);

impl Request for Update {
    type Output = Follows;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Follows> {
        self.run_verified(client, session, &|| true)
    }

    fn run_verified(
        self,
        client: &Client,
        session: &Session,
        verified: &dyn Fn() -> bool,
    ) -> navigation::Result<Follows> {
        let mut added = None;
        let body = match self.0 {
            Mutation::AddFollow(event) => {
                // The server accepts duplicates, and this follow may have been added elsewhere.
                let current = Load.run(client, session)?;
                if current.general(event).is_some() {
                    crate::transport::settled();
                    return Ok(current);
                }
                if !verified() {
                    return Err(ERROR);
                }
                added = Some(event);
                object([
                    ("id", session.user.clone().into()),
                    (
                        "follows",
                        object([("add", Value::Array(vec![object([("event", event.into())])]))]),
                    ),
                ])
            }
            Mutation::SetFollowPaused { id, paused } => {
                if id.trim().is_empty() {
                    return Err(ERROR);
                }
                object([
                    ("id", session.user.clone().into()),
                    (
                        "follows",
                        object([(
                            "change",
                            Value::Array(vec![object([
                                ("id", id.into()),
                                ("paused", paused.into()),
                            ])]),
                        )]),
                    ),
                ])
            }
        };
        post(client, &session.link, "/api/actions/edit_user", body).map_err(|_| ERROR)?;
        let data = Load.run(client, session)?;
        if added.is_some_and(|event| data.general(event).is_none()) {
            return Err(ERROR);
        }
        Ok(data)
    }
}

impl Panel {
    pub(crate) fn reread(&mut self) {
        self.again.ask();
    }
}

impl State {
    pub(crate) fn reread_follows(&mut self) -> bool {
        let p = &mut self.navigation.follows;
        if p.pending.is_some() || p.data.is_none() {
            p.again.put_off();
            return false;
        }
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let Some(Ok(data)) = p.again.poll(commands, session, || Load) else {
            return false;
        };
        if p.data.as_ref() == Some(&data) {
            return false;
        }
        p.data = Some(data);
        true
    }

    pub fn refresh_follows(&mut self) {
        self.follows_request(None, None, None);
    }

    fn follows_request(
        &mut self,
        update: Option<Mutation>,
        restore_focus: Option<String>,
        tx: Option<&mut Tx>,
    ) {
        if self.navigation.destination != Destination::Follows {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            if let Some(tx) = tx {
                tx.clear_text_selection();
            }
            return;
        }
        let panel = &mut self.navigation.follows;
        if panel.pending.is_some() {
            return;
        }
        panel.again = Default::default();
        panel.data = None;
        panel.notice = None;
        panel.restore_focus = restore_focus;
        if let Some(tx) = tx {
            tx.focus("follows-back", false);
        }
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            panel.pending = match update {
                Some(update) => navigation::dispatch(commands, session, Update(update)),
                None => navigation::dispatch(commands, session, Load),
            };
        }
        if panel.pending.is_none() {
            panel.restore_focus = None;
            panel.notice = Some(ERROR);
        }
    }

    pub fn poll_follows(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::Follows {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return true;
        }
        let Some(result) = Pending::poll(&mut self.navigation.follows.pending, ERROR) else {
            return false;
        };
        let restore = self.navigation.follows.restore_focus.take();
        match result {
            Ok(data) => {
                let restore = restore.map(|key| {
                    key.strip_prefix("follow-add-")
                        .and_then(|event| data.general(event))
                        .map(|f| format!("follow-{}", f.id))
                        .unwrap_or(key)
                });
                let focus_target = restore.filter(|key| {
                    key == "follows-refresh"
                        || data
                            .follows
                            .iter()
                            .any(|follow| key == &format!("follow-{}", follow.id))
                });
                self.navigation.follows.data = Some(data);
                self.navigation.follows.notice = None;
                if let Some(key) = focus_target {
                    tx.focus(key.clone(), false);
                    tx.scroll_into_view(key);
                }
            }
            Err(error) => {
                self.navigation.follows.data = None;
                self.navigation.follows.notice = Some(error);
                if restore.as_deref() == Some("follows-refresh") {
                    tx.focus("follows-refresh", false);
                }
            }
        }
        true
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.follows;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let busy = panel.pending.is_some();

    let controls = row()
        .gap(8.)
        .child(button("follows-back", "Back").on_press(State::close_screen))
        .child(
            button("follows-refresh", "Refresh")
                .off(busy)
                .focusable(!busy)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.follows_request(None, Some("follows-refresh".into()), Some(tx));
                }),
        );

    let mut content = col().gap(8.).w_full();
    if let Some(message) = panel.notice {
        content = content.child(text(message).key("follows-notice").color(muted).wrap());
    }
    if busy {
        content = content.child(text("Loading follow preferences…").color(muted));
    }
    if let Some(data) = &panel.data {
        if data.follows.is_empty() {
            content = content.child(text("No follow preferences").color(muted));
        }
        for follow in &data.follows {
            let paused = follow.paused;
            content = content.child(
                text(format!(
                    "{} · {} · {}",
                    follow.event.as_deref().map(event_label).unwrap_or("Follow"),
                    follow.object_id.as_deref().unwrap_or("All"),
                    if paused { "Paused" } else { "Active" }
                ))
                .key(format!("follow-row-{}", follow.id))
                .color(ink)
                .wrap(),
            );
            let id = follow.id.clone();
            let focus_key = format!("follow-{}", follow.id);
            content = content.child(
                button(focus_key.clone(), if paused { "Resume" } else { "Pause" })
                    .off(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.follows_request(
                            Some(Mutation::SetFollowPaused {
                                id: id.clone(),
                                paused: !paused,
                            }),
                            Some(focus_key.clone()),
                            Some(tx),
                        );
                    }),
            );
        }
        for &(event, label) in EVENTS {
            if data.general(event).is_some() {
                continue;
            }
            let key = format!("follow-add-{event}");
            content = content.child(
                button(key.clone(), &format!("Notify me: {label}"))
                    .off(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.follows_request(
                            Some(Mutation::AddFollow(event)),
                            Some(key.clone()),
                            Some(tx),
                        );
                    }),
            );
        }
    }

    base.on_key_preview(|s: &mut State, event, tx| {
        if event.key == Key::Escape && event.mods == Mods::default() {
            s.close_screen(tx);
            true
        } else {
            false
        }
    })
    .child(controls)
    .child(
        text("Follow preferences")
            .font(TextStyle::new(19., 650.))
            .color(ink),
    )
    .child(
        col()
            .key("follows-scroll")
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(content),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        app::{Command, IDENTITY_CHANGED, Status},
        draft::{Record, new_key},
        local::Connection,
    };
    use rune::{Env, KeyEvent, Runtime};
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
        sync::mpsc::{self, Sender},
        thread,
    };

    fn session(workspace: &str, user: &str, port: u16) -> Session {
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

    fn state_with(
        profile: PathBuf,
        status: Status,
        commands: Sender<Command>,
        reader: crate::reader::Reader,
    ) -> State {
        State {
            look: Default::default(),
            lost: false,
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
            live: None,
            sidebar: None,
            wake: None,
            pane: None,
            moment: None,
        }
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
    }

    pub(crate) fn read_http(socket: &mut std::net::TcpStream) -> String {
        let mut request = Vec::new();
        loop {
            let mut bytes = [0; 4096];
            let n = socket.read(&mut bytes).unwrap();
            assert!(n > 0);
            request.extend_from_slice(&bytes[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8(request).unwrap()
    }

    fn write_http(socket: &mut std::net::TcpStream, status: &str, body: &str) {
        let _ = write!(
            socket,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    fn client() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }

    #[test]
    fn visible_follows_refresh_quietly_and_keep_focus() {
        let mut live = navigation::refresh_tests::Live::new();
        let follows = |rows: &[(&str, bool)]| {
            let rows: Vec<_> = rows
                .iter()
                .map(|(id, paused)| {
                    format!(r#"{{"id":"{id}","event":"task.changed","objectId":"{id}","paused":{paused}}}"#)
                })
                .collect();
            format!(r#"{{"user":{{"id":"u"}},"follows":[{}]}}"#, rows.join(","))
        };
        let due = |live: &mut navigation::refresh_tests::Live| {
            live.rt.update(|s, _| s.navigation.follows.again.ask());
        };
        live.answer("open_user", &follows(&[("f1", false)]));
        live.rt.update(|s, tx| s.open_follows(tx));
        live.settle();
        assert!(live.shows("A task changes · f1 · Active"));
        live.focus("follow-f1");
        live.asked();

        // Changed elsewhere: one quiet request without flashing loading or losing focus.
        live.answer("open_user", &follows(&[("f1", true), ("f2", false)]));
        live.poll();
        assert_eq!(live.work(), 0, "too early");
        due(&mut live);
        live.poll();
        live.poll();
        assert!(!live.shows("Loading follow preferences…"));
        assert_eq!(live.work(), 1);
        assert!(live.poll());
        assert_eq!(live.asked(), ["open_user"]);
        assert!(live.shows("A task changes · f1 · Paused"));
        assert!(live.shows("A task changes · f2 · Active"));
        assert_eq!(live.focused().as_deref(), Some("follow-f1"));

        // A failed refresh keeps the screen; a write drops a queued refresh read.
        live.fail("open_user");
        due(&mut live);
        live.poll();
        assert_eq!(live.work(), 1);
        assert!(!live.poll());
        assert!(live.shows("A task changes · f2 · Active") && !live.shows(ERROR));
        live.asked();

        due(&mut live);
        live.poll();
        live.click("follow-f2");
        live.answer("open_user", &follows(&[("f1", true), ("f2", true)]));
        live.answer("edit_user", "{}");
        live.work();
        live.poll();
        assert_eq!(live.asked()[..2], ["edit_user", "open_user"]);
        assert!(live.shows("A task changes · f2 · Paused"));
    }

    #[test]
    fn wire_contracts_decode_validate_toggle_and_add_follow() {
        let valid = r#"{"ok":true,"data":{"user":{"id":"me"},"follows":[{"id":"f-gen","event":"review.raised_for_me","objectId":null,"paused":false},{"id":"f-scoped","event":"task.changed","objectId":"tk-1","paused":true}]}}"#;
        let follows = |rows: &str| {
            format!(r#"{{"ok":true,"data":{{"user":{{"id":"me"}},"follows":[{rows}]}}}}"#)
        };
        let paused_one =
            follows(r#"{"id":"f-1","event":"mention.of_me","objectId":null,"paused":true}"#);
        let added_one =
            follows(r#"{"id":"all","event":"document.created","objectId":null,"paused":true}"#);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = session("w", "me", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let steps: Vec<(&str, &str, &str, String)> = vec![
                // Load: valid + 6 invalid/error responses.
                ("open_user", r#"{"id":"me"}"#, "200 OK", valid.into()),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"other"},"follows":[]}}"#.into(),
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"me"},"follows":null}}"#.into(),
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    follows(r#"{"id":"f-1","event":"mention.of_me","objectId":null}"#),
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    follows(r#"{"id":"   ","paused":false}"#),
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "200 OK",
                    follows(r#"{"id":"f-1","paused":false},{"id":"f-1","paused":false}"#),
                ),
                (
                    "open_user",
                    r#"{"id":"me"}"#,
                    "401 Unauthorized",
                    String::new(),
                ),
                // SetFollowPaused: success, 422 without replay, reload confirms state.
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"change":[{"id":"f-1","paused":true}]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#.into(),
                ),
                ("open_user", r#"{"id":"me"}"#, "200 OK", paused_one.clone()),
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"change":[{"id":"f-1","paused":false}]}}"#,
                    "422 Unprocessable Entity",
                    r#"{"ok":false,"problems":[{"code":"unknown_follow","message":"No follow"}]}"#
                        .into(),
                ),
                ("open_user", r#"{"id":"me"}"#, "200 OK", paused_one),
                // AddFollow: already present elsewhere (no write), unverified (no write), missing on reload (Err).
                ("open_user", r#"{"id":"me"}"#, "200 OK", added_one),
                ("open_user", r#"{"id":"me"}"#, "200 OK", follows("")),
                ("open_user", r#"{"id":"me"}"#, "200 OK", follows("")),
                (
                    "edit_user",
                    r#"{"id":"me","follows":{"add":[{"event":"document.created"}]}}"#,
                    "200 OK",
                    r#"{"ok":true,"data":{}}"#.into(),
                ),
                ("open_user", r#"{"id":"me"}"#, "200 OK", follows("")),
            ];
            for (path, expected, status, response) in steps {
                let (mut socket, _) = listener.accept().unwrap();
                let req = read_http(&mut socket);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} ")),
                    "{req}"
                );
                assert!(req.to_lowercase().contains("x-api-key: secret"));
                assert!(req.ends_with(expected), "{req}");
                write_http(&mut socket, status, &response);
            }
        });
        let client = client();

        let loaded = Load.run(&client, &s).unwrap();
        assert_eq!(
            loaded.follows,
            [
                Follow {
                    id: "f-gen".into(),
                    event: Some("review.raised_for_me".into()),
                    object_id: None,
                    paused: false,
                },
                Follow {
                    id: "f-scoped".into(),
                    event: Some("task.changed".into()),
                    object_id: Some("tk-1".into()),
                    paused: true,
                },
            ]
        );
        for _ in 0..6 {
            assert_eq!(Load.run(&client, &s), Err(ERROR));
        }

        let toggle = |paused| {
            Update(Mutation::SetFollowPaused {
                id: "f-1".into(),
                paused,
            })
        };
        assert!(toggle(true).run(&client, &s).unwrap().follows[0].paused);
        assert_eq!(toggle(false).run(&client, &s), Err(ERROR));
        assert!(Load.run(&client, &s).unwrap().follows[0].paused);
        assert_eq!(
            Update(Mutation::SetFollowPaused {
                id: "   ".into(),
                paused: true
            })
            .run(&client, &s),
            Err(ERROR)
        );

        let add = || Update(Mutation::AddFollow("document.created"));
        assert!(
            add()
                .run_verified(&client, &s, &|| true)
                .unwrap()
                .general("document.created")
                .unwrap()
                .paused
        );
        assert_eq!(add().run_verified(&client, &s, &|| false), Err(ERROR));
        assert_eq!(add().run_verified(&client, &s, &|| true), Err(ERROR));
        server.join().unwrap();
    }

    #[test]
    fn runtime_add_toggle_failure_recovery_escape_and_identity() {
        let (commands, jobs) = mpsc::channel();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("ws", "me", listener.local_addr().unwrap().port());
        let scoped = r#"{"id":"scoped","event":"document.created","objectId":"d","paused":false}"#;
        let all_doc = r#"{"id":"all","event":"document.created","objectId":null,"paused":false}"#;
        let all_paused = r#"{"id":"all","event":"document.created","objectId":null,"paused":true}"#;
        let wrap = |rows: &str| {
            format!(r#"{{"ok":true,"data":{{"user":{{"id":"me"}},"follows":[{rows}]}}}}"#)
        };
        let server = thread::spawn(move || {
            for (path, status, response) in [
                ("open_user", "200 OK", wrap(scoped)),
                ("open_user", "200 OK", wrap(scoped)),
                ("edit_user", "200 OK", r#"{"ok":true,"data":{}}"#.into()),
                ("open_user", "200 OK", wrap(&format!("{scoped},{all_doc}"))),
                ("edit_user", "200 OK", r#"{"ok":true,"data":{}}"#.into()),
                (
                    "open_user",
                    "200 OK",
                    wrap(&format!("{scoped},{all_paused}")),
                ),
                ("edit_user", "500 Internal Server Error", String::new()),
                (
                    "open_user",
                    "200 OK",
                    wrap(&format!("{scoped},{all_paused}")),
                ),
            ] {
                let (mut sock, _) = listener.accept().unwrap();
                let req = read_http(&mut sock);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{path} ")),
                    "{req}"
                );
                write_http(&mut sock, status, &response);
            }
        });
        let state = state_with(
            PathBuf::new(),
            Ok(session.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (850., 1300.), Env::new(false, 2.));
        let step = |rt: &mut Runtime<State>| {
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client(), &session, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1. / 60.);
        };
        let press_space = |rt: &mut Runtime<State>| {
            let space = KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            };
            rt.key(space.clone());
            rt.key_up(space);
            rt.frame(1. / 60.);
        };

        rt.update(|s, tx| s.open_follows(tx));
        rt.frame(1. / 60.);
        assert_eq!(focused_key(&rt).as_deref(), Some("follows-back"));
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_ne!(focused_key(&rt).as_deref(), Some("follows-refresh"));
        step(&mut rt);

        // Adding general follow beside a scoped follow sends once and moves focus to new row.
        let (x, y) = rt.find("follow-add-document.created").unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
        }
        step(&mut rt);
        assert!(jobs.try_recv().is_err());
        assert!(rt.find("follow-add-document.created").is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("follow-all"));
        for row in [
            "A document is created · All · Active",
            "A document is created · d · Active",
        ] {
            assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some(row)));
        }

        // Pause restores focus to the toggled follow; failed resume clears data; Refresh recovers.
        press_space(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("follows-back"));
        step(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("follow-all"));
        assert!(
            rt.state
                .navigation
                .follows
                .data
                .as_ref()
                .unwrap()
                .general("document.created")
                .unwrap()
                .paused
        );

        press_space(&mut rt);
        step(&mut rt);
        assert_eq!(rt.state.navigation.follows.notice, Some(ERROR));
        assert!(rt.state.navigation.follows.data.is_none());
        rt.update(|_, tx| tx.focus("follows-refresh", false));
        rt.frame(1. / 60.);
        press_space(&mut rt);
        step(&mut rt);
        assert!(rt.state.navigation.follows.notice.is_none());
        assert_eq!(focused_key(&rt).as_deref(), Some("follows-refresh"));
        server.join().unwrap();

        // Account change while pressing an add button closes without a request.
        rt.update(|_, tx| tx.focus("follow-add-document.changed", false));
        rt.frame(1. / 60.);
        rt.state.status = Ok(self::session("ws", "other", 1));
        press_space(&mut rt);
        assert!(jobs.try_recv().is_err());
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.follows.data.is_none());

        // Modified Escape does not close; bare Escape does and leaves no focus.
        rt.state.status = Ok(session);
        rt.update(|s, tx| s.open_follows(tx));
        rt.frame(1. / 60.);
        let _ = jobs.try_recv().unwrap();
        for (cmd, expected) in [(true, Destination::Follows), (false, Destination::Home)] {
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods {
                    cmd,
                    ..Default::default()
                },
            });
            rt.frame(1. / 60.);
            assert_eq!(rt.state.navigation.destination, expected);
        }
        assert_eq!(focused_key(&rt), None);
    }

    #[test]
    fn draft_preservation_stale_reply_and_identity_change_suspension() {
        let profile = std::env::temp_dir().join(format!("hi-follows-draft-{}", new_key().unwrap()));
        fs::create_dir(&profile).unwrap();
        let s1 = session("ws-1", "u-ada", 1);
        let s2 = session("ws-1", "u-other", 1);
        let scope = s1.scope("thread");
        scope
            .save(
                &profile,
                &Record {
                    text: "Saved draft".into(),
                    key: None,
                },
            )
            .unwrap();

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
        rt.update(|_, tx| tx.focus("message-draft", false));
        rt.frame(1. / 60.);
        rt.paste(" + unsaved");
        rt.frame(1. / 60.);
        let expected_draft = rt.state.composer.draft_text().to_owned();

        rt.update(|s, tx| s.open_follows(tx));
        rt.frame(1. / 60.);
        let Command::Screen(_, old_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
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
                text: expected_draft,
                key: None
            })
        );
        old_job(&client(), &s1, &|| true);
        assert!(rt.state.navigation.follows.data.is_none());

        // Another account: late reply is refused and screen is wiped.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = read_http(&mut socket);
            write_http(
                &mut socket,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"u-ada"},"follows":[]}}"#,
            );
        });
        let s1_http = session("ws-1", "u-ada", port);
        rt.state.status = Ok(s1_http.clone());
        rt.update(|s, tx| s.open_follows(tx));
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client(), &s1_http, &|| true);
        server.join().unwrap();
        rt.state.status = Ok(s2);
        rt.update(|s, tx| assert!(s.poll_follows(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.follows.data.is_none());

        // main::poll IDENTITY_CHANGED suspends the screen and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|s, tx| s.open_follows(tx));
        let _ = jobs.try_recv().unwrap();
        upd_tx.send((Err(IDENTITY_CHANGED), None, false)).unwrap();
        rt.update(|s, tx| assert!(crate::poll(s, 1. / 60., tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.follows.pending.is_none());
        assert!(rt.state.navigation.follows.data.is_none());
        assert!(rt.state.navigation.follows.notice.is_none());

        let _ = fs::remove_dir_all(profile);
    }
}
