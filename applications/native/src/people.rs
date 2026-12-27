//! Today's interim forms, until the edit dialogs (10.4) and the Folders box (10.5): edit a person
//! or an agent, add one, change who is in a team, and Runner and folders.

#[path = "device.rs"]
mod device;
pub(crate) mod page;
pub(crate) mod team;
pub(crate) mod words;

use crate::design::controls::{button, input};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{note, object, post, string},
};
use rune::{El, Key, Mods, ScrollSpec, TextEdit, Tx, col};
use rune_http::Client;
use rune_json::Value;

const UNAVAILABLE: &str = "People unavailable. Try again.";
const UNEXPECTED: &str = "Unexpected people response.";

/// A team someone is in, and whether you are.
#[derive(Debug, PartialEq)]
pub struct Team {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) current: bool,
}

/// The teams of everyone who is listed, by name.
pub struct Teams;

impl Request for Teams {
    type Output = Vec<Team>;

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let data = post(
            client,
            &session.link,
            "/api/actions/search_users",
            object([]),
        )
        .map_err(|_| UNAVAILABLE)?;
        let mut teams: Vec<Team> = Vec::new();
        for row in data.as_array().ok_or(UNEXPECTED)? {
            if string(row, "role") == Some("system")
                || string(row, "status") == Some("retired")
                || row.get("run").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let yours = string(row, "id") == Some(&session.user);
            for t in row
                .get("teams")
                .and_then(Value::as_array)
                .unwrap_or_default()
            {
                let filled = |field| string(t, field).map(str::trim).filter(|v| !v.is_empty());
                let (Some(id), Some(name)) = (filled("id"), filled("name")) else {
                    continue;
                };
                match teams.iter_mut().find(|team| team.id == id) {
                    Some(team) => team.current |= yours,
                    None => teams.push(Team {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        current: yours,
                    }),
                }
            }
        }
        teams.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(teams)
    }
}

#[derive(Default)]
pub struct Panel {
    device: device::Panel,
    pub(crate) settings: crate::settings::Panel,
    /// Who the team form and Runner and folders are about, and whether that is an agent.
    selected: Option<(String, bool)>,
    team_name: TextEdit,
    team_notice: Option<&'static str>,
    saving_team: Option<Pending<crate::teams::Outcome>>,
    listing: Option<Pending<Vec<Team>>>,
    teams: Vec<Team>,
}

impl Panel {
    #[cfg(test)]
    pub(crate) fn select(&mut self, id: String, agent: bool) {
        self.team_name = TextEdit::default();
        self.team_notice = None;
        self.saving_team = None;
        self.device.reset();
        self.selected = Some((id, agent));
    }

    fn selected_agent(&self) -> Option<&str> {
        let (id, agent) = self.selected.as_ref()?;
        agent.then_some(id)
    }
}

impl State {
    /// Opens the forms over the page, about `selected` or about nobody.
    pub(crate) fn open_forms(&mut self, selected: Option<(String, bool)>, tx: &mut Tx) {
        if !self.open_destination(Destination::Forms, "people-back", tx) {
            return;
        }
        self.navigation.people.selected = selected;
        if self.navigation.people.selected.is_some() {
            self.read_teams();
        }
    }

