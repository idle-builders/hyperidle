#[path = "device.rs"]
mod device;
#[path = "profiles.rs"]
mod profiles;
use crate::design::controls::{Css, accent, button, input};
use crate::route::{Page, Route};
use crate::{
    State,
    app::Session,
    navigation::{self, Destination, Pending, Request},
    reader::{Failure, object, post, string},
};
use rune::{Color, El, Key, Mods, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text};
use rune_http::Client;
use rune_json::Value;
use std::collections::HashSet;

const INK: u32 = 0x282622;
const MUTED: u32 = 0x655e53;
const UNAVAILABLE: &str = "People unavailable. Try again.";
const PERSON_UNAVAILABLE: &str = "Person unavailable. Try again.";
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

pub struct Inspect(pub String);

fn load_agent_file(
    client: &Client,
    session: &Session,
    target_id: &str,
    data: &Value,
) -> navigation::Result<Option<String>> {
    let Some(doc_id) = data
        .get("documentIds")
        .and_then(Value::as_array)
        .and_then(|docs| {
            docs.iter().find_map(|doc| {
                (string(doc, "slot") == Some("agent_file"))
                    .then(|| string(doc, "id").filter(|id| !id.trim().is_empty()))
                    .flatten()
            })
        })
    else {
        return Ok(None);
    };
    let docs = post(
        client,
        &session.link,
        "/api/actions/search_documents",
        object([("ids", Value::Array(vec![doc_id.into()]))]),
    )
    .map_err(|_| UNAVAILABLE)?;
    let rows = docs.as_array().ok_or(UNEXPECTED)?;
    let body = rows.iter().find_map(|doc| {
        if string(doc, "id") != Some(doc_id)
            || string(doc, "slot") != Some("agent_file")
            || string(doc, "status") == Some("archived")
            || string(doc, "parentKind") != Some("agent")
            || string(doc, "parentId") != Some(target_id)
            || !matches!(string(doc, "format"), None | Some("markdown"))
        {
            return None;
        }
        string(doc, "body")
            .map(str::trim)
            .filter(|body| !body.is_empty())
            .map(str::to_owned)
    });
    Ok(body)
}

impl Request for Inspect {
    type Output = (String, Vec<(String, &'static str)>, bool);

    fn run(self, client: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let target_id = self.0.trim();
        if target_id.is_empty() {
            return Err(PERSON_UNAVAILABLE);
        }
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", target_id.into())]),
        )
        .map_err(|failure| match failure {
            Failure::Denied => PERSON_UNAVAILABLE,
            _ => UNAVAILABLE,
        })?;
        let Some(user) = data.get("user").filter(|value| value.as_object().is_some()) else {
            return Err(PERSON_UNAVAILABLE);
        };
        if string(user, "id") != Some(target_id)
            || string(user, "role") == Some("system")
            || string(user, "status") == Some("retired")
            || user.get("run").and_then(Value::as_bool) == Some(true)
        {
            return Err(PERSON_UNAVAILABLE);
        }
        let Some(name) = string(user, "name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Err(PERSON_UNAVAILABLE);
        };
        let agent = match string(user, "kind") {
            Some("human") => false,
            Some("ai") => true,
            _ => return Err(PERSON_UNAVAILABLE),
        };
        let instructions = load_agent_file(client, session, target_id, &data)?;
        let mut lines = vec![
            format!("Name: {name}"),
            format!("Kind: {}", if agent { "Agent" } else { "Person" }),
        ];
        let what_label = if agent {
            "What it does"
        } else {
            "What they do"
        };
        for (key, label) in [
            ("role", "Role"),
            ("status", "Status"),
            ("health", "Health"),
            ("discipline", "Discipline"),
            ("what", what_label),
        ] {
            if let Some(value) = string(user, key)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                lines.push(format!("{label}: {value}"));
            }
        }
        if let Some(ts) = user.get("teams").and_then(Value::as_array) {
            let mut seen_teams = HashSet::new();
            for t in ts {
                let Some(tname) = string(t, "name")
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                else {
                    continue;
                };
                let key = string(t, "id")
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or(tname);
                if seen_teams.insert(key) {
                    lines.push(format!("Team: {tname}"));
                }
            }
        }
        if agent {
            match instructions {
                Some(body) => lines.push(format!("Instructions: {body}")),
                None => lines.push("Instructions: Not written yet".into()),
            }
        } else if let Some(body) = instructions {
            lines.push(format!("About: {body}"));
        }
        let filter = if agent { "ownerAgentId" } else { "startedBy" };
        let body = object([(filter, target_id.into()), ("limit", 101u64.into())]);
        let work = post(client, &session.link, "/api/actions/search_tasks", body);
        lines.push("Work".into());
        if let Some(rows) = work.as_ref().ok().and_then(Value::as_array) {
            let before = lines.len();
            for task in rows.iter().take(100) {
                if let Some(t) = string(task, "title")
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    let st = string(task, "state").map(str::trim).unwrap_or("");
                    lines.push(if st.is_empty() {
                        t.into()
                    } else {
                        format!("{t} · {st}")
                    });
                }
            }
            if lines.len() == before {
                let none = if agent {
                    "No assigned work"
                } else {
                    "No started work"
                };
                lines.push(none.into());
            } else if rows.len() > 100 {
                lines.push("Showing first 100 items".into());
            }
        } else {
            lines.push("Work unavailable. Try again.".into());
        }
        Ok((
            lines.join("\n"),
            profiles::documents(&data, agent),
            profiles::can_start_identity(user, &session.user),
        ))
    }
}

