use crate::design::controls::{accent, button, input};
use crate::{
    State,
    app::Session,
    local::json,
    navigation::{self, Destination, Pending, Request},
    reader::{note, object, post, string},
};
use rune::{El, TextEdit, Tx, col};
use rune_http::{Client, Request as HttpRequest};
use rune_json::Value;
use std::time::Duration;

const FAILED: &str = "Save not confirmed. Draft kept. Try again. It won’t be saved twice.";
const WORKSPACE_UNAVAILABLE: &str = "Workspace unavailable. Try again.";

#[derive(Clone, Default)]
struct Placement {
    team: Option<(String, String)>,
    mine: bool,
}
type Directory = (Vec<crate::people::Person>, Vec<crate::people::Team>);

#[derive(Default)]
pub struct Panel {
    /// Opened from a person's page: closing goes back there.
    pub(crate) from_page: bool,
    key: crate::transport::WriteKey,
    status: Option<&'static str>,
    placement: Placement,
    choices: Vec<crate::people::Team>,
    directory: Option<Pending<Directory>>,
    target: Option<String>,
    agent: bool,
    paused: bool,
    loaded: bool,
    pub name: TextEdit,
    pub role: TextEdit,
    pub discipline: TextEdit,
    pub what: TextEdit,
    opened: bool,
    loading: Option<Pending<Profile>>,
    saving: Option<Pending<SaveOutcome>>,
    locked: bool,
    notice: Option<&'static str>,
}

impl Panel {
    pub(crate) fn new_agent() -> Self {
        Self {
            agent: true,
            loaded: true,
            opened: true,
            ..Default::default()
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.opened
    }

    pub(crate) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// A sent change stays as it was sent until its result is known.
    fn open_field(&mut self, field: fn(&mut Self) -> &mut TextEdit) -> Option<&mut TextEdit> {
        (!self.locked && self.saving.is_none()).then(|| field(self))
    }

    pub(crate) fn has_preedit(&self) -> bool {
        [&self.name, &self.role, &self.discipline, &self.what]
            .iter()
            .any(|field| field.preedit().is_some())
    }
}

struct Profile {
    agent: bool,
    paused: bool,
    name: String,
    role: String,
    discipline: String,
    what: String,
}

#[derive(Debug, PartialEq, Eq)]
enum SaveOutcome {
    Saved,
    Refused(&'static str),
    Unknown,
}

struct Load {
    id: String,
    agent: bool,
}

impl Request for Load {
    type Output = Profile;
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Profile> {
        let data = post(
            client,
            &session.link,
            "/api/actions/open_user",
            object([("id", self.id.clone().into())]),
        )
        .map_err(|_| "Profile unavailable.")?;
        let user = data.get("user").ok_or("Profile unavailable.")?;
        let kind = string(user, "kind");
        let editable_kind = if self.agent {
            kind == Some("ai")
                && string(user, "ownerUserId").is_none_or(|owner| owner == session.user)
        } else {
            kind == Some("human") && self.id == session.user
        };
        if string(user, "id") != Some(self.id.as_str())
            || string(user, "role") == Some("system")
            || matches!(string(user, "status"), Some("retired"))
            || user.get("run").and_then(Value::as_bool) == Some(true)
            || !editable_kind
        {
            return Err("Profile cannot be edited.");
        }
        Ok(Profile {
            agent: kind == Some("ai"),
            paused: string(user, "status") == Some("inactive"),
            name: string(user, "name").unwrap_or_default().into(),
            role: string(user, "role").unwrap_or_default().into(),
            discipline: string(user, "discipline").unwrap_or_default().into(),
            what: string(user, "what").unwrap_or_default().into(),
        })
    }
}

fn default_team(client: &Client, session: &Session) -> Option<String> {
    let data = post(client, &session.link, "/api/actions/open_user", object([])).ok()?;
    let user = data.get("user")?;
    if string(user, "id") != Some(session.user.as_str()) {
        return None;
    }
    let rows = user.get("teams")?.as_array()?;
    let mut fallback = None;
    for row in rows {
        let Some(name) = string(row, "name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        if row.get("isGlobal").and_then(Value::as_bool) == Some(true) {
            return Some(name.to_owned());
        }
        if fallback.is_none() {
            fallback = Some(name.to_owned());
        }
    }
    fallback
}

enum EditReply {
    Ok(Value),
    Refused(Option<String>),
    Unknown,
}

fn post_edit(client: &Client, session: &Session, body: Value) -> EditReply {
    let request = HttpRequest::post(format!("{}/api/actions/edit_user", session.link.endpoint))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes());
    let Ok(response) = crate::transport::send(client, &request) else {
        return EditReply::Unknown;
    };
    let status = response.status();
    match status {
        400 | 401 | 403 => return EditReply::Refused(None),
        200 | 422 => {}
        _ => return EditReply::Unknown,
    }
    let Ok(bytes) = response.read_to_end_limited(8 * 1024 * 1024) else {
        return EditReply::Unknown;
    };
    let Some(root) = std::str::from_utf8(&bytes).ok().and_then(json) else {
        return EditReply::Unknown;
    };
    match (status, root.get("ok").and_then(Value::as_bool)) {
        (200, Some(true)) => root
            .get("data")
            .cloned()
            .map_or(EditReply::Unknown, EditReply::Ok),
        (422, Some(false)) => {
            let Some(problems) = root.get("problems").and_then(Value::as_array) else {
                return EditReply::Unknown;
            };
            if problems.is_empty() || !problems.iter().all(|p| string(p, "code").is_some()) {
                return EditReply::Unknown;
            }
            EditReply::Refused(
                problems
                    .first()
                    .and_then(|p| string(p, "code"))
                    .map(str::to_owned),
            )
        }
        _ => EditReply::Unknown,
    }
}

fn nullable(value: &str) -> Value {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Value::Null
    } else {
        trimmed.into()
    }
}

