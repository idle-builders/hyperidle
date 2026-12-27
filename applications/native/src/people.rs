#[path = "device.rs"]
mod device;
pub(crate) mod page;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the team page, Move here and your own page (10.3, 10.5, 10.6) use the rest"
    )
)]
pub(crate) mod words;
use crate::design::controls::{Css, button, input};
use crate::route::{Page, Route};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "People unavailable. Try again.";
const UNEXPECTED: &str = "Unexpected people response.";

#[derive(Debug, PartialEq)]
pub struct Person {
    id: String,
    name: String,
    agent: bool,
    teams: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Team {
    pub(crate) id: String,
    pub(crate) name: String,
    members: Vec<String>,
    pub(crate) current: bool,
    default_runner_id: Option<String>,
}

pub struct Browse(pub String);

impl Request for Browse {
    type Output = (Vec<Person>, Vec<Team>);

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let data = post(
            client,
            &session.link,
            "/api/actions/search_users",
            object([]),
        )
        .map_err(|_| UNAVAILABLE)?;
        let rows = data.as_array().ok_or(UNEXPECTED)?;
        let query = self.0.trim().to_lowercase();
        let mut seen = HashSet::new();
        let mut people = Vec::new();
        let mut teams: Vec<Team> = Vec::new();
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
            let mut person_teams = Vec::new();
            if let Some(ts) = row.get("teams").and_then(Value::as_array) {
                let mut user_teams = HashSet::new();
                for t in ts {
                    let Some(tid) = string(t, "id").filter(|id| !id.trim().is_empty()) else {
                        continue;
                    };
                    if !user_teams.insert(tid) {
                        continue;
                    }
                    person_teams.push(tid.to_owned());
                    let Some(tname) = string(t, "name").map(str::trim).filter(|n| !n.is_empty())
                    else {
                        continue;
                    };
                    if !query.is_empty() && !tname.to_lowercase().contains(&query) {
                        continue;
                    }
                    let runner = string(t, "defaultRunnerId")
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned);
                    if let Some(team) = teams.iter_mut().find(|team| team.id == tid) {
                        team.members.push(name.to_owned());
                        team.current |= id == session.user;
                        team.default_runner_id = team.default_runner_id.take().or(runner);
                    } else {
                        teams.push(Team {
                            id: tid.to_owned(),
                            name: tname.to_owned(),
                            members: vec![name.to_owned()],
                            current: id == session.user,
                            default_runner_id: runner,
                        });
                    }
                }
            }
            if query.is_empty() || name.to_lowercase().contains(&query) {
                people.push(Person {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    agent,
                    teams: person_teams,
                });
            }
        }
        teams.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok((people, teams))
    }
}

type Listed = (Vec<Person>, Vec<Team>);

#[derive(Default)]
pub struct Panel {
    device: device::Panel,
    pub(crate) settings: crate::settings::Panel,
    pub(crate) query: TextEdit,
    team_name: TextEdit,
    team_notice: Option<&'static str>,
    saving_team: Option<Pending<crate::teams::Outcome>>,
    browse: Option<Pending<Listed>>,
    /// The words the list was read for.
    asked: String,
    list_again: navigation::Again<Listed>,
    /// Who the team form and Runner and folders are about.
    selected: Option<String>,
    teams: Vec<Team>,
    rows: Vec<Person>,
    notice: Option<&'static str>,
    runner: Option<Pending<crate::defaults::RunnerUpdated>>,
    runner_notice: Option<&'static str>,
}

impl Panel {
    pub(crate) fn reread_list(&mut self) {
        self.list_again.ask();
    }

    pub(crate) fn select(&mut self, id: String) {
        self.team_name = TextEdit::default();
        self.team_notice = None;
        self.saving_team = None;
        self.device.reset();
        self.selected = Some(id);
    }

    fn selected_agent(&self) -> Option<&str> {
        let id = self.selected.as_deref()?;
        self.rows
            .iter()
            .any(|r| r.agent && r.id == id)
            .then_some(id)
    }
}