    fn read_teams(&mut self) {
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            self.navigation.people.listing = navigation::dispatch(commands, session, Teams);
        }
    }

    fn forms_ready(&mut self) -> bool {
        if self.navigation.destination != Destination::Forms {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return false;
        }
        true
    }

    fn change_team(&mut self, add: bool) {
        if !self.forms_ready() {
            return;
        }
        let panel = &mut self.navigation.people;
        if panel.saving_team.is_some() || panel.team_name.preedit().is_some() {
            return;
        }
        if panel.team_name.text.trim().is_empty() {
            panel.team_notice = Some("Enter a team name");
            return;
        }
        if let (Some((user, _)), Ok(session), Some(commands)) =
            (&panel.selected, &self.status, &self.commands)
        {
            panel.saving_team = navigation::dispatch(
                commands,
                session,
                crate::teams::Change {
                    user: user.clone(),
                    team: panel.team_name.text.clone(),
                    add,
                },
            );
            if panel.saving_team.is_some() {
                panel.team_notice = None;
            } else {
                panel.team_notice = Some(UNAVAILABLE);
            }
        }
    }

    pub(crate) fn poll_forms(&mut self, tx: &mut Tx) -> bool {
        if !self.forms_ready() {
            return true;
        }
        let mut changed = self.poll_settings(tx);
        if self.navigation.destination != Destination::Forms {
            return true;
        }
        if let Some(result) = Pending::poll(
            &mut self.navigation.people.saving_team,
            "Save uncertain. Reopen person before trying again.",
        ) {
            let panel = &mut self.navigation.people;
            panel.team_notice = Some(match result {
                Ok(crate::teams::Outcome::Confirmed) => {
                    panel.team_name = TextEdit::default();
                    "Membership confirmed."
                }
                Ok(crate::teams::Outcome::Refused(msg)) => msg,
                Ok(crate::teams::Outcome::Unknown(msg)) | Err(msg) => msg,
            });
            if panel.team_notice == Some("Membership confirmed.") {
                self.read_teams();
            }
            changed = true;
        }
        let panel = &mut self.navigation.people;
        if let Some(Ok(teams)) = Pending::poll(&mut panel.listing, UNAVAILABLE) {
            panel.teams = teams;
            changed = true;
        }
        let agent = panel.selected_agent().map(str::to_owned);
        changed |= panel.device.poll(agent.as_deref());
        changed
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.people;
    let mut rows = col().gap(7.).w_full().child(crate::settings::view(state));
    if panel.selected_agent().is_some() {
        rows = rows.child(device::view(&panel.device));
    }
    if panel.selected.is_some() && panel.saving_team.is_none() {
        rows = rows
            .child(
                input(&panel.team_name, "team-name", "Team name (new or existing)")
                    .on_edit(|s: &mut State| &mut s.navigation.people.team_name),
            )
            .child(
                button("team-add", "Add to team / Create team")
                    .on_press(|s: &mut State, _: &mut Tx| s.change_team(true)),
            )
            .child(
                button("team-remove", "Remove from team")
                    .on_press(|s: &mut State, _: &mut Tx| s.change_team(false)),
            );
        for team in &panel.teams {
            let name = team.name.clone();
            rows = rows.child(
                button(format!("choose-team-{}", team.id), &team.name).on_press(
                    move |s: &mut State, _: &mut Tx| {
                        s.navigation.people.team_name = TextEdit::new(name.clone());
                        s.navigation.people.team_notice = None;
                    },
                ),
            );
        }
    }
    if panel.saving_team.is_some() {
        rows = rows.child(note("Saving team membership…"));
    } else if let Some(message) = panel.team_notice {
        rows = rows.child(note(message).key("team-notice").wrap());
    }
    base.on_key_preview(|s: &mut State, event, tx| {
        let writing = s.navigation.people.settings.has_preedit()
            || s.navigation.people.team_name.preedit().is_some();
        let out = matches!(event.key, Key::Escape) && event.mods == Mods::default() && !writing;
        if out {
            s.close_screen(tx);
        }
        out
    })
    .child(button("people-back", "Back").on_press(State::close_screen))
    .child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(rows),
    )
}

#[cfg(test)]
pub(crate) mod tests {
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