type Listed = (Vec<Person>, Vec<Team>);
type Inspected = (String, Vec<(String, &'static str)>, bool);

#[derive(Default)]
pub struct Panel {
    device: device::Panel,
    pub(crate) settings: crate::settings::Panel,
    pub(crate) query: TextEdit,
    team_name: TextEdit,
    team_notice: Option<&'static str>,
    saving_team: Option<Pending<crate::teams::Outcome>>,
    browse: Option<Pending<Listed>>,
    inspecting: Option<Pending<Inspected>>,
    /// The words the list was read for.
    asked: String,
    list_again: navigation::Again<Listed>,
    person_again: navigation::Again<Inspected>,
    identity: Option<Pending<(String, String)>>,
    identity_alive: Option<std::sync::Arc<()>>,
    can_start_identity: bool,
    documents: Vec<(String, &'static str)>,
    selected: Option<String>,
    teams: Vec<Team>,
    detail: Option<String>,
    detail_notice: Option<&'static str>,
    rows: Vec<Person>,
    notice: Option<&'static str>,
    runner: Option<Pending<crate::defaults::RunnerUpdated>>,
    runner_notice: Option<&'static str>,
    routines: Option<Pending<(String, Vec<crate::defaults::Routine>)>>,
    routine_rows: Option<Vec<crate::defaults::Routine>>,
    routines_notice: Option<&'static str>,
}

impl Panel {
    pub(crate) fn has_detail(&self) -> bool {
        self.selected.is_some()
            || self.detail.is_some()
            || self.inspecting.is_some()
            || self.saving_team.is_some()
            || self.identity.is_some()
            || self.detail_notice.is_some()
    }

    pub(crate) fn reread_list(&mut self) {
        self.list_again.ask();
    }

    pub(crate) fn reread_person(&mut self) {
        self.person_again.ask();
    }

    #[cfg(test)]
    pub(crate) fn set_test_selected(&mut self, id: &str) {
        self.selected = Some(id.into());
    }

    pub(crate) fn cancel_identity(&mut self) {
        self.identity_alive = None;
        self.identity = None;
    }

    fn clear_routines(&mut self) {
        (self.routines, self.routine_rows, self.routines_notice) = (None, None, None);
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
        if panel.saving_team.is_some()
            || panel.inspecting.is_some()
            || panel.identity.is_some()
            || panel.detail.is_none()
            || panel.team_name.preedit().is_some()
        {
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
        self.navigation.people.clear_routines();
        self.navigation.people.device.reset();
        self.navigation.people.browse = None;
        self.navigation.people.saving_team = None;
        self.navigation.people.team_name = TextEdit::default();
        self.navigation.people.team_notice = None;
        self.navigation.people.cancel_identity();
        self.navigation.people.can_start_identity = false;
        self.navigation.people.inspecting = None;
        self.navigation.people.selected = None;
        self.navigation.people.teams.clear();
        self.navigation.people.detail = None;
        self.navigation.people.documents.clear();
        self.navigation.people.detail_notice = None;
        self.navigation.people.rows.clear();
        self.navigation.people.notice = None;
        self.navigation.people.list_again = Default::default();
        self.navigation.people.person_again = Default::default();
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            let asked = self.navigation.people.query.text.clone();
            self.navigation.people.asked.clone_from(&asked);
            self.navigation.people.browse = navigation::dispatch(commands, session, Browse(asked));
        }
        if self.navigation.people.browse.is_none() {
            self.navigation.people.notice = Some(UNAVAILABLE);
        }
    }

    pub(crate) fn inspect_person(&mut self, id: String, tx: &mut Tx) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        tx.clear_text_selection();
        self.navigation.people.saving_team = None;
        self.navigation.people.team_name = TextEdit::default();
        self.navigation.people.team_notice = None;
        self.navigation.people.cancel_identity();
        self.navigation.people.can_start_identity = false;
        self.navigation.people.inspecting = None;
        self.navigation.people.clear_routines();
        self.navigation.people.device.reset();
        self.navigation.people.selected = Some(id.clone());
        self.navigation.people.person_again = Default::default();
        self.navigation.people.detail = None;
        self.navigation.people.documents.clear();
        self.navigation.people.detail_notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            self.navigation.people.inspecting =
                navigation::dispatch(commands, session, Inspect(id));
        }
        if self.navigation.people.inspecting.is_none() {
            self.navigation.people.detail_notice = Some(UNAVAILABLE);
        }
    }

    fn start_identity(&mut self, tx: &mut Tx) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            tx.clear_text_selection();
            return;
        }
        let p = &mut self.navigation.people;
        if p.identity.is_some()
            || p.inspecting.is_some()
            || p.saving_team.is_some()
            || p.detail.is_none()
            || p.detail_notice.is_some()
            || !p.can_start_identity
            || p.documents
                .iter()
                .any(|(_, label)| matches!(*label, "Identity" | "About"))
        {
            return;
        }
        let Some(id) = p.selected.clone() else {
            return;
        };
        let alive = std::sync::Arc::new(());
        let dispatched = match (&self.status, &self.commands) {
            (Ok(session), Some(commands)) => navigation::dispatch(
                commands,
                session,
                profiles::Identity {
                    id,
                    alive: std::sync::Arc::downgrade(&alive),
                },
            ),
            _ => None,
        };
        if dispatched.is_some() {
            p.identity_alive = Some(alive);
            p.identity = dispatched;
        } else {
            p.cancel_identity();
            p.detail = None;
            p.documents.clear();
            p.can_start_identity = false;
            p.detail_notice = Some(UNAVAILABLE);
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

    fn agent_selected(&mut self, id: &str) -> bool {
        self.people_ready()
            && self.navigation.people.routines.is_none()
            && self.navigation.people.selected.as_deref() == Some(id)
            && self.navigation.people.detail.is_some()
            && self
                .navigation
                .people
                .rows
                .iter()
                .any(|r| r.agent && r.id == id)
    }
    fn load_agent_routines(&mut self, id: String, change: Option<(String, bool)>) {
        if !self.agent_selected(&id) {
            return;
        }
        let p = &mut self.navigation.people;
        if let Some((key, paused)) = &change
            && !p
                .routine_rows
                .iter()
                .flatten()
                .any(|r| r.id == *key && r.paused != *paused)
        {
            return;
        }
        // A change keeps the list on screen, so the pressed button keeps keyboard focus.
        if change.is_none() {
            p.clear_routines();
        }
        p.routines = match (&self.status, &self.commands) {
            (Ok(s), Some(c)) => navigation::dispatch(c, s, crate::defaults::Routines(id, change)),
            _ => None,
        };
        if p.routines.is_none() {
            p.routine_rows = None;
            p.routines_notice = Some("Agent routines unavailable. Try again.");
        }
    }

    pub(crate) fn close_detail(&mut self, tx: &mut Tx) {
        let selected = self.navigation.people.selected.take();
        // The list stays; the address goes back to what it was before this person.
        if matches!(
            self.navigation.places.history.current().page,
            Page::Person { .. }
        ) {
            self.navigation.places.history.back();
        }
        self.navigation.people.saving_team = None;
        self.navigation.people.team_name = TextEdit::default();
        self.navigation.people.team_notice = None;
        self.navigation.people.cancel_identity();
        self.navigation.people.can_start_identity = false;
        self.navigation.people.inspecting = None;
        self.navigation.people.clear_routines();
        self.navigation.people.device.reset();
        self.navigation.people.detail = None;
        self.navigation.people.documents.clear();
        self.navigation.people.detail_notice = None;
        tx.clear_text_selection();
        let target = selected
            .filter(|id| {
                self.navigation
                    .people
                    .rows
                    .iter()
                    .any(|person| person.id == *id)
            })
            .map(|id| format!("person-{id}"))
            .unwrap_or_else(|| "people-query".into());
        tx.focus(target, false);
    }

    /// What changed elsewhere, taken in without touching forms or focus. A read that fails
    /// leaves what is shown.
    fn reread_shown_people(&mut self) -> bool {
        let (Ok(session), Some(commands)) = (&self.status, &self.commands) else {
            return false;
        };
        let p = &mut self.navigation.people;
        let writing = p.saving_team.is_some()
            || p.identity.is_some()
            || p.runner.is_some()
            || p.settings.saving();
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
        if p.inspecting.is_none()
            && let Some(id) = &p.selected
            && let Some(Ok((detail, documents, can_start))) =
                p.person_again
                    .poll(commands, session, || Inspect(id.clone()))
        {
            changed |= p.detail.as_ref() != Some(&detail) || documents != p.documents;
            (p.detail, p.documents) = (Some(detail), documents);
            (p.can_start_identity, p.detail_notice) = (can_start, None);
        }
        changed
    }

    pub fn poll_people(&mut self, tx: &mut Tx) -> bool {
        if self.navigation.destination != Destination::People {
            return false;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return true;
        }
        // Before any write settles: a re-read started before it must not overwrite its result.
        let p = &mut self.navigation.people;
        let writing = p.saving_team.is_some()
            || p.identity.is_some()
            || p.runner.is_some()
            || p.settings.saving();
        if writing || p.browse.is_some() {
            p.list_again.put_off();
        }
        if writing || p.inspecting.is_some() {
            p.person_again.put_off();
        }
        let mut changed = self.poll_settings();
        if let Some(result) = Pending::poll(
            &mut self.navigation.people.identity,
            "Save uncertain. Reopen person before trying again.",
        ) {
            self.navigation.people.identity_alive = None;
            changed = true;
            match result {
                Ok((target, id))
                    if self.navigation.people.selected.as_deref() == Some(target.as_str()) =>
                {
                    self.go(Page::Document { id, edit: true }.into(), tx);
                    return true;
                }
                Ok(_) => {}
                Err(e) => {
                    self.navigation.people.detail = None;
                    self.navigation.people.documents.clear();
                    self.navigation.people.can_start_identity = false;
                    self.navigation.people.device.reset();
                    self.navigation.people.detail_notice = Some(e);
                }
            }
        }
        if let Some(result) = Pending::poll(
            &mut self.navigation.people.saving_team,
            "Save uncertain. Reopen person before trying again.",
        ) {
            let panel = &mut self.navigation.people;
            match result {
                Ok(crate::teams::Outcome::Confirmed) => {
                    panel.cancel_identity();
                    panel.device.reset();
                    panel.detail = None;
                    panel.documents.clear();
                    panel.can_start_identity = false;
                    panel.team_name = TextEdit::default();
                    panel.team_notice = None;
                    panel.detail_notice = Some("Membership confirmed. Reopen details to refresh.");
                }
                Ok(crate::teams::Outcome::Refused(msg)) => {
                    panel.team_notice = Some(msg);
                }
                Err("Workspace unavailable. Try again.") => {
                    panel.team_notice = Some("Workspace unavailable. Try again.");
                }
                Ok(crate::teams::Outcome::Unknown(msg)) | Err(msg) => {
                    panel.cancel_identity();
                    panel.device.reset();
                    panel.detail = None;
                    panel.documents.clear();
                    panel.can_start_identity = false;
                    panel.team_notice = None;
                    panel.detail_notice = Some(msg);
                }
            }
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
        if let Some(res) = Pending::poll(&mut p.routines, "Agent routines unavailable. Try again.")
        {
            changed = true;
            match res {
                Ok((id, txt)) if p.selected.as_deref() == Some(id.as_str()) => {
                    p.routine_rows = Some(txt);
                    p.routines_notice = None;
                }
                Ok(_) => {}
                Err(e) => {
                    if p.routine_rows.take().is_some() {
                        tx.focus("people-agent-routines", false);
                    }
                    p.routines_notice = Some(e);
                }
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
        if let Some(result) = Pending::poll(&mut self.navigation.people.inspecting, UNAVAILABLE) {
            changed = true;
            match result {
                Ok((detail, documents, can_start_identity)) => {
                    self.navigation.people.documents = documents;
                    self.navigation.people.can_start_identity = can_start_identity;
                    self.navigation.people.detail = Some(detail);
                    self.navigation.people.detail_notice = None;
                }
                Err(e) => {
                    self.navigation.people.detail = None;
                    self.navigation.people.documents.clear();
                    self.navigation.people.can_start_identity = false;
                    self.navigation.people.device.reset();
                    self.navigation.people.detail_notice = Some(e);
                }
            }
        }
        changed |= self.reread_shown_people();
        let selected = self.navigation.people.selected.clone();
        let has_detail = self.navigation.people.detail.is_some();
        changed |= self
            .navigation
            .people
            .device
            .poll(selected.as_deref(), has_detail);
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
    if panel.has_detail() {
        let mut detail_box = col()
            .gap(6.)
            .w_full()
            .child(button("people-close-detail", "Close details").on_press(State::close_detail));
        if panel.inspecting.is_some() {
            detail_box = detail_box.child(text("Loading details…").color(muted));
        } else if panel.saving_team.is_some() {
            detail_box = detail_box.child(text("Saving team membership…").color(muted));
        } else if let Some(message) = panel.detail_notice {
            detail_box = detail_box.child(text(message).color(muted).wrap());
            if let Some(id) = panel.selected.clone() {
                detail_box =
                    detail_box.child(button("people-detail-retry", "Retry details").on_press(
                        move |s: &mut State, tx: &mut Tx| s.inspect_person(id.clone(), tx),
                    ));
            }
        } else if let Some(detail) = &panel.detail {
            detail_box = detail_box.child(text(detail).key("people-detail").color(ink).wrap());
            if let Some(person) = panel
                .rows
                .iter()
                .find(|p| p.agent && panel.selected.as_ref() == Some(&p.id))
            {
                let id = person.id.clone();
                let busy = panel.routines.is_some();
                detail_box = detail_box.child(device::view(&panel.device));
                detail_box = detail_box.child(
                    button(
                        "people-agent-routines",
                        &format!("Open {} routines", person.name),
                    )
                    .off(busy)
                    .focusable(!busy)
                    .on_press(move |s: &mut State| s.load_agent_routines(id.clone(), None)),
                );
                if busy {
                    let status = if panel.routine_rows.is_some() {
                        "Updating routine…"
                    } else {
                        "Loading routines…"
                    };
                    detail_box =
                        detail_box.child(text(status).key("people-routines-busy").color(muted));
                } else if let Some(m) = panel.routines_notice {
                    detail_box =
                        detail_box.child(text(m).key("people-routines-notice").color(muted).wrap());
                }
                if let Some(rows) = &panel.routine_rows {
                    detail_box = detail_box.child(
                        text(if rows.is_empty() {
                            "No routines"
                        } else {
                            "Agent routines"
                        })
                        .key("people-agent-routines-list")
                        .color(ink),
                    );
                    let (agent, teams) = (person.id.clone(), person.teams.clone());
                    let session = state.status.clone();
                    detail_box = detail_box.child(
                        button("routine-create", "Add routine")
                            .aria_off(busy)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                if s.status != session || !s.agent_selected(&agent) {
                                    return;
                                }
                                s.new_agent_routine(agent.clone(), teams.clone(), tx);
                            }),
                    );
                    for routine in rows {
                        let agent = person.id.clone();
                        let session = state.status.clone();
                        let key = routine.id.clone();
                        let paused = routine.paused;
                        detail_box = detail_box
                            .child(
                                text(format!(
                                    "{} · {} · {}",
                                    routine.name,
                                    if paused { "Paused" } else { "Enabled" },
                                    routine.triggers
                                ))
                                .color(ink)
                                .wrap(),
                            )
                            .child(
                                button(
                                    format!("routine-toggle-{key}"),
                                    &format!(
                                        "{} {}",
                                        if paused { "Resume" } else { "Pause" },
                                        routine.name
                                    ),
                                )
                                .aria_off(busy)
                                .on_press(move |s: &mut State| {
                                    if s.status == session {
                                        s.load_agent_routines(
                                            agent.clone(),
                                            Some((key.clone(), !paused)),
                                        )
                                    }
                                }),
                            );
                        for (i, doc) in routine.prompts.iter().enumerate() {
                            let agent = person.id.clone();
                            let session = state.status.clone();
                            let doc = doc.clone();
                            detail_box = detail_box.child(
                                button(format!("routine-prompt-{}-{i}", routine.id), "Open prompt")
                                    .aria_off(busy)
                                    .on_press(move |s: &mut State, tx: &mut Tx| {
                                        if s.status == session
                                            && s.agent_selected(&agent)
                                            && s.navigation
                                                .people
                                                .routine_rows
                                                .iter()
                                                .flatten()
                                                .any(|r| r.prompts.contains(&doc))
                                        {
                                            s.go(Route::document(&doc), tx);
                                        }
                                    }),
                            );
                        }
                    }
                }
            }
        }
        if panel.detail.is_some()
            && let Some(id) = &panel.selected
            && let Some(p) = panel.rows.iter().find(|p| &p.id == id)
            && state.status.as_ref().is_ok_and(|s| s.user != p.id)
        {
            let m = vec![(p.id.clone(), p.name.clone(), p.agent)];
            detail_box = detail_box.child(
                accent("person-conversation", "Start conversation").on_press(
                    move |s: &mut State, tx: &mut Tx| s.start_conversation_with(m.clone(), tx),
                ),
            );
        }
        if panel.detail.is_some()
            && panel.inspecting.is_none()
            && panel.saving_team.is_none()
            && panel.detail_notice.is_none()
            && panel.can_start_identity
            && !panel
                .documents
                .iter()
                .any(|(_, label)| matches!(*label, "Identity" | "About"))
        {
            let busy = panel.identity.is_some();
            detail_box = detail_box.child(
                accent("profile-start-identity", "Start Identity / About")
                    .off(busy)
                    .focusable(!busy)
                    .on_press(State::start_identity),
            );
            if busy {
                detail_box = detail_box.child(text("Starting Identity / About…").color(muted));
            }
        }
        for (id, label) in &panel.documents {
            let id = id.clone();
            detail_box =
                detail_box.child(button(format!("profile-document-{id}"), label).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        if !s.navigation.same_session(&s.status) {
                            s.suspend_screens();
                            return tx.clear_text_selection();
                        }
                        s.go(Route::document(&id), tx);
                    },
                ));
        }
        rows = rows.child(detail_box);
    }
    if panel.selected.is_some()
        && panel.detail.is_some()
        && panel.saving_team.is_none()
        && panel.identity.is_none()
    {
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
        if let Some(message) = panel.team_notice {
            rows = rows.child(text(message).key("team-notice").color(muted).wrap());
        }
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
        rows = rows.child(
            button(
                format!("team-conversation-{}", team.id),
                "Start team conversation",
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if s.status != session
                    || !s.people_ready()
                    || s.conversation.creating
                    || s.conversation.open
                {
                    return;
                }
                let Some(team) = s.navigation.people.teams.iter().find(|t| t.id == id) else {
                    return;
                };
                let target = (team.id.clone(), team.name.clone());
                s.start_conversation_with(vec![], tx);
                if s.conversation.open {
                    s.navigation.places.history.replace(
                        Page::NewConversation {
                            team: Some(target.0.clone()),
                        }
                        .into(),
                    );
                    s.conversation.team = Some(target);
                }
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
                    s.close_settings();
                } else if s.navigation.people.has_detail() {
                    s.close_detail(tx);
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
    fn identity_start_navigation_cancellation_ownership_and_stale_session() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("w", "ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let has = |r: &Runtime<State>, k| {
            r.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some(k))
        };

        // 1. Inspect determines self/owned eligibility accurately and drives UI visibility.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            for (want_id, user_json, work_filter) in [
                (
                    "ada",
                    r#"{"id":"ada","kind":"human","name":"Ada","role":"founder","status":"active","teams":[]}"#,
                    "startedBy",
                ),
                (
                    "bob",
                    r#"{"id":"bob","kind":"human","name":"Bob","role":"member","status":"active","teams":[]}"#,
                    "startedBy",
                ),
                (
                    "other-bot",
                    r#"{"id":"other-bot","kind":"ai","name":"Other","role":"agent","status":"active","ownerUserId":"bob","teams":[]}"#,
                    "ownerAgentId",
                ),
                (
                    "mira",
                    r#"{"id":"mira","kind":"ai","name":"Mira","role":"agent","status":"active","ownerUserId":"ada","teams":[]}"#,
                    "ownerAgentId",
                ),
                (
                    "team-bot",
                    r#"{"id":"team-bot","kind":"ai","name":"TeamBot","role":"agent","status":"active","ownerUserId":null,"teams":[]}"#,
                    "ownerAgentId",
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(req.ends_with(&format!(r#"{{"id":"{want_id}"}}"#)), "{req}");
                write_http(
                    &mut stream,
                    "200 OK",
                    &format!(r#"{{"ok":true,"data":{{"user":{user_json},"documentIds":[]}}}}"#),
                );
                serve_work(&listener, work_filter, want_id);
            }
            // Start identity success for mira: open_user empty -> edit_user returns exact id.
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(
                req.contains("/api/actions/open_user") && req.ends_with(r#"{"id":"mira"}"#),
                "{req}"
            );
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","ownerUserId":"ada"},"documentIds":[]}}"#,
            );
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_http_request(&mut stream);
            assert!(
                req.contains("/api/actions/edit_user")
                    && req.ends_with(r#"{"id":"mira","identity":""}"#),
                "{req}"
            );
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","ownerUserId":"ada"},"documentIds":[{"id":"doc-exact-1","slot":"agent_file"}]}}"#,
            );
            // Start identity uncertain failure (500 on edit_user) for team-bot.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"team-bot","kind":"ai","ownerUserId":null},"documentIds":[]}}"#,
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(&mut stream, "500 Internal Server Error", "");
        });
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));

        rt.state.status = Ok(http.clone());
        rt.update(|s, tx| s.open_people(tx));
        let _ = jobs.try_recv().unwrap();

        for (id, expected_can_start) in [
            ("ada", true),
            ("bob", false),
            ("other-bot", false),
            ("mira", true),
            ("team-bot", true),
        ] {
            rt.update(|s, tx| s.inspect_person(id.into(), tx));
            let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
                panic!()
            };
            job(&client, &http, &|| true);
            rt.update(|s, tx| assert!(s.poll_screen(tx)));
            rt.frame(1. / 60.);
            assert_eq!(
                has(&rt, "profile-start-identity"),
                expected_can_start,
                "{id}"
            );
            if !expected_can_start {
                rt.update(|s, tx| s.start_identity(tx));
                assert!(jobs.try_recv().is_err(), "{id} must not dispatch");
            }
        }

        // 2. Existing Identity doc hides button and blocks start_identity.
        rt.update(|s, _| {
            s.navigation.people.documents = vec![("doc-existing".into(), "Identity")];
        });
        rt.frame(1. / 60.);
        assert!(!has(&rt, "profile-start-identity"));
        rt.update(|s, tx| s.start_identity(tx));
        assert!(jobs.try_recv().is_err());
        rt.update(|s, _| s.navigation.people.documents.clear());

        // 3. Cancellation on close_detail and on edit_profile prevents job execution.
        rt.update(|s, tx| s.start_identity(tx));
        let Command::Screen(_, cancelled_by_close) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|s, tx| s.close_detail(tx));
        cancelled_by_close(&client, &http, &|| panic!("cancelled job must not run"));
        assert!(rt.state.navigation.people.identity.is_none());

        rt.update(|s, _| {
            s.navigation.people.selected = Some("mira".into());
            s.navigation.people.detail = Some("Name: Mira".into());
            s.navigation.people.can_start_identity = true;
        });
        rt.update(|s, tx| s.start_identity(tx));
        let Command::Screen(_, cancelled_by_editor) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|s, _| s.edit_profile(None, true));
        cancelled_by_editor(&client, &http, &|| {
            panic!("editor-cancelled job must not run")
        });
        assert!(rt.state.navigation.people.identity.is_none());

        // 4. Success transitions to Knowledge and opens the exact returned document ID.
        rt.update(|s, _| {
            s.navigation.people.settings = crate::settings::Panel::default();
            s.navigation.people.selected = Some("mira".into());
            s.navigation.people.detail = Some("Name: Mira".into());
            s.navigation.people.can_start_identity = true;
        });
        rt.update(|s, tx| s.start_identity(tx));
        let Command::Screen(_, ok_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        ok_job(&client, &http, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Knowledge);
        assert_eq!(
            rt.state.navigation.knowledge.selected.as_deref(),
            Some("doc-exact-1")
        );
        assert_eq!(focused_key(&rt).as_deref(), Some("knowledge-close-doc"));
        // Drain the document's read and the read of where it can move to.
        assert_eq!(jobs.try_iter().count(), 2);

        // 5. Uncertain failure clears detail, hides start button, and shows Retry details.
        rt.update(|s, tx| s.open_people(tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, _| {
            s.navigation.people.selected = Some("team-bot".into());
            s.navigation.people.detail = Some("Name: TeamBot".into());
            s.navigation.people.can_start_identity = true;
        });
        rt.update(|s, tx| s.start_identity(tx));
        let Command::Screen(_, fail_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        fail_job(&client, &http, &|| true);
        server.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.detail.is_none());
        assert!(!has(&rt, "profile-start-identity"));
        assert!(has(&rt, "people-detail-retry"));
        rt.update(|s, tx| s.start_identity(tx));
        assert!(jobs.try_recv().is_err());

        // 6. Stale session before start_identity suspends People without dispatching.
        rt.update(|s, _| {
            s.navigation.people.selected = Some("ada".into());
            s.navigation.people.detail = Some("Name: Ada".into());
            s.navigation.people.detail_notice = None;
            s.navigation.people.can_start_identity = true;
        });
        rt.state.status = Ok(session("w", "other", 1));
        rt.update(|s, tx| s.start_identity(tx));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn missing_identity_creates_exact_slot_enforces_ownership_and_guards_midflight() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", listener.local_addr().unwrap().port());
        let drop_alive = Arc::new(Mutex::new(Some(Arc::new(()))));
        let drop_alive_srv = Arc::clone(&drop_alive);
        let server = thread::spawn(move || {
            let steps: [(&str, &str, &str, bool); 11] = [
                // 1. Owned agent with missing identity -> open_user then edit_user.
                (
                    "open_user",
                    r#"{"id":"mira"}"#,
                    r#"{"user":{"id":"mira","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                    false,
                ),
                (
                    "edit_user",
                    r#"{"id":"mira","identity":""}"#,
                    r#"{"user":{"id":"mira","kind":"ai","ownerUserId":"ada"},"documentIds":[{"id":" exact-new ","slot":"agent_file"}]}"#,
                    false,
                ),
                // 2. Unowned team agent -> open_user then edit_user.
                (
                    "open_user",
                    r#"{"id":"team-bot"}"#,
                    r#"{"user":{"id":"team-bot","kind":"ai","ownerUserId":null},"documentIds":[]}"#,
                    false,
                ),
                (
                    "edit_user",
                    r#"{"id":"team-bot","identity":""}"#,
                    r#"{"user":{"id":"team-bot","kind":"ai","ownerUserId":null},"documentIds":[{"id":"team-doc","slot":"agent_file"}]}"#,
                    false,
                ),
                // 3. Self human with existing agent_file -> open_user ONLY (never writes).
                (
                    "open_user",
                    r#"{"id":"ada"}"#,
                    r#"{"user":{"id":"ada","kind":"human"},"documentIds":[{"id":"existing","slot":"agent_file"}]}"#,
                    false,
                ),
                // 4. Other human -> open_user ONLY (rejected before edit_user).
                (
                    "open_user",
                    r#"{"id":"bob"}"#,
                    r#"{"user":{"id":"bob","kind":"human"},"documentIds":[]}"#,
                    false,
                ),
                // 5. Agent owned by another person -> open_user ONLY (rejected before edit_user).
                (
                    "open_user",
                    r#"{"id":"other-bot"}"#,
                    r#"{"user":{"id":"other-bot","kind":"ai","ownerUserId":"bob"},"documentIds":[]}"#,
                    false,
                ),
                // 6. Mid-flight cancellation during open_user -> never calls edit_user.
                (
                    "open_user",
                    r#"{"id":"cancel-bot"}"#,
                    r#"{"user":{"id":"cancel-bot","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                    true,
                ),
                // 7. Mid-flight session change during open_user -> never calls edit_user.
                (
                    "open_user",
                    r#"{"id":"stale-bot"}"#,
                    r#"{"user":{"id":"stale-bot","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                    false,
                ),
                // 8. Mismatched user.id in edit_user response -> rejected as uncertain.
                (
                    "open_user",
                    r#"{"id":"mismatch-bot"}"#,
                    r#"{"user":{"id":"mismatch-bot","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                    false,
                ),
                (
                    "edit_user",
                    r#"{"id":"mismatch-bot","identity":""}"#,
                    r#"{"user":{"id":"wrong-user","kind":"ai"},"documentIds":[{"id":"wrong-doc","slot":"agent_file"}]}"#,
                    false,
                ),
            ];
            for (path, want, reply, cancel_now) in steps {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.contains(&format!("/api/actions/{path}")) && req.ends_with(want),
                    "{req}"
                );
                if cancel_now {
                    drop_alive_srv.lock().unwrap().take();
                }
                write_http(
                    &mut stream,
                    "200 OK",
                    &format!(r#"{{"ok":true,"data":{reply}}}"#),
                );
            }
            // 9. Missing agent_file slot in edit_user response -> never fabricates doc_af_<id>.
            for (path, want, reply) in [
                (
                    "open_user",
                    r#"{"id":"noslot-bot"}"#,
                    r#"{"user":{"id":"noslot-bot","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                ),
                (
                    "edit_user",
                    r#"{"id":"noslot-bot","identity":""}"#,
                    r#"{"user":{"id":"noslot-bot","kind":"ai","ownerUserId":"ada"},"documentIds":[]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.contains(&format!("/api/actions/{path}")) && req.ends_with(want),
                    "{req}"
                );
                write_http(
                    &mut stream,
                    "200 OK",
                    &format!(r#"{{"ok":true,"data":{reply}}}"#),
                );
            }
        });
        let alive = Arc::new(());
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        assert_eq!(
            profiles::Identity {
                id: "mira".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Ok(("mira".into(), "exact-new".into()))
        );
        assert_eq!(
            profiles::Identity {
                id: "team-bot".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Ok(("team-bot".into(), "team-doc".into()))
        );
        assert_eq!(
            profiles::Identity {
                id: "ada".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Ok(("ada".into(), "existing".into()))
        );
        assert_eq!(
            profiles::Identity {
                id: "bob".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Err("Person unavailable")
        );
        assert_eq!(
            profiles::Identity {
                id: "other-bot".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Err("Person unavailable")
        );
        let cancel_weak = Arc::downgrade(drop_alive.lock().unwrap().as_ref().unwrap());
        assert_eq!(
            profiles::Identity {
                id: "cancel-bot".into(),
                alive: cancel_weak,
            }
            .run(&client, &http),
            Err("Profile changed. Reopen person.")
        );
        assert_eq!(
            profiles::Identity {
                id: "stale-bot".into(),
                alive: Arc::downgrade(&alive),
            }
            .run_verified(&client, &http, &|| false),
            Err("Workspace changed. Try again.")
        );
        assert_eq!(
            profiles::Identity {
                id: "mismatch-bot".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Err("Save uncertain. Reopen person before trying again.")
        );
        assert_eq!(
            profiles::Identity {
                id: "noslot-bot".into(),
                alive: Arc::downgrade(&alive),
            }
            .run(&client, &http),
            Err("Its document was not made. Reopen person.")
        );
        server.join().unwrap();
    }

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
    fn teams_refusal_keeps_detail_while_unknown_hides_controls_and_escape_respects_ime() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.update(|state, tx| state.open_people(tx));
        let _ = jobs.try_recv().unwrap();

        rt.state.navigation.people.selected = Some("ada".into());
        rt.state.navigation.people.detail = Some("Name: Ada".into());
        rt.frame(1. / 60.);

        // Empty team name must refuse locally without dispatching or clearing detail.
        rt.update(|state, _| state.change_team(true));
        assert!(jobs.try_recv().is_err());
        assert!(rt.state.navigation.people.detail.is_some());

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

        // Closing details clears team_name so it does not leak to another person.
        rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
        rt.state.navigation.people.team_name = TextEdit::new("SecretTeam");
        rt.update(|state, tx| state.close_detail(tx));
        assert!(rt.state.navigation.people.team_name.text.is_empty());

        // 422 refusal keeps person detail & controls visible; 500 unknown clears detail & hides controls.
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
        rt.state.navigation.people.detail = Some("Name: Mira".into());
        rt.state.navigation.people.team_name = TextEdit::new("Foreign");

        rt.update(|state, _| state.change_team(true));
        let Command::Screen(_, refused_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        refused_job(&client, &s_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.detail.is_some());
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
        assert!(rt.state.navigation.people.detail.is_none());
        assert!(
            !rt.elements()
                .iter()
                .any(|e| !e.exiting && e.key.as_deref() == Some("team-add"))
        );

        // Stale saving_team reply is discarded after close_detail.
        rt.state.navigation.people.selected = Some("mira".into());
        rt.state.navigation.people.detail = Some("Name: Mira".into());
        rt.state.navigation.people.team_name = TextEdit::new("Design");
        rt.update(|state, _| state.change_team(true));
        let Command::Screen(_, stale_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|state, tx| state.close_detail(tx));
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
    fn membership_controls_use_names_in_person_details() {
        let mut state = state_with(
            PathBuf::new(),
            Ok(session("w", "u", 1)),
            mpsc::channel().0,
            Default::default(),
        );
        state.navigation.people.selected = Some("ada".into());
        state.navigation.people.detail = Some("Name: Ada".into());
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
    fn teams_and_supported_details_are_visible() {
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
        let (ada, mira) = (
            ("ada".into(), "Ada".into(), false),
            ("mira".into(), "Mira".into(), true),
        );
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
            (p.selected, p.detail) = (
                Some("mira".into()),
                Some("Name: Mira\nStatus: active".into()),
            );
            p.documents = vec![
                ("identity".into(), "Identity"),
                ("skill".into(), "Skill"),
                ("rule".into(), "Rule"),
            ];
        });
        rt.frame(1. / 60.);
        let keys = [
            "profile-document-identity",
            "profile-document-skill",
            "profile-document-rule",
            "person-conversation",
            "team-conversation-t",
            "team-t",
            "people-detail",
            "people-close-detail",
        ];
        assert!(keys.iter().all(|&k| has(&rt, k)));
        rt.update(|s, _| s.navigation.people.selected = Some("ada".into()));
        rt.frame(1. / 60.);
        assert!(!has(&rt, "person-conversation"));
        rt.update(|s, tx| s.start_conversation_with(vec![mira.clone()], tx));
        rt.frame(1. / 60.);
        assert!(
            rt.state.navigation.is_home()
                && rt.state.conversation.open
                && has(&rt, "remove-member-mira")
        );
        assert_eq!(focused_key(&rt).as_deref(), Some("conversation-search"));
        rt.update(|s, tx| {
            s.cancel_conversation(tx);
            s.open_people(tx);
            s.start_conversation_with(vec![ada.clone(), mira.clone()], tx);
        });
        rt.frame(1. / 60.);
        assert!(
            rt.state.navigation.is_home()
                && has(&rt, "remove-member-mira")
                && !has(&rt, "remove-member-ada")
        );
        rt.update(|s, tx| {
            s.cancel_conversation(tx);
            s.open_people(tx);
            s.go_new(crate::route::Page::Knowledge.into(), tx);
            s.open_knowledge_document("identity".into(), tx);
        });
        rt.frame(1. / 60.);
        assert!(
            rt.state.navigation.destination == Destination::Knowledge
                && focused_key(&rt).as_deref() == Some("knowledge-close-doc")
        );
    }

    #[test]
    fn team_click_creates_hosted_conversation_with_optional_guests_and_blocks_stale_identity() {
        use crate::{
            app::Command,
            conversation::{Output, Request},
        };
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

        show(&mut rt);

        // No guests are needed, and the team's members are not copied in.
        click(&mut rt, "team-conversation-t");
        assert!(rt.state.navigation.is_home() && rt.state.conversation.open);
        assert!(rt.find("conversation-team").is_some());
        let Command::Conversation(_, Request::Search(_), search) = jobs.try_recv().unwrap() else {
            panic!("expected search")
        };
        search.send(Ok(Output::Members(vec![]))).unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.frame(1. / 60.);
        click(&mut rt, "create-conversation");
        let Command::Conversation(_, Request::Create(members, _, team, _), created) =
            jobs.try_recv().unwrap()
        else {
            panic!("expected create")
        };
        assert_eq!((members, team), (vec![], Some("t".into())));
        created.send(Ok(Output::Created("new".into()))).unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        assert!(!rt.state.conversation.open && rt.state.reader.is_thread("new"));

        // Any visible team can host a conversation with a guest.
        show(&mut rt);
        click(&mut rt, "team-conversation-other");
        let Command::Conversation(_, Request::Search(_), search) = jobs.try_recv().unwrap() else {
            panic!("expected search")
        };
        let guest = crate::conversation::Member::test_member("zoe", "Zoe", false);
        search.send(Ok(Output::Members(vec![guest]))).unwrap();
        rt.update(|s, tx| assert!(s.poll_conversation(tx)));
        rt.frame(1. / 60.);
        click(&mut rt, "add-member-zoe");
        click(&mut rt, "create-conversation");
        let Command::Conversation(_, Request::Create(members, _, team, _), _reply) =
            jobs.try_recv().unwrap()
        else {
            panic!("expected create")
        };
        assert_eq!((members, team), (vec!["zoe".into()], Some("other".into())));

        // Neither an ordinary conversation nor a later press inherits the team.
        rt.update(|s, tx| {
            s.conversation = Default::default();
            s.open_conversation(tx);
            assert!(s.conversation.team.is_none());
            s.cancel_conversation(tx);
        });

        // The account changes between the painted button and its press.
        show(&mut rt);
        let (x, y) = rt.find("team-conversation-t").unwrap();
        rt.pointer_down(x, y);
        rt.state.status = Ok(session("w", "mira", 1));
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        assert!(!rt.state.conversation.open);
        assert!(jobs.try_recv().is_err());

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
        assert!(!rt.state.conversation.open);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn inspect_reads_agent_instructions_document_and_excludes_private_fields() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "u", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            // 1. Agent with agent_file document, what summary, and private/unsupported fields.
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.starts_with("POST /api/actions/open_user "));
            assert!(request.to_lowercase().contains("x-api-key: secret"));
            assert!(request.ends_with(r#"{"id":"mira"}"#));
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{
                    "user":{
                        "id":"mira","kind":"ai","name":" Mira ","role":"Writer","status":"active",
                        "what":"Drafts release notes","discipline":"writing","health":null,"program":"claude",
                        "ownerUserId":"u-ada","hasKey":true,"runnerConnected":true,"model":"hidden","key":"private",
                        "teams":[
                            {"id":"team-1","name":"Harbor Studio","isGlobal":true,"defaultRunnerId":"u-ada"},
                            {"id":"team-1","name":"Harbor Studio"}
                        ],
                        "edges":[{"id":"e1","mechanism":"direct","target":"u-ada","resolvedUserIds":[]}]
                    },
                    "documentIds":[
                        {"slot":"skill","id":"doc-skill"},
                        {"slot":"agent_file","id":"doc_af_mira"}
                    ],
                    "follows":[{"id":"f1","event":"mention.of_me","objectId":null,"paused":false}],
                    "inbox":[{"id":"i1","reason":"message","objectId":"m1"}],
                    "key":"secret-agent-key"
                }}"#,
            );

            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.starts_with("POST /api/actions/search_documents "));
            assert!(request.to_lowercase().contains("x-api-key: secret"));
            assert!(request.ends_with(r#"{"ids":["doc_af_mira"]}"#), "{request}");
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"doc_af_mira","slot":"agent_file","status":"active","format":"markdown","parentKind":"agent","parentId":"mira","body":"  Write clearly and concisely.  "}
                ]}"#,
            );

            serve_work(&listener, "ownerAgentId", "mira");
            // 2. Human with no agent_file and private inbox/follows (matches proof open_user.json).
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request(&mut stream);
            assert!(request.ends_with(r#"{"id":"ada"}"#));
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{
                    "user":{
                        "id":"ada","kind":"human","name":"Ada","role":"founder","status":"active",
                        "what":null,"health":null,"discipline":null,"run":false,"program":null,
                        "teams":[{"id":"team-1","name":"Harbor Studio","isGlobal":true,"defaultRunnerId":"ada"}],
                        "edges":[]
                    },
                    "documentIds":[],
                    "follows":[{"id":"f1","event":"review.raised_for_me","objectId":null,"paused":false}],
                    "inbox":[{"id":"i1","reason":"follow","objectId":"t1"}]
                }}"#,
            );

            serve_work(&listener, "startedBy", "ada");
            // 3. Agent with no agent_file shows Not written yet without hitting search_documents.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{
                    "user":{"id":"rowan","kind":"ai","name":"Rowan","role":"Researcher","status":"active","what":"Finds sources","teams":[]},
                    "documentIds":[]
                }}"#,
            );

            serve_work(&listener, "ownerAgentId", "rowan");
            // 4. Rejects non-agent_file / html / mismatched-parent / archived docs cleanly.
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{
                    "user":{"id":"rowan","kind":"ai","name":"Rowan","role":"Researcher","status":"active","teams":[]},
                    "documentIds":[{"slot":"agent_file","id":"doc_bad"}]
                }}"#,
            );
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":[
                    {"id":"doc_bad","slot":"ordinary","status":"active","format":"markdown","parentKind":"agent","parentId":"rowan","body":"private memory"},
                    {"id":"doc_bad","slot":"agent_file","status":"active","format":"html","parentKind":"agent","parentId":"rowan","body":"<script>x</script>"},
                    {"id":"doc_bad","slot":"agent_file","status":"active","format":"markdown","parentKind":"agent","parentId":"other","body":"wrong owner"}
                ]}"#,
            );

            // 5. Rejects retired, mismatched id, null user, and 422 not_found.
            serve_work(&listener, "ownerAgentId", "rowan");

            for (status, body) in [
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"ret","kind":"ai","name":"Old","role":"agent","status":"retired"}}}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"wrong","kind":"human","name":"Other","role":"member","status":"active"}}}"#,
                ),
                ("200 OK", r#"{"ok":true,"data":{"user":null}}"#),
                (
                    "422 Unprocessable Content",
                    r#"{"ok":false,"problems":[{"code":"not_found","message":"No user"}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = read_http_request(&mut stream);
                write_http(&mut stream, status, body);
            }
        });

        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        let mira = Inspect("mira".into()).run(&client, &session).unwrap().0;
        assert_eq!(
            mira,
            "Name: Mira\nKind: Agent\nRole: Writer\nStatus: active\nDiscipline: writing\nWhat it does: Drafts release notes\nTeam: Harbor Studio\nInstructions: Write clearly and concisely.\nWork\nNo assigned work"
        );
        for forbidden in [
            "hidden",
            "private",
            "secret-agent-key",
            "claude",
            "mention",
            "u-ada",
        ] {
            assert!(!mira.contains(forbidden), "leaked {forbidden} in {mira}");
        }

        let ada = Inspect("ada".into()).run(&client, &session).unwrap().0;
        assert_eq!(
            ada,
            "Name: Ada\nKind: Person\nRole: founder\nStatus: active\nTeam: Harbor Studio\nWork\nNo started work"
        );
        assert!(!ada.contains("review.raised_for_me") && !ada.contains("follow"));

        let rowan = Inspect("rowan".into()).run(&client, &session).unwrap().0;
        assert_eq!(
            rowan,
            "Name: Rowan\nKind: Agent\nRole: Researcher\nStatus: active\nWhat it does: Finds sources\nInstructions: Not written yet\nWork\nNo assigned work"
        );

        let rejected_docs = Inspect("rowan".into()).run(&client, &session).unwrap().0;
        assert!(rejected_docs.ends_with("Instructions: Not written yet\nWork\nNo assigned work"));
        assert!(!rejected_docs.contains("private memory"));
        assert!(!rejected_docs.contains("<script>"));
        assert!(!rejected_docs.contains("wrong owner"));

        for id in ["ret", "expected", "missing", "gone"] {
            assert_eq!(
                Inspect(id.into()).run(&client, &session),
                Err(PERSON_UNAVAILABLE)
            );
        }
        assert_eq!(
            Inspect("   ".into()).run(&client, &session),
            Err(PERSON_UNAVAILABLE)
        );
        server.join().unwrap();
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

    fn serve_work(listener: &TcpListener, field: &str, owner: &str) {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_http_request(&mut stream);
        assert!(request.starts_with("POST /api/actions/search_tasks "));
        assert!(
            request.contains(&format!("\"{field}\":\"{owner}\"")),
            "{request}"
        );
        assert!(request.contains(r#""limit":101"#), "{request}");
        write_http(&mut stream, "200 OK", r#"{"ok":true,"data":[]}"#);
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

        let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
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
    fn inspect_stale_reply_error_recovery_and_escape_focus() {
        let (commands, jobs) = mpsc::channel();
        let s1 = session("ws-1", "u-ada", 1);
        let state = state_with(PathBuf::new(), Ok(s1.clone()), commands, Default::default());
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);

        rt.update(|state, tx| state.open_people(tx));
        let Command::Screen(_, initial_job) = jobs.try_recv().unwrap() else {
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
                r#"{"ok":true,"data":[
                    {"id":"ada","name":"Ada","kind":"human","status":"active"},
                    {"id":"mira","name":"Mira","kind":"ai","status":"active"}
                ]}"#,
            );

            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut stream);
            write_http(
                &mut stream,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"mira","kind":"ai","name":"Mira","role":"Writer","status":"active","teams":[]},"documentIds":[]}}"#,
            );
            serve_work(&listener, "ownerAgentId", "mira");
        });
        let s1_http = session("ws-1", "u-ada", port);
        let client =
            Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None));
        initial_job(&client, &s1_http, &|| true);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);

        // Start inspecting Ada, then switch to Mira before Ada finishes: Ada's stale job is discarded.
        rt.update(|state, tx| state.inspect_person("ada".into(), tx));
        let Command::Screen(_, ada_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|state, tx| state.inspect_person("mira".into(), tx));
        let Command::Screen(_, mira_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        ada_job(&client, &s1_http, &|| false);
        rt.update(|state, tx| assert!(!state.poll_screen(tx)));

        mira_job(&client, &s1_http, &|| true);
        server.join().unwrap();
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(
            rt.state
                .navigation
                .people
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("Name: Mira"))
        );

        // Failed inspect clears prior detail and shows detail retry without clearing rows.
        rt.update(|state, tx| state.inspect_person("ada".into(), tx));
        let Command::Screen(_, fail_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        assert!(rt.state.navigation.people.detail.is_none());
        fail_job(&client, &s1_http, &|| false);
        rt.update(|state, tx| assert!(state.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(rt.state.navigation.people.detail.is_none());
        assert!(rt.state.navigation.people.detail_notice.is_some());
        assert_eq!(rt.state.navigation.people.rows.len(), 2);
        assert!(
            rt.elements()
                .iter()
                .any(|el| !el.exiting && el.key.as_deref() == Some("people-detail-retry"))
        );

        // First Escape closes detail and focuses person-ada; second Escape closes People.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::People);
        assert!(!rt.state.navigation.people.has_detail());
        assert_eq!(focused_key(&rt).as_deref(), Some("person-ada"));

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert_eq!(focused_key(&rt), None);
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
        assert!(rt.state.navigation.people.inspecting.is_none());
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
        assert!(rt.state.navigation.people.inspecting.is_none());
        old_job(&Client::new(), &s1, &|| true);
        assert!(rt.state.navigation.people.rows.is_empty());
        assert!(rt.state.navigation.people.teams.is_empty());
        assert!(rt.state.navigation.people.detail.is_none());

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
        assert!(rt.state.navigation.people.browse.is_none());
        assert!(rt.state.navigation.people.inspecting.is_none());
        assert!(rt.state.navigation.people.detail.is_none());

        let _ = fs::remove_dir_all(profile);
    }

    #[test]
    fn default_runner_and_agent_routines_ui_access_and_identity() {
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
            let w = r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","documentId":"prompt1","who":{"type":"agent","agentId":"mira"},"schedule":"0 9 * * *"}]}]}"#;
            for (want, body) in [
                ("{}", dir),
                (r#"{"id":"bo","defaultRunnerFor":"t-h"}"#, u),
                (r#"{"agentId":"mira"}"#, w),
                (r#"{"agentId":"mira"}"#, w),
                (
                    r#"{"change":[{"id":"w1","paused":true}]}"#,
                    r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":true,"steps":[]}]}"#,
                ),
                (
                    r#"{"agentId":"mira"}"#,
                    r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":true,"steps":[{"id":"s1","documentId":"prompt1","who":{"type":"agent","agentId":"mira"},"schedule":"0 9 * * *"}]}]}"#,
                ),
            ] {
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
            (p.browse, p.rows, p.teams, p.selected, p.detail) = (
                None,
                rows,
                teams,
                Some("mira".into()),
                Some("Name: Mira".into()),
            );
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
                && has(&rt, "people-agent-routines")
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

        rt.update(|s, _| s.load_agent_routines("mira".into(), None));
        let Command::Screen(_, j) = jobs.try_recv().unwrap() else {
            panic!()
        };
        j(&c, &http, &|| true);

        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(has(&rt, "people-agent-routines-list") && has(&rt, "runner-t-h-ada"));
        assert!(has(&rt, "routine-create") && has(&rt, "routine-prompt-w1-0"));
        rt.update(|_, tx| tx.scroll_into_view("routine-toggle-w1"));
        rt.frame(1.);
        let (x, y) = rt.find("routine-toggle-w1").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&c, &http, &|| true);
        srv.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1.);
        let focused = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.focused && !e.exiting)
                .and_then(|e| e.key)
        };
        assert_eq!(focused(&rt).as_deref(), Some("routine-toggle-w1"));
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("routine-toggle-w1")
                    && e.label.as_deref() == Some("Resume Daily"))
        );
        rt.update(|s, tx| s.close_detail(tx));
        assert!(rt.state.navigation.people.routine_rows.is_none());

        rt.state.status = Ok(session("w", "other", 1));
        rt.update(|s, _| s.set_default_runner("bo".into(), "t-h".into()));
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());
    }

    /// Mira's page after searching for "Mira", with her one routine loaded.
    /// `replies` then answer in order: action, end of the expected request, status, body.
    #[allow(clippy::type_complexity)]
    fn agent_page(
        replies: Vec<(&'static str, String, &'static str, String)>,
    ) -> (
        Runtime<State>,
        impl Fn(&mut Runtime<State>),
        thread::JoinHandle<TcpListener>,
    ) {
        const PEOPLE: &str = r#"{"ok":true,"data":[{"id":"ada","name":"Ada","kind":"human","status":"active","teams":[{"id":"t-a","name":"Alpha"},{"id":"t-h","name":"Harbor"}]},{"id":"mira","name":"Mira","kind":"ai","status":"active","teams":[{"id":"t-h","name":"Harbor"}]}]}"#;
        const DAILY: &str = r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","documentId":"prompt1","who":{"type":"agent","agentId":"mira"},"schedule":"0 9 * * *"}]}]}"#;
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = session("w", "ada", ln.local_addr().unwrap().port());
        let mut script = vec![
            ("search_users", "{}".to_owned(), "200 OK", PEOPLE.to_owned()),
            (
                "search_workflows",
                r#"{"agentId":"mira"}"#.into(),
                "200 OK",
                DAILY.into(),
            ),
        ];
        script.extend(replies.into_iter().map(|(action, want, status, body)| {
            let body = if body == "PEOPLE" {
                PEOPLE.into()
            } else {
                body
            };
            (action, want, status, body)
        }));
        let server = thread::spawn(move || {
            for (action, want, status, body) in script {
                let (mut stream, _) = ln.accept().unwrap();
                let req = read_http_request(&mut stream);
                assert!(
                    req.starts_with(&format!("POST /api/actions/{action} "))
                        && req.ends_with(&want),
                    "wanted {action} {want}, got {req}"
                );
                write_http(&mut stream, status, &body);
            }
            ln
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
        rt.update(|s, tx| {
            s.open_destination(Destination::People, "people-query", tx);
            s.navigation.people.query = TextEdit::new("Mira");
            s.search_people();
        });
        answer(&mut rt);
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            (p.selected, p.detail) = (Some("mira".into()), Some("Name: Mira".into()));
        });
        click(&mut rt, "people-agent-routines");
        answer(&mut rt);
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
    fn agent_page_creates_scheduled_and_event_routines_in_the_shared_team() {
        for (trigger, sent) in [
            (3, r#""schedule":"0 9 * * *""#),
            (5, r#""event":"thread.message""#),
        ] {
            let step =
                format!(r#""who":{{"type":"agent","agentId":"mira"}},"prompt":"Check",{sent}"#);
            let (mut rt, answer, server) = agent_page(vec![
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
            click(&mut rt, "routine-create");
            assert_ne!(
                shown(&rt, "workflows-status").as_deref(),
                Some("No workflows"),
                "the list was never loaded"
            );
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
    fn agent_page_opens_exactly_the_prompt_pressed() {
        let (mut rt, answer, server) = agent_page(vec![(
            "open_document",
            r#"{"id":"prompt1"}"#.into(),
            "422 Unprocessable Entity",
            r#"{"ok":false,"problems":[{"code":"not_found","message":"No"}]}"#.into(),
        )]);
        click(&mut rt, "routine-prompt-w1-0");
        assert_eq!(rt.state.navigation.destination, Destination::Knowledge);
        assert!(shown(&rt, "knowledge-close-doc").is_some());
        answer(&mut rt);
        server.join().unwrap();
    }

    #[test]
    fn agent_page_controls_do_nothing_for_another_identity() {
        for key in ["routine-create", "routine-prompt-w1-0", "routine-toggle-w1"] {
            let (mut rt, _answer, server) = agent_page(vec![]);
            rt.state.status = Ok(session("w", "other", 1));
            click(&mut rt, key);
            let now = rt.state.navigation.destination;
            assert!(
                matches!(now, Destination::Home | Destination::People),
                "{key} opened {now:?}"
            );
            assert!(rt.state.navigation.people.routines.is_none(), "{key}");
            server.join().unwrap();
        }
    }

    #[test]
    fn new_agent_routine_cannot_be_saved_when_people_do_not_load() {
        let (mut rt, answer, server) = agent_page(vec![(
            "search_users",
            "{}".into(),
            "500 Internal Server Error",
            String::new(),
        )]);
        click(&mut rt, "routine-create");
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

    #[test]
    fn unconfirmed_toggle_says_how_to_recover_and_never_touches_a_reassigned_workflow() {
        const NONE: &str = r#"{"ok":true,"data":[]}"#;
        const DAILY: &str = r#"{"ok":true,"data":[{"id":"w1","name":"Daily","paused":false,"steps":[{"id":"s1","who":{"type":"agent","agentId":"mira"},"schedule":"0 9 * * *"}]}]}"#;
        let search = |body: &str| {
            (
                "search_workflows",
                r#"{"agentId":"mira"}"#.to_owned(),
                "200 OK",
                body.to_owned(),
            )
        };
        for replies in [
            // Handed to someone else since the page loaded: no edit may be sent.
            vec![search(NONE)],
            vec![
                search(DAILY),
                (
                    "edit_workflow",
                    r#"{"change":[{"id":"w1","paused":true}]}"#.into(),
                    "500 Internal Server Error",
                    String::new(),
                ),
            ],
        ] {
            let (mut rt, answer, server) = agent_page(replies);
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some("Daily · Enabled · Schedule: 0 9 * * *"))
            );
            click(&mut rt, "routine-toggle-w1");
            answer(&mut rt);
            let listener = server.join().unwrap();
            listener.set_nonblocking(true).unwrap();
            assert!(listener.accept().is_err(), "an unexpected request was sent");
            assert_eq!(
                shown(&rt, "people-routines-notice").as_deref(),
                Some("Routine not confirmed. Open routines to check current state.")
            );
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some("people-agent-routines"))
            );
            assert!(shown(&rt, "routine-toggle-w1").is_none());
        }
    }
}