struct Save {
    key: crate::transport::WriteKey,
    placement: Placement,
    target: Option<String>,
    agent: bool,
    name: String,
    role: String,
    discipline: String,
    what: String,
    status: Option<&'static str>,
}

impl Request for Save {
    type Output = SaveOutcome;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<SaveOutcome> {
        let name = self.name.trim();
        let role = self.role.trim();
        if name.is_empty() {
            return Ok(SaveOutcome::Refused("Name required."));
        }
        if role == "system"
            || (!self.agent && self.target.as_deref() != Some(session.user.as_str()))
            || (self.status.is_some() && (!self.agent || self.target.is_none()))
        {
            return Ok(SaveOutcome::Refused("Profile cannot be edited."));
        }
        let mut fields = vec![("name", name.into()), ("what", nullable(&self.what))];
        if !role.is_empty() {
            fields.push(("role", role.into()));
        }
        if let Some(id) = &self.target {
            fields.push(("id", id.as_str().into()));
        } else {
            let team = if let Some((id, name)) = &self.placement.team {
                let (_, teams) = crate::people::Browse(String::new())
                    .run(client, session)
                    .map_err(|_| WORKSPACE_UNAVAILABLE)?;
                if teams.iter().any(|t| t.name == *name && t.id != *id) {
                    return Ok(SaveOutcome::Refused(
                        "Two teams have this name. Choose a different team.",
                    ));
                }
                teams
                    .into_iter()
                    .find(|t| t.id == *id && t.name == *name && (!self.placement.mine || t.current))
                    .map(|t| t.name)
            } else {
                default_team(client, session)
            };
            let Some(team) = team else {
                return Ok(SaveOutcome::Refused(if self.placement.team.is_some() {
                    "Team changed. Choose team again."
                } else {
                    "Profile unavailable."
                }));
            };
            if self.placement.mine {
                fields.push(("ownerUserId", session.user.as_str().into()));
            }
            fields.push(("identity", "".into()));
            fields.push(("kind", "ai".into()));
            fields.push(("teams", Value::Array(vec![team.into()])));
        }
        if self.agent {
            fields.push(("discipline", nullable(&self.discipline)));
        }
        if let Some(status) = self.status {
            fields.push(("status", status.into()));
        }
        let body = Value::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect());
        match self.key.write(|| post_edit(client, session, body)) {
            EditReply::Ok(data) => {
                let Some(user) = data.get("user") else {
                    return Ok(SaveOutcome::Unknown);
                };
                let expected_kind = if self.agent { "ai" } else { "human" };
                let valid = string(user, "id").is_some_and(|s| !s.is_empty())
                    && self
                        .target
                        .as_deref()
                        .is_none_or(|id| string(user, "id") == Some(id))
                    && string(user, "kind") == Some(expected_kind)
                    && self
                        .status
                        .is_none_or(|expected| string(user, "status") == Some(expected));
                Ok(if valid {
                    SaveOutcome::Saved
                } else {
                    SaveOutcome::Unknown
                })
            }
            EditReply::Refused(code) => Ok(SaveOutcome::Refused(match code.as_deref() {
                Some("own_profile_only" | "system_actor") => "Profile cannot be edited.",
                Some("name_required") => "Name required.",
                _ => "Save rejected. Check fields and try again.",
            })),
            EditReply::Unknown => Ok(SaveOutcome::Unknown),
        }
    }
}