    #[test]
    fn teams_server_invariants_agent_single_team_global_last_and_no_rename() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            // 1. Agent add replaces single team (avoids 422 agent_one_team) and never sends name.
            for n in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                if n == 1 {
                    assert!(req.contains("/api/actions/edit_user"), "{req}");
                    assert!(req.contains("\"teams\":[\"New\"]"), "{req}");
                    assert!(!req.contains("\"Other\""), "{req}");
                    assert!(!req.contains("\"name\""), "{req}");
                    write_http(
                        &mut stream,
                        "200 OK",
                        r#"{"ok":true,"data":{"user":{"id":"mira"}}}"#,
                    );
                } else {
                    let body = if n == 0 {
                        r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","status":"active","role":"agent","teams":[{"id":"t1","name":"Other"}]}}}"#
                    } else {
                        r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","status":"active","role":"agent","teams":[{"id":"t2","name":"New"}]}}}"#
                    };
                    write_http(&mut stream, "200 OK", body);
                }
            }
            // 2. Agent remove, human global-team remove, human last-team remove, retired user:
            // each must fail after open_user WITHOUT calling edit_user.
            for body in [
                r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","status":"active","role":"agent","teams":[{"id":"t1","name":"Other"}]}}}"#,
                r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","status":"active","role":"member","teams":[{"id":"t1","name":"Global","isGlobal":true},{"id":"t2","name":"Ops","isGlobal":false}]}}}"#,
                r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","status":"active","role":"member","teams":[{"id":"t2","name":"Ops","isGlobal":false}]}}}"#,
                r#"{"ok":true,"data":{"user":{"id":"old","kind":"ai","status":"retired","role":"agent","teams":[{"id":"t1","name":"Other"}]}}}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.contains("/api/actions/open_user"), "{req}");
                write_http(&mut stream, "200 OK", body);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let s = session("w", "u", port);
        assert_eq!(
            crate::teams::Change {
                user: "mira".into(),
                team: "New".into(),
                add: true,
            }
            .run(&client, &s),
            Ok(crate::teams::Outcome::Confirmed)
        );
        for change in [
            crate::teams::Change {
                user: "mira".into(),
                team: "Other".into(),
                add: false,
            },
            crate::teams::Change {
                user: "ada".into(),
                team: "Global".into(),
                add: false,
            },
            crate::teams::Change {
                user: "ada".into(),
                team: "Ops".into(),
                add: false,
            },
            crate::teams::Change {
                user: "old".into(),
                team: "New".into(),
                add: true,
            },
        ] {
            assert!(matches!(
                change.run(&client, &s),
                Ok(crate::teams::Outcome::Refused(_))
            ));
        }
        server.join().unwrap();
    }

    #[test]
    fn teams_refusal_keeps_the_form_and_escape_respects_ime() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.update(|state, tx| state.open_forms(None, tx));

        rt.state.navigation.people.select("ada".into(), false);
        rt.frame(1. / 60.);

        // Empty team name must refuse locally without dispatching.
        rt.update(|state, _| state.change_team(true));
        assert!(jobs.try_recv().is_err());

        // IME preedit in team-name must block Escape from closing details.
        rt.update(|_, tx| tx.focus("team-name", false));
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("de".into(), None, Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.selected.is_some());

        // Another person's form does not take the typed team name over.
        rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        rt.state.navigation.people.team_name = TextEdit::new("SecretTeam");
        rt.update(|state, _| state.navigation.people.select("bob".into(), false));
        assert!(rt.state.navigation.people.team_name.text.is_empty());

        // A refusal and an unknown outcome both say so and keep the form.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s_http = session("ws-1", "u-ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (edit_status, edit_body) in [
                (
                    "422 Unprocessable Content",
                    r#"{"ok":false,"problems":[{"code":"agent_team_not_owners"}]}"#,
                ),
                ("500 Internal Server Error", ""),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(
                    &mut stream,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","status":"active","role":"agent","teams":[{"id":"t1","name":"Other"}]}}}"#,
                );
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, edit_status, edit_body);
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        rt.state.status = Ok(s_http.clone());
        rt.update(|state, tx| state.open_forms(None, tx));
        rt.state.navigation.people.select("mira".into(), true);
        rt.state.navigation.people.team_name = TextEdit::new("Foreign");

        rt.update(|state, _| state.change_team(true));
        let Command::Screen(_, refused_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refused_job(&client, &s_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("team-add"))
        );
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("team-notice"))
        );

        rt.update(|state, _| state.change_team(true));
        let Command::Screen(_, unknown_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        unknown_job(&client, &s_http, &|| true);
        server.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("team-notice"))
        );

        // A reply for the person you left is dropped.
        rt.state.navigation.people.team_name = TextEdit::new("Design");
        rt.update(|state, _| state.change_team(true));
        let Command::Screen(_, stale_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|state, _| state.navigation.people.select("bob".into(), false));
        stale_job(&client, &s_http, &|| false);
        rt.update(|state, tx| assert!(!state.poll_screen(tx)));
    }

    #[test]
    fn membership_write_preserves_other_teams_and_confirms_with_fresh_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for n in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                if n == 1 {
                    assert!(request.contains("/api/actions/edit_user"));
                    assert!(request.contains("Other"));
                    assert!(request.contains("New"));
                    write_http(&mut stream, "200 OK", r#"{"ok":true,"data":{}}"#);
                } else {
                    assert!(request.contains("/api/actions/open_user"));
                    let body = if n == 0 {
                        r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","teams":[{"name":"Other"}]}}}"#
                    } else {
                        r#"{"ok":true,"data":{"user":{"id":"ada","kind":"human","teams":[{"name":"Other"},{"name":"New"}]}}}"#
                    };
                    write_http(&mut stream, "200 OK", body);
                }
            }
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        assert_eq!(
            crate::teams::Change {
                user: "ada".into(),
                team: "New".into(),
                add: true
            }
            .run(&client, &session("w", "u", port))
            .unwrap(),
            crate::teams::Outcome::Confirmed
        );
        server.join().unwrap();
    }

    #[test]
    fn the_team_form_is_about_the_person_it_was_opened_for() {
        let mut state = state_with(
            PathBuf::new(),
            Ok(session("w", "u", 1)),
            mpsc::channel().0,
            Default::default(),
        );
        state.navigation.people.select("ada".into(), false);
        let mut rt = Runtime::new(
            state,
            |s, _| view(s, col()),
            (720., 580.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        for key in ["team-name", "team-add", "team-remove"] {
            assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some(key)));
        }
    }

    #[test]
    fn settings_failed_load_hides_fields_and_escape_respects_ime_and_editor() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 900.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.update(|state, tx| state.open_forms(None, tx));

        // Failed profile load must not render editable form inputs.
        rt.update(|state, _| state.edit_profile(Some("other-agent".into()), true));
        let Command::Screen(_, load_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        load_job(&client, &s1, &|| false);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("settings-name"))
        );

        // Open new-agent editor: IME preedit in settings-name must block Escape,
        // and plain Escape must close the settings editor without closing People.
        rt.update(|state, _| state.edit_profile(None, true));
        rt.frame(1. / 60.);
        rt.update(|_, tx| tx.focus("settings-name", false));
        rt.frame(1. / 60.);
        rt.ime(Ime::Preedit("mi".into(), None, Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Forms);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("settings-name"))
        );

        rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);

        // Definite refusal (422) unlocks editor for retry; unknown write (500) keeps draft & lock.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s_http = session("ws-1", "u-ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (status, body) in [
                (
                    "422 Unprocessable Content",
                    r#"{"ok":false,"problems":[{"code":"own_profile_only"}]}"#,
                ),
                ("500 Internal Server Error", ""),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, status, body);
            }
        });
        while jobs.try_recv().is_ok() {}
        rt.state.status = Ok(s_http.clone());
        rt.update(|state, tx| state.open_forms(None, tx));
        rt.state.navigation.people.settings = crate::settings::Panel::new_agent();
        rt.state.navigation.people.settings.name.text = "Mira".into();
        // Edit existing agent path by setting loaded via edit_profile + save via mock edit:
        rt.update(|state, _| state.edit_profile(Some("u-ada".into()), false));
        let Command::Screen(_, stale_load) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|state, _| state.edit_profile(Some("agent-1".into()), true));
        let Command::Screen(_, agent_load) = jobs.try_recv().unwrap() else {
            panic!()
        };
        // Stale load is discarded without touching the active editor.
        stale_load(&client, &s_http, &|| false);
        rt.update(|state, tx| assert!(!state.poll_screen(tx)));

        // Load a paused agent, then test 422 refusal vs 500 unknown save.
        let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let s_load = session("ws-1", "u-ada", l2.local_addr().unwrap().port());
        let srv_load = thread::spawn(move || {
            let (mut stream, _) = l2.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"agent-1","kind":"ai","name":"Mira","role":"Writer","status":"inactive","what":"Drafts","discipline":"writing"}}}"#,
            );
        });
        agent_load(&client, &s_load, &|| true);
        srv_load.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("settings-save"))
        );

        rt.update(|state, _| state.save_settings_for_test(Some("active")));
        let Command::Screen(_, refused_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refused_job(&client, &s_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("settings-save"))
        );

        rt.update(|state, _| state.save_settings_for_test(Some("active")));
        let Command::Screen(_, unknown_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        unknown_job(&client, &s_http, &|| true);
        server.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.people.settings.name.text, "Mira");
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("settings-save"))
        );
    }

    #[test]
    fn agent_editor_renders_name_and_save_controls() {
        let mut state = state_with(
            PathBuf::new(),
            Ok(session("w", "u", 1)),
            mpsc::channel().0,
            Default::default(),
        );
        state.navigation.people.settings = crate::settings::Panel::new_agent();
        state.navigation.people.settings.name.text = "Mira".into();
        let mut rt = Runtime::new(
            state,
            |s, _| view(s, col()),
            (720., 900.),
            Env::new(false, 2.),
        );
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("settings-save"))
        );
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("settings-name"))
        );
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
    fn teams_are_read_with_the_key_and_a_changed_identity_drops_the_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let body = r#"{"ok":true,"data":[
                {"id":"ada","name":"Ada","kind":"human","teams":[{"id":"t-z","name":" Zeta "},{"id":"t-h","name":"Harbor Studio"}]},
                {"id":"mira","name":"Mira","kind":"ai","teams":[{"id":"t-h","name":"Harbor Studio"},{"id":"t-o","name":"Ops"}]},
                {"id":"ret-1","name":"Retired","kind":"ai","status":"retired","teams":[{"id":"t-ret","name":"Retired Team"}]},
                {"id":"sys-1","name":"System","kind":"ai","role":"system","teams":[{"id":"t-sys","name":"System Team"}]}
            ]}"#;
            for reply in [("200 OK", body), ("200 OK", r#"{"ok":true,"data":{}}"#)] {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                assert!(request.starts_with("POST /api/actions/search_users "));
                assert!(request.to_lowercase().contains("x-api-key: secret"));
                write_http(&mut stream, reply.0, reply.1);
            }
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "401 Unauthorized", "");
        });
        let (commands, jobs) = mpsc::channel();
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let run = || {
            let result = navigation::dispatch(&commands, &session, Teams).unwrap();
            let Command::Screen(_, job) = jobs.recv().unwrap() else {
                panic!()
            };
            job(&client, &session, &|| true);
            result.recv().unwrap()
        };
        let team = |id: &str, name: &str, current| Team {
            id: id.into(),
            name: name.into(),
            current,
        };
        assert_eq!(
            run(),
            Ok(vec![
                team("t-h", "Harbor Studio", true),
                team("t-o", "Ops", false),
                team("t-z", "Zeta", true),
            ])
        );
        assert_eq!(run(), Err(UNEXPECTED));
        assert_eq!(run(), Err(UNAVAILABLE));
        server.join().unwrap();

        // Unbound session is refused before dispatch.
        let unbound = session_with_user(&session, "");
        assert!(navigation::dispatch(&commands, &unbound, Teams).is_none());

        // Pre-check failure skips execution.
        let result = navigation::dispatch(&commands, &session, Teams).unwrap();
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
        let pending = navigation::dispatch(&cmd_tx, &s1, Teams).unwrap();
        let rows = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), 1);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);

        // Once the server identity changes, Screen refuses to hit search_users and worker reports IDENTITY_CHANGED.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &s1, Teams).unwrap();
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
        rt.update(|state, tx| state.open_forms(Some(("ada".into(), false)), tx));
        let Command::Screen(_, old_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.state.status = Ok(s2.clone());
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.listing.is_none());
        old_job(&Client::new(), &s1, &|| true);
        assert!(rt.state.navigation.people.teams.is_empty());

        // main::poll status transition to IDENTITY_CHANGED suspends People and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|state, tx| state.open_forms(Some(("ada".into(), false)), tx));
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

    /// The routine editor for Mira, as the button on her page opens it.
    /// `replies` answer in order: action, end of the expected request, status, body.
    #[allow(clippy::type_complexity)]
    fn agent_routine(
        replies: Vec<(&'static str, String, &'static str, String)>,
    ) -> (
        Runtime<State>,
        impl Fn(&mut Runtime<State>),
        thread::JoinHandle<()>,
    ) {
        const PEOPLE: &str = r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","status":"active","teams":[{"id":"t-a","name":"Alpha"},{"id":"t-h","name":"Harbor"}]},{"id":"mira","name":"Mira","kind":"ai","status":"active","teams":[{"id":"t-h","name":"Harbor"}]}]}"#;
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", ln.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (action, want, status, body) in replies {
                let (mut stream, _) = ln.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{action} "))
                        && req.ends_with(&want),
                    "wanted {action} {want}, got {req}"
                );
                let body = if body == "PEOPLE" { PEOPLE } else { &body };
                write_http(&mut stream, status, body);
            }
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            PathBuf::new(),
            Ok(http.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 8000.), Env::new(false, 2.));
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let answer = move |rt: &mut Runtime<State>| {
            let Ok(Command::Screen(_, job)) = jobs.try_recv() else {
                panic!("nothing was sent")
            };
            job(&client, &http, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1.);
        };
        rt.update(|s, tx| s.new_agent_routine("mira".into(), vec!["t-h".into()], tx));
        rt.frame(1.);
        (rt, answer, server)
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        rt.frame(1.);
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} is not on screen"))
            .rect;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        rt.frame(1.);
    }

    fn shown(rt: &Runtime<State>, key: &str) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .and_then(|e| e.label.or(e.text))
    }

    #[test]
    fn new_agent_team_and_owner_clicks_reach_the_server_and_drop_stale_choices() {
        const JOINED: &str = r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","teams":[{"id":"t-s","name":"Studio"}]},{"id":"bob","name":"Bob","kind":"human","teams":[{"id":"t-o","name":"Other"},{"id":"t-s","name":"Studio"}]}]}"#;
        const LEFT: &str = r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","teams":[{"id":"t-o","name":"Other"}]},{"id":"bob","name":"Bob","kind":"human","teams":[{"id":"t-s","name":"Studio"}]}]}"#;
        const MADE: &str =
            r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","status":"active"}}}"#;
        const MIRA: &str = r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","name":"Mira","role":"agent","status":"active","ownerUserId":"ada"}}}"#;
        let script = [
            ("search_users", "200 OK", JOINED, vec![]),
            // A failed recheck, then a recheck that finds Ada has left the team: nothing is created.
            ("search_users", "500 Internal Server Error", "", vec![]),
            ("search_users", "200 OK", LEFT, vec![]),
            ("search_users", "200 OK", LEFT, vec![]),
            ("search_users", "200 OK", LEFT, vec![]),
            (
                "edit_user",
                "200 OK",
                MADE,
                vec![
                    r#""kind":"ai""#,
                    r#""teams":["Other"]"#,
                    r#""ownerUserId":"ada""#,
                    r#""identity":"""#,
                ],
            ),
        ];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", listener.local_addr().unwrap().port());
        thread::spawn(move || {
            for (action, status, reply, wants) in script {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{action} ")),
                    "wanted {action}, got {req}"
                );
                for want in wants {
                    assert!(req.contains(want), "wanted {want}, got {req}");
                }
                write_http(&mut stream, status, reply);
            }
            // Then the new page's own reads and the next profile, in any order.
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let req = read_http_request(&mut stream);
                let reply = if req.starts_with("POST /api/actions/open_user ") {
                    MIRA
                } else {
                    r#"{"ok":true,"data":[]}"#
                };
                write_http(&mut stream, "200 OK", reply);
            }
        });
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            PathBuf::new(),
            Ok(http.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 8000.), Env::new(false, 2.));
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let answer = |rt: &mut Runtime<State>| {
            let Ok(Command::Screen(_, job)) = jobs.try_recv() else {
                panic!("nothing was sent")
            };
            job(&client, &http, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1.);
        };
        let says = |rt: &Runtime<State>, words: &str| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.text.as_deref() == Some(words))
        };
        let new_agent = |rt: &mut Runtime<State>| {
            rt.update(|s, _| s.edit_profile(None, true));
            rt.frame(1.);
            assert!(says(rt, "Team: Default team") && says(rt, "Works for the team"));
            rt.update(|s, _| s.navigation.people.settings.name.text = "Mira".into());
        };
        rt.update(|s, tx| s.open_forms(None, tx));
        new_agent(&mut rt);
        click(&mut rt, "settings-owner");
        assert!(says(&rt, "Works for you"));

        while jobs.try_recv().is_ok() {}
        click(&mut rt, "settings-teams");
        assert!(shown(&rt, "settings-save").is_none());
        answer(&mut rt);

        // Only a team Ada is in can hold an agent of Ada's.
        click(&mut rt, "settings-team-t-o");
        assert!(says(&rt, "Team: Other") && says(&rt, "Works for the team"));
        assert!(shown(&rt, "settings-owner").is_none());
        click(&mut rt, "settings-team-t-s");
        click(&mut rt, "settings-owner");
        assert!(says(&rt, "Team: Studio") && says(&rt, "Works for you"));

        // Nothing was sent for creation, so the draft stays open for another try.
        click(&mut rt, "settings-save");
        answer(&mut rt);
        assert!(says(&rt, "Workspace unavailable. Try again."));

        // A team that changed is refused, and its old choices are gone.
        click(&mut rt, "settings-save");
        answer(&mut rt);
        assert!(says(&rt, "Team changed. Choose team again."));
        assert!(shown(&rt, "settings-team-t-s").is_none());
        click(&mut rt, "settings-teams");
        answer(&mut rt);
        assert!(says(&rt, "Team: Studio") && says(&rt, "Works for the team"));
        assert!(shown(&rt, "settings-owner").is_none());

        click(&mut rt, "settings-team-t-o");
        click(&mut rt, "settings-owner");
        click(&mut rt, "settings-save");
        answer(&mut rt);
        // A new agent's page opens, as after the old dialog.
        assert_eq!(
            rt.state.navigation.places.history.current().to_string(),
            "/people/mira"
        );

        // A new form starts from the default; an existing agent has no such choices.
        while jobs.try_recv().is_ok() {}
        rt.update(|s, tx| s.open_forms(None, tx));
        new_agent(&mut rt);
        assert!(shown(&rt, "settings-team-t-o").is_none());
        while jobs.try_recv().is_ok() {}
        rt.update(|s, _| s.edit_profile(Some("mira".into()), true));
        answer(&mut rt);
        assert!(shown(&rt, "settings-save").is_some());
        assert!(shown(&rt, "settings-teams").is_none() && shown(&rt, "settings-owner").is_none());
    }

    #[test]
    fn an_agents_routine_is_made_scheduled_or_on_an_event_in_the_shared_team() {
        for (trigger, sent) in [
            (3, r#""schedule":"0 9 * * *""#),
            (5, r#""event":"thread.message""#),
        ] {
            let step =
                format!(r#""who":{{"type":"agent","agentId":"mira"}},"prompt":"Check",{sent}"#);
            let (mut rt, answer, server) = agent_routine(vec![
                ("search_users", "{}".into(), "200 OK", "PEOPLE".into()),
                (
                    "edit_workflow",
                    format!(r#"{{"add":[{{"name":"Plan","steps":[{{{step}}}],"teamId":"t-h"}}]}}"#),
                    "200 OK",
                    format!(
                        r#"{{"ok":true,"data":[{{"id":"w2","teamId":"t-h","name":"Plan","paused":false,"steps":[{{"id":"s2",{step}}}]}}]}}"#
                    ),
                ),
            ]);
            answer(&mut rt);
            assert_eq!(
                shown(&rt, "author-team-t-h").as_deref(),
                Some("Team: ✓ Harbor")
            );
            assert_eq!(
                shown(&rt, "author-team-t-a").as_deref(),
                Some("Team: Alpha")
            );
            assert_eq!(
                shown(&rt, "author-who-mira").as_deref(),
                Some("Agent: ✓ Mira")
            );
            assert_eq!(shown(&rt, "trigger-3").as_deref(), Some("✓ Schedule"));
            click(&mut rt, "workflow-name");
            rt.paste("Plan");
            click(&mut rt, "workflow-prompt");
            rt.paste("Check");
            if trigger == 3 {
                click(&mut rt, "workflow-schedule");
                rt.paste("0 9 * * *");
            } else {
                click(&mut rt, &format!("trigger-{trigger}"));
            }
            click(&mut rt, "workflow-save");
            answer(&mut rt);
            server.join().unwrap();
            assert!(shown(&rt, "workflow-edit-w2").is_some());
            assert_eq!(
                shown(&rt, "workflows-status").as_deref(),
                Some("Other workflows are not loaded. Refresh to see them.")
            );
        }
    }

    #[test]
    fn new_agent_routine_cannot_be_saved_when_people_do_not_load() {
        let (mut rt, answer, server) = agent_routine(vec![(
            "search_users",
            "{}".into(),
            "500 Internal Server Error",
            String::new(),
        )]);
        answer(&mut rt);
        server.join().unwrap();
        assert_eq!(
            shown(&rt, "workflow-author-notice").as_deref(),
            Some("Teams and people unavailable. Close and reopen to try again.")
        );
        click(&mut rt, "workflow-save");
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Saving workflow…"))
        );
    }
}