impl State {
    fn change_team(&mut self, add: bool) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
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
        if let (Some(user), Ok(session), Some(commands)) =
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
        self.navigation.people.runner = None;
        self.navigation.people.runner_notice = None;
        self.navigation.people.device.reset();
        self.navigation.people.browse = None;
        self.navigation.people.saving_team = None;
        self.navigation.people.team_name = TextEdit::default();
        self.navigation.people.team_notice = None;
        self.navigation.people.selected = None;
        self.navigation.people.teams.clear();
        self.navigation.people.rows.clear();
        self.navigation.people.notice = None;
        self.navigation.people.list_again = Default::default();
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            let asked = self.navigation.people.query.text.clone();
            self.navigation.people.asked.clone_from(&asked);
            self.navigation.people.browse = navigation::dispatch(commands, session, Browse(asked));
        }
        if self.navigation.people.browse.is_none() {
            self.navigation.people.notice = Some(UNAVAILABLE);
        }
    }

    fn people_ready(&mut self) -> bool {
        if self.navigation.destination != Destination::People {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return false;
        }
        true
    }

    fn set_default_runner(&mut self, person: String, team: String) {
        if !self.people_ready() || self.navigation.people.runner.is_some() {
            return;
        }
        let p = &mut self.navigation.people;
        p.runner_notice = None;
        p.runner = match (&self.status, &self.commands) {
            (Ok(s), Some(c)) => navigation::dispatch(c, s, crate::defaults::Set(person, team)),
            _ => None,
        };
        if p.runner.is_none() {
            p.runner_notice = Some(UNAVAILABLE);
        }
    }

    /// What changed elsewhere, taken in without touching forms or focus. A read that fails
    /// leaves what is shown.
    fn reread_shown_people(&mut self) -> bool {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let p = &mut self.navigation.people;
        let writing = p.saving_team.is_some() || p.runner.is_some() || p.settings.saving();
        if writing {
            return false;
        }
        let mut changed = false;
        if p.browse.is_none()
            && let Some(Ok((rows, teams))) = p
                .list_again
                .poll(commands, session, || Browse(p.asked.clone()))
        {
            changed = rows != p.rows || teams != p.teams;
            (p.rows, p.teams, p.notice) = (rows, teams, None);
        }
        changed
    }

    pub fn poll_people(&mut self) -> bool {
        if self.navigation.destination != Destination::People {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return true;
        }
        // Before any write settles: a re-read started before it must not overwrite its result.
        let p = &mut self.navigation.people;
        let writing = p.saving_team.is_some() || p.runner.is_some() || p.settings.saving();
        if writing || p.browse.is_some() {
            p.list_again.put_off();
        }
        let mut changed = self.poll_settings();
        if let Some(result) = Pending::poll(
            &mut self.navigation.people.saving_team,
            "Save uncertain. Reopen person before trying again.",
        ) {
            let panel = &mut self.navigation.people;
            panel.team_notice = Some(match result {
                Ok(crate::teams::Outcome::Confirmed) => {
                    panel.team_name = TextEdit::default();
                    panel.list_again.ask();
                    "Membership confirmed."
                }
                Ok(crate::teams::Outcome::Refused(msg)) => msg,
                Ok(crate::teams::Outcome::Unknown(msg)) | Err(msg) => msg,
            });
            changed = true;
        }
        let p = &mut self.navigation.people;
        if let Some(res) = Pending::poll(
            &mut p.runner,
            "Runner update uncertain. Search people to check current state.",
        ) {
            changed = true;
            match res {
                Ok(crate::defaults::RunnerUpdated(team, person)) => {
                    if let Some(t) = p.teams.iter_mut().find(|t| t.id == team) {
                        t.default_runner_id = Some(person);
                    }
                    p.runner_notice = Some("Default runner updated.");
                }
                Err(e) => p.runner_notice = Some(e),
            }
        }
        if let Some(result) = Pending::poll(&mut self.navigation.people.browse, UNAVAILABLE) {
            changed = true;
            match result {
                Ok((rows, teams)) => {
                    self.navigation.people.rows = rows;
                    self.navigation.people.teams = teams;
                    self.navigation.people.notice = None;
                }
                Err(e) => {
                    self.navigation.people.rows.clear();
                    self.navigation.people.teams.clear();
                    self.navigation.people.notice = Some(e);
                }
            }
        }
        changed |= self.reread_shown_people();
        let people = &mut self.navigation.people;
        let agent = people.selected_agent().map(str::to_owned);
        changed |= people.device.poll(agent.as_deref());
        changed
    }
}