impl State {
    /// Back to where the form was opened from: a person's page, or the list.
    pub(crate) fn close_settings(&mut self, tx: &mut Tx) {
        if self.navigation.people.settings.from_page {
            self.close_screen(tx);
        } else {
            self.navigation.people.settings = Panel::default();
            self.search_people();
        }
    }

    pub(crate) fn edit_profile(&mut self, target: Option<String>, agent: bool) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let mut p = if target.is_none() {
            Panel::new_agent()
        } else {
            Panel {
                target: target.clone(),
                agent,
                opened: true,
                locked: true,
                ..Default::default()
            }
        };
        if let Some(id) = target {
            if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
                p.loading = navigation::dispatch(commands, session, Load { id, agent });
            }
            if p.loading.is_none() {
                p.notice = Some("Profile unavailable.");
            }
        }
        self.navigation.people.settings = p;
    }

    fn save_profile(&mut self, status: Option<&'static str>) {
        if self.navigation.destination != Destination::People {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let p = &mut self.navigation.people.settings;
        if !p.loaded || p.locked || p.saving.is_some() || p.has_preedit() {
            return;
        }
        if p.name.text.trim().is_empty() {
            p.notice = Some("Name required.");
            return;
        }
        if p.role.text.trim() == "system" {
            p.notice = Some("Profile cannot be edited.");
            return;
        }
        p.status = status;
        let request = Save {
            key: p.key.clone(),
            placement: p.placement.clone(),
            target: p.target.clone(),
            agent: p.agent,
            name: p.name.text.clone(),
            role: p.role.text.clone(),
            discipline: p.discipline.text.clone(),
            what: p.what.text.clone(),
            status,
        };
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.saving = navigation::dispatch(commands, session, request);
        }
        if p.saving.is_some() {
            p.locked = true;
            p.notice = None;
        } else {
            p.notice = Some("Profile unavailable.");
        }
    }

    #[cfg(test)]
    pub(crate) fn save_settings_for_test(&mut self, status: Option<&'static str>) {
        self.save_profile(status);
    }

    pub(crate) fn poll_settings(&mut self) -> bool {
        let p = &mut self.navigation.people.settings;
        let mut changed = false;
        if let Some(result) = Pending::poll(&mut p.directory, WORKSPACE_UNAVAILABLE) {
            changed = true;
            match result {
                Ok((_, teams)) if !teams.is_empty() => {
                    if let Some((id, _)) = p.placement.team.take() {
                        let found = teams.iter().find(|t| t.id == id);
                        p.placement.mine &= found.is_some_and(|t| t.current);
                        p.placement.team = found.map(|t| (id, t.name.clone()));
                    }
                    p.choices = teams;
                }
                _ => p.notice = Some(WORKSPACE_UNAVAILABLE),
            }
        }
        if let Some(result) = Pending::poll(&mut p.loading, "Profile unavailable.") {
            changed = true;
            match result {
                Ok(profile) => {
                    p.agent = profile.agent;
                    p.paused = profile.paused;
                    p.name.text = profile.name;
                    p.role.text = profile.role;
                    p.discipline.text = profile.discipline;
                    p.what.text = profile.what;
                    p.loaded = true;
                    p.locked = false;
                    p.notice = None;
                }
                Err(e) => p.notice = Some(e),
            }
        }
        if let Some(result) = Pending::poll(&mut p.saving, FAILED) {
            changed = true;
            match result {
                Ok(SaveOutcome::Saved) => {
                    p.notice = Some("Saved. Close to return to People.");
                }
                Ok(SaveOutcome::Refused(msg)) => {
                    p.locked = false;
                    p.choices.clear();
                    p.notice = Some(msg);
                }
                Err(WORKSPACE_UNAVAILABLE) => {
                    p.locked = false;
                    p.notice = Some(WORKSPACE_UNAVAILABLE);
                }
                Ok(SaveOutcome::Unknown) | Err(_) => {
                    p.notice = Some(FAILED);
                }
            }
        }
        changed
    }
}