pub fn view(state: &State, base: El) -> El {
    let panel = &state.navigation.people;
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    let mut rows = col().gap(7.).w_full().child(crate::settings::view(state));
    rows = rows.child(button("people-own-profile", "Edit your profile").on_press(
        |s: &mut State, _: &mut Tx| {
            if let Ok(session) = &s.status {
                s.edit_profile(Some(session.user.clone()), false);
            }
        },
    ));
    rows = rows.child(
        button("people-create-agent", "Create agent")
            .on_press(|s: &mut State, _: &mut Tx| s.edit_profile(None, true)),
    );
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
        rows = rows.child(text("Saving team membership…").color(muted));
    } else if let Some(message) = panel.team_notice {
        rows = rows.child(text(message).key("team-notice").color(muted).wrap());
    }
    if panel.runner.is_some() {
        rows = rows.child(text("Updating default runner…").color(muted));
    } else if let Some(m) = panel.runner_notice {
        rows = rows.child(text(m).key("people-runner-notice").color(muted).wrap());
    }
    for person in &panel.rows {
        let id = person.id.clone();
        rows = rows.child(
            button(
                format!("person-{}", person.id),
                &format!(
                    "{} · {}",
                    person.name,
                    if person.agent { "Agent" } else { "Person" }
                ),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.go(Route::person(&id), tx);
            }),
        );
        let id = person.id.clone();
        rows = rows.child(
            button(
                format!("team-of-{}", person.id),
                &format!("Teams of {}", person.name),
            )
            .on_press(move |s: &mut State, _: &mut Tx| s.navigation.people.select(id.clone())),
        );
    }
    for person in &panel.rows {
        if person.agent {
            let id = person.id.clone();
            rows = rows.child(
                button(
                    format!("edit-agent-{}", person.id),
                    &format!("Edit {}", person.name),
                )
                .on_press(move |s: &mut State, _: &mut Tx| s.edit_profile(Some(id.clone()), true)),
            );
        }
    }
    for team in panel.teams.iter().filter(|t| t.current) {
        for person in panel
            .rows
            .iter()
            .filter(|p| !p.agent && p.teams.contains(&team.id))
        {
            let (pid, tid) = (person.id.clone(), team.id.clone());
            let cur = team.default_runner_id.as_deref() == Some(person.id.as_str());
            let dis = panel.runner.is_some() || cur;
            rows = rows.child(
                button(
                    format!("runner-{tid}-{pid}"),
                    &format!("Use {} as {} runner", person.name, team.name),
                )
                .off(dis)
                .focusable(!dis)
                .on_press(move |s: &mut State| s.set_default_runner(pid.clone(), tid.clone())),
            );
        }
    }
    for team in &panel.teams {
        let mut label = format!("Team: {}\nMembers: {}", team.name, team.members.join(", "));
        if let Some(rid) = &team.default_runner_id {
            let name = panel
                .rows
                .iter()
                .find(|p| p.id == *rid)
                .map(|p| p.name.as_str())
                .unwrap_or(rid);
            label.push_str(&format!("\nDefault runner: {name}"));
        }
        let id = team.id.clone();
        let session = state.status.clone();
        let name = team.name.clone();
        rows = rows.child(
            button(
                format!("team-conversation-{}", team.id),
                &format!("Start a conversation in {name}"),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if s.status != session || !s.people_ready() {
                    return;
                }
                let page = Page::NewConversation {
                    team: Some(id.clone()),
                };
                s.go(page.into(), tx);
            }),
        );
        rows = rows.child(
            text(label)
                .key(format!("team-{}", team.id))
                .color(ink)
                .wrap(),
        );
    }
    let mut page = base
        .on_key_preview(|s: &mut State, event, tx| {
            if matches!(event.key, Key::Escape)
                && event.mods == Mods::default()
                && s.navigation.people.query.preedit().is_none()
                && !s.navigation.people.settings.has_preedit()
                && s.navigation.people.team_name.preedit().is_none()
            {
                if s.navigation.people.settings.is_open() {
                    s.close_settings(tx);
                } else {
                    s.close_screen(tx);
                }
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
                    input(&panel.query, "people-query", "Search people or teams")
                        .on_edit(|s: &mut State| &mut s.navigation.people.query)
                        .on_submit(|s: &mut State, tx: &mut Tx| {
                            tx.clear_text_selection();
                            s.search_people();
                        }),
                )
                .child(
                    button("people-search", "Search").on_press(|s: &mut State, tx: &mut Tx| {
                        tx.clear_text_selection();
                        s.search_people();
                    }),
                ),
        );
    if let Some(message) = panel.notice {
        page = page.child(text(message).color(muted).wrap());
        if panel.browse.is_none() {
            page = page.child(button("people-retry", "Retry").on_press(
                |s: &mut State, tx: &mut Tx| {
                    tx.clear_text_selection();
                    s.search_people();
                },
            ));
        }
    } else if panel.browse.is_some() {
        page = page.child(text("Loading people…").color(muted));
    } else if panel.rows.is_empty() && panel.teams.is_empty() {
        page = page.child(text("No people or teams found").color(muted));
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
        rt.update(|state, tx| state.open_people(tx));
        let _ = jobs.try_recv().unwrap();

        rt.state.navigation.people.selected = Some("ada".into());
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
        rt.update(|state, _| state.navigation.people.select("bob".into()));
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
        rt.update(|state, tx| state.open_people(tx));
        let _ = jobs.try_recv().unwrap();
        rt.state.navigation.people.selected = Some("mira".into());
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
        rt.update(|state, _| state.navigation.people.select("bob".into()));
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
    fn membership_controls_use_team_names() {
        let mut state = state_with(
            PathBuf::new(),
            Ok(session("w", "u", 1)),
            mpsc::channel().0,
            Default::default(),
        );
        state.navigation.people.selected = Some("ada".into());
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
        rt.update(|state, tx| state.open_people(tx));
        let _ = jobs.try_recv().unwrap();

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
        assert_eq!(rt.state.navigation.destination, Destination::People);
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
        assert_eq!(rt.state.navigation.destination, Destination::People);
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("settings-name"))
        );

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
        rt.update(|state, tx| state.open_people(tx));
        let _browse = jobs.try_recv().unwrap();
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

    #[test]
    fn a_team_is_listed_with_its_buttons() {
        let (commands, jobs) = mpsc::channel();
        let st = state_with(
            PathBuf::new(),
            Ok(session("w", "ada", 1)),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(st, crate::view, (720., 580.), Env::new(false, 2.));
        let has = |rt: &Runtime<State>, k| {
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };
        rt.update(|s, tx| s.open_people(tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.browse = None;
            p.rows = [("ada", "Ada", false), ("mira", "Mira", true)]
                .map(|(i, n, a)| Person {
                    teams: Default::default(),
                    id: i.into(),
                    name: n.into(),
                    agent: a,
                })
                .into();
            let team = Team {
                id: "t".into(),
                name: "Harbor Studio".into(),
                members: vec!["Ada".into(), "Mira".into()],
                current: true,
                default_runner_id: None,
            };
            p.teams.push(team);
            p.selected = Some("mira".into());
        });
        rt.frame(1. / 60.);
        let keys = ["team-conversation-t", "team-t", "team-add"];
        assert!(keys.iter().all(|&k| has(&rt, k)));
        // The old app has no button that starts a conversation with one person.
        assert!(!has(&rt, "person-conversation"));
    }

    #[test]
    fn a_teams_button_opens_its_new_conversation_and_blocks_stale_identity() {
        let (commands, jobs) = mpsc::channel();
        let st = state_with(
            PathBuf::new(),
            Ok(session("w", "ada", 1)),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(st, crate::view, (720., 580.), Env::new(false, 2.));
        let show = |rt: &mut Runtime<State>| {
            rt.update(|s, tx| {
                s.open_people(tx);
                let p = &mut s.navigation.people;
                p.browse = None;
                p.teams = [("t", true), ("other", false)]
                    .map(|(id, current)| Team {
                        id: id.into(),
                        name: id.into(),
                        members: vec!["Ada".into(), "Mira".into()],
                        current,
                        default_runner_id: None,
                    })
                    .into();
            });
            rt.frame(1. / 60.);
            while jobs.try_recv().is_ok() {}
        };
        let click = |rt: &mut Runtime<State>, key: &str| {
            let (x, y) = rt.find(key).expect(key);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
        };
        let team_of = |rt: &Runtime<State>| {
            let page = &rt.state.navigation.places.history.current().page;
            match page {
                Page::NewConversation { team } => team.clone(),
                _ => None,
            }
        };

        for team in ["t", "other"] {
            show(&mut rt);
            click(&mut rt, &format!("team-conversation-{team}"));
            assert!(rt.state.navigation.is_home() && rt.state.on_new_page());
            assert_eq!(team_of(&rt).as_deref(), Some(team));
        }

        // The account changes between the painted button and its press.
        let before = team_of(&rt);
        show(&mut rt);
        let (x, y) = rt.find("team-conversation-t").unwrap();
        rt.pointer_down(x, y);
        rt.state.status = Ok(session("w", "mira", 1));
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        assert_eq!(team_of(&rt), before);

        // Even once the new account has the same team on screen, the old press is dropped.
        show(&mut rt);
        let (x, y) = rt.find("team-conversation-t").unwrap();
        rt.pointer_down(x, y);
        rt.update(|s, tx| {
            let teams = std::mem::take(&mut s.navigation.people.teams);
            s.status = Ok(session("w", "ada", 1));
            s.open_people(tx);
            s.navigation.people.teams = teams;
        });
        while jobs.try_recv().is_ok() {}
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        assert_eq!(team_of(&rt), before);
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

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|el| el.focused && !el.exiting)
            .and_then(|el| el.key)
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
    fn directory_uses_authenticated_action_kind_contract_and_rejects_changed_identity() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let body = r#"{"ok":true,"data":[
                {"id":"ada","name":" Ada ","kind":"human","role":"member","status":"active","run":false,"teams":[{"id":"t-z","name":" Zeta "},{"id":"t-z","name":"Zeta"},{"id":"t-h","name":"Harbor Studio"}]},
                {"id":"ada","name":"Ada Dup","kind":"human","role":"member","status":"active","teams":[{"id":"t-h","name":"Harbor Studio"}]},
                {"id":"mira","name":"Mira","kind":"ai","role":"member","status":"active","run":false,"teams":[{"id":"t-h","name":"Harbor Studio"}]},
                {"id":"idle-bot","name":"Idle Bot","kind":"ai","role":"member","status":"inactive","teams":[]},
                {"id":"run-1","name":"Claude Run","kind":"ai","role":"member","status":"active","run":true,"teams":[{"id":"t-h","name":"Harbor Studio"}]},
                {"id":"ret-1","name":"Retired","kind":"ai","role":"member","status":"retired","teams":[{"id":"t-ret","name":"Retired Team"}]},
                {"id":"sys-1","name":"System","kind":"ai","role":"system","status":"active","teams":[{"id":"t-sys","name":"System Team"}]},
                {"id":"unk-1","name":"Unknown Kind","kind":"other","role":"member","status":"active"},
                {"id":"blank","name":"   ","kind":"human","role":"member","status":"active"}
            ]}"#;
            // 1. Blank query returns all people and sorted deduplicated teams.
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.starts_with("POST /api/actions/search_users "));
            assert!(request.to_lowercase().contains("x-api-key: secret"));
            assert!(request.ends_with("{}"), "{request}");
            write_http(&mut stream, "200 OK", body);

            // 2. Trimmed team query returns matching team with all non-retired members.
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.ends_with("{}"), "{request}");
            write_http(&mut stream, "200 OK", body);

            // 3. Non-array payload rejected.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "200 OK", r#"{"ok":true,"data":{}}"#);

            // 4. 401 surfaces unavailable error.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "401 Unauthorized", "");
        });

        let (commands, jobs) = mpsc::channel();
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let result = navigation::dispatch(&commands, &session, Browse("   ".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        let (people, teams) = result.recv().unwrap().unwrap();
        assert_eq!(
            people,
            vec![
                Person {
                    id: "ada".into(),
                    name: "Ada".into(),
                    agent: false,
                    teams: vec!["t-z".into(), "t-h".into()],
                },
                Person {
                    id: "mira".into(),
                    name: "Mira".into(),
                    agent: true,
                    teams: vec!["t-h".into()],
                },
                Person {
                    id: "idle-bot".into(),
                    name: "Idle Bot".into(),
                    agent: true,
                    teams: vec![],
                },
            ]
        );
        assert_eq!(
            teams,
            vec![
                Team {
                    id: "t-h".into(),
                    name: "Harbor Studio".into(),
                    members: vec!["Ada".into(), "Mira".into()],
                    current: true,
                    default_runner_id: None,
                },
                Team {
                    id: "t-z".into(),
                    name: "Zeta".into(),
                    members: vec!["Ada".into()],
                    current: true,
                    default_runner_id: None,
                },
            ]
        );

        // Trimmed team search matches Harbor Studio and does not duplicate Ada.
        let result =
            navigation::dispatch(&commands, &session, Browse("  harbor  ".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        let (people, teams) = result.recv().unwrap().unwrap();
        assert!(people.is_empty());
        assert_eq!(
            teams,
            vec![Team {
                id: "t-h".into(),
                name: "Harbor Studio".into(),
                members: vec!["Ada".into(), "Mira".into()],
                current: true,
                default_runner_id: None,
            }]
        );

        // Non-array payload rejected.
        let result = navigation::dispatch(&commands, &session, Browse("   ".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        assert_eq!(result.recv().unwrap(), Err(UNEXPECTED));

        // 401 surfaces unavailable error.
        let result = navigation::dispatch(&commands, &session, Browse("Ada".into())).unwrap();
        let Command::Screen(_, job) = jobs.recv().unwrap() else {
            panic!()
        };
        job(&client, &session, &|| true);
        assert_eq!(result.recv().unwrap(), Err(UNAVAILABLE));
        server.join().unwrap();

        // Unbound session is refused before dispatch.
        let unbound = session_with_user(&session, "");
        assert!(navigation::dispatch(&commands, &unbound, Browse("Ada".into())).is_none());

        // Pre-check failure skips execution.
        let result = navigation::dispatch(&commands, &session, Browse("Ada".into())).unwrap();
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

        let (status, ..) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s1 = status.expect("connected session");
        while wake_rx.try_recv().is_ok() {}
        let pending = navigation::dispatch(&cmd_tx, &s1, Browse(String::new())).unwrap();
        let (rows, _) = pending
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].agent && rows[1].agent);
        wake_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(search_hits.load(Ordering::SeqCst), 1);

        // Once the server identity changes, Screen refuses to hit search_users and worker reports IDENTITY_CHANGED.
        *user.lock().unwrap() = "u-other".into();
        let pending = navigation::dispatch(&cmd_tx, &s1, Browse("Ada".into())).unwrap();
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
        assert_eq!(rt.state.navigation.people.rows.len(), 1);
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

        // Ending IME preedit lets Escape close People and leave no focus.
        rt.ime(Ime::Commit("あ".into()));
        rt.frame(1. / 60.);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.browse.is_none());
        assert_eq!(focused_key(&rt), None);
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
        assert!(rt.state.navigation.people.browse.is_none());
        old_job(&Client::new(), &s1, &|| true);
        assert!(rt.state.navigation.people.rows.is_empty());
        assert!(rt.state.navigation.people.teams.is_empty());

        // main::poll status transition to IDENTITY_CHANGED suspends People and wipes state.
        let (upd_tx, upd_rx) = mpsc::channel();
        rt.state.status = Ok(s1);
        rt.state.updates = Some(upd_rx);
        rt.update(|state, tx| state.open_people(tx));
        rt.paste("Ada");
        upd_tx
            .send((Err(IDENTITY_CHANGED), None, false, None))
            .unwrap();
        rt.update(|state, tx| {
            assert!(crate::poll(state, 1. / 60., tx));
        });
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.navigation.people.query.text.is_empty());
        assert!(rt.state.navigation.people.browse.is_none());

        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn default_runner_ui_access_and_identity() {
        let (commands, jobs) = mpsc::channel();
        let state = state_with(
            PathBuf::new(),
            Ok(session("w", "ada", 1)),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| s.open_people(tx));
        let _ = jobs.try_recv().unwrap();
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", ln.local_addr().unwrap().port());
        let srv = thread::spawn(move || {
            let dir = r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","status":"active","teams":[{"id":"t-h","name":"Harbor","defaultRunnerId":"ada"}]},{"id":"bo","name":"Bo","kind":"human","status":"active","teams":[{"id":"t-h","name":"Harbor","defaultRunnerId":"ada"},{"id":"t-o","name":"Other","defaultRunnerId":"bo"}]},{"id":"mira","name":"Mira","kind":"ai","status":"active","teams":[{"id":"t-h","name":"Harbor"}]}]}"#;
            let u = r#"{"ok":true,"data":{"user":{"id":"bo","kind":"human","teams":[{"id":"t-h","name":"Harbor","defaultRunnerId":"bo"}]}}}"#;
            for (want, body) in [("{}", dir), (r#"{"id":"bo","defaultRunnerFor":"t-h"}"#, u)] {
                let (mut s, _) = ln.accept().unwrap();
                assert!(read_http_request(&mut s).ends_with(want));
                write_http(&mut s, "200 OK", body);
            }
        });
        let c =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let (rows, teams) = Browse(String::new()).run(&c, &http).unwrap();
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            (p.browse, p.rows, p.teams, p.selected) = (None, rows, teams, Some("mira".into()));
        });
        rt.frame(1. / 60.);
        let has = |r: &Runtime<State>, k| {
            r.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };
        assert!(
            has(&rt, "runner-t-h-bo")
                && !has(&rt, "runner-t-h-mira")
                && !has(&rt, "runner-t-o-bo")
                && has(&rt, "device-refresh")
        );

        rt.update(|s, _| s.set_default_runner("bo".into(), "t-h".into()));
        let Command::Screen(_, j) = jobs.try_recv().unwrap() else {
            panic!()
        };
        j(&c, &http, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        assert_eq!(
            rt.state.navigation.people.teams[0]
                .default_runner_id
                .as_deref(),
            Some("bo")
        );

        srv.join().unwrap();

        rt.state.status = Ok(session("w", "other", 1));
        rt.update(|s, _| s.set_default_runner("bo".into(), "t-h".into()));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());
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
            ("open_user", "200 OK", MIRA, vec![]),
        ];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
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
            click(rt, "people-create-agent");
            assert!(says(rt, "Team: Default team") && says(rt, "Works for the team"));
            rt.update(|s, _| s.navigation.people.settings.name.text = "Mira".into());
        };
        rt.update(|s, tx| s.open_people(tx));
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
        assert!(says(&rt, "Saved. Close to return to People."));

        // A new form starts from the default; an existing agent has no such choices.
        click(&mut rt, "settings-close");
        new_agent(&mut rt);
        assert!(shown(&rt, "settings-team-t-o").is_none());
        while jobs.try_recv().is_ok() {}
        rt.update(|s, _| s.edit_profile(Some("mira".into()), true));
        answer(&mut rt);
        assert!(shown(&rt, "settings-save").is_some());
        assert!(shown(&rt, "settings-teams").is_none() && shown(&rt, "settings-owner").is_none());
        server.join().unwrap();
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