pub fn view(state: &State) -> El {
    let p = &state.navigation.people.settings;
    let mut page = col().gap(7.).w_full();
    if !p.opened {
        return page;
    }
    page = page
        .child(note(if p.agent { "Agent" } else { "Your profile" }))
        .child(
            button("settings-close", "Close editor")
                .on_press(|s: &mut State, tx: &mut Tx| s.close_settings(tx)),
        );
    if p.loading.is_some() {
        return page.child(note("Loading profile…"));
    }
    if p.loaded {
        page = page
            .child(
                input(&p.name, "settings-name", "Name").on_edit_opt(|s: &mut State| {
                    s.navigation.people.settings.open_field(|p| &mut p.name)
                }),
            )
            .child(
                input(&p.role, "settings-role", "Role").on_edit_opt(|s: &mut State| {
                    s.navigation.people.settings.open_field(|p| &mut p.role)
                }),
            )
            .child(
                input(
                    &p.what,
                    "settings-what",
                    if p.agent {
                        "What it does"
                    } else {
                        "What you do"
                    },
                )
                .on_edit_opt(|s: &mut State| {
                    s.navigation.people.settings.open_field(|p| &mut p.what)
                }),
            );
        if p.agent {
            page = page.child(
                input(&p.discipline, "settings-discipline", "Discipline").on_edit_opt(
                    |s: &mut State| {
                        s.navigation
                            .people
                            .settings
                            .open_field(|p| &mut p.discipline)
                    },
                ),
            );
        }
        if p.target.is_none() && !p.locked && p.saving.is_none() {
            let active = state.status.clone();
            let ready = move |s: &State| {
                let p = &s.navigation.people.settings;
                s.status == active
                    && s.navigation.same_session(&s.status)
                    && s.navigation.destination == Destination::People
                    && p.opened
                    && p.target.is_none()
                    && !p.locked
                    && p.saving.is_none()
            };
            let team = p
                .placement
                .team
                .as_ref()
                .map_or("Default team", |(_, name)| name.as_str());
            page = page.child(note(format!("Team: {team}")).wrap());
            if p.directory.is_some() {
                page = page.child(note("Loading teams…"));
            } else if p.choices.is_empty() {
                let ready = ready.clone();
                page = page.child(button("settings-teams", "Choose team").on_press(
                    move |s: &mut State| {
                        if ready(s)
                            && let (Ok(session), Some(commands)) = (&s.status, &s.commands)
                        {
                            let p = &mut s.navigation.people.settings;
                            p.directory = navigation::dispatch(
                                commands,
                                session,
                                crate::people::Browse(String::new()),
                            );
                            p.notice = p.directory.is_none().then_some(WORKSPACE_UNAVAILABLE);
                        }
                    },
                ));
            } else {
                for t in &p.choices {
                    let ready = ready.clone();
                    let id = t.id.clone();
                    page = page.child(button(format!("settings-team-{id}"), &t.name).on_press(
                        move |s: &mut State| {
                            if !ready(s) {
                                return;
                            }
                            let p = &mut s.navigation.people.settings;
                            if let Some(t) = p.choices.iter().find(|t| t.id == id) {
                                p.placement.team = Some((id.clone(), t.name.clone()));
                                if !t.current {
                                    p.placement.mine = false;
                                }
                            }
                        },
                    ));
                }
            }
            page = page.child(note(if p.placement.mine {
                "Works for you"
            } else {
                "Works for the team"
            }));
            let eligible = p
                .placement
                .team
                .as_ref()
                .is_none_or(|(id, _)| p.choices.iter().any(|t| t.current && t.id == *id));
            if eligible {
                let mine = p.placement.mine;
                page = page.child(
                    button(
                        "settings-owner",
                        if mine {
                            "Assign to team"
                        } else {
                            "Assign to me"
                        },
                    )
                    .on_press(move |s: &mut State| {
                        if ready(s) {
                            s.navigation.people.settings.placement.mine = !mine;
                        }
                    }),
                );
            }
            if p.directory.is_some() {
                return page;
            }
        }
        if p.saving.is_some() {
            page = page.child(note("Saving…"));
        } else if p.locked && p.notice == Some(FAILED) {
            page = page.child(
                button("settings-retry", "Try again").on_press(|s: &mut State| {
                    let p = &mut s.navigation.people.settings;
                    if p.saving.is_none() && p.notice == Some(FAILED) {
                        p.locked = false;
                        let status = p.status;
                        s.save_profile(status);
                    }
                }),
            );
        } else if !p.locked {
            page = page.child(
                accent("settings-save", "Save")
                    .on_press(|s: &mut State, _: &mut Tx| s.save_profile(None)),
            );
            if p.agent && p.target.is_some() {
                let next = if p.paused { "active" } else { "inactive" };
                let label = if p.paused {
                    "Resume agent"
                } else {
                    "Pause agent"
                };
                page = page.child(
                    button("settings-pause", label)
                        .on_press(move |s: &mut State, _: &mut Tx| s.save_profile(Some(next))),
                );
            }
        }
    }
    if let Some(message) = p.notice {
        page = page.child(note(message).wrap());
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::people::tests::{read_http_request, session, write_http};
    use std::{net::TcpListener, thread};

    fn test_client() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }

    #[test]
    fn selected_team_and_personal_ownership_are_rechecked_before_creation() {
        for (mine, member, duplicate) in [
            (true, true, false),
            (false, false, false),
            (true, false, false),
            (false, true, true),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let session = session("w", "self", listener.local_addr().unwrap().port());
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                assert!(
                    read_http_request(&mut socket).starts_with("POST /api/actions/search_users ")
                );
                let user = if member { "self" } else { "other" };
                let extra = if duplicate {
                    r#",{"id":"another","name":"Studio"}"#
                } else {
                    ""
                };
                write_http(
                    &mut socket,
                    "200 OK",
                    &format!(
                        r#"{{"ok":true,"data":[{{"id":"{user}","name":"Ada","kind":"human","teams":[{{"id":"t","name":"Studio"}}{extra}]}}]}}"#
                    ),
                );
                if duplicate || (mine && !member) {
                    return;
                }
                let (mut socket, _) = listener.accept().unwrap();
                let req = read_http_request(&mut socket);
                assert!(
                    req.contains(r#""teams":["Studio"]"#) && req.contains(r#""identity":"""#),
                    "{req}"
                );
                assert_eq!(req.contains(r#""ownerUserId":"self""#), mine);
                write_http(
                    &mut socket,
                    "200 OK",
                    r#"{"ok":true,"data":{"user":{"id":"a","kind":"ai","status":"active"}}}"#,
                );
            });
            let result = Save {
                key: Default::default(),
                placement: Placement {
                    team: Some(("t".into(), "Studio".into())),
                    mine,
                },
                target: None,
                agent: true,
                name: "A".into(),
                role: String::new(),
                discipline: String::new(),
                what: String::new(),
                status: None,
            }
            .run(&test_client(), &session)
            .unwrap();
            if duplicate || (mine && !member) {
                assert!(matches!(result, SaveOutcome::Refused(_)))
            } else {
                assert_eq!(result, SaveOutcome::Saved)
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn create_agent_sends_team_and_null_optional_fields_and_blocks_other_owners() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let session = session("w", "self", listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let req = read_http_request(&mut socket);
            assert!(req.starts_with("POST /api/actions/open_user "), "{req}");
            write_http(
                &mut socket,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"self","kind":"human","teams":[{"id":"t1","name":"Harbor Studio","isGlobal":true}]}}}"#,
            );

            let (mut socket, _) = listener.accept().unwrap();
            let req = read_http_request(&mut socket);
            assert!(req.starts_with("POST /api/actions/edit_user "), "{req}");
            assert!(req.contains("\"kind\":\"ai\""), "{req}");
            assert!(req.contains("\"teams\":[\"Harbor Studio\"]"), "{req}");
            assert!(req.contains("\"what\":null"), "{req}");
            assert!(req.contains("\"discipline\":null"), "{req}");
            assert!(!req.contains("\"role\":"), "{req}");
            assert!(!req.contains("ownerUserId"), "{req}");
            write_http(
                &mut socket,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"new-agent","kind":"ai","status":"active"}}}"#,
            );

            let (mut socket, _) = listener.accept().unwrap();
            let _ = read_http_request(&mut socket);
            write_http(
                &mut socket,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"other-agent","kind":"ai","name":"Other","role":"agent","status":"active","ownerUserId":"someone-else"}}}"#,
            );
        });

        let client = test_client();
        assert_eq!(
            Save {
                key: Default::default(),
                placement: Default::default(),
                target: None,
                agent: true,
                name: " Mira ".into(),
                role: "   ".into(),
                discipline: " ".into(),
                what: "".into(),
                status: None,
            }
            .run(&client, &session),
            Ok(SaveOutcome::Saved)
        );
        assert!(
            Load {
                id: "other-agent".into(),
                agent: true
            }
            .run(&client, &session)
            .is_err()
        );
        server.join().unwrap();
    }

    #[test]
    fn agent_pause_resume_refusal_and_uncertain_outcomes() {
        let cases = [
            (
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"agent","kind":"ai","status":"inactive"}}}"#,
                Some("inactive"),
                SaveOutcome::Saved,
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"agent","kind":"ai","status":"active"}}}"#,
                Some("active"),
                SaveOutcome::Saved,
            ),
            (
                "422 Unprocessable Content",
                r#"{"ok":false,"problems":[{"code":"own_profile_only"}]}"#,
                Some("inactive"),
                SaveOutcome::Refused("Profile cannot be edited."),
            ),
            (
                "200 OK",
                r#"{"ok":false,"problems":[{"code":"denied"}]}"#,
                Some("inactive"),
                SaveOutcome::Unknown,
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"agent","kind":"ai","status":"active"}}}"#,
                Some("inactive"),
                SaveOutcome::Unknown,
            ),
        ];
        let client = test_client();
        for (http_status, reply, requested_status, expected) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let session = session("w", "self", listener.local_addr().unwrap().port());
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let raw = read_http_request(&mut socket);
                assert!(raw.starts_with("POST /api/actions/edit_user "));
                assert!(raw.to_lowercase().contains("x-api-key: secret"));
                assert!(raw.contains(&format!("\"status\":\"{}\"", requested_status.unwrap())));
                assert!(raw.contains("\"id\":\"agent\""));
                assert!(!raw.contains("ownerUserId"));
                write_http(&mut socket, http_status, reply);
            });
            let result = Save {
                key: Default::default(),
                placement: Default::default(),
                target: Some("agent".into()),
                agent: true,
                name: "Mira".into(),
                role: "Writer".into(),
                discipline: "writing".into(),
                what: "Drafts".into(),
                status: requested_status,
            }
            .run(&client, &session);
            assert_eq!(result, Ok(expected));
            server.join().unwrap();
        }
        // Pausing a human or setting role=system is refused before network.
        let s = session("w", "self", 1);
        assert_eq!(
            Save {
                key: Default::default(),
                placement: Default::default(),
                target: Some("self".into()),
                agent: false,
                name: "Ada".into(),
                role: "founder".into(),
                discipline: String::new(),
                what: String::new(),
                status: Some("inactive"),
            }
            .run(&client, &s),
            Ok(SaveOutcome::Refused("Profile cannot be edited."))
        );
        assert_eq!(
            Save {
                key: Default::default(),
                placement: Default::default(),
                target: Some("self".into()),
                agent: false,
                name: "Ada".into(),
                role: "system".into(),
                discipline: String::new(),
                what: String::new(),
                status: None,
            }
            .run(&client, &s),
            Ok(SaveOutcome::Refused("Profile cannot be edited."))
        );
    }
}
